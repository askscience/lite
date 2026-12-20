//! Which processes may be ended from the monitor. Enforced here, on the
//! server, for the window and the assistant alike: the window only greys
//! out what this module would refuse anyway.
//!
//! Refused: PID 1 and kernel threads, other users' and root's processes,
//! the monitor itself, every ancestor of it (the LiteAura server, the
//! session script, the user's systemd), the session leader, LiteAura's own
//! programs (the kiosk shell, the server, plugin processes), Lite's shell
//! (the bar, the dock, the panels, the session script) and the
//! display/session services a desktop cannot live without.

use std::collections::HashSet;

/// What the guard needs to know about the target.
#[derive(Debug, Clone, Default)]
pub struct Target {
    pub pid: i32,
    pub ppid: i32,
    pub name: String,
    pub cmd: String,
    pub exe: Option<String>,
    pub uid: u32,
}

/// What the guard needs to know about us and the caller.
#[derive(Debug, Clone, Default)]
pub struct GuardCtx {
    pub own_pid: i32,
    /// Every ancestor of the monitor process, up to PID 1.
    pub ancestors: HashSet<i32>,
    /// The leader of the monitor's session (the login session).
    pub session_leader: i32,
    /// The LiteAura server executable (`SHINY_HOST_EXE`).
    pub host_exe: Option<String>,
    /// The uid the caller acts as.
    pub caller_uid: u32,
}

const LITEAURA: &[&str] = &["shiny", "liteaura", "liteaura-mac", "shiny-server-mode", "shiny-session", "shiny-greeter"];

/// Lite's own shell: the session script and the parts the sway config starts.
/// Lite apps in windows (lite-tasks, ...) may be ended like any program.
const LITE_SHELL: &[&str] = &[
    "lite-session", "lite-background", "lite-bar", "lite-dock", "lite-launcher", "lite-quick", "lite-power",
    "lite-settings", "lite-theme", "lite-widgets", "lite-greeter",
];

const SESSION: &[&str] = &[
    "systemd", "init", "dbus-daemon", "dbus-broker", "dbus-broker-launch", "Xorg", "Xwayland", "X", "cage", "weston",
    "kwin_wayland", "kwin_x11", "gnome-shell", "mutter", "sway", "labwc", "wayfire", "Hyprland", "gdm", "gdm3", "sddm",
    "lightdm", "greetd", "login", "sshd", "agetty", "polkitd", "logind", "systemd-logind",
];

fn base(s: &str) -> &str {
    s.rsplit('/').next().unwrap_or(s)
}

/// Is this one of LiteAura's own programs?
pub fn is_liteaura(t: &Target, host_exe: Option<&str>) -> bool {
    let argv0 = base(t.cmd.split_whitespace().next().unwrap_or(""));
    let exe = t.exe.as_deref().map(|e| e.trim_end_matches(" (deleted)"));
    if let (Some(exe), Some(host)) = (exe, host_exe) {
        if exe == host {
            return true;
        }
    }
    let names = [t.name.as_str(), argv0, exe.map(base).unwrap_or("")];
    names.iter().any(|n| {
        !n.is_empty() && (LITEAURA.contains(n) || LITE_SHELL.contains(n) || n.starts_with("shiny-plugin") || n.starts_with("liteaura"))
    })
}

/// `Ok` when the target may be signalled; otherwise a short reason code
/// (also the window's catalogue key and the assistant's explanation).
pub fn check(t: &Target, g: &GuardCtx) -> Result<(), &'static str> {
    if t.pid <= 2 {
        return Err("system");
    }
    if t.ppid == 2 || t.ppid == 0 {
        return Err("kernel");
    }
    if t.pid == g.own_pid {
        return Err("liteaura");
    }
    if g.ancestors.contains(&t.pid) {
        return Err("liteaura");
    }
    if is_liteaura(t, g.host_exe.as_deref()) {
        return Err("liteaura");
    }
    if t.pid == g.session_leader {
        return Err("session");
    }
    if SESSION.contains(&t.name.as_str()) || SESSION.contains(&base(t.exe.as_deref().unwrap_or(""))) {
        return Err("session");
    }
    if t.uid == 0 {
        return Err("root");
    }
    if t.uid != g.caller_uid {
        return Err("other_user");
    }
    Ok(())
}

/// Human explanation for the assistant.
pub fn explain(code: &str) -> &'static str {
    match code {
        "system" => "PID 1 and the kernel's own processes cannot be ended",
        "kernel" => "this is a kernel thread",
        "liteaura" => "this is part of LiteAura itself (the server, the kiosk shell, a plugin or the session that runs them)",
        "session" => "this process keeps the desktop session alive",
        "root" => "this is a system process (root)",
        "other_user" => "this process belongs to another user",
        "gone" => "the process has already exited",
        _ => "this process cannot be ended",
    }
}

/// The live context: our ancestors from `/proc`, our session, the host
/// executable, and the uid the caller acts as (`caller_uid`, or ours).
pub fn live_ctx(caller_uid: Option<u32>) -> GuardCtx {
    let own_pid = std::process::id() as i32;
    let mut ancestors = HashSet::new();
    let mut cur = own_pid;
    for _ in 0..64 {
        let Some(st) = crate::procs::read_stat(cur) else { break };
        if st.ppid <= 0 {
            break;
        }
        ancestors.insert(st.ppid);
        cur = st.ppid;
    }
    // SAFETY: getsid(0) and geteuid() have no preconditions.
    let session_leader = unsafe { libc::getsid(0) };
    let euid = unsafe { libc::geteuid() };
    let host_exe = std::env::var("SHINY_HOST_EXE").ok().and_then(|p| {
        std::fs::canonicalize(&p).ok().map(|c| c.to_string_lossy().to_string()).or(Some(p))
    });
    GuardCtx { own_pid, ancestors, session_leader, host_exe, caller_uid: caller_uid.unwrap_or(euid) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> GuardCtx {
        GuardCtx {
            own_pid: 500,
            ancestors: [400, 300, 1].into_iter().collect(),
            session_leader: 300,
            host_exe: Some("/usr/bin/shiny".into()),
            caller_uid: 1000,
        }
    }

    fn t(pid: i32, name: &str, uid: u32) -> Target {
        Target { pid, ppid: 999, name: name.into(), cmd: format!("/usr/bin/{name} --x"), exe: Some(format!("/usr/bin/{name}")), uid }
    }

    #[test]
    fn ordinary_user_process_is_allowed() {
        assert_eq!(check(&t(4242, "firefox", 1000), &ctx()), Ok(()));
    }

    #[test]
    fn refuses_what_must_live() {
        let g = ctx();
        assert_eq!(check(&t(1, "systemd", 0), &g), Err("system"));
        assert_eq!(check(&Target { ppid: 2, ..t(77, "kworker/0:1", 0) }, &g), Err("kernel"));
        assert_eq!(check(&t(500, "shiny-plugin-monitor", 1000), &g), Err("liteaura"));
        assert_eq!(check(&t(400, "whatever", 1000), &g), Err("liteaura"));
        assert_eq!(check(&t(300, "bash", 1000), &g), Err("liteaura"));
        assert_eq!(check(&t(4000, "liteaura", 1000), &g), Err("liteaura"));
        assert_eq!(check(&t(4001, "shiny-plugin-mail", 1000), &g), Err("liteaura"));
        let mut renamed = t(4002, "server", 1000);
        renamed.exe = Some("/usr/bin/shiny".into());
        assert_eq!(check(&renamed, &g), Err("liteaura"));
        assert_eq!(check(&t(4007, "lite-bar", 1000), &g), Err("liteaura"));
        assert_eq!(check(&t(4008, "lite-tasks", 1000), &g), Ok(()));
        assert_eq!(check(&t(4003, "Xorg", 1000), &g), Err("session"));
        assert_eq!(check(&t(4004, "sshd", 0), &g), Err("session"));
        assert_eq!(check(&t(4005, "cron", 0), &g), Err("root"));
        assert_eq!(check(&t(4006, "firefox", 1001), &g), Err("other_user"));
    }

    #[test]
    fn session_leader_not_in_ancestors_is_refused() {
        let mut g = ctx();
        g.ancestors.clear();
        assert_eq!(check(&t(300, "bash", 1000), &g), Err("session"));
    }
}
