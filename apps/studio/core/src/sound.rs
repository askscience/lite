//! Sound files in and out. WAV is read and written here ([`crate::wav`]); the
//! other formats are read by lite-audio (MP3, FLAC, Ogg Vorbis, M4A, AIFF), and
//! what it does not know (Opus) by ffmpeg when it is there. FLAC is written in
//! Rust, the formats that lose something by ffmpeg.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::OnceLock;

use crate::wav::{decode_wav, encode_wav_bits, Decoded};

/// Extensions the library lists and a clip can play.
pub const READS: &[&str] = &["wav", "flac", "mp3", "ogg", "oga", "opus", "m4a", "aac", "aif", "aiff"];

/// Longest file kept decoded: what the cache holds (about 20 minutes of stereo
/// at 48 kHz), whatever a compressed file weighs.
const MAX_FRAMES: usize = 60_000_000;

pub fn ext_of(name: &str) -> String {
    name.rsplit_once('.').map(|e| e.1.to_ascii_lowercase()).unwrap_or_default()
}

pub fn reads(name: &str) -> bool {
    READS.contains(&ext_of(name).as_str())
}

/// The name without the ending of a file Studio reads or writes.
pub fn stem(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some((s, _)) if !s.is_empty() && (reads(name) || crate::midi::is_midi(name)) => s,
        _ => name,
    }
}

/// Reads a file whole: at most two channels, at its own rate.
pub fn read(path: &Path) -> Result<Decoded, String> {
    let name = path.to_string_lossy();
    if ext_of(&name) == "wav" {
        let bytes = std::fs::read(path).map_err(|e| format!("cannot read {name}: {e}"))?;
        if let Ok(mut d) = decode_wav(&bytes) {
            d.channels.truncate(2);
            return Ok(d);
        }
    }
    let ours = decode(path);
    match ours {
        Err(e) if has_ffmpeg() => by_ffmpeg(path).map_err(|f| format!("{e}; {f}")),
        r => r,
    }
}

fn decode(path: &Path) -> Result<Decoded, String> {
    let mut d = lite_audio::decode::Decoder::open_file(path)?;
    let mut channels = Vec::new();
    while d.next_float(&mut channels)? {
        if channels.first().is_some_and(|c| c.len() > MAX_FRAMES) {
            return Err("the sound file is too long".into());
        }
    }
    done(d.rate, channels)
}

fn done(sample_rate: u32, mut channels: Vec<Vec<f32>>) -> Result<Decoded, String> {
    if sample_rate == 0 || channels.first().is_none_or(|c| c.is_empty()) {
        return Err("the sound file is empty".into());
    }
    for v in channels.iter_mut().flatten().filter(|v| !v.is_finite()) {
        *v = 0.0;
    }
    Ok(Decoded { sample_rate, channels })
}

/// Is ffmpeg installed? Asked once.
pub fn has_ffmpeg() -> bool {
    static F: OnceLock<bool> = OnceLock::new();
    *F.get_or_init(|| std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("ffmpeg").is_file())))
}

fn ffmpeg() -> Command {
    let mut c = Command::new("ffmpeg");
    c.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"]);
    c
}

fn last_line(err: &[u8]) -> String {
    format!("ffmpeg: {}", String::from_utf8_lossy(err).lines().last().unwrap_or("failed").trim())
}

fn by_ffmpeg(path: &Path) -> Result<Decoded, String> {
    const RATE: u32 = 48_000;
    let limit = (MAX_FRAMES / RATE as usize).to_string();
    // "file:": a name with a colon is no protocol.
    let mut from = std::ffi::OsString::from("file:");
    from.push(path);
    let out = ffmpeg().arg("-i").arg(from).args(["-vn", "-t", &limit, "-ac", "2", "-ar", "48000", "-f", "f32le", "-"]).stdin(Stdio::null()).output().map_err(|e| format!("ffmpeg: {e}"))?;
    if !out.status.success() {
        return Err(last_line(&out.stderr));
    }
    let mut ch = vec![Vec::with_capacity(out.stdout.len() / 8), Vec::with_capacity(out.stdout.len() / 8)];
    for f in out.stdout.chunks_exact(8) {
        ch[0].push(f32::from_le_bytes([f[0], f[1], f[2], f[3]]));
        ch[1].push(f32::from_le_bytes([f[4], f[5], f[6], f[7]]));
    }
    done(RATE, ch)
}

/// What an export is written as.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Format {
    #[default]
    Wav,
    Flac,
    Mp3,
    Ogg,
    Opus,
    /// The notes, not the sound.
    Midi,
}

impl Format {
    pub const ALL: [Format; 6] = [Format::Wav, Format::Flac, Format::Mp3, Format::Ogg, Format::Opus, Format::Midi];

    pub fn ext(self) -> &'static str {
        match self {
            Format::Wav => "wav",
            Format::Flac => "flac",
            Format::Mp3 => "mp3",
            Format::Ogg => "ogg",
            Format::Opus => "opus",
            Format::Midi => "mid",
        }
    }

    /// Its name; the same in every language.
    pub fn label(self) -> &'static str {
        match self {
            Format::Wav => "WAV",
            Format::Flac => "FLAC",
            Format::Mp3 => "MP3 320 kbit/s",
            Format::Ogg => "Ogg Vorbis",
            Format::Opus => "Opus 192 kbit/s",
            Format::Midi => "MIDI",
        }
    }

    pub fn from_ext(ext: &str) -> Option<Format> {
        Format::ALL.into_iter().find(|f| f.ext() == ext)
    }

    fn needs_ffmpeg(self) -> bool {
        matches!(self, Format::Mp3 | Format::Ogg | Format::Opus)
    }

    /// What this computer can write.
    pub fn here() -> Vec<Format> {
        Format::ALL.into_iter().filter(|f| !f.needs_ffmpeg() || has_ffmpeg()).collect()
    }
}

/// A finished render as a file's bytes. `bits` counts for WAV and FLAC.
pub fn encode(channels: &[Vec<f32>], rate: u32, bits: u16, f: Format, title: &str) -> Result<Vec<u8>, String> {
    match f {
        Format::Wav => Ok(encode_wav_bits(channels, rate, bits)),
        Format::Flac => flac(channels, rate, bits),
        Format::Mp3 => lossy(channels, rate, title, "mp3", &["-c:a", "libmp3lame", "-b:a", "320k", "-id3v2_version", "3"]),
        Format::Ogg => lossy(channels, rate, title, "ogg", &["-c:a", "libvorbis", "-q:a", "7"]),
        Format::Opus => lossy(channels, rate, title, "opus", &["-c:a", "libopus", "-b:a", "192k"]),
        Format::Midi => Err("a sound cannot be written as notes".into()),
    }
}

fn flac(channels: &[Vec<f32>], rate: u32, bits: u16) -> Result<Vec<u8>, String> {
    use flacenc::component::BitRepr;
    use flacenc::error::Verify;
    const BLOCK: usize = 4096;
    let bits = if bits == 24 { 24 } else { 16 };
    // The very samples a WAV has, dither and all.
    let wav = encode_wav_bits(channels, rate, bits);
    let mut pcm: Vec<i32> = match bits {
        24 => wav[44..].chunks_exact(3).map(|b| i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8).collect(),
        _ => wav[44..].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as i32).collect(),
    };
    drop(wav);
    let ch = channels.len().clamp(1, 2);
    if pcm.is_empty() {
        return Err("nothing to write".into());
    }
    // The encoder takes no block shorter than 32 samples: a breath of silence.
    let last = pcm.len() / ch % BLOCK;
    if last > 0 && last < 32 {
        pcm.resize(pcm.len() + (32 - last) * ch, 0);
    }
    let mut c = flacenc::config::Encoder::default();
    c.block_size = BLOCK;
    let c = c.into_verified().map_err(|e| format!("FLAC: {e:?}"))?;
    let src = flacenc::source::MemSource::from_samples(&pcm, ch, bits as usize, rate as usize);
    let stream = flacenc::encode_with_fixed_block_size(&c, src, BLOCK).map_err(|e| format!("FLAC: {e:?}"))?;
    let mut sink = flacenc::bitsink::MemSink::<u8>::new();
    stream.write(&mut sink).map_err(|e| format!("FLAC: {e:?}"))?;
    let mut out = sink.into_inner();
    // A stream of fixed blocks says so: the shorter last one does not count,
    // and some decoders take two sizes for a stream of varying blocks.
    out[8..10].copy_from_slice(&(BLOCK as u16).to_be_bytes());
    out[10..12].copy_from_slice(&(BLOCK as u16).to_be_bytes());
    Ok(out)
}

fn lossy(channels: &[Vec<f32>], rate: u32, title: &str, ext: &str, codec: &[&str]) -> Result<Vec<u8>, String> {
    if !has_ffmpeg() {
        return Err(format!("writing {} files needs ffmpeg", ext.to_uppercase()));
    }
    // MP3 and Ogg need a file they can go back in; it is private and brief.
    let to = std::env::temp_dir().join(format!("lite-studio-{}-{}.{ext}", std::process::id(), crate::store::short_id()));
    let title = format!("title={title}");
    let mut child = ffmpeg().args(["-f", "wav", "-i", "-"]).args(codec).args(["-metadata", &title]).arg(&to).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().map_err(|e| format!("ffmpeg: {e}"))?;
    let wav = encode_wav_bits(channels, rate, 24);
    let mut into = child.stdin.take().ok_or("ffmpeg takes no input")?;
    let sent = into.write_all(&wav);
    drop(into);
    let out = child.wait_with_output().map_err(|e| format!("ffmpeg: {e}"));
    let bytes = std::fs::read(&to);
    let _ = std::fs::remove_file(&to);
    let out = out?;
    if !out.status.success() {
        return Err(last_line(&out.stderr));
    }
    sent.map_err(|e| format!("ffmpeg: {e}"))?;
    bytes.map_err(|e| format!("ffmpeg wrote nothing: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(rate: u32) -> Vec<Vec<f32>> {
        let one = |hz: f64| (0..rate as usize).map(|i| ((i as f64 / rate as f64 * hz * std::f64::consts::TAU).sin() * 0.5) as f32).collect::<Vec<_>>();
        vec![one(440.0), one(660.0)]
    }

    fn back(bytes: &[u8], ext: &str) -> Decoded {
        let p = std::env::temp_dir().join(format!("studio-sound-{}-{}.{ext}", std::process::id(), crate::store::short_id()));
        std::fs::write(&p, bytes).unwrap();
        let d = read(&p);
        std::fs::remove_file(&p).unwrap();
        d.unwrap()
    }

    #[test]
    fn flac_is_the_wav_sample_for_sample() {
        let t = tone(44_100);
        for bits in [16, 24] {
            let wav = decode_wav(&encode(&t, 44_100, bits, Format::Wav, "").unwrap()).unwrap();
            let f = back(&encode(&t, 44_100, bits, Format::Flac, "").unwrap(), "flac");
            assert_eq!((f.sample_rate, f.channels.len(), f.frames()), (44_100, 2, 44_100));
            assert!(f.channels == wav.channels, "{bits} bits");
        }
        // Mono, and a last block of a few samples.
        let short = back(&encode(&[vec![0.25; 4100]], 48_000, 16, Format::Flac, "").unwrap(), "flac");
        assert!(short.channels.len() == 1 && short.frames() >= 4100);
    }

    #[test]
    fn what_ffmpeg_writes_is_read() {
        if !has_ffmpeg() {
            return;
        }
        for f in [Format::Mp3, Format::Ogg, Format::Opus] {
            let d = back(&encode(&tone(48_000), 48_000, 16, f, "A \"title\"").unwrap(), f.ext());
            let secs = d.frames() as f64 / d.sample_rate as f64;
            assert!((secs - 1.0).abs() < 0.08, "{f:?} {secs}");
            let mid = &d.channels[0][d.frames() / 4..d.frames() / 2];
            let peak = mid.iter().fold(0.0f32, |m, v| m.max(v.abs()));
            assert!((peak - 0.5).abs() < 0.05, "{f:?} {peak}");
        }
    }

    #[test]
    fn aiff_is_read() {
        // A tenth of a second, mono, 16 bits, 8 kHz.
        let pcm: Vec<u8> = (0..800i16).flat_map(|i| (i * 20).to_be_bytes()).collect();
        let mut b = b"FORM".to_vec();
        b.extend((4 + 26 + 16 + pcm.len() as u32).to_be_bytes());
        b.extend(b"AIFFCOMM");
        b.extend(18u32.to_be_bytes());
        b.extend(1u16.to_be_bytes());
        b.extend(800u32.to_be_bytes());
        b.extend(16u16.to_be_bytes());
        b.extend([0x40, 0x0b, 0xfa, 0, 0, 0, 0, 0, 0, 0]);
        b.extend(b"SSND");
        b.extend((8 + pcm.len() as u32).to_be_bytes());
        b.extend([0u8; 8]);
        b.extend(&pcm);
        let d = back(&b, "aiff");
        assert_eq!((d.sample_rate, d.frames()), (8_000, 800));
        assert!((d.channels[0][100] - 2000.0 / 32768.0).abs() < 1e-4);
    }

    #[test]
    fn names() {
        assert!(reads("A.MP3") && reads("x.aiff") && !reads("x.txt") && !reads("mp3"));
        assert_eq!([stem("a.b.flac"), stem("Song.mid"), stem("notes.v2"), stem(".wav")], ["a.b", "Song", "notes.v2", ".wav"]);
    }
}
