//! Decoding with symphonia into interleaved 16-bit stereo, the volume
//! applied in the same pass.

use std::fs::File;
use std::path::Path;

use symphonia::core::audio::{AudioBuffer, AudioBufferRef, Signal};
use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::conv::IntoSample;
use symphonia::core::errors::Error;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::{MediaSource, MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::{MetadataOptions, MetadataRevision, StandardTagKey, StandardVisualKey};
use symphonia::core::probe::Hint;
use symphonia::core::sample::Sample;
use symphonia::core::units::{Time, TimeBase};

pub struct Decoder {
    format: Box<dyn FormatReader>,
    dec: Box<dyn symphonia::core::codecs::Decoder>,
    track: u32,
    /// The sample rate of what comes out (may change in a stream).
    pub rate: u32,
    /// Seconds, when the container knows.
    pub duration: Option<f64>,
    time_base: Option<TimeBase>,
    /// After an accurate seek: frames before this timestamp are dropped.
    skip_to: Option<u64>,
    /// The codec, for the status line ("mp3", "flac", ...).
    pub codec: &'static str,
}

/// The extension a MIME type stands for, as a hint to the prober.
pub fn ext_for_mime(mime: &str) -> Option<&'static str> {
    Some(match mime {
        "audio/mpeg" | "audio/mp3" | "audio/mpeg3" | "audio/x-mpeg" => "mp3",
        "audio/aac" | "audio/aacp" | "audio/x-aac" => "aac",
        "audio/mp4" | "audio/x-m4a" | "audio/m4a" => "m4a",
        "audio/ogg" | "application/ogg" | "audio/vorbis" | "audio/x-ogg" => "ogg",
        "audio/flac" | "audio/x-flac" => "flac",
        "audio/wav" | "audio/x-wav" | "audio/wave" => "wav",
        "audio/aiff" | "audio/x-aiff" => "aiff",
        _ => return None,
    })
}

/// What a file says about itself: its title, who plays, the album, the front
/// cover's bytes (JPEG or PNG) and its length in seconds.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tags {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub cover: Option<Vec<u8>>,
    pub duration: Option<f64>,
}

impl Tags {
    fn take(&mut self, rev: &MetadataRevision) {
        for t in rev.tags() {
            let to = match t.std_key {
                Some(StandardTagKey::TrackTitle) => &mut self.title,
                Some(StandardTagKey::Artist) => &mut self.artist,
                Some(StandardTagKey::Album) => &mut self.album,
                _ => continue,
            };
            if to.is_empty() {
                *to = t.value.to_string().trim().to_string();
            }
        }
        if self.cover.is_none() {
            let v = rev.visuals();
            let best = v.iter().find(|v| v.usage == Some(StandardVisualKey::FrontCover)).or(v.first());
            self.cover = best.map(|v| v.data.to_vec());
        }
    }
}

/// Reads the tags of a file, nothing decoded. An error when it is no sound
/// file symphonia knows.
pub fn tags(path: &Path) -> Result<Tags, String> {
    let f = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut hint = Hint::new();
    if let Some(e) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(&e.to_ascii_lowercase());
    }
    let mss = MediaSourceStream::new(Box::new(f), MediaSourceStreamOptions { buffer_len: 64 * 1024 });
    let mut probed = symphonia::default::get_probe().format(&hint, mss, &FormatOptions::default(), &MetadataOptions::default()).map_err(|e| format!("unsupported format: {e}"))?;
    let mut out = Tags::default();
    if let Some(rev) = probed.format.metadata().skip_to_latest() {
        out.take(rev);
    }
    // The tags before the stream (ID3v2 on an MP3).
    if let Some(mut m) = probed.metadata.get() {
        if let Some(rev) = m.skip_to_latest() {
            out.take(rev);
        }
    }
    out.duration = probed.format.tracks().iter().find(|t| t.codec_params.codec != CODEC_TYPE_NULL).and_then(|t| Some(seconds(t.codec_params.n_frames?, t.codec_params.time_base, t.codec_params.sample_rate.unwrap_or(44_100))));
    Ok(out)
}

fn seconds(frames: u64, tb: Option<TimeBase>, rate: u32) -> f64 {
    match tb {
        Some(tb) => {
            let t = tb.calc_time(frames);
            t.seconds as f64 + t.frac
        }
        None => frames as f64 / rate.max(1) as f64,
    }
}

impl Decoder {
    pub fn open_file(path: &Path) -> Result<Decoder, String> {
        let f = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let ext = path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase());
        Decoder::open(Box::new(f), ext.as_deref())
    }

    pub fn open(src: Box<dyn MediaSource>, ext: Option<&str>) -> Result<Decoder, String> {
        let mss = MediaSourceStream::new(src, MediaSourceStreamOptions { buffer_len: 64 * 1024 });
        let mut hint = Hint::new();
        if let Some(e) = ext {
            hint.with_extension(e);
        }
        let opts = FormatOptions { enable_gapless: true, ..Default::default() };
        let probed = symphonia::default::get_probe().format(&hint, mss, &opts, &MetadataOptions::default()).map_err(|e| format!("unsupported format: {e}"))?;
        let format = probed.format;
        let track = format.tracks().iter().find(|t| t.codec_params.codec != CODEC_TYPE_NULL).ok_or("no audio track")?;
        let params = track.codec_params.clone();
        let dec = symphonia::default::get_codecs().make(&params, &DecoderOptions::default()).map_err(|e| format!("unsupported codec: {e}"))?;
        let codec = symphonia::default::get_codecs().get_codec(params.codec).map(|d| d.short_name).unwrap_or("?");
        let rate = params.sample_rate.unwrap_or(44_100);
        let duration = params.n_frames.map(|n| seconds(n, params.time_base, rate));
        Ok(Decoder { track: track.id, format, dec, rate, duration, time_base: params.time_base, skip_to: None, codec })
    }

    /// Decodes the next packet onto `out` (stereo, `vol` applied). False at
    /// the end of the stream.
    pub fn next(&mut self, out: &mut Vec<i16>, vol: f32) -> Result<bool, String> {
        self.packet(|buf, skip| convert(buf, skip, vol, out))
    }

    /// The same for who works on the sound: the next packet as it is, one list
    /// a channel (the first two at most), nothing rounded or clipped.
    pub fn next_float(&mut self, out: &mut Vec<Vec<f32>>) -> Result<bool, String> {
        self.packet(|buf, skip| {
            let mut whole = buf.make_equivalent::<f32>();
            buf.convert(&mut whole);
            let n = whole.spec().channels.count().min(2);
            out.resize_with(out.len().max(n), Vec::new);
            for (c, to) in out.iter_mut().enumerate().filter(|_| n > 0) {
                to.extend_from_slice(whole.chan(c.min(n - 1)).get(skip..).unwrap_or(&[]));
            }
        })
    }

    fn packet(&mut self, mut take: impl FnMut(&AudioBufferRef, usize)) -> Result<bool, String> {
        let mut errors = 0;
        loop {
            let packet = match self.format.next_packet() {
                Ok(p) => p,
                Err(Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(false),
                Err(Error::IoError(e)) if e.kind() == std::io::ErrorKind::Interrupted => return Ok(false),
                Err(Error::ResetRequired) => {
                    self.dec.reset();
                    continue;
                }
                Err(e) => return Err(e.to_string()),
            };
            if packet.track_id() != self.track {
                continue;
            }
            let ts = packet.ts();
            match self.dec.decode(&packet) {
                Ok(buf) => {
                    let rate = buf.spec().rate;
                    if rate != 0 {
                        self.rate = rate;
                    }
                    let mut skip = 0usize;
                    if let Some(to) = self.skip_to {
                        if ts + (buf.frames() as u64) <= to {
                            continue;
                        }
                        skip = to.saturating_sub(ts) as usize;
                        self.skip_to = None;
                    }
                    take(&buf, skip);
                    return Ok(true);
                }
                Err(Error::DecodeError(_)) => {
                    // A damaged frame (or a stream picked up mid-frame): skip it.
                    errors += 1;
                    if errors > 100 {
                        return Err("too many damaged frames".into());
                    }
                }
                Err(Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(false),
                Err(e) => return Err(e.to_string()),
            }
        }
    }

    /// Goes to `secs`; returns where it landed.
    pub fn seek(&mut self, secs: f64) -> Result<f64, String> {
        let to = self.format.seek(SeekMode::Accurate, SeekTo::Time { time: Time::from(secs.max(0.0)), track_id: Some(self.track) }).map_err(|e| e.to_string())?;
        self.dec.reset();
        self.skip_to = Some(to.required_ts);
        Ok(match self.time_base {
            Some(tb) => {
                let t = tb.calc_time(to.required_ts);
                t.seconds as f64 + t.frac
            }
            None => to.required_ts as f64 / self.rate as f64,
        })
    }
}

fn convert(buf: &AudioBufferRef, skip: usize, vol: f32, out: &mut Vec<i16>) {
    match buf {
        AudioBufferRef::F32(b) => stereo(b, skip, vol, out),
        AudioBufferRef::S16(b) => stereo(b, skip, vol, out),
        AudioBufferRef::S32(b) => stereo(b, skip, vol, out),
        AudioBufferRef::S24(b) => stereo(b, skip, vol, out),
        AudioBufferRef::F64(b) => stereo(b, skip, vol, out),
        AudioBufferRef::U8(b) => stereo(b, skip, vol, out),
        AudioBufferRef::U16(b) => stereo(b, skip, vol, out),
        AudioBufferRef::U24(b) => stereo(b, skip, vol, out),
        AudioBufferRef::U32(b) => stereo(b, skip, vol, out),
        AudioBufferRef::S8(b) => stereo(b, skip, vol, out),
    }
}

/// The first two channels (a mono one twice), scaled and clipped.
fn stereo<S: Sample + IntoSample<f32>>(b: &AudioBuffer<S>, skip: usize, vol: f32, out: &mut Vec<i16>) {
    let n = b.frames();
    if skip >= n || b.spec().channels.count() == 0 {
        return;
    }
    let l = &b.chan(0)[skip..n];
    let r = if b.spec().channels.count() > 1 { &b.chan(1)[skip..n] } else { l };
    let k = vol * 32767.0;
    out.reserve(l.len() * 2);
    for (a, c) in l.iter().zip(r) {
        let a: f32 = (*a).into_sample();
        let c: f32 = (*c).into_sample();
        out.push((a * k).clamp(-32768.0, 32767.0) as i16);
        out.push((c * k).clamp(-32768.0, 32767.0) as i16);
    }
}
