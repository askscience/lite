//! The shape of a sound as it goes by: a few points for each frame, taken from
//! its own samples, for who draws it (`voice wave ...`).

/// A point stands for this much sound.
pub const POINT_MS: f32 = 3.75;

/// Quieter than this (a fortieth of full scale) a sound is not made any larger.
const QUIET: f32 = 800.0;

/// Turns samples into points from -127 to 127, a quiet voice as tall as a loud one.
pub struct Scope {
    per: usize,
    peak: f32,
}

impl Scope {
    pub fn new(rate: u32) -> Scope {
        Scope { per: ((rate as f32 * POINT_MS / 1000.0).round() as usize).max(1), peak: QUIET }
    }

    /// One point for every [`POINT_MS`]: the sample furthest from silence.
    pub fn points(&mut self, samples: &[i16]) -> Vec<i8> {
        samples
            .chunks(self.per)
            .map(|c| {
                let v = f32::from(c.iter().copied().max_by_key(|s| s.unsigned_abs()).unwrap_or(0));
                // It follows a louder voice at once and forgets it in some seconds.
                self.peak = (self.peak * 0.9985).max(v.abs()).max(QUIET);
                (v / self.peak * 127.0) as i8
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_points_are_the_sound() {
        let mut s = Scope::new(16_000);
        assert!(s.points(&[0; 480]).iter().all(|p| *p == 0));
        assert_eq!(s.points(&[0; 480]).len(), 8);
        // 50 Hz: up for 10 ms, down for 10 ms.
        let tone: Vec<i16> = (0..960).map(|i| ((i as f32 / 16_000.0 * 50.0 * std::f32::consts::TAU).sin() * 9000.0) as i16).collect();
        let p = s.points(&tone);
        assert!(p[0] > 60 && p[1] > 100 && p[3] < 0 && p[4] < -100, "{p:?}");
        // The same said softly is as tall after a while, and a murmur stays one.
        let soft: Vec<i16> = tone.iter().map(|v| v / 4).collect();
        let tall = (0..80).map(|_| s.points(&soft)).last().unwrap();
        assert!(tall.iter().any(|v| *v > 100));
        let murmur: Vec<i16> = tone.iter().map(|v| v / 100).collect();
        assert!((0..200).map(|_| s.points(&murmur)).last().unwrap().iter().all(|v| v.abs() < 20));
    }
}
