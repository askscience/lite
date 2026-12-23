//! What the editor window and the assistant's tools do to a project
//! (LiteAura's editor routes): open, change, import, undo, accept and reject.
//!
//! The window and the MCP server are two processes on the same files. Every
//! change reads the file, applies and writes under one lock, so neither
//! loses the other's; the window follows the revision.

use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::project::{self, Project};

/// Held while a project is read, changed and written.
struct Lock(#[allow(dead_code)] std::fs::File);

impl Lock {
    fn take(home: &Path) -> Result<Lock, String> {
        let dir = project::projects_dir(home);
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let f = std::fs::File::options().create(true).append(true).open(dir.join(".lock")).map_err(|e| e.to_string())?;
        // SAFETY: flock on a descriptor we own; closing the file lets it go.
        if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) } != 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        Ok(Lock(f))
    }
}

pub fn load(home: &Path, id: &str) -> Result<Project, String> {
    project::load(home, id).ok_or_else(|| "project not found".into())
}

/// Changes a project: `f` gets the document as it is on disk now. Nothing is
/// written when it fails.
pub fn change<T>(home: &Path, id: &str, f: impl FnOnce(&mut Project) -> Result<T, String>) -> Result<(Project, T), String> {
    let _lock = Lock::take(home)?;
    let mut p = load(home, id)?;
    let r = f(&mut p)?;
    project::save(home, &mut p)?;
    Ok((p, r))
}

/// A new project with `files` one after another.
pub fn create(home: &Path, title: Option<&str>, files: &[String]) -> Result<Project, String> {
    let mut p = project::create(home, title)?;
    if files.is_empty() {
        return Ok(p);
    }
    match import(home, &mut p, files, true).and_then(|_| project::save(home, &mut p)) {
        Ok(()) => Ok(p),
        Err(e) => {
            let _ = delete(home, &p.id);
            Err(e)
        }
    }
}

pub fn delete(home: &Path, id: &str) -> Result<(), String> {
    let path = project::path_of(home, id).ok_or("project not found")?;
    std::fs::remove_file(&path).map_err(|_| "project not found")?;
    let _ = std::fs::remove_dir_all(project::projects_dir(home).join(".versions").join(id));
    Ok(())
}

/// Back one change, or to `version` (which keeps the current state in the
/// history).
pub fn undo(home: &Path, id: &str, version: Option<u64>) -> Result<(Project, u64), String> {
    let _lock = Lock::take(home)?;
    let p = load(home, id)?;
    let ts = version.or_else(|| project::versions(home, id).first().copied()).ok_or("no earlier version")?;
    let mut old = project::load_version(home, id, ts).ok_or("version not found")?;
    old.id = p.id.clone();
    old.revision = p.revision;
    if version.is_some() {
        project::save(home, &mut old)?;
    } else {
        project::save_undone(home, &mut old, ts)?;
    }
    Ok((old, ts))
}

/// A file the caller named: a recording's id or a media path in their home.
pub fn resolve_media(home: &Path, s: &str) -> Option<PathBuf> {
    let p = Path::new(s);
    let full = if p.is_absolute() { p.to_path_buf() } else { home.join(p) };
    crate::library::resolve(&crate::library::capture_dir(home), s).or_else(|| super::media::allowed(home, &full))
}

/// Probes and adds files, placing each after the previous one.
pub fn import(home: &Path, p: &mut Project, files: &[String], place: bool) -> Result<Vec<String>, String> {
    let mut ids = Vec::new();
    for f in files.iter().take(64) {
        let path = resolve_media(home, f).ok_or_else(|| format!("{f}: not a media file in your home"))?;
        let info = super::media::probe(&path).map_err(|e| format!("{f}: {e}"))?;
        let tracks = recording_tracks(&path);
        if p.media.is_empty() && info.has_video && info.width > 0 {
            // The first video decides the canvas.
            p.width = info.width & !1;
            p.height = info.height & !1;
            if info.fps >= 10.0 {
                p.fps = (info.fps.round() as u32).clamp(10, 60);
            }
        }
        let id = p.add_media(&path, info, tracks);
        if place {
            let at = p.duration();
            p.place_media(&id, at);
        }
        ids.push(id);
    }
    p.sanitize();
    Ok(ids)
}

/// Audio stream names of a Capture recording (`mix` first when there are
/// several sources).
fn recording_tracks(path: &Path) -> Vec<String> {
    let meta: Option<Value> = std::fs::read(crate::library::sidecar(path)).ok().and_then(|b| serde_json::from_slice(&b).ok());
    let names: Vec<String> = meta.and_then(|m| m.get("audio").cloned()).and_then(|a| serde_json::from_value(a).ok()).unwrap_or_default();
    if names.len() > 1 {
        std::iter::once("mix".to_string()).chain(names).collect()
    } else {
        names
    }
}

/// The stream that carries the voice: the microphone of a recording, else
/// the first.
pub fn voice_track(m: &project::Media) -> u32 {
    m.tracks.iter().position(|t| t == "mic").unwrap_or(0) as u32
}

/// The media the timeline plays sound of, with no transcript yet.
pub fn unheard(p: &Project) -> Vec<&project::Media> {
    let played = |m: &project::Media| p.clips.iter().any(|c| c.media == m.id && p.track(&c.track).is_some_and(|t| t.kind == "audio"));
    p.media.iter().filter(|m| m.info.audio_tracks > 0 && played(m) && super::transcribe::cached(&m.path).is_none()).collect()
}

/// Transcribes the voice of what the timeline plays, in the background.
/// How many files that is.
pub fn listen(p: &Project, service: &super::speech::Service, lang: Option<&str>, changed: impl Fn() + Clone + Send + 'static) -> usize {
    let list = unheard(p);
    for m in &list {
        super::transcribe::start(service.clone(), m.path.clone(), voice_track(m), lang.map(String::from), changed.clone());
    }
    list.len()
}

/// Marks what a proposal would add as ghosts on the timeline, and keeps it
/// for the user to accept.
pub fn propose(p: &mut Project, summary: &str, mut ops: Vec<Value>) -> Result<String, String> {
    // On a copy first: a proposal that cannot apply is refused now.
    let mut check = p.clone();
    project::apply_all_ai(&mut check, &ops)?;
    for op in ops.iter_mut() {
        let kind = op.get("op").and_then(Value::as_str).unwrap_or("");
        if matches!(kind, "add_clip" | "add_overlay") {
            let mut g = op.clone();
            g["ghost"] = json!(true);
            if let Some(id) = project::apply(p, &g).ok().and_then(|ids| ids.first().cloned()) {
                op["_ghost_id"] = json!(id);
            }
        }
    }
    let id = format!("p{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    p.proposals.push(project::Proposal {
        id: id.clone(),
        summary: summary.chars().take(300).collect(),
        ops,
        status: "pending".into(),
        created: project::now_ms(),
        feedback: String::new(),
    });
    Ok(id)
}

/// Takes a proposal out with its ghosts.
fn take(p: &mut Project, pid: &str) -> Option<project::Proposal> {
    let i = p.proposals.iter().position(|x| x.id == pid)?;
    let prop = p.proposals.remove(i);
    let ghosts: Vec<&str> = prop.ops.iter().filter_map(|o| o.get("_ghost_id").and_then(Value::as_str)).collect();
    p.clips.retain(|c| !ghosts.contains(&c.id.as_str()));
    p.overlays.retain(|o| !ghosts.contains(&o.id.as_str()));
    Some(prop)
}

/// Accepts a proposal: its ghosts become real, its operations apply.
pub fn accept(p: &mut Project, pid: &str) -> Result<Vec<String>, String> {
    let prop = take(p, pid).ok_or("proposal not found")?;
    let ops: Vec<Value> = prop
        .ops
        .into_iter()
        .map(|mut o| {
            if let Some(m) = o.as_object_mut() {
                m.remove("ghost");
                m.remove("_ghost_id");
            }
            o
        })
        .collect();
    project::apply_all(p, &ops)
}

pub fn reject(p: &mut Project, pid: &str) {
    let _ = take(p, pid);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The recordings folder follows `home` only without the variable.
    fn home(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lite-capture-ops-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_change_is_saved_and_undone_step_by_step() {
        let h = home("undo");
        let p = create(&h, Some("Film"), &[]).unwrap();
        for text in ["one", "two"] {
            change(&h, &p.id, |p| project::apply(p, &json!({"op": "add_caption", "at": 1, "dur": 1, "text": text}))).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(3));
        }
        assert!(change(&h, &p.id, |p| project::apply(p, &json!({"op": "nope"}))).is_err());
        assert_eq!(load(&h, &p.id).unwrap().captions.len(), 2);
        assert_eq!(undo(&h, &p.id, None).unwrap().0.captions.len(), 1);
        let (q, _) = undo(&h, &p.id, None).unwrap();
        assert_eq!(q.captions.len(), 0);
        assert!(q.revision > p.revision, "the window sees an undo as a change");
        assert!(undo(&h, &p.id, None).is_err());
        delete(&h, &p.id).unwrap();
        assert!(load(&h, &p.id).is_err());
        let _ = std::fs::remove_dir_all(h);
    }

    #[test]
    fn a_proposal_shows_ghosts_until_the_user_decides() {
        let mut p = Project::default();
        let ops = vec![json!({"op": "add_overlay", "html": "<b>hi</b>", "at": 0, "dur": 2}), json!({"op": "add_marker", "t": 1, "label": "x"})];
        assert!(propose(&mut p, "bad", vec![json!({"op": "delete_clip", "clip": "none"})]).is_err());
        let id = propose(&mut p, "a title", ops.clone()).unwrap();
        assert!(p.overlays.len() == 1 && p.overlays[0].ghost && p.markers.is_empty());
        accept(&mut p, &id).unwrap();
        assert!(p.overlays.len() == 1 && !p.overlays[0].ghost && p.markers.len() == 1 && p.proposals.is_empty());
        let id = propose(&mut p, "another", ops).unwrap();
        reject(&mut p, &id);
        assert_eq!((p.overlays.len(), p.proposals.len()), (1, 0));
    }

    #[test]
    fn two_writers_lose_nothing() {
        let h = home("lock");
        let id = create(&h, None, &[]).unwrap().id;
        let hands: Vec<_> = (0..4)
            .map(|i| {
                let (h, id) = (h.clone(), id.clone());
                std::thread::spawn(move || {
                    for k in 0..5 {
                        change(&h, &id, |p| project::apply(p, &json!({"op": "add_marker", "t": i * 10 + k, "label": "m"}))).unwrap();
                    }
                })
            })
            .collect();
        hands.into_iter().for_each(|t| t.join().unwrap());
        assert_eq!(load(&h, &id).unwrap().markers.len(), 20);
        let _ = std::fs::remove_dir_all(h);
    }
}
