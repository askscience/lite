//! The process that runs litehtml. It starts as the app's own program with
//! [`FLAG`], shuts every file but the socket on its standard input, and gives
//! up all system calls except those for memory and for reading and writing what
//! is open. Whatever a mail makes of litehtml, there is nothing to reach.

use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr, CString};
use std::io::{self, Read, Write};
use std::os::fd::FromRawFd;
use std::os::unix::net::UnixStream;

use crate::wire::{self, Reader, Writer};

/// The argument that makes the program the engine: [`serve`] it at once.
pub const FLAG: &str = "--mail-page";

#[repr(C)]
struct RawCmd {
    kind: i32,
    font: i32,
    color: u32,
    color2: u32,
    text: *const c_char,
    rect: [f32; 4],
    clip: [f32; 4],
    radius: [f32; 4],
    widths: [f32; 4],
    colors: [u32; 4],
    flags: i32,
}

#[repr(C)]
struct RawHost {
    me: *mut c_void,
    font: extern "C" fn(*mut c_void, *const c_char, f32, i32, i32, i32, *mut f32) -> i32,
    width: extern "C" fn(*mut c_void, *const c_char, i32) -> f32,
    picture: extern "C" fn(*mut c_void, *const c_char, *mut f32, *mut f32) -> i32,
    draw: extern "C" fn(*mut c_void, *const RawCmd),
}

#[repr(C)]
struct RawPage {
    _private: [u8; 0],
}

extern "C" {
    fn lm_open(html: *const c_char, sheet: *const c_char, host: *const RawHost, view: f32) -> *mut RawPage;
    fn lm_layout(page: *mut RawPage, view: f32, w: *mut f32, h: *mut f32) -> i32;
    fn lm_draw(page: *mut RawPage) -> i32;
    fn lm_link(page: *mut RawPage, x: f32, y: f32) -> *const c_char;
    fn lm_close(page: *mut RawPage);
}

/// What litehtml calls back into; boxed, so that its address stays.
struct Host {
    io: UnixStream,
    /// The socket broke: the app is gone or tired of waiting.
    lost: bool,
    widths: HashMap<(i32, Vec<u8>), f32>,
    sizes: HashMap<String, (f32, f32)>,
    asked: Vec<String>,
    count: u32,
    list: Writer,
}

fn receive(io: &mut UnixStream) -> io::Result<Vec<u8>> {
    let mut len = [0; 4];
    io.read_exact(&mut len)?;
    let mut v = vec![0; u32::from_le_bytes(len) as usize];
    io.read_exact(&mut v)?;
    Ok(v)
}

fn send(io: &mut UnixStream, w: &Writer) -> io::Result<()> {
    let mut b = Vec::with_capacity(w.0.len() + 4);
    b.extend((w.0.len() as u32).to_le_bytes());
    b.extend(&w.0);
    io.write_all(&b)
}

impl Host {
    fn ask(&mut self, w: &Writer) -> Option<Vec<u8>> {
        if self.lost {
            return None;
        }
        let got = send(&mut self.io, w).and_then(|()| receive(&mut self.io));
        self.lost = got.is_err();
        got.ok()
    }
}

/// # Safety
/// `s` is null or a C string that lives through the call.
unsafe fn string(s: *const c_char) -> String {
    if s.is_null() { String::new() } else { CStr::from_ptr(s).to_string_lossy().into_owned() }
}

// SAFETY of all four: litehtml only calls while `talk` holds the box `me` points to,
// from the thread that made the call into it, and never two at once.
extern "C" fn on_font(me: *mut c_void, family: *const c_char, size: f32, weight: i32, italic: i32, line: i32, m: *mut f32) -> i32 {
    let (me, family) = unsafe { (&mut *(me as *mut Host), string(family)) };
    let mut w = Writer::new(wire::FONT);
    w.str(&family);
    w.f32(size);
    for v in [weight, italic, line] {
        w.u32(v as u32);
    }
    let Some(got) = me.ask(&w) else { return 0 };
    let mut r = Reader::new(&got);
    r.kind();
    let id = r.i32().unwrap_or(0);
    for v in unsafe { std::slice::from_raw_parts_mut(m, 4) } {
        *v = r.f32().unwrap_or(0.0);
    }
    id
}

extern "C" fn on_width(me: *mut c_void, s: *const c_char, font: i32) -> f32 {
    let (me, s) = unsafe { (&mut *(me as *mut Host), string(s)) };
    let key = (font, s.into_bytes());
    if let Some(w) = me.widths.get(&key) {
        return *w;
    }
    let mut w = Writer::new(wire::WIDTH);
    w.u32(font as u32);
    w.str(&String::from_utf8_lossy(&key.1));
    let Some(got) = me.ask(&w) else { return 0.0 };
    let mut r = Reader::new(&got);
    r.kind();
    let v = r.f32().unwrap_or(0.0);
    me.widths.insert(key, v);
    v
}

extern "C" fn on_picture(me: *mut c_void, url: *const c_char, w: *mut f32, h: *mut f32) -> i32 {
    let (me, url) = unsafe { (&mut *(me as *mut Host), string(url)) };
    let known = me.sizes.get(&url).copied();
    if !me.asked.contains(&url) && me.asked.len() < 500 {
        me.asked.push(url);
    }
    let Some((pw, ph)) = known else { return 0 };
    unsafe {
        *w = pw;
        *h = ph;
    }
    1
}

extern "C" fn on_draw(me: *mut c_void, c: *const RawCmd) {
    let (me, c) = unsafe { (&mut *(me as *mut Host), &*c) };
    if me.count >= 200_000 {
        return;
    }
    me.count += 1;
    let l = &mut me.list;
    for v in [c.kind as u32, c.font as u32, c.color, c.color2, c.flags as u32] {
        l.u32(v);
    }
    for v in c.rect.iter().chain(&c.clip).chain(&c.radius).chain(&c.widths) {
        l.f32(*v);
    }
    for v in c.colors {
        l.u32(v);
    }
    l.str(&unsafe { string(c.text) });
}

/// Answers the app until it hangs up.
pub(crate) fn talk(io: UnixStream) {
    let mut host = Box::new(Host { io, lost: false, widths: HashMap::new(), sizes: HashMap::new(), asked: Vec::new(), count: 0, list: Writer(Vec::new()) });
    let (mut html, mut sheet) = (CString::default(), CString::default());
    let mut page: *mut RawPage = std::ptr::null_mut();
    while !host.lost {
        let Ok(got) = receive(&mut host.io) else { break };
        let mut r = Reader::new(&got);
        let answer = match r.kind() {
            Some(wire::LAY) => {
                let mut read = || -> Option<(f32, bool)> {
                    let (room, open) = (r.f32()?, r.u32()? == 1);
                    host.sizes.clear();
                    for _ in 0..r.u32()? {
                        host.sizes.insert(r.str()?, (r.f32()?, r.f32()?));
                    }
                    let (h, s) = (r.str()?, r.str()?);
                    if !h.is_empty() {
                        (html, sheet) = (CString::new(h).ok()?, CString::new(s).ok()?);
                    }
                    Some((room, open))
                };
                let Some((room, open)) = read() else { break };
                let me = &mut *host as *mut Host;
                if open || page.is_null() {
                    let raw = RawHost { me: me as *mut c_void, font: on_font, width: on_width, picture: on_picture, draw: on_draw };
                    unsafe {
                        lm_close(page);
                        page = lm_open(html.as_ptr(), sheet.as_ptr(), &raw, room);
                    }
                }
                host.list = Writer(Vec::new());
                host.count = 0;
                let (mut w, mut h) = (0.0, 0.0);
                if page.is_null() || unsafe { lm_layout(page, room, &mut w, &mut h) == 0 || lm_draw(page) == 0 } {
                    break;
                }
                let mut a = Writer::new(wire::DONE);
                a.f32(w);
                a.f32(h);
                a.u32(host.asked.len() as u32);
                for u in &host.asked {
                    a.str(u);
                }
                a.u32(host.count);
                a.0.append(&mut host.list.0);
                a
            }
            Some(wire::LINK) if !page.is_null() => {
                let (x, y) = (r.f32().unwrap_or(-1.0), r.f32().unwrap_or(-1.0));
                let mut a = Writer::new(wire::LINK);
                a.str(&unsafe { string(lm_link(page, x, y)) });
                a
            }
            _ => break,
        };
        if send(&mut host.io, &answer).is_err() {
            break;
        }
    }
    unsafe { lm_close(page) };
}

/// Runs the engine on standard input and ends the program.
pub fn serve() -> ! {
    if confine().is_ok() {
        // SAFETY: standard input is the socket the app gave, used nowhere else here.
        talk(unsafe { UnixStream::from_raw_fd(0) });
    }
    unsafe { libc::_exit(0) }
}

fn check(r: libc::c_int) -> io::Result<()> {
    if r == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

/// Gives up everything litehtml has no need of, for good.
fn confine() -> io::Result<()> {
    unsafe {
        // All that a mail may take, whatever it is made of.
        let memory = libc::rlimit { rlim_cur: 512 << 20, rlim_max: 512 << 20 };
        check(libc::setrlimit(libc::RLIMIT_AS, &memory))?;
        let none = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
        check(libc::setrlimit(libc::RLIMIT_CORE, &none))?;
        if libc::syscall(libc::SYS_close_range, 1u32, u32::MAX, 0u32) != 0 {
            for fd in 1..libc::sysconf(libc::_SC_OPEN_MAX).clamp(256, 65536) as i32 {
                libc::close(fd);
            }
        }
        check(libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0))?;
        check(libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0))?;
        let filter = filter();
        let program = libc::sock_fprog { len: filter.len() as u16, filter: filter.as_ptr() as *mut _ };
        check(libc::prctl(libc::PR_SET_SECCOMP, libc::SECCOMP_MODE_FILTER, &program))
    }
}

/// The system calls that stay: memory that cannot be run, the socket, the end.
fn filter() -> Vec<libc::sock_filter> {
    const LOAD: u16 = (libc::BPF_LD | libc::BPF_W | libc::BPF_ABS) as u16;
    const EQUAL: u16 = (libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K) as u16;
    const HAS: u16 = (libc::BPF_JMP | libc::BPF_JSET | libc::BPF_K) as u16;
    const ANSWER: u16 = (libc::BPF_RET | libc::BPF_K) as u16;
    let op = |code, k, jt, jf| libc::sock_filter { code, jt, jf, k };
    let allow = op(ANSWER, libc::SECCOMP_RET_ALLOW, 0, 0);
    let refuse = op(ANSWER, libc::SECCOMP_RET_ERRNO | libc::EPERM as u32, 0, 0);
    // Where an argument's low half is in what the filter sees.
    let arg = |n: u32| 16 + 8 * n + if cfg!(target_endian = "big") { 4 } else { 0 };
    let mut f = Vec::new();
    #[cfg(target_arch = "x86_64")]
    f.extend([op(LOAD, 4, 0, 0), op(EQUAL, 0xC000_003E, 1, 0), op(ANSWER, libc::SECCOMP_RET_KILL_PROCESS, 0, 0)]);
    #[cfg(target_arch = "aarch64")]
    f.extend([op(LOAD, 4, 0, 0), op(EQUAL, 0xC000_00B7, 1, 0), op(ANSWER, libc::SECCOMP_RET_KILL_PROCESS, 0, 0)]);
    f.push(op(LOAD, 0, 0, 0));
    let free = [
        libc::SYS_read, libc::SYS_write, libc::SYS_readv, libc::SYS_writev, libc::SYS_recvfrom, libc::SYS_sendto, libc::SYS_brk, libc::SYS_munmap, libc::SYS_mremap, libc::SYS_madvise, libc::SYS_futex,
        libc::SYS_clock_gettime, libc::SYS_rt_sigreturn, libc::SYS_rt_sigprocmask, libc::SYS_sigaltstack, libc::SYS_exit, libc::SYS_exit_group,
        // What a HashMap starts from.
        libc::SYS_getrandom,
    ];
    for n in free {
        f.extend([op(EQUAL, n as u32, 0, 1), allow]);
    }
    #[cfg(target_arch = "x86")]
    let maps = [libc::SYS_mmap2, libc::SYS_mprotect];
    #[cfg(not(target_arch = "x86"))]
    let maps = [libc::SYS_mmap, libc::SYS_mprotect];
    for n in maps {
        f.extend([op(EQUAL, n as u32, 0, 4), op(LOAD, arg(2), 0, 0), op(HAS, libc::PROT_EXEC as u32, 1, 0), allow, refuse]);
    }
    f.push(refuse);
    f
}

#[cfg(test)]
mod tests {
    use super::*;

    /// In a process of its own: `confine`, then `f`; its answer is the exit code.
    fn confined(f: impl Fn() -> i32) -> i32 {
        unsafe {
            let pid = libc::fork();
            if pid == 0 {
                let code = if confine().is_ok() { f() } else { 99 };
                libc::_exit(code);
            }
            let mut status = 0;
            libc::waitpid(pid, &mut status, 0);
            assert!(libc::WIFEXITED(status), "ended by {status:#x}");
            libc::WEXITSTATUS(status)
        }
    }

    #[test]
    fn nothing_is_in_reach() {
        let refused = |r: i64| i32::from(r != -1 || io::Error::last_os_error().raw_os_error() != Some(libc::EPERM));
        unsafe {
            assert_eq!(confined(|| refused(libc::open(c"/etc/passwd".as_ptr(), libc::O_RDONLY) as i64)), 0, "files");
            assert_eq!(confined(|| refused(libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0) as i64)), 0, "network");
            assert_eq!(confined(|| refused(libc::fork() as i64)), 0, "programs");
            assert_eq!(confined(|| refused(libc::kill(libc::getppid(), 0) as i64)), 0, "other processes");
            let map = |prot| libc::mmap(std::ptr::null_mut(), 4096, prot, libc::MAP_PRIVATE | libc::MAP_ANONYMOUS, -1, 0) as i64;
            assert_eq!(confined(|| refused(map(libc::PROT_READ | libc::PROT_EXEC))), 0, "code of its own");
            assert_eq!(confined(|| i32::from(map(libc::PROT_READ | libc::PROT_WRITE) == -1)), 0, "memory it needs");
            assert_eq!(confined(|| i32::from(libc::getrandom([0u8; 8].as_mut_ptr().cast(), 8, 0) != 8)), 0, "chance, for a HashMap");
            assert_eq!(confined(|| i32::from(vec![1u8; 3 << 20].iter().map(|b| *b as usize).sum::<usize>() != 3 << 20)), 0);
        }
    }
}
