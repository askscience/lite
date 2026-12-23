//! Outlines of shapes: PowerPoint's presets and free forms (the formulas of ECMA-376,
//! in `presets.txt`) and OpenDocument's enhanced geometry, worked out for a box of a
//! given size.
//!
//! `presets.txt` holds one shape a line, made from the presetShapeDefinitions.xml that
//! Apache POI ships (Apache License 2.0): `name|adjustments|guides|text box|path|...`.

use std::collections::HashMap;

/// How a path of a shape is filled, against the shape's own fill.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum Shade {
    #[default]
    Normal,
    None,
    /// Mixed with white or black by this much.
    Lighter(f32),
    Darker(f32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cmd {
    M(f32, f32),
    L(f32, f32),
    C(f32, f32, f32, f32, f32, f32),
    Z,
}

/// One path in the box's own units.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Outline {
    pub shade: Shade,
    pub stroke: bool,
    pub cmds: Vec<Cmd>,
}

/// A shape worked out: its paths and the box its text goes in (left, top, right, bottom).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Shape {
    pub paths: Vec<Outline>,
    pub text: Option<[f32; 4]>,
}

/// A shape as its file describes it.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Form {
    /// Default values of the adjustments, then the guides in order: name and formula.
    pub values: Vec<(String, String)>,
    pub text: Option<[String; 4]>,
    pub paths: Vec<FormPath>,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct FormPath {
    /// The size the coordinates are given for (0: the box itself).
    pub w: f64,
    pub h: f64,
    pub shade: Shade,
    pub stroke: bool,
    /// `M x y L x y A wR hR start sweep C .. Q .. Z`, numbers or guide names.
    pub cmds: Vec<String>,
}

const PRESETS: &str = include_str!("presets.txt");

/// One of PowerPoint's shapes by name.
pub fn preset(name: &str) -> Option<Form> {
    let line = PRESETS.lines().find(|l| l.split('|').next() == Some(name))?;
    let mut f = line.split('|').skip(1);
    let pairs = |s: &str| s.split(';').filter_map(|p| p.split_once('=')).map(|(k, v)| (k.to_string(), v.to_string())).collect::<Vec<_>>();
    let mut form = Form { values: pairs(f.next()?), ..Form::default() };
    form.values.extend(pairs(f.next()?));
    let t: Vec<String> = f.next()?.split(' ').map(String::from).collect();
    form.text = <[String; 4]>::try_from(t).ok();
    for p in f {
        let (head, cmds) = p.split_once(':')?;
        let mut h = head.split(' ');
        let mut num = || h.next().and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
        let (w, hh) = (num(), num());
        let shade = shade(h.next().unwrap_or("norm"));
        form.paths.push(FormPath { w, h: hh, shade, stroke: h.next() != Some("0"), cmds: cmds.split_whitespace().map(String::from).collect() });
    }
    Some(form)
}

pub fn shade(s: &str) -> Shade {
    match s {
        "none" => Shade::None,
        "lighten" => Shade::Lighter(0.4),
        "lightenLess" => Shade::Lighter(0.2),
        "darken" => Shade::Darker(0.4),
        "darkenLess" => Shade::Darker(0.2),
        _ => Shade::Normal,
    }
}

/// The names of the adjustments of a preset.
pub fn adjustments(name: &str) -> Vec<String> {
    let line = PRESETS.lines().find(|l| l.split('|').next() == Some(name)).unwrap_or_default();
    line.split('|').nth(1).unwrap_or_default().split(';').filter_map(|p| p.split_once('=')).map(|p| p.0.to_string()).collect()
}

/// The values shapes are worked out with, in the units of the file (`w` by `h`).
struct Vars(HashMap<String, f64>);

impl Vars {
    fn new(w: f64, h: f64) -> Vars {
        let (ss, ls) = (w.min(h), w.max(h));
        let mut m = HashMap::new();
        for (k, v) in [
            ("w", w), ("h", h), ("l", 0.0), ("t", 0.0), ("r", w), ("b", h), ("hc", w / 2.0), ("vc", h / 2.0), ("ss", ss), ("ls", ls),
            ("cd2", 10_800_000.0), ("cd4", 5_400_000.0), ("cd8", 2_700_000.0), ("3cd4", 16_200_000.0), ("3cd8", 8_100_000.0), ("5cd8", 13_500_000.0), ("7cd8", 18_900_000.0),
        ] {
            m.insert(k.to_string(), v);
        }
        for d in [2u32, 3, 4, 5, 6, 8, 10, 12, 16, 32] {
            m.insert(format!("wd{d}"), w / f64::from(d));
            m.insert(format!("hd{d}"), h / f64::from(d));
            m.insert(format!("ssd{d}"), ss / f64::from(d));
        }
        Vars(m)
    }

    fn get(&self, s: &str) -> f64 {
        s.parse().ok().or_else(|| self.0.get(s).copied()).unwrap_or(0.0)
    }

    fn formula(&self, f: &str) -> f64 {
        let mut t = f.split_whitespace();
        let op = t.next().unwrap_or("val");
        let a: Vec<f64> = t.map(|x| self.get(x)).collect();
        let v = |i: usize| a.get(i).copied().unwrap_or(0.0);
        // Angles are in sixty thousandths of a degree.
        let rad = |x: f64| (x / 60_000.0).to_radians();
        let r = match op {
            "val" => v(0),
            "*/" => v(0) * v(1) / if v(2) == 0.0 { 1.0 } else { v(2) },
            "+-" => v(0) + v(1) - v(2),
            "+/" => (v(0) + v(1)) / if v(2) == 0.0 { 1.0 } else { v(2) },
            "?:" => if v(0) > 0.0 { v(1) } else { v(2) },
            "abs" => v(0).abs(),
            "at2" => v(1).atan2(v(0)).to_degrees() * 60_000.0,
            "cat2" => v(0) * v(2).atan2(v(1)).cos(),
            "sat2" => v(0) * v(2).atan2(v(1)).sin(),
            "cos" => v(0) * rad(v(1)).cos(),
            "sin" => v(0) * rad(v(1)).sin(),
            "tan" => v(0) * rad(v(1)).tan(),
            "max" => v(0).max(v(1)),
            "min" => v(0).min(v(1)),
            "mod" => (v(0) * v(0) + v(1) * v(1) + v(2) * v(2)).sqrt(),
            "pin" => v(1).max(v(0)).min(v(2)),
            "sqrt" => v(0).max(0.0).sqrt(),
            _ => self.get(op),
        };
        if r.is_finite() { r } else { 0.0 }
    }
}

/// Works out `form` for a box `w` by `h` in EMU, with the adjustments the file gives;
/// the result is in units of `per` EMU each.
pub fn shape(form: &Form, adjust: &[(String, f64)], w: f64, h: f64, per: f64) -> Shape {
    let mut v = Vars::new(w, h);
    for (k, f) in &form.values {
        let x = adjust.iter().find(|a| a.0 == *k).map_or_else(|| v.formula(f), |a| a.1);
        v.0.insert(k.clone(), x);
    }
    let mut out = Shape { text: form.text.as_ref().map(|t| [0, 1, 2, 3].map(|i| (v.get(&t[i]) / per) as f32)), ..Shape::default() };
    for p in &form.paths {
        let (kx, ky) = (if p.w > 0.0 { w / p.w } else { 1.0 } / per, if p.h > 0.0 { h / p.h } else { 1.0 } / per);
        let mut o = Outline { shade: p.shade, stroke: p.stroke, cmds: Vec::new() };
        let mut pen = Pen { at: (0.0, 0.0), start: (0.0, 0.0), k: (kx, ky), out: &mut o.cmds };
        let mut i = 0;
        let word = |i: usize| p.cmds.get(i).map_or("", String::as_str);
        while i < p.cmds.len() {
            let n = |k: usize| v.get(word(i + k));
            match word(i) {
                "M" => {
                    pen.go(n(1), n(2));
                    i += 3;
                }
                "L" => {
                    pen.line(n(1), n(2));
                    i += 3;
                }
                "C" => {
                    pen.curve(n(1), n(2), n(3), n(4), n(5), n(6));
                    i += 7;
                }
                "Q" => {
                    pen.quad(n(1), n(2), n(3), n(4));
                    i += 5;
                }
                "A" => {
                    pen.on(n(1), n(2), n(3) / 60_000.0, n(4) / 60_000.0);
                    i += 5;
                }
                "Z" => {
                    pen.close();
                    i += 1;
                }
                _ => i += 1,
            }
        }
        out.paths.push(o);
    }
    out
}

/// The parameter of the point an ellipse's ray at angle `a` meets, on the same turn.
fn ellipse_angle(a: f64, rx: f64, ry: f64) -> f64 {
    if rx <= 0.0 || ry <= 0.0 {
        return a;
    }
    let p = (rx * a.sin()).atan2(ry * a.cos());
    p + ((a - p) / std::f64::consts::TAU).round() * std::f64::consts::TAU
}

struct Pen<'a> {
    at: (f64, f64),
    start: (f64, f64),
    k: (f64, f64),
    out: &'a mut Vec<Cmd>,
}

impl Pen<'_> {
    fn p(&self, x: f64, y: f64) -> (f32, f32) {
        ((x * self.k.0) as f32, (y * self.k.1) as f32)
    }
    fn go(&mut self, x: f64, y: f64) {
        let p = self.p(x, y);
        self.out.push(Cmd::M(p.0, p.1));
        (self.at, self.start) = ((x, y), (x, y));
    }
    fn begun(&mut self) {
        if self.out.is_empty() || self.out.last() == Some(&Cmd::Z) {
            let (x, y) = self.at;
            self.go(x, y);
        }
    }
    fn line(&mut self, x: f64, y: f64) {
        self.begun();
        let p = self.p(x, y);
        self.out.push(Cmd::L(p.0, p.1));
        self.at = (x, y);
    }
    fn curve(&mut self, a: f64, b: f64, c: f64, d: f64, x: f64, y: f64) {
        self.begun();
        let (p, q, r) = (self.p(a, b), self.p(c, d), self.p(x, y));
        self.out.push(Cmd::C(p.0, p.1, q.0, q.1, r.0, r.1));
        self.at = (x, y);
    }
    fn quad(&mut self, a: f64, b: f64, x: f64, y: f64) {
        let (x0, y0) = self.at;
        let t = 2.0 / 3.0;
        self.curve(x0 + (a - x0) * t, y0 + (b - y0) * t, x + (a - x) * t, y + (b - y) * t, x, y);
    }
    /// An arc of radii `wr` and `hr` that starts where the pen is, at `st` degrees, and
    /// turns by `sw`.
    fn on(&mut self, wr: f64, hr: f64, st: f64, sw: f64) {
        // The angle is that of the ray, not of the ellipse's own parameter.
        let own = |deg: f64| ellipse_angle(deg.to_radians(), wr, hr);
        let (a, b) = (own(st), own(st + sw));
        self.arc(self.at.0 - wr * a.cos(), self.at.1 - hr * a.sin(), wr, hr, a, b - a);
    }
    /// An arc around (`cx`, `cy`) from the parameter `a`, turning by `turn` radians.
    fn arc(&mut self, cx: f64, cy: f64, rx: f64, ry: f64, a: f64, turn: f64) {
        let turn = turn.clamp(-std::f64::consts::TAU, std::f64::consts::TAU);
        let n = (turn.abs() / std::f64::consts::FRAC_PI_2).ceil().max(1.0);
        let step = turn / n;
        let k = 4.0 / 3.0 * (step / 4.0).tan();
        let mut t = a;
        for _ in 0..n as usize {
            let u = t + step;
            let (c0, s0, c1, s1) = (t.cos(), t.sin(), u.cos(), u.sin());
            self.curve(cx + rx * (c0 - k * s0), cy + ry * (s0 + k * c0), cx + rx * (c1 + k * s1), cy + ry * (s1 - k * c1), cx + rx * c1, cy + ry * s1);
            t = u;
        }
    }
    fn close(&mut self) {
        if !self.out.is_empty() {
            self.out.push(Cmd::Z);
            self.at = self.start;
        }
    }
}

// ---------- OpenDocument ----------

/// What an OpenDocument custom shape says of its form (`draw:enhanced-geometry`).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Enhanced {
    pub view: [f64; 4],
    pub path: String,
    /// The sizes the path's parts are written in, when each has its own.
    pub sizes: Vec<(f64, f64)>,
    /// `draw:text-areas`: four values.
    pub text: String,
    pub equations: Vec<(String, String)>,
    pub modifiers: Vec<f64>,
    pub mirror: (bool, bool),
}

struct Odf<'a> {
    e: &'a Enhanced,
    w: f64,
    h: f64,
    made: std::cell::RefCell<HashMap<String, f64>>,
}

impl Odf<'_> {
    fn name(&self, s: &str) -> f64 {
        let [x, y, w, h] = self.e.view;
        match s {
            "left" => x,
            "top" => y,
            "right" => x + w,
            "bottom" => y + h,
            "width" => w,
            "height" => h,
            // The size of the shape, in hundredths of a millimeter.
            "logwidth" => self.w,
            "logheight" => self.h,
            "xstretch" | "ystretch" | "hasstroke" | "hasfill" => 1.0,
            "pi" => std::f64::consts::PI,
            _ => 0.0,
        }
    }

    fn value(&self, s: &str, deep: u32) -> f64 {
        let mut p = Sum { s: s.as_bytes(), at: 0, o: self, deep };
        let v = p.sum();
        if v.is_finite() { v } else { 0.0 }
    }
}

/// The infix formulas of `draw:equation`.
struct Sum<'a> {
    s: &'a [u8],
    at: usize,
    o: &'a Odf<'a>,
    deep: u32,
}

impl Sum<'_> {
    fn peek(&mut self) -> u8 {
        while self.s.get(self.at).is_some_and(u8::is_ascii_whitespace) {
            self.at += 1;
        }
        self.s.get(self.at).copied().unwrap_or(0)
    }
    fn sum(&mut self) -> f64 {
        let mut v = self.product();
        loop {
            match self.peek() {
                b'+' => {
                    self.at += 1;
                    v += self.product();
                }
                b'-' => {
                    self.at += 1;
                    v -= self.product();
                }
                _ => return v,
            }
        }
    }
    fn product(&mut self) -> f64 {
        let mut v = self.one();
        loop {
            match self.peek() {
                b'*' => {
                    self.at += 1;
                    v *= self.one();
                }
                b'/' => {
                    self.at += 1;
                    let d = self.one();
                    v = if d == 0.0 { 0.0 } else { v / d };
                }
                _ => return v,
            }
        }
    }
    fn word(&mut self) -> String {
        let from = self.at;
        while self.s.get(self.at).is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.')) {
            self.at += 1;
        }
        String::from_utf8_lossy(&self.s[from..self.at]).into_owned()
    }
    fn one(&mut self) -> f64 {
        if self.deep > 200 {
            self.at = self.s.len();
            return 0.0;
        }
        self.deep += 1;
        let v = self.atom();
        self.deep -= 1;
        v
    }
    fn atom(&mut self) -> f64 {
        match self.peek() {
            b'-' => {
                self.at += 1;
                -self.one()
            }
            b'+' => {
                self.at += 1;
                self.one()
            }
            b'(' => {
                self.at += 1;
                let v = self.sum();
                if self.peek() == b')' {
                    self.at += 1;
                }
                v
            }
            b'$' => {
                self.at += 1;
                self.word().parse::<usize>().ok().and_then(|i| self.o.e.modifiers.get(i).copied()).unwrap_or(0.0)
            }
            b'?' => {
                self.at += 1;
                let n = self.word();
                if let Some(v) = self.o.made.borrow().get(&n) {
                    return *v;
                }
                let v = self.o.e.equations.iter().find(|e| e.0 == n).map_or(0.0, |e| self.o.value(&e.1, self.deep));
                self.o.made.borrow_mut().insert(n, v);
                v
            }
            c if c.is_ascii_digit() || c == b'.' => {
                let from = self.at;
                while let Some(c) = self.s.get(self.at) {
                    let sign = matches!(c, b'+' | b'-') && matches!(self.s[self.at - 1], b'e' | b'E') && self.at > from;
                    if !(c.is_ascii_digit() || matches!(c, b'.' | b'e' | b'E') || sign) {
                        break;
                    }
                    self.at += 1;
                }
                std::str::from_utf8(&self.s[from..self.at]).ok().and_then(|s| s.parse().ok()).unwrap_or(0.0)
            }
            c if c.is_ascii_alphabetic() => {
                let n = self.word();
                if self.peek() != b'(' {
                    return self.o.name(&n);
                }
                self.at += 1;
                let mut a = Vec::new();
                loop {
                    a.push(self.sum());
                    match self.peek() {
                        b',' => self.at += 1,
                        b')' => {
                            self.at += 1;
                            break;
                        }
                        _ => break,
                    }
                }
                let v = |i: usize| a.get(i).copied().unwrap_or(0.0);
                match n.as_str() {
                    "abs" => v(0).abs(),
                    "sqrt" => v(0).max(0.0).sqrt(),
                    "sin" => v(0).sin(),
                    "cos" => v(0).cos(),
                    "tan" => v(0).tan(),
                    "atan" => v(0).atan(),
                    "atan2" => v(0).atan2(v(1)),
                    "min" => v(0).min(v(1)),
                    "max" => v(0).max(v(1)),
                    "if" => if v(0) > 0.0 { v(1) } else { v(2) },
                    _ => 0.0,
                }
            }
            _ => {
                self.at += 1;
                0.0
            }
        }
    }
}

/// Works out an OpenDocument form for a box `w` by `h` hundredths of a millimeter; the
/// result is in units of `per` of them.
pub fn enhanced(e: &Enhanced, w: f64, h: f64, per: f64) -> Shape {
    let o = Odf { e, w, h, made: Default::default() };
    let [vx, vy, vw, vh] = e.view;
    let k = (if vw > 0.0 { w / vw } else { 1.0 } / per, if vh > 0.0 { h / vh } else { 1.0 } / per);
    // Words: letters are commands, the rest values.
    let mut words: Vec<Result<char, f64>> = Vec::new();
    let mut depth = 0;
    let mut now = String::new();
    let end = |now: &mut String, words: &mut Vec<Result<char, f64>>| {
        if !now.is_empty() {
            words.push(Err(o.value(now, 0)));
            now.clear();
        }
    };
    let mut before = ' ';
    for c in e.path.chars() {
        let part = depth > 0 || (now.starts_with(['?', '$']) && (c.is_ascii_alphanumeric() || c == '_')) || matches!(c, '?' | '$' | '(' | '-' | '.') || c.is_ascii_digit();
        if c == '-' && depth == 0 && before != 'e' || matches!(c, '?' | '$') && depth == 0 {
            end(&mut now, &mut words);
        }
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ => {}
        }
        if part {
            now.push(c);
        } else {
            end(&mut now, &mut words);
            if c.is_ascii_alphabetic() {
                words.push(Ok(c));
            }
        }
        before = c;
    }
    end(&mut now, &mut words);

    let mut out = Shape::default();
    let mut cur = Outline { stroke: true, ..Outline::default() };
    let mut state = ((0.0, 0.0), (0.0, 0.0));
    let sized = |n: usize| match e.sizes.get(n) {
        Some(s) if s.0 > 0.0 && s.1 > 0.0 => (w / s.0 / per, h / s.1 / per),
        _ => k,
    };
    let mut kp = sized(0);
    let mut i = 0;
    while i < words.len() {
        let Ok(c) = words[i] else {
            i += 1;
            continue;
        };
        i += 1;
        let from = i;
        while matches!(words.get(i), Some(Err(_))) {
            i += 1;
        }
        let a: Vec<f64> = words[from..i].iter().filter_map(|w| w.err()).collect();
        let mut pen = Pen { at: state.0, start: state.1, k: kp, out: &mut cur.cmds };
        let (x, y) = (|v: f64| v - vx, |v: f64| v - vy);
        match c {
            'M' => a.chunks_exact(2).enumerate().for_each(|(n, p)| if n == 0 { pen.go(x(p[0]), y(p[1])) } else { pen.line(x(p[0]), y(p[1])) }),
            'L' => a.chunks_exact(2).for_each(|p| pen.line(x(p[0]), y(p[1]))),
            'C' => a.chunks_exact(6).for_each(|p| pen.curve(x(p[0]), y(p[1]), x(p[2]), y(p[3]), x(p[4]), y(p[5]))),
            'Q' => a.chunks_exact(4).for_each(|p| pen.quad(x(p[0]), y(p[1]), x(p[2]), y(p[3]))),
            'Z' => pen.close(),
            'F' => cur.shade = Shade::None,
            'S' => cur.stroke = false,
            'N' => {
                if !cur.cmds.is_empty() {
                    out.paths.push(std::mem::replace(&mut cur, Outline { stroke: true, ..Outline::default() }));
                    kp = sized(out.paths.len());
                }
                continue;
            }
            // Arcs by center, radii and degrees; U starts a new part.
            'T' | 'U' => a.chunks_exact(6).for_each(|p| {
                let (cx, cy, rx, ry, s, t) = (x(p[0]), y(p[1]), p[2], p[3], p[4].to_radians(), p[5].to_radians());
                let to = (cx + rx * s.cos(), cy + ry * s.sin());
                if c == 'U' || pen.out.is_empty() { pen.go(to.0, to.1) } else { pen.line(to.0, to.1) }
                let turn = if (t - s).abs() < 1e-9 { 0.0 } else { t - s };
                pen.arc(cx, cy, rx, ry, s, turn);
            }),
            // Arcs in a box between two points: A and B against the clock, W and V with it.
            'A' | 'B' | 'W' | 'V' => a.chunks_exact(8).for_each(|p| {
                let (l, t, r, b) = (x(p[0]), y(p[1]), x(p[2]), y(p[3]));
                let (cx, cy, rx, ry) = ((l + r) / 2.0, (t + b) / 2.0, (r - l).abs() / 2.0, (b - t).abs() / 2.0);
                let at = |px: f64, py: f64| ((py - cy) / ry.max(1e-9)).atan2((px - cx) / rx.max(1e-9));
                let (s, e) = (at(x(p[4]), y(p[5])), at(x(p[6]), y(p[7])));
                let clock = matches!(c, 'W' | 'V');
                let mut turn = e - s;
                if clock && turn <= 0.0 {
                    turn += std::f64::consts::TAU;
                } else if !clock && turn >= 0.0 {
                    turn -= std::f64::consts::TAU;
                }
                let to = (cx + rx * s.cos(), cy + ry * s.sin());
                if matches!(c, 'B' | 'V') || pen.out.is_empty() { pen.go(to.0, to.1) } else { pen.line(to.0, to.1) }
                pen.arc(cx, cy, rx, ry, s, turn);
            }),
            // Arcs that go on from the point: radii, the angle there and the turn.
            'G' => a.chunks_exact(4).for_each(|p| pen.on(p[0], p[1], p[2], p[3])),
            // Quarters of an ellipse, leaving along x (X) or along y (Y), in turns.
            'X' | 'Y' => {
                let mut flat = c == 'X';
                for p in a.chunks_exact(2) {
                    let (x1, y1) = (x(p[0]), y(p[1]));
                    let (x0, y0) = pen.at;
                    let q = 0.552_284_75;
                    if flat {
                        pen.curve(x0 + (x1 - x0) * q, y0, x1, y1 - (y1 - y0) * q, x1, y1);
                    } else {
                        pen.curve(x0, y0 + (y1 - y0) * q, x1 - (x1 - x0) * q, y1, x1, y1);
                    }
                    flat = !flat;
                }
            }
            _ => {}
        }
        state = (pen.at, pen.start);
    }
    if !cur.cmds.is_empty() {
        out.paths.push(cur);
    }
    let area = e.text.split(',').next().unwrap_or_default();
    let mut t = Vec::new();
    let mut from = 0;
    let mut depth = 0;
    for (i, c) in area.char_indices().chain([(area.len(), ' ')]) {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            ' ' if depth == 0 => {
                if from < i {
                    t.push(o.value(&area[from..i], 0));
                }
                from = i + 1;
            }
            _ => {}
        }
    }
    if let [l, tt, r, b] = t[..] {
        out.text = Some([((l - vx) * k.0) as f32, ((tt - vy) * k.1) as f32, ((r - vx) * k.0) as f32, ((b - vy) * k.1) as f32]);
    }
    let size = ((w / per) as f32, (h / per) as f32);
    if e.mirror.0 || e.mirror.1 {
        let f = |x: &mut f32, y: &mut f32| {
            if e.mirror.0 {
                *x = size.0 - *x;
            }
            if e.mirror.1 {
                *y = size.1 - *y;
            }
        };
        for c in out.paths.iter_mut().flat_map(|p| &mut p.cmds) {
            match c {
                Cmd::M(x, y) | Cmd::L(x, y) => f(x, y),
                Cmd::C(a, b, c, d, x, y) => {
                    f(a, b);
                    f(c, d);
                    f(x, y);
                }
                Cmd::Z => {}
            }
        }
        if let Some([l, t, r, b]) = &mut out.text {
            f(l, t);
            f(r, b);
            (*l, *r) = (l.min(*r), l.max(*r));
            (*t, *b) = (t.min(*b), t.max(*b));
        }
    }
    out
}

/// An SVG path (`svg:d` of a drawn line or polygon), in its own units.
pub fn svg(d: &str) -> Vec<Cmd> {
    let mut out = Vec::new();
    let mut pen = Pen { at: (0.0, 0.0), start: (0.0, 0.0), k: (1.0, 1.0), out: &mut out };
    let b = d.as_bytes();
    let mut i = 0;
    let mut cmd = b' ';
    let mut handle: Option<(f64, f64)> = None;
    let num = |i: &mut usize| -> Option<f64> {
        while b.get(*i).is_some_and(|c| c.is_ascii_whitespace() || *c == b',') {
            *i += 1;
        }
        let from = *i;
        if matches!(b.get(*i), Some(b'-' | b'+')) {
            *i += 1;
        }
        let (mut dot, mut exp) = (false, false);
        while let Some(c) = b.get(*i) {
            match c {
                b'0'..=b'9' => {}
                b'.' if !dot && !exp => dot = true,
                b'e' | b'E' if !exp && *i > from => {
                    exp = true;
                    if matches!(b.get(*i + 1), Some(b'-' | b'+')) {
                        *i += 1;
                    }
                }
                _ => break,
            }
            *i += 1;
        }
        std::str::from_utf8(&b[from..*i]).ok()?.parse().ok()
    };
    loop {
        while b.get(i).is_some_and(|c| c.is_ascii_whitespace() || *c == b',') {
            i += 1;
        }
        let Some(&c) = b.get(i) else { break };
        if c.is_ascii_alphabetic() {
            cmd = c;
            i += 1;
            if matches!(c, b'z' | b'Z') {
                pen.close();
                handle = None;
                continue;
            }
        }
        let rel = cmd.is_ascii_lowercase();
        let (ox, oy) = if rel { pen.at } else { (0.0, 0.0) };
        let need = match cmd.to_ascii_uppercase() {
            b'M' | b'L' | b'T' => 2,
            b'H' | b'V' => 1,
            b'C' => 6,
            b'S' | b'Q' => 4,
            b'A' => 7,
            _ => break,
        };
        let mut v = [0.0; 7];
        let mut ok = true;
        for x in v.iter_mut().take(need) {
            match num(&mut i) {
                Some(n) => *x = n,
                None => ok = false,
            }
        }
        if !ok {
            break;
        }
        let (x0, y0) = pen.at;
        let mirrored = handle.map_or((x0, y0), |h| (2.0 * x0 - h.0, 2.0 * y0 - h.1));
        let mut next = None;
        match cmd.to_ascii_uppercase() {
            b'M' => {
                pen.go(v[0] + ox, v[1] + oy);
                cmd = if rel { b'l' } else { b'L' };
            }
            b'L' => pen.line(v[0] + ox, v[1] + oy),
            b'H' => pen.line(v[0] + ox, y0),
            b'V' => pen.line(x0, v[0] + oy),
            b'C' => {
                pen.curve(v[0] + ox, v[1] + oy, v[2] + ox, v[3] + oy, v[4] + ox, v[5] + oy);
                next = Some((v[2] + ox, v[3] + oy));
            }
            b'S' => {
                pen.curve(mirrored.0, mirrored.1, v[0] + ox, v[1] + oy, v[2] + ox, v[3] + oy);
                next = Some((v[0] + ox, v[1] + oy));
            }
            b'Q' => {
                pen.quad(v[0] + ox, v[1] + oy, v[2] + ox, v[3] + oy);
                next = Some((v[0] + ox, v[1] + oy));
            }
            b'T' => {
                pen.quad(mirrored.0, mirrored.1, v[0] + ox, v[1] + oy);
                next = Some(mirrored);
            }
            _ => pen.svg_arc(v[0], v[1], v[2], v[3] != 0.0, v[4] != 0.0, v[5] + ox, v[6] + oy),
        }
        handle = next;
    }
    out
}

impl Pen<'_> {
    /// SVG's arc: from here to (`x`, `y`) on an ellipse turned by `turn` degrees.
    #[allow(clippy::too_many_arguments)]
    fn svg_arc(&mut self, rx: f64, ry: f64, turn: f64, large: bool, sweep: bool, x: f64, y: f64) {
        let (x0, y0) = self.at;
        let (mut rx, mut ry) = (rx.abs(), ry.abs());
        if rx < 1e-9 || ry < 1e-9 || (x0 - x).abs() + (y0 - y).abs() < 1e-9 {
            return self.line(x, y);
        }
        let (s, c) = turn.to_radians().sin_cos();
        let (dx, dy) = ((x0 - x) / 2.0, (y0 - y) / 2.0);
        let (px, py) = (c * dx + s * dy, -s * dx + c * dy);
        let l = (px / rx).powi(2) + (py / ry).powi(2);
        if l > 1.0 {
            rx *= l.sqrt();
            ry *= l.sqrt();
        }
        let n = (rx * ry).powi(2) - (rx * py).powi(2) - (ry * px).powi(2);
        let k = (n.max(0.0) / ((rx * py).powi(2) + (ry * px).powi(2))).sqrt() * if large == sweep { -1.0 } else { 1.0 };
        let (qx, qy) = (k * rx * py / ry, -k * ry * px / rx);
        let (cx, cy) = (c * qx - s * qy + (x0 + x) / 2.0, s * qx + c * qy + (y0 + y) / 2.0);
        let a = ((py - qy) / ry).atan2((px - qx) / rx);
        let mut t = ((-py - qy) / ry).atan2((-px - qx) / rx) - a;
        if sweep && t < 0.0 {
            t += std::f64::consts::TAU;
        } else if !sweep && t > 0.0 {
            t -= std::f64::consts::TAU;
        }
        let steps = (t.abs() / std::f64::consts::FRAC_PI_2).ceil().max(1.0);
        let step = t / steps;
        let k = 4.0 / 3.0 * (step / 4.0).tan();
        let at = |u: f64, v: f64| (cx + c * u * rx - s * v * ry, cy + s * u * rx + c * v * ry);
        let mut u = a;
        for _ in 0..steps as usize {
            let w = u + step;
            let (p, q, r) = (at(u.cos() - k * u.sin(), u.sin() + k * u.cos()), at(w.cos() + k * w.sin(), w.sin() - k * w.cos()), at(w.cos(), w.sin()));
            self.curve(p.0, p.1, q.0, q.1, r.0, r.1);
            u = w;
        }
    }
}

/// A path as a line of points.
pub fn points(c: &[Cmd]) -> Vec<(f32, f32)> {
    let mut out: Vec<(f32, f32)> = Vec::new();
    for c in c {
        match *c {
            Cmd::M(x, y) | Cmd::L(x, y) => out.push((x, y)),
            Cmd::C(a, b, c, d, x, y) => {
                let at = out.last().copied().unwrap_or((a, b));
                for i in 1..=16 {
                    let t = i as f32 / 16.0;
                    let u = 1.0 - t;
                    let on = |p0: f32, p1: f32, p2: f32, p3: f32| u * u * u * p0 + 3.0 * u * u * t * p1 + 3.0 * u * t * t * p2 + t * t * t * p3;
                    out.push((on(at.0, a, c, x), on(at.1, b, d, y)));
                }
            }
            Cmd::Z => {}
        }
    }
    out
}

/// The box around a path: left, top, right and bottom.
pub fn bounds(c: &[Cmd]) -> [f32; 4] {
    points(c).into_iter().fold([f32::MAX, f32::MAX, f32::MIN, f32::MIN], |b, (x, y)| [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_preset_is_worked_out() {
        let names: Vec<&str> = PRESETS.lines().filter_map(|l| l.split('|').next()).collect();
        assert_eq!(names.len(), 187);
        for n in names {
            let s = shape(&preset(n).unwrap(), &[], 200_000.0, 100_000.0, 1000.0);
            assert!(s.paths.iter().any(|p| p.cmds.len() > 1), "{n}");
            for c in s.paths.iter().flat_map(|p| &p.cmds) {
                if let Cmd::C(a, b, c, d, x, y) = c {
                    assert!([a, b, c, d, x, y].iter().all(|v| v.is_finite() && v.abs() < 2000.0), "{n}");
                }
            }
        }
    }

    #[test]
    fn presets_take_their_adjustments() {
        let round = preset("roundRect").unwrap();
        let s = shape(&round, &[("adj".into(), 50_000.0)], 200_000.0, 100_000.0, 1000.0);
        assert!(bounds(&s.paths[0].cmds).iter().zip([0.0, 0.0, 200.0, 100.0]).all(|(a, b)| (a - b).abs() < 1e-6));
        // Half the height is round: the first point is at its middle.
        assert_eq!(s.paths[0].cmds[0], Cmd::M(0.0, 50.0));
        assert_eq!(adjustments("roundRect"), ["adj"]);
        let e = shape(&preset("ellipse").unwrap(), &[], 200_000.0, 100_000.0, 1000.0);
        let b = bounds(&e.paths[0].cmds);
        assert!((b[2] - 200.0).abs() < 0.01 && b[1].abs() < 0.01, "{b:?}");
    }

    #[test]
    fn enhanced_geometry() {
        // A rounded box and a shape with equations, modifiers and mirroring.
        let e = Enhanced { view: [0.0, 0.0, 21600.0, 21600.0], path: "M 0 ?f0 L 21600 $0 (21600-?f1) 21600 Z N F M ?f0 0 L -10 5 N".into(), text: "0 ?f0 21600 21600".into(), equations: vec![("f0".into(), "21600/2-$0 *1".into()), ("f1".into(), "if(?f0 -99999,1,2*3)".into())], modifiers: vec![5400.0], ..Enhanced::default() };
        let s = enhanced(&e, 2160.0, 2160.0, 10.0);
        assert_eq!(s.paths.len(), 2);
        assert_eq!(s.paths[0].cmds[..2], [Cmd::M(0.0, 54.0), Cmd::L(216.0, 54.0)]);
        assert!(matches!(s.paths[0].cmds[2], Cmd::L(x, y) if (x - 215.94).abs() < 0.01 && y == 216.0));
        assert_eq!((s.paths[1].shade, s.paths[1].cmds.len()), (Shade::None, 2));
        assert_eq!(s.text, Some([0.0, 54.0, 216.0, 216.0]));
        let m = enhanced(&Enhanced { mirror: (true, false), ..e }, 2160.0, 2160.0, 10.0);
        assert_eq!(m.paths[0].cmds[0], Cmd::M(216.0, 54.0));
        let c = enhanced(&Enhanced { view: [0.0, 0.0, 100.0, 100.0], path: "U 50 50 50 50 0 360 Z N".into(), ..Enhanced::default() }, 100.0, 100.0, 1.0);
        assert_eq!(c.paths[0].cmds.len(), 6);
        // Parts with a size of their own, and an arc that goes on from the point.
        let g = enhanced(&Enhanced { sizes: vec![(10.0, 20.0)], path: "M 0 0 L 10 20 N M 0 ?f0 G ?f1 ?f0 180 180 N".into(), equations: vec![("f0".into(), "logheight/2".into()), ("f1".into(), "logwidth/2".into())], ..Enhanced::default() }, 100.0, 100.0, 1.0);
        assert_eq!(g.paths[0].cmds, [Cmd::M(0.0, 0.0), Cmd::L(100.0, 100.0)]);
        assert!(matches!(g.paths[1].cmds.last(), Some(Cmd::C(_, _, _, _, x, y)) if (x - 100.0).abs() < 0.01 && (y - 50.0).abs() < 0.01), "{g:?}");
    }

    #[test]
    fn svg_paths() {
        assert_eq!(svg("M1,2l3-1h2V9z"), [Cmd::M(1.0, 2.0), Cmd::L(4.0, 1.0), Cmd::L(6.0, 1.0), Cmd::L(6.0, 9.0), Cmd::Z]);
        assert_eq!(svg("m0 0c1 1 2 2 3 3s2 2 3 3").len(), 3);
        let a = svg("M0 0A5 5 0 0 1 10 0");
        assert!(a.iter().any(|c| matches!(c, Cmd::C(_, _, _, _, x, y) if (x - 5.0).abs() < 0.01 && (y + 5.0).abs() < 0.01)), "{a:?}");
    }
}
