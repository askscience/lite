//! Waiting for the password: what the store does when no polkit agent runs
//! in a Lite session, when the user gives up, and when polkit refuses.
//! One test, run alone in its process: it changes the environment the agent
//! check reads (`XDG_RUNTIME_DIR`, `LITE_COMPOSITOR`).

use std::process::Child;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use lite_store_core::backend::{self, apk::Apk, packagekit::PackageKit, Backend, Stage};
use lite_store_core::bus::Conn;
use lite_store_core::{agent, mock};

struct Kill(Child, Arc<AtomicBool>);

impl Drop for Kill {
    fn drop(&mut self) {
        self.1.store(true, Ordering::Relaxed);
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn serve(name: &str, f: impl FnOnce(String, Arc<AtomicBool>) -> std::io::Result<()> + Send + 'static) -> (Kill, String) {
    let (child, addr) = mock::private_bus().expect("dbus-daemon");
    let stop = Arc::new(AtomicBool::new(false));
    let (a, s) = (addr.clone(), stop.clone());
    std::thread::spawn(move || {
        let _ = f(a, s);
    });
    let mut c = Conn::open(&addr).unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    while !c.has_owner(name) {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(20));
    }
    (Kill(child, stop), addr)
}

#[test]
fn waits_for_the_password_sensibly() {
    let dir = std::env::temp_dir().join(format!("lite-store-auth-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_var("XDG_RUNTIME_DIR", &dir);
    std::env::set_var("LITE_COMPOSITOR", "sway");
    std::env::set_var("LITE_STORE_NO_AGENT_SECS", "2");
    let gimp = vec!["gimp".to_string()];

    // A Lite session without an agent, and a PackageKit that waits for the
    // password forever: a clear error after the short wait, not a hang.
    let opts = mock::Options { stall: true, ..Default::default() };
    let (_bus, addr) = serve(backend::packagekit::NAME, move |a, s| mock::serve_packagekit(&a, opts, s));
    let mut b = PackageKit::new(Conn::open(&addr).unwrap()).unwrap();
    assert_eq!(agent::state(), agent::State::Missing);
    let t = Instant::now();
    let mut saw_cancel = false;
    let e = b
        .install(&gimp, &mut |p| {
            saw_cancel |= p.stage == Stage::Authorizing && p.can_cancel;
            true
        })
        .unwrap_err();
    assert_eq!(e.code, backend::NO_AGENT, "{e:?}");
    assert!(t.elapsed() < Duration::from_secs(8), "{:?}", t.elapsed());
    assert!(saw_cancel, "the wait for the password can be cancelled");

    // With an agent the wait goes on until the user cancels; the cancel is
    // seen although PackageKit says nothing meanwhile.
    agent::mark(&format!("{} unix-session", std::process::id()));
    assert_eq!(agent::state(), agent::State::Ready);
    let t = Instant::now();
    let e = b.install(&gimp, &mut |_| t.elapsed() < Duration::from_secs(3)).unwrap_err();
    assert!(e.cancelled && e.code.is_empty(), "{e:?}");
    assert!(t.elapsed() < Duration::from_secs(8));

    // polkit refuses at once (no agent): named as such, not "cancelled".
    agent::unmark(None);
    let opts = mock::Options { deny: true, ..Default::default() };
    let (_bus2, addr2) = serve(backend::packagekit::NAME, move |a, s| mock::serve_packagekit(&a, opts, s));
    let mut b2 = PackageKit::new(Conn::open(&addr2).unwrap()).unwrap();
    assert_eq!(b2.install(&gimp, &mut |_| true).unwrap_err().code, backend::NO_AGENT);
    agent::mark("other");
    let e = b2.install(&gimp, &mut |_| true).unwrap_err();
    assert!(e.cancelled && e.code.is_empty(), "{e:?}");

    // apk-polkit-rs is not called at all without an agent.
    agent::unmark(None);
    let opts = mock::Options { seconds: 0.2, ..Default::default() };
    let (_bus3, addr3) = serve(backend::apk::NAME, move |a, s| mock::serve_apk(&a, opts, s));
    let mut b3 = Apk::new(Conn::open(&addr3).unwrap(), dir.clone());
    assert_eq!(b3.install(&gimp, &mut |_| true).unwrap_err().code, backend::NO_AGENT);
    let _ = std::fs::remove_dir_all(&dir);
}
