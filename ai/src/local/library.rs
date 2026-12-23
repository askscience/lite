//! The models already on this computer: Lite's own downloads, the user's
//! `~/models` and `~/Downloads`, what LM Studio, llama.cpp, Hugging Face's
//! tools and LiteAura left, and Ollama's. Only names, sizes and the start of
//! each file are read. A model found here is used where it is and never
//! downloaded again.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use super::{gguf, hub, jobs};
use crate::paths::{home, xdg_data};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Owner {
    /// Downloaded by Lite.
    #[default]
    Lite,
    /// A file in the user's own folders.
    User,
    /// Another program's: used, not deleted.
    Other,
    /// Ollama's: runs through Ollama.
    Ollama,
}

/// A model on the disk.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    /// The name the chat asks for.
    pub id: String,
    pub quant: String,
    pub size: u64,
    pub owner: Owner,
    /// Its files, the first part first (Ollama's: the blob, when readable).
    pub files: Vec<PathBuf>,
    /// The weights' SHA-256, when the disk says it (Ollama).
    pub digest: String,
    pub header: gguf::Header,
}

impl Found {
    pub fn deletable(&self) -> bool {
        matches!(self.owner, Owner::Lite | Owner::User)
    }
}

/// A folder to look in: how deep, and whose it is.
#[derive(Clone, Debug)]
pub struct Place {
    pub dir: PathBuf,
    pub depth: u32,
    pub owner: Owner,
}

pub fn places() -> Vec<Place> {
    let h = home();
    let p = |dir: PathBuf, depth, owner| Place { dir, depth, owner };
    vec![
        p(jobs::root(), 2, Owner::Lite),
        p(h.join("models"), 3, Owner::User),
        p(h.join("Downloads"), 1, Owner::User),
        p(h.join(".lmstudio/models"), 3, Owner::Other),
        p(h.join(".cache/lm-studio/models"), 3, Owner::Other),
        p(h.join(".cache/llama.cpp"), 2, Owner::Other),
        p(h.join(".cache/huggingface/hub"), 4, Owner::Other),
        p(xdg_data().join("liteaura/models"), 3, Owner::Other),
    ]
}

/// Ollama's folders of models.
pub fn ollama_places() -> Vec<PathBuf> {
    let own = std::env::var_os("OLLAMA_MODELS").filter(|v| !v.is_empty()).map(PathBuf::from);
    own.into_iter().chain([crate::ollama::Layout::here().models(), home().join(".ollama/models"), "/usr/share/ollama/.ollama/models".into(), "/var/lib/ollama/models".into()]).collect()
}

/// Everything there is, Lite's first.
pub fn scan() -> Vec<Found> {
    let mut v = files(&places());
    v.extend(ollama(&ollama_places()));
    v
}

/// The models llama.cpp can run.
pub fn files(places: &[Place]) -> Vec<Found> {
    let mut out: Vec<Found> = Vec::new();
    for p in places {
        let mut found = Vec::new();
        walk(&p.dir, p.depth, &mut found);
        found.sort();
        // The parts of a model, by folder and name.
        let mut sets: Vec<(PathBuf, String, u32, Vec<(u32, PathBuf, u64)>)> = Vec::new();
        for (path, size) in found {
            let (Some(dir), Some(part)) = (path.parent(), path.file_name().and_then(|n| n.to_str()).and_then(gguf::part_of)) else { continue };
            if hub::beside(&part.stem) {
                continue;
            }
            match sets.iter_mut().find(|s| s.0 == dir && s.1 == part.stem && s.2 == part.of) {
                Some(s) => s.3.push((part.index, path, size)),
                None => sets.push((dir.to_path_buf(), part.stem, part.of, vec![(part.index, path, size)])),
            }
        }
        for (dir, stem, of, mut parts) in sets {
            parts.sort();
            if parts.len() as u32 != of {
                continue;
            }
            let size = parts.iter().map(|x| x.2).sum();
            // The same file in two places is one model.
            if out.iter().any(|o| o.size == size && gguf_stem(o) == stem) {
                continue;
            }
            let Some(header) = header(&parts[0].1).filter(gguf::Header::chats) else { continue };
            let taken = |id: &str| out.iter().any(|o| o.id == id);
            let id = if taken(&stem) { format!("{}/{stem}", dir.file_name().unwrap_or_default().to_string_lossy()) } else { stem.clone() };
            if taken(&id) {
                continue;
            }
            let quant = Some(gguf::quant_of(&stem)).filter(|q| !q.is_empty()).unwrap_or_else(|| header.quant.clone());
            out.push(Found { id, quant, size, owner: p.owner, files: parts.into_iter().map(|x| x.1).collect(), digest: String::new(), header });
        }
    }
    out
}

fn gguf_stem(f: &Found) -> &str {
    f.id.rsplit('/').next().unwrap_or(&f.id)
}

fn walk(dir: &Path, depth: u32, out: &mut Vec<(PathBuf, u64)>) {
    if depth == 0 || out.len() > 2000 {
        return;
    }
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let (path, Ok(kind)) = (e.path(), e.file_type()) else { continue };
        if kind.is_dir() {
            walk(&path, depth - 1, out);
        } else if path.extension().is_some_and(|x| x.eq_ignore_ascii_case("gguf")) {
            // Through a link too (Hugging Face's cache is made of them).
            if let Ok(m) = std::fs::metadata(&path).map(|m| (m.is_file(), m.len())) {
                if m.0 {
                    out.push((path, m.1));
                }
            }
        }
    }
}

type Seen = HashMap<PathBuf, (Option<SystemTime>, u64, Option<gguf::Header>)>;

/// The header, read once while the file does not change.
fn header(path: &Path) -> Option<gguf::Header> {
    static SEEN: Mutex<Option<Seen>> = Mutex::new(None);
    let m = std::fs::metadata(path).ok()?;
    let (time, len) = (m.modified().ok(), m.len());
    let mut g = SEEN.lock().ok()?;
    let seen = g.get_or_insert_with(HashMap::new);
    if let Some((t, l, h)) = seen.get(path) {
        if *t == time && *l == len {
            return h.clone();
        }
    }
    let h = gguf::header(path);
    seen.insert(path.to_path_buf(), (time, len, h.clone()));
    h
}

/// Ollama's models, from its manifests.
pub fn ollama(places: &[PathBuf]) -> Vec<Found> {
    let mut out: Vec<Found> = Vec::new();
    for root in places {
        let base = root.join("manifests");
        let mut files = Vec::new();
        manifests(&base, 4, &mut files);
        files.sort();
        for path in files {
            let rel: Vec<String> = path.strip_prefix(&base).into_iter().flat_map(|r| r.components()).map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
            let [host, space, name, tag] = &rel[..] else { continue };
            let id = match (host.as_str(), space.as_str()) {
                ("registry.ollama.ai", "library") => format!("{name}:{tag}"),
                ("registry.ollama.ai", s) => format!("{s}/{name}:{tag}"),
                (h, s) => format!("{h}/{s}/{name}:{tag}"),
            };
            let Some(v) = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()) else { continue };
            let Some(l) = v["layers"].as_array().and_then(|l| l.iter().find(|l| l["mediaType"] == "application/vnd.ollama.image.model")) else { continue };
            let digest = l["digest"].as_str().unwrap_or("").trim_start_matches("sha256:").to_string();
            let blob = root.join("blobs").join(format!("sha256-{digest}"));
            let h = header(&blob).unwrap_or_default();
            if h.embedding || out.iter().any(|o| o.id == id) {
                continue;
            }
            out.push(Found { id, quant: h.quant.clone(), size: l["size"].as_u64().unwrap_or(0), owner: Owner::Ollama, files: Some(blob).filter(|b| b.is_file()).into_iter().collect(), digest, header: h });
        }
    }
    out
}

fn manifests(dir: &Path, depth: u32, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        match e.file_type() {
            Ok(k) if k.is_dir() && depth > 1 => manifests(&e.path(), depth - 1, out),
            Ok(k) if k.is_file() && depth == 1 => out.push(e.path()),
            _ => {}
        }
    }
}

/// The model that a quantization of the hub already is.
pub fn have<'a>(found: &'a [Found], v: &hub::Variant) -> Option<&'a Found> {
    found.iter().find(|f| (f.size == v.size() && gguf_stem(f) == v.stem) || (v.files.len() == 1 && !f.digest.is_empty() && f.digest == v.files[0].2))
}

/// Deletes a model's files; the bytes it freed.
pub fn delete(f: &Found) -> Result<u64, String> {
    if !f.deletable() {
        return Err("another program's file".into());
    }
    let mut freed = 0;
    for p in &f.files {
        use std::os::unix::fs::MetadataExt;
        let m = std::fs::symlink_metadata(p).map_err(|e| e.to_string())?;
        std::fs::remove_file(p).map_err(|e| e.to_string())?;
        // A second name of a file elsewhere frees nothing.
        if m.is_file() && m.nlink() == 1 {
            freed += m.len();
        }
    }
    if f.owner == Owner::Lite {
        if let Some(d) = f.files.first().and_then(|p| p.parent()) {
            // Only when it is empty.
            let _ = std::fs::remove_dir(d);
        }
    }
    Ok(freed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(p: PathBuf, d: &[u8]) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, d).unwrap();
    }

    #[test]
    fn models_are_found_where_programs_leave_them() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let chat = gguf::fake_chat("Qwen3 8B", 1000);
        put(d.join("lite/unsloth--Qwen3/Qwen3-8B-Q4_K_M.gguf"), &chat);
        put(d.join("lite/unsloth--Qwen3/half-Q8_0.gguf.part"), &chat);
        // The same one again, another of the same name, one in two parts, half of one.
        put(d.join("dl/Qwen3-8B-Q4_K_M.gguf"), &chat);
        put(d.join("models/mine/Qwen3-8B-Q4_K_M.gguf"), &gguf::fake_chat("Qwen3 8B", 1500));
        put(d.join("models/Big-Q6_K-00001-of-00002.gguf"), &chat);
        put(d.join("models/Big-Q6_K-00002-of-00002.gguf"), &[1; 10]);
        put(d.join("models/Lost-Q6_K-00001-of-00002.gguf"), &chat);
        put(d.join("models/mmproj-F16.gguf"), &chat);
        put(d.join("models/broken.gguf"), b"no model");
        put(d.join("models/eye.gguf"), &gguf::fake(&[("general.architecture", serde_json::json!("clip"))], 1));
        let p = |n: &str, depth, owner| Place { dir: d.join(n), depth, owner };
        let v = files(&[p("lite", 2, Owner::Lite), p("dl", 1, Owner::User), p("models", 3, Owner::Other), p("none", 2, Owner::Other)]);
        let ids: Vec<_> = v.iter().map(|f| (f.id.as_str(), f.quant.as_str(), f.files.len(), f.deletable())).collect();
        assert_eq!(ids, [("Qwen3-8B-Q4_K_M", "Q4_K_M", 1, true), ("Big-Q6_K", "Q6_K", 2, false), ("mine/Qwen3-8B-Q4_K_M", "Q4_K_M", 1, false)]);
        let var = hub::Variant { quant: "Q4_K_M".into(), stem: "Qwen3-8B-Q4_K_M".into(), files: vec![("a".into(), chat.len() as u64, "x".into())] };
        assert_eq!(have(&v, &var).map(|f| f.owner), Some(Owner::Lite));
        assert_eq!(have(&v, &hub::Variant { files: vec![("a".into(), 5, "x".into())], ..var }), None);
        assert!(delete(&v[1]).is_err());
        assert_eq!(delete(&v[0]).unwrap(), chat.len() as u64);
        assert!(d.join("lite/unsloth--Qwen3").exists(), "the half download is still in it");
    }

    #[test]
    fn a_linked_model_frees_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a.gguf"), dir.path().join("sub/b.gguf"));
        put(a.clone(), b"12345");
        std::fs::create_dir_all(b.parent().unwrap()).unwrap();
        std::fs::hard_link(&a, &b).unwrap();
        let f = Found { files: vec![b.clone()], ..Found::default() };
        assert_eq!(delete(&f), Ok(0));
        assert!(a.exists() && !b.exists() && !b.parent().unwrap().exists());
    }

    #[test]
    fn ollamas_models_have_their_names_and_the_hubs_digest() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let digest = "b".repeat(64);
        let man = format!(r#"{{"layers":[{{"mediaType":"application/vnd.ollama.image.license","digest":"sha256:c","size":1}},{{"mediaType":"application/vnd.ollama.image.model","digest":"sha256:{digest}","size":4711}}]}}"#);
        put(d.join("manifests/registry.ollama.ai/library/qwen3/8b"), man.as_bytes());
        put(d.join("manifests/registry.ollama.ai/someone/thing/latest"), man.as_bytes());
        put(d.join("manifests/hf.co/unsloth/Qwen3-8B-GGUF/Q4_K_M"), man.as_bytes());
        put(d.join(format!("blobs/sha256-{digest}")), &gguf::fake_chat("Qwen3", 10));
        let v = ollama(&[d.to_path_buf(), d.join("none"), d.to_path_buf()]);
        let ids: Vec<_> = v.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(ids, ["hf.co/unsloth/Qwen3-8B-GGUF:Q4_K_M", "qwen3:8b", "someone/thing:latest"]);
        assert_eq!((v[1].size, v[1].quant.as_str(), v[1].deletable()), (4711, "Q4_K_M", false));
        let var = hub::Variant { quant: "Q4_K_M".into(), stem: "Other-name".into(), files: vec![("a".into(), 4711, digest)] };
        assert!(have(&v, &var).is_some());
    }
}
