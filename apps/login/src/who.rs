//! Who can log in and what they can start.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct User {
    pub name: String,
    /// The full name, or the name.
    pub display: String,
}

/// The accounts of people: uid 1000 and up, with a shell to log in to.
pub fn users(passwd: &str) -> Vec<User> {
    passwd
        .lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split(':').collect();
            let uid: u32 = f.get(2)?.parse().ok()?;
            let shell = f.get(6)?.rsplit('/').next().unwrap_or("");
            if !(1000..60000).contains(&uid) || matches!(shell, "nologin" | "false" | "") {
                return None;
            }
            let full = f[4].split(',').next().unwrap_or("").trim();
            Some(User { name: f[0].to_string(), display: if full.is_empty() { f[0] } else { full }.to_string() })
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    pub name: String,
    pub cmd: String,
    pub env: Vec<String>,
}

/// One `wayland-sessions` entry.
fn entry(text: &str) -> Option<Session> {
    let (mut name, mut cmd, mut desktop, mut hidden, mut inside) = (None, None, None, false, false);
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            inside = line == "[Desktop Entry]";
            continue;
        }
        let Some((k, v)) = line.split_once('=').filter(|_| inside) else { continue };
        match k.trim() {
            "Name" => name = Some(v.trim().to_string()),
            "Exec" => cmd = Some(v.trim().to_string()),
            "DesktopNames" => desktop = Some(v.trim().trim_end_matches(';').replace(';', ":")),
            "Hidden" | "NoDisplay" => hidden |= v.trim() == "true",
            _ => {}
        }
    }
    let mut env = vec!["XDG_SESSION_TYPE=wayland".to_string()];
    if let Some(d) = desktop.filter(|d| !d.is_empty()) {
        env.push(format!("XDG_CURRENT_DESKTOP={d}"));
    }
    (!hidden).then(|| Some(Session { name: name?, cmd: cmd?, env }))?
}

/// The command in `/etc/greetd/environments` first (`lite-session`), then the
/// system's Wayland sessions; each command once, under its entry's name.
pub fn sessions(environments: &str, entries: &[String]) -> Vec<Session> {
    let found: Vec<Session> = entries.iter().filter_map(|t| entry(t)).collect();
    let mut out: Vec<Session> = Vec::new();
    for cmd in environments.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        if !out.iter().any(|s| s.cmd == cmd) {
            out.push(found.iter().find(|s| s.cmd == cmd).cloned().unwrap_or_else(|| Session { name: cmd.to_string(), cmd: cmd.to_string(), env: Vec::new() }));
        }
    }
    for s in found {
        if !out.iter().any(|o| o.cmd == s.cmd) {
            out.push(s);
        }
    }
    if out.is_empty() {
        out.push(Session { name: "Lite".into(), cmd: "lite-session".into(), env: Vec::new() });
    }
    out
}

pub fn installed_sessions() -> Vec<Session> {
    let mut files: Vec<PathBuf> = ["/usr/local/share/wayland-sessions", "/usr/share/wayland-sessions"]
        .iter()
        .flat_map(|d| std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "desktop"))
        .collect();
    files.sort();
    let entries: Vec<String> = files.iter().filter_map(|p| std::fs::read_to_string(p).ok()).collect();
    sessions(&std::fs::read_to_string("/etc/greetd/environments").unwrap_or_default(), &entries)
}

/// Who logged in last and with what, kept in the greeter user's home where it has
/// one that can be written.
fn memory() -> Option<PathBuf> {
    Some(Path::new(&std::env::var_os("HOME")?).join(".cache/lite-login/last"))
}

pub fn last() -> (String, String) {
    let text = memory().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
    let mut l = text.lines();
    (l.next().unwrap_or("").to_string(), l.next().unwrap_or("").to_string())
}

pub fn remember(user: &str, cmd: &str) {
    let Some(p) = memory() else { return };
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(p, format!("{user}\n{cmd}\n"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_people_are_listed() {
        let p = "root:x:0:0:root:/root:/bin/sh\n_greetd:x:103:110::/var/lib/greetd:/usr/sbin/nologin\n\
                 ada:x:1000:1000:Ada Lovelace,,,:/home/ada:/bin/bash\nbob:x:1001:1001::/home/bob:/bin/ash\n\
                 nobody:x:65534:65534::/:/bin/sh\nsvc:x:1002:1002::/srv:/sbin/nologin\n";
        let u = users(p);
        assert_eq!(u.iter().map(|u| (u.name.as_str(), u.display.as_str())).collect::<Vec<_>>(), [("ada", "Ada Lovelace"), ("bob", "bob")]);
    }

    #[test]
    fn lite_first_and_each_command_once() {
        let lite = "[Desktop Entry]\nName=Lite\nExec=lite-session\nDesktopNames=Lite;sway\n".to_string();
        let sway = "[Desktop Entry]\nName=Sway\nExec=sway\n".to_string();
        let gone = "[Desktop Entry]\nName=Old\nExec=old\nHidden=true\n".to_string();
        let s = sessions("lite-session\n", &[sway, lite, gone]);
        assert_eq!(s.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["Lite", "Sway"]);
        assert_eq!(s[0].env, ["XDG_SESSION_TYPE=wayland", "XDG_CURRENT_DESKTOP=Lite:sway"]);
    }
}
