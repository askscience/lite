//! OpenAI-compatible speech endpoints: `POST /audio/transcriptions` (a WAV
//! sent as multipart form data) and `POST /audio/speech` (JSON in, WAV out).
//! OpenAI, Groq and local servers such as faster-whisper-server, Speaches
//! or Kokoro-FastAPI answer them.
//!
//! The URL and key come from a saved setup of Settings › Assistant
//! (`lite-ai`'s `ai.json`): the voice settings only name it. The key goes in
//! the `Authorization` header and never into a message or a log.

use std::time::Duration;

use crate::config::{Config, CHAT_PROFILE};

/// Where a request goes.
#[derive(Clone, PartialEq, Eq)]
pub struct Endpoint {
    /// Up to and including `/v1`, no trailing slash.
    pub base: String,
    pub key: String,
}

impl std::fmt::Debug for Endpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Endpoint").field("base", &self.base).field("key", &if self.key.is_empty() { "" } else { "***" }).finish()
    }
}

/// The endpoint a voice setting names: a saved setup's id, or the chat's own.
pub fn resolve(profile: &str, ai: &lite_ai::Config) -> Option<Endpoint> {
    let profile = profile.trim();
    if profile.is_empty() {
        return None;
    }
    let (base, key) = if profile == CHAT_PROFILE {
        let ep = ai.endpoint();
        (ep.base, ep.key)
    } else {
        let p = ai.profiles.iter().find(|p| p.id == profile)?;
        let base = if p.provider == "ollama" { format!("{}/v1", lite_ai::config::trim_base(&p.base_url)) } else { lite_ai::config::trim_base(&p.base_url) };
        (base, p.api_key.trim().to_string())
    };
    (!base.is_empty()).then_some(Endpoint { base, key })
}

/// Speech-to-text and text-to-speech endpoints of these settings.
pub fn endpoints(cfg: &Config) -> (Option<Endpoint>, Option<Endpoint>) {
    let ai = lite_ai::Config::load();
    (resolve(&cfg.remote_stt_profile, &ai), resolve(&cfg.remote_tts_profile, &ai))
}

fn client(timeout: Duration) -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder().timeout(timeout).connect_timeout(Duration::from_secs(8)).build().map_err(|e| e.to_string())
}

fn status_error(status: reqwest::StatusCode, body: &[u8]) -> String {
    // The server's own message when it gives one (never echoes the key).
    let msg = serde_json::from_slice::<serde_json::Value>(body).ok().and_then(|v| v.pointer("/error/message").and_then(|m| m.as_str()).map(|s| s.chars().take(160).collect::<String>()));
    match msg {
        Some(m) => format!("HTTP {}: {m}", status.as_u16()),
        None => format!("HTTP {}", status.as_u16()),
    }
}

/// A 16-bit mono WAV file of `samples` at `rate`.
pub fn wav_bytes(samples: &[i16], rate: u32) -> Vec<u8> {
    let data = samples.len() as u32 * 2;
    let mut v = Vec::with_capacity(44 + data as usize);
    v.extend_from_slice(b"RIFF");
    v.extend_from_slice(&(36 + data).to_le_bytes());
    v.extend_from_slice(b"WAVEfmt ");
    v.extend_from_slice(&16u32.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&rate.to_le_bytes());
    v.extend_from_slice(&(rate * 2).to_le_bytes());
    v.extend_from_slice(&2u16.to_le_bytes());
    v.extend_from_slice(&16u16.to_le_bytes());
    v.extend_from_slice(b"data");
    v.extend_from_slice(&data.to_le_bytes());
    for s in samples {
        v.extend_from_slice(&s.to_le_bytes());
    }
    v
}

/// The multipart body of a transcription request and its boundary.
pub fn transcription_form(wav: &[u8], model: &str, language: &str) -> (String, Vec<u8>) {
    let boundary = format!("lite-voice-{:016x}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0));
    let mut b = Vec::with_capacity(wav.len() + 512);
    let field = |b: &mut Vec<u8>, name: &str, value: &str| {
        b.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n").as_bytes());
    };
    field(&mut b, "model", model);
    if !language.is_empty() {
        field(&mut b, "language", language);
    }
    field(&mut b, "response_format", "json");
    b.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"speech.wav\"\r\nContent-Type: audio/wav\r\n\r\n").as_bytes());
    b.extend_from_slice(wav);
    b.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    (boundary, b)
}

/// Sends 16 kHz mono speech; the text heard.
pub fn transcribe(ep: &Endpoint, model: &str, language: &str, samples: &[i16], rate: u32) -> Result<String, String> {
    let wav = wav_bytes(samples, rate);
    let (boundary, body) = transcription_form(&wav, model, language);
    let mut req = client(Duration::from_secs(60))?.post(format!("{}/audio/transcriptions", ep.base)).header("Content-Type", format!("multipart/form-data; boundary={boundary}")).body(body);
    if !ep.key.is_empty() {
        req = req.bearer_auth(&ep.key);
    }
    let resp = req.send().map_err(|e| without_url(e.to_string()))?;
    let status = resp.status();
    let bytes = resp.bytes().map_err(|e| without_url(e.to_string()))?;
    if !status.is_success() {
        return Err(status_error(status, &bytes));
    }
    let v: serde_json::Value = serde_json::from_slice(&bytes).map_err(|e| format!("not JSON: {e}"))?;
    Ok(v.get("text").and_then(|t| t.as_str()).unwrap_or("").trim().to_string())
}

/// Synthesizes `text`; the sound file the server gave (WAV asked).
pub fn speech(ep: &Endpoint, model: &str, voice: &str, speed: f32, text: &str) -> Result<Vec<u8>, String> {
    let body = serde_json::json!({ "model": model, "voice": voice, "input": text, "response_format": "wav", "speed": speed });
    let mut req = client(Duration::from_secs(60))?.post(format!("{}/audio/speech", ep.base)).header("Content-Type", "application/json").body(body.to_string());
    if !ep.key.is_empty() {
        req = req.bearer_auth(&ep.key);
    }
    let resp = req.send().map_err(|e| without_url(e.to_string()))?;
    let status = resp.status();
    let bytes = resp.bytes().map_err(|e| without_url(e.to_string()))?;
    if !status.is_success() {
        return Err(status_error(status, &bytes));
    }
    Ok(bytes.to_vec())
}

/// reqwest's errors name the URL; keep only the reason.
fn without_url(e: String) -> String {
    match e.find(" for url (") {
        Some(i) => {
            let rest = &e[i + 10..];
            match rest.find(')') {
                Some(j) => format!("{}{}", &e[..i], &rest[j + 1..]),
                None => e[..i].to_string(),
            }
        }
        None => e,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_resolve_without_copying_the_key() {
        let mut ai = lite_ai::Config { provider: "openai".into(), openai_base_url: "https://api.example.com/v1/".into(), openai_api_key: "sk-secret".into(), ..Default::default() };
        ai.profiles.push(lite_ai::Profile { id: "groq".into(), name: "Groq".into(), provider: "openai".into(), base_url: "https://api.groq.com/openai/v1".into(), api_key: "gsk".into(), model: "x".into(), ..Default::default() });
        let chat = resolve(CHAT_PROFILE, &ai).unwrap();
        assert_eq!(chat.base, "https://api.example.com/v1");
        assert!(!format!("{chat:?}").contains("sk-secret"));
        assert_eq!(resolve("groq", &ai).unwrap().base, "https://api.groq.com/openai/v1");
        assert!(resolve("", &ai).is_none());
        assert!(resolve("missing", &ai).is_none());
    }

    #[test]
    fn the_form_has_every_field() {
        let wav = wav_bytes(&[0, 1, -1], 16_000);
        assert_eq!(wav.len(), 44 + 6);
        let (b, body) = transcription_form(&wav, "whisper-1", "it");
        let text = String::from_utf8_lossy(&body);
        assert!(text.contains("name=\"model\"\r\n\r\nwhisper-1\r\n"));
        assert!(text.contains("name=\"language\"\r\n\r\nit\r\n"));
        assert!(text.contains("filename=\"speech.wav\""));
        assert!(text.ends_with(&format!("--{b}--\r\n")));
    }

    #[test]
    fn urls_leave_errors() {
        assert_eq!(without_url("error sending request for url (https://x/v1/audio/speech): timed out".into()), "error sending request: timed out");
    }
}
