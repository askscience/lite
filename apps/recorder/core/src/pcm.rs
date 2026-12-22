//! Sound in memory, without ffmpeg: decoding a recording (lite-audio's
//! symphonia: FLAC, WAV, MP3, Ogg Vorbis, AAC/M4A; not Opus) to mono PCM,
//! the waveform peaks the window draws, trimming, and the 16 kHz PCM
//! Whisper takes.

use std::path::Path;

use lite_audio::decode::Decoder;
use lite_audio::capture::Converter;
use serde_json::json;

use crate::flac;

/// Peak buckets a second (LiteAura's rate).
pub const PEAK_RATE: usize = 20;

/// The whole file as mono 16-bit samples at its own rate: (samples, rate).
pub fn decode_mono(path: &Path) -> Result<(Vec<i16>, u32), String> {
    let mut dec = Decoder::open_file(path)?;
    let mut stereo = Vec::new();
    let mut mono = Vec::new();
    while dec.next(&mut stereo, 1.0)? {
        mono.extend(stereo.chunks_exact(2).map(|p| ((p[0] as i32 + p[1] as i32) / 2) as i16));
        stereo.clear();
    }
    Ok((mono, dec.rate))
}

/// The samples at `to` Hz.
pub fn resample(pcm: &[i16], from: u32, to: u32) -> Vec<i16> {
    if from == to {
        return pcm.to_vec();
    }
    // The capture's converter: a box filter going down, linear going up.
    let mut c = Converter::new(from, to, 1);
    let mut out = Vec::with_capacity(pcm.len() * to as usize / from as usize + 8);
    c.process(pcm, &mut out);
    out
}

/// Waveform peaks: `{ rate, min, max }` in int8, [`PEAK_RATE`] buckets a second.
pub fn peaks(pcm: &[i16], rate: u32) -> serde_json::Value {
    let per = (rate as usize / PEAK_RATE).max(1);
    let (mut min, mut max) = (Vec::with_capacity(pcm.len() / per + 1), Vec::with_capacity(pcm.len() / per + 1));
    for c in pcm.chunks(per) {
        let (lo, hi) = c.iter().fold((0i16, 0i16), |(lo, hi), &s| (lo.min(s), hi.max(s)));
        min.push((lo as i32 * 127 / 32768) as i8);
        max.push((hi as i32 * 127 / 32767) as i8);
    }
    json!({ "rate": PEAK_RATE, "min": min, "max": max })
}

/// Keep `[start, end]` seconds of `src` as a FLAC file at `dst`; the new length.
pub fn trim(src: &Path, dst: &Path, start: f64, end: f64) -> Result<f64, String> {
    let (pcm, rate) = decode_mono(src)?;
    let a = ((start.max(0.0) * rate as f64) as usize).min(pcm.len());
    let b = ((end * rate as f64).ceil() as usize).clamp(a, pcm.len());
    if b - a < rate as usize / 5 {
        return Err("the part to keep must be at least 0.2 s long".into());
    }
    flac::write_file(dst, rate, &pcm[a..b])
}

/// `pcm` as a 16-bit mono WAV file.
pub fn write_wav(path: &Path, rate: u32, pcm: &[i16]) -> Result<(), String> {
    let data = (pcm.len() * 2) as u32;
    let mut b = Vec::with_capacity(44 + data as usize);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&rate.to_le_bytes());
    b.extend_from_slice(&(rate * 2).to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data.to_le_bytes());
    for s in pcm {
        b.extend_from_slice(&s.to_le_bytes());
    }
    std::fs::write(path, b).map_err(|e| e.to_string())
}

/// 16 kHz mono s16le bytes, what Whisper eats.
pub fn pcm16k_bytes(path: &Path) -> Result<Vec<u8>, String> {
    let (pcm, rate) = decode_mono(path)?;
    if pcm.is_empty() {
        return Err("the recording holds no audio".into());
    }
    Ok(resample(&pcm, rate, 16_000).iter().flat_map(|s| s.to_le_bytes()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(rate: u32, secs: f64) -> Vec<i16> {
        (0..(rate as f64 * secs) as usize).map(|i| ((i as f64 * 440.0 * std::f64::consts::TAU / rate as f64).sin() * 12000.0) as i16).collect()
    }

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("lite-recorder-pcm-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn flac_round_trip_trim_and_peaks() {
        let d = tmp("rt");
        let p = d.join("a.flac");
        let pcm = tone(24_000, 2.5);
        let mut w = flac::Writer::create(&p, 24_000).unwrap();
        for c in pcm.chunks(1000) {
            w.push(c).unwrap();
        }
        assert!(flac::needs_repair(&p));
        let secs = w.finish().unwrap();
        assert!((secs - 2.5).abs() < 1e-6, "{secs}");
        assert!(!flac::needs_repair(&p));
        let (back, rate) = decode_mono(&p).unwrap();
        assert_eq!(rate, 24_000);
        assert_eq!(back.len(), pcm.len());
        // Lossless (mono decoded as two equal channels, averaged).
        assert!(back.iter().zip(&pcm).all(|(a, b)| (a - b).abs() <= 1));
        let pk = peaks(&back, rate);
        assert_eq!(pk["min"].as_array().unwrap().len(), 50);
        assert!(pk["max"][10].as_i64().unwrap() > 40);

        let t = d.join("t.flac");
        let len = trim(&p, &t, 0.5, 1.75).unwrap();
        assert!((len - 1.25).abs() < 0.001, "{len}");
        assert!(trim(&p, &t, 1.0, 1.1).is_err());
        let b = pcm16k_bytes(&t).unwrap();
        assert!((b.len() as f64 / 2.0 / 16_000.0 - 1.25).abs() < 0.01);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_crashed_file_is_repaired() {
        let d = tmp("crash");
        let p = d.join("c.flac");
        let pcm = tone(24_000, 1.0);
        let mut w = flac::Writer::create(&p, 24_000).unwrap();
        w.push(&pcm).unwrap();
        // No finish: the process died. Whole frames are on disk.
        drop(w);
        assert!(flac::needs_repair(&p));
        let (back, rate) = decode_mono(&p).unwrap();
        assert_eq!(back.len(), 5 * flac::BLOCK);
        flac::repair(&p, back.len() as u64, rate).unwrap();
        assert!(!flac::needs_repair(&p));
        let dec = lite_audio::decode::Decoder::open_file(&p).unwrap();
        assert!((dec.duration.unwrap() - back.len() as f64 / 24_000.0).abs() < 1e-3);
        let _ = std::fs::remove_dir_all(d);
    }
}
