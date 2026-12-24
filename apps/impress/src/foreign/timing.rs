//! What moves on a slide in a show, from one format to the other. Both write it as a tree of
//! times after SMIL, in words of their own: a tree is read into the words of .odp files
//! ([`Act`]) and written from there. On what a tree acts, it says by the objects of the
//! slide ([`Aim`]).

use std::collections::{HashMap, HashSet};

use lite_impress_core::foreign::{Act, Aim, Rgba, Timing};
use lite_impress_core::model::Element;
use lite_office::xml::{attrs, escape_attr, unescape, Xml};

/// The objects by the ids of the file; a group has all that is in it.
pub type Ids = HashMap<String, Vec<Aim>>;

// The effects by their numbers in .pptx files, from 1: what .odp files call them after
// `ooo-entrance-` and the like. A dot is a number without an effect.
const ENTRANCE: &str = "appear fly-in venetian-blinds box checkerboard circle fly-in-slow diamond dissolve-in fade-in flash-once peek-in plus random-bars spiral-in split stretchy diagonal-squares swivel wedge wheel wipe zoom random boomerang bounce colored-lettering movie-credits ease-in float turn-and-grow . . breaks pinwheel . rise-up falling-in thread unfold whip ascend center-revolve . fade-in-and-swivel . descend sling spin-in compress magnify curve-up fade-in-and-zoom glide expand flip . fold";
const EMPHASIS: &str = "fill-color font font-color font-size font-style grow-and-shrink line-color spin transparency bold-flash . . . blast bold-reveal color-over-by-word . reveal-underline color-blend color-over-by-letter complementary-color complementary-color-2 contrasting-color darken desaturate flash-bulb flicker grow-with-color . lighten style-emphasis teeter vertical-highlight wave blink shimmer";
const EXIT: &str = "disappear fly-out venetian-blinds box checkerboard circle crawl-out diamond dissolve fade-out flash-once peek-out plus random-bars spiral-out split collapse diagonal-squares swivel wedge wheel wipe zoom random boomerang bounce colored-lettering movie-credits ease-out float turn-and-grow . . breaks pinwheel . sink-down swish thread unfold whip descend center-revolve . fade-out-and-swivel . ascend sling spin-out stretchy magnify curve-down fade-out-and-zoom glide contract flip . fold";
const MOTIONPATH: &str = "circle right-triangle diamond hexagon 5-point-star crescent-moon square trapezoid heart octagon 6-point-star oval equal-triangle parallelogram pentagon 4-point-star 8-point-star teardrop pointy-star curved-square curved-x vertical-figure-8 curvy-star loop-de-loop buzz-saw horizontal-figure-8 peanut figure-8-four neutron swoosh bean clover inverted-triangle inverted-square left turn-down-right arc-down zigzag s-curve-2 sine-wave bounce-left down turn-up arc-up heartbeat spiral-right wave curvy-left diagonal-down-right turn-down arc-left funnel spring bounce-right spiral-left diagonal-up-right turn-up-right arc-right s-curve-1 decaying-wave curvy-right stairs-down right up";
/// The ways an effect can go, by their numbers.
static WAYS: [(u32, &str); 20] = [
    (1, "from-top"),
    (2, "from-right"),
    (3, "from-top-right"),
    (4, "from-bottom"),
    (5, "horizontal"),
    (6, "from-bottom-right"),
    (8, "from-left"),
    (9, "from-top-left"),
    (10, "vertical"),
    (12, "from-bottom-left"),
    (16, "in"),
    (21, "vertical-in"),
    (26, "horizontal-in"),
    (32, "out"),
    (36, "out-from-screen-center"),
    (37, "vertical-out"),
    (42, "horizontal-out"),
    (272, "in-slightly"),
    (288, "out-slightly"),
    (528, "in-from-screen-center"),
];

/// Those of single effects.
static OWN_WAYS: [(u32, u32, &str); 7] = [(5, 5, "downward"), (5, 10, "across"), (17, 10, "across"), (18, 3, "right-to-top"), (18, 6, "right-to-bottom"), (18, 9, "left-to-top"), (18, 12, "left-to-bottom")];

/// The class of an effect: in a .pptx, in an .odp, and in the names of its effects.
static CLASSES: [(&str, &str, &str); 6] = [("entr", "entrance", ENTRANCE), ("emph", "emphasis", EMPHASIS), ("exit", "exit", EXIT), ("path", "motion-path", MOTIONPATH), ("mediacall", "media-call", "start toggle-pause stop"), ("verb", "ole-action", "")];

/// Which attribute of an object changes.
static NAMES: [(&str, &str); 21] = [
    ("ppt_x", "x"),
    ("ppt_y", "y"),
    ("ppt_w", "width"),
    ("ppt_h", "height"),
    ("ppt_c", "dim"),
    ("style.rotation", "rotate"),
    ("r", "rotate"),
    ("ppt_r", "rotate"),
    ("xshear", "skewX"),
    ("fillcolor", "fill-color"),
    ("fill.type", "fill"),
    ("stroke.color", "stroke-color"),
    ("stroke.on", "stroke"),
    ("style.color", "color"),
    ("style.fontWeight", "font-weight"),
    ("style.textDecorationUnderline", "text-underline"),
    ("style.fontFamily", "font-family"),
    ("style.fontSize", "font-size"),
    ("style.fontStyle", "font-style"),
    ("style.visibility", "visibility"),
    ("style.opacity", "opacity"),
];

/// The ways a thing is covered or uncovered: the filter of a .pptx; the type, the subtype
/// and whether it runs forward in an .odp.
static FILTERS: [(&str, &str, &str, bool); 39] = [
    ("fade", "fade", "crossfade", true),
    ("wipe(up)", "barWipe", "topToBottom", true),
    ("wipe(right)", "barWipe", "leftToRight", false),
    ("wipe(left)", "barWipe", "leftToRight", true),
    ("wipe(down)", "barWipe", "topToBottom", false),
    ("wheel(1)", "pinWheelWipe", "oneBlade", true),
    ("wheel(2)", "pinWheelWipe", "twoBladeVertical", true),
    ("wheel(3)", "pinWheelWipe", "threeBlade", true),
    ("wheel(4)", "pinWheelWipe", "fourBlade", true),
    ("wheel(8)", "pinWheelWipe", "eightBlade", true),
    ("strips(downLeft)", "waterfallWipe", "horizontalRight", true),
    ("strips(upLeft)", "waterfallWipe", "horizontalLeft", false),
    ("strips(downRight)", "waterfallWipe", "horizontalLeft", true),
    ("strips(upRight)", "waterfallWipe", "horizontalRight", false),
    ("barn(outVertical)", "barnDoorWipe", "vertical", true),
    ("barn(inVertical)", "barnDoorWipe", "vertical", false),
    ("barn(outHorizontal)", "barnDoorWipe", "horizontal", true),
    ("barn(inHorizontal)", "barnDoorWipe", "horizontal", false),
    ("randombar(vertical)", "randomBarWipe", "vertical", true),
    ("randombar(horizontal)", "randomBarWipe", "horizontal", true),
    ("checkerboard(down)", "checkerBoardWipe", "down", true),
    ("checkerboard(across)", "checkerBoardWipe", "across", true),
    ("plus(in)", "fourBoxWipe", "cornersIn", true),
    ("plus(out)", "fourBoxWipe", "cornersIn", false),
    ("diamond(out)", "irisWipe", "diamond", true),
    ("diamond(in)", "irisWipe", "diamond", false),
    ("circle(out)", "ellipseWipe", "horizontal", true),
    ("circle(in)", "ellipseWipe", "horizontal", false),
    ("box(out)", "irisWipe", "rectangle", true),
    ("box(in)", "irisWipe", "rectangle", false),
    ("wedge", "fanWipe", "centerTop", true),
    ("blinds(vertical)", "blindsWipe", "vertical", true),
    ("blinds(horizontal)", "blindsWipe", "horizontal", true),
    ("slide(fromTop)", "slideWipe", "fromTop", true),
    ("slide(fromRight)", "slideWipe", "fromRight", true),
    ("slide(fromLeft)", "slideWipe", "fromLeft", true),
    ("slide(fromBottom)", "slideWipe", "fromBottom", true),
    ("dissolve", "dissolve", "default", true),
    ("image", "dissolve", "default", true),
];

static EVENTS: [(&str, &str); 10] = [
    ("onClick", "click"),
    ("onDblClick", "doubleclick"),
    ("onMouseOver", "mouseover"),
    ("onMouseOut", "mouseout"),
    ("onNext", "next"),
    ("onPrev", "previous"),
    ("onBegin", "begin"),
    ("onEnd", "end"),
    ("begin", "begin"),
    ("end", "end"),
];

static NODES: [(&str, &str); 6] = [("tmRoot", "timing-root"), ("mainSeq", "main-sequence"), ("interactiveSeq", "interactive-sequence"), ("clickEffect", "on-click"), ("withEffect", "with-previous"), ("afterEffect", "after-previous")];

const NODE: &str = "presentation:node-type";
const CLASS: &str = "presentation:preset-class";
const PRESET: &str = "presentation:preset-id";
const WAY: &str = "presentation:preset-sub-type";
const ATTRIBUTE: &str = "smil:attributeName";
const BEGIN: &str = "smil:begin";
/// Stands in the begin of an act for the object it waits for.
const IT: char = '@';

fn first<'a>(list: &[(&'a str, &'a str)], a: &str) -> Option<&'a str> {
    list.iter().find(|p| p.0 == a).map(|p| p.1)
}

fn second<'a>(list: &[(&'a str, &'a str)], b: &str) -> Option<&'a str> {
    list.iter().find(|p| p.1 == b).map(|p| p.0)
}

/// A number without needless digits.
fn n(v: f64) -> String {
    let v = (v * 1e5).round() / 1e5;
    if v == 0.0 { "0".into() } else { v.to_string() }
}

fn percent(s: &str) -> Option<f64> {
    match s.strip_suffix('%') {
        Some(p) => p.trim().parse::<f64>().ok().map(|v| v / 100.0),
        None => s.trim().parse::<f64>().ok().map(|v| v / 100_000.0),
    }
}

/// A time of an .odp in seconds.
fn secs(s: &str) -> Option<f64> {
    let s = s.trim();
    if s.contains(':') {
        return s.split(':').try_fold(0.0, |a, p| p.trim().parse::<f64>().ok().map(|v| a * 60.0 + v));
    }
    for (unit, k) in [("ms", 0.001), ("min", 60.0), ("h", 3600.0), ("s", 1.0), ("", 1.0)] {
        if let Some(v) = s.strip_suffix(unit).and_then(|v| v.trim().parse::<f64>().ok()) {
            return Some(v * k);
        }
    }
    None
}

/// A time of a .pptx, in thousandths of a second, as an .odp says it.
fn time(s: &str) -> String {
    s.parse::<f64>().map_or_else(|_| s.to_string(), |v| format!("{}s", n(v / 1000.0)))
}

fn millis(s: &str) -> String {
    secs(s).map_or_else(|| "indefinite".into(), |v| (v * 1000.0).round().max(0.0).to_string())
}

/// `#ppt_x+#ppt_w/2` is `x+width/2` in an .odp.
fn measures(s: &str) -> String {
    let mut s = s.to_string();
    for (a, b) in &NAMES[..4] {
        s = s.replace(&format!("#{a}"), b).replace(a, b);
    }
    s
}

fn unmeasures(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find(|c: char| c.is_ascii_alphabetic()) {
        let end = rest[i..].find(|c: char| !c.is_ascii_alphanumeric() && c != '_').map_or(rest.len(), |e| i + e);
        out.push_str(&rest[..i]);
        match second(&NAMES[..4], &rest[i..end]) {
            Some(a) => out.push_str(&format!("#{a}")),
            None => out.push_str(&rest[i..end]),
        }
        rest = &rest[end..];
    }
    out + rest
}

fn color(c: Rgba) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

fn yes(v: &str) -> bool {
    matches!(v, "1" | "true" | "on" | "solid")
}

/// A value of an attribute, called as an .odp does.
fn value(name: &str, v: &str) -> String {
    match name {
        "x" | "y" | "width" | "height" => measures(v),
        "font-size" => v.parse::<f64>().map_or_else(|_| v.into(), |v| format!("{}%", n(v * 100.0))),
        "text-underline" | "stroke" | "fill" => if yes(v) { "solid" } else { "none" }.into(),
        _ if name.contains("color") || name == "dim" => {
            let list: Option<Vec<u8>> = v.strip_prefix("rgb(").and_then(|v| v.strip_suffix(')')).and_then(|v| v.split(',').map(|v| v.trim().parse().ok()).collect());
            list.filter(|l| l.len() == 3).map_or_else(|| v.into(), |l| color([l[0], l[1], l[2], 255]))
        }
        _ => v.into(),
    }
}

/// And back.
fn unvalue(name: &str, v: &str) -> String {
    match name {
        "x" | "y" | "width" | "height" => unmeasures(v),
        "font-size" => v.strip_suffix('%').and_then(|v| v.trim().parse::<f64>().ok()).map_or_else(|| v.into(), |v| n(v / 100.0)),
        "text-underline" | "stroke" => if v == "none" { "false" } else { "true" }.into(),
        _ => v.into(),
    }
}

/// The name of an effect, by its class and number.
fn preset(class: &str, id: usize) -> Option<String> {
    let c = CLASSES.iter().find(|c| c.0 == class)?;
    let name = c.2.split(' ').nth(id.checked_sub(1)?).filter(|n| !matches!(*n, "." | ""))?;
    Some(format!("ooo-{}-{name}", match class { "path" => "motionpath", "mediacall" => "media", _ => c.1 }))
}

/// The class and the number of an effect of an .odp; one without a number has 0.
fn number(class: &str, id: &str) -> Option<(&'static str, usize)> {
    let c = CLASSES.iter().find(|c| c.1 == class)?;
    let name = id.strip_prefix("ooo-").and_then(|i| i.split_once('-')).map_or("", |p| p.1);
    Some((c.0, c.2.split(' ').position(|n| n == name && n != ".").map_or(0, |i| i + 1)))
}

/// Which way an effect goes, by its number.
fn way(class: &str, id: usize, sub: u32) -> Option<String> {
    let named = matches!(class, "entr" | "exit") && id != 21;
    let own = OWN_WAYS.iter().find(|w| w.0 as usize == id && w.1 == sub).map(|w| w.2);
    let name = own.or_else(|| WAYS.iter().find(|w| w.0 == sub).map(|w| w.1)).filter(|_| named);
    name.map(String::from).or_else(|| (sub > 0).then(|| sub.to_string()))
}

fn unway(id: usize, name: &str) -> u32 {
    let own = OWN_WAYS.iter().find(|w| w.0 as usize == id && w.2 == name).map(|w| w.1);
    own.or_else(|| WAYS.iter().find(|w| w.1 == name).map(|w| w.0)).or_else(|| name.parse().ok()).unwrap_or(0)
}

fn is_group(name: &str) -> bool {
    matches!(name, "par" | "seq" | "iterate" | "excl")
}

/* ── .pptx ─────────────────────────────────────────────────────── */

struct Pptx<'a, 'x> {
    x: &'a Xml<'x>,
    ids: &'a Ids,
    /// The color inside an element, and the part behind the id of a sound.
    color: &'a dyn Fn(usize) -> Option<Rgba>,
    sound: &'a dyn Fn(&str) -> Option<String>,
    lost: bool,
}

/// What moves on a slide of a .pptx.
pub fn read_pptx(x: &Xml, ids: &Ids, color: &dyn Fn(usize) -> Option<Rgba>, sound: &dyn Fn(&str) -> Option<String>, opening: &mut Option<String>) -> Option<Timing> {
    let list = x.named("p:timing").find_map(|t| x.child(t, "p:tnLst"))?;
    let root = x.child(list, "p:par")?;
    let mut r = Pptx { x, ids, color, sound, lost: false };
    let mut root = r.node(root, "", &[])?;
    // A sound that begins with the slide goes with how the slide comes in.
    if let Some(i) = root.kids.iter().position(|k| k.name == "audio").filter(|_| opening.is_none()) {
        *opening = root.kids.remove(i).get("xlink:href").map(String::from);
    }
    if root.kids.iter().any(|k| is_group(&k.name)) {
        return Some(Timing { root, lost: r.lost });
    }
    (r.lost || !root.kids.is_empty()).then(|| Timing { root: Act::default(), lost: true })
}

impl Pptx<'_, '_> {
    fn attr(&self, e: usize, name: &str) -> Option<String> {
        self.x.attr(e, name).map(|v| v.into_owned())
    }

    /// `up`: what the act above is in the sequence; `waits`: the object whose click a row of
    /// steps waits for.
    fn node(&mut self, e: usize, up: &str, waits: &[Aim]) -> Option<Act> {
        let x = self.x;
        match x.name(e) {
            "p:par" | "p:seq" | "p:excl" => {
                let c = x.child(e, "p:cTn")?;
                let mut a = Act { name: if x.name(e) == "p:seq" { "seq" } else { "par" }.into(), ..Act::default() };
                self.common(c, &mut a, up);
                let kind = a.get(NODE).unwrap_or_default().to_string();
                if up == "interactive-sequence" && !waits.is_empty() {
                    a.set(BEGIN, format!("{IT}.click"));
                    a.from = waits.to_vec();
                }
                let trigger = if kind == "interactive-sequence" { a.unset(BEGIN); std::mem::take(&mut a.from) } else { Vec::new() };
                // Nothing to click on: it never comes.
                if kind == "interactive-sequence" && trigger.is_empty() {
                    return None;
                }
                if matches!(&*kind, "timing-root" | "main-sequence") {
                    ["smil:dur", "smil:restart", "smil:fill", BEGIN].iter().for_each(|k| a.unset(k));
                }
                for l in x.children(c).filter(|l| matches!(x.name(*l), "p:childTnLst" | "p:subTnLst")).collect::<Vec<_>>() {
                    let after = x.name(l) == "p:subTnLst";
                    for k in x.children(l).collect::<Vec<_>>() {
                        if after && x.name(k) != "p:audio" {
                            // What becomes of a thing once the next one comes.
                            self.lost = true;
                            continue;
                        }
                        a.kids.extend(self.node(k, if kind.is_empty() { "in" } else { &kind }, &trigger));
                    }
                }
                self.letters(c, &mut a);
                Some(a)
            }
            "p:audio" | "p:video" => {
                let m = x.child(e, "p:cMediaNode")?;
                let t = x.child(m, "p:tgtEl")?;
                let Some(s) = x.child(t, "p:sndTgt") else {
                    // The player of a film on the slide: the film goes over by itself.
                    self.lost |= self.attr(m, "mute").is_some_and(|v| yes(&v)) || x.child(m, "p:cTn").is_some_and(|c| x.attr(c, "repeatCount").is_some());
                    return None;
                };
                let from = self.attr(s, "r:embed").and_then(|id| (self.sound)(&id));
                self.lost |= from.is_none();
                Some(Act { name: "audio".into(), attrs: vec![("xlink:href".into(), from?)], ..Act::default() })
            }
            name => {
                let b = x.child(e, "p:cBhvr")?;
                let mut a = Act { name: "animate".into(), ..Act::default() };
                self.common(x.child(b, "p:cTn")?, &mut a, "in");
                self.target(x.child(b, "p:tgtEl")?, &mut a);
                let called = x.child(b, "p:attrNameLst").and_then(|l| x.child(l, "p:attrName")).map(|l| super::letters(x, l));
                if let Some(v) = self.attr(b, "additive") {
                    a.set("smil:additive", match &*v { "repl" => "replace", "mult" => "multiply", v => v });
                }
                if self.attr(b, "accumulate").is_some_and(|v| v == "always") {
                    a.set("smil:accumulate", "sum");
                }
                self.behavior(name, e, called.as_deref().unwrap_or_default().trim(), &mut a).then_some(a)
            }
        }
    }

    /// The part of a behavior that is its own.
    fn behavior(&mut self, name: &str, e: usize, called: &str, a: &mut Act) -> bool {
        let x = self.x;
        // Told by the type of the fill as well.
        if called == "fill.on" {
            return false;
        }
        let known = NAMES.iter().find(|p| p.0.eq_ignore_ascii_case(called)).map(|p| p.1);
        match name {
            "p:set" | "p:anim" => {
                let Some(k) = known else {
                    self.lost = true;
                    return false;
                };
                a.set(ATTRIBUTE, k);
                if name == "p:set" {
                    a.name = "set".into();
                    let Some(v) = x.child(e, "p:to").and_then(|t| self.value(t)) else { return false };
                    a.set("smil:to", value(k, &v));
                    return true;
                }
                if self.attr(e, "calcmode").is_some_and(|m| m == "discrete") {
                    a.set("smil:calcMode", "discrete");
                }
                for (s, t) in [("from", "smil:from"), ("to", "smil:to"), ("by", "smil:by")] {
                    if let Some(v) = self.attr(e, s) {
                        a.set(t, value(k, &v));
                    }
                }
                let list: Vec<usize> = x.child(e, "p:tavLst").map(|l| x.children(l).collect()).unwrap_or_default();
                let all: Vec<(f64, String)> = list.iter().enumerate().filter_map(|(i, t)| {
                    let at = self.attr(*t, "tm").and_then(|v| percent(&v)).unwrap_or(i as f64 / (list.len().max(2) - 1) as f64);
                    Some((at, value(k, &self.value(x.child(*t, "p:val")?)?)))
                }).collect();
                if !all.is_empty() {
                    a.set("smil:values", all.iter().map(|v| v.1.as_str()).collect::<Vec<_>>().join(";"));
                    a.set("smil:keyTimes", all.iter().map(|v| n(v.0)).collect::<Vec<_>>().join(";"));
                }
                if let Some(f) = list.iter().find_map(|t| self.attr(*t, "fmla")).filter(|f| !f.is_empty()) {
                    a.set("anim:formula", measures(&f));
                }
                true
            }
            "p:animEffect" => {
                a.name = "transitionFilter".into();
                let list = self.attr(e, "filter").unwrap_or_default();
                let f = list.split(';').find_map(|f| FILTERS.iter().find(|k| k.0 == f.trim()));
                self.lost |= f.is_none();
                let f = f.unwrap_or(&FILTERS[0]);
                a.set("smil:type", f.1);
                a.set("smil:subtype", f.2);
                if self.attr(e, "transition").is_some_and(|t| t == "out") {
                    a.set("smil:mode", "out");
                }
                if !f.3 {
                    a.set("smil:direction", "reverse");
                }
                true
            }
            "p:animScale" => {
                a.name = "animateTransform".into();
                for (s, t) in [("p:by", "smil:by"), ("p:from", "smil:from"), ("p:to", "smil:to")] {
                    let Some(c) = x.child(e, s) else { continue };
                    let k = |n: &str| self.attr(c, n).and_then(|v| percent(&v)).unwrap_or(1.0);
                    a.set(t, format!("{},{}", n(k("x")), n(k("y"))));
                }
                a.set(ATTRIBUTE, "transform");
                a.set("svg:type", "scale");
                true
            }
            "p:animRot" => {
                a.name = "animateTransform".into();
                for (s, t) in [("by", "smil:by"), ("from", "smil:from"), ("to", "smil:to")] {
                    if let Some(v) = self.attr(e, s).and_then(|v| v.parse::<f64>().ok()) {
                        a.set(t, n(v / 60_000.0));
                    }
                }
                a.set(ATTRIBUTE, "transform");
                a.set("svg:type", "rotate");
                true
            }
            "p:animClr" => {
                a.name = "animateColor".into();
                a.set(ATTRIBUTE, known.unwrap_or("fill-color"));
                for (s, t) in [("p:by", "smil:by"), ("p:from", "smil:from"), ("p:to", "smil:to")] {
                    let Some(c) = x.child(e, s) else { continue };
                    let part = |c: usize, n: &str| self.attr(c, n).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
                    let v = if let Some(c) = x.child(c, "p:hsl") {
                        Some(format!("hsl({},{}%,{}%)", n(part(c, "h") / 60_000.0), n(part(c, "s") / 1000.0), n(part(c, "l") / 1000.0)))
                    } else if let Some(c) = x.child(c, "p:rgb") {
                        Some(color(["r", "g", "b", ""].map(|k| (part(c, k) * 255.0 / 100_000.0).round().clamp(0.0, 255.0) as u8)))
                    } else {
                        (self.color)(c).map(color)
                    };
                    match v {
                        Some(v) => a.set(t, v),
                        None => self.lost = true,
                    }
                }
                let round = self.attr(e, "clrSpc").is_some_and(|c| c == "hsl");
                a.set("anim:color-interpolation", if round { "hsl" } else { "rgb" });
                a.set("anim:color-interpolation-direction", if self.attr(e, "dir").is_some_and(|d| d == "ccw") { "counter-clockwise" } else { "clockwise" });
                true
            }
            "p:animMotion" => {
                a.name = "animateMotion".into();
                let by = x.child(e, "p:by").map(|b| ["x", "y"].map(|k| self.attr(b, k).and_then(|v| percent(&v)).unwrap_or(0.0)));
                let path = self.attr(e, "path").map(|p| p.trim().trim_end_matches(['E', 'e']).trim().to_string()).filter(|p| !p.is_empty());
                let Some(path) = path.or_else(|| by.map(|b| format!("M 0 0 L {} {}", n(b[0]), n(b[1])))) else { return false };
                a.set("svg:path", path);
                true
            }
            "p:cmd" => {
                a.name = "command".into();
                let cmd = self.attr(e, "cmd").unwrap_or_default();
                let verb = self.attr(e, "type").is_some_and(|t| t == "verb");
                let says = match &*cmd {
                    _ if verb => "verb",
                    "togglePause" => "toggle-pause",
                    "stop" => "stop",
                    c if c.starts_with("play") => "play",
                    _ => {
                        self.lost = true;
                        return false;
                    }
                };
                self.lost |= cmd.strip_prefix("playFrom(").and_then(|c| c.trim_end_matches(')').parse::<f64>().ok()).is_some_and(|t| t > 0.0);
                a.set("anim:command", says);
                true
            }
            _ => {
                self.lost = true;
                false
            }
        }
    }

    /// The value inside an element.
    fn value(&self, e: usize) -> Option<String> {
        let x = self.x;
        let v = x.children(e).next()?;
        if x.name(v) == "p:clrVal" {
            return (self.color)(v).map(color);
        }
        self.attr(v, "val")
    }

    fn common(&mut self, c: usize, a: &mut Act, up: &str) {
        let x = self.x;
        for (k, to) in [("dur", "smil:dur"), ("repeatDur", "smil:repeatDur")] {
            if let Some(v) = self.attr(c, k) {
                a.set(to, time(&v));
            }
        }
        for (k, to) in [("fill", "smil:fill"), ("restart", "smil:restart")] {
            if let Some(v) = self.attr(c, k) {
                a.set(to, v);
            }
        }
        if let Some(v) = self.attr(c, "repeatCount") {
            a.set("smil:repeatCount", v.parse::<f64>().map_or(v, |v| n(v / 1000.0)));
        }
        for (k, to) in [("accel", "smil:accelerate"), ("decel", "smil:decelerate")] {
            if let Some(v) = self.attr(c, k).and_then(|v| percent(&v)).filter(|v| *v > 0.0) {
                a.set(to, n(v));
            }
        }
        if self.attr(c, "autoRev").is_some_and(|v| yes(&v)) {
            a.set("smil:autoReverse", "true");
        }
        if let Some(v) = self.attr(c, "nodeType").and_then(|v| first(&NODES, &v)) {
            a.set(NODE, v);
        }
        if let Some((class, odp)) = self.attr(c, "presetClass").and_then(|v| Some((v.clone(), CLASSES.iter().find(|c| c.0 == v)?.1))) {
            a.set(CLASS, odp);
            let id = self.attr(c, "presetID").and_then(|v| v.parse().ok()).unwrap_or(0);
            if let Some(name) = preset(&class, id) {
                a.set(PRESET, name);
            }
            if let Some(w) = self.attr(c, "presetSubtype").and_then(|v| way(&class, id, v.parse().ok()?)) {
                a.set(WAY, w);
            }
        }
        // When it starts and ends. A row that starts by itself says so by the one above.
        for (l, to) in [("p:stCondLst", BEGIN), ("p:endCondLst", "smil:end")] {
            let conds: Vec<usize> = x.child(c, l).map(|l| x.children(l).collect()).unwrap_or_default();
            let mut says: Option<String> = None;
            for d in conds {
                let delay = self.attr(d, "delay").unwrap_or_else(|| "0".into());
                let event = self.attr(d, "evt");
                if x.child(d, "p:tn").is_some() {
                    if to == BEGIN {
                        self.lost |= event.as_deref().is_some_and(|e| e.ends_with("nd"));
                        says = Some(time(if delay == "indefinite" { "0" } else { &delay }));
                    }
                    continue;
                }
                let Some(event) = event else {
                    says = says.or(Some(if delay != "indefinite" { time(&delay) } else if up == "main-sequence" { "next".into() } else { delay }));
                    continue;
                };
                let Some(event) = first(&EVENTS, &event) else { continue };
                let on = x.child(d, "p:tgtEl").and_then(|t| x.child(t, "p:spTgt")).and_then(|t| self.ids.get(&*x.attr(t, "spid")?));
                let late = if matches!(&*delay, "0" | "indefinite") { String::new() } else { format!("+{}", time(&delay)) };
                match on {
                    Some(on) if to == BEGIN => {
                        a.from = on.clone();
                        says = Some(format!("{IT}.{event}{late}"));
                    }
                    Some(_) => self.lost = true,
                    None => says = Some(format!("{event}{late}")),
                }
            }
            if let Some(s) = says {
                a.set(to, s);
            }
        }
    }

    fn target(&mut self, t: usize, a: &mut Act) {
        let x = self.x;
        let Some(s) = x.child(t, "p:spTgt") else { return };
        let Some(all) = x.attr(s, "spid").and_then(|i| self.ids.get(&*i)) else { return };
        a.on = all.clone();
        let Some(k) = x.children(s).next() else { return };
        match x.name(k) {
            "p:bg" => a.set("anim:sub-item", "background"),
            "p:txEl" => match x.child(k, "p:pRg") {
                Some(r) => {
                    let at = |n: &str| self.attr(r, n).and_then(|v| v.parse::<usize>().ok());
                    let from = at("st").unwrap_or(0);
                    let to = at("end").unwrap_or(from).clamp(from, from + 999);
                    a.on = (from..=to).flat_map(|p| all.iter().map(move |t| Aim { para: Some(p), ..*t })).collect();
                }
                None => self.lost = true,
            },
            // A part of a chart or a diagram: the whole of it.
            _ => self.lost = true,
        }
    }

    /// Letter by letter, word by word.
    fn letters(&mut self, c: usize, a: &mut Act) {
        let x = self.x;
        let Some(i) = x.child(c, "p:iterate") else { return };
        let long = a.kids.iter().filter_map(|k| secs(k.get("smil:dur")?)).fold(0.0, f64::max);
        let by = x.child(i, "p:tmAbs").and_then(|t| self.attr(t, "val")?.parse::<f64>().ok()).map(|v| v / 1000.0);
        let by = by.or_else(|| x.child(i, "p:tmPct").and_then(|t| percent(&self.attr(t, "val")?)).map(|v| v * long)).unwrap_or(0.0);
        let kind = match self.attr(i, "type").as_deref() {
            Some("lt") => "by-letter",
            Some("wd") => "by-word",
            _ => return,
        };
        let Some(on) = a.kids.iter().map(|k| k.on.clone()).find(|o| !o.is_empty()) else { return };
        if by <= 0.0 || a.kids.iter().any(|k| !k.on.is_empty() && k.on != on) {
            return;
        }
        a.name = "iterate".into();
        a.on = on;
        a.kids.iter_mut().for_each(|k| k.on.clear());
        a.set("anim:iterate-type", kind);
        a.set("anim:iterate-interval", format!("{}s", n(by)));
    }
}

/* ── .odp ──────────────────────────────────────────────────────── */

/// What moves on a page of an .odp.
pub fn read_odp(x: &Xml, page: usize, ids: &Ids) -> Option<Timing> {
    let root = x.children(page).find(|e| x.name(*e) == "anim:par" && x.attr(*e, NODE).is_some_and(|n| n == "timing-root"))?;
    let mut lost = false;
    let root = odp_node(x, root, ids, &mut lost)?;
    let any = root.kids.iter().any(|k| k.name == "seq");
    any.then_some(Timing { root, lost })
}

fn odp_node(x: &Xml, e: usize, ids: &Ids, lost: &mut bool) -> Option<Act> {
    let Some(name) = x.name(e).strip_prefix("anim:").filter(|_| x.attr(e, "presentation:master-element").is_none()) else {
        *lost = true;
        return None;
    };
    let mut a = Act { name: name.into(), ..Act::default() };
    for (k, v, _) in attrs(x.tag(e)) {
        let v = unescape(v);
        match k {
            "smil:targetElement" | "anim:targetElement" => a.on = ids.get(&*v).cloned().unwrap_or_default(),
            // What the steps wait for by an id of the tree itself is not in use there.
            "xml:id" | "anim:id" => {}
            BEGIN => {
                // One event is enough: programs write one.
                let one = v.split(';').next().unwrap_or_default().trim();
                match one.split_once('.').filter(|p| !p.0.is_empty() && p.0.parse::<f64>().is_err()) {
                    // The change to the page itself is not a step on it.
                    Some((id, event)) => {
                        a.from = ids.get(id)?.clone();
                        a.set(BEGIN, format!("{IT}.{event}"));
                    }
                    None => a.set(BEGIN, one),
                }
            }
            k => a.attrs.push((k.into(), v.into_owned())),
        }
    }
    a.kids = x.children(e).filter(|k| x.name(*k) != "anim:param").filter_map(|k| odp_node(x, k, ids, lost)).collect();
    Some(a)
}

/* ── where things are ──────────────────────────────────────────── */

/// The same with every object where `to` says it is now. An effect on something that is
/// more than one thing by now is there for each.
pub fn placed(a: &Act, to: &dyn Fn(&Aim) -> Vec<Aim>) -> Option<Act> {
    let mut a = moved(a, to)?;
    a.kids = std::mem::take(&mut a.kids).into_iter().flat_map(each).collect();
    pruned(a, false)
}

fn moved(a: &Act, to: &dyn Fn(&Aim) -> Vec<Aim>) -> Option<Act> {
    let all = |l: &[Aim]| { let mut seen = HashSet::new(); l.iter().flat_map(to).filter(|t| seen.insert(*t)).collect::<Vec<_>>() };
    let out = Act { on: all(&a.on), from: all(&a.from).into_iter().take(1).collect(), kids: a.kids.iter().filter_map(|k| moved(k, to)).collect(), ..a.clone() };
    // What waits for something that is gone never comes.
    (a.from.is_empty() || !out.from.is_empty()).then_some(out)
}

fn most(a: &Act) -> usize {
    a.kids.iter().map(most).fold(a.on.len(), usize::max)
}

fn nth(a: &Act, i: usize) -> Act {
    Act { on: a.on.get(i).or(a.on.last()).copied().into_iter().collect(), kids: a.kids.iter().map(|k| nth(k, i)).collect(), ..a.clone() }
}

fn each(a: Act) -> Vec<Act> {
    if a.get(CLASS).is_none() && is_group(&a.name) && a.name != "iterate" {
        let kids = a.kids.iter().cloned().flat_map(each).collect();
        return vec![Act { kids, ..a }];
    }
    if a.name == "audio" {
        return vec![a];
    }
    (0..most(&a)).map(|i| {
        let mut one = nth(&a, i);
        if i > 0 && one.get(NODE).is_some() {
            one.set(NODE, "with-previous");
        }
        // Its sound plays once.
        one.kids.retain(|k| i == 0 || k.name != "audio");
        one
    }).collect()
}

/// Without what has nothing in it; `None` when nothing is left.
fn pruned(mut a: Act, held: bool) -> Option<Act> {
    let held = held || a.name == "iterate";
    a.kids = a.kids.into_iter().filter_map(|k| pruned(k, held)).collect();
    let full = if is_group(&a.name) { a.kids.iter().any(|k| k.name != "audio") } else { held || a.name == "audio" || !a.on.is_empty() };
    full.then_some(a)
}

/// The objects of a step, those of a group one by one.
pub fn step(hits: &[Aim], all: &[Element], out: &mut Vec<(usize, Option<usize>)>) {
    for h in hits {
        let inside = all.iter().filter_map(|e| e.more.as_deref()).filter(|m| h.group && m.unit == h.what).map(|m| (m.src, None));
        let one = (!h.group).then_some((h.what, h.para));
        for hit in inside.chain(one) {
            if !out.contains(&hit) {
                out.push(hit);
            }
        }
    }
}

/// Every object a tree acts on or waits for.
pub fn aims(a: &Act, out: &mut Vec<Aim>) {
    out.extend(a.on.iter().chain(&a.from));
    a.kids.iter().for_each(|k| aims(k, out));
}

/* ── writing ───────────────────────────────────────────────────── */

/// The tree as an .odp has it. `id`: what an object is called; `sound`: where a sound is.
pub fn odp(a: &Act, id: &dyn Fn(&Aim) -> Option<String>, sound: &mut dyn FnMut(&str) -> Option<String>) -> String {
    let mut tag = format!("<anim:{}", a.name);
    for (k, v) in &a.attrs {
        let v = match k.as_str() {
            BEGIN if v.contains(IT) => match a.from.first().and_then(id) {
                Some(id) => v.replace(IT, &id),
                None => return String::new(),
            },
            "xlink:href" => match sound(v) {
                Some(v) => v,
                None => return String::new(),
            },
            _ => v.clone(),
        };
        tag.push_str(&format!(" {k}=\"{}\"", escape_attr(&v)));
    }
    if let Some(t) = a.on.first() {
        let Some(id) = id(t) else { return String::new() };
        tag.push_str(&format!(" smil:targetElement=\"{}\"", escape_attr(&id)));
    }
    let kids: String = a.kids.iter().map(|k| odp(k, id, sound)).collect();
    // Nothing is left of it: no click waits for nothing.
    if kids.is_empty() && !a.kids.is_empty() && is_group(&a.name) {
        return kids;
    }
    if kids.is_empty() { tag + "/>" } else { format!("{tag}>{kids}</anim:{}>", a.name) }
}

/// Writes a tree as a .pptx has it.
pub struct ToPptx<'a> {
    /// The number of an object, and whether it holds text.
    pub id: &'a dyn Fn(&Aim) -> Option<(u32, bool)>,
    /// The id of the relationship to a sound, and the sound's name.
    pub sound: &'a mut dyn FnMut(&str) -> Option<(String, String)>,
    /// Something there are no words for in a .pptx.
    pub lost: bool,
    next: u32,
    main: u32,
    /// The effects on texts: the object, the number of the effect on it, and how.
    lists: Vec<(u32, u32, &'static str)>,
    met: HashMap<(u32, Option<usize>), usize>,
    /// The number of the n-th effect on the paragraphs (or the whole) of a text.
    turns: HashMap<(u32, bool, usize), u32>,
}

const START: &str = "<p:stCondLst><p:cond delay=\"0\"/></p:stCondLst>";

impl<'a> ToPptx<'a> {
    pub fn new(id: &'a dyn Fn(&Aim) -> Option<(u32, bool)>, sound: &'a mut dyn FnMut(&str) -> Option<(String, String)>) -> Self {
        ToPptx { id, sound, lost: false, next: 0, main: 0, lists: Vec::new(), met: HashMap::new(), turns: HashMap::new() }
    }

    pub fn whole(&mut self, root: &Act) -> String {
        let tree = self.node(root, "", None);
        if tree.is_empty() {
            return tree;
        }
        let list: String = self.lists.iter().map(|(s, g, how)| format!("<p:bldP spid=\"{s}\" grpId=\"{g}\"{how}/>")).collect();
        let list = if list.is_empty() { list } else { format!("<p:bldLst>{list}</p:bldLst>") };
        format!("<p:timing><p:tnLst>{tree}</p:tnLst>{list}</p:timing>")
    }

    /// `up`: what the act above is; `on`: the object a whole effect is on.
    fn node(&mut self, a: &Act, up: &str, on: Option<Aim>) -> String {
        let on = a.on.first().copied().or(on);
        if is_group(&a.name) {
            return self.group(a, up, on);
        }
        self.next += 1;
        let Some((spid, _)) = on.and_then(|t| (self.id)(&t)) else { return String::new() };
        let called = a.get(ATTRIBUTE).unwrap_or_default();
        let name = NAMES.iter().find(|p| p.1 == called).map(|p| p.0);
        let part: String = match (on.and_then(|t| t.para), a.get("anim:sub-item")) {
            (Some(p), _) => format!("><p:txEl><p:pRg st=\"{p}\" end=\"{p}\"/></p:txEl></p:spTgt>"),
            (None, Some("background")) => "><p:bg/></p:spTgt>".into(),
            _ => "/>".into(),
        };
        let head = |names: &[&str], me: &Self| {
            let add = a.get("smil:additive").map_or(String::new(), |v| format!(" additive=\"{}\"", match v { "replace" => "repl", "multiply" => "mult", v => v }));
            let names: String = names.iter().map(|n| format!("<p:attrName>{n}</p:attrName>")).collect();
            let names = if names.is_empty() { names } else { format!("<p:attrNameLst>{names}</p:attrNameLst>") };
            format!("<p:cBhvr{add}><p:cTn id=\"{}\"{}>{}</p:cTn><p:tgtEl><p:spTgt spid=\"{spid}\"{part}</p:tgtEl>{names}</p:cBhvr>", me.next, times(a), me.conds(a, ""))
        };
        let missing = |me: &mut Self| {
            me.lost = true;
            String::new()
        };
        match a.name.as_str() {
            "set" => {
                let Some(name) = name else { return missing(self) };
                let to = unvalue(called, a.get("smil:to").unwrap_or_default());
                let one = |name: &str, me: &Self, to: &str| format!("<p:set>{}<p:to><p:strVal val=\"{}\"/></p:to></p:set>", head(&[name], me), escape_attr(to));
                let mut out = one(name, self, &to);
                if called == "fill" {
                    self.next += 1;
                    out.push_str(&one("fill.on", self, if to == "none" { "false" } else { "true" }));
                }
                out
            }
            "animate" => {
                let Some(name) = name else { return missing(self) };
                let kind = match called {
                    "x" | "y" | "width" | "height" | "rotate" | "skewX" | "opacity" | "font-size" => "num",
                    c if c.contains("color") || c == "dim" => "clr",
                    _ => "str",
                };
                let mode = if a.get("smil:calcMode") == Some("discrete") { "discrete" } else { "lin" };
                let ends: String = [("from", "smil:from"), ("to", "smil:to"), ("by", "smil:by")].iter().filter_map(|(k, s)| Some(format!(" {k}=\"{}\"", escape_attr(&unvalue(called, a.get(s)?))))).collect();
                let values: Vec<&str> = a.get("smil:values").filter(|v| !v.is_empty()).map(|v| v.split(';').collect()).unwrap_or_default();
                let at: Vec<f64> = a.get("smil:keyTimes").map(|v| v.split(';').filter_map(|v| v.trim().parse().ok()).collect()).unwrap_or_default();
                let mut formula = a.get("anim:formula").map(|f| format!(" fmla=\"{}\"", escape_attr(&unmeasures(f))));
                let list: String = values.iter().enumerate().map(|(i, v)| {
                    let v = unvalue(called, v.trim());
                    let t = at.get(i).copied().unwrap_or(i as f64 / (values.len().max(2) - 1) as f64);
                    let kind = if kind == "clr" { return format!("<p:tav tm=\"{}\"><p:val><p:clrVal>{}</p:clrVal></p:val></p:tav>", (t * 100_000.0).round(), solid(&v)) } else if v.parse::<f64>().is_ok() { "fltVal" } else { "strVal" };
                    format!("<p:tav tm=\"{}\"{}><p:val><p:{kind} val=\"{}\"/></p:val></p:tav>", (t * 100_000.0).round(), formula.take().unwrap_or_default(), escape_attr(&v))
                }).collect();
                let list = if list.is_empty() { list } else { format!("<p:tavLst>{list}</p:tavLst>") };
                format!("<p:anim calcmode=\"{mode}\" valueType=\"{kind}\"{ends}>{}{list}</p:anim>", head(&[name], self))
            }
            "transitionFilter" => {
                let (t, s, on) = (a.get("smil:type").unwrap_or("fade"), a.get("smil:subtype").unwrap_or("default"), a.get("smil:direction") != Some("reverse"));
                let same = |k: usize| FILTERS.iter().find(|f| f.1 == t && (k > 1 || f.2 == s) && (k > 0 || f.3 == on));
                let f = same(0).or_else(|| same(1)).or_else(|| same(2));
                self.lost |= f.is_none();
                format!("<p:animEffect transition=\"{}\" filter=\"{}\">{}</p:animEffect>", if a.get("smil:mode") == Some("out") { "out" } else { "in" }, f.unwrap_or(&FILTERS[0]).0, head(&[], self))
            }
            "animateTransform" if a.get("svg:type") == Some("scale") => {
                let ends: String = ["by", "from", "to"].iter().filter_map(|k| {
                    let v: Vec<f64> = a.get(&format!("smil:{k}"))?.split(',').filter_map(|v| v.trim().parse().ok()).collect();
                    let (x, y) = (*v.first()?, *v.last()?);
                    Some(format!("<p:{k} x=\"{}\" y=\"{}\"/>", (x * 100_000.0).round(), (y * 100_000.0).round()))
                }).collect();
                format!("<p:animScale>{}{ends}</p:animScale>", head(&[], self))
            }
            "animateTransform" if a.get("svg:type") == Some("rotate") => {
                let ends: String = ["by", "from", "to"].iter().filter_map(|k| Some(format!(" {k}=\"{}\"", (a.get(&format!("smil:{k}"))?.trim().parse::<f64>().ok()? * 60_000.0).round()))).collect();
                format!("<p:animRot{ends}>{}</p:animRot>", head(&["r"], self))
            }
            "animateColor" => {
                let Some(name) = name else { return missing(self) };
                let round = a.get("anim:color-interpolation") == Some("hsl");
                let turn = if !round { "" } else if a.get("anim:color-interpolation-direction") == Some("counter-clockwise") { " dir=\"ccw\"" } else { " dir=\"cw\"" };
                let ends: String = ["by", "from", "to"].iter().filter_map(|k| {
                    let v = a.get(&format!("smil:{k}"))?;
                    let hsl: Option<Vec<f64>> = v.strip_prefix("hsl(").and_then(|v| v.strip_suffix(')')).and_then(|v| v.split(',').map(|v| v.trim().trim_end_matches('%').parse().ok()).collect());
                    let inner = match hsl.filter(|h| h.len() == 3) {
                        Some(h) if *k == "by" => format!("<p:hsl h=\"{}\" s=\"{}\" l=\"{}\"/>", (h[0] * 60_000.0).round(), (h[1] * 1000.0).round(), (h[2] * 1000.0).round()),
                        Some(h) => format!("<a:hslClr hue=\"{}\" sat=\"{}\" lum=\"{}\"/>", (h[0].rem_euclid(360.0) * 60_000.0).round(), (h[1] * 1000.0).round(), (h[2] * 1000.0).round()),
                        None if *k == "by" => {
                            let c = u32::from_str_radix(v.trim_start_matches('#'), 16).ok()?;
                            let p = |s: u32| (f64::from(c >> s & 255) * 100_000.0 / 255.0).round();
                            format!("<p:rgb r=\"{}\" g=\"{}\" b=\"{}\"/>", p(16), p(8), p(0))
                        }
                        None => solid(v),
                    };
                    Some(format!("<p:{k}>{inner}</p:{k}>"))
                }).collect();
                format!("<p:animClr clrSpc=\"{}\"{turn}>{}{ends}</p:animClr>", if round { "hsl" } else { "rgb" }, head(&[name], self))
            }
            "animateMotion" => match a.get("svg:path").and_then(path) {
                Some(p) => format!("<p:animMotion origin=\"layout\" path=\"{p}\" pathEditMode=\"relative\">{}</p:animMotion>", head(&["ppt_x", "ppt_y"], self)),
                None => missing(self),
            },
            "command" => {
                let (kind, says) = match a.get("anim:command") {
                    Some("play") => ("call", "playFrom(0.0)"),
                    Some("toggle-pause") => ("call", "togglePause"),
                    Some("stop") => ("call", "stop"),
                    Some("verb") => ("verb", "0"),
                    _ => return missing(self),
                };
                format!("<p:cmd type=\"{kind}\" cmd=\"{says}\">{}</p:cmd>", head(&[], self))
            }
            _ => missing(self),
        }
    }

    fn group(&mut self, a: &Act, up: &str, on: Option<Aim>) -> String {
        let kind = a.get(NODE).unwrap_or_default();
        self.next += 1;
        let id = self.next;
        if kind == "main-sequence" {
            self.main = id;
        }
        // An effect on a text is one of a list.
        let mut turn = String::new();
        let mut whole = Vec::new();
        aims(a, &mut whole);
        let mine = whole.iter().copied().find(|_| a.get(CLASS).is_some());
        if let Some((t, (spid, true))) = mine.and_then(|t| Some((t, (self.id)(&t)?))) {
            let times = self.met.entry((spid, t.para)).or_default();
            *times += 1;
            let key = (spid, t.para.is_some(), *times);
            let known = self.turns.get(&key).copied();
            let g = known.unwrap_or_else(|| {
                let g = self.lists.iter().filter(|l| l.0 == spid).count() as u32;
                self.turns.insert(key, g);
                let words = std::iter::once(a).chain(&a.kids).any(|k| k.get("anim:sub-item") == Some("text"));
                self.lists.push((spid, g, if t.para.is_some() { " build=\"p\"" } else if words { "" } else { " animBg=\"1\"" }));
                g
            });
            turn = format!(" grpId=\"{g}\"");
        }
        let kids: String = a.kids.iter().filter(|k| k.name != "audio").map(|k| self.node(k, if kind.is_empty() { "in" } else { kind }, on)).collect();
        if kids.is_empty() {
            return kids;
        }
        let sounds: String = a.kids.iter().filter(|k| k.name == "audio").map(|k| self.heard(k, id)).collect();
        let sounds = if sounds.is_empty() { sounds } else { format!("<p:subTnLst>{sounds}</p:subTnLst>") };
        let effect = a.get(CLASS).and_then(|c| number(c, a.get(PRESET).unwrap_or_default())).map_or(String::new(), |(c, i)| {
            let sub = a.get(WAY).map_or(0, |w| unway(i, w));
            format!(" presetID=\"{i}\" presetClass=\"{c}\" presetSubtype=\"{sub}\"")
        });
        let node = second(&NODES, kind).map_or(String::new(), |k| format!(" nodeType=\"{k}\""));
        let letters = a.get("anim:iterate-type").filter(|_| a.name == "iterate").map_or(String::new(), |t| {
            let kind = match t { "by-letter" => "lt", "by-word" => "wd", _ => "el" };
            format!("<p:iterate type=\"{kind}\"><p:tmAbs val=\"{}\"/></p:iterate>", millis(a.get("anim:iterate-interval").unwrap_or("0")))
        });
        let list = format!("{letters}<p:childTnLst>{kids}</p:childTnLst>{sounds}");
        let show = |c: &str, e: &str| format!("<p:{c}><p:cond evt=\"{e}\" delay=\"0\"><p:tgtEl><p:sldTgt/></p:tgtEl></p:cond></p:{c}>");
        match kind {
            "timing-root" => format!("<p:par><p:cTn id=\"{id}\" dur=\"indefinite\" restart=\"never\"{node}>{list}</p:cTn></p:par>"),
            "main-sequence" => format!("<p:seq concurrent=\"1\" nextAc=\"seek\"><p:cTn id=\"{id}\" dur=\"indefinite\"{node}>{list}</p:cTn>{}{}</p:seq>", show("prevCondLst", "onPrev"), show("nextCondLst", "onNext")),
            "interactive-sequence" => {
                let Some((spid, _)) = a.kids.iter().find_map(|k| k.from.first()).and_then(|t| (self.id)(t)) else { return String::new() };
                let click = format!("<p:cond evt=\"onClick\" delay=\"0\"><p:tgtEl><p:spTgt spid=\"{spid}\"/></p:tgtEl></p:cond>");
                format!("<p:seq concurrent=\"1\" nextAc=\"seek\"><p:cTn id=\"{id}\" restart=\"whenNotActive\" fill=\"hold\" evtFilter=\"cancelBubble\"{node}><p:stCondLst>{click}</p:stCondLst><p:endSync evt=\"end\" delay=\"0\"><p:rtn val=\"all\"/></p:endSync>{list}</p:cTn><p:nextCondLst>{click}</p:nextCondLst></p:seq>")
            }
            _ => format!("<p:par><p:cTn id=\"{id}\"{effect}{}{turn}{node}>{}{list}</p:cTn></p:par>", times(a), self.conds(a, up)),
        }
    }

    /// The sound of the effect `of`.
    fn heard(&mut self, a: &Act, of: u32) -> String {
        let Some((id, name)) = a.get("xlink:href").and_then(|s| (self.sound)(s)) else {
            self.lost = true;
            return String::new();
        };
        let stop = "<p:endCondLst><p:cond evt=\"onStopAudio\" delay=\"0\"><p:tgtEl><p:sldTgt/></p:tgtEl></p:cond></p:endCondLst>";
        self.next += 1;
        format!("<p:audio><p:cMediaNode><p:cTn id=\"{}\" display=\"0\" masterRel=\"sameClick\"><p:stCondLst><p:cond evt=\"begin\" delay=\"0\"><p:tn val=\"{of}\"/></p:cond></p:stCondLst>{stop}</p:cTn><p:tgtEl><p:sndTgt r:embed=\"{id}\" name=\"{}\"/></p:tgtEl></p:cMediaNode></p:audio>", self.next, escape_attr(&name))
    }

    /// When it starts and ends.
    fn conds(&self, a: &Act, up: &str) -> String {
        let begin = a.get(BEGIN).unwrap_or("0s");
        let start: String = match begin {
            _ if up == "interactive-sequence" => START.into(),
            "next" | "indefinite" => "<p:stCondLst><p:cond delay=\"indefinite\"/></p:stCondLst>".into(),
            // A row of steps that nobody has to click for starts with the slide.
            b if up == "main-sequence" => format!("<p:stCondLst><p:cond delay=\"indefinite\"/><p:cond evt=\"onBegin\" delay=\"{}\"><p:tn val=\"{}\"/></p:cond></p:stCondLst>", millis(b), self.main),
            b => match b.split_once('.').filter(|p| p.0 == "@") {
                Some((_, e)) => {
                    let (event, late) = e.split_once('+').unwrap_or((e, "0s"));
                    let on = a.from.first().and_then(|t| (self.id)(t));
                    on.zip(second(&EVENTS, event)).map_or(START.into(), |((spid, _), e)| format!("<p:stCondLst><p:cond evt=\"{e}\" delay=\"{}\"><p:tgtEl><p:spTgt spid=\"{spid}\"/></p:tgtEl></p:cond></p:stCondLst>", millis(late)))
                }
                None => format!("<p:stCondLst><p:cond delay=\"{}\"/></p:stCondLst>", millis(b)),
            },
        };
        let end = a.get("smil:end").map_or(String::new(), |e| match second(&EVENTS, e) {
            Some(e) => format!("<p:endCondLst><p:cond evt=\"{e}\" delay=\"0\"><p:tgtEl><p:sldTgt/></p:tgtEl></p:cond></p:endCondLst>"),
            None => format!("<p:endCondLst><p:cond delay=\"{}\"/></p:endCondLst>", millis(e)),
        });
        start + &end
    }
}

/// How long, how often, and what stays: the attributes of a time of a .pptx.
fn times(a: &Act) -> String {
    let mut out = String::new();
    let mut put = |k: &str, v: String| out.push_str(&format!(" {k}=\"{}\"", escape_attr(&v)));
    for (k, s) in [("dur", "smil:dur"), ("repeatDur", "smil:repeatDur")] {
        if let Some(v) = a.get(s).filter(|v| *v != "media") {
            put(k, millis(v));
        }
    }
    if let Some(v) = a.get("smil:repeatCount") {
        put("repeatCount", v.parse::<f64>().map_or_else(|_| "indefinite".into(), |v| (v * 1000.0).round().to_string()));
    }
    for (k, s) in [("accel", "smil:accelerate"), ("decel", "smil:decelerate")] {
        if let Some(v) = a.get(s).and_then(|v| v.parse::<f64>().ok()) {
            put(k, (v * 100_000.0).round().to_string());
        }
    }
    if a.get("smil:autoReverse") == Some("true") {
        put("autoRev", "1".into());
    }
    if let Some(v) = a.get("smil:restart").filter(|v| matches!(*v, "always" | "whenNotActive" | "never")) {
        put("restart", v.into());
    }
    if let Some(v) = a.get("smil:fill").filter(|v| matches!(*v, "hold" | "remove" | "freeze" | "transition")) {
        put("fill", v.into());
    }
    out
}

fn solid(v: &str) -> String {
    format!("<a:srgbClr val=\"{}\"/>", escape_attr(v.trim_start_matches('#')).to_uppercase())
}

/// A path with the words a .pptx has: moves, lines and curves, by places on the slide.
fn path(s: &str) -> Option<String> {
    let mut words: Vec<String> = Vec::new();
    for c in s.chars() {
        let sign = matches!(c, '-' | '+') && !words.last().is_some_and(|w| w.ends_with(['e', 'E']) && w.len() > 1);
        let dot = c == '.' && words.last().is_some_and(|w| w.contains('.'));
        match c {
            c if c.is_ascii_alphabetic() && !(matches!(c, 'e' | 'E') && words.last().is_some_and(|w| w.ends_with(|c: char| c.is_ascii_digit()))) => words.extend([c.to_string(), String::new()]),
            c if c.is_whitespace() || c == ',' => words.push(String::new()),
            c if sign || dot => words.push(c.to_string()),
            c => match words.last_mut() {
                Some(w) => w.push(c),
                None => return None,
            },
        }
    }
    let mut out = String::new();
    // Where the pen is, and where the form began.
    let (mut at, mut from) = ([0.0, 0.0], [0.0, 0.0]);
    // The last point that bends, and the word it was of.
    let (mut bend, mut by) = ([0.0, 0.0], ' ');
    let mut words = words.into_iter().filter(|w| !w.is_empty()).peekable();
    let mut cmd = ' ';
    while let Some(w) = words.peek() {
        if let Some(c) = w.chars().next().filter(char::is_ascii_alphabetic) {
            cmd = c;
            words.next();
            if c.eq_ignore_ascii_case(&'z') {
                out.push_str("Z ");
                at = from;
                continue;
            }
        }
        let (count, name) = match cmd.to_ascii_uppercase() {
            'M' => (1, 'M'),
            'L' => (1, 'L'),
            'C' => (3, 'C'),
            'H' | 'V' => (0, 'L'),
            // Curves that go on from the one before, or bend at one point.
            'S' | 'Q' => (2, 'C'),
            'T' => (1, 'C'),
            'E' => break,
            _ => return None,
        };
        let base = if cmd.is_ascii_lowercase() { at } else { [0.0, 0.0] };
        out.push(name);
        if count == 0 {
            let v: f64 = words.next()?.parse().ok()?;
            let k = usize::from(cmd.eq_ignore_ascii_case(&'v'));
            at[k] = v + base[k];
            out.push_str(&format!(" {} {} ", n(at[0]), n(at[1])));
            continue;
        }
        let mut ps: Vec<[f64; 2]> = Vec::new();
        for _ in 0..count {
            let p: [f64; 2] = [words.next()?.parse().ok()?, words.next()?.parse().ok()?];
            ps.push([p[0] + base[0], p[1] + base[1]]);
        }
        let word = cmd.to_ascii_uppercase();
        let on = |same: &str| if same.contains(by) { [2.0 * at[0] - bend[0], 2.0 * at[1] - bend[1]] } else { at };
        match word {
            'S' => ps.insert(0, on("CS")),
            'T' => ps.insert(0, on("QT")),
            _ => {}
        }
        (bend, by) = (if ps.len() > 1 { ps[ps.len() - 2] } else { at }, word);
        if matches!(word, 'Q' | 'T') {
            let (q, end) = (ps[0], ps[1]);
            let part = |a: [f64; 2]| [a[0] + (q[0] - a[0]) * 2.0 / 3.0, a[1] + (q[1] - a[1]) * 2.0 / 3.0];
            ps = vec![part(at), part(end), end];
        }
        for p in &ps {
            out.push_str(&format!(" {} {}", n(p[0]), n(p[1])));
        }
        at = ps[ps.len() - 1];
        out.push(' ');
        if name == 'M' {
            from = at;
            // What follows a move without a word is a line.
            cmd = if cmd == 'm' { 'l' } else { 'L' };
        }
    }
    (!out.is_empty()).then(|| format!("{out}E"))
}

/// Whether a .pptx has words for all of it.
pub fn fits_pptx(a: &Act) -> bool {
    let id = |t: &Aim| Some((t.what as u32, false));
    let mut sound = |s: &str| Some((String::new(), s.to_string()));
    let mut w = ToPptx::new(&id, &mut sound);
    w.whole(a);
    !w.lost
}

#[cfg(test)]
mod tests {
    use super::*;

    fn aim(what: usize) -> Aim {
        Aim { what, para: None, group: false }
    }

    /// A slide's timing: fly in with a sound, letters that fade in one by one, then by
    /// themselves a turn, a new color and a path; a second object that waits for a click.
    fn slide() -> String {
        let hold = |id: u32, more: &str, list: &str| format!("<p:cTn id=\"{id}\"{more} fill=\"hold\"><p:stCondLst><p:cond delay=\"0\"/></p:stCondLst>{list}</p:cTn>");
        let b = |ctn: &str, on: &str, name: &str| format!("<p:cBhvr>{ctn}<p:tgtEl><p:spTgt spid=\"4\"{on}</p:tgtEl>{}</p:cBhvr>", if name.is_empty() { String::new() } else { format!("<p:attrNameLst><p:attrName>{name}</p:attrName></p:attrNameLst>") });
        let show = |on: &str| format!("<p:set>{}<p:to><p:strVal val=\"visible\"/></p:to></p:set>", b(&hold(7, " dur=\"1\"", ""), on, "style.visibility"));
        let fly = format!("<p:anim calcmode=\"lin\" valueType=\"num\">{}<p:tavLst><p:tav tm=\"0\"><p:val><p:strVal val=\"0-#ppt_w/2\"/></p:val></p:tav><p:tav tm=\"100000\"><p:val><p:strVal val=\"#ppt_x\"/></p:val></p:tav></p:tavLst></p:anim>", b("<p:cTn id=\"8\" dur=\"500\" fill=\"hold\"/>", "/>", "ppt_x"));
        let sound = "<p:subTnLst><p:audio><p:cMediaNode><p:cTn id=\"9\" display=\"0\" masterRel=\"sameClick\"><p:stCondLst><p:cond evt=\"begin\" delay=\"0\"><p:tn val=\"5\"/></p:cond></p:stCondLst></p:cTn><p:tgtEl><p:sndTgt r:embed=\"rId2\" name=\"wind.wav\"/></p:tgtEl></p:cMediaNode></p:audio></p:subTnLst>";
        let one = format!("<p:par>{}</p:par>", hold(5, " presetID=\"2\" presetClass=\"entr\" presetSubtype=\"8\" nodeType=\"clickEffect\"", &format!("<p:childTnLst>{}{fly}</p:childTnLst>{sound}", show("/>"))));
        let para = "><p:txEl><p:pRg st=\"1\" end=\"1\"/></p:txEl></p:spTgt>";
        let fade = format!("<p:animEffect transition=\"in\" filter=\"fade\">{}</p:animEffect>", b("<p:cTn id=\"12\" dur=\"500\"/>", para, ""));
        let two = format!("<p:par>{}</p:par>", hold(10, " presetID=\"10\" presetClass=\"entr\" presetSubtype=\"0\" nodeType=\"withEffect\"", &format!("<p:iterate type=\"lt\"><p:tmPct val=\"10000\"/></p:iterate><p:childTnLst>{}{fade}</p:childTnLst>", show(para))));
        let turn = format!("<p:animRot by=\"21600000\">{}</p:animRot>", b("<p:cTn id=\"14\" dur=\"2000\" accel=\"50000\" autoRev=\"1\" fill=\"hold\"/>", "/>", "r"));
        let grow = format!("<p:animScale>{}<p:by x=\"150000\" y=\"150000\"/></p:animScale>", b("<p:cTn id=\"15\" dur=\"2000\" fill=\"hold\"/>", "/>", ""));
        let tint = format!("<p:animClr clrSpc=\"rgb\">{}<p:to><a:srgbClr val=\"FF8000\"/></p:to></p:animClr>", b("<p:cTn id=\"16\" dur=\"2000\" fill=\"hold\"/>", "/>", "fillcolor"));
        let way = format!("<p:animMotion origin=\"layout\" path=\"M 0 0 L 0.25 -0.1 E\" pathEditMode=\"relative\">{}</p:animMotion>", b("<p:cTn id=\"17\" dur=\"2000\" fill=\"hold\"/>", "/>", "ppt_x"));
        let three = format!("<p:par>{}</p:par>", hold(13, " presetID=\"8\" presetClass=\"emph\" presetSubtype=\"0\" repeatCount=\"3000\" nodeType=\"afterEffect\"", &format!("<p:childTnLst>{turn}{grow}{tint}{way}</p:childTnLst>")));
        let row = |id: u32, cond: &str, inner: &str| format!("<p:par><p:cTn id=\"{id}\" fill=\"hold\"><p:stCondLst>{cond}</p:stCondLst><p:childTnLst>{inner}</p:childTnLst></p:cTn></p:par>");
        let wait = "<p:cond delay=\"indefinite\"/>";
        let zero = "<p:cond delay=\"0\"/>";
        let own = "<p:cond delay=\"indefinite\"/><p:cond evt=\"onBegin\" delay=\"0\"><p:tn val=\"2\"/></p:cond>";
        let main = format!("{}{}", row(3, wait, &row(4, zero, &format!("{one}{two}"))), row(18, own, &row(19, "<p:cond delay=\"1500\"/>", &three)));
        let click = "<p:cond evt=\"onClick\" delay=\"0\"><p:tgtEl><p:spTgt spid=\"6\"/></p:tgtEl></p:cond>";
        let out = format!("<p:par>{}</p:par>", hold(23, " presetID=\"9\" presetClass=\"exit\" presetSubtype=\"0\" nodeType=\"clickEffect\"", &format!("<p:childTnLst><p:animEffect transition=\"out\" filter=\"dissolve\">{}</p:animEffect></p:childTnLst>", b("<p:cTn id=\"24\" dur=\"500\"/>", "/>", ""))));
        let other = format!("<p:seq concurrent=\"1\" nextAc=\"seek\"><p:cTn id=\"20\" restart=\"whenNotActive\" fill=\"hold\" nodeType=\"interactiveSeq\"><p:stCondLst>{click}</p:stCondLst><p:childTnLst>{}</p:childTnLst></p:cTn></p:seq>", row(21, zero, &row(22, zero, &out)));
        format!("<p:sld><p:timing><p:tnLst><p:par><p:cTn id=\"1\" dur=\"indefinite\" restart=\"never\" nodeType=\"tmRoot\"><p:childTnLst><p:seq concurrent=\"1\" nextAc=\"seek\"><p:cTn id=\"2\" dur=\"indefinite\" nodeType=\"mainSeq\"><p:childTnLst>{main}</p:childTnLst></p:cTn></p:seq>{other}</p:childTnLst></p:cTn></p:par></p:tnLst></p:timing></p:sld>")
    }

    fn read(s: &str, ids: &Ids) -> Timing {
        let x = Xml::parse(s).unwrap();
        let color = |e: usize| x.children(e).next().and_then(|c| u32::from_str_radix(&x.attr(c, "val")?, 16).ok()).map(|c| [(c >> 16) as u8, (c >> 8) as u8, c as u8, 255]);
        read_pptx(&x, ids, &color, &|id| (id == "rId2").then(|| "ppt/media/wind.wav".to_string()), &mut None).unwrap()
    }

    fn as_odp(a: &Act) -> String {
        odp(a, &|t| Some(match t.para { Some(p) => format!("o{}p{p}", t.what), None => format!("o{}", t.what) }), &mut |s| Some(s.to_string()))
    }

    #[test]
    fn effects_go_over_and_back() {
        let ids: Ids = [("4".to_string(), vec![aim(40)]), ("6".to_string(), vec![aim(60)])].into();
        let t = read(&slide(), &ids);
        assert!(!t.lost && fits_pptx(&t.root));
        let there = as_odp(&t.root);
        for part in [
            "presentation:node-type=\"on-click\" presentation:preset-class=\"entrance\" presentation:preset-id=\"ooo-entrance-fly-in\" presentation:preset-sub-type=\"from-left\"",
            "smil:targetElement=\"o40\"",
            "smil:values=\"0-width/2;x\" smil:keyTimes=\"0;1\"",
            "<anim:audio xlink:href=\"ppt/media/wind.wav\"/>",
            "anim:iterate-type=\"by-letter\" anim:iterate-interval=\"0.05s\" smil:targetElement=\"o40p1\"",
            "<anim:transitionFilter smil:dur=\"0.5s\" smil:type=\"fade\" smil:subtype=\"crossfade\"/>",
            "smil:begin=\"1.5s\"",
            "smil:repeatCount=\"3\"",
            "smil:accelerate=\"0.5\" smil:autoReverse=\"true\" smil:by=\"360\" smil:attributeName=\"transform\" svg:type=\"rotate\"",
            "smil:by=\"1.5,1.5\"",
            "smil:attributeName=\"fill-color\" smil:to=\"#ff8000\"",
            "svg:path=\"M 0 0 L 0.25 -0.1\"",
            "presentation:node-type=\"interactive-sequence\"><anim:par smil:fill=\"hold\" smil:begin=\"o60.click\">",
            "presentation:preset-id=\"ooo-exit-dissolve\"",
            "smil:mode=\"out\"",
        ] {
            assert!(there.contains(part), "{part} in {there}");
        }
        assert!(there.contains("<anim:par smil:fill=\"hold\" smil:begin=\"next\">"), "{there}");
        // An .odp says the same, and so does a .pptx made of it.
        let ids_there: Ids = [("o40".to_string(), vec![aim(40)]), ("o60".to_string(), vec![aim(60)]), ("o40p1".to_string(), vec![Aim { para: Some(1), ..aim(40) }])].into();
        let page = format!("<draw:page>{there}</draw:page>");
        let x = Xml::parse(&page).unwrap();
        let again = read_odp(&x, 0, &ids_there).unwrap();
        assert_eq!(as_odp(&again.root), there);
        let id = |a: &Aim| Some((a.what as u32 / 10, true));
        let mut sound = |s: &str| Some(("rId2".to_string(), s.rsplit('/').next().unwrap().to_string()));
        let back = ToPptx::new(&id, &mut sound).whole(&again.root);
        assert!(back.contains("name=\"wind.wav\""), "{back}");
        assert!(back.contains("<p:bldP spid=\"4\" grpId=\"0\" animBg=\"1\"/><p:bldP spid=\"4\" grpId=\"1\" build=\"p\"/>"), "{back}");
        let plain = |s: &str| s.replace(" smil:begin=\"0s\"", "");
        assert_eq!(plain(&as_odp(&read(&format!("<p:sld>{back}</p:sld>"), &ids).root)), plain(&there));
    }

    #[test]
    fn effects_follow_their_objects() {
        let ids: Ids = [("4".to_string(), vec![aim(40)]), ("6".to_string(), vec![aim(60)])].into();
        let t = read(&slide(), &ids);
        // The first one is two things now, and what waits for the other is alone.
        let two = placed(&t.root, &|a| if a.what == 40 { vec![Aim { what: 0, ..*a }, Aim { what: 1, ..*a }] } else { Vec::new() }).unwrap();
        let s = as_odp(&two);
        assert_eq!((s.matches("ooo-entrance-fly-in").count(), s.matches("<anim:audio").count(), s.matches("interactive").count()), (2, 1, 0), "{s}");
        assert!(s.contains("smil:targetElement=\"o0p1\"") && s.contains("smil:targetElement=\"o1p1\""));
        assert_eq!(placed(&t.root, &|_| Vec::new()), None);
    }

    #[test]
    fn paths_and_times_have_the_words_of_the_format() {
        assert_eq!(path("m0 0l.5-.25h.1v1z").as_deref(), Some("M 0 0 L 0.5 -0.25 L 0.6 -0.25 L 0.6 0.75 Z E"));
        assert_eq!(path("M 0 0 C 0.1,0.2 0.3,0.4 1e-1,0.6").as_deref(), Some("M 0 0 C 0.1 0.2 0.3 0.4 0.1 0.6 E"));
        assert_eq!(path("m0 0c0 .1 .1 .2 .2 .2s.1 .1 .2 .2").as_deref(), Some("M 0 0 C 0 0.1 0.1 0.2 0.2 0.2 C 0.3 0.2 0.3 0.3 0.4 0.4 E"));
        assert_eq!(path("M0 0Q.3 .3 .6 0").as_deref(), Some("M 0 0 C 0.2 0.2 0.4 0.2 0.6 0 E"));
        assert_eq!(path("M0 0A1 1 0 0 0 1 1"), None);
        assert_eq!((secs("250ms"), secs("0:01:30"), secs("2s"), secs("indefinite")), (Some(0.25), Some(90.0), Some(2.0), None));
        assert_eq!(unmeasures("(x+width*cos(2*pi*$))"), "(#ppt_x+#ppt_w*cos(2*pi*$))");
        assert_eq!((preset("exit", 9).as_deref(), number("exit", "ooo-exit-dissolve"), number("emphasis", "libo-physics-fall")), (Some("ooo-exit-dissolve"), Some(("exit", 9)), Some(("emph", 0))));
        assert_eq!((way("entr", 18, 3).as_deref(), unway(18, "right-to-top"), way("entr", 2, 3).as_deref(), way("entr", 21, 4).as_deref()), (Some("right-to-top"), 3, Some("from-top-right"), Some("4")));
    }
}
