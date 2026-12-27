//! Note effects that need to know more than one note: arpeggiator, chords,
//! strum, scale, echo, shape.
//!
//! One implementation serves two ways of playing. The notes written in a
//! pattern go through it once, when the clip is built ([`run`]): a pure
//! function, so live and export agree and every pass of a loop is the same.
//! Keys played by hand go through it block by block on the audio thread
//! ([`Hand`]), which allocates nothing.
//!
//! Time is in beats on the straight grid; the pattern's swing is laid over
//! what comes out ([`warp`]), in both ways of playing. The effects of before
//! (transpose, velocity, gate, ratchet, probability, humanize) are folded
//! together where they stand next to each other, as they always were.
//!
//! A note played by hand has no length yet: it is `open`, and its end comes
//! later as an item of its own. An effect that makes notes out of it keeps in
//! [`Line::open`] which ones have to end with it.

use crate::engine::{self, Ev, MidiFxConfig, NoteOverride, PlannedNote, Raw, TrackConfig};
use crate::voices::{self, midi_fx_defs};

/// Two moments closer than this are the same one.
const EPS: f64 = 1e-6;
/// The shortest note, in beats.
const SHORT: f64 = 0.01;
/// The most notes one voice of a pattern plays in a pass.
pub const MAX_PLANNED: usize = 2048;
/// Events waiting in one effect while playing by hand.
const WAITING: usize = 512;
/// Notes of one effect whose key is still down.
const OPEN: usize = 128;
/// Notes sounding, and keys held, on an instrument played by hand.
const SOUNDING: usize = 64;
const KEYS: usize = 32;
/// Notes of a chord an arpeggio runs over.
const CHORD: usize = 32;
/// Events a block of a hand-played instrument may bring.
pub(crate) const BLOCK_EVENTS: usize = 256;

/// Notes that start within this many beats are one chord for the strum.
const TOGETHER: f64 = 0.03;

/// Whether a chain has an effect of this module: the others are applied to
/// each note by itself.
pub fn is_needed(midi: &[MidiFxConfig]) -> bool {
    midi.iter().any(|m| is_new(&m.kind))
}

pub(crate) fn is_new(kind: &str) -> bool {
    matches!(kind, "arp" | "chord" | "strum" | "scale" | "echo" | "shape")
}

/* ── time ───────────────────────────────────────────────────── */

/// How much later the odd sixteenths are, in steps.
fn late(swing: f64) -> f64 {
    if swing.is_finite() { (swing / 3.0).clamp(-0.9, 0.9) } else { 0.0 }
}

/// Where a beat of the straight grid falls with the pattern's swing: every
/// odd sixteenth where [`engine::swing_offset_beats`] puts it, what lies
/// between them in proportion.
pub fn warp(beat: f64, swing: f64) -> f64 {
    let s = late(swing);
    let pair = (beat * 2.0).floor() / 2.0;
    let x = (beat - pair) * 4.0;
    pair + if x < 1.0 { x * (1.0 + s) } else { 1.0 + s + (x - 1.0) * (1.0 - s) } / 4.0
}

/// The opposite of [`warp`].
pub fn unwarp(beat: f64, swing: f64) -> f64 {
    let s = late(swing);
    let pair = (beat * 2.0).floor() / 2.0;
    let y = (beat - pair) * 4.0;
    pair + if y < 1.0 + s { y / (1.0 + s) } else { 1.0 + (y - 1.0 - s) / (1.0 - s) } / 4.0
}

/// Beats of an entry of [`voices::RATES`].
pub fn rate_beats(i: usize) -> f64 {
    let i = i.min(voices::RATES.len() - 1);
    4.0 / (1u32 << (i / 3)) as f64 * [1.0, 1.5, 2.0 / 3.0][i % 3]
}

/// A number from 0 to 1 that depends on the place and nothing else.
fn chance(seed: u64, beat: f64, salt: u64) -> f64 {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ ((beat * 960.0).round() as i64 as u64).wrapping_mul(0xD6E8_FEB8_6659_FD93) ^ salt.wrapping_mul(0xA24B_AED4_963E_E407);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    ((x ^ (x >> 31)) >> 11) as f64 / (1u64 << 53) as f64
}

/* ── notes on their way ─────────────────────────────────────── */

#[derive(Clone, Copy, Debug)]
struct Note {
    at: f64,
    id: u64,
    degree: i32,
    octave: i32,
    vel: f64,
    pad: usize,
    /// Beats; infinite for a key that is still down.
    len: f64,
    /// Its end may come as an item of its own, before `len` is over.
    open: bool,
}

/// A note, or (`on` false) the end of the one with its id.
#[derive(Clone, Copy, Debug)]
struct Item {
    on: bool,
    n: Note,
}

fn in_order(v: &mut [Item]) {
    v.sort_unstable_by(|a, b| a.n.at.total_cmp(&b.n.at).then(a.on.cmp(&b.on)).then(a.n.id.cmp(&b.n.id)));
}

/// What the notes are for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum What {
    Pitches,
    /// The pads of a drum kit: chords and scales leave them alone.
    Pads,
    /// One drum.
    Drum,
}

/// What every effect needs to know about where it plays.
#[derive(Clone, Copy, Debug)]
struct Place {
    /// Degrees in an octave.
    octave: i32,
    what: What,
    /// The song's beat, less the beat the notes are counted in.
    shift: f64,
    /// Nothing can start before this.
    floor: f64,
    /// Where a latched arpeggio stops.
    end: f64,
}

impl Place {
    fn of(kind: &str, tuning: &str) -> Place {
        let what = if kind == "drumkit" {
            What::Pads
        } else if voices::is_melodic(kind) || kind == "grid" {
            What::Pitches
        } else {
            What::Drum
        };
        Place { octave: engine::octave_steps(tuning), what, shift: 0.0, floor: 0.0, end: f64::INFINITY }
    }

    fn pitch(&self, n: &Note) -> i32 {
        if self.what == What::Pitches { n.octave.saturating_mul(self.octave).saturating_add(n.degree) } else { n.pad as i32 }
    }

    fn raised(&self, n: Note, degrees: i32) -> Note {
        if self.what == What::Pitches { Note { degree: n.degree.saturating_add(degrees), ..n } } else { n }
    }
}

/// A note that ends when a key does.
#[derive(Clone, Copy, Debug)]
struct Open {
    key: u64,
    id: u64,
    /// Beats after the key.
    after: f64,
    /// Not before this.
    least: f64,
}

/// The notes one effect has made, until their time comes.
struct Line {
    waiting: Vec<Item>,
    open: Vec<Open>,
    most: usize,
    ids: u64,
    floor: f64,
}

impl Line {
    fn new(most: usize, live: bool) -> Line {
        let room = |n| if live { n } else { 0 };
        Line { waiting: Vec::with_capacity(room(most)), open: Vec::with_capacity(room(OPEN)), most, ids: 0, floor: 0.0 }
    }

    /// Plays `n`, made of `from`, which ends when `from` does (`after` beats
    /// later, not before `least`) if it is open. Too many are dropped, never
    /// the end of one that was let through: those have the other half.
    fn put(&mut self, from: &Note, n: Note, least: f64) {
        if self.waiting.len() >= self.most / 2 || !n.at.is_finite() {
            return;
        }
        let at = n.at.max(self.floor);
        self.ids += 1;
        let id = self.ids;
        if n.open {
            if self.open.len() >= OPEN {
                return;
            }
            self.open.push(Open { key: from.id, id, after: at - from.at, least: least.max(at + SHORT) });
        }
        self.waiting.push(Item { on: true, n: Note { at, id, len: n.len.max(SHORT), vel: n.vel.clamp(0.05, 1.2), ..n } });
    }

    fn end(&mut self, off: &Note) {
        let mut i = 0;
        while i < self.open.len() {
            let o = self.open[i];
            if o.key != off.id {
                i += 1;
                continue;
            }
            self.open.swap_remove(i);
            // There is room: see `put`.
            if self.waiting.len() < self.most {
                self.waiting.push(Item { on: false, n: Note { id: o.id, at: (off.at + o.after).max(o.least), ..*off } });
            }
        }
    }

    /// Those whose time comes before `until`, in order.
    fn take(&mut self, until: f64, out: &mut Vec<Item>) {
        let mut i = 0;
        while i < self.waiting.len() {
            if self.waiting[i].n.at < until {
                out.push(self.waiting.swap_remove(i));
            } else {
                i += 1;
            }
        }
        in_order(out);
    }
}

/* ── the effects ────────────────────────────────────────────── */

/// An effect's parameter, inside its range.
fn param(m: &MidiFxConfig, key: &str) -> f64 {
    let Some(d) = midi_fx_defs(&m.kind).iter().find(|d| d.key == key) else { return 0.0 };
    m.params.get(key).copied().filter(|v| v.is_finite()).unwrap_or(d.default).clamp(d.min, d.max)
}

fn pick(m: &MidiFxConfig, key: &str) -> usize {
    param(m, key).round() as usize
}

enum Kind {
    /// Effects that look at one note, folded as [`engine::fold`] does.
    Plain(Vec<MidiFxConfig>),
    Arp(Box<Arp>),
    Chord(Chord),
    Strum(Strum),
    Scale(Scale),
    Echo(Echo),
    Shape(Shape),
}

struct Stage {
    kind: Kind,
    line: Line,
}

impl Stage {
    fn process(&mut self, items: &[Item], until: f64, place: &Place, out: &mut Vec<Item>) {
        out.clear();
        let line = &mut self.line;
        line.floor = place.floor;
        if let Kind::Strum(s) = &mut self.kind {
            s.process(items, place, line);
        } else {
            for i in items {
                if let Kind::Arp(a) = &mut self.kind {
                    a.run(i.n.at - EPS, place, line);
                }
                if !i.on {
                    if let Kind::Arp(a) = &mut self.kind {
                        a.up(&i.n);
                    }
                    line.end(&i.n);
                    continue;
                }
                match &mut self.kind {
                    Kind::Plain(m) => plain(m, &i.n, place, line),
                    Kind::Arp(a) => a.down(&i.n, place),
                    Kind::Chord(c) => c.play(&i.n, place, line),
                    Kind::Scale(s) => s.play(&i.n, place, line),
                    Kind::Echo(e) => e.play(&i.n, place, line),
                    Kind::Shape(s) => s.play(&i.n, place, line),
                    Kind::Strum(_) => {}
                }
            }
            if let Kind::Arp(a) = &mut self.kind {
                a.run(until, place, line);
            }
        }
        if !line.waiting.is_empty() {
            line.take(until, out);
        }
    }

    fn is_busy(&self) -> bool {
        !self.line.waiting.is_empty() || matches!(&self.kind, Kind::Arp(a) if a.running)
    }

    fn clear(&mut self) {
        self.line.waiting.clear();
        self.line.open.clear();
        match &mut self.kind {
            Kind::Arp(a) => {
                a.held.clear();
                a.running = false;
            }
            Kind::Strum(s) => s.until = f64::NEG_INFINITY,
            _ => {}
        }
    }
}

/// The chain as stages, each complete by itself.
fn stages(midi: &[MidiFxConfig], place: &Place, live: bool) -> Vec<Stage> {
    let mut out: Vec<Stage> = Vec::new();
    for m in midi {
        if !is_new(&m.kind) {
            if let Some(Stage { kind: Kind::Plain(v), .. }) = out.last_mut() {
                v.push(m.clone());
                continue;
            }
        }
        let kind = match m.kind.as_str() {
            "arp" => Kind::Arp(Box::new(Arp::new(m, live))),
            "chord" => Kind::Chord(Chord::new(m, place.octave)),
            "strum" => Kind::Strum(Strum::new(m)),
            "scale" => Kind::Scale(Scale::new(m, place.octave)),
            "echo" => Kind::Echo(Echo::new(m)),
            "shape" => Kind::Shape(Shape::new(m)),
            _ => Kind::Plain(vec![m.clone()]),
        };
        out.push(Stage { kind, line: Line::new(if live { WAITING } else { MAX_PLANNED * 4 }, live) });
    }
    out
}

fn plain(midi: &[MidiFxConfig], n: &Note, place: &Place, line: &mut Line) {
    let step = ((n.at + place.shift) * 4.0).round();
    let Some(f) = engine::fold(midi, step as i64, n.degree, n.vel) else { return };
    let at = n.at + f.shift;
    let one = Note { at, degree: f.degree, vel: f.velocity, ..*n };
    if !n.len.is_finite() {
        // How long the key will be held is not known: no gate, no ratchet.
        return line.put(n, one, 0.0);
    }
    let len = (n.len * f.gate).max(0.02);
    if f.ratchet > 1 {
        let part = len / f.ratchet as f64;
        for k in 0..f.ratchet {
            line.put(n, Note { at: at + k as f64 * part, len: part * 0.85, ..one }, 0.0);
        }
    } else {
        line.put(n, Note { len, ..one }, 0.0);
    }
}

/* arpeggiator */

#[derive(Clone, Copy, PartialEq)]
enum Restart {
    Note,
    Bar,
    Never,
}

#[derive(Clone, Copy)]
struct Step {
    on: bool,
    tie: bool,
    pitch: i32,
    vel: f64,
    len: f64,
    chance: f64,
    /// Steps of the row before this one that play a note.
    before: i64,
}

struct Arp {
    mode: usize,
    rate: f64,
    octaves: usize,
    gate: f64,
    /// How much later every second note is, in beats.
    swing: f64,
    restart: Restart,
    latch: bool,
    seed: u64,
    row: Vec<Step>,
    /// Steps of the whole row that play a note.
    each: i64,
    /// The keys, in the order they came; `len` is known once they are up.
    held: Vec<Note>,
    running: bool,
    /// The beat of tick 0, the next tick and the last one played.
    zero: f64,
    tick: i64,
    last: f64,
    /// A tick just missed is played now.
    now: f64,
}

/// A chord that comes this late (in beats) still gets its tick of the grid.
const GRACE: f64 = 0.1;

impl Arp {
    fn new(m: &MidiFxConfig, live: bool) -> Arp {
        let mut row = Vec::new();
        let mut before = 0;
        for i in 0..pick(m, "steps").clamp(1, 32) {
            let get = |k: &str| param(m, &format!("s{:02}_{k}", i + 1));
            let s = Step { on: get("on") >= 0.5, tie: get("tie") >= 0.5, pitch: get("pitch").round() as i32, vel: get("vel"), len: get("len"), chance: get("chance"), before };
            before += (s.on && !s.tie) as i64;
            row.push(s);
        }
        let rate = rate_beats(pick(m, "rate"));
        Arp {
            mode: pick(m, "mode"),
            rate,
            octaves: pick(m, "octaves").max(1),
            gate: param(m, "gate"),
            swing: param(m, "swing") * rate / 3.0,
            restart: [Restart::Note, Restart::Bar, Restart::Never][pick(m, "restart").min(2)],
            latch: param(m, "latch") >= 0.5,
            seed: pick(m, "seed") as u64,
            row,
            each: before,
            held: Vec::with_capacity(if live { CHORD } else { 8 }),
            running: false,
            zero: 0.0,
            tick: 0,
            last: f64::NEG_INFINITY,
            now: f64::NEG_INFINITY,
        }
    }

    fn time(&self, tick: i64) -> f64 {
        self.zero + tick as f64 * self.rate + if tick & 1 == 1 { self.swing } else { 0.0 }
    }

    fn down(&mut self, n: &Note, place: &Place) {
        let over = |h: &Note| h.at + h.len <= n.at + EPS;
        if !self.latch {
            self.held.retain(|h| !over(h));
        } else if self.held.iter().all(over) {
            self.held.clear();
        }
        let first = self.held.is_empty();
        if self.held.len() < CHORD {
            self.held.push(*n);
        }
        if first {
            self.start(n.at, place);
        }
    }

    fn up(&mut self, off: &Note) {
        for h in self.held.iter_mut().filter(|h| h.id == off.id) {
            h.len = h.len.min((off.at - h.at).max(0.0));
        }
    }

    /// A chord begins at `at`.
    fn start(&mut self, at: f64, place: &Place) {
        self.running = true;
        self.now = f64::NEG_INFINITY;
        if self.restart == Restart::Note {
            (self.zero, self.tick, self.last) = (at, 0, f64::NEG_INFINITY);
            return;
        }
        self.align(at, place);
        // A little late for a tick that was not played.
        let missed = self.time(self.tick - 1);
        let there = self.restart == Restart::Never || self.tick > 0;
        if there && self.time(self.tick) > at + EPS && at - missed <= GRACE.min(self.rate * 0.5) && missed > self.last + EPS {
            self.tick -= 1;
            self.now = at;
        }
    }

    /// The first tick of the song's grid from `at` on.
    fn align(&mut self, at: f64, place: &Place) {
        self.zero = match self.restart {
            Restart::Note => return,
            Restart::Bar => ((at + place.shift + EPS) / 4.0).floor() * 4.0 - place.shift,
            Restart::Never => -place.shift,
        };
        self.tick = ((at - self.zero) / self.rate - EPS).ceil() as i64;
        let least = if self.restart == Restart::Bar { 0 } else { i64::MIN + 2 };
        while self.tick > least && self.time(self.tick - 1) >= at - EPS {
            self.tick -= 1;
        }
    }

    /// The song jumped: the grid is somewhere else now.
    fn jumped(&mut self, at: f64, place: &Place) {
        if self.running && self.restart != Restart::Note {
            self.align(at, place);
            while self.time(self.tick) < self.last + self.rate * 0.25 {
                self.tick += 1;
            }
        }
    }

    /// Plays the ticks before `until`.
    fn run(&mut self, until: f64, place: &Place, line: &mut Line) {
        while self.running {
            let mut t = self.time(self.tick);
            if self.restart == Restart::Bar && t >= self.zero + 4.0 - EPS {
                self.zero += 4.0;
                self.tick = 0;
                t = self.zero;
            }
            t = t.max(self.now);
            if t >= until {
                return;
            }
            if self.latch && t >= place.end - EPS {
                self.running = false;
                return;
            }
            self.play(t, place, line);
            self.last = t;
            self.tick += 1;
        }
    }

    fn play(&mut self, t: f64, place: &Place, line: &mut Line) {
        // Who is there now, the same note once.
        let mut there = [0usize; CHORD];
        let mut m = 0;
        for (i, h) in self.held.iter().enumerate() {
            let sounds = self.latch || h.at <= t + EPS && h.at + h.len > t + EPS;
            if sounds && !there[..m].iter().any(|j| place.pitch(&self.held[*j]) == place.pitch(h)) {
                there[m] = i;
                m += 1;
            }
        }
        if m == 0 {
            self.running = false;
            return;
        }
        let there = &mut there[..m];
        let n = self.row.len() as i64;
        let at = self.tick.rem_euclid(n);
        let s = self.row[at as usize];
        if !s.on || s.tie {
            return;
        }
        let beat = t + place.shift;
        if s.chance < 1.0 && chance(self.seed, beat, 1) >= s.chance {
            return;
        }
        let turn = self.tick.div_euclid(n) * self.each + s.before;
        const PLAYED: usize = 3;
        if self.mode != PLAYED {
            there.sort_unstable_by_key(|i| (place.pitch(&self.held[*i]), *i));
        }
        let octaves = if place.what == What::Pitches { self.octaves } else { 1 };
        let all = m * octaves;
        let turn_of = |n: usize| turn.rem_euclid(n as i64) as usize;
        let which = match self.mode {
            // Up, and as played.
            0 | PLAYED => turn_of(all),
            // Down.
            1 => all - 1 - turn_of(all),
            // Up and down, the ends once.
            2 => {
                let i = turn_of((2 * all).saturating_sub(2).max(1));
                if i < all { i } else { 2 * all - 2 - i }
            }
            // From the outside in.
            4 => {
                let i = turn_of(all);
                if i % 2 == 0 { i / 2 } else { all - 1 - i / 2 }
            }
            5 => ((chance(self.seed, beat, 2) * all as f64) as usize).min(all - 1),
            // The whole chord, an octave further each time.
            _ => turn_of(octaves) * m,
        };
        let ties = (1..n).map(|j| self.row[((at + j) % n) as usize]).take_while(|s| s.on && s.tie).count();
        let own = self.rate * self.gate * s.len;
        let count = if self.mode > 5 { m } else { 1 };
        for i in which..which + count {
            let from = self.held[there[i % m]];
            let raise = (i / m) as i32 * place.octave + s.pitch;
            let mut note = Note { at: t, vel: from.vel * s.vel, len: own, open: false, ..from };
            if ties > 0 {
                note.len = ties as f64 * self.rate + own;
                if self.restart == Restart::Bar {
                    note.len = note.len.min((self.zero + 4.0 - t).max(own));
                }
                // Tied notes do not go on without their key.
                if !self.latch {
                    note.len = note.len.min((from.at + from.len - t).max(own));
                    note.open = from.open;
                }
            }
            // It ends with its key, not as long after it as it began.
            line.put(&Note { at: t, ..from }, place.raised(note, raise), t + own);
        }
    }
}

/* chords */

struct Chord {
    seed: u64,
    /// Degrees, velocity, chance, and the place in the list.
    notes: Vec<(i32, f64, f64, u64)>,
}

/// Semitones as degrees of a tuning with `octave` of them.
fn degrees(semitones: i32, octave: i32) -> i32 {
    (semitones as f64 * octave as f64 / 12.0).round() as i32
}

impl Chord {
    fn new(m: &MidiFxConfig, octave: i32) -> Chord {
        let shape = voices::CHORD_SHAPES[pick(m, "shape").min(voices::CHORD_SHAPES.len() - 1)];
        let count = if shape.is_empty() { pick(m, "notes").clamp(1, 8) } else { shape.len() };
        let row = |i: usize, k: &str| param(m, &format!("n{}_{k}", i + 1));
        let mut notes: Vec<_> = (0..count)
            .map(|i| {
                let d = if shape.is_empty() { row(i, "pitch").round() as i32 } else { degrees(shape[i], octave) };
                (d, row(i, "vel"), row(i, "chance"), i as u64)
            })
            .collect();
        notes.sort_by_key(|n| n.0);
        let turn = param(m, "inversion").round() as i32;
        for _ in 0..turn.abs() {
            if turn > 0 {
                notes[0].0 += octave;
            } else if let Some(n) = notes.last_mut() {
                n.0 -= octave;
            }
            notes.sort_by_key(|n| n.0);
        }
        let spread = param(m, "spread").round() as i32;
        for n in notes.iter_mut().skip(1).step_by(2) {
            n.0 += spread * octave;
        }
        // A velocity of zero is no note.
        notes.retain(|n| n.1 > 0.0);
        Chord { seed: pick(m, "seed") as u64, notes }
    }

    fn play(&self, n: &Note, place: &Place, line: &mut Line) {
        if place.what != What::Pitches {
            return line.put(n, *n, 0.0);
        }
        for (d, vel, often, i) in &self.notes {
            if *often >= 1.0 || chance(self.seed, n.at + place.shift, (place.pitch(n) as u32 as u64) << 8 | 16 + i) < *often {
                line.put(n, place.raised(Note { vel: n.vel * vel, ..*n }, *d), 0.0);
            }
        }
    }
}

/* strum */

struct Strum {
    direction: usize,
    time: f64,
    /// Over 1 starts quick and ends slow.
    curve: f64,
    slope: f64,
    /// The next one goes the other way.
    back: bool,
    /// Until when notes belong to the chord strummed last.
    until: f64,
}

impl Strum {
    fn new(m: &MidiFxConfig) -> Strum {
        Strum {
            direction: pick(m, "direction"),
            time: param(m, "time"),
            curve: 2f64.powf(-2.0 * param(m, "curve")),
            slope: param(m, "slope"),
            back: false,
            until: f64::NEG_INFINITY,
        }
    }

    fn process(&mut self, items: &[Item], place: &Place, line: &mut Line) {
        // Notes up to here were strummed with one before them.
        let mut done = 0;
        for (i, item) in items.iter().enumerate() {
            let n = &item.n;
            if !item.on {
                line.end(n);
                continue;
            }
            if i < done {
                continue;
            }
            if n.at < self.until {
                // Late for the chord: the hand spreads it already.
                line.put(n, *n, 0.0);
                continue;
            }
            self.until = n.at + TOGETHER;
            let mut chord = [0usize; SOUNDING];
            let mut m = 0;
            for (j, x) in items.iter().enumerate().skip(i).take_while(|(_, x)| x.n.at < self.until) {
                if x.on {
                    if m == chord.len() {
                        break;
                    }
                    chord[m] = j;
                    m += 1;
                }
                done = j + 1;
            }
            let chord = &mut chord[..m];
            chord.sort_unstable_by_key(|j| (place.pitch(&items[*j].n), *j));
            let up = match self.direction {
                2 if m > 1 => {
                    self.back = !self.back;
                    !self.back
                }
                d => d == 1,
            };
            if up {
                chord.reverse();
            }
            for (k, j) in chord.iter().enumerate() {
                let x = items[*j].n;
                let part = if m > 1 { k as f64 / (m - 1) as f64 } else { 0.0 };
                let at = x.at.max(n.at + self.time * part.powf(self.curve));
                let soft = if self.slope < 0.0 { part } else { 1.0 - part };
                let vel = if m > 1 { x.vel * (1.0 - self.slope.abs() * soft) } else { x.vel };
                // It ends with the others: an end that waits is not delayed.
                line.put(&Note { at, ..x }, Note { at, vel, len: x.len - (at - x.at), ..x }, 0.0);
            }
        }
    }
}

/* scale */

struct Scale {
    root: i32,
    /// Its degrees in the octave, from the root.
    degrees: Vec<i32>,
    snap: usize,
    shift: i32,
}

impl Scale {
    fn new(m: &MidiFxConfig, octave: i32) -> Scale {
        let steps = voices::SCALES[pick(m, "scale").min(voices::SCALES.len() - 1)].1;
        let mut all: Vec<i32> = if steps.len() == 12 { (0..octave).collect() } else { steps.iter().map(|s| degrees(*s, octave).min(octave - 1)).collect() };
        all.dedup();
        // The roots are named from C, degree 0 is an A.
        Scale { root: degrees(pick(m, "root") as i32 + 3, octave).rem_euclid(octave), degrees: all, snap: pick(m, "snap"), shift: param(m, "shift").round() as i32 }
    }

    /// How far a pitch has to move, or `None` for one that is dropped.
    fn moved(&self, pitch: i32, octave: i32) -> Option<i32> {
        let n = self.degrees.len() as i32;
        let p = pitch - self.root;
        let (base, inside) = (p.div_euclid(octave), p.rem_euclid(octave));
        // The degree of the scale at or under it, counted through the octaves.
        let under = self.degrees.iter().rposition(|d| *d <= inside).unwrap_or(0) as i32 + base * n;
        let at = |i: i32| i.div_euclid(n) * octave + self.degrees[i.rem_euclid(n) as usize];
        let i = match (p - at(under), self.snap) {
            (0, _) | (_, 2) => under,
            (_, 3) => return None,
            (_, 1) => under + 1,
            (d, _) => under + (at(under + 1) - p < d) as i32,
        };
        Some(at(i + self.shift) - p)
    }

    fn play(&self, n: &Note, place: &Place, line: &mut Line) {
        if place.what != What::Pitches {
            return line.put(n, *n, 0.0);
        }
        if let Some(d) = self.moved(place.pitch(n), place.octave) {
            line.put(n, place.raised(*n, d), 0.0);
        }
    }
}

/* echo */

struct Echo {
    count: usize,
    time: f64,
    feedback: f64,
    pitch: i32,
    /// Each time is this much of the one before.
    ratio: f64,
    /// The divisions that repeat; empty: all of them.
    ring: Vec<bool>,
}

/// The longest echo, in beats.
const ECHO: f64 = 64.0;

impl Echo {
    fn new(m: &MidiFxConfig) -> Echo {
        let hits = pick(m, "hits") as u32;
        Echo {
            count: pick(m, "count"),
            time: rate_beats(pick(m, "time")),
            feedback: param(m, "feedback"),
            pitch: param(m, "pitch").round() as i32,
            ratio: 2f64.powf(-param(m, "bounce")),
            ring: if hits > 0 { engine::euclidean(hits, pick(m, "steps").max(1) as u32) } else { Vec::new() },
        }
    }

    fn play(&self, n: &Note, place: &Place, line: &mut Line) {
        line.put(n, *n, 0.0);
        let (mut after, mut gap, mut k) = (0.0, self.time, 0);
        for division in 1..=256usize {
            after += gap;
            if k == self.count || after > ECHO || gap < SHORT {
                return;
            }
            if self.ring.is_empty() || self.ring[division % self.ring.len()] {
                k += 1;
                let vel = n.vel * self.feedback.powi(k as i32);
                if vel < 0.02 {
                    return;
                }
                // Over before the next one, so that held notes do not pile up.
                line.put(n, place.raised(Note { at: n.at + after, vel, len: n.len.min(gap), ..*n }, self.pitch * k as i32), 0.0);
            }
            gap *= self.ratio;
        }
    }
}

/* shape */

struct Shape {
    /// Beats; 0 leaves it.
    length: f64,
    delay: f64,
    vel: (f64, f64),
    curve: f64,
    /// Pitches or pads that pass.
    low: i32,
    high: i32,
    pads: (i32, i32),
    grid: f64,
    strength: f64,
}

impl Shape {
    fn new(m: &MidiFxConfig) -> Shape {
        let key = |k: &str| param(m, k).round() as i32;
        // Keys go on degree by degree from A4, as in `engine::key_pitch`.
        let (low, high) = (key("key_low"), key("key_high"));
        Shape {
            length: param(m, "length") / 4.0,
            delay: param(m, "delay") / 4.0,
            vel: (param(m, "vel_min"), param(m, "vel_max")),
            curve: 2f64.powf(-2.0 * param(m, "curve")),
            low: if low == 0 { i32::MIN } else { low - 69 },
            high: if high == 127 { i32::MAX } else { high - 69 },
            pads: (low - engine::PAD_KEY as i32, high - engine::PAD_KEY as i32),
            grid: match pick(m, "quantize") {
                0 => 0.0,
                i => rate_beats(i - 1),
            },
            strength: param(m, "strength"),
        }
    }

    fn play(&self, n: &Note, place: &Place, line: &mut Line) {
        let p = place.pitch(n);
        let passes = match place.what {
            What::Pitches => (self.low..=self.high).contains(&p),
            What::Pads => (self.pads.0..=self.pads.1).contains(&p),
            What::Drum => true,
        };
        if !passes {
            return;
        }
        let mut at = n.at;
        if self.grid > 0.0 {
            let beat = at + place.shift;
            at += ((beat / self.grid).round() * self.grid - beat) * self.strength;
        }
        let (min, max) = self.vel;
        let mut note = Note { at: at + self.delay, vel: min + (max - min) * n.vel.max(0.0).powf(self.curve), ..*n };
        if self.length > 0.0 {
            (note.len, note.open) = (self.length, false);
        }
        line.put(n, note, 0.0);
    }
}

/* ── the notes of a pattern ─────────────────────────────────── */

/// The notes of a pattern through a chain. What an effect puts after the
/// pattern's end is there too, up to one more pass: a loop plays it over its
/// next round.
pub(crate) fn run(midi: &[MidiFxConfig], kind: &str, tuning: &str, beats: f64, notes: &[PlannedNote]) -> Vec<PlannedNote> {
    let place = Place { end: beats, ..Place::of(kind, tuning) };
    let mut items: Vec<Item> = notes
        .iter()
        .enumerate()
        .map(|(i, n)| Item { on: true, n: Note { at: n.start, id: i as u64, degree: n.degree, octave: n.octave, vel: n.velocity, pad: n.pad, len: n.end - n.start, open: false } })
        .collect();
    let mut out = Vec::new();
    for s in &mut stages(midi, &place, false) {
        in_order(&mut items);
        s.process(&items, f64::INFINITY, &place, &mut out);
        out.retain(|i| i.n.at < beats * 2.0 - EPS);
        for i in &mut out {
            i.n.len = i.n.len.min(pass_end(i.n.at, beats) - i.n.at);
        }
        std::mem::swap(&mut items, &mut out);
    }
    items.truncate(MAX_PLANNED);
    items.iter().map(|i| i.n).map(|n| PlannedNote { step: (n.at * 4.0).round() as u32, start: n.at, end: n.at + n.len.max(SHORT), degree: n.degree, octave: n.octave, velocity: n.vel, pad: n.pad, warp: true }).collect()
}

/// A note stops where the pass it starts in does.
fn pass_end(at: f64, beats: f64) -> f64 {
    if at < beats - EPS { beats } else { beats * 2.0 }
}

/// What voice `voice` of a pattern plays, its note effects done, as plain
/// notes: written in the voice in place of its own, and with its effects
/// taken out, they sound the same. `round`: the pattern goes round, so what
/// is left at its end (echoes) is put at its beginning; else it is lost.
///
/// A voice that is a single drum has steps, not notes: of those only `step`
/// counts.
pub fn written(p: &TrackConfig, voice: usize, round: bool) -> Vec<NoteOverride> {
    let steps = p.steps.clamp(4, 64);
    let beats = steps as f64 / 4.0;
    let Some(v) = p.voices.get(voice) else { return Vec::new() };
    let kit = v.kind == "drumkit";
    let mut out: Vec<NoteOverride> = engine::plan_voice(v, steps, &p.tuning)
        .into_iter()
        .filter_map(|n| {
            let tail = n.warp && n.start >= beats - EPS;
            if tail && !round {
                return None;
            }
            let start = if tail { n.start - beats } else { n.start };
            // As it is heard, less the swing its step will get.
            let heard = 4.0 * if n.warp { warp(start, p.swing) } else { start + engine::swing_offset_beats(n.step, p.swing) };
            let off = |s: u32| heard - s as f64 - 4.0 * engine::swing_offset_beats(s, p.swing);
            let mut step = if n.warp { (heard + EPS).round() as u32 } else { n.step }.min(steps - 1);
            if off(step) < -0.5 && step > 0 {
                step -= 1;
            }
            let (nudge, len) = (off(step), (n.end - n.start) * 4.0);
            let whole = len.round().max(1.0);
            Some(NoteOverride {
                step,
                length: whole as u32,
                degree: if kit { n.pad as i32 } else { n.degree },
                octave: n.octave,
                velocity: Some(n.velocity.clamp(0.05, 1.0)),
                nudge: if nudge.abs() < EPS { 0.0 } else { nudge },
                exact: ((len - whole).abs() > EPS).then_some(len),
            })
        })
        .collect();
    out.sort_by(|a, b| (a.step as f64 + a.nudge).total_cmp(&(b.step as f64 + b.nudge)));
    out
}

/* ── by hand ────────────────────────────────────────────────── */

#[derive(Clone, Copy)]
struct Key {
    key: u8,
    id: u64,
    raw: Raw,
    down: bool,
}

#[derive(Clone, Copy)]
struct Sound {
    id: u64,
    /// Frames until it ends; infinite while its key is down.
    left: f64,
}

/// The note effects of an instrument played by hand, on the audio thread.
///
/// It follows the song's beat while something plays and goes on by itself at
/// the tempo otherwise, from the first key: a chord held with the transport
/// stopped starts at once.
pub(crate) struct Hand {
    stages: Vec<Stage>,
    place: Place,
    items: Vec<Item>,
    out: Vec<Item>,
    /// Struck since the last block.
    struck: Vec<Item>,
    sounding: Vec<Sound>,
    keys: Vec<Key>,
    latches: bool,
    ids: u64,
    /// The song's beat of the next frame, swing and all.
    beat: f64,
    spb: f64,
    swing: f64,
    tuning: String,
    ref_hz: f64,
}

impl Hand {
    /// `None` for a chain that needs none.
    pub fn new(midi: &[MidiFxConfig], kind: &str, tuning: &str, ref_hz: f64, swing: f64, spb: f64) -> Option<Hand> {
        if !is_needed(midi) {
            return None;
        }
        let place = Place::of(kind, tuning);
        let stages = stages(midi, &place, true);
        Some(Hand {
            latches: stages.iter().any(|s| matches!(&s.kind, Kind::Arp(a) if a.latch)),
            stages,
            place,
            items: Vec::with_capacity(WAITING),
            out: Vec::with_capacity(WAITING),
            struck: Vec::with_capacity(SOUNDING * 2),
            sounding: Vec::with_capacity(SOUNDING),
            keys: Vec::with_capacity(KEYS),
            ids: 0,
            beat: 0.0,
            spb,
            swing,
            tuning: tuning.into(),
            ref_hz,
        })
    }

    pub fn strike(&mut self, key: u8, on: bool, raw: Raw) {
        // Struck again without having been let go.
        self.up(key);
        if !on {
            return;
        }
        if !self.keys.iter().any(|k| k.down) {
            self.keys.clear();
            if !self.is_busy() && self.sounding.is_empty() && self.struck.is_empty() {
                // Nobody waits for the old beat: `block` puts the song's one
                // back when it plays.
                self.beat = 0.0;
                self.settle(0.0);
            }
        }
        if self.keys.len() == KEYS || self.struck.len() >= SOUNDING {
            return;
        }
        self.ids += 1;
        self.keys.push(Key { key, id: self.ids, raw, down: true });
        self.struck.push(Item { on: true, n: Note { at: 0.0, id: self.ids, degree: raw.degree, octave: raw.octave, vel: raw.vel, pad: raw.pad as usize, len: f64::INFINITY, open: true } });
    }

    fn up(&mut self, key: u8) {
        let Some(i) = self.keys.iter().position(|k| k.key == key && k.down) else { return };
        let k = self.keys[i];
        // The keys are at most half of what there is room for.
        self.struck.push(Item { on: false, n: Note { at: 0.0, id: k.id, degree: 0, octave: 0, vel: 0.0, pad: 0, len: 0.0, open: false } });
        if self.latches {
            self.keys[i].down = false;
        } else {
            self.keys.swap_remove(i);
        }
    }

    /// Goes on where `old`, the same instrument with other settings, was: the
    /// keys that are down, and the latched ones.
    pub fn take_over(&mut self, old: &Hand) {
        self.beat = old.beat;
        self.settle(old.beat);
        for k in old.keys.iter().filter(|k| k.down || self.latches) {
            self.ids += 1;
            let n = Note { at: 0.0, id: self.ids, degree: k.raw.degree, octave: k.raw.octave, vel: k.raw.vel, pad: k.raw.pad as usize, len: f64::INFINITY, open: true };
            self.keys.push(Key { id: self.ids, ..*k });
            self.struck.push(Item { on: true, n });
        }
        // Let go only now: a latched chord is one while a key of it is down.
        for k in self.keys.iter().filter(|k| !k.down) {
            self.struck.push(Item { on: false, n: Note { at: 0.0, id: k.id, degree: 0, octave: 0, vel: 0.0, pad: 0, len: 0.0, open: false } });
        }
    }

    /// Something is still to come without a key being struck.
    pub fn is_busy(&self) -> bool {
        self.stages.iter().any(Stage::is_busy)
    }

    pub fn clear(&mut self) {
        self.stages.iter_mut().for_each(Stage::clear);
        self.struck.clear();
        self.sounding.clear();
        self.keys.clear();
    }

    /// The effects' own beat stays, the song's is `beat` now.
    fn settle(&mut self, beat: f64) {
        let mine = self.place.floor;
        self.place.shift = unwarp(beat, self.swing) - mine;
        for s in &mut self.stages {
            if let Kind::Arp(a) = &mut s.kind {
                a.jumped(mine, &self.place);
            }
        }
    }

    /// The events of the next `frames`, their place in the block in `at`.
    /// `song`: the beat of the first frame, while something plays.
    pub fn block(&mut self, song: Option<f64>, frames: usize, out: &mut Vec<Ev>) {
        out.clear();
        // Where this block starts for the effects.
        self.place.floor = unwarp(self.beat, self.swing) - self.place.shift;
        if let Some(b) = song {
            if (b - self.beat).abs() > EPS {
                self.settle(b);
            }
            self.beat = b;
        }
        let start = self.beat;
        self.beat += frames as f64 / self.spb;
        let mut i = 0;
        while i < self.sounding.len() {
            let s = &mut self.sounding[i];
            if s.left < frames as f64 - 0.5 {
                out.push(Ev::off(s.left.max(0.0).round() as usize, s.id));
                self.sounding.swap_remove(i);
            } else {
                s.left -= frames as f64;
                i += 1;
            }
        }
        if !self.struck.is_empty() || self.is_busy() {
            self.play(start, frames, out);
        }
        self.place.floor = unwarp(self.beat, self.swing) - self.place.shift;
        out.sort_unstable_by_key(|e| (e.at, e.on, e.id));
    }

    fn play(&mut self, start: f64, frames: usize, out: &mut Vec<Ev>) {
        // A frame is nearest to what falls half a frame around it, as in the
        // notes of a pattern.
        let until = unwarp(start + (frames as f64 - 0.5) / self.spb, self.swing) - self.place.shift;
        self.items.clear();
        for mut i in self.struck.drain(..) {
            i.n.at = self.place.floor;
            self.items.push(i);
        }
        for s in &mut self.stages {
            s.process(&self.items, until, &self.place, &mut self.out);
            std::mem::swap(&mut self.items, &mut self.out);
        }
        for i in 0..self.items.len() {
            let Item { on, n } = self.items[i];
            let frame = ((warp(n.at + self.place.shift, self.swing) - start) * self.spb).max(0.0);
            let at = (frame.round() as usize).min(frames - 1);
            if !on {
                if let Some(j) = self.sounding.iter().position(|s| s.id == n.id) {
                    self.sounding.swap_remove(j);
                    out.push(Ev::off(at, n.id));
                }
                continue;
            }
            if self.sounding.len() == SOUNDING || out.len() >= BLOCK_EVENTS - SOUNDING * 2 {
                continue;
            }
            let freq = if self.place.what == What::Pitches { engine::resolve_frequency(n.degree, n.octave, &self.tuning, self.ref_hz) } else { 0.0 };
            out.push(Ev { at, id: n.id, on: true, freq, vel: n.vel, pad: n.pad, start: at, tail: false });
            let end = (frame + n.len * self.spb).max(at as f64 + 1.0);
            if end < frames as f64 - 0.5 {
                out.push(Ev::off(end.round() as usize, n.id));
            } else {
                self.sounding.push(Sound { id: n.id, left: end - frames as f64 });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::BLOCK;
    use crate::engine::{strike, VoiceConfig};

    const SR: f64 = 48_000.0;

    fn fx(kind: &str, params: &[(&str, f64)]) -> MidiFxConfig {
        for (k, _) in params {
            assert!(midi_fx_defs(kind).iter().any(|d| d.key == *k), "{kind} has no {k}");
        }
        MidiFxConfig { kind: kind.into(), params: params.iter().map(|(k, v)| (k.to_string(), *v)).collect() }
    }

    /// A note at `step`, `length` steps long, `pitch` semitones over A4.
    fn note(step: u32, length: u32, pitch: i32) -> NoteOverride {
        NoteOverride { step, length, degree: pitch, velocity: Some(0.8), ..NoteOverride::default() }
    }

    fn voice(kind: &str, notes: &[NoteOverride], midi: &[MidiFxConfig]) -> VoiceConfig {
        VoiceConfig { kind: kind.into(), notes: notes.to_vec(), midi: midi.to_vec(), ..VoiceConfig::default() }
    }

    fn plan(notes: &[NoteOverride], midi: &[MidiFxConfig]) -> Vec<PlannedNote> {
        engine::plan_voice(&voice("lead", notes, midi), 16, "edo12")
    }

    fn pitch(n: &PlannedNote) -> i32 {
        n.octave * 12 + n.degree
    }

    fn pitches(v: &[PlannedNote]) -> Vec<i32> {
        v.iter().map(pitch).collect()
    }

    /// Starts in sixteenths.
    fn starts(v: &[PlannedNote]) -> Vec<f64> {
        v.iter().map(|n| (n.start * 4.0 * 1000.0).round() / 1000.0).collect()
    }

    fn chord() -> Vec<NoteOverride> {
        vec![note(0, 8, 4), note(0, 8, 0), note(0, 8, 7)]
    }

    const SIXTEENTH: f64 = 12.0;
    const EIGHTH: f64 = 9.0;

    #[test]
    fn swing_is_the_engines_on_the_grid_and_goes_back() {
        for swing in [0.0, 0.4, 1.0] {
            for step in 0..32 {
                let b = step as f64 / 4.0;
                assert!((warp(b, swing) - b - engine::swing_offset_beats(step, swing)).abs() < 1e-12);
            }
            for i in -100..400 {
                let b = i as f64 * 0.0371;
                assert!((unwarp(warp(b, swing), swing) - b).abs() < 1e-9);
                assert!(warp(b + 0.01, swing) > warp(b, swing));
            }
        }
        assert_eq!([12, 13, 14, 0, 18].map(rate_beats).map(|b| (b * 1e6).round() / 1e6), [0.25, 0.375, 0.166667, 4.0, 0.0625]);
        assert_eq!(voices::RATES[EIGHTH as usize], "1/8");
    }

    #[test]
    fn the_arpeggiator_has_its_modes() {
        let run = |mode: f64, more: &[(&str, f64)]| plan(&chord(), &[fx("arp", &[&[("mode", mode), ("rate", SIXTEENTH)], more].concat())]);
        let up = run(0.0, &[]);
        assert_eq!(starts(&up), [0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0]);
        assert_eq!(pitches(&up), [0, 4, 7, 0, 4, 7, 0, 4]);
        assert!(up.iter().all(|n| (n.end - n.start - 0.2).abs() < 1e-9 && n.velocity == 0.8));
        assert_eq!(pitches(&run(1.0, &[])), [7, 4, 0, 7, 4, 0, 7, 4]);
        assert_eq!(pitches(&run(2.0, &[])), [0, 4, 7, 4, 0, 4, 7, 4]);
        assert_eq!(pitches(&run(3.0, &[])), [4, 0, 7, 4, 0, 7, 4, 0]);
        assert_eq!(pitches(&run(4.0, &[])), [0, 7, 4, 0, 7, 4, 0, 7]);
        assert_eq!(pitches(&run(0.0, &[("octaves", 2.0)])), [0, 4, 7, 12, 16, 19, 0, 4]);
        let all = run(6.0, &[("octaves", 2.0), ("rate", EIGHTH)]);
        assert_eq!(pitches(&all), [0, 4, 7, 12, 16, 19, 0, 4, 7, 12, 16, 19]);
        let random = pitches(&run(5.0, &[]));
        assert_eq!(random, pitches(&run(5.0, &[])));
        assert!(random.iter().all(|p| [0, 4, 7].contains(p)) && random != pitches(&run(5.0, &[("seed", 1.0)])));
        // Triplets, swing.
        assert_eq!(run(0.0, &[("rate", 11.0)]).len(), 6);
        assert_eq!(starts(&run(0.0, &[("swing", 1.0)]))[..3], [0.0, 1.333, 2.0]);
        // Longer than its step: they overlap, up to the pattern's end.
        let long = run(0.0, &[("gate", 1.5)]);
        assert!(long[0].end > long[1].start);
    }

    #[test]
    fn the_row_of_an_arpeggio_skips_ties_and_shapes() {
        let row = [("steps", 4.0), ("rate", SIXTEENTH), ("s02_on", 0.0), ("s03_pitch", 12.0), ("s03_vel", 0.5), ("s03_len", 0.5), ("s04_chance", 0.0)];
        let v = plan(&chord(), &[fx("arp", &row)]);
        // The skipped step takes no note of the chord, the unlucky one does.
        assert_eq!((starts(&v), pitches(&v)), (vec![0.0, 2.0, 4.0, 6.0], vec![0, 16, 0, 16]));
        assert!((v[1].velocity - 0.4).abs() < 1e-9 && (v[1].end - v[1].start - 0.1).abs() < 1e-9);
        let tied = plan(&chord(), &[fx("arp", &[("steps", 4.0), ("rate", SIXTEENTH), ("gate", 1.0), ("s02_tie", 1.0), ("s03_tie", 1.0)])]);
        assert_eq!((starts(&tied), pitches(&tied)), (vec![0.0, 3.0, 4.0, 7.0], vec![0, 4, 7, 0]));
        assert!((tied[0].end - 0.75).abs() < 1e-9);
        // The chord ends in the middle of a tie: so does the note.
        let short = plan(&[note(0, 2, 0)], &[fx("arp", &[("steps", 4.0), ("rate", SIXTEENTH), ("gate", 1.0), ("s02_tie", 1.0), ("s03_tie", 1.0)])]);
        assert!((short[0].end - 0.5).abs() < 1e-9, "{short:?}");
    }

    #[test]
    fn an_arpeggio_restarts_and_latches_as_told() {
        // Two chords, the second in the middle of a run of three eighths.
        let two = [note(1, 6, 0), note(1, 6, 4), note(1, 6, 7), note(7, 5, 12), note(7, 5, 16)];
        let run = |restart: f64, latch: f64| plan(&two, &[fx("arp", &[("rate", EIGHTH), ("restart", restart), ("latch", latch)])]);
        let v = run(0.0, 0.0);
        assert_eq!((starts(&v), pitches(&v)), (vec![1.0, 3.0, 5.0, 7.0, 9.0, 11.0], vec![0, 4, 7, 12, 16, 12]));
        // On the song's grid, and in its row.
        let v = run(1.0, 0.0);
        assert_eq!((starts(&v), pitches(&v)), (vec![2.0, 4.0, 6.0, 8.0, 10.0], vec![4, 7, 0, 12, 16]));
        assert_eq!(starts(&run(2.0, 0.0)), starts(&v));
        let v = run(0.0, 1.0);
        assert_eq!((starts(&v).last(), v.len()), (Some(&15.0), 8));
        // A hair late is on time.
        let v = plan(&[NoteOverride { nudge: 0.2, ..note(4, 4, 0) }], &[fx("arp", &[("rate", EIGHTH), ("restart", 1.0)])]);
        assert_eq!(starts(&v), [4.2, 6.0, 8.0]);
    }

    #[test]
    fn a_chord_has_shapes_inversions_and_its_own_notes() {
        let one = [note(0, 4, 0)];
        let run = |p: &[(&str, f64)]| {
            let mut v = pitches(&plan(&one, &[fx("chord", p)]));
            v.sort();
            v
        };
        assert_eq!(run(&[]), [0, 4, 7]);
        assert_eq!(run(&[("shape", 2.0), ("inversion", 1.0)]), [3, 7, 12]);
        assert_eq!(run(&[("inversion", -1.0)]), [-5, 0, 4]);
        assert_eq!(run(&[("spread", 1.0)]), [0, 7, 16]);
        assert_eq!(run(&[("shape", 0.0), ("notes", 8.0), ("n2_pitch", -12.0), ("n3_vel", 0.0), ("n4_chance", 0.0)]), [-12, 0, 14, 17, 21, 24]);
        let v = plan(&one, &[fx("chord", &[("n2_vel", 0.5)])]);
        assert!(v.iter().any(|n| pitch(n) == 4 && (n.velocity - 0.4).abs() < 1e-9));
        // A fifth and a third of nineteen steps; the steps of a just scale.
        let of = |tuning: &str| engine::plan_voice(&voice("lead", &one, &[fx("chord", &[])]), 16, tuning).iter().map(|n| n.degree).collect::<Vec<_>>();
        assert_eq!((of("edo19"), of("ji7")), (vec![0, 6, 11], vec![0, 2, 4]));
        assert_eq!(voices::CHORD_SHAPES.len(), midi_fx_defs("chord")[0].choices.len());
    }

    #[test]
    fn a_strum_spreads_the_chord() {
        let run = |p: &[(&str, f64)], notes: &[NoteOverride]| plan(notes, &[fx("strum", p)]);
        let v = run(&[("time", 0.5), ("slope", -0.5)], &chord());
        assert_eq!((starts(&v), pitches(&v)), (vec![0.0, 1.0, 2.0], vec![0, 4, 7]));
        assert!(v.iter().all(|n| (n.end - 2.0).abs() < 1e-9), "they end together");
        assert!((v[0].velocity - 0.8).abs() < 1e-9 && (v[2].velocity - 0.4).abs() < 1e-9);
        assert_eq!(pitches(&run(&[("direction", 1.0), ("time", 0.5)], &chord())), [7, 4, 0]);
        let twice: Vec<_> = chord().into_iter().chain([note(8, 4, 0), note(8, 4, 5)]).collect();
        assert_eq!(pitches(&run(&[("direction", 2.0)], &twice)), [0, 4, 7, 5, 0]);
        assert!(run(&[("time", 0.5), ("curve", 1.0)], &chord())[1].start > 0.3);
    }

    #[test]
    fn a_scale_snaps_drops_and_steps() {
        // C, C#, D, F# over C5 = 3 semitones over A4.
        let notes = [note(0, 1, 3), note(1, 1, 4), note(2, 1, 5), note(3, 1, 9), note(4, 1, -9)];
        let run = |p: &[(&str, f64)]| pitches(&plan(&notes, &[fx("scale", p)]));
        assert_eq!(run(&[("snap", 2.0)]), [3, 3, 5, 8, -9]);
        assert_eq!(run(&[("snap", 1.0)]), [3, 5, 5, 10, -9]);
        assert_eq!(run(&[("snap", 0.0)]), [3, 3, 5, 8, -9]);
        assert_eq!(run(&[("snap", 3.0)]), [3, 5, -9]);
        // A third up, inside the scale: E, F, G... and back an octave.
        assert_eq!(run(&[("snap", 3.0), ("shift", 2.0)]), [7, 8, -5]);
        assert_eq!(run(&[("snap", 3.0), ("shift", -7.0)]), [-9, -7, -21]);
        assert_eq!(run(&[("root", 2.0), ("snap", 3.0)]), [4, 5, 9]);
        for (name, s) in voices::SCALES {
            assert!(s[0] == 0 && s.windows(2).all(|w| w[0] < w[1]) && s[s.len() - 1] < 12, "{name}");
        }
        for tuning in crate::engine::TUNINGS {
            for scale in 0..voices::SCALES.len() {
                let s = Scale::new(&fx("scale", &[("scale", scale as f64), ("snap", 0.0)]), engine::octave_steps(tuning));
                for p in -40..40 {
                    let n = engine::octave_steps(tuning);
                    let to = p + s.moved(p, n).unwrap();
                    assert_eq!(s.moved(to, n), Some(0), "{tuning} {scale} {p}");
                }
            }
        }
    }

    #[test]
    fn an_echo_fades_climbs_bounces_and_skips() {
        let run = |p: &[(&str, f64)]| plan(&[note(0, 8, 0)], &[fx("echo", p)]);
        let v = run(&[("time", EIGHTH), ("feedback", 0.5), ("pitch", 12.0)]);
        assert_eq!((starts(&v), pitches(&v)), (vec![0.0, 2.0, 4.0, 6.0], vec![0, 12, 24, 36]));
        assert!((v[2].velocity - 0.2).abs() < 1e-9 && (v[0].end - 2.0).abs() < 1e-9 && (v[1].end - 1.0).abs() < 1e-9);
        assert_eq!(starts(&run(&[("time", 6.0), ("bounce", 1.0)])), [0.0, 4.0, 6.0, 7.0]);
        // The tresillo, as the rhythms have it.
        assert_eq!(starts(&run(&[("time", SIXTEENTH), ("hits", 3.0), ("count", 4.0)])), [0.0, 2.0, 5.0, 8.0, 10.0]);
        // Past the end: over what comes next, up to one more pass.
        let v = plan(&[note(14, 1, 0)], &[fx("echo", &[("time", 6.0), ("count", 16.0), ("feedback", 1.0)])]);
        assert_eq!(starts(&v), [14.0, 18.0, 22.0, 26.0, 30.0]);
    }

    #[test]
    fn a_shape_sets_length_velocity_keys_and_grid() {
        let notes = [NoteOverride { nudge: 0.4, velocity: Some(0.5), ..note(3, 3, 0) }, note(8, 1, 24)];
        let run = |p: &[(&str, f64)]| plan(&notes, &[fx("shape", p)]);
        let same = run(&[]);
        assert_eq!((starts(&same), same[0].velocity, same.len()), (vec![3.4, 8.0], 0.5, 2));
        let v = run(&[("length", 2.0), ("delay", 1.0), ("vel_min", 0.2), ("vel_max", 0.6), ("key_high", 80.0)]);
        assert_eq!((starts(&v), v.len()), (vec![4.4], 1));
        assert!((v[0].end - v[0].start - 0.5).abs() < 1e-9 && (v[0].velocity - 0.4).abs() < 1e-9);
        let q = |s: f64| starts(&run(&[("quantize", 1.0 + SIXTEENTH), ("strength", s)]))[0];
        assert_eq!((q(1.0), q(0.5)), (3.0, 3.2));
        assert!(run(&[("curve", 1.0)])[0].velocity > 0.6);
    }

    #[test]
    fn effects_run_in_a_row_in_any_order() {
        let one = [note(0, 4, 0)];
        let (c, a, up) = (fx("chord", &[]), fx("arp", &[("rate", SIXTEENTH)]), fx("transpose", &[("steps", 12.0)]));
        assert_eq!(pitches(&plan(&one, &[c.clone(), a.clone(), up.clone()])), [12, 16, 19, 12]);
        assert_eq!(plan(&one, &[a.clone(), c.clone()]).len(), 12);
        // The old ones after a new one: each note of the arpeggio is split.
        let v = plan(&one, &[up, a, fx("ratchet", &[("count", 2.0)])]);
        assert_eq!((v.len(), pitch(&v[0])), (8, 12));
        assert!((v[1].start - 0.1).abs() < 1e-9);
        // One that changes nothing leaves the notes where the old path has them.
        let notes: Vec<_> = (0..16).map(|i| NoteOverride { nudge: 0.1, ..note(i, 1, i as i32) }).collect();
        let (x, y) = (plan(&notes, &[]), plan(&notes, &[fx("shape", &[])]));
        for (x, y) in x.iter().zip(&y) {
            assert!((x.start - y.start).abs() < 1e-9 && (x.end - y.end).abs() < 1e-9 && (x.degree, x.octave, x.velocity) == (y.degree, y.octave, y.velocity));
        }
    }

    #[test]
    fn a_kit_keeps_its_pads_and_no_chain_runs_away() {
        let kit = |midi: &[MidiFxConfig]| engine::plan_voice(&voice("drumkit", &[note(0, 4, 2), note(0, 4, 5)], midi), 16, "edo12");
        assert_eq!(kit(&[fx("chord", &[]), fx("scale", &[])]).iter().map(|n| n.pad).collect::<Vec<_>>(), [2, 5]);
        assert_eq!(kit(&[fx("arp", &[("rate", SIXTEENTH), ("octaves", 3.0)])]).iter().map(|n| n.pad).collect::<Vec<_>>(), [2, 5, 2, 5]);
        let all: Vec<_> = (0..64).map(|i| note(i % 16, 16, i as i32)).collect();
        let worst = [fx("chord", &[("shape", 0.0), ("notes", 8.0)]), fx("echo", &[("count", 16.0), ("feedback", 1.0)]), fx("chord", &[("shape", 0.0), ("notes", 8.0)]), fx("arp", &[("mode", 6.0), ("rate", 18.0)])];
        assert!(plan(&all, &worst).len() <= MAX_PLANNED);
        assert!(plan(&all, &worst[..3]).len() <= MAX_PLANNED);
        assert!(plan(&[note(0, 1, i32::MAX)], &worst).iter().all(|n| n.start.is_finite()));
        // Whatever a project says.
        let mut odd = fx("arp", &[("rate", f64::NAN), ("steps", -3.0), ("octaves", 1e9), ("mode", 99.0)]);
        odd.params.insert("nothing".into(), 1.0);
        plan(&chord(), &[odd]);
    }

    #[test]
    fn written_notes_sound_the_same() {
        for swing in [0.0, 0.6] {
            let chain = [fx("chord", &[]), fx("arp", &[("rate", 17.0), ("s03_len", 0.3)]), fx("echo", &[("count", 2.0), ("feedback", 0.6)])];
            let mut p = TrackConfig { swing, voices: vec![voice("lead", &[note(1, 5, 0), note(9, 7, 3)], &chain)], ..TrackConfig::default() };
            let before = engine::note_events(&p, SR, 120.0, 4.0, false, 0.0);
            let notes = written(&p, 0, false);
            (p.voices[0].notes, p.voices[0].midi) = (notes, Vec::new());
            let after = engine::note_events(&p, SR, 120.0, 4.0, false, 0.0);
            let of = |v: &[Vec<Ev>]| {
                let mut v: Vec<_> = v[0].iter().map(|e| (e.at, e.on, (e.freq * 100.0) as i64, (e.vel * 1e6).round() as i64)).collect();
                v.sort();
                v
            };
            assert_eq!(of(&before), of(&after), "swing {swing}");
            assert!(before[0].len() > 40);
        }
        // Echoes past the end go round, or are lost.
        let p = TrackConfig { voices: vec![voice("lead", &[note(14, 1, 0)], &[fx("echo", &[("time", 6.0), ("count", 1.0)])])], ..TrackConfig::default() };
        assert_eq!(written(&p, 0, true).iter().map(|n| n.step).collect::<Vec<_>>(), [2, 14]);
        assert_eq!(written(&p, 0, false).len(), 1);
    }

    /* ── by hand ── */

    /// What a key does and when, in frames.
    type Act = (usize, u8, bool);

    fn hand(v: &VoiceConfig, swing: f64, bpm: f64) -> Hand {
        Hand::new(&v.midi, &v.kind, "edo12", 440.0, swing, SR * 60.0 / bpm).unwrap()
    }

    /// Plays `acts`; the events with the frame they fall on.
    fn by_hand(h: &mut Hand, v: &VoiceConfig, acts: &[Act], frames: usize, song: impl Fn(usize) -> Option<f64>) -> Vec<Ev> {
        let (mut all, mut block) = (Vec::new(), Vec::with_capacity(BLOCK_EVENTS));
        for at in (0..frames).step_by(BLOCK) {
            for (_, key, on) in acts.iter().filter(|a| (at..at + BLOCK).contains(&a.0)) {
                h.strike(*key, *on, strike(v, "edo12", 440.0, *key, 0.8).raw);
            }
            h.block(song(at), BLOCK, &mut block);
            assert!(block.iter().all(|e| e.at < BLOCK) && block.is_sorted_by_key(|e| (e.at, e.on)));
            all.extend(block.iter().map(|e| Ev { at: e.at + at, ..*e }));
        }
        all
    }

    fn told(v: &[Ev]) -> Vec<(usize, bool, i64, i64)> {
        let mut out: Vec<_> = v.iter().filter(|e| e.on).map(|e| (e.at, true, (e.freq * 100.0) as i64, (e.vel * 1e6).round() as i64)).collect();
        out.extend(v.iter().filter(|e| !e.on).map(|e| (e.at, false, 0, 0)));
        out.sort();
        out
    }

    #[test]
    fn a_held_chord_plays_what_the_same_notes_written_do() {
        let chains = [
            vec![fx("arp", &[("rate", 17.0), ("octaves", 2.0), ("swing", 0.5), ("mode", 5.0), ("s04_tie", 1.0), ("s05_chance", 0.5), ("steps", 5.0)])],
            // The last note is tied past the end of the chord.
            vec![fx("arp", &[("rate", 17.0), ("s02_tie", 1.0), ("steps", 5.0)])],
            vec![fx("arp", &[("restart", 1.0), ("rate", 11.0), ("gate", 1.6)]), fx("echo", &[("count", 2.0), ("time", 13.0), ("pitch", 5.0)]), fx("transpose", &[("steps", -12.0)])],
            vec![fx("chord", &[("shape", 11.0)]), fx("scale", &[]), fx("arp", &[("mode", 6.0), ("restart", 2.0)]), fx("ratchet", &[("count", 3.0)]), fx("shape", &[("delay", 0.5)])],
        ];
        for (c, chain) in chains.iter().enumerate() {
            for swing in [0.0, 0.7] {
                // A length does not swing, a key is let go when it is.
                if c == 1 && swing > 0.0 {
                    continue;
                }
                // Three beats of a chord at 125 BPM, whose beats are blocks.
                let bpm = 125.0;
                let v = voice("lead", &[note(0, 12, 0), note(0, 12, 4), note(0, 12, 7)], chain);
                let p = TrackConfig { swing, voices: vec![v.clone()], ..TrackConfig::default() };
                let want = engine::note_events(&p, SR, bpm, 4.0, false, 0.0).remove(0);
                let spb = SR * 60.0 / bpm;
                let up = (3.0 * spb) as usize;
                let acts = [(0, 69, true), (0, 73, true), (0, 76, true), (up, 69, false), (up, 73, false), (up, 76, false)];
                let frames = (4.0 * spb) as usize;
                // With the song, and with nothing playing.
                for song in [true, false] {
                    let mut h = hand(&v, swing, bpm);
                    let got = by_hand(&mut h, &v, &acts, frames, |at| song.then_some(at as f64 / spb));
                    let got: Vec<_> = got.into_iter().filter(|e| e.at < frames).collect();
                    let want: Vec<_> = want.iter().copied().filter(|e| e.at < frames).collect();
                    assert_eq!(told(&got), told(&want), "chain {c}, swing {swing}, song {song}");
                    assert!(got.len() > 20);
                }
            }
        }
    }

    #[test]
    fn every_note_by_hand_ends() {
        let chains = [
            vec![fx("chord", &[]), fx("strum", &[("time", 0.5)]), fx("echo", &[("count", 6.0), ("time", 6.0)])],
            vec![fx("echo", &[("count", 16.0), ("time", 15.0), ("feedback", 1.0)]), fx("chord", &[("shape", 0.0), ("notes", 8.0)]), fx("arp", &[("mode", 6.0), ("rate", 18.0), ("gate", 2.0)])],
            vec![fx("shape", &[("quantize", 4.0), ("delay", 3.0)]), fx("strum", &[("direction", 2.0)])],
        ];
        for chain in &chains {
            let v = voice("lead", &[], chain);
            let mut h = hand(&v, 0.3, 120.0);
            // Ten fingers, short and long, some struck twice.
            let acts: Vec<Act> = (0..120usize).map(|i| (i * 700, 50 + (i * 7 % 23) as u8, i % 3 != 2)).chain((40..80).map(|k| (120 * 700, k, false))).collect();
            let got = by_hand(&mut h, &v, &acts, SR as usize * 24, |_| None);
            let mut down = std::collections::HashSet::new();
            let mut most = 0;
            for e in &got {
                assert_eq!(if e.on { down.insert(e.id) } else { down.remove(&e.id) }, true, "{e:?}");
                most = most.max(down.len());
            }
            assert!(down.is_empty() && !h.is_busy() && got.len() > 50 && most <= SOUNDING, "{} left, {most}", down.len());
        }
    }

    #[test]
    fn a_hand_arpeggio_follows_the_song_and_its_loop() {
        let v = voice("lead", &[], &[fx("arp", &[("restart", 1.0), ("rate", EIGHTH)])]);
        let spb = SR / 2.0;
        // A loop of four beats, which starts in the middle of a block.
        let turn = (4.0 * spb) as usize + 17;
        let mut h = hand(&v, 0.0, 120.0);
        let got = by_hand(&mut h, &v, &[(9000, 69, true)], turn * 3, |at| Some((at % turn) as f64 / spb));
        let ons: Vec<usize> = got.iter().filter(|e| e.on).map(|e| e.at).collect();
        assert_eq!(ons[0], (0.5 * spb) as usize, "it waits for the grid");
        for w in ons.windows(2) {
            assert!((w[1] - w[0]).abs_diff((0.5 * spb) as usize) <= 17 + 1, "{w:?}");
        }
        assert!((23..=24).contains(&ons.len()));
        for on in &ons[1..] {
            assert!((*on % turn) % (spb as usize / 2) <= BLOCK, "{on}");
        }
    }

    #[test]
    fn keys_stay_down_when_a_knob_turns() {
        let v = voice("lead", &[], &[fx("arp", &[("latch", 1.0)])]);
        let mut h = hand(&v, 0.0, 120.0);
        by_hand(&mut h, &v, &[(0, 69, true), (0, 73, true), (4800, 69, false), (4800, 73, false)], 24_000, |_| None);
        assert!(h.is_busy(), "latched");
        let faster = voice("lead", &[], &[fx("arp", &[("latch", 1.0), ("rate", 15.0)])]);
        let mut n = hand(&faster, 0.0, 120.0);
        n.take_over(&h);
        let got = by_hand(&mut n, &faster, &[], 24_000, |_| None);
        assert_eq!(got.iter().filter(|e| e.on).count(), 8);
        // Without the latch nobody is there any more.
        let mut n = hand(&voice("lead", &[], &[fx("arp", &[])]), 0.0, 120.0);
        n.take_over(&h);
        assert!(by_hand(&mut n, &faster, &[], 24_000, |_| None).is_empty());
        // Another chord takes its place; letting go of all ends it.
        let got = by_hand(&mut h, &v, &[(0, 60, true)], 24_000, |_| None);
        assert!(got.iter().filter(|e| e.on).all(|e| (e.freq - 261.6).abs() < 0.1));
        h.clear();
        assert!(!h.is_busy());
    }

    /// What it costs: `cargo test --release -- --ignored --nocapture cost`.
    #[test]
    #[ignore]
    fn cost() {
        let chain = [fx("chord", &[]), fx("arp", &[("rate", SIXTEENTH), ("octaves", 4.0)]), fx("echo", &[])];
        let v = voice("lead", &[note(0, 16, 0)], &chain);
        let t = std::time::Instant::now();
        (0..100).for_each(|_| assert!(engine::plan_voice(&v, 16, "edo12").len() > 40));
        println!("a pattern: {:.3} ms", t.elapsed().as_secs_f64() * 10.0);
        let mut h = hand(&v, 0.0, 120.0);
        let t = std::time::Instant::now();
        by_hand(&mut h, &v, &[(0, 69, true)], SR as usize * 100, |_| None);
        println!("by hand: {:.4}% of a core", t.elapsed().as_secs_f64());
    }
}
