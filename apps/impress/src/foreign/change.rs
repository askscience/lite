//! How a slide comes in and goes on in a show, from one format to the other: the kind of
//! the change in the words of .odp files (SMIL), how long it takes, when the next slide
//! comes by itself, and its sound ([`Change`]).

use lite_impress_core::foreign::Change;
use lite_office::xml::{escape_attr, Xml};

/// The kinds by the elements of .pptx files. The first of an element has what goes without
/// saying. After it: the kind, how it goes, a name of its own .odp files have for it, and
/// whether it runs backwards there.
type Kind = (&'static str, &'static [(&'static str, &'static str)], &'static str, &'static str, &'static str, bool);
static KINDS: [Kind; 74] = [
    ("p:fade", &[("thruBlk", "0")], "fade", "crossfade", "", false),
    ("p:fade", &[("thruBlk", "1")], "fade", "fadeOverColor", "", false),
    ("p:cut", &[("thruBlk", "0")], "", "", "", false),
    ("p:cut", &[("thruBlk", "1")], "barWipe", "fadeOverColor", "", false),
    ("p:push", &[("dir", "l")], "pushWipe", "fromRight", "", false),
    ("p:push", &[("dir", "r")], "pushWipe", "fromLeft", "", false),
    ("p:push", &[("dir", "u")], "pushWipe", "fromBottom", "", false),
    ("p:push", &[("dir", "d")], "pushWipe", "fromTop", "", false),
    ("p:cover", &[("dir", "l")], "slideWipe", "fromRight", "", false),
    ("p:cover", &[("dir", "r")], "slideWipe", "fromLeft", "", false),
    ("p:cover", &[("dir", "u")], "slideWipe", "fromBottom", "", false),
    ("p:cover", &[("dir", "d")], "slideWipe", "fromTop", "", false),
    ("p:cover", &[("dir", "lu")], "slideWipe", "fromBottomRight", "", false),
    ("p:cover", &[("dir", "ru")], "slideWipe", "fromBottomLeft", "", false),
    ("p:cover", &[("dir", "ld")], "slideWipe", "fromTopRight", "", false),
    ("p:cover", &[("dir", "rd")], "slideWipe", "fromTopLeft", "", false),
    ("p:pull", &[("dir", "l")], "slideWipe", "fromRight", "", true),
    ("p:pull", &[("dir", "r")], "slideWipe", "fromLeft", "", true),
    ("p:pull", &[("dir", "u")], "slideWipe", "fromBottom", "", true),
    ("p:pull", &[("dir", "d")], "slideWipe", "fromTop", "", true),
    ("p:pull", &[("dir", "lu")], "slideWipe", "fromBottomRight", "", true),
    ("p:pull", &[("dir", "ru")], "slideWipe", "fromBottomLeft", "", true),
    ("p:pull", &[("dir", "ld")], "slideWipe", "fromTopRight", "", true),
    ("p:pull", &[("dir", "rd")], "slideWipe", "fromTopLeft", "", true),
    ("p:wipe", &[("dir", "l")], "barWipe", "leftToRight", "", true),
    ("p:wipe", &[("dir", "r")], "barWipe", "leftToRight", "", false),
    ("p:wipe", &[("dir", "u")], "barWipe", "topToBottom", "", true),
    ("p:wipe", &[("dir", "d")], "barWipe", "topToBottom", "", false),
    ("p:split", &[("orient", "horz"), ("dir", "out")], "barnDoorWipe", "horizontal", "", false),
    ("p:split", &[("orient", "horz"), ("dir", "in")], "barnDoorWipe", "horizontal", "", true),
    ("p:split", &[("orient", "vert"), ("dir", "out")], "barnDoorWipe", "vertical", "", false),
    ("p:split", &[("orient", "vert"), ("dir", "in")], "barnDoorWipe", "vertical", "", true),
    ("p:zoom", &[("dir", "out")], "irisWipe", "rectangle", "", false),
    ("p:zoom", &[("dir", "in")], "irisWipe", "rectangle", "", true),
    ("p:blinds", &[("dir", "horz")], "blindsWipe", "horizontal", "", false),
    ("p:blinds", &[("dir", "vert")], "blindsWipe", "vertical", "", false),
    ("p:checker", &[("dir", "horz")], "checkerBoardWipe", "across", "", false),
    ("p:checker", &[("dir", "vert")], "checkerBoardWipe", "down", "", false),
    ("p:comb", &[("dir", "horz")], "pushWipe", "combHorizontal", "", false),
    ("p:comb", &[("dir", "vert")], "pushWipe", "combVertical", "", false),
    ("p:randomBar", &[("dir", "horz")], "randomBarWipe", "horizontal", "", false),
    ("p:randomBar", &[("dir", "vert")], "randomBarWipe", "vertical", "", false),
    ("p:strips", &[("dir", "lu")], "waterfallWipe", "horizontalLeft", "", true),
    ("p:strips", &[("dir", "ru")], "waterfallWipe", "horizontalRight", "", true),
    ("p:strips", &[("dir", "ld")], "waterfallWipe", "horizontalRight", "", false),
    ("p:strips", &[("dir", "rd")], "waterfallWipe", "horizontalLeft", "", false),
    ("p:wheel", &[("spokes", "4")], "pinWheelWipe", "fourBlade", "", false),
    ("p:wheel", &[("spokes", "1")], "pinWheelWipe", "oneBlade", "", false),
    ("p:wheel", &[("spokes", "2")], "pinWheelWipe", "twoBladeVertical", "", false),
    ("p:wheel", &[("spokes", "3")], "pinWheelWipe", "threeBlade", "", false),
    ("p:wheel", &[("spokes", "8")], "pinWheelWipe", "eightBlade", "", false),
    ("p:circle", &[], "ellipseWipe", "circle", "", false),
    ("p:diamond", &[], "irisWipe", "diamond", "", false),
    ("p:dissolve", &[], "dissolve", "default", "", false),
    ("p:newsflash", &[], "zoom", "rotateIn", "", false),
    ("p:plus", &[], "fourBoxWipe", "cornersOut", "", false),
    ("p:random", &[], "random", "default", "", false),
    ("p:wedge", &[], "fanWipe", "centerTop", "", false),
    ("p14:flash", &[], "fade", "fadeOverColor", "", false),
    ("p14:prism", &[("isInverted", "0")], "miscShapeWipe", "cornersOut", "", false),
    ("p14:prism", &[("isInverted", "1")], "miscShapeWipe", "cornersIn", "", false),
    ("p14:vortex", &[("dir", "l")], "miscShapeWipe", "vertical", "", false),
    ("p14:ripple", &[], "miscShapeWipe", "horizontal", "", false),
    ("p14:glitter", &[("dir", "l"), ("pattern", "hexagon")], "miscShapeWipe", "diamond", "", false),
    ("p14:honeycomb", &[], "miscShapeWipe", "heart", "", false),
    ("p14:flip", &[("dir", "l")], "miscShapeWipe", "topToBottom", "", false),
    ("p14:switch", &[("dir", "r")], "miscShapeWipe", "bottomRight", "", false),
    ("p15:prstTrans", &[("prst", "fallOver")], "miscShapeWipe", "leftToRight", "", false),
    ("p15:prstTrans", &[("prst", "airplane")], "miscShapeWipe", "leftToRight", "airplane", false),
    ("p159:morph", &[("option", "byObject")], "fade", "crossfade", "morph", false),
    ("p159:morph", &[("option", "byWord")], "fade", "crossfade", "morph-by-word", false),
    ("p159:morph", &[("option", "byChar")], "fade", "crossfade", "morph-by-character", false),
    // What only the other format tells apart.
    ("p:circle", &[], "ellipseWipe", "", "", false),
    ("p:plus", &[], "fourBoxWipe", "", "", false),
];

/// The names old .odp files had.
static STYLES: [(&str, &str, &str, bool); 39] = [
    ("move-from-left", "slideWipe", "fromLeft", false),
    ("move-from-top", "slideWipe", "fromTop", false),
    ("move-from-right", "slideWipe", "fromRight", false),
    ("move-from-bottom", "slideWipe", "fromBottom", false),
    ("move-from-upperleft", "slideWipe", "fromTopLeft", false),
    ("move-from-upperright", "slideWipe", "fromTopRight", false),
    ("move-from-lowerleft", "slideWipe", "fromBottomLeft", false),
    ("move-from-lowerright", "slideWipe", "fromBottomRight", false),
    ("uncover-to-left", "slideWipe", "fromRight", true),
    ("uncover-to-top", "slideWipe", "fromBottom", true),
    ("uncover-to-right", "slideWipe", "fromLeft", true),
    ("uncover-to-bottom", "slideWipe", "fromTop", true),
    ("uncover-to-upperleft", "slideWipe", "fromBottomRight", true),
    ("uncover-to-upperright", "slideWipe", "fromBottomLeft", true),
    ("uncover-to-lowerleft", "slideWipe", "fromTopRight", true),
    ("uncover-to-lowerright", "slideWipe", "fromTopLeft", true),
    ("fade-from-left", "barWipe", "leftToRight", false),
    ("fade-from-top", "barWipe", "topToBottom", false),
    ("fade-from-right", "barWipe", "leftToRight", true),
    ("fade-from-bottom", "barWipe", "topToBottom", true),
    ("fade-from-upperleft", "waterfallWipe", "horizontalLeft", false),
    ("fade-from-upperright", "waterfallWipe", "horizontalRight", false),
    ("fade-from-lowerleft", "waterfallWipe", "horizontalRight", true),
    ("fade-from-lowerright", "waterfallWipe", "horizontalLeft", true),
    ("fade-from-center", "irisWipe", "rectangle", false),
    ("fade-to-center", "irisWipe", "rectangle", true),
    ("open-vertical", "barnDoorWipe", "vertical", false),
    ("close-vertical", "barnDoorWipe", "vertical", true),
    ("open-horizontal", "barnDoorWipe", "horizontal", false),
    ("close-horizontal", "barnDoorWipe", "horizontal", true),
    ("vertical-stripes", "blindsWipe", "vertical", false),
    ("horizontal-stripes", "blindsWipe", "horizontal", false),
    ("vertical-lines", "randomBarWipe", "vertical", false),
    ("horizontal-lines", "randomBarWipe", "horizontal", false),
    ("vertical-checkerboard", "checkerBoardWipe", "down", false),
    ("horizontal-checkerboard", "checkerBoardWipe", "across", false),
    ("clockwise", "pinWheelWipe", "oneBlade", false),
    ("dissolve", "dissolve", "default", false),
    ("random", "random", "default", false),
];

const WHITE: &str = "#ffffff";

/// The kind of a change by the names there are here.
pub fn name(c: Option<&Change>) -> &'static str {
    match c.map(|c| (c.kind.as_str(), c.sub.as_str())) {
        None | Some(("", _)) => "none",
        Some(("pushWipe", s)) if !s.starts_with("comb") => "push",
        Some(("zoom", _) | ("irisWipe", "rectangle")) => "zoom",
        Some(("slideWipe", _)) => "slide",
        Some(("barWipe", s)) if s != "fadeOverColor" => "slide",
        _ => "fade",
    }
}

/// `c` with the kind `to` has here, where it has another one.
pub fn wanted(c: Option<&Change>, to: &str) -> Change {
    let mut out = c.cloned().unwrap_or(Change { secs: 0.75, ..Change::default() });
    if name(c) != to {
        let (kind, sub) = match to {
            "slide" => ("slideWipe", "fromRight"),
            "push" => ("pushWipe", "fromRight"),
            "zoom" => ("irisWipe", "rectangle"),
            "none" | "" => ("", ""),
            _ => ("fade", "crossfade"),
        };
        if out.kind.is_empty() {
            out.secs = 0.75;
        }
        (out.kind, out.sub, out.own, out.back, out.color, out.lost) = (kind.into(), sub.into(), String::new(), false, String::new(), false);
    }
    out
}

fn some(c: Change) -> Option<Change> {
    (!c.kind.is_empty() || c.after.is_some() || c.held || c.sound.is_some() || c.quiet || c.lost).then_some(c)
}

/* ── .pptx ─────────────────────────────────────────────────────── */

/// The change of a slide of a .pptx: all there are of it, for newer and for older programs.
fn told(x: &Xml) -> Vec<usize> {
    let mut out = Vec::new();
    for c in x.children(0) {
        match x.name(c) {
            "p:transition" => out.push(c),
            "mc:AlternateContent" => out.extend(x.inside(c).filter(|e| x.name(*e) == "p:transition")),
            _ => {}
        }
    }
    out
}

fn flag(v: &str) -> &str {
    match v {
        "true" => "1",
        "false" => "0",
        v => v,
    }
}

pub fn read_pptx(x: &Xml, sound: &dyn Fn(&str) -> Option<String>) -> Option<Change> {
    let all = told(x);
    let t = *all.first()?;
    let mut c = Change::default();
    let num = |n: &str| all.iter().find_map(|t| x.attr(*t, n)).and_then(|v| v.parse::<f64>().ok()).filter(|v| *v >= 0.0);
    c.secs = num("p14:dur").map(|v| v / 1000.0).unwrap_or(match x.attr(t, "spd").as_deref() { Some("slow") => 1.0, Some("med") => 0.75, _ => 0.5 });
    c.after = num("advTm").map(|v| v / 1000.0);
    c.held = x.attr(t, "advClick").is_some_and(|v| flag(&v) == "0");
    let mut first = true;
    for e in all.iter().flat_map(|t| x.children(*t)).filter(|e| !matches!(x.name(*e), "p:sndAc" | "p:extLst")) {
        let rows: Vec<&Kind> = KINDS.iter().filter(|k| k.0 == x.name(e) && (k.0 != "p15:prstTrans" || x.attr(e, "prst").is_some_and(|p| p == k.1[0].1))).collect();
        let Some(usual) = rows.first() else {
            // Without a word for it, the one for older programs has to do.
            c.lost |= first;
            first = false;
            (c.kind, c.sub) = ("fade".into(), "crossfade".into());
            continue;
        };
        let has = |k: &str| x.attr(e, k).map(|v| flag(&v).to_string());
        let hit = rows.iter().find(|r| r.1.iter().all(|(k, v)| has(k).as_deref().unwrap_or(usual.1.iter().find(|u| u.0 == *k).map_or("", |u| u.1)) == *v));
        let r = hit.unwrap_or(usual);
        c.lost |= first && (hit.is_none() || lite_office::xml::attrs(x.tag(e)).any(|(k, v, _)| !k.starts_with("xmlns") && !r.1.iter().any(|a| a.0 == k) && !matches!(flag(v), "0" | "l")));
        (c.kind, c.sub, c.own, c.back) = (r.2.into(), r.3.into(), r.4.into(), r.5);
        if c.sub == "fadeOverColor" {
            c.color = if r.0 == "p14:flash" { WHITE.into() } else { "#000000".into() };
        }
        break;
    }
    if let Some(s) = all.iter().find_map(|t| x.child(*t, "p:sndAc")) {
        c.quiet = x.child(s, "p:endSnd").is_some();
        if let Some(s) = x.child(s, "p:stSnd") {
            c.looped = x.attr(s, "loop").is_some_and(|v| flag(&v) == "1");
            c.sound = x.child(s, "p:snd").and_then(|e| x.attr(e, "r:embed")).and_then(|id| sound(&id));
            c.lost |= c.sound.is_none();
        }
    }
    some(c)
}

/// The element of `c`, and whether it says all of it.
fn element(c: &Change) -> (String, bool) {
    if c.kind.is_empty() {
        return (String::new(), true);
    }
    let white = c.color.eq_ignore_ascii_case(WHITE);
    let same = |k: &&Kind, depth: u8| k.2 == c.kind && (k.0 == "p14:flash") == (c.kind == "fade" && c.sub == "fadeOverColor" && white) && (depth > 2 || k.3 == c.sub) && (depth > 1 || k.5 == c.back) && (depth > 0 || k.4 == c.own);
    let hit = (0..4).find_map(|d| KINDS.iter().find(|k| same(k, d)).map(|k| (k, d == 0)));
    let (k, all) = hit.unwrap_or((&KINDS[0], false));
    // Another color than black and white.
    let all = all && (c.color.is_empty() || white || c.color == "#000000" || c.sub != "fadeOverColor");
    let usual = KINDS.iter().find(|u| u.0 == k.0).map_or(k.1, |u| u.1);
    let attrs: String = k.1.iter().filter(|a| k.0.starts_with("p1") || !usual.contains(a)).map(|(n, v)| format!(" {n}=\"{v}\"")).collect();
    (format!("<{}{attrs}/>", k.0), all)
}

/// Whether a .pptx has words for it.
pub fn fits_pptx(c: &Change) -> bool {
    element(c).1
}

/// The change as a .pptx writes it; `sound`: the element with its sound.
pub fn pptx(c: &Change, sound: &str) -> String {
    if c.kind.is_empty() && c.after.is_none() && !c.held && sound.is_empty() {
        return String::new();
    }
    let speed = if c.secs >= 1.0 { " spd=\"slow\"" } else if c.secs > 0.5 { " spd=\"med\"" } else { "" };
    let mut rest = String::new();
    if c.held {
        rest.push_str(" advClick=\"0\"");
    }
    if let Some(s) = c.after {
        rest.push_str(&format!(" advTm=\"{}\"", (s * 1000.0).round()));
    }
    let kind = element(c).0;
    let own = kind.strip_prefix('<').and_then(|k| k.split_once(':')).map(|k| k.0).filter(|k| *k != "p");
    let odd = !c.kind.is_empty() && ![0.5, 0.75, 1.0].contains(&c.secs);
    if own.is_none() && !odd {
        return format!("<p:transition{speed}{rest}>{kind}{sound}</p:transition>");
    }
    let mut all: Vec<&str> = own.into_iter().collect();
    if odd && own != Some("p14") {
        all.push("p14");
    }
    let spaces: String = all.iter().map(|p| {
        let of = match *p { "p15" => "office/powerpoint/2012/main", "p159" => "office/powerpoint/2015/09/main", _ => "office/powerpoint/2010/main" };
        format!(" xmlns:{p}=\"http://schemas.microsoft.com/{of}\"")
    }).collect();
    let dur = if odd { format!(" p14:dur=\"{}\"", (c.secs * 1000.0).round()) } else { String::new() };
    let old = if own.is_some() { "<p:fade/>" } else { &kind };
    format!("<mc:AlternateContent xmlns:mc=\"http://schemas.openxmlformats.org/markup-compatibility/2006\"><mc:Choice{spaces} Requires=\"{}\"><p:transition{speed}{dur}{rest}>{kind}{sound}</p:transition></mc:Choice><mc:Fallback><p:transition{speed}{rest}>{old}{sound}</p:transition></mc:Fallback></mc:AlternateContent>", all.join(" "))
}

/* ── .odp ──────────────────────────────────────────────────────── */

/// The times of the change among the steps of a page.
pub fn filter(x: &Xml, page: usize) -> Option<usize> {
    let root = x.children(page).find(|e| x.name(*e) == "anim:par" && x.attr(*e, "presentation:node-type").is_some_and(|n| n == "timing-root"))?;
    x.children(root).find(|e| x.name(*e) == "anim:par" && x.children(*e).any(|c| x.name(c) == "anim:transitionFilter" || (x.attr(*e, "presentation:node-type").is_none() && matches!(x.name(c), "anim:audio" | "anim:command"))))
}

/// The change of a page; `prop`: an attribute of its style, `sound`: that of its sound.
pub fn read_odp(x: &Xml, page: usize, prop: &dyn Fn(&str) -> Option<String>, sound: Option<String>) -> Option<Change> {
    let mut c = Change { secs: match prop("presentation:transition-speed").as_deref() { Some("slow") => 1.0, Some("fast") => 0.5, _ => 0.75 }, ..Change::default() };
    c.kind = prop("smil:type").filter(|k| k != "none").unwrap_or_default();
    if !c.kind.is_empty() {
        c.sub = prop("smil:subtype").unwrap_or_else(|| "default".into());
        c.back = prop("smil:direction").as_deref() == Some("reverse");
        c.color = prop("smil:fadeColor").unwrap_or_default();
    } else if let Some(s) = prop("presentation:transition-style").filter(|s| s != "none") {
        let k = STYLES.iter().find(|k| s == k.0);
        c.lost = k.is_none();
        (c.kind, c.sub, c.back) = k.map_or(("fade".into(), "crossfade".into(), false), |k| (k.1.into(), k.2.into(), k.3));
    }
    if prop("presentation:transition-type").as_deref() == Some("automatic") {
        c.after = Some(prop("presentation:duration").and_then(|d| seconds(&d)).unwrap_or(0.0));
    }
    c.sound = sound;
    // The steps say it more exactly, and programs go by them.
    for e in filter(x, page).into_iter().flat_map(|p| x.children(p).collect::<Vec<_>>()) {
        let get = |n: &str| x.attr(e, n).map(|v| v.into_owned());
        match x.name(e) {
            "anim:transitionFilter" => {
                let Some(kind) = get("smil:type") else { continue };
                c.kind = kind;
                c.sub = get("smil:subtype").unwrap_or_else(|| "default".into());
                c.own = lite_office::xml::attrs(x.tag(e)).find(|a| a.0.ends_with(":subtype") && !a.0.starts_with("smil:")).map(|a| a.1.to_string()).unwrap_or_default();
                c.back = get("smil:direction").as_deref() == Some("reverse");
                c.color = get("smil:fadeColor").unwrap_or_default();
                c.secs = get("smil:dur").and_then(|v| v.trim_end_matches('s').parse().ok()).unwrap_or(c.secs);
            }
            "anim:audio" => {
                c.sound = get("xlink:href").or(c.sound);
                c.looped = get("smil:repeatCount").as_deref() == Some("indefinite");
            }
            "anim:command" => c.quiet = get("anim:command").as_deref() == Some("stop-audio"),
            _ => {}
        }
    }
    c.color = if c.sub == "fadeOverColor" { if c.color.is_empty() { "#000000".into() } else { c.color.to_ascii_lowercase() } } else { String::new() };
    if c.kind == "random" || c.kind == "dissolve" {
        c.sub = "default".into();
    }
    some(c)
}

/// `PT1M2.5S` in seconds.
fn seconds(s: &str) -> Option<f64> {
    let (mut out, mut n) = (0.0, String::new());
    for c in s.strip_prefix('P')?.chars() {
        let by = match c {
            '0'..='9' | '.' => {
                n.push(c);
                continue;
            }
            'T' => continue,
            'D' => 86400.0,
            'H' => 3600.0,
            'M' => 60.0,
            'S' => 1.0,
            _ => return None,
        };
        out += n.parse::<f64>().ok()? * by;
        n.clear();
    }
    Some(out)
}

pub fn duration(s: f64) -> String {
    format!("PT{}S", (s * 1000.0).round() / 1000.0)
}

/// How fast it is in the style of a page.
pub fn speed(c: &Change) -> &'static str {
    if c.secs >= 1.0 { "slow" } else if c.secs > 0.5 { "medium" } else { "fast" }
}

/// The kind as one of the times of a page.
pub fn odp_filter(c: &Change) -> String {
    if c.kind.is_empty() {
        return String::new();
    }
    let mut out = format!("<anim:transitionFilter smil:dur=\"{}s\" smil:type=\"{}\"", c.secs, escape_attr(&c.kind));
    let mut put = |k: &str, v: &str| if !v.is_empty() { out.push_str(&format!(" {k}=\"{}\"", escape_attr(v))) };
    put("smil:subtype", &c.sub);
    put("loext:subtype", &c.own);
    put("smil:direction", if c.back { "reverse" } else { "" });
    put("smil:fadeColor", &c.color);
    out + "/>"
}

/// The times of the change of the page `id`, within the root of `steps` (or a root of its
/// own); `sound`: where its sound is.
pub fn odp(c: &Change, id: &str, sound: Option<&str>, steps: &str) -> String {
    let mut own = odp_filter(c);
    if let Some(s) = sound {
        own.push_str(&format!("<anim:audio xlink:href=\"{}\"{}/>", escape_attr(s), if c.looped { " smil:repeatCount=\"indefinite\"" } else { "" }));
    } else if c.quiet {
        own.push_str("<anim:command anim:command=\"stop-audio\"/>");
    }
    if own.is_empty() {
        return steps.into();
    }
    let own = format!("<anim:par smil:begin=\"{id}.begin\">{own}</anim:par>");
    match steps.find('>').filter(|_| steps.starts_with("<anim:par")) {
        Some(i) => format!("{}{own}{}", &steps[..=i], &steps[i + 1..]),
        None => format!("<anim:par presentation:node-type=\"timing-root\">{own}</anim:par>"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slide(t: &str) -> String {
        format!("<p:sld><p:cSld/>{t}</p:sld>")
    }

    /// The change `t` of a .pptx, and as it is once it was in an .odp.
    fn over(t: &str) -> (Change, Change) {
        let s = slide(t);
        let c = read_pptx(&Xml::parse(&s).unwrap(), &|id| Some(format!("a/{id}.wav"))).unwrap();
        let steps = odp(&c, "p1", c.sound.as_deref(), "<anim:par presentation:node-type=\"timing-root\"><anim:seq/></anim:par>");
        let page = format!("<draw:page>{steps}</draw:page>");
        let d = duration(c.after.unwrap_or(0.0));
        let props = |n: &str| match n {
            "presentation:transition-type" => c.after.map(|_| "automatic".to_string()),
            "presentation:duration" => Some(d.clone()),
            _ => None,
        };
        let back = read_odp(&Xml::parse(&page).unwrap(), 0, &props, None).unwrap();
        (c, back)
    }

    #[test]
    fn every_kind_goes_over_and_back() {
        for k in KINDS.iter().take(72).filter(|k| !k.2.is_empty()) {
            let attrs: String = k.1.iter().map(|a| format!(" {}=\"{}\"", a.0, a.1)).collect();
            let (c, back) = over(&format!("<p:transition spd=\"slow\"><{}{attrs}/></p:transition>", k.0));
            assert!(!c.lost && fits_pptx(&c), "{k:?} {c:?}");
            assert_eq!(c, back, "{k:?}");
            let again = slide(&pptx(&back, ""));
            assert_eq!(read_pptx(&Xml::parse(&again).unwrap(), &|_| None).unwrap(), c, "{again}");
            assert!(pptx(&back, "").contains(k.0), "{k:?} {}", pptx(&back, ""));
        }
    }

    #[test]
    fn time_and_sound_go_with_it() {
        let (c, back) = over("<mc:AlternateContent><mc:Choice Requires=\"p14\"><p:transition spd=\"slow\" advTm=\"5120\" p14:dur=\"2000\"><p:sndAc><p:stSnd loop=\"1\"><p:snd r:embed=\"rId2\" name=\"x\"/></p:stSnd></p:sndAc></p:transition></mc:Choice><mc:Fallback><p:transition advTm=\"5120\"/></mc:Fallback></mc:AlternateContent>");
        assert_eq!((c.secs, c.after, c.looped, c.sound.as_deref()), (2.0, Some(5.12), true, Some("a/rId2.wav")));
        assert_eq!((back.after, back.looped, back.sound), (c.after, c.looped, c.sound.clone()));
        assert_eq!(pptx(&c, "<s/>"), "<p:transition spd=\"slow\" advTm=\"5120\"><s/></p:transition>");
        assert_eq!((seconds("PT00H01M02.5S"), seconds("5s")), (Some(62.5), None));
        // Another kind keeps the rest.
        let w = wanted(Some(&c), "push");
        assert_eq!((name(Some(&w)), w.after), ("push", Some(5.12)));
    }

    #[test]
    fn what_has_no_word_is_told() {
        let of = |t: &str| read_pptx(&Xml::parse(&slide(t)).unwrap(), &|_| None);
        let c = of("<mc:AlternateContent><mc:Choice><p:transition><p14:flythrough/></p:transition></mc:Choice><mc:Fallback><p:transition><p:push dir=\"u\"/></p:transition></mc:Fallback></mc:AlternateContent>").unwrap();
        assert!(c.lost && c.sub == "fromBottom" && name(Some(&c)) == "push");
        assert_eq!(of("<p:transition spd=\"med\" advClick=\"1\"/>"), None);
        assert!(!fits_pptx(&Change { kind: "snakeWipe".into(), ..Change::default() }) && fits_pptx(&wanted(None, "zoom")));
    }
}
