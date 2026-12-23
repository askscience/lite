//! The game's sounds, made on the spot: LiteAura's `sound.js`, whose WebAudio
//! graph becomes a small mixer of its own on [`lite_audio`]'s sink.
//!
//! The game says what is heard (`exports::hw_sounds`, see `game/src/sound.rs`):
//! where the character is and which way it faces, what goes on sounding (sirens,
//! its car's engine), how much background there is (traffic, birds by day,
//! crickets at night where it is green) and what has just happened (steps,
//! horns, bumps, quacks, pigeons, a reward). Every tenth of a second this thread
//! turns that into voices, to the left or right of the character and quieter
//! with distance; indoors the town is muffled.
//!
//! Turned off, the sound card is closed and the thread only empties the game's
//! queue, twice a second.

use std::f32::consts::{PI, TAU};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use happywalk_game::bridge::exports;
use lite_audio::resample::Resampler;
use lite_audio::sink::{self, Sink};
use lite_audio::Spec;
use serde::Deserialize;

const RATE: u32 = 48_000;
/// Sound buffered ahead: a step is heard soon enough.
const BUFFER_MS: u32 = 60;
/// Frames mixed at a time.
const BLOCK: usize = 480;
/// Blocks between two looks at the game (100 ms).
const POLL: usize = 10;
const HEARD_WITHIN: f32 = 48.0;
const MASTER: f32 = 0.55;

// ---------- what the game says ----------

#[derive(Deserialize, Default, Clone, Copy)]
struct Listener {
    x: f32,
    z: f32,
    facing: f32,
    indoors: bool,
}

#[derive(Deserialize, Default, Clone, Copy)]
struct Ambience {
    traffic: f32,
    green: f32,
    night: f32,
}

#[derive(Deserialize)]
struct Source {
    kind: String,
    what: String,
    x: f32,
    z: f32,
    #[serde(default)]
    speed: f32,
}

#[derive(Deserialize)]
struct Scene {
    listener: Listener,
    ambience: Ambience,
    sources: Vec<Source>,
}

#[derive(Deserialize)]
struct Event {
    kind: String,
    what: String,
    x: f32,
    z: f32,
}

#[derive(Deserialize)]
struct Heard {
    scene: Scene,
    events: Vec<Event>,
}

// ---------- the parts of a voice ----------

/// Small xorshift: noise and chance.
struct Dice(u32);

impl Dice {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 as f32 / u32::MAX as f32
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Wave {
    Sine,
    Triangle,
    Square,
    Saw,
    Noise,
}

impl Wave {
    fn at(self, phase: f32, dice: &mut Dice) -> f32 {
        match self {
            Wave::Sine => (phase * TAU).sin(),
            Wave::Triangle => 1.0 - 4.0 * (phase - 0.5).abs(),
            Wave::Square => if phase < 0.5 { 1.0 } else { -1.0 },
            Wave::Saw => 2.0 * phase - 1.0,
            Wave::Noise => dice.next() * 2.0 - 1.0,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Pass {
    Low,
    Band,
}

/// WebAudio's biquad (the Audio EQ Cookbook's).
#[derive(Clone, Copy, Default)]
struct Biquad {
    b: [f32; 3],
    a: [f32; 2],
    x: [f32; 2],
    y: [f32; 2],
}

impl Biquad {
    fn new(kind: Pass, freq: f32, q: f32) -> Biquad {
        let mut f = Biquad::default();
        f.tune(kind, freq, q);
        f
    }

    fn tune(&mut self, kind: Pass, freq: f32, q: f32) {
        let w = TAU * (freq / RATE as f32).min(0.49);
        let (sin, cos) = w.sin_cos();
        // A low pass takes its Q in decibels, a band pass as it is.
        let alpha = match kind {
            Pass::Low => sin / (2.0 * 10f32.powf(q / 20.0)),
            Pass::Band => sin / (2.0 * q),
        };
        let a0 = 1.0 + alpha;
        self.b = match kind {
            Pass::Low => [(1.0 - cos) / 2.0 / a0, (1.0 - cos) / a0, (1.0 - cos) / 2.0 / a0],
            Pass::Band => [alpha / a0, 0.0, -alpha / a0],
        };
        self.a = [-2.0 * cos / a0, (1.0 - alpha) / a0];
    }

    fn run(&mut self, x: f32) -> f32 {
        let y = self.b[0] * x + self.b[1] * self.x[0] + self.b[2] * self.x[1] - self.a[0] * self.y[0] - self.a[1] * self.y[1];
        self.x = [x, self.x[0]];
        self.y = [y, self.y[0]];
        y
    }
}

/// How loud (0 to 1) and how far to the right (-1 to 1).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Place {
    gain: f32,
    pan: f32,
}

impl Place {
    /// Left and right gains, equal power (WebAudio's panner).
    fn sides(self) -> (f32, f32) {
        let x = (self.pan + 1.0) / 2.0 * PI / 2.0;
        (self.gain * x.cos(), self.gain * x.sin())
    }
}

/// Where a sound at (x, z) is for the character.
fn place(l: &Listener, x: f32, z: f32) -> Place {
    let (dx, dz) = (x - l.x, z - l.z);
    let d = dx.hypot(dz);
    if d > HEARD_WITHIN {
        return Place { gain: 0.0, pan: 0.0 };
    }
    let (right_x, right_z) = (l.facing.cos(), -l.facing.sin());
    let pan = if d < 0.3 { 0.0 } else { ((dx * right_x + dz * right_z) / d).clamp(-1.0, 1.0) };
    Place { gain: 1.0 / (1.0 + (d / 6.0).powf(1.4)), pan: pan * 0.8 }
}

/// A sound that happens once.
struct Shot {
    wave: Wave,
    freq: f32,
    /// Where the pitch goes by the end.
    to: f32,
    /// Seconds before it starts, how long it rises, how long it fades.
    wait: f32,
    attack: f32,
    release: f32,
    level: f32,
    filter: Option<Biquad>,
    sides: (f32, f32),
    phase: f32,
    t: f32,
}

/// The least WebAudio's exponential ramps go to.
const SILENT: f32 = 0.0001;

impl Shot {
    fn mix(&mut self, out: &mut [[f32; 2]], dice: &mut Dice) -> bool {
        let dt = 1.0 / RATE as f32;
        let length = self.attack + self.release;
        for o in out.iter_mut() {
            if self.wait > 0.0 {
                self.wait -= dt;
                continue;
            }
            if self.t >= length {
                return false;
            }
            let env = if self.t < self.attack {
                SILENT * (self.level / SILENT).powf(self.t / self.attack)
            } else {
                self.level * (SILENT / self.level).powf((self.t - self.attack) / self.release)
            };
            let mut v = self.wave.at(self.phase, dice);
            if let Some(f) = &mut self.filter {
                v = f.run(v);
            }
            let freq = if self.to == self.freq { self.freq } else { self.freq * (self.to / self.freq).powf((self.t / length).min(1.0)) };
            self.phase = (self.phase + freq * dt).fract();
            self.t += dt;
            o[0] += v * env * self.sides.0;
            o[1] += v * env * self.sides.1;
        }
        true
    }
}

/// A sound that goes on: its pitch and loudness follow what the game says.
struct Drone {
    wave: Wave,
    freq: f32,
    sides: (f32, f32),
    /// Where they are going.
    want_freq: f32,
    want: (f32, f32),
    /// How fast, in seconds.
    glide: (f32, f32),
    filter: Biquad,
    phase: f32,
    /// A siren's own clock.
    clock: f32,
}

impl Drone {
    fn new(wave: Wave, freq: f32, low: f32) -> Drone {
        Drone { wave, freq, sides: (0.0, 0.0), want_freq: freq, want: (0.0, 0.0), glide: (0.01, 0.1), filter: Biquad::new(Pass::Low, low, 1.0), phase: 0.0, clock: 0.0 }
    }

    fn mix(&mut self, out: &mut [[f32; 2]], dice: &mut Dice) {
        let dt = 1.0 / RATE as f32;
        let (kf, kg) = (1.0 - (-dt / self.glide.0).exp(), 1.0 - (-dt / self.glide.1).exp());
        for o in out.iter_mut() {
            self.freq += (self.want_freq - self.freq) * kf;
            self.sides.0 += (self.want.0 - self.sides.0) * kg;
            self.sides.1 += (self.want.1 - self.sides.1) * kg;
            let v = self.filter.run(self.wave.at(self.phase, dice));
            self.phase = (self.phase + self.freq * dt).fract();
            o[0] += v * self.sides.0;
            o[1] += v * self.sides.1;
        }
    }

    fn silent(&self) -> bool {
        self.want == (0.0, 0.0) && self.sides.0.max(self.sides.1) < 0.0005
    }
}

// ---------- the mixer ----------

struct Mixer {
    dice: Dice,
    shots: Vec<Shot>,
    sirens: Vec<(String, Drone)>,
    engine: Option<Drone>,
    hum: Drone,
    muffle: [Biquad; 2],
    muffle_at: f32,
    muffle_to: f32,
    listener: Listener,
    clock: f32,
    next_birds: f32,
    next_crickets: f32,
}

impl Mixer {
    fn new() -> Mixer {
        Mixer {
            dice: Dice(0x2545_f491),
            shots: Vec::new(),
            sirens: Vec::new(),
            engine: None,
            hum: Drone::new(Wave::Noise, 1.0, 260.0),
            muffle: [Biquad::new(Pass::Low, 18_000.0, 1.0); 2],
            muffle_at: 18_000.0,
            muffle_to: 18_000.0,
            listener: Listener::default(),
            clock: 0.0,
            next_birds: 0.0,
            next_crickets: 0.0,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn tone(&mut self, wave: Wave, freq: f32, to: f32, wait: f32, length: f32, level: f32, at: Place, filter: Option<(Pass, f32, f32)>) {
        self.shots.push(Shot {
            wave,
            freq,
            to,
            wait,
            attack: (length / 4.0).min(0.02),
            release: length,
            level,
            filter: filter.map(|(k, f, q)| Biquad::new(k, f, q)),
            sides: at.sides(),
            phase: 0.0,
            t: 0.0,
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn burst(&mut self, pass: Pass, freq: f32, q: f32, wait: f32, length: f32, level: f32, at: Place) {
        self.tone(Wave::Noise, 1.0, 1.0, wait, length, level, at, Some((pass, freq, q)));
        if let Some(s) = self.shots.last_mut() {
            s.attack = 0.004;
        }
    }

    fn event(&mut self, e: &Event) {
        use Wave::*;
        let at = place(&self.listener, e.x, e.z);
        if at.gain <= 0.01 {
            return;
        }
        match e.kind.as_str() {
            "step" => {
                let (pass, freq, q, level, length) = match e.what.as_str() {
                    "road" => (Pass::Band, 1100.0, 1.0, 0.14, 0.05),
                    "grass" => (Pass::Low, 700.0, 0.6, 0.09, 0.09),
                    "wood" => (Pass::Band, 380.0, 2.5, 0.3, 0.07),
                    "floor" => (Pass::Band, 900.0, 1.5, 0.14, 0.05),
                    _ => (Pass::Band, 1500.0, 1.2, 0.16, 0.05),
                };
                let freq = freq * (0.9 + self.dice.next() * 0.2);
                self.burst(pass, freq, q, 0.0, length, level, at);
            }
            "horn" => self.horn(&e.what, at),
            "bump" => {
                self.burst(Pass::Low, 220.0, 0.8, 0.0, 0.12, 0.35, at);
                self.tone(Sine, 140.0, 70.0, 0.0, 0.12, 0.2, at, None);
            }
            "quack" => {
                for wait in [0.0, 0.2] {
                    self.tone(Saw, 260.0, 200.0, wait, 0.13, 0.16, at, Some((Pass::Band, 1100.0, 3.0)));
                }
            }
            "flap" => {
                for i in 0..8 {
                    let i = i as f32;
                    self.burst(Pass::Band, 900.0, 0.7, i * 0.07, 0.05, 0.12 * (1.0 - i / 10.0), at);
                }
            }
            "cash" => {
                self.tone(Triangle, 1318.0, 1318.0, 0.0, 0.25, 0.18, at, None);
                self.tone(Triangle, 1760.0, 1760.0, 0.12, 0.5, 0.18, at, None);
                self.burst(Pass::Band, 5000.0, 2.0, 0.0, 0.15, 0.06, at);
            }
            _ => {}
        }
    }

    fn horn(&mut self, what: &str, at: Place) {
        use Wave::*;
        let base = match what {
            // A bicycle bell: two rings.
            w if w.starts_with("bike") => {
                for wait in [0.0, 0.16] {
                    self.tone(Sine, 2100.0, 2100.0, wait, 0.35, 0.12, at, None);
                }
                return self.tone(Sine, 2650.0, 2650.0, 0.0, 0.3, 0.05, at, None);
            }
            "car_police" => return self.tone(Saw, 700.0, 1300.0, 0.0, 0.45, 0.08, at, Some((Pass::Low, 2500.0, 1.0))),
            "car_ice_cream" => {
                for (i, f) in [523.0, 659.0, 784.0, 659.0].into_iter().enumerate() {
                    self.tone(Triangle, f, f, i as f32 * 0.16, 0.15, 0.14, at, None);
                }
                return;
            }
            "car_sports" => 110.0,
            "car_limo" => 196.0,
            "car_van_cream" | "car_van_sky" => 294.0,
            _ => 392.0,
        };
        for wait in [0.0, 0.22] {
            self.tone(Square, base, base, wait, 0.17, 0.07, at, Some((Pass::Low, 1800.0, 1.0)));
            self.tone(Square, base * 1.25, base * 1.25, wait, 0.17, 0.05, at, Some((Pass::Low, 1800.0, 1.0)));
        }
    }

    /// What the game said, every tenth of a second.
    fn hear(&mut self, heard: &Heard, dt: f32) {
        let l = heard.scene.listener;
        self.listener = l;
        self.muffle_to = if l.indoors { 700.0 } else { 18_000.0 };
        for e in &heard.events {
            self.event(e);
        }
        // Sirens come and go: NI-NO in two tones for ambulances and fire
        // engines, a wail rising and falling for the police.
        for (_, d) in &mut self.sirens {
            d.want = (0.0, 0.0);
        }
        for (i, s) in heard.scene.sources.iter().filter(|s| s.kind == "siren").enumerate() {
            let key = format!("{}:{i}", s.what);
            let k = self.sirens.iter().position(|(n, _)| *n == key).unwrap_or_else(|| {
                self.sirens.push((key, Drone::new(Wave::Square, 660.0, 2200.0)));
                self.sirens.len() - 1
            });
            let d = &mut self.sirens[k].1;
            d.clock += dt;
            let police = s.what == "car_police";
            d.want_freq = if police {
                650.0 + 550.0 * (0.5 - 0.5 * (d.clock * PI * 0.8).cos())
            } else if (d.clock / 0.55) as u32 % 2 == 0 {
                660.0
            } else {
                880.0
            };
            d.glide = (if police { 0.05 } else { 0.01 }, 0.08);
            let p = place(&l, s.x, s.z);
            d.want = Place { gain: p.gain * 0.09, ..p }.sides();
        }
        self.sirens.retain(|(_, d)| !d.silent());
        match heard.scene.sources.iter().find(|s| s.kind == "engine") {
            Some(car) => {
                let d = self.engine.get_or_insert_with(|| Drone::new(Wave::Saw, 45.0, 320.0));
                let speed = car.speed.clamp(0.0, 14.0);
                d.want_freq = 45.0 + speed * 7.0;
                d.glide = (0.15, 0.15);
                d.want = Place { gain: 0.05 + speed * 0.004, pan: 0.0 }.sides();
            }
            None => {
                if let Some(d) = &mut self.engine {
                    d.want = (0.0, 0.0);
                    if d.silent() {
                        self.engine = None;
                    }
                }
            }
        }
        let a = heard.scene.ambience;
        self.hum.glide.1 = 0.5;
        self.hum.want = Place { gain: (0.03 + a.traffic * 0.07) * if l.indoors { 0.3 } else { 1.0 }, pan: 0.0 }.sides();
        self.clock += dt;
        if !l.indoors && a.night < 0.5 && a.green > 0.2 && self.clock > self.next_birds {
            self.birdsong();
            self.next_birds = self.clock + (1.2 + self.dice.next() * 4.0) / a.green;
        }
        if !l.indoors && a.night > 0.6 && a.green > 0.3 && self.clock > self.next_crickets {
            let at = self.near(6.0);
            for i in 0..3 {
                self.tone(Wave::Sine, 4400.0, 4400.0, i as f32 * 0.05, 0.03, 0.03, at, None);
            }
            self.next_crickets = self.clock + 0.4 + self.dice.next() * 0.8 / a.green;
        }
    }

    /// Somewhere round the character, `d` metres away.
    fn near(&mut self, d: f32) -> Place {
        let a = self.dice.next() * TAU;
        place(&self.listener, self.listener.x + a.cos() * d, self.listener.z + a.sin() * d)
    }

    /// A few quick chirps, each a little whistle.
    fn birdsong(&mut self) {
        let d = 4.0 + self.dice.next() * 10.0;
        let at = self.near(d);
        let base = 2400.0 + self.dice.next() * 1800.0;
        let count = 2 + (self.dice.next() * 4.0) as u32;
        for i in 0..count {
            let to = base * (1.2 + self.dice.next() * 0.4);
            self.tone(Wave::Sine, base, to, i as f32 * 0.11, 0.07, 0.07, at, None);
        }
    }

    /// Mixes one block into 16-bit stereo.
    fn mix(&mut self, mixed: &mut [[f32; 2]], out: &mut [i16]) {
        mixed.fill([0.0; 2]);
        let dice = &mut self.dice;
        self.shots.retain_mut(|s| s.mix(mixed, dice));
        for (_, d) in &mut self.sirens {
            d.mix(mixed, dice);
        }
        if let Some(d) = &mut self.engine {
            d.mix(mixed, dice);
        }
        self.hum.mix(mixed, dice);
        if (self.muffle_to - self.muffle_at).abs() > 1.0 {
            self.muffle_at += (self.muffle_to - self.muffle_at) * (mixed.len() as f32 / RATE as f32 / 0.2).min(1.0);
            for f in &mut self.muffle {
                f.tune(Pass::Low, self.muffle_at, 1.0);
            }
        }
        for (i, o) in mixed.iter().enumerate() {
            for side in 0..2 {
                let v = self.muffle[side].run(o[side]) * MASTER;
                out[i * 2 + side] = (v.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
            }
        }
    }
}

/// The sound thread. `on` is the speaker button.
pub fn start(on: Arc<AtomicBool>) {
    let run = move || {
        let mut sink: Option<Box<dyn Sink>> = None;
        let mut mixer = Mixer::new();
        let mut mixed = vec![[0.0f32; 2]; BLOCK];
        let mut pcm = vec![0i16; BLOCK * 2];
        let (mut resampler, mut resampled) = (None::<Resampler>, Vec::new());
        let mut failed = false;
        loop {
            if !on.load(Ordering::Relaxed) || failed {
                sink = None;
                exports::hw_sounds();
                std::thread::sleep(Duration::from_millis(500));
                if failed {
                    // No sound card, or it went away: tried again now and then.
                    std::thread::sleep(Duration::from_secs(5));
                    failed = false;
                }
                continue;
            }
            let out = match &mut sink {
                Some(s) => s,
                None => match sink::open(&Spec::from_env(), RATE, BUFFER_MS) {
                    Ok(s) => {
                        // A card that refuses 48 kHz.
                        let rate = s.format().rate;
                        resampler = (rate != RATE).then(|| Resampler::new(RATE, rate));
                        sink.insert(s)
                    }
                    Err(e) => {
                        eprintln!("{}: no sound: {e}", crate::APP);
                        failed = true;
                        continue;
                    }
                },
            };
            if let Ok(heard) = serde_json::from_str::<Heard>(&exports::hw_sounds()) {
                mixer.hear(&heard, (POLL * BLOCK) as f32 / RATE as f32);
            }
            for _ in 0..POLL {
                mixer.mix(&mut mixed, &mut pcm);
                let samples = match &mut resampler {
                    Some(r) => {
                        resampled.clear();
                        r.process(&pcm, &mut resampled);
                        &resampled
                    }
                    None => &pcm,
                };
                if let Err(e) = out.write(samples) {
                    eprintln!("{}: the sound stopped: {e}", crate::APP);
                    failed = true;
                    break;
                }
            }
        }
    };
    let _ = std::thread::Builder::new().name("sound".into()).spawn(run);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heard(events: &str, sources: &str) -> Heard {
        serde_json::from_str(&format!(
            r#"{{"scene":{{"listener":{{"x":0,"z":0,"facing":0,"indoors":false}},"ambience":{{"traffic":0,"green":0,"night":0}},"sources":[{sources}]}},"events":[{events}]}}"#
        ))
        .unwrap()
    }

    /// Loudness of `blocks` blocks: left, right.
    fn play(m: &mut Mixer, blocks: usize) -> (f64, f64) {
        let (mut mixed, mut pcm) = (vec![[0.0; 2]; BLOCK], vec![0i16; BLOCK * 2]);
        let mut sum = (0.0, 0.0);
        for _ in 0..blocks {
            m.mix(&mut mixed, &mut pcm);
            for f in pcm.chunks_exact(2) {
                sum.0 += (f[0] as f64).powi(2);
                sum.1 += (f[1] as f64).powi(2);
            }
        }
        let n = (blocks * BLOCK) as f64;
        ((sum.0 / n).sqrt(), (sum.1 / n).sqrt())
    }

    #[test]
    fn a_sound_is_on_its_side_and_fades_with_distance() {
        let l = Listener::default();
        assert!(place(&l, 5.0, 0.0).pan > 0.7 && place(&l, -5.0, 0.0).pan < -0.7);
        assert!(place(&l, 3.0, 0.0).gain > place(&l, 20.0, 0.0).gain);
        assert_eq!(place(&l, 60.0, 0.0).gain, 0.0);
        let mut m = Mixer::new();
        m.hear(&heard(r#"{"kind":"horn","what":"car_taxi","x":6,"z":0}"#, ""), 0.1);
        let (left, right) = play(&mut m, 40);
        assert!(right > left * 2.0, "{left} {right}");
    }

    #[test]
    fn every_event_makes_a_sound_and_ends() {
        for (kind, what) in [("step", "grass"), ("step", "stone"), ("horn", "bike_red"), ("horn", "car_police"), ("horn", "car_ice_cream"), ("bump", ""), ("quack", "duck"), ("flap", ""), ("cash", "reward")] {
            let mut m = Mixer::new();
            m.hear(&heard(&format!(r#"{{"kind":"{kind}","what":"{what}","x":1,"z":0}}"#), ""), 0.1);
            assert!(!m.shots.is_empty(), "{kind}");
            let (left, right) = play(&mut m, 10);
            assert!(left + right > 20.0, "{kind} {what}: {left} {right}");
            play(&mut m, 200);
            assert!(m.shots.is_empty(), "{kind} goes on");
        }
    }

    #[test]
    fn a_siren_follows_its_vehicle_and_stops() {
        let mut m = Mixer::new();
        for _ in 0..5 {
            m.hear(&heard("", r#"{"kind":"siren","what":"car_fire","x":4,"z":0}"#), 0.1);
            play(&mut m, POLL);
        }
        assert_eq!(m.sirens.len(), 1);
        for _ in 0..20 {
            m.hear(&heard("", ""), 0.1);
            play(&mut m, POLL);
        }
        assert!(m.sirens.is_empty());
    }
}
