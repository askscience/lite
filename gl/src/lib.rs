//! What `lite-gl` and the program that starts it say to each other: whole messages of 32 bit
//! numbers on a socket of packets, and one piece of shared memory with the dots.
//!
//! The two may come from packages of different versions. When any of this changes, [`SIZE`]
//! gets another number: then `lite-gl` answers [`NO`], and the dots are drawn by the processor.

/// The most dots in a picture, and the most cards that cut them.
pub const DOTS: usize = 65_536;
pub const CUTS: usize = 64;
/// How many buffers a surface has.
pub const BUFFERS: usize = 3;

/// A dot in pixels, its color not multiplied by its alpha.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Dot {
    pub x: f32,
    pub y: f32,
    pub r: f32,
    pub color: [u8; 4],
}

/// The next `count` dots, seen only inside a rounded rectangle (`x, y, w, h, radius`) unless
/// it has no width.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Cut {
    pub area: [f32; 5],
    pub count: u32,
}

/// The shared memory: `CUTS` cuts, then the dots.
pub const DOTS_AT: usize = CUTS * std::mem::size_of::<Cut>();
pub const MEMORY: usize = DOTS_AT + DOTS * std::mem::size_of::<Dot>();

/// The first word of each message to `lite-gl`.
///
/// `SIZE, width, height, device high, device low, n, then n modifiers high, low` (with the
/// shared memory the first time): new buffers. The answer is `READY` for each buffer.
pub const SIZE: u32 = 1;
/// `DRAW, buffer, cuts`: the answer is `DONE, buffer` once the card has finished.
pub const DRAW: u32 = 2;
/// `READY, buffer, planes, modifier high, low, then offset and stride of each plane`, with a
/// descriptor for each plane.
pub const READY: u32 = 3;
pub const DONE: u32 = 4;
/// It cannot: the reason is on its standard error.
pub const NO: u32 = 5;

/// Pixels of blue, green, red and alpha bytes: every card draws them.
pub const ARGB8888: u32 = u32::from_le_bytes(*b"AR24");
pub const LINEAR: u64 = 0;
/// The driver knows how they are laid out and does not say.
pub const INVALID: u64 = 0x00ff_ffff_ffff_ffff;

/// One message with its descriptors.
pub fn send(socket: i32, words: &[u32], fds: &[i32]) -> bool {
    // SAFETY: plain socket calls over buffers that live through them; `space` fits 8 descriptors.
    unsafe {
        let mut iov = libc::iovec { iov_base: words.as_ptr() as *mut _, iov_len: std::mem::size_of_val(words) };
        let mut space = [0u64; 16];
        let mut m: libc::msghdr = std::mem::zeroed();
        m.msg_iov = &raw mut iov;
        m.msg_iovlen = 1;
        if !fds.is_empty() {
            let bytes = std::mem::size_of_val(fds) as u32;
            m.msg_control = space.as_mut_ptr().cast();
            m.msg_controllen = libc::CMSG_SPACE(bytes) as _;
            let c = libc::CMSG_FIRSTHDR(&raw const m);
            (*c).cmsg_level = libc::SOL_SOCKET;
            (*c).cmsg_type = libc::SCM_RIGHTS;
            (*c).cmsg_len = libc::CMSG_LEN(bytes) as _;
            std::ptr::copy_nonoverlapping(fds.as_ptr(), libc::CMSG_DATA(c).cast::<i32>(), fds.len());
        }
        libc::sendmsg(socket, &raw const m, libc::MSG_NOSIGNAL) == iov.iov_len as isize
    }
}

/// The next message, or `None` when the other side is gone or `wait` milliseconds passed
/// (-1: however long it takes).
pub fn receive(socket: i32, wait: i32) -> Option<(Vec<u32>, Vec<i32>)> {
    // SAFETY: as above.
    unsafe {
        let mut p = libc::pollfd { fd: socket, events: libc::POLLIN, revents: 0 };
        while libc::poll(&raw mut p, 1, wait) < 0 {
            if *libc::__errno_location() != libc::EINTR {
                return None;
            }
        }
        if p.revents & libc::POLLIN == 0 {
            return None;
        }
        let mut words = vec![0u32; 1024];
        let mut iov = libc::iovec { iov_base: words.as_mut_ptr().cast(), iov_len: words.len() * 4 };
        let mut space = [0u64; 16];
        let mut m: libc::msghdr = std::mem::zeroed();
        m.msg_iov = &raw mut iov;
        m.msg_iovlen = 1;
        m.msg_control = space.as_mut_ptr().cast();
        m.msg_controllen = std::mem::size_of_val(&space) as _;
        let n = libc::recvmsg(socket, &raw mut m, libc::MSG_CMSG_CLOEXEC);
        if n <= 0 {
            return None;
        }
        words.truncate(n as usize / 4);
        let mut fds = Vec::new();
        let mut c = libc::CMSG_FIRSTHDR(&raw const m);
        while !c.is_null() {
            if (*c).cmsg_level == libc::SOL_SOCKET && (*c).cmsg_type == libc::SCM_RIGHTS {
                let many = ((*c).cmsg_len as usize - libc::CMSG_LEN(0) as usize) / 4;
                fds.extend((0..many).map(|i| libc::CMSG_DATA(c).cast::<i32>().add(i).read_unaligned()));
            }
            c = libc::CMSG_NXTHDR(&raw const m, c);
        }
        Some((words, fds))
    }
}

pub fn halves(v: u64) -> [u32; 2] {
    [(v >> 32) as u32, v as u32]
}

pub fn whole(high: u32, low: u32) -> u64 {
    u64::from(high) << 32 | u64::from(low)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_brings_its_descriptors() {
        let mut p = [0; 2];
        // SAFETY: a pair of our own.
        assert_eq!(unsafe { libc::socketpair(libc::AF_UNIX, libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC, 0, p.as_mut_ptr()) }, 0);
        assert!(receive(p[1], 0).is_none());
        assert!(send(p[0], &[READY, 7], &[p[0], p[1]]) && send(p[0], &[DONE], &[]));
        let (w, f) = receive(p[1], 100).unwrap();
        assert_eq!((w, f.len()), (vec![READY, 7], 2));
        assert_eq!(receive(p[1], 100).unwrap(), (vec![DONE], vec![]));
        assert_eq!(whole(halves(INVALID)[0], halves(INVALID)[1]), INVALID);
        assert_eq!((std::mem::size_of::<Dot>(), std::mem::size_of::<Cut>()), (16, 24));
    }
}
