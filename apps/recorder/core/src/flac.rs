//! Recordings as FLAC, written while recording: lossless, small enough for
//! voice (about 30 KB a second at 24 kHz mono), decoded by lite-audio's
//! symphonia for playback, and encoded in pure Rust (`flacenc`, no codec
//! library to install).
//!
//! [`Writer`] appends one frame per 4096 samples and the file is synced at
//! least once a second, so a crash loses at most the last second. The
//! header written first says "length unknown"; [`Writer::finish`] writes
//! the real one. A file left without it (a crash) is still valid FLAC:
//! [`repair`] counts its samples and writes the header.

use std::fs::{File, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::path::Path;
use std::time::{Duration, Instant};

use flacenc::bitsink::MemSink;
use flacenc::component::{BitRepr, Stream, StreamInfo};
use flacenc::error::Verify;
use flacenc::source::{Fill, FrameBuf};

/// Samples per frame (per block).
pub const BLOCK: usize = 4096;
/// fLaC, the STREAMINFO block header and its 34 bytes.
const HEADER_LEN: u64 = 42;
const SYNC_EVERY: Duration = Duration::from_secs(1);

fn encoder() -> flacenc::error::Verified<flacenc::config::Encoder> {
    let mut c = flacenc::config::Encoder::default();
    // Fixed block size, one thread: steady and light on a small CPU.
    c.block_size = BLOCK;
    c.into_verified().expect("default FLAC config")
}

/// The 42 header bytes for `info`.
fn header(info: &StreamInfo) -> Result<Vec<u8>, String> {
    let stream = Stream::with_stream_info(info.clone());
    let mut sink = MemSink::<u8>::new();
    stream.write(&mut sink).map_err(|e| format!("FLAC header: {e:?}"))?;
    let mut bytes = sink.into_inner();
    // A fixed block size stream: min = max = BLOCK (bytes 8..12). The last,
    // shorter frame does not count (the FLAC spec), and decoders such as
    // symphonia take min != max for a variable block size stream.
    bytes[8..10].copy_from_slice(&(BLOCK as u16).to_be_bytes());
    bytes[10..12].copy_from_slice(&(BLOCK as u16).to_be_bytes());
    Ok(bytes)
}

/// A FLAC file being written, mono 16-bit.
pub struct Writer {
    file: File,
    config: flacenc::error::Verified<flacenc::config::Encoder>,
    info: StreamInfo,
    fb: FrameBuf,
    pending: Vec<i32>,
    frames: usize,
    samples: u64,
    rate: u32,
    synced: Instant,
    sink: MemSink<u8>,
}

impl Writer {
    /// Creates (or truncates) `path` for mono 16-bit audio at `rate` Hz.
    pub fn create(path: &Path, rate: u32) -> Result<Writer, String> {
        let info = StreamInfo::new(rate as usize, 1, 16).map_err(|e| format!("FLAC: {e:?}"))?;
        let mut file = OpenOptions::new().create(true).write(true).truncate(true).open(path).map_err(|e| e.to_string())?;
        file.write_all(&header(&info)?).map_err(|e| e.to_string())?;
        Ok(Writer {
            file,
            config: encoder(),
            info,
            fb: FrameBuf::with_size(1, BLOCK).map_err(|e| format!("FLAC: {e:?}"))?,
            pending: Vec::with_capacity(BLOCK * 2),
            frames: 0,
            samples: 0,
            rate,
            synced: Instant::now(),
            sink: MemSink::with_capacity(BLOCK * 16),
        })
    }

    /// Seconds written so far (whole frames and the samples waiting).
    pub fn seconds(&self) -> f64 {
        (self.samples + self.pending.len() as u64) as f64 / self.rate as f64
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// Appends `pcm`; whole frames go to the file at once.
    pub fn push(&mut self, pcm: &[i16]) -> Result<(), String> {
        self.pending.extend(pcm.iter().map(|&s| s as i32));
        while self.pending.len() >= BLOCK {
            self.frame(BLOCK)?;
        }
        if self.synced.elapsed() >= SYNC_EVERY {
            let _ = self.file.sync_data();
            self.synced = Instant::now();
        }
        Ok(())
    }

    fn frame(&mut self, n: usize) -> Result<(), String> {
        if n < BLOCK {
            // The last, short frame: a buffer of its own size.
            self.fb = FrameBuf::with_size(1, n.max(16)).map_err(|e| format!("FLAC: {e:?}"))?;
            if n < 16 {
                self.pending.resize(16, 0);
            }
        }
        let size = self.fb.size();
        self.fb.fill_interleaved(&self.pending[..size]).map_err(|e| format!("FLAC: {e:?}"))?;
        let frame = flacenc::encode_fixed_size_frame(&self.config, &self.fb, self.frames, &self.info).map_err(|e| format!("FLAC: {e:?}"))?;
        self.info.update_frame_info(&frame);
        self.sink.clear();
        frame.write(&mut self.sink).map_err(|e| format!("FLAC: {e:?}"))?;
        self.file.write_all(self.sink.as_slice()).map_err(|e| e.to_string())?;
        self.pending.drain(..size);
        self.frames += 1;
        self.samples += size as u64;
        Ok(())
    }

    /// Writes what waits and the real header; the length in seconds.
    pub fn finish(mut self) -> Result<f64, String> {
        if !self.pending.is_empty() {
            let n = self.pending.len();
            self.frame(n)?;
        }
        self.file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
        self.file.write_all(&header(&self.info)?).map_err(|e| e.to_string())?;
        self.file.sync_all().map_err(|e| e.to_string())?;
        Ok(self.samples as f64 / self.rate as f64)
    }
}

/// Writes `pcm` (mono 16-bit at `rate`) as a whole FLAC file.
pub fn write_file(path: &Path, rate: u32, pcm: &[i16]) -> Result<f64, String> {
    let mut w = Writer::create(path, rate)?;
    for chunk in pcm.chunks(BLOCK * 8) {
        w.push(chunk)?;
    }
    w.finish()
}

/// Is the header still the one written at the start (length unknown)?
pub fn needs_repair(path: &Path) -> bool {
    use std::io::Read;
    let mut h = [0u8; HEADER_LEN as usize];
    let Ok(mut f) = File::open(path) else { return false };
    if f.read_exact(&mut h).is_err() || &h[..4] != b"fLaC" {
        return false;
    }
    // STREAMINFO: bytes 8.. of the file; total samples are the low 36 bits
    // of bytes 21..26 (after rate, channels and bits).
    let total = ((h[21] as u64 & 0x0f) << 32) | (h[22] as u64) << 24 | (h[23] as u64) << 16 | (h[24] as u64) << 8 | h[25] as u64;
    total == 0
}

/// A file a crash left without its final header: the samples are counted
/// (decoding it) and the header written. The length in seconds.
pub fn repair(path: &Path, samples: u64, rate: u32) -> Result<(), String> {
    let mut info = StreamInfo::new(rate as usize, 1, 16).map_err(|e| format!("FLAC: {e:?}"))?;
    info.set_total_samples(samples as usize);
    // Frame sizes stay "unknown" (0 is allowed).
    let bytes = header(&info)?;
    let mut f = OpenOptions::new().write(true).open(path).map_err(|e| e.to_string())?;
    f.write_all(&bytes).map_err(|e| e.to_string())?;
    f.sync_all().map_err(|e| e.to_string())
}

