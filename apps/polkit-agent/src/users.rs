//! Who may answer a request: polkit names users (`unix-user`) and groups
//! (`unix-group`, the administrators' group of the distribution: wheel, sudo,
//! admin). Groups are opened up into their members from `/etc/passwd` and
//! `/etc/group`, read directly (a static program has no NSS).

use std::path::Path;

/// A user who can authenticate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct User {
    pub uid: u32,
    pub name: String,
    /// The full name from the GECOS field, or the login name.
    pub display: String,
}

/// What polkit asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Identity {
    User(u32),
    Group(u32),
}

struct Passwd {
    name: String,
    uid: u32,
    gid: u32,
    gecos: String,
}

fn passwd(root: &Path) -> Vec<Passwd> {
    let text = std::fs::read_to_string(root.join("etc/passwd")).unwrap_or_default();
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            if f.len() < 7 || l.starts_with('#') {
                return None;
            }
            Some(Passwd { name: f[0].to_string(), uid: f[2].parse().ok()?, gid: f[3].parse().ok()?, gecos: f[4].split(',').next().unwrap_or("").trim().to_string() })
        })
        .collect()
}

/// Members of group `gid`: listed in `/etc/group`, or with it as primary group.
fn group_members(root: &Path, gid: u32) -> Vec<String> {
    let text = std::fs::read_to_string(root.join("etc/group")).unwrap_or_default();
    let mut out = Vec::new();
    for l in text.lines() {
        let f: Vec<&str> = l.split(':').collect();
        if f.len() >= 4 && f[2].parse() == Ok(gid) {
            out.extend(f[3].split(',').map(str::trim).filter(|s| !s.is_empty()).map(String::from));
        }
    }
    out
}

/// The users who can answer for `ids`, the current user first, then the
/// others in polkit's order; root last. No duplicates.
pub fn expand(root: &Path, ids: &[Identity], me: u32) -> Vec<User> {
    let pw = passwd(root);
    let user = |p: &Passwd| User { uid: p.uid, name: p.name.clone(), display: if p.gecos.is_empty() { p.name.clone() } else { p.gecos.clone() } };
    let mut out: Vec<User> = Vec::new();
    for id in ids {
        match id {
            Identity::User(uid) => {
                if let Some(p) = pw.iter().find(|p| p.uid == *uid) {
                    out.push(user(p));
                }
            }
            Identity::Group(gid) => {
                let names = group_members(root, *gid);
                for p in pw.iter().filter(|p| p.gid == *gid || names.contains(&p.name)) {
                    out.push(user(p));
                }
            }
        }
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|u| seen.insert(u.uid));
    // Me first, root last: the usual answers.
    out.sort_by_key(|u| if u.uid == me { 0 } else if u.uid == 0 { 2 } else { 1 });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_groups() {
        let root = std::env::temp_dir().join(format!("lite-polkit-users-{}", std::process::id()));
        std::fs::create_dir_all(root.join("etc")).unwrap();
        std::fs::write(root.join("etc/passwd"), "root:x:0:0:root:/root:/bin/sh\nann:x:1000:1000:Ann Smith,,,:/home/ann:/bin/sh\nbob:x:1001:10:Bob:/home/bob:/bin/sh\ncarl:x:1002:1002::/home/carl:/bin/sh\n").unwrap();
        std::fs::write(root.join("etc/group"), "root:x:0:\nwheel:x:10:ann\nann:x:1000:\n").unwrap();
        let u = expand(&root, &[Identity::Group(10), Identity::User(0)], 1000);
        let names: Vec<&str> = u.iter().map(|u| u.name.as_str()).collect();
        assert_eq!(names, ["ann", "bob", "root"]);
        assert_eq!(u[0].display, "Ann Smith");
        let u = expand(&root, &[Identity::User(1002), Identity::User(1002)], 1000);
        assert_eq!(u.len(), 1);
        assert_eq!(u[0].display, "carl");
        let _ = std::fs::remove_dir_all(&root);
    }
}
