//! Energy voice activity detection and endpointing for "listen once",
//! LiteAura's browser gate (`docs/core/voice.md`, "Local VAD and
//! endpointing") with a noise floor: a frame is speech when its RMS is above
//! 0.012 of full scale and above 2.5 times the floor measured while nobody
//! speaks; speech starts after 90 ms of it (a click does not), and the
//! utterance ends after 900 ms of silence. Nothing heard for the settings'
//! wait (8 s by default) ends with nothing; 30 s of speech ends anyway.
//!
//! About 30 multiplications per millisecond of sound: nothing on any CPU.

/// A frame RMS (0..1 of full scale) above which the frame can be speech.
pub const SPEECH_RMS: f32 = 0.012;
/// Kept before the start so the first syllable is not clipped.
pub const PREROLL_MS: u32 = 400;
/// Trailing silence that ends an utterance.
pub const ENDPOINT_MS: u32 = 900;
/// Speech this long in a row starts an utterance.
pub const START_MS: u32 = 90;
/// An utterance never runs longer.
pub const MAX_MS: u32 = 30_000;
/// The floor rises slowly and falls fast toward quieter frames.
const FLOOR_UP: f32 = 0.02;
const FLOOR_DOWN: f32 = 0.3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// Nothing changed.
    None,
    /// Speech began (with this frame).
    Start,
    /// The utterance ended: enough silence after speech.
    End,
    /// Nobody spoke within the wait.
    Timeout,
    /// The utterance reached [`MAX_MS`].
    Max,
}

pub struct Endpointer {
    rate: u32,
    wait_ms: u32,
    floor: f32,
    /// Milliseconds since listening began, of speech in a row, of silence in a row.
    elapsed: f64,
    run: f64,
    silence: f64,
    speaking: bool,
    spoke_ms: f64,
    level: f32,
    done: bool,
}

/// RMS of a frame, 0..1 of full scale.
pub fn rms(frame: &[i16]) -> f32 {
    if frame.is_empty() {
        return 0.0;
    }
    let sum: f64 = frame.iter().map(|&s| (s as f64) * (s as f64)).sum();
    ((sum / frame.len() as f64).sqrt() / 32768.0) as f32
}

/// A level for the dots: -60 dBFS is 0, -10 dBFS is 1.
pub fn level_of(rms: f32) -> f32 {
    if rms <= 0.0 {
        return 0.0;
    }
    ((20.0 * rms.log10() + 60.0) / 50.0).clamp(0.0, 1.0)
}

impl Endpointer {
    /// `wait_ms`: how long to wait for speech to start.
    pub fn new(rate: u32, wait_ms: u32) -> Endpointer {
        Endpointer { rate, wait_ms, floor: 0.0, elapsed: 0.0, run: 0.0, silence: 0.0, speaking: false, spoke_ms: 0.0, level: 0.0, done: false }
    }

    pub fn speaking(&self) -> bool {
        self.speaking
    }

    /// The last frame's level for the dots (see [`level_of`]).
    pub fn level(&self) -> f32 {
        self.level
    }

    /// The threshold now.
    pub fn threshold(&self) -> f32 {
        SPEECH_RMS.max(self.floor * 2.5)
    }

    /// One frame (10 to 50 ms is best).
    pub fn push(&mut self, frame: &[i16]) -> Event {
        if self.done || frame.is_empty() {
            return Event::None;
        }
        let ms = frame.len() as f64 * 1000.0 / self.rate as f64;
        let r = rms(frame);
        self.level = level_of(r);
        self.elapsed += ms;
        let loud = r > self.threshold();
        if !self.speaking {
            // The floor follows the room while nobody speaks.
            if self.floor == 0.0 {
                self.floor = r;
            } else {
                let k = if r > self.floor { FLOOR_UP } else { FLOOR_DOWN };
                self.floor += (r - self.floor) * k;
            }
            if loud {
                self.run += ms;
                if self.run >= START_MS as f64 {
                    self.speaking = true;
                    self.silence = 0.0;
                    self.spoke_ms = self.run;
                    return Event::Start;
                }
            } else {
                self.run = 0.0;
            }
            if self.elapsed >= self.wait_ms as f64 {
                self.done = true;
                return Event::Timeout;
            }
            return Event::None;
        }
        self.spoke_ms += ms;
        // A little hysteresis: a word's quiet tail is still speech.
        if r > self.threshold() * 0.7 {
            self.silence = 0.0;
        } else {
            self.silence += ms;
            if self.silence >= ENDPOINT_MS as f64 {
                self.done = true;
                return Event::End;
            }
        }
        if self.spoke_ms >= MAX_MS as f64 {
            self.done = true;
            return Event::Max;
        }
        Event::None
    }
}

/// Keeps the last [`PREROLL_MS`] of samples before speech starts.
pub struct Preroll {
    buf: std::collections::VecDeque<i16>,
    cap: usize,
}

impl Preroll {
    pub fn new(rate: u32) -> Preroll {
        let cap = (rate as usize * PREROLL_MS as usize) / 1000;
        Preroll { buf: std::collections::VecDeque::with_capacity(cap), cap }
    }

    pub fn push(&mut self, frame: &[i16]) {
        for &s in frame {
            if self.buf.len() == self.cap {
                self.buf.pop_front();
            }
            self.buf.push_back(s);
        }
    }

    /// Everything kept, oldest first; the buffer is emptied.
    pub fn take(&mut self) -> Vec<i16> {
        self.buf.drain(..).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(n: usize, amp: f32, seed: &mut u32) -> Vec<i16> {
        (0..n)
            .map(|_| {
                *seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                (((*seed >> 16) as f32 / 32768.0 - 1.0) * amp * 32767.0) as i16
            })
            .collect()
    }

    fn tone(n: usize, amp: f32) -> Vec<i16> {
        (0..n).map(|i| ((i as f32 * 0.2).sin() * amp * 32767.0) as i16).collect()
    }

    #[test]
    fn speech_in_a_quiet_room_starts_and_ends() {
        let mut e = Endpointer::new(16_000, 8000);
        let mut seed = 1;
        let mut events = Vec::new();
        for _ in 0..30 {
            events.push(e.push(&noise(480, 0.002, &mut seed)));
        }
        for _ in 0..40 {
            events.push(e.push(&tone(480, 0.2)));
        }
        for _ in 0..40 {
            events.push(e.push(&noise(480, 0.002, &mut seed)));
        }
        let start = events.iter().position(|&x| x == Event::Start).unwrap();
        let end = events.iter().position(|&x| x == Event::End).unwrap();
        // Three 30 ms frames of speech start it; 900 ms of silence (30 frames) end it.
        assert_eq!(start, 32);
        assert_eq!(end, 70 + 29);
    }

    #[test]
    fn a_click_is_not_speech_and_silence_times_out() {
        let mut e = Endpointer::new(16_000, 3000);
        let mut seed = 7;
        assert_eq!(e.push(&tone(480, 0.5)), Event::None);
        let mut last = Event::None;
        for _ in 0..200 {
            last = e.push(&noise(480, 0.001, &mut seed));
            if last != Event::None {
                break;
            }
        }
        assert_eq!(last, Event::Timeout);
        assert!(!e.speaking());
    }

    #[test]
    fn a_noisy_room_raises_the_threshold() {
        let mut e = Endpointer::new(16_000, 8000);
        let mut seed = 3;
        for _ in 0..100 {
            assert_eq!(e.push(&noise(480, 0.08, &mut seed)), Event::None);
        }
        assert!(e.threshold() > SPEECH_RMS * 2.0);
    }

    #[test]
    fn preroll_keeps_the_last_400_ms() {
        let mut p = Preroll::new(16_000);
        for i in 0..10 {
            p.push(&[i as i16; 1600]);
        }
        let all = p.take();
        assert_eq!(all.len(), 6400);
        assert_eq!(all[0], 6);
        assert!(p.take().is_empty());
        assert_eq!(level_of(0.0), 0.0);
        assert!((level_of(1.0) - 1.0).abs() < 1e-6);
    }
}
