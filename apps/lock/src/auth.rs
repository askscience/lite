//! Checking the user's password, from a static binary.
//!
//! PAM's modules are shared objects made for one C library: a static program cannot
//! load them, and a program linked with PAM runs only on the distribution it was
//! built for. Two programs that every distribution already has do the check instead,
//! each run as a child with the password on its standard input:
//!
//! 1. `unix_chkpwd`, the helper of PAM's own `pam_unix` (Linux-PAM installs it on
//!    Debian, Fedora and Alpine alike). It may read the shadow file and tells a user
//!    whether that user's own password is right, nothing else. This is what
//!    swaylock ends up running too.
//! 2. `su <user> -c true`, when the account is not in the local files (LDAP, SSSD,
//!    systemd-homed) or `unix_chkpwd` is missing: it goes through the
//!    distribution's PAM stack, or through BusyBox's own check on a system
//!    without PAM.
//!
//! polkit's helper, which lite-polkit-agent talks to, is no choice here: it only
//! answers for a request that polkit itself opened.
//!
//! The password is never logged, never on a command line, in the environment or in
//! a file, and its memory is overwritten after the check.

use std::io::Write;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const CHKPWD: [&str; 4] = ["/usr/sbin/unix_chkpwd", "/sbin/unix_chkpwd", "/usr/bin/unix_chkpwd", "/run/wrappers/bin/unix_chkpwd"];
const SU: [&str; 3] = ["/bin/su", "/usr/bin/su", "/run/wrappers/bin/su"];
/// A PAM stack may ask a server; past this the check has failed.
const LIMIT: Duration = Duration::from_secs(45);

/// `unix_chkpwd`'s exit status is a PAM code.
const PAM_SUCCESS: i32 = 0;
const PAM_AUTH_ERR: i32 = 7;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Right,
    Wrong,
    /// No program could check it.
    Failed,
}

/// A password that is overwritten when dropped.
pub struct Secret(Vec<u8>);

impl Secret {
    pub fn new(s: &str) -> Secret {
        // Room for the terminator: the buffer never moves.
        let mut v = Vec::with_capacity(s.len() + 1);
        v.extend_from_slice(s.as_bytes());
        Secret(v)
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        for b in self.0.iter_mut() {
            // SAFETY: a valid, exclusive reference.
            unsafe { std::ptr::write_volatile(b, 0) };
        }
        std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
    }
}

/// Who holds the session.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct User {
    pub name: String,
    /// The full name, or the name.
    pub display: String,
}

fn passwd_line(line: &str, uid: u32) -> Option<User> {
    let f: Vec<&str> = line.trim_end().split(':').collect();
    if f.len() < 7 || f[2].parse::<u32>() != Ok(uid) {
        return None;
    }
    let full = f[4].split(',').next().unwrap_or("").trim();
    Some(User { name: f[0].to_string(), display: if full.is_empty() { f[0] } else { full }.to_string() })
}

/// The user this process runs as: from `/etc/passwd`, else from the directory
/// `getent` knows (a static binary has no NSS modules either).
pub fn me() -> Option<User> {
    // SAFETY: getuid never fails.
    let uid = unsafe { libc::getuid() };
    if let Some(u) = std::fs::read_to_string("/etc/passwd").ok().and_then(|t| t.lines().find_map(|l| passwd_line(l, uid))) {
        return Some(u);
    }
    let out = Command::new("getent").args(["passwd", &uid.to_string()]).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    String::from_utf8_lossy(&out.stdout).lines().find_map(|l| passwd_line(l, uid))
}

/// The first of `paths` that runs with more rights than ours (setuid or setgid).
fn privileged<'a>(paths: &[&'a str]) -> Option<&'a str> {
    paths.iter().copied().find(|p| Path::new(p).metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o6000 != 0 && (m.uid() == 0 || m.gid() != 0)))
}

/// Set-id programs keep their rights only without `no_new_privs`.
fn may_gain() -> bool {
    // SAFETY: PR_GET_NO_NEW_PRIVS takes no pointers.
    unsafe { libc::prctl(libc::PR_GET_NO_NEW_PRIVS, 0, 0, 0, 0) != 1 }
}

/// Whether some program here can check a password: nothing locks without one.
pub fn available() -> bool {
    #[cfg(any(debug_assertions, feature = "test-password"))]
    if test_password().is_some() {
        return true;
    }
    may_gain() && (privileged(&CHKPWD).is_some() || privileged(&SU).is_some())
}

/// Debug builds only: the password the tests type, so that no real one is needed.
#[cfg(any(debug_assertions, feature = "test-password"))]
fn test_password() -> Option<String> {
    std::env::var("LITE_LOCK_TEST_PASSWORD").ok()
}

/// Checks `pw` for `user` (this process's own). Blocks: call it on a thread.
pub fn check(user: &str, mut pw: Secret) -> Verdict {
    #[cfg(any(debug_assertions, feature = "test-password"))]
    if let Some(t) = test_password() {
        std::thread::sleep(Duration::from_millis(150));
        return if t.as_bytes() == pw.0 { Verdict::Right } else { Verdict::Wrong };
    }
    // Both programs read one line or one string.
    if pw.0.iter().any(|b| matches!(b, 0 | b'\n')) {
        return Verdict::Wrong;
    }
    pw.0.push(0);
    if let Some(p) = privileged(&CHKPWD) {
        match run(p, &[user, "nullok"], &pw.0) {
            Some(PAM_SUCCESS) => return Verdict::Right,
            Some(PAM_AUTH_ERR) => return Verdict::Wrong,
            // Not a local account, or the helper could not tell: ask su.
            _ => {}
        }
    }
    let Some(p) = privileged(&SU) else { return Verdict::Failed };
    if let Some(end) = pw.0.last_mut() {
        *end = b'\n';
    }
    match run(p, &["-c", "true", user], &pw.0) {
        Some(0) => Verdict::Right,
        Some(_) => Verdict::Wrong,
        None => Verdict::Failed,
    }
}

/// Runs `program` with `input` on a pipe; its exit status, `None` when it did not
/// run, was killed or took too long.
fn run(program: &str, args: &[&str], input: &[u8]) -> Option<i32> {
    let mut cmd = Command::new(program);
    cmd.args(args).env_clear().env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin").env("LANG", "C").current_dir("/");
    cmd.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null());
    // SAFETY: setsid is async-signal-safe. Without a terminal su reads its input.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let mut child = cmd.spawn().ok()?;
    // Closed at once: a second question gets no answer.
    let _ = child.stdin.take()?.write_all(input);
    let until = Instant::now() + LIMIT;
    loop {
        match child.try_wait() {
            Ok(Some(s)) => return s.code(),
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(15)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passwd_lines() {
        let l = "ada:x:1000:1000:Ada Lovelace,,,:/home/ada:/bin/sh";
        assert_eq!(passwd_line(l, 1000), Some(User { name: "ada".into(), display: "Ada Lovelace".into() }));
        assert_eq!(passwd_line(l, 1001), None);
        assert_eq!(passwd_line("bob:x:5:5::/:/bin/sh", 5).unwrap().display, "bob");
        assert_eq!(passwd_line("broken:x:5", 5), None);
    }

    #[test]
    fn a_child_gets_the_input_and_gives_its_status() {
        assert_eq!(run("/bin/sh", &["-c", "read -r x; [ \"$x\" = 'pà ss' ]"], "pà ss\n".as_bytes()), Some(0));
        assert_eq!(run("/bin/sh", &["-c", "exit 7"], b""), Some(PAM_AUTH_ERR));
        assert_eq!(run("/no/such/program", &[], b""), None);
        // Killed: no answer, so no unlock.
        assert_eq!(run("/bin/sh", &["-c", "kill -9 $$"], b""), None);
    }

    #[test]
    fn only_set_id_programs_are_trusted() {
        assert_eq!(privileged(&["/bin/sh", "/etc/passwd", "/no/such"]), None);
    }

    #[test]
    fn a_password_with_a_line_end_is_refused() {
        assert_eq!(check("nobody", Secret::new("a\nb")), Verdict::Wrong);
    }
}
