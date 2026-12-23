//! Hugging Face: searching for models in the GGUF format, and the
//! quantizations of one, each with its files, their sizes and SHA-256 as the
//! hub states them. A file is fetched at the commit that was looked at, so it
//! cannot change in between.
//!
//! A token is only for models that ask for an accepted licence. It is the
//! user's to give, kept in `~/.config/lite/huggingface.token` (0600), sent to
//! huggingface.co alone and never shown or logged.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use super::jobs::{Item, Job, Kind, Want};
use super::{gguf, Failure};
use crate::http;

pub const HOME: &str = "https://huggingface.co";
const T: Duration = Duration::from_secs(15);

/// The hub: `LITE_HF_BASE` when it is on this computer (the tests), else Hugging Face.
pub fn base() -> String {
    std::env::var("LITE_HF_BASE").ok().filter(|u| crate::url::Url::parse(u).is_some_and(|u| u.is_loopback())).map(|u| u.trim_end_matches('/').to_string()).unwrap_or_else(|| HOME.to_string())
}

fn token_file() -> PathBuf {
    crate::paths::config_dir().join("huggingface.token")
}

/// The user's token, empty when there is none.
pub fn token() -> String {
    std::fs::read_to_string(token_file()).map(|t| t.trim().to_string()).unwrap_or_default()
}

/// Keeps the token, or forgets it when it is empty.
pub fn set_token(t: &str) -> std::io::Result<()> {
    let t = t.trim();
    if t.is_empty() {
        return match std::fs::remove_file(token_file()) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    if !t.chars().all(|c| c.is_ascii_graphic()) {
        return Err(std::io::Error::other("not a token"));
    }
    crate::paths::write_private(&token_file(), t.as_bytes())
}

/// A model of the search.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Repo {
    /// `owner/name`.
    pub id: String,
    pub downloads: u64,
    /// Its terms must be accepted on the site first.
    pub gated: bool,
}

/// One quantization of a model.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Variant {
    pub quant: String,
    /// The name without the parts' numbers.
    pub stem: String,
    /// Path in the repository, size, SHA-256; in order.
    pub files: Vec<(String, u64, String)>,
}

impl Variant {
    pub fn size(&self) -> u64 {
        self.files.iter().map(|f| f.1).sum()
    }
}

/// A model and what can be downloaded of it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Model {
    pub repo: Repo,
    pub commit: String,
    pub license: String,
    /// Smallest first.
    pub variants: Vec<Variant>,
}

/// `owner/name` or a link to it, as typed or pasted.
pub fn repo_of(text: &str) -> Option<String> {
    let t = text.trim();
    let t = ["https://huggingface.co/", "http://huggingface.co/", "huggingface.co/", "https://hf.co/", "hf.co/"].iter().find_map(|p| t.strip_prefix(p)).unwrap_or(t);
    let mut parts = t.split(['/', '?', '#', ':']);
    let (owner, name) = (parts.next()?, parts.next()?);
    let good = |s: &str| !s.is_empty() && s.len() <= 96 && !s.starts_with('.') && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    (good(owner) && good(name) && !t.contains(' ')).then(|| format!("{owner}/{name}"))
}

fn get(url: &str) -> Result<Value, Failure> {
    // The key's own header stops redirects, which a renamed model needs: the
    // token goes along only when the hub wants it.
    let ask = |key: &str| http::request("GET", url, key, None, T).map_err(|_| Failure::Network);
    let mut r = ask("")?;
    if matches!(r.status, 401 | 403) && !token().is_empty() {
        r = ask(&token())?;
    }
    match r.status {
        200..=299 => r.json().map_err(|_| Failure::Network),
        401 | 403 => Err(Failure::Denied),
        404 | 410 => Err(Failure::Gone),
        _ => Err(Failure::Network),
    }
}

fn gated(v: &Value) -> bool {
    // `false`, or how the terms are accepted: `auto`, `manual`.
    v["gated"].is_string() || v["gated"] == Value::Bool(true)
}

/// The most downloaded GGUF models for some words.
pub fn search(words: &str) -> Result<Vec<Repo>, Failure> {
    let q: String = words.trim().bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    let v = get(&format!("{}/api/models?search={q}&filter=gguf&sort=downloads&direction=-1&limit=40&expand[]=downloads&expand[]=gated&expand[]=pipeline_tag", base()))?;
    Ok(v.as_array()
        .into_iter()
        .flatten()
        .filter(|m| matches!(m["pipeline_tag"].as_str().unwrap_or(""), "" | "text-generation" | "image-text-to-text" | "any-to-any"))
        .filter_map(|m| Some(Repo { id: repo_of(m["id"].as_str()?)?, downloads: m["downloads"].as_u64().unwrap_or(0), gated: gated(m) }))
        .take(12)
        .collect())
}

/// A model's quantizations.
pub fn model(id: &str) -> Result<Model, Failure> {
    let id = repo_of(id).ok_or(Failure::Gone)?;
    let v = get(&format!("{}/api/models/{id}?blobs=true", base()))?;
    let commit = v["sha"].as_str().filter(|s| s.len() == 40 && s.chars().all(|c| c.is_ascii_hexdigit())).ok_or(Failure::Gone)?.to_string();
    let card = &v["cardData"];
    let license = match card["license"].as_str() {
        Some("other") | None => card["license_name"].as_str().or(card["license"].as_str()),
        l => l,
    };
    let id = v["id"].as_str().and_then(repo_of).unwrap_or(id);
    Ok(Model { repo: Repo { id, downloads: v["downloads"].as_u64().unwrap_or(0), gated: gated(&v) }, commit, license: license.unwrap_or("").to_string(), variants: variants(&v["siblings"]) })
}

/// Groups a repository's files into quantizations.
fn variants(files: &Value) -> Vec<Variant> {
    let mut all: Vec<(Variant, u32)> = Vec::new();
    let mut parts: Vec<(gguf::Part, String, u64, String)> = files
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| {
            let path = f["rfilename"].as_str()?;
            if path.split('/').any(|p| p.is_empty() || p.starts_with('.')) || path.contains('\\') {
                return None;
            }
            let part = gguf::part_of(path.rsplit('/').next()?)?;
            // Without a size and a SHA-256 it could not be checked.
            let sha = f["lfs"]["sha256"].as_str().filter(|s| s.len() == 64)?;
            Some((part, path.to_string(), f["size"].as_u64().or(f["lfs"]["size"].as_u64()).filter(|n| *n > 0)?, sha.to_string()))
        })
        .filter(|(p, ..)| !beside(&p.stem))
        .collect();
    parts.sort_by(|a, b| (&a.0.stem, a.0.index).cmp(&(&b.0.stem, b.0.index)));
    for (p, path, size, sha) in parts {
        match all.last_mut().filter(|(v, of)| v.stem == p.stem && *of == p.of && of > &1) {
            Some((v, _)) => v.files.push((path, size, sha)),
            None => all.push((Variant { quant: gguf::quant_of(&p.stem), stem: p.stem, files: vec![(path, size, sha)] }, p.of)),
        }
    }
    let mut out: Vec<Variant> = all.into_iter().filter(|(v, of)| v.files.len() as u32 == *of).map(|(v, _)| v).collect();
    for i in 0..out.len() {
        // Two files of one quantization are told apart by their names.
        if out[i].quant.is_empty() || out.iter().filter(|o| o.quant == out[i].quant).count() > 1 {
            out[i].quant = out[i].stem.clone();
        }
    }
    out.sort_by_key(Variant::size);
    out
}

/// A file that goes with a model and is none itself: its eyes, its draft, its statistics.
pub fn beside(stem: &str) -> bool {
    let s = stem.to_ascii_lowercase();
    s.starts_with("mmproj") || s.contains("-mmproj") || s.contains("imatrix") || s.starts_with("mtp-") || s.contains("-draft") || s.ends_with("-trunk") || s.contains("-trunk40")
}

/// The folder a model's files go to.
pub fn folder(root: &Path, repo: &str) -> PathBuf {
    root.join(repo.replace('/', "--"))
}

/// The download of one quantization. `copies`: files of the computer that may
/// be it already, by size.
pub fn job(m: &Model, v: &Variant, root: &Path, copies: &dyn Fn(u64) -> Vec<PathBuf>) -> Job {
    let dir = folder(root, &m.repo.id);
    let items = v
        .files
        .iter()
        .map(|(path, size, sha)| Item {
            want: Want {
                url: format!("{}/{}/resolve/{}/{}", base(), m.repo.id, m.commit, path.replace('%', "%25").replace(' ', "%20").replace('#', "%23").replace('?', "%3F")),
                sha256: sha.clone(),
                size: *size,
                to: dir.join(path.rsplit('/').next().unwrap_or(path)),
            },
            copies: copies(*size),
            ..Item::default()
        })
        .collect();
    Job { id: format!("{}/{}", m.repo.id, v.stem), kind: Kind::Model, title: v.stem.clone(), items, ..Job::default() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_name_or_a_link_is_a_model() {
        for t in ["unsloth/Qwen3-8B-GGUF", " https://huggingface.co/unsloth/Qwen3-8B-GGUF/tree/main ", "hf.co/unsloth/Qwen3-8B-GGUF:Q4_K_M"] {
            assert_eq!(repo_of(t).as_deref(), Some("unsloth/Qwen3-8B-GGUF"), "{t}");
        }
        for t in ["qwen3", "qwen3 8b/x", "../etc", "https://example.org/a/b", ""] {
            assert_eq!(repo_of(t), None, "{t}");
        }
    }

    #[test]
    fn files_become_quantizations() {
        let sha = "a".repeat(64);
        let f = |n: &str, s: u64| json!({ "rfilename": n, "size": s, "lfs": { "sha256": sha } });
        let v = variants(&json!([
            f("M-Q8_0.gguf", 800),
            f("M-Q4_K_M.gguf", 400),
            f("BF16/M-BF16-00002-of-00002.gguf", 700),
            f("BF16/M-BF16-00001-of-00002.gguf", 900),
            f("M-Q6_K-00001-of-00002.gguf", 5),
            f("mmproj-F16.gguf", 50),
            f("M-imatrix.gguf", 1),
            f("../M-Q2_K.gguf", 1),
            { "rfilename": "M-Q3_K_M.gguf", "size": 300 },
            f("README.md", 3),
        ]));
        let names: Vec<_> = v.iter().map(|v| (v.quant.as_str(), v.size(), v.files.len())).collect();
        // A set with a part missing, one without a checksum: not offered.
        assert_eq!(names, [("Q4_K_M", 400, 1), ("Q8_0", 800, 1), ("BF16", 1600, 2)]);
        assert!(v[2].files[0].0.ends_with("00001-of-00002.gguf"));
        let m = Model { repo: Repo { id: "o/M-GGUF".into(), ..Repo::default() }, commit: "c".into(), variants: v, ..Model::default() };
        let j = job(&m, &m.variants[2], Path::new("/m"), &|s| if s == 700 { vec!["/d/x.gguf".into()] } else { Vec::new() });
        assert_eq!((j.id.as_str(), j.total()), ("o/M-GGUF/M-BF16", 1600));
        assert_eq!(j.items[1].want.to, Path::new("/m/o--M-GGUF/M-BF16-00002-of-00002.gguf"));
        assert!(j.items[1].want.url.ends_with("/o/M-GGUF/resolve/c/BF16/M-BF16-00002-of-00002.gguf"));
        assert_eq!((j.items[0].copies.len(), j.items[1].copies.len()), (0, 1));
    }
}
