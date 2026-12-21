//! The agent against a mock polkit authority on a private bus, with a
//! stand-in for the dialog (`LITE_POLKIT_DIALOG`): registration, an answer,
//! a refusal, a request withdrawn by polkit, and callers that are not polkit.

use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use lite_store_core::bus::{Conn, Value};
use lite_store_core::mock;

struct Kill(Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn answers_polkit() {
    let dir = std::env::temp_dir().join(format!("lite-polkit-agent-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("etc")).unwrap();
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    std::fs::write(dir.join("etc/passwd"), format!("root:x:0:0:root:/root:/bin/sh\nme:x:{uid}:{uid}:Me Myself:/home/me:/bin/sh\n")).unwrap();
    std::fs::write(dir.join("etc/group"), "root:x:0:\n").unwrap();
    // The dialog's stand-in: the cookie says what the user does.
    let dialog = dir.join("dialog");
    std::fs::write(
        &dialog,
        "#!/bin/sh\nread -r req\ncase \"$req\" in\n  *'\"cookie\":\"ok-'*) exit 0 ;;\n  *'\"cookie\":\"wait-'*) sleep 30; exit 0 ;;\n  *) exit 1 ;;\nesac\n",
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&dialog, std::fs::Permissions::from_mode(0o755)).unwrap();

    let (bus_child, addr) = mock::private_bus().expect("dbus-daemon");
    let _bus = Kill(bus_child);
    let stop = Arc::new(AtomicBool::new(false));
    let (a, s) = (addr.clone(), stop.clone());
    let authority = std::thread::spawn(move || mock::serve_polkit(&a, s).unwrap());
    let mut c = Conn::open(&addr).unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    while !c.has_owner(mock::POLKIT) {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(20));
    }

    let agent = Kill(
        Command::new(env!("CARGO_BIN_EXE_lite-polkit-agent"))
            .env("DBUS_SYSTEM_BUS_ADDRESS", &addr)
            .env("LITE_POLKIT_DIALOG", &dialog)
            .env("LITE_POLKIT_ROOT", &dir)
            .env("XDG_SESSION_ID", "c7")
            .spawn()
            .unwrap(),
    );
    // Registered, for the login session.
    let until = Instant::now() + Duration::from_secs(10);
    let info = loop {
        if let Ok(r) = c.call(mock::POLKIT, mock::AUTHORITY_PATH, mock::MOCK_IFACE, "Agent", vec![]) {
            break r;
        }
        assert!(Instant::now() < until, "the agent never registered");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(info[1].as_str(), Some("/org/lite/PolicyKit1/AuthenticationAgent"));
    assert_eq!(info[2].as_str(), Some("unix-session"));
    let agent_name = info[0].as_str().unwrap().to_string();

    let long = Duration::from_secs(20);
    assert_eq!(mock::begin_auth(&addr, "org.example.install", "Install?", &[uid], "ok-1", long), Ok(()));
    assert_eq!(mock::begin_auth(&addr, "org.example.install", "Install?", &[uid], "no-1", long), Err("org.freedesktop.PolicyKit1.Error.Cancelled".into()));
    // Nobody on this system can answer.
    let e = mock::begin_auth(&addr, "org.example.install", "Install?", &[4_000_000], "ok-2", long).unwrap_err();
    assert_eq!(e, "org.freedesktop.PolicyKit1.Error.Failed");

    // polkit withdraws a request while its dialog is open.
    let a2 = addr.clone();
    let t = Instant::now();
    let waiting = std::thread::spawn(move || mock::begin_auth(&a2, "org.example.install", "Install?", &[uid], "wait-1", Duration::from_secs(20)));
    std::thread::sleep(Duration::from_millis(600));
    mock::cancel_auth(&addr, "wait-1").unwrap();
    assert_eq!(waiting.join().unwrap(), Err("org.freedesktop.PolicyKit1.Error.Cancelled".into()));
    assert!(t.elapsed() < Duration::from_secs(10));

    // Anyone else is refused.
    let details = Value::Array(lite_store_core::bus::Ty::Entry(Box::new(lite_store_core::bus::Ty::Str), Box::new(lite_store_core::bus::Ty::Str)), vec![]);
    let ids = Value::Array(lite_store_core::bus::Ty::Struct(vec![lite_store_core::bus::Ty::Str, lite_store_core::bus::Ty::Array(Box::new(lite_store_core::bus::Ty::Entry(Box::new(lite_store_core::bus::Ty::Str), Box::new(lite_store_core::bus::Ty::Var))))]), vec![]);
    let e = c
        .call(&agent_name, "/org/lite/PolicyKit1/AuthenticationAgent", "org.freedesktop.PolicyKit1.AuthenticationAgent", "BeginAuthentication", vec![Value::str("a"), Value::str("m"), Value::str("i"), details, Value::str("ok-3"), ids])
        .unwrap_err();
    assert_eq!(e.name, "org.freedesktop.DBus.Error.AccessDenied");

    drop(agent);
    stop.store(true, Ordering::Relaxed);
    let _ = authority.join();
    let _ = std::fs::remove_dir_all(&dir);
}
