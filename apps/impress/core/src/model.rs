//! The deck model the plugin stores: the SDK [`Slide`] (layout + text fields,
//! written to `.odp` by the SDK codec) plus what the SDK model has no room
//! for: freely placed **elements** (pictures, tables, text boxes, shapes) and
//! the slide's **picture side** (an image layout that moves the layout text
//! into one half of the slide).
//!
//! Geometry is the editor's logical 640 × 360 px page, the same unit
//! `odp_spec` uses, so the stage, the `.odp`, the `.pptx` and the PDF agree.
//! Elements are painted in array order (later ones on top), above the
//! layout's text, except those marked `behind`, which sit between the slide
//! background and the layout text (a full-bleed picture under a title).

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use lite_compat::errors::AppError;
use lite_compat::odp;
use lite_compat::odp_spec::{self as spec, Palette};
use lite_compat::odp::Slide;

use crate::foreign::{self, More, SlideMore};

pub const MAX_SLIDES: usize = 2_000;
pub const MAX_TEXT_LEN: usize = 10_000;
pub const MAX_ELEMENTS: usize = 60;
pub const MAX_TABLE_ROWS: usize = 30;
pub const MAX_TABLE_COLS: usize = 12;
pub const MAX_CELL_LEN: usize = 2_000;

pub const PAGE_W: f64 = 640.0;
pub const PAGE_H: f64 = 360.0;

pub const KINDS: &[&str] = &["image", "text", "table", "shape"];
pub const SHAPES: &[&str] = &["rect", "ellipse", "line", "arrow"];
pub const SIDES: &[&str] = &["none", "left", "right"];
/// Colour tokens an element may name instead of a `#rrggbb` value. `auto`
/// is the layout's text colour (ink on light slides, white on dark ones).
pub const COLOR_TOKENS: &[&str] = &["auto", "none", "accent", "ink", "body", "light", "onDark", "darkA", "darkB"];

/// One slide as the plugin stores it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DeckSlide {
    #[serde(flatten)]
    pub base: Slide,
    /// `left` / `right`: the slide is a picture layout, the layout's text is
    /// set in the other half (see [`side_box`]). `none` (default) otherwise.
    #[serde(default = "default_side", skip_serializing_if = "is_no_side")]
    pub image_side: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub elements: Vec<Element>,
    /// A slide of another program's deck: what it stands on (see [`crate::foreign`]).
    #[serde(skip)]
    pub more: Option<Arc<SlideMore>>,
}

fn default_side() -> String {
    "none".into()
}

fn is_no_side(s: &String) -> bool {
    s.is_empty() || s == "none"
}

fn yes() -> bool {
    true
}

fn is_true(b: &bool) -> bool {
    *b
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn is_zero(f: &f64) -> bool {
    *f == 0.0
}

/// A freely placed object on a slide.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Element {
    #[serde(default)]
    pub id: String,
    /// `image`, `text`, `table` or `shape`.
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub x: f64,
    #[serde(default)]
    pub y: f64,
    /// Width/height. Lines and arrows run from (x, y) to (x + w, y + h), so
    /// theirs may be negative; every other kind is at least 4 px.
    #[serde(default)]
    pub w: f64,
    #[serde(default)]
    pub h: f64,
    /// Painted under the layout's text (over the slide background).
    #[serde(default, skip_serializing_if = "is_false")]
    pub behind: bool,

    // Picture
    /// `media:<id>`: a picture stored with the deck (`presentation_media`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub src: String,
    /// `contain` (default: the whole picture, letterboxed) or `cover` (fills
    /// the box, cropped).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub fit: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub alt: String,

    // Text box (and a label inside a rectangle or ellipse)
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// Type size in px of the 640 px page (text 20, table 14 by default).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub size: f64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub color: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub bold: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub italic: bool,
    /// `left`, `center`, `right`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub align: String,
    /// `top`, `middle`, `bottom`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub valign: String,

    // Shape
    /// `rect`, `ellipse`, `line`, `arrow`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub shape: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub fill: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub stroke: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub stroke_width: f64,

    // Table
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rows: Vec<Vec<String>>,
    /// The first row is a header row (theme accent). Default true.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub header: bool,
    /// What an object of another program has beyond these fields.
    #[serde(skip)]
    pub more: Option<Arc<More>>,
}

impl Default for Element {
    fn default() -> Self {
        Element {
            id: String::new(),
            kind: String::new(),
            x: 0.0,
            y: 0.0,
            w: 0.0,
            h: 0.0,
            behind: false,
            src: String::new(),
            fit: String::new(),
            alt: String::new(),
            text: String::new(),
            size: 0.0,
            color: String::new(),
            bold: false,
            italic: false,
            align: String::new(),
            valign: String::new(),
            shape: String::new(),
            fill: String::new(),
            stroke: String::new(),
            stroke_width: 0.0,
            rows: Vec::new(),
            header: true,
            more: None,
        }
    }
}

impl DeckSlide {
    pub fn from_base(base: Slide) -> Self {
        DeckSlide { base, image_side: default_side(), elements: Vec::new(), more: None }
    }

    /// A blank slide of the default layout (what `{}` deserialises to).
    pub fn blank() -> Self {
        serde_json::from_value(serde_json::json!({})).expect("an empty slide deserialises")
    }

    pub fn is_line(e: &Element) -> bool {
        e.kind == "shape" && (e.shape == "line" || e.shape == "arrow")
    }
}

/* ── canonical form ─────────────────────────────────────────── */

fn clean_choice(v: &str, allowed: &[&str], default: &str) -> String {
    let t = v.trim().to_ascii_lowercase();
    allowed.iter().find(|a| a.to_ascii_lowercase() == t).map(|a| a.to_string()).unwrap_or_else(|| default.to_string())
}

/// A colour as stored: a known token or `#rrggbb` (a `#rgb` is expanded);
/// anything else becomes `default`.
pub fn clean_color(v: &str, default: &str) -> String {
    let t = v.trim();
    if t.is_empty() {
        return default.into();
    }
    if let Some(tok) = COLOR_TOKENS.iter().find(|k| k.eq_ignore_ascii_case(t)) {
        return tok.to_string();
    }
    let hex = t.trim_start_matches('#');
    if hex.chars().all(|c| c.is_ascii_hexdigit()) {
        match hex.len() {
            6 => return format!("#{}", hex.to_ascii_lowercase()),
            3 => {
                let mut s = String::from("#");
                for c in hex.chars() {
                    s.push(c.to_ascii_lowercase());
                    s.push(c.to_ascii_lowercase());
                }
                return s;
            }
            _ => {}
        }
    }
    default.into()
}

fn finite(v: f64, default: f64) -> f64 {
    if v.is_finite() { v } else { default }
}

fn clip(s: &str, max: usize) -> String {
    if s.chars().count() > max { s.chars().take(max).collect() } else { s.to_string() }
}

/// `media:<id>` with a plain id, or nothing.
pub fn clean_src(src: &str) -> String {
    let s = src.trim();
    match s.strip_prefix("media:") {
        Some(id) if !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') => s.to_string(),
        _ => String::new(),
    }
}

pub fn new_element_id() -> String {
    let id = uuid::Uuid::new_v4().simple().to_string();
    format!("e{}", &id[..10])
}

/// An element as stored, or `None` for an unknown kind.
pub fn canonical_element(e: Element) -> Option<Element> {
    if e.more.is_some() {
        let mut e = e;
        foreign::settle(&mut e);
        return Some(e);
    }
    let kind = e.kind.trim().to_ascii_lowercase();
    if !KINDS.contains(&kind.as_str()) {
        return None;
    }
    let mut out = Element { kind: kind.clone(), header: true, ..Default::default() };
    out.id = if !e.id.trim().is_empty() && e.id.len() <= 40 && e.id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        e.id.trim().to_string()
    } else {
        new_element_id()
    };
    out.behind = e.behind;
    let shape = if kind == "shape" { clean_choice(&e.shape, SHAPES, "rect") } else { String::new() };
    let line = shape == "line" || shape == "arrow";
    out.x = finite(e.x, 0.0).clamp(-PAGE_W, PAGE_W * 2.0);
    out.y = finite(e.y, 0.0).clamp(-PAGE_H, PAGE_H * 2.0);
    if line {
        out.w = finite(e.w, 120.0).clamp(-PAGE_W * 2.0, PAGE_W * 2.0);
        out.h = finite(e.h, 0.0).clamp(-PAGE_H * 2.0, PAGE_H * 2.0);
        if out.w.abs() < 1.0 && out.h.abs() < 1.0 {
            out.w = 120.0;
        }
    } else {
        let (dw, dh) = match kind.as_str() {
            "table" => (360.0, 160.0),
            "text" => (280.0, 60.0),
            _ => (200.0, 140.0),
        };
        out.w = finite(if e.w == 0.0 { dw } else { e.w }, dw).clamp(4.0, PAGE_W * 2.0);
        out.h = finite(if e.h == 0.0 { dh } else { e.h }, dh).clamp(4.0, PAGE_H * 2.0);
    }
    match kind.as_str() {
        "image" => {
            out.src = clean_src(&e.src);
            out.fit = clean_choice(&e.fit, &["contain", "cover"], "contain");
            out.alt = clip(e.alt.trim(), 500);
        }
        "text" => {
            out.text = clip(&e.text, MAX_TEXT_LEN);
            out.size = finite(if e.size == 0.0 { 20.0 } else { e.size }, 20.0).clamp(6.0, 160.0);
            out.color = clean_color(&e.color, "auto");
            out.bold = e.bold;
            out.italic = e.italic;
            out.align = clean_choice(&e.align, &["left", "center", "right"], "left");
            out.valign = clean_choice(&e.valign, &["top", "middle", "bottom"], "top");
            out.fill = clean_color(&e.fill, "none");
        }
        "table" => {
            let rows: Vec<Vec<String>> = e
                .rows
                .iter()
                .take(MAX_TABLE_ROWS)
                .map(|r| r.iter().take(MAX_TABLE_COLS).map(|c| clip(c, MAX_CELL_LEN)).collect())
                .collect();
            let cols = rows.iter().map(Vec::len).max().unwrap_or(0).max(1);
            // Every row as wide as the widest: the writers draw a grid.
            let mut rows: Vec<Vec<String>> = rows
                .into_iter()
                .map(|mut r| {
                    r.resize(cols, String::new());
                    r
                })
                .collect();
            if rows.is_empty() {
                rows = vec![vec![String::new(); 2]; 2];
            }
            out.rows = rows;
            out.header = e.header;
            out.size = finite(if e.size == 0.0 { 14.0 } else { e.size }, 14.0).clamp(6.0, 60.0);
        }
        _ => {
            out.shape = shape;
            out.fill = clean_color(&e.fill, if line { "none" } else { "accent" });
            out.stroke = clean_color(&e.stroke, if line { "accent" } else { "none" });
            out.stroke_width = finite(if e.stroke_width == 0.0 { 2.0 } else { e.stroke_width }, 2.0).clamp(0.5, 24.0);
            if !line {
                out.text = clip(&e.text, MAX_TEXT_LEN);
                if !out.text.is_empty() {
                    out.size = finite(if e.size == 0.0 { 18.0 } else { e.size }, 18.0).clamp(6.0, 160.0);
                    out.color = clean_color(&e.color, "light");
                    out.bold = e.bold;
                    out.align = clean_choice(&e.align, &["left", "center", "right"], "center");
                }
            }
        }
    }
    Some(out)
}

/// A slide as it is stored: a known layout ("content" otherwise), the
/// animation fields at their canonical values, the shrink scale within what
/// the writer accepts, a known picture side and canonical elements.
pub fn canonical_slide(s: DeckSlide) -> DeckSlide {
    let b = s.base;
    let fit = if b.fit.is_finite() { b.fit.clamp(spec::MIN_FIT, 1.0) } else { 1.0 };
    let base = Slide {
        layout: odp::normalize_layout(&b.layout),
        transition: odp::normalize_transition(&b.transition),
        reveal: odp::normalize_reveal(&b.reveal),
        fit,
        ..b
    };
    let mut seen = std::collections::HashSet::new();
    let most = if s.more.is_some() { usize::MAX } else { MAX_ELEMENTS };
    let elements = s
        .elements
        .into_iter()
        .take(most)
        .filter_map(canonical_element)
        .map(|mut e| {
            if !seen.insert(e.id.clone()) {
                e.id = new_element_id();
                seen.insert(e.id.clone());
            }
            e
        })
        .collect();
    DeckSlide { base, image_side: clean_choice(&s.image_side, SIDES, "none"), elements, more: s.more }
}

/// Stored slides JSON → canonical slides (a damaged value reads as empty).
pub fn parse_slides(json: &str) -> Vec<DeckSlide> {
    if json.trim().is_empty() {
        return Vec::new();
    }
    serde_json::from_str::<Vec<DeckSlide>>(json)
        .unwrap_or_default()
        .into_iter()
        .take(MAX_SLIDES)
        .map(canonical_slide)
        .collect()
}

pub fn validate_slides(slides: &[DeckSlide]) -> Result<(), AppError> {
    if slides.len() > MAX_SLIDES {
        return Err(AppError::BadRequest(format!("Too many slides (max {MAX_SLIDES})")));
    }
    for s in slides {
        let b = &s.base;
        let text = [&b.title, &b.subtitle, &b.body, &b.attribution, &b.notes];
        if text.iter().any(|t| t.chars().count() > MAX_TEXT_LEN)
            || b.bullets.iter().chain(b.columns.iter().flatten()).any(|t| t.chars().count() > MAX_TEXT_LEN)
        {
            return Err(AppError::BadRequest(format!("Slide text is too long (max {MAX_TEXT_LEN} chars)")));
        }
        if s.more.is_none() && s.elements.len() > MAX_ELEMENTS {
            return Err(AppError::BadRequest(format!("Too many objects on one slide (max {MAX_ELEMENTS})")));
        }
    }
    Ok(())
}

/// Every `media:<id>` the slides reference.
pub fn media_ids(slides: &[DeckSlide]) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for s in slides {
        for e in &s.elements {
            if let Some(id) = e.src.strip_prefix("media:") {
                if !ids.iter().any(|i| i == id) {
                    ids.push(id.to_string());
                }
            }
        }
    }
    ids
}

/* ── geometry shared by the writers (mirrored in web/elements.js) ── */

/// Where a layout box goes on a picture slide: the layout's content area
/// (x 52 … 588) is mapped into the half the picture leaves free. Rules keep
/// their width.
pub fn side_box(side: &str, x: f64, w: f64, keep_width: bool) -> (f64, f64) {
    let off = match side {
        "left" => PAGE_W / 2.0,
        "right" => 0.0,
        _ => return (x, w),
    };
    let s = (PAGE_W / 2.0 - 56.0) / 536.0;
    (off + 28.0 + (x - 52.0) * s, if keep_width { w } else { w * s })
}

/// The box a placement preset gives a picture: `full` (whole slide, under
/// the text), `left` / `right` (that half: a picture layout), `center`.
pub fn placement_box(placement: &str) -> Option<(f64, f64, f64, f64, bool, &'static str, &'static str)> {
    // (x, y, w, h, behind, fit, side)
    Some(match placement {
        "full" | "background" => (0.0, 0.0, PAGE_W, PAGE_H, true, "cover", "none"),
        "left" => (0.0, 0.0, PAGE_W / 2.0, PAGE_H, false, "cover", "left"),
        "right" => (PAGE_W / 2.0, 0.0, PAGE_W / 2.0, PAGE_H, false, "cover", "right"),
        "center" => (120.0, 50.0, 400.0, 260.0, false, "contain", "none"),
        _ => return None,
    })
}

/* ── colours ────────────────────────────────────────────────── */

fn parse_hex(c: &str) -> (f64, f64, f64) {
    let h = c.trim_start_matches('#');
    let v = |i: usize| u8::from_str_radix(h.get(i..i + 2).unwrap_or("00"), 16).unwrap_or(0) as f64;
    (v(0), v(2), v(4))
}

/// `a` mixed into `b` by `t` (0 = b, 1 = a), as `#rrggbb`.
pub fn mix(a: &str, b: &str, t: f64) -> String {
    let (ar, ag, ab) = parse_hex(a);
    let (br, bg, bb) = parse_hex(b);
    let m = |x: f64, y: f64| (x * t + y * (1.0 - t)).round().clamp(0.0, 255.0) as u8;
    format!("#{:02x}{:02x}{:02x}", m(ar, br), m(ag, bg), m(ab, bb))
}

/// A stored colour against a palette: `None` for `none`.
pub fn resolve_color(token: &str, p: &Palette, dark: bool) -> Option<String> {
    Some(match token {
        "none" | "" => return None,
        "auto" => if dark { p.on_dark.clone() } else { p.ink.clone() },
        "accent" => p.accent.clone(),
        "ink" => p.ink.clone(),
        "body" => p.body.clone(),
        "light" => p.light.clone(),
        "onDark" => p.on_dark.clone(),
        "darkA" => p.dark_a.clone(),
        "darkB" => p.dark_b.clone(),
        hex if hex.starts_with('#') && hex.len() == 7 => hex.to_string(),
        _ => p.accent.clone(),
    })
}

/// The colours a table takes from its slide.
pub struct TableColors {
    pub head_fill: String,
    pub head_text: String,
    pub text: String,
    pub fill: String,
    pub band: String,
    pub line: String,
}

pub fn table_colors(p: &Palette, dark: bool) -> TableColors {
    let base = if dark { p.dark_a.clone() } else { p.light.clone() };
    let text = if dark { p.on_dark.clone() } else { p.ink.clone() };
    TableColors {
        head_fill: p.accent.clone(),
        head_text: "#ffffff".into(),
        fill: base.clone(),
        band: mix(&p.accent, &base, if dark { 0.18 } else { 0.07 }),
        line: mix(&text, &base, 0.18),
        text,
    }
}

/* ── loose JSON from the model (tools) ──────────────────────── */

pub fn str_field(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

pub fn num_field(v: Option<&Value>) -> Option<f64> {
    match v? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().trim_end_matches("px").parse().ok(),
        _ => None,
    }
}

pub fn bool_field(v: Option<&Value>) -> Option<bool> {
    match v? {
        Value::Bool(b) => Some(*b),
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "yes" | "1" => Some(true),
            "false" | "no" | "0" => Some(false),
            _ => None,
        },
        Value::Number(n) => Some(n.as_f64().unwrap_or(0.0) != 0.0),
        _ => None,
    }
}

/// Table rows from whatever the model sent: an array of arrays, an array of
/// strings (one cell each, or `a | b | c`), or a markdown-ish table string.
pub fn coerce_rows(v: &Value) -> Vec<Vec<String>> {
    let split_line = |line: &str| -> Vec<String> {
        let l = line.trim().trim_matches('|');
        l.split('|').map(|c| c.trim().to_string()).collect()
    };
    match v {
        Value::Array(rows) => rows
            .iter()
            .map(|r| match r {
                Value::Array(cells) => cells.iter().map(str_field).collect(),
                Value::String(s) if s.contains('|') => split_line(s),
                other => vec![str_field(other)],
            })
            .collect(),
        Value::String(s) => s
            .lines()
            .filter(|l| !l.trim().is_empty())
            // Markdown separator rows (`|---|:--:|`).
            .filter(|l| !l.trim().trim_matches('|').chars().all(|c| matches!(c, '-' | ':' | '|' | ' ')))
            .map(split_line)
            .collect(),
        _ => Vec::new(),
    }
}

/// Apply the fields present in `v` onto an element (a patch: absent keys
/// keep their value).
pub fn patch_element(e: &mut Element, v: &Value) {
    let Some(o) = v.as_object() else { return };
    let s = |k: &str| o.get(k).map(str_field);
    if let Some(k) = s("kind") {
        e.kind = k;
    }
    if let Some(k) = s("shape") {
        e.shape = k;
    }
    for (key, slot) in [("x", &mut e.x), ("y", &mut e.y), ("w", &mut e.w), ("h", &mut e.h), ("size", &mut e.size), ("stroke_width", &mut e.stroke_width)] {
        if let Some(n) = num_field(o.get(key)) {
            *slot = n;
        }
    }
    if let Some(n) = num_field(o.get("width")) {
        e.w = n;
    }
    if let Some(n) = num_field(o.get("height")) {
        e.h = n;
    }
    for (key, slot) in [
        ("text", &mut e.text),
        ("color", &mut e.color),
        ("align", &mut e.align),
        ("valign", &mut e.valign),
        ("fill", &mut e.fill),
        ("stroke", &mut e.stroke),
        ("fit", &mut e.fit),
        ("alt", &mut e.alt),
        ("src", &mut e.src),
    ] {
        if let Some(v) = s(key) {
            *slot = v;
        }
    }
    for (key, slot) in [("bold", &mut e.bold), ("italic", &mut e.italic), ("behind", &mut e.behind), ("header", &mut e.header)] {
        if let Some(b) = bool_field(o.get(key)) {
            *slot = b;
        }
    }
    if let Some(r) = o.get("rows") {
        e.rows = coerce_rows(r);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn slide(v: Value) -> DeckSlide {
        serde_json::from_value(v).expect("a slide")
    }

    #[test]
    fn plain_sdk_slides_still_read_and_write_unchanged() {
        let s = canonical_slide(slide(json!({ "layout": "Two-Column", "transition": "", "reveal": "x", "fit": 0.1 })));
        assert_eq!((s.base.layout.as_str(), s.base.transition.as_str(), s.base.reveal.as_str(), s.base.fit), ("two-column", "none", "all", 0.4));
        let out = serde_json::to_value(&s).unwrap();
        assert!(out.get("elements").is_none() && out.get("image_side").is_none(), "{out}");
        // And an SDK Slide reads the stored form back.
        let back: Slide = serde_json::from_value(out).unwrap();
        assert_eq!(back.layout, "two-column");
    }

    #[test]
    fn elements_are_canonical() {
        let s = canonical_slide(slide(json!({
            "layout": "blank",
            "image_side": "LEFT",
            "elements": [
                { "kind": "image", "src": "media:abc-123", "x": 1, "y": 2, "w": 3, "h": 0 },
                { "kind": "image", "src": "https://evil.example/x.png" },
                { "kind": "video" },
                { "kind": "shape", "shape": "arrow", "w": 0, "h": 0 },
                { "kind": "table", "rows": [["a", "b", "c"], ["d"]] },
                { "id": "same", "kind": "text", "text": "Hi", "color": "#ABC" },
                { "id": "same", "kind": "text", "fill": "pink" }
            ]
        })));
        assert_eq!(s.image_side, "left");
        let e = &s.elements;
        assert_eq!(e.len(), 6, "the unknown kind is dropped");
        assert_eq!((e[0].w, e[0].h, e[0].fit.as_str()), (4.0, 140.0, "contain"));
        assert_eq!(e[1].src, "", "only stored media");
        assert_eq!((e[2].shape.as_str(), e[2].w, e[2].stroke.as_str(), e[2].fill.as_str()), ("arrow", 120.0, "accent", "none"));
        assert_eq!(e[3].rows, vec![vec!["a", "b", "c"], vec!["d", "", ""]]);
        assert!(e[3].header);
        assert_eq!((e[4].color.as_str(), e[4].size), ("#aabbcc", 20.0));
        assert_ne!(e[4].id, e[5].id, "ids are unique on a slide");
        assert_eq!(e[5].fill, "none");
    }

    #[test]
    fn header_false_round_trips() {
        let s = canonical_slide(slide(json!({ "elements": [{ "kind": "table", "header": false, "rows": [["x"]] }] })));
        let v = serde_json::to_value(&s).unwrap();
        assert_eq!(v["elements"][0]["header"], json!(false));
        let back = canonical_slide(serde_json::from_value(v).unwrap());
        assert!(!back.elements[0].header);
    }

    #[test]
    fn rows_from_loose_json() {
        assert_eq!(coerce_rows(&json!("| A | B |\n|---|---|\n| 1 | 2 |")), vec![vec!["A", "B"], vec!["1", "2"]]);
        assert_eq!(coerce_rows(&json!(["a | b", ["c", 4]])), vec![vec!["a", "b"], vec!["c", "4"]]);
    }

    #[test]
    fn side_boxes_fit_the_free_half() {
        let (x, w) = side_box("left", 52.0, 536.0, false);
        assert!((x - 348.0).abs() < 1e-9 && (x + w - 612.0).abs() < 1e-9, "{x} {w}");
        let (x, w) = side_box("right", 52.0, 536.0, false);
        assert!((x - 28.0).abs() < 1e-9 && (x + w - 292.0).abs() < 1e-9);
        assert_eq!(side_box("none", 52.0, 536.0, false), (52.0, 536.0));
        assert_eq!(side_box("left", 52.0, 46.0, true).1, 46.0);
    }

    #[test]
    fn colours() {
        assert_eq!(mix("#ffffff", "#000000", 0.5), "#808080");
        let p = spec::palette("aurora");
        assert_eq!(resolve_color("auto", &p, true).unwrap(), p.on_dark);
        assert_eq!(resolve_color("none", &p, false), None);
        assert_eq!(clean_color("bogus", "auto"), "auto");
    }
}
