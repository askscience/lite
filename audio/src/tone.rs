//! Test signals: a sine tone as a 16-bit stereo WAV file, so tests never need
//! real music.

use std::io;
use std::path::Path;

/// `secs` seconds of `freq` Hz at `rate` Hz, at a quarter of full scale.
pub fn sine(freq: f32, secs: f32, rate: u32) -> Vec<i16> {
    let n = (secs * rate as f32) as usize;
    let mut out = Vec::with_capacity(n * 2);
    for i in 0..n {
        let v = ((i as f32 / rate as f32 * freq * std::f32::consts::TAU).sin() * 8192.0) as i16;
        out.push(v);
        out.push(v);
    }
    out
}

/// Writes [`sine`] as a WAV file.
pub fn write_wav(path: &Path, freq: f32, secs: f32, rate: u32) -> io::Result<()> {
    let mut w = crate::sink::WavWriter::create(path, rate)?;
    w.write(&sine(freq, secs, rate))?;
    w.finish()
}
