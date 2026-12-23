//! Spoken lines for a project: one narrator or a dialogue (a podcast with two
//! or three characters), said by the service the user chose ([`super::speech`]).
//! Every line is synthesised on its own, decoded to 48 kHz mono and laid end
//! to end with its pause, so the caller gets one WAV and the exact time of
//! each line (for captions and graphics in sync with the voice).

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::speech::{self, Service};
use crate::Result;

pub const SR: u32 = 48_000;
pub const MAX_LINES: usize = 120;
const MAX_CHARS: usize = 600;

#[derive(Clone, Debug)]
pub struct Line {
    pub speaker: String,
    pub text: String,
    /// Silence after the line, seconds.
    pub pause: f64,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct Timed {
    pub speaker: String,
    pub voice: String,
    pub text: String,
    /// Start and length inside the generated file, seconds.
    pub at: f64,
    pub dur: f64,
}

/// One voice per speaker: the caller's choice, else the next unused voice of
/// `known`, in order of first appearance. A service that lists no voices takes
/// any name; `default` (or the first known voice) speaks for who has none.
pub fn cast(known: &[String], default: &str, lines: &[Line], chosen: &HashMap<String, String>) -> Result<HashMap<String, String>> {
    let find = |v: &str| known.iter().find(|k| k.eq_ignore_ascii_case(v)).cloned().or_else(|| (known.is_empty() && !v.is_empty()).then(|| v.to_string()));
    let mut speakers: Vec<&str> = Vec::new();
    for l in lines {
        if !speakers.contains(&l.speaker.as_str()) {
            speakers.push(&l.speaker);
        }
    }
    let mut out: HashMap<String, String> = speakers.iter().filter_map(|s| Some((s.to_string(), find(chosen.get(*s)?)?))).collect();
    if speakers.len() == 1 && out.is_empty() {
        out.extend(find(default).map(|v| (speakers[0].to_string(), v)));
    }
    for s in speakers {
        if out.contains_key(s) {
            continue;
        }
        let v = known.iter().find(|v| !out.values().any(|u| u == *v)).or(known.first()).cloned().or_else(|| find(default));
        out.insert(s.to_string(), v.ok_or("this service lists no voices: name one")?);
    }
    Ok(out)
}

/// Any sound file's bytes to 48 kHz mono s16 through ffmpeg.
pub(crate) fn decode(bytes: &[u8]) -> Result<Vec<i16>> {
    let mut child = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-i", "pipe:0", "-ac", "1", "-ar", &SR.to_string(), "-f", "s16le", "pipe:1"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut to = child.stdin.take().ok_or("no input")?;
    let mut from = child.stdout.take().ok_or("no output")?;
    let mut raw = Vec::new();
    let read = std::thread::scope(|s| {
        s.spawn(move || {
            let _ = to.write_all(bytes);
        });
        from.read_to_end(&mut raw)
    });
    let _ = child.wait();
    read?;
    if raw.len() < 2 {
        return Err("the voice came back empty".into());
    }
    Ok(raw.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect())
}

/// Lay the lines end to end: (samples, timings). `speak` is injected so the
/// layout is testable without a sidecar.
pub fn assemble(
    lines: &[Line],
    voices: &HashMap<String, String>,
    mut speak: impl FnMut(&Line, &str) -> Result<Vec<i16>>,
) -> Result<(Vec<i16>, Vec<Timed>)> {
    let mut out: Vec<i16> = Vec::new();
    let mut timed = Vec::with_capacity(lines.len());
    for l in lines {
        let voice = voices.get(&l.speaker).cloned().unwrap_or_default();
        let mut s = speak(l, &voice)?;
        trim_silence(&mut s);
        let at = out.len() as f64 / SR as f64;
        let dur = s.len() as f64 / SR as f64;
        out.extend_from_slice(&s);
        out.extend(std::iter::repeat_n(
            0i16,
            (l.pause.clamp(0.0, 10.0) * SR as f64) as usize,
        ));
        timed.push(Timed {
            speaker: l.speaker.clone(),
            voice,
            text: l.text.clone(),
            at,
            dur,
        });
    }
    Ok((out, timed))
}

/// Drop leading and trailing near-silence (the engines pad both ends), so
/// pauses are the ones asked for.
pub fn trim_silence(s: &mut Vec<i16>) {
    const FLOOR: i16 = 300; // about -40 dBFS
    let pad = (SR / 50) as usize; // keep 20 ms around the speech
    let first = s.iter().position(|v| v.unsigned_abs() > FLOOR as u16);
    let last = s.iter().rposition(|v| v.unsigned_abs() > FLOOR as u16);
    if let (Some(a), Some(b)) = (first, last) {
        let a = a.saturating_sub(pad);
        let b = (b + pad + 1).min(s.len());
        s.truncate(b);
        s.drain(..a);
    }
}

/// A mono 16-bit WAV file of `pcm` (s16le bytes) at `rate`.
pub(crate) fn wav(pcm: &[u8], rate: u32) -> Vec<u8> {
    let mut f = wav_head(pcm.len() as u32, rate, 1);
    f.extend_from_slice(pcm);
    f
}

/// The 44 bytes before `data` bytes of 16-bit sound.
pub(crate) fn wav_head(data: u32, rate: u32, channels: u16) -> Vec<u8> {
    let frame = 2 * channels;
    let mut f = Vec::with_capacity(44 + data as usize);
    f.extend_from_slice(b"RIFF");
    f.extend_from_slice(&(36 + data).to_le_bytes());
    f.extend_from_slice(b"WAVEfmt ");
    f.extend_from_slice(&16u32.to_le_bytes());
    f.extend_from_slice(&1u16.to_le_bytes());
    f.extend_from_slice(&channels.to_le_bytes());
    f.extend_from_slice(&rate.to_le_bytes());
    f.extend_from_slice(&(rate * frame as u32).to_le_bytes());
    f.extend_from_slice(&frame.to_le_bytes());
    f.extend_from_slice(&16u16.to_le_bytes());
    f.extend_from_slice(b"data");
    f.extend_from_slice(&data.to_le_bytes());
    f
}

pub struct Request {
    pub service: Service,
    pub lang: String,
    pub speed: f32,
    pub lines: Vec<Line>,
    pub voices: HashMap<String, String>,
}

/// Synthesise everything into `<dir>/<stem>.wav`.
pub fn render(req: &Request, dir: &Path, stem: &str) -> Result<(PathBuf, Vec<Timed>)> {
    if req.lines.is_empty() {
        return Err("no lines to say".into());
    }
    if req.lines.len() > MAX_LINES {
        return Err(format!("at most {MAX_LINES} lines at a time").into());
    }
    if let Some(l) = req.lines.iter().find(|l| l.text.chars().count() > MAX_CHARS) {
        return Err(format!("a line is longer than {MAX_CHARS} characters; split it: {:.40}...", l.text).into());
    }
    let known = speech::voices(&req.service, &req.lang)?;
    let voices = cast(&known, &req.service.voice, &req.lines, &req.voices)?;
    let (samples, timed) = assemble(&req.lines, &voices, |l, v| speech::say(&req.service, &l.text, v, &req.lang, req.speed))?;
    std::fs::create_dir_all(dir)?;
    let path = dir.join(format!("{stem}.wav"));
    let pcm: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
    std::fs::write(&path, wav(&pcm, SR))?;
    Ok((path, timed))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(s: &str, t: &str, pause: f64) -> Line {
        Line { speaker: s.into(), text: t.into(), pause }
    }

    fn known(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn every_speaker_gets_a_distinct_voice() {
        let lines = [line("Anna", "a", 0.0), line("Luca", "b", 0.0), line("Anna", "c", 0.0), line("Sara", "d", 0.0)];
        let chosen = HashMap::from([("Luca".to_string(), "f2".to_string())]);
        let v = cast(&known(&["M1", "F1", "F2"]), "", &lines, &chosen).unwrap();
        assert_eq!(v["Luca"], "F2", "a chosen voice is kept, case-insensitively");
        assert_eq!((v["Anna"].as_str(), v["Sara"].as_str()), ("M1", "F1"));
        // A narrator takes the voice of the settings; a service without a
        // list takes any name, and needs one.
        assert_eq!(cast(&known(&["M1", "F1"]), "F1", &lines[..1], &HashMap::new()).unwrap()["Anna"], "F1");
        assert_eq!(cast(&[], "paola", &lines[..1], &HashMap::new()).unwrap()["Anna"], "paola");
        assert!(cast(&[], "", &lines, &chosen).is_err());
    }

    #[test]
    fn lines_are_laid_end_to_end_with_their_pauses() {
        let lines = [line("A", "one", 0.5), line("B", "two", 0.0)];
        let voices = cast(&known(&["M1", "F1"]), "", &lines, &HashMap::new()).unwrap();
        // Each fake line: 0.1 s of silence, 1 s of tone, 0.1 s of silence.
        let fake = |_: &Line, _: &str| -> Result<Vec<i16>> {
            let mut s = vec![0i16; 4800];
            s.extend(std::iter::repeat_n(8000i16, 48_000));
            s.extend(vec![0i16; 4800]);
            Ok(s)
        };
        let (samples, timed) = assemble(&lines, &voices, fake).unwrap();
        assert_eq!(timed[0].at, 0.0);
        assert!((timed[0].dur - 1.04).abs() < 0.01, "padding trimmed to 20 ms each side");
        assert!((timed[1].at - (timed[0].dur + 0.5)).abs() < 0.001);
        assert!((samples.len() as f64 / SR as f64 - (timed[1].at + timed[1].dur)).abs() < 0.001);
        assert_eq!(timed[1].voice, "F1");
    }

    /// A whole voice from a service of our own: a tone for each line.
    #[test]
    fn a_dialogue_is_spoken_by_a_stub_service() {
        let tone: Vec<u8> = (0..24_000).flat_map(|i| (((i as f32 * 0.06).sin() * 9000.0) as i16).to_le_bytes()).collect();
        let reply = wav(&tone, 24_000);
        let (url, seen) = speech::tests::stub(move |line, _| if line.contains("/audio/voices") { (200, br#"{"voices":["ann","bob"]}"#.to_vec()) } else { (200, reply.clone()) });
        let dir = std::env::temp_dir().join(format!("lite-capture-voice-{}", std::process::id()));
        let service = Service { id: speech::SERVER.into(), url, model: "m".into(), voice: String::new() };
        let rq = Request { service, lang: "en".into(), speed: 1.0, lines: vec![line("A", "one", 0.5), line("B", "two", 0.0)], voices: HashMap::new() };
        let (file, timed) = match render(&rq, &dir, "v") {
            Err(e) if e.to_string().contains("No such file") => return eprintln!("ffmpeg not available: skipped"),
            r => r.unwrap(),
        };
        assert_eq!((timed[0].voice.as_str(), timed[1].voice.as_str()), ("ann", "bob"));
        assert!((timed[1].at - 1.5).abs() < 0.05, "{timed:?}");
        assert!((std::fs::metadata(&file).unwrap().len() as f64 / 96_000.0 - 2.5).abs() < 0.1);
        let asked = String::from_utf8_lossy(&seen.lock().unwrap()[2].1).to_string();
        assert!(asked.contains("\"input\":\"two\"") && asked.contains("\"voice\":\"bob\"") && asked.contains("\"model\":\"m\""));
        let _ = std::fs::remove_dir_all(dir);
    }
}
