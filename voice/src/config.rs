//! The voice settings: `~/.config/lite/voice.json` (`LITE_VOICE_CONFIG`
//! moves it). No secrets here: a remote engine names a saved setup of
//! Settings › Assistant (`lite-ai`'s `ai.json`), whose URL and key are used.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Speech to text.
pub const STT: [&str; 5] = ["auto", "whisper", "vosk", "remote", "off"];
/// Text to speech.
pub const TTS: [&str; 6] = ["auto", "espeak", "piper", "qwen", "remote", "off"];
/// The sizes of Qwen3-TTS; `""`: the first one downloaded.
pub const QWEN_MODEL: [&str; 3] = ["", "0.6b", "1.7b"];
/// The models of Faster Whisper; `""`: the best one downloaded for this machine.
pub const WHISPER_MODEL: [&str; 3] = ["", "tiny", "small"];
/// Which Vosk model: by tier, or forced.
pub const VOSK_SIZE: [&str; 3] = ["auto", "small", "large"];

/// When the chat reads its replies aloud: after a spoken request, always or never.
pub const SPEAK_REPLIES: [&str; 3] = ["voice", "always", "never"];

/// The remote endpoint is the chat's own (`ai.json`'s provider in use).
pub const CHAT_PROFILE: &str = "chat";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub stt: String,
    pub tts: String,
    /// `""`: the interface language.
    pub language: String,
    pub vosk_size: String,
    /// Faster Whisper: [`WHISPER_MODEL`].
    pub whisper_model: String,
    /// A saved setup's id in `ai.json`, [`CHAT_PROFILE`], or `""` (none).
    pub remote_stt_profile: String,
    pub remote_stt_model: String,
    pub remote_tts_profile: String,
    pub remote_tts_model: String,
    pub remote_tts_voice: String,
    /// The Piper voice chosen (`it_IT-paola-medium`); `""` or a voice of
    /// another language: the best one downloaded for the language.
    pub piper_voice: String,
    /// Qwen3-TTS: [`QWEN_MODEL`], and who speaks (`""`: its default).
    pub qwen_model: String,
    pub qwen_voice: String,
    /// Speaking speed, 0.5 to 2.0 (Qwen3-TTS has one of its own).
    pub rate: f32,
    /// eSpeak NG pitch, 0 to 99 (50 is its default).
    pub pitch: u8,
    /// Listening once waits this long for speech, 3 to 30 seconds.
    pub silence_seconds: u32,
    /// The Vosk model leaves memory after this many idle seconds (0: by tier).
    pub unload_seconds: u32,
    /// The chat reads its replies aloud: [`SPEAK_REPLIES`].
    pub speak_replies: String,
    /// The microphone waits for the assistant's name, where a program asks for it (`wake`).
    pub wake_word: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            stt: "auto".into(),
            tts: "auto".into(),
            language: String::new(),
            vosk_size: "auto".into(),
            whisper_model: String::new(),
            remote_stt_profile: String::new(),
            remote_stt_model: "whisper-1".into(),
            remote_tts_profile: String::new(),
            remote_tts_model: "tts-1".into(),
            remote_tts_voice: "alloy".into(),
            piper_voice: String::new(),
            qwen_model: String::new(),
            qwen_voice: String::new(),
            rate: 1.0,
            pitch: 50,
            silence_seconds: 8,
            unload_seconds: 0,
            speak_replies: "voice".into(),
            wake_word: true,
        }
    }
}

pub fn path() -> PathBuf {
    if let Some(p) = std::env::var_os("LITE_VOICE_CONFIG") {
        return PathBuf::from(p);
    }
    crate::paths::config_dir().join("voice.json")
}

impl Config {
    pub fn load() -> Config {
        Config::load_from(&path()).unwrap_or_default()
    }

    pub fn load_from(p: &Path) -> Option<Config> {
        let bytes = std::fs::read(p).ok()?;
        let mut c: Config = serde_json::from_slice(&bytes).ok()?;
        c.tidy();
        Some(c)
    }

    pub fn save(&self) -> std::io::Result<()> {
        self.save_to(&path())
    }

    pub fn save_to(&self, p: &Path) -> std::io::Result<()> {
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d)?;
        }
        let json = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        let tmp = p.with_extension("json.tmp");
        std::fs::write(&tmp, json)?;
        std::fs::rename(tmp, p)
    }

    /// Values a hand-edited file may have wrong.
    pub fn tidy(&mut self) {
        let d = Config::default();
        if !STT.contains(&self.stt.as_str()) {
            self.stt = d.stt;
        }
        if !TTS.contains(&self.tts.as_str()) {
            self.tts = d.tts;
        }
        if !VOSK_SIZE.contains(&self.vosk_size.as_str()) {
            self.vosk_size = d.vosk_size;
        }
        if !WHISPER_MODEL.contains(&self.whisper_model.as_str()) {
            self.whisper_model = d.whisper_model;
        }
        if !QWEN_MODEL.contains(&self.qwen_model.as_str()) {
            self.qwen_model = d.qwen_model;
        }
        if !SPEAK_REPLIES.contains(&self.speak_replies.as_str()) {
            self.speak_replies = d.speak_replies;
        }
        if !self.rate.is_finite() {
            self.rate = 1.0;
        }
        self.rate = self.rate.clamp(0.5, 2.0);
        self.pitch = self.pitch.min(99);
        self.silence_seconds = self.silence_seconds.clamp(3, 30);
        self.unload_seconds = self.unload_seconds.min(3600);
        for (v, def) in [(&mut self.remote_stt_model, "whisper-1"), (&mut self.remote_tts_model, "tts-1"), (&mut self.remote_tts_voice, "alloy")] {
            if v.trim().is_empty() {
                *v = def.into();
            }
        }
    }

    /// The language to listen and speak in.
    pub fn language(&self) -> String {
        if self.language.trim().is_empty() {
            crate::lang::interface()
        } else {
            self.language.trim().to_ascii_lowercase()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bad_file_is_tidied() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("voice.json");
        std::fs::write(&p, r#"{"stt":"parrot","whisper_model":"huge","tts":"qwen","qwen_model":"70b","rate":9,"silence_seconds":1,"remote_tts_voice":" "}"#).unwrap();
        let c = Config::load_from(&p).unwrap();
        assert_eq!((c.stt.as_str(), c.whisper_model.as_str()), ("auto", ""));
        assert_eq!((c.tts.as_str(), c.qwen_model.as_str()), ("qwen", ""));
        assert_eq!(c.rate, 2.0);
        assert_eq!(c.silence_seconds, 3);
        assert_eq!(c.remote_tts_voice, "alloy");
        c.save_to(&p).unwrap();
        assert_eq!(Config::load_from(&p).unwrap(), c);
    }
}
