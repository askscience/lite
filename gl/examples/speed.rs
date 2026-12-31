//! `speed PATH_OF_LITE_GL [DOTS]`: how long the card takes for a full screen of dots.

use std::os::unix::process::CommandExt;
use std::time::Instant;

use lite_gl::*;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let many: usize = a.get(2).and_then(|n| n.parse().ok()).unwrap_or(8000).min(DOTS);
    let mut p = [0; 2];
    // SAFETY: a pair and a piece of memory of our own; the child keeps descriptor 3.
    let (memory, fd) = unsafe {
        assert_eq!(libc::socketpair(libc::AF_UNIX, libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC, 0, p.as_mut_ptr()), 0);
        let fd = libc::memfd_create(c"dots".as_ptr(), libc::MFD_CLOEXEC);
        assert_eq!(libc::ftruncate(fd, MEMORY as _), 0);
        let m = libc::mmap(std::ptr::null_mut(), MEMORY, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED, fd, 0);
        assert_ne!(m, libc::MAP_FAILED);
        (m.cast::<u8>(), fd)
    };
    let mut c = std::process::Command::new(&a[1]);
    let theirs = p[1];
    // SAFETY: only dup2 between fork and exec.
    unsafe {
        c.pre_exec(move || if libc::dup2(theirs, 3) < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) });
    }
    let mut child = c.spawn().unwrap();
    // SAFETY: ours to close; the child has its copy.
    unsafe { libc::close(p[1]) };
    let began = Instant::now();
    let [high, low] = halves(INVALID);
    let [lh, ll] = halves(LINEAR);
    assert!(send(p[0], &[SIZE, 1366, 768, 0, 0, 2, high, low, lh, ll], &[fd]));
    for _ in 0..BUFFERS {
        let (m, f) = receive(p[0], 5000).expect("no answer");
        println!("{m:?} {} descriptors, {} ms", f.len(), began.elapsed().as_millis());
        if m[0] == NO {
            std::process::exit(1);
        }
    }
    let mut took = Vec::new();
    for turn in 0..300 {
        let t = Instant::now();
        // SAFETY: inside the shared memory.
        unsafe {
            for i in 0..many {
                let d = Dot { x: ((i * 37 + turn) % 1366) as f32, y: (i * 101 % 768) as f32, r: 1.0 + (i % 5) as f32 * 0.5, color: [200, 150, (i % 255) as u8, 180] };
                memory.add(DOTS_AT).cast::<Dot>().add(i).write(d);
            }
            memory.cast::<Cut>().write(Cut { area: [0.0; 5], count: many as u32 / 2 });
            memory.cast::<Cut>().add(1).write(Cut { area: [100.0, 100.0, 600.0, 400.0, 18.0], count: (many - many / 2) as u32 });
        }
        assert!(send(p[0], &[DRAW, turn as u32 % 3, 2], &[]));
        let (m, _) = receive(p[0], 2000).expect("it stopped");
        assert_eq!(m[0], DONE);
        took.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    took.sort_by(f64::total_cmp);
    let stat = std::fs::read_to_string(format!("/proc/{}/stat", child.id())).unwrap();
    let f: Vec<&str> = stat.rsplit(')').next().unwrap().split_whitespace().collect();
    let ticks: f64 = f[11].parse::<f64>().unwrap() + f[12].parse::<f64>().unwrap();
    println!("{many} dots: middle {:.2} ms, slow {:.2} ms; its processor {:.2} ms a picture (start included)", took[150], took[285], ticks * 10.0 / 300.0);
    for l in std::fs::read_to_string(format!("/proc/{}/smaps_rollup", child.id())).unwrap_or_default().lines().filter(|l| l.starts_with("Pss:") || l.starts_with("Private_Dirty")) {
        println!("{l}");
    }
    let _ = child.kill();
}
