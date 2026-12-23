//! `lite-store-mock`: the test doubles of `lite_store_core::mock` as a
//! program, for the tests and the screenshots. Never packaged.
//!
//! ```sh
//! lite-store-mock bus                          # start a private bus, print its address, keep it running
//! lite-store-mock packagekit ADDR [SECONDS] [deny|stall]   # stall: changes wait for the password forever
//! lite-store-mock apk ADDR [SECONDS] [deny]
//! lite-store-mock polkit ADDR
//! lite-store-mock begin-auth ADDR [ACTION] [MESSAGE]   # call the registered agent; prints ok or the error
//! lite-store-mock fake-helper USER             # polkit-agent-helper-1's protocol; the password is "secret"
//! ```

use std::io::{BufRead, Write};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

use lite_store_core::mock::{self, Options};

fn opts(args: &[String]) -> Options {
    Options { seconds: args.get(3).and_then(|s| s.parse().ok()).unwrap_or(4.0), deny: args.iter().any(|a| a == "deny"), stall: args.iter().any(|a| a == "stall"), stale: args.iter().any(|a| a == "stale") }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let addr = args.get(2).cloned().unwrap_or_default();
    let stop = Arc::new(AtomicBool::new(false));
    let r = match args.get(1).map(String::as_str) {
        Some("bus") => match mock::private_bus() {
            Ok((mut child, a)) => {
                println!("{a}");
                let _ = std::io::stdout().flush();
                let _ = child.wait();
                Ok(())
            }
            Err(e) => Err(e),
        },
        Some("packagekit") => mock::serve_packagekit(&addr, opts(&args), stop),
        Some("apk") => mock::serve_apk(&addr, opts(&args), stop),
        Some("polkit") => mock::serve_polkit(&addr, stop),
        Some("begin-auth") => {
            let action = args.get(3).map(String::as_str).unwrap_or("org.freedesktop.packagekit.package-install");
            let message = args.get(4).map(String::as_str).unwrap_or("Authentication is required to install software");
            // SAFETY: getuid has no preconditions.
            let uid = unsafe { libc::getuid() };
            match mock::begin_auth(&addr, action, message, &[uid, 0], "mock-cookie", Duration::from_secs(600)) {
                Ok(()) => println!("ok"),
                Err(e) => println!("{e}"),
            }
            Ok(())
        }
        Some("fake-helper") => {
            fake_helper();
            Ok(())
        }
        _ => {
            eprintln!("usage: lite-store-mock bus | packagekit ADDR [SECONDS] [deny] | apk ADDR [SECONDS] [deny] | polkit ADDR | begin-auth ADDR | fake-helper USER");
            std::process::exit(2);
        }
    };
    if let Err(e) = r {
        eprintln!("lite-store-mock: {e}");
        std::process::exit(1);
    }
}

/// Speaks polkit-agent-helper-1's protocol: the cookie on the first line, one
/// password prompt, SUCCESS for "secret".
fn fake_helper() {
    let stdin = std::io::stdin();
    let mut lines = stdin.lock().lines();
    let cookie = lines.next().and_then(Result::ok).unwrap_or_default();
    let mut out = std::io::stdout();
    if cookie.is_empty() {
        let _ = writeln!(out, "FAILURE");
        return;
    }
    let _ = writeln!(out, "PAM_PROMPT_ECHO_OFF Password: ");
    let _ = out.flush();
    let pw = lines.next().and_then(Result::ok).unwrap_or_default();
    if pw == "secret" {
        let _ = writeln!(out, "SUCCESS");
    } else {
        let _ = writeln!(out, "PAM_ERROR_MSG Authentication failure");
        let _ = writeln!(out, "FAILURE");
    }
    let _ = out.flush();
}
