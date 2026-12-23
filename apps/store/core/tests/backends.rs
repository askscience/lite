//! The package backends against the test doubles on a private bus: nothing
//! real is installed, removed or refreshed.

use std::process::Child;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use lite_store_core::backend::{apk::Apk, packagekit::PackageKit, Backend, Progress, Stage};
use lite_store_core::bus::Conn;
use lite_store_core::mock::{self, Options};

struct Bus {
    child: Child,
    addr: String,
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
}

impl Bus {
    fn new() -> Bus {
        let (child, addr) = mock::private_bus().expect("dbus-daemon");
        Bus { child, addr, stop: Arc::new(AtomicBool::new(false)), threads: Vec::new() }
    }

    fn serve(&mut self, name: &str, f: impl FnOnce(String, Arc<AtomicBool>) -> std::io::Result<()> + Send + 'static) {
        let (a, s) = (self.addr.clone(), self.stop.clone());
        self.threads.push(std::thread::spawn(move || f(a, s).expect("mock service")));
        let mut c = Conn::open(&self.addr).unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        while !c.has_owner(name) {
            assert!(Instant::now() < until, "{name} never appeared");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn packagekit(opts: Options) -> (Bus, PackageKit) {
    let mut bus = Bus::new();
    bus.serve(lite_store_core::backend::packagekit::NAME, move |a, s| mock::serve_packagekit(&a, opts, s));
    let b = PackageKit::new(Conn::open(&bus.addr).unwrap()).unwrap();
    (bus, b)
}

fn names(v: &[String]) -> Vec<String> {
    v.to_vec()
}

#[test]
fn packagekit_reads() {
    let (_bus, mut b) = packagekit(Options { seconds: 0.2, deny: false, ..Default::default() });
    assert!(b.describe().contains("PackageKit 1.3"), "{}", b.describe());
    let inst = b.installed().unwrap();
    assert_eq!(inst.get("inkscape").map(String::as_str), Some("1.2.2-2"));
    assert!(!inst.contains_key("gimp"));
    let up = b.updates().unwrap();
    assert_eq!(up.len(), 1);
    assert_eq!((up[0].name.as_str(), up[0].to.as_str()), ("inkscape", "1.3.2-1"));
    let found = b.search("image").unwrap();
    assert!(found.iter().any(|p| p.name == "gimp" && !p.installed), "{found:?}");
    let d = b.details(&names(&["gimp".into()])).unwrap();
    assert_eq!(d.len(), 1);
    assert_eq!(d[0].size, 21_400_000);
    assert_eq!(d[0].installed_size, 64_200_000);
    assert_eq!(d[0].version, "2.10.38-1");
}

#[test]
fn packagekit_installs_with_progress() {
    let (_bus, mut b) = packagekit(Options { seconds: 0.6, deny: false, ..Default::default() });
    let mut seen: Vec<Progress> = Vec::new();
    b.install(&names(&["gimp".into()]), &mut |p| {
        seen.push(p.clone());
        true
    })
    .unwrap();
    assert!(seen.iter().any(|p| p.percent.is_some_and(|x| x > 0 && x < 100)), "{seen:?}");
    assert!(seen.iter().any(|p| p.can_cancel));
    assert!(b.installed().unwrap().contains_key("gimp"));
    b.remove(&names(&["gimp".into()]), &mut |_| true).unwrap();
    assert!(!b.installed().unwrap().contains_key("gimp"));
    b.update(&[], &mut |_| true).unwrap();
    assert_eq!(b.installed().unwrap().get("inkscape").map(String::as_str), Some("1.3.2-1"));
    assert!(b.updates().unwrap().is_empty());
    b.refresh(&mut |_| true).unwrap();
}

/// The list names a package its repository no longer has (dnf keeps it for two
/// days): the store fetches the list again and installs, without an error.
#[test]
fn packagekit_refreshes_a_stale_list() {
    let (_bus, mut b) = packagekit(Options { seconds: 0.2, stale: true, ..Default::default() });
    let mut refreshed = false;
    b.install(&names(&["gimp".into()]), &mut |p| {
        refreshed |= p.stage == Stage::Refreshing;
        true
    })
    .unwrap();
    assert!(refreshed);
    assert!(b.installed().unwrap().contains_key("gimp"));
}

#[test]
fn packagekit_cancels() {
    let (_bus, mut b) = packagekit(Options { seconds: 5.0, deny: false, ..Default::default() });
    let start = Instant::now();
    let r = b.install(&names(&["gimp".into()]), &mut |p| !(p.percent.is_some_and(|x| x >= 5) && p.can_cancel));
    let e = r.unwrap_err();
    assert!(e.cancelled, "{e:?}");
    assert!(start.elapsed() < Duration::from_secs(4));
    assert!(!b.installed().unwrap().contains_key("gimp"));
}

#[test]
fn packagekit_denied() {
    let (_bus, mut b) = packagekit(Options { seconds: 0.2, deny: true, ..Default::default() });
    let e = b.install(&names(&["gimp".into()]), &mut |_| true).unwrap_err();
    assert!(e.cancelled, "a refused password counts as cancelled: {e:?}");
}

#[test]
fn apk_changes_and_reads() {
    let mut bus = Bus::new();
    let opts = Options { seconds: 0.4, deny: false, ..Default::default() };
    bus.serve(lite_store_core::backend::apk::NAME, move |a, s| mock::serve_apk(&a, opts, s));
    let root = std::env::temp_dir().join(format!("lite-store-apk-{}", std::process::id()));
    std::fs::create_dir_all(root.join("lib/apk/db")).unwrap();
    std::fs::write(root.join("lib/apk/db/installed"), "P:inkscape\nV:1.2.2-r2\nT:Vector graphics editor\n\nP:htop\nV:3.3.0-r0\nT:Interactive process viewer\n\n").unwrap();
    let mut b = Apk::new(Conn::open(&bus.addr).unwrap(), root.clone());
    let inst = b.installed().unwrap();
    assert_eq!(inst.get("inkscape").map(String::as_str), Some("1.2.2-r2"));
    let up = b.updates().unwrap();
    assert_eq!(up.len(), 1);
    assert_eq!(up[0].to, "1.3.2-1");
    let d = b.details(&names(&["gimp".into()])).unwrap();
    assert_eq!(d[0].size, 21_400_000);
    let mut pcts = Vec::new();
    b.install(&names(&["gimp".into()]), &mut |p| {
        pcts.push(p.percent);
        true
    })
    .unwrap();
    assert!(pcts.iter().any(|p| p.is_some_and(|x| x > 0 && x < 100)), "{pcts:?}");
    b.remove(&names(&["gimp".into()]), &mut |_| true).unwrap();
    b.update(&[], &mut |_| true).unwrap();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn apk_denied() {
    let mut bus = Bus::new();
    let opts = Options { seconds: 0.2, deny: true, ..Default::default() };
    bus.serve(lite_store_core::backend::apk::NAME, move |a, s| mock::serve_apk(&a, opts, s));
    let mut b = Apk::new(Conn::open(&bus.addr).unwrap(), std::env::temp_dir());
    let e = b.install(&names(&["gimp".into()]), &mut |_| true).unwrap_err();
    assert!(e.cancelled, "{e:?}");
}
