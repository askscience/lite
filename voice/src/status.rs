//! What Settings › Voice shows, computed here so the page only draws: the
//! machine's tier, the engines chosen now and why, the remote setups to
//! pick from (names only, never keys), and every language's models with
//! their state on disk.
//!
//! The daemon computes it (`status <app>`: it knows whether its own binary
//! has the offline engines) and writes it to [`path`]; the page reads it
//! with [`read`] when `voice status` arrives.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[cfg(feature = "engine")]
use crate::lang::{self, VoskModel};
#[cfg(feature = "engine")]
use crate::{models, offline, piper, whisper, Voice};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ModelRow {
    pub name: String,
    /// `small` or `large`.
    pub size: String,
    pub mib: u64,
    pub ram_mib: u32,
    pub downloaded: bool,
    /// The tier allows it (large models: strong and GPU machines).
    pub suits: bool,
}

/// A Piper voice of the language.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VoiceRow {
    /// `it_IT-paola-medium`.
    pub key: String,
    /// The speaker, `paola`.
    pub speaker: String,
    /// `it_IT`.
    pub region: String,
    /// `x_low`, `low`, `medium`, `high`.
    pub quality: String,
    /// Bytes to download, in MiB (with the engine the first time).
    pub mib: u64,
    pub ram_mib: u32,
    /// Samples per second.
    pub rate: u32,
    pub downloaded: bool,
    /// How it runs on this machine: `good`, `slow` (offered with a note), `no`.
    pub suit: String,
}

/// A model of Faster Whisper: one for every language it knows.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WhisperRow {
    /// `tiny`, `small`.
    pub id: String,
    /// Bytes to download, in MiB (with the engine the first time).
    pub mib: u64,
    pub ram_mib: u32,
    pub downloaded: bool,
    /// As [`VoiceRow::suit`].
    pub suit: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LangRow {
    pub code: String,
    pub models: Vec<ModelRow>,
    /// No Vosk model: listens with Faster Whisper or through a remote engine.
    pub remote_only: bool,
    /// Faster Whisper knows it.
    pub whisper: bool,
    /// Piper's voices of the language (none: eSpeak NG only).
    pub voices: Vec<VoiceRow>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Setup {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Status {
    pub tier: String,
    pub machine: String,
    pub offline_built: bool,
    pub espeak_data: bool,
    /// Piper can run here (its engine is installed or can be downloaded).
    pub piper: bool,
    /// Piper's engine is on disk.
    pub piper_engine: bool,
    /// The models of Faster Whisper; none where it cannot run.
    pub whisper: Vec<WhisperRow>,
    /// Qwen3-TTS is loaded.
    pub qwen_loaded: bool,
    pub language: String,
    pub stt: Vec<String>,
    pub tts: Vec<String>,
    /// Why nothing listens, when nothing does.
    pub stt_missing: Option<String>,
    /// Saved setups of Settings › Assistant, plus the chat's own (`chat`).
    pub setups: Vec<Setup>,
    pub languages: Vec<LangRow>,
}

/// Where the daemon writes the status for the page.
pub fn path() -> PathBuf {
    crate::paths::runtime_dir().join("voice-status.json")
}

/// The status the daemon wrote last.
pub fn read() -> Option<Status> {
    serde_json::from_slice(&std::fs::read(path()).ok()?).ok()
}

impl Status {
    /// The row of a language.
    pub fn lang(&self, code: &str) -> Option<&LangRow> {
        self.languages.iter().find(|l| l.code == code)
    }
}

#[cfg(feature = "engine")]
fn row(m: &VoskModel, size: &str, suits: bool) -> ModelRow {
    ModelRow { name: m.name.into(), size: size.into(), mib: m.size >> 20, ram_mib: m.ram_mib, downloaded: models::installed(m), suits }
}

/// Everything the page needs, read now (call from a worker thread: it
/// looks at the disk).
#[cfg(feature = "engine")]
pub fn status(v: &Voice) -> Status {
    let strong = v.tier >= lite_hw::Tier::Strong;
    let languages = lang::LANGS
        .iter()
        .map(|l| {
            let mut models = Vec::new();
            if let Some(m) = &l.small {
                models.push(row(m, "small", true));
            }
            if let Some(m) = &l.large {
                models.push(row(m, "large", strong));
            }
            let voices = piper::voices_for(l.code)
                .map(|p| VoiceRow {
                    key: p.key.into(),
                    speaker: p.speaker().into(),
                    region: p.region().into(),
                    quality: p.quality.name().into(),
                    mib: piper::download_size(p) >> 20,
                    ram_mib: p.ram_mib(),
                    rate: p.rate,
                    downloaded: piper::installed(p),
                    suit: piper::suits(p.quality, v.tier).name().into(),
                })
                .collect();
            LangRow { code: l.code.into(), remote_only: models.is_empty(), whisper: whisper::speaks(l.code), models, voices }
        })
        .collect();
    let ai = lite_ai::Config::load();
    let mut setups = vec![Setup { id: crate::config::CHAT_PROFILE.into(), name: ai.name.clone() }];
    setups.extend(ai.profiles.iter().map(|p| Setup { id: p.id.clone(), name: p.name.clone() }));
    let stt = v.stt_plan();
    let stt_missing = stt.is_empty().then(|| {
        let code = v.cfg.language();
        match lang::find(&code) {
            Some(l) if l.small.is_none() && l.large.is_none() => format!("no Vosk model for {code}"),
            _ if !offline::BUILT => "offline engines not built in".into(),
            _ => "speech to text is off".into(),
        }
    });
    Status {
        tier: v.tier.name().into(),
        machine: lite_hw::machine().summary(),
        offline_built: offline::BUILT,
        espeak_data: crate::paths::espeak_data().is_some(),
        piper: offline::BUILT && piper::available(),
        piper_engine: piper::speaking_helper().is_some(),
        whisper: whisper::MODELS
            .iter()
            .filter(|_| whisper::available())
            .map(|m| WhisperRow { id: m.id.into(), mib: whisper::download_size(m) >> 20, ram_mib: m.ram_mib, downloaded: whisper::installed(m), suit: whisper::suits(m, v.tier).name().into() })
            .collect(),
        qwen_loaded: v.qwen_loaded().is_some(),
        language: v.cfg.language(),
        stt: stt.iter().map(|s| s.name()).collect(),
        tts: v.tts_plan().iter().map(|t| t.name()).collect(),
        stt_missing,
        setups,
        languages,
    }
}

#[cfg(all(test, feature = "engine"))]
mod tests {
    use super::*;

    #[test]
    fn every_language_has_a_row() {
        let v = Voice::with(crate::Config { language: "it".into(), ..Default::default() }, lite_hw::Tier::Mid);
        let s = status(&v);
        assert_eq!(s.languages.len(), 26);
        let it = s.languages.iter().find(|l| l.code == "it").unwrap();
        assert_eq!(it.models.len(), 2);
        assert!(!it.models[1].suits);
        assert!(s.languages.iter().find(|l| l.code == "fi").unwrap().remote_only);
        assert!(it.whisper && !s.languages.iter().find(|l| l.code == "ga").unwrap().whisper);
        assert_eq!(s.whisper.iter().map(|w| (w.id.as_str(), w.suit.as_str())).collect::<Vec<_>>(), [("tiny", "good"), ("small", "slow")]);
        assert!(it.voices.iter().any(|v| v.key == "it_IT-riccardo-x_low" && v.suit == "good"));
        assert!(it.voices.iter().any(|v| v.quality == "high" && v.suit == "no"));
        assert!(s.languages.iter().find(|l| l.code == "ga").unwrap().voices.is_empty());
        assert_eq!(s.setups[0].id, "chat");
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains("\"tier\":\"mid\""));
        assert_eq!(serde_json::from_str::<Status>(&json).unwrap(), s);
    }
}
