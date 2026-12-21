//! Rate conversion for a card that refuses the track's rate (most cards
//! take 44.1 and 48 kHz, so this is rarely used): cubic Hermite
//! interpolation on 16-bit stereo, streaming across calls.

pub struct Resampler {
    from: u32,
    to: u32,
    /// Position in input frames of the next output frame, relative to `hist[1]`.
    frac: f64,
    step: f64,
    /// The last three input frames of the previous call plus the current one.
    hist: [[f32; 2]; 4],
    primed: bool,
}

impl Resampler {
    pub fn new(from: u32, to: u32) -> Resampler {
        Resampler { from, to, frac: 0.0, step: from as f64 / to as f64, hist: [[0.0; 2]; 4], primed: false }
    }

    pub fn rates(&self) -> (u32, u32) {
        (self.from, self.to)
    }

    pub fn reset(&mut self) {
        self.frac = 0.0;
        self.primed = false;
    }

    /// Converts interleaved stereo `input`, appending to `out`.
    pub fn process(&mut self, input: &[i16], out: &mut Vec<i16>) {
        for f in input.as_chunks::<2>().0 {
            let s = [f[0] as f32, f[1] as f32];
            if !self.primed {
                self.hist = [s; 4];
                self.primed = true;
            }
            self.hist = [self.hist[1], self.hist[2], self.hist[3], s];
            // Output frames between hist[1] and hist[2].
            while self.frac < 1.0 {
                let t = self.frac as f32;
                for ch in 0..2 {
                    let (y0, y1, y2, y3) = (self.hist[0][ch], self.hist[1][ch], self.hist[2][ch], self.hist[3][ch]);
                    let c1 = 0.5 * (y2 - y0);
                    let c2 = y0 - 2.5 * y1 + 2.0 * y2 - 0.5 * y3;
                    let c3 = 0.5 * (y3 - y0) + 1.5 * (y1 - y2);
                    let v = ((c3 * t + c2) * t + c1) * t + y1;
                    out.push(v.clamp(-32768.0, 32767.0) as i16);
                }
                self.frac += self.step;
            }
            self.frac -= 1.0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_follow_the_ratio() {
        let mut r = Resampler::new(44_100, 48_000);
        let input = vec![0i16; 2 * 44_100];
        let mut out = Vec::new();
        r.process(&input[..44_100], &mut out);
        r.process(&input[44_100..], &mut out);
        let frames = out.len() / 2;
        assert!((47_990..=48_010).contains(&frames), "{frames}");
    }

    #[test]
    fn a_tone_keeps_its_level() {
        let mut r = Resampler::new(32_000, 48_000);
        let input: Vec<i16> = (0..32_000).flat_map(|i| {
            let v = ((i as f32 / 32_000.0 * 440.0 * std::f32::consts::TAU).sin() * 10_000.0) as i16;
            [v, v]
        }).collect();
        let mut out = Vec::new();
        r.process(&input, &mut out);
        let peak = out.iter().map(|s| s.unsigned_abs()).max().unwrap();
        assert!((9_800..=10_200).contains(&peak), "{peak}");
    }
}
