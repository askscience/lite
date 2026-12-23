//! Qwen3-TTS on this computer, the more natural voice LiteAura offers beside
//! its own: the files and the engine. lite-voice runs it and Settings › Voice
//! downloads its models.
//!
//! - The models are Qwen's CustomVoice ones (Apache 2.0) as GGUF, in two
//!   sizes, with one codec for both; LiteAura's copies are used where they
//!   are.
//! - The engine is qwentts.cpp's `tts-server` (MIT), a GGML program that runs
//!   on the graphics card through Vulkan. It is published as source only, so
//!   it is adopted where LiteAura or the user built it, never downloaded.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::downloads::jobs::{self, Item, Job, Want};
use crate::downloads::HUB;
use crate::paths;

/// The id of a model's download is `qwen/<model>`: one at a time.
pub const FAMILY: &str = "qwen";

pub struct Model {
    /// In the settings: `0.6b`, `1.7b`.
    pub id: &'static str,
    pub file: &'static str,
    pub size: u64,
    sha256: &'static str,
}

/// The first one speaks when none is chosen, as in LiteAura.
pub static MODELS: [Model; 2] = [
    Model { id: "0.6b", file: "qwen-talker-0.6b-customvoice-Q4_K_M.gguf", size: 604_878_080, sha256: "b3a7e6613d80f8a703c06267fc1e94d48ce91932ab82ab6e31c50f4ca4868e1e" },
    Model { id: "1.7b", file: "qwen-talker-1.7b-customvoice-Q4_K_M.gguf", size: 1_182_631_296, sha256: "cc328834a631bc08bf9f43e62fa23f8a1383d9b429864ce6690cfb172077fc4a" },
];
/// What turns either one's codes into sound.
pub static CODEC: Model = Model { id: "", file: "qwen-tokenizer-12hz-Q4_K_M.gguf", size: 254_974_752, sha256: "cf3788b4d50aaa665fb6e57c170396aae03a3555fea52d2b5d0cda902d658039" };
const REPO: &str = "Serveurperso/Qwen3-TTS-GGUF/resolve/b7ee2e8c7459c3bea99da23e3d178125a7d1713c";

/// The speakers of the CustomVoice models.
pub const SPEAKERS: [&str; 9] = ["serena", "vivian", "uncle_fu", "ryan", "aiden", "ono_anna", "sohee", "eric", "dylan"];
/// Who speaks when nobody is chosen.
pub const SPEAKER: &str = "vivian";

/// The language of a code as the engine calls it; `None`: it does not speak it.
pub fn language(code: &str) -> Option<&'static str> {
    Some(match code {
        "en" => "English",
        "de" => "German",
        "fr" => "French",
        "ru" => "Russian",
        "pt" => "Portuguese",
        "es" => "Spanish",
        "it" => "Italian",
        _ => return None,
    })
}

/// The model called `id`, else the first.
pub fn model(id: &str) -> &'static Model {
    MODELS.iter().find(|m| m.id == id).unwrap_or(&MODELS[0])
}

/// Where things are looked for.
#[derive(Clone, Debug)]
pub struct Ctx {
    /// Lite's own folder of models.
    pub own: PathBuf,
    /// Others' folders.
    pub places: Vec<PathBuf>,
    pub engines: Vec<PathBuf>,
}

impl Ctx {
    pub fn here() -> Ctx {
        let shiny = [paths::xdg_data().join("shiny/app"), paths::home().join("shiny")];
        let named = |var: &str| std::env::var_os(var).filter(|v| !v.is_empty()).map(PathBuf::from).into_iter();
        // Another program is called tts-server too (Coqui's, a script).
        let on_path = crate::ollama::which("tts-server").filter(|p| is_elf(p));
        Ctx {
            own: paths::data_dir("qwen-tts"),
            places: named("QWEN_TTS_MODELS_DIR").chain(shiny.iter().map(|d| d.join("data/qwen-tts-models"))).collect(),
            engines: named("LITE_QWEN_TTS").chain(shiny.iter().map(|d| d.join("build/qwentts.cpp/build/tts-server"))).chain(on_path).collect(),
        }
    }

    /// The engine LiteAura or the user built.
    pub fn engine(&self) -> Option<PathBuf> {
        self.engines.iter().find(|p| p.is_file()).cloned()
    }

    /// The folder with the whole of a model.
    pub fn folder(&self, m: &Model) -> Option<&Path> {
        std::iter::once(&self.own).chain(&self.places).find(|d| whole(d, m) && whole(d, &CODEC)).map(PathBuf::as_path)
    }

    /// Lite downloaded it: it can be deleted.
    pub fn downloaded(&self, m: &Model) -> bool {
        whole(&self.own, m)
    }

    /// The model that speaks: the chosen one, else the other when it is there.
    pub fn active(&self, id: &str) -> Option<&'static Model> {
        std::iter::once(model(id)).chain(&MODELS).find(|m| self.folder(m).is_some())
    }

    /// The download of what a model lacks; `None` when it is there.
    pub fn job(&self, m: &Model) -> Option<Job> {
        if self.folder(m).is_some() {
            return None;
        }
        let items = [&CODEC, m]
            .iter()
            .filter(|f| !whole(&self.own, f))
            .map(|f| Item {
                want: Want { url: format!("{HUB}/{REPO}/{}", f.file), sha256: f.sha256.into(), size: f.size, to: self.own.join(f.file) },
                copies: self.places.iter().filter(|d| whole(d, f)).map(|d| d.join(f.file)).collect(),
                ..Item::default()
            })
            .collect();
        Some(Job { id: format!("{FAMILY}/{}", m.id), title: format!("Qwen3-TTS {}", m.id.to_uppercase()), items, ..Job::default() })
    }

    /// Deletes a model Lite downloaded; the codec goes with the last one. The
    /// bytes that were freed.
    pub fn delete(&self, m: &Model) -> std::io::Result<u64> {
        let before = jobs::used(&self.own);
        std::fs::remove_file(self.own.join(m.file))?;
        if !MODELS.iter().any(|m| self.downloaded(m)) {
            std::fs::remove_dir_all(&self.own)?;
        }
        Ok(before.saturating_sub(jobs::used(&self.own)))
    }

    /// How the engine is started with a model, on a loopback port.
    pub fn command(&self, m: &Model, port: u16) -> Result<Command, String> {
        let engine = self.engine().ok_or("Qwen3-TTS: the engine (tts-server) is not installed")?;
        let dir = self.folder(m).ok_or("Qwen3-TTS: the model is not downloaded")?;
        let mut c = Command::new(engine);
        c.arg("--model").arg(dir.join(m.file)).arg("--codec").arg(dir.join(CODEC.file));
        c.args(["--alias", "qwen3-tts", "--host", "127.0.0.1", "--port", &port.to_string()]);
        crate::machine::kind_to_amd(&mut c);
        Ok(c)
    }
}

fn whole(dir: &Path, m: &Model) -> bool {
    std::fs::metadata(dir.join(m.file)).is_ok_and(|f| f.is_file() && f.len() == m.size)
}

fn is_elf(p: &Path) -> bool {
    use std::io::Read;
    let mut b = [0u8; 4];
    std::fs::File::open(p).and_then(|mut f| f.read_exact(&mut b)).is_ok() && &b == b"\x7fELF"
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file of the right size that takes no room.
    fn put(dir: &Path, m: &Model) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::File::create(dir.join(m.file)).unwrap().set_len(m.size).unwrap();
    }

    #[test]
    fn a_model_is_found_downloaded_and_deleted() {
        let d = tempfile::tempdir().unwrap();
        let (own, theirs, exe) = (d.path().join("own"), d.path().join("theirs"), d.path().join("tts-server"));
        let c = Ctx { own: own.clone(), places: vec![theirs.clone()], engines: vec![d.path().join("none"), exe.clone()] };
        let [small, large] = &MODELS;
        assert!(c.active("").is_none() && c.engine().is_none());
        let j = c.job(small).unwrap();
        assert_eq!((j.id.as_str(), j.total(), j.items.len()), ("qwen/0.6b", 859_852_832, 2));
        assert!(j.items.iter().all(|i| i.want.url.starts_with("https://huggingface.co/") && i.want.sha256.len() == 64 && i.copies.is_empty()));
        // LiteAura's codec is linked, half a file is none.
        put(&theirs, &CODEC);
        std::fs::write(theirs.join(small.file), "half").unwrap();
        assert_eq!(c.job(small).unwrap().items.iter().map(|i| i.copies.len()).collect::<Vec<_>>(), [1, 0]);
        // Its whole model is used where it is, and is not Lite's to delete.
        put(&theirs, large);
        assert!(c.job(large).is_none() && !c.downloaded(large) && c.delete(large).is_err());
        assert_eq!(c.active("0.6b").map(|m| m.id), Some("1.7b"));
        assert!(c.command(large, 1).is_err());
        std::fs::write(&exe, "x").unwrap();
        let cmd = c.command(large, 7787).unwrap();
        let args: Vec<_> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!((cmd.get_program(), args[1].as_str()), (exe.as_os_str(), theirs.join(large.file).to_str().unwrap()));
        assert_eq!(args[args.len() - 4..], ["--host", "127.0.0.1", "--port", "7787"]);
        // Two of Lite's own: the codec stays until the last goes.
        for m in [small, large, &CODEC] {
            put(&own, m);
        }
        assert_eq!(c.active("0.6b").map(|m| m.id), Some("0.6b"));
        assert_eq!(c.delete(small).unwrap(), small.size);
        assert!(own.join(CODEC.file).exists());
        assert_eq!(c.delete(large).unwrap(), large.size + CODEC.size);
        assert!(!own.exists());
    }
}
