//! Live check of user mode against the real Tailscale tarball. Ignored by
//! default (it downloads ~30 MB and talks to Tailscale's control server):
//!
//! ```sh
//! TSASSIST_LIVE_ROOT=/tmp/tsassist-live TSASSIST_LIVE_MEASURE=120 \
//!   cargo test -p tsassist --test live -- --ignored --nocapture
//! ```
//!
//! It installs, starts the private daemon, asks to sign in and stops as soon
//! as the login URL is known: it never completes a login and never turns
//! Funnel on. The system daemon is never looked at (its sockets are replaced
//! by a path that does not exist). With `TSASSIST_LIVE_MEASURE=<seconds>` it
//! also reports the idle daemon's memory and CPU over that time.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use tsassist::{Action, Assistant, Config, Mode, Step};

fn wait_for(a: &Assistant, what: &str, secs: u64, mut done: impl FnMut(&tsassist::Status) -> bool) -> tsassist::Status {
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        let s = a.refresh();
        if done(&s) {
            return s;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}: {s:#?}");
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn proc_stat(pid: u32) -> (u64, u64) {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
    let rss_kb = status
        .lines()
        .find(|l| l.starts_with("VmRSS:"))
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
    let after = stat.rsplit_once(')').map(|(_, r)| r).unwrap_or("");
    let fields: Vec<&str> = after.split_whitespace().collect();
    // utime and stime are fields 14 and 15 (1-based); `after` starts at 3.
    let ticks = fields.get(11).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0)
        + fields.get(12).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    (rss_kb, ticks)
}

#[test]
#[ignore]
fn user_mode_up_to_the_login_url() {
    let root = PathBuf::from(std::env::var("TSASSIST_LIVE_ROOT").unwrap_or_else(|_| "/tmp/tsassist-live".into()));
    let mut cfg = Config::new(root.join("ts"), 18080);
    cfg.system_sockets = vec![root.join("no-system-daemon.sock")];
    cfg.use_system_binaries = false;
    let layout = cfg.layout.clone();
    let a = Assistant::new(cfg);

    let s = a.refresh();
    assert_eq!(s.mode, Mode::User);
    if s.step == Step::Install {
        let t = Instant::now();
        a.act(Action::Install).unwrap();
        assert!(a.wait_idle(Duration::from_secs(900)));
        let s = a.refresh();
        assert!(s.problem.is_none(), "{:?}", s.problem);
        eprintln!("installed {:?} in {:?}", s.version, t.elapsed());
    }
    let s = a.refresh();
    assert_eq!(s.step, Step::Start, "{s:#?}");

    let t = Instant::now();
    a.act(Action::Start).unwrap();
    assert!(a.wait_idle(Duration::from_secs(30)));
    let s = wait_for(&a, "daemon", 30, |s| s.daemon_running);
    eprintln!("daemon up in {:?}, backend {:?}", t.elapsed(), s.backend_state);
    assert_eq!(s.step, Step::SignIn);

    a.act(Action::SignIn).unwrap();
    let s = wait_for(&a, "login URL", 90, |s| s.login_url.is_some());
    let url = s.login_url.clone().unwrap();
    assert!(url.starts_with("https://"), "{url}");
    eprintln!("login URL obtained ({} chars, host {})", url.len(), url.split('/').nth(2).unwrap_or(""));
    a.act(Action::Cancel).unwrap();
    assert!(a.wait_idle(Duration::from_secs(10)));
    let s = a.refresh();
    assert!(!s.signed_in);
    assert_eq!(s.step, Step::SignIn);
    // The daemon itself still offers the pending URL.
    eprintln!("after cancel: backend {:?}, url kept: {}", s.backend_state, s.login_url.is_some());

    let pid: u32 = std::fs::read_to_string(layout.pid_file()).unwrap().trim().parse().unwrap();
    let measure: u64 = std::env::var("TSASSIST_LIVE_MEASURE").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
    if measure > 0 {
        std::thread::sleep(Duration::from_secs(5));
        let (rss0, t0) = proc_stat(pid);
        let start = Instant::now();
        std::thread::sleep(Duration::from_secs(measure));
        let (rss1, t1) = proc_stat(pid);
        // SAFETY: sysconf has no side effects.
        let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) } as f64;
        let cpu = (t1 - t0) as f64 / hz;
        let wall = start.elapsed().as_secs_f64();
        eprintln!(
            "idle tailscaled: RSS {rss0} kB -> {rss1} kB, CPU {cpu:.2} s over {wall:.0} s ({:.3}%)",
            100.0 * cpu / wall
        );
    }

    a.act(Action::Stop).unwrap();
    let s = a.refresh();
    assert!(!s.daemon_running);
    assert_eq!(s.step, Step::Start);
    assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists(), "daemon gone");
}
