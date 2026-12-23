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
//!    systemd-homed): it goes through the distribution's PAM stack. On a system with
//!    BusyBox's `su` that one also stands in for a missing `unix_chkpwd`; PAM's cannot,
//!    for its pam_unix runs the same helper.
//!
//! polkit's helper, which lite-polkit-agent talks to, is no choice here: it only
//! answers for a request that polkit itself opened.
//!
//! The password is never logged, never on a command line, in the environment or in
//! a file, and its memory is overwritten after the check.

use std::io::Write;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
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

/// Whether `user`'s password can be checked on this machine, tried out before
/// anything locks: a lock nobody can open is no protection. The reason when not.
///
/// Nothing here is a login attempt, so nothing counts against the user and nothing
/// waits: `unix_chkpwd` is asked for the account's expiry, which it has to read the
/// same shadow entry for, and `su`'s PAM files are read instead of tried.
pub fn ready(user: &str) -> Result<(), String> {
    #[cfg(any(debug_assertions, feature = "test-password"))]
    if test_password().is_some() {
        return Ok(());
    }
    if !may_gain() {
        return Err("this session may not run set-id programs (no_new_privs)".into());
    }
    if has_no_password(user) {
        return Err(format!("the account {user} is locked or has no password"));
    }
    let first = match privileged(&CHKPWD) {
        None => "unix_chkpwd is missing or not set-id".to_string(),
        Some(p) => match run(p, &[user, "chkexpiry"], b"") {
            Some(s) if READ_THE_ACCOUNT.contains(&s) => return Ok(()),
            Some(s) => format!("{p} does not work for {user} (status {s})"),
            None => format!("{p} does not run"),
        },
    };
    su_ready(privileged(&SU), local(user)).map_err(|second| format!("{first}; {second}"))
}

/// What `unix_chkpwd user chkexpiry` ends with when it could read the account: all is
/// well, the password has to be changed, the account or the password has expired. The
/// password itself is still checked as before.
const READ_THE_ACCOUNT: [i32; 4] = [PAM_SUCCESS, 12, 13, 27];

/// `passwd -S` of one's own account, where there is such a thing: `L` or `LK` is one
/// that no password opens (made for keys or an automatic login).
fn has_no_password(user: &str) -> bool {
    let out = Command::new("passwd").args(["-S", user]).env_clear().env("PATH", "/usr/bin:/bin").env("LANG", "C").stdin(Stdio::null()).stderr(Stdio::null()).output();
    out.is_ok_and(|o| o.status.success() && locked_status(&String::from_utf8_lossy(&o.stdout), user))
}

fn locked_status(line: &str, user: &str) -> bool {
    let mut w = line.split_whitespace();
    w.next() == Some(user) && matches!(w.next(), Some("L" | "LK"))
}

/// Whether the account is in the machine's own files, not in a directory.
fn local(user: &str) -> bool {
    std::fs::read_to_string("/etc/passwd").is_ok_and(|t| t.lines().any(|l| l.split(':').next() == Some(user)))
}

fn su_ready(su: Option<&str>, local: bool) -> Result<(), String> {
    let p = su.ok_or("su is missing or not set-id")?;
    let real = std::fs::canonicalize(p).unwrap_or_else(|_| p.into());
    // BusyBox's own reads the shadow file itself and knows no PAM.
    if real.file_name().is_some_and(|n| ["busybox", "bbsuid"].iter().any(|b| n.to_string_lossy().starts_with(b))) {
        return Ok(());
    }
    // PAM's su asks pam_unix for a local account, and that asks the same unix_chkpwd that
    // has just failed (Linux-PAM 1.6 on, seen on Debian 13): no right password passes.
    if local {
        return Err("su checks a local account through unix_chkpwd too".into());
    }
    // 126 and 127: a library or the loader is gone.
    if !matches!(run(p, &["--version"], b""), Some(s) if s < 126) {
        return Err(format!("{p} does not run"));
    }
    pam_ready("su", &PAM_FILES.map(Path::new), &module_folders())
}

const PAM_FILES: [&str; 3] = ["/etc/pam.d", "/usr/lib/pam.d", "/usr/share/pam.d"];
/// Modules that never look at a password, and pam_unix, which does not know an account
/// that is not local.
const NO_PASSWORD: [&str; 8] = ["pam_unix", "pam_rootok", "pam_deny", "pam_warn", "pam_env", "pam_faildelay", "pam_wheel", "pam_nologin"];

fn module_folders() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = ["/lib/security", "/lib64/security", "/usr/lib/security", "/usr/lib64/security"].map(PathBuf::from).into();
    // Debian's have the machine's name between.
    for top in ["/usr/lib", "/lib"] {
        v.extend(std::fs::read_dir(top).into_iter().flatten().flatten().map(|e| e.path().join("security")).filter(|p| p.is_dir()));
    }
    v
}

/// Whether the PAM service `name` can ask for a password: its file is there, so are
/// the files it includes and the modules they name, and one of them checks passwords.
fn pam_ready(name: &str, files: &[&Path], modules: &[PathBuf]) -> Result<(), String> {
    let mut checks = 0;
    pam_walk(name, files, modules, 0, &mut checks)?;
    if checks == 0 {
        return Err(format!("PAM's {name} has nothing that checks a password"));
    }
    Ok(())
}

fn pam_walk(name: &str, files: &[&Path], modules: &[PathBuf], depth: u8, checks: &mut u32) -> Result<(), String> {
    if depth > 8 {
        return Err(format!("PAM's {name} includes itself"));
    }
    let text = files.iter().find_map(|d| std::fs::read_to_string(d.join(name)).ok()).ok_or_else(|| format!("PAM's {name} is missing"))?;
    for line in text.replace("\\\n", " ").lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if let Some(other) = line.strip_prefix("@include") {
            pam_walk(other.trim(), files, modules, depth + 1, checks)?;
            continue;
        }
        let (kind, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        // A dash: the module may be missing.
        let (kind, may_miss) = kind.strip_prefix('-').map_or((kind, false), |k| (k, true));
        if !kind.eq_ignore_ascii_case("auth") {
            continue;
        }
        let rest = rest.trim_start();
        // The control is one word, or several in brackets.
        let (control, rest) = match rest.strip_prefix('[').and_then(|r| r.split_once(']')) {
            Some((_, r)) => ("", r),
            None => rest.split_once(char::is_whitespace).unwrap_or((rest, "")),
        };
        let what = rest.split_whitespace().next().unwrap_or("");
        if matches!(control, "include" | "substack") {
            pam_walk(what, files, modules, depth + 1, checks)?;
            continue;
        }
        let there = if what.starts_with('/') { Path::new(what).is_file() } else { modules.iter().any(|d| d.join(what).is_file()) };
        if !there && !may_miss {
            return Err(format!("PAM's {name} names {what}, which is missing"));
        }
        let base = what.rsplit('/').next().unwrap_or(what);
        if there && !NO_PASSWORD.contains(&base.trim_end_matches(".so")) {
            *checks += 1;
        }
    }
    Ok(())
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
    fn a_locked_account_is_known() {
        assert!(locked_status("ada L 2026-01-01 0 99999 7 -1\n", "ada") && locked_status("ada LK 2026-01-01", "ada"));
        assert!(!locked_status("ada P 2026-01-01 0 99999 7 -1", "ada") && !locked_status("ada NP", "ada") && !locked_status("bob L", "ada") && !locked_status("", "ada"));
    }

    /// Files like Debian's, Fedora's and broken ones, in a folder of the test's own.
    #[test]
    fn a_broken_pam_file_is_noticed() {
        let d = std::env::temp_dir().join(format!("lite-lock-pam-{}", std::process::id()));
        let (etc, lib) = (d.join("etc"), d.join("lib"));
        std::fs::create_dir_all(&etc).unwrap();
        std::fs::create_dir_all(&lib).unwrap();
        for m in ["pam_unix.so", "pam_sss.so", "pam_rootok.so", "pam_deny.so", "pam_env.so"] {
            std::fs::write(lib.join(m), "").unwrap();
        }
        let put = |n: &str, t: &str| std::fs::write(etc.join(n), t).unwrap();
        let ask = |n: &str| pam_ready(n, &[&etc], std::slice::from_ref(&lib));
        put("common-auth", "# all\nauth\t[success=2 default=ignore]\tpam_unix.so nullok\nauth\t[success=1 default=ignore]\tpam_sss.so use_first_pass\nauth requisite pam_deny.so\n");
        put("debian", "auth sufficient pam_rootok.so\n@include common-auth\nsession required pam_not_here.so\n");
        put("system-auth", "auth required pam_env.so\n-auth sufficient pam_gone.so\nauth sufficient \\\n  pam_sss.so\n");
        put("fedora", "auth sufficient pam_rootok.so\nauth substack system-auth\n");
        assert_eq!((ask("debian"), ask("fedora")), (Ok(()), Ok(())));
        put("gone", "auth include not-a-file\n");
        put("module", "auth required pam_unix.so\nauth required pam_gone.so\n");
        put("unix", "auth required pam_unix.so\n");
        put("deny", "auth sufficient pam_rootok.so\nauth required pam_deny.so\n");
        put("empty", "");
        put("round", "@include round\n");
        for (n, why) in [("nothing", "nothing is missing"), ("gone", "not-a-file is missing"), ("module", "pam_gone.so"), ("deny", "checks a password"), ("unix", "checks a password"), ("empty", "checks a password"), ("round", "includes itself")] {
            let e = ask(n).unwrap_err();
            assert!(e.contains(why), "{n}: {e}");
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_password_with_a_line_end_is_refused() {
        assert_eq!(check("nobody", Secret::new("a\nb")), Verdict::Wrong);
    }
}
