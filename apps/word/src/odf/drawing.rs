//! Shapes, lines, freeforms, groups and diagrams as OpenDocument drawings, and what a
//! drawing's own outline and turn are when it is read.

use std::fmt::Write;

use lite_office::xml::escape;
use wordcraft_doc::fill::Fill;
use wordcraft_doc::freeform::{FreePath, Freeform};
use wordcraft_doc::graphic::{Graphic, GraphicItem, PathSeg, TextAlign};
use wordcraft_doc::para::{Anchor, Float, FloatAlign, InlineObject, Paragraph, ShapeKind, Wrap};
use wordcraft_doc::props::{Align, CharProps, Rgb, TextColor};
use wordcraft_doc::Block;

use super::props::{cm, hex, length};
use super::write::Gen;

/// The coordinates outlines are written in.
const FULL: f32 = 21600.0;

/// The boxes whose text belongs to an object: a shape's, those of a group's members.
pub fn stories(o: &InlineObject) -> Vec<u32> {
    match o {
        InlineObject::Shape { story: Some(s), .. } => vec![*s],
        InlineObject::Group { children, .. } => children.iter().flat_map(|c| stories(&c.obj)).collect(),
        _ => Vec::new(),
    }
}

/// The boxes of two objects that are the same one, by twos.
pub fn pairs(a: &InlineObject, b: &InlineObject) -> Vec<(u32, u32)> {
    let (a, b) = (stories(a), stories(b));
    if a.len() == b.len() { a.into_iter().zip(b).collect() } else { Vec::new() }
}

/// The text of a diagram's label as it goes into a file without diagrams.
pub fn label(text: &str) -> String {
    text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>().trim().to_string()
}

/// All the labels of an object.
pub fn labels(o: &InlineObject) -> Vec<String> {
    match o {
        InlineObject::Graphic { graphic, .. } => graphic.items.iter().filter_map(|i| if let GraphicItem::Text { text, .. } = i { Some(label(text)) } else { None }).filter(|l| !l.is_empty()).collect(),
        InlineObject::Group { children, .. } => children.iter().flat_map(|c| labels(&c.obj)).collect(),
        _ => Vec::new(),
    }
}

/// How an object stands to the text around it, as attributes of its style.
pub fn place(f: &Float) -> String {
    if f.wrap == Wrap::Inline {
        return " style:vertical-pos=\"middle\" style:vertical-rel=\"line\"".into();
    }
    let wrap = match f.wrap {
        Wrap::TopAndBottom => "style:wrap=\"none\"",
        Wrap::BehindText => "style:wrap=\"run-through\" style:run-through=\"background\"",
        Wrap::InFrontOfText => "style:wrap=\"run-through\" style:run-through=\"foreground\"",
        _ => "style:wrap=\"parallel\"",
    };
    let (h, v) = (
        match f.h_align {
            None => "from-left",
            Some(FloatAlign::Center) => "center",
            Some(FloatAlign::End) => "right",
            Some(FloatAlign::Outside) => "outside",
            Some(FloatAlign::Inside) => "inside",
            _ => "left",
        },
        match f.v_align {
            None => "from-top",
            Some(FloatAlign::Center) => "middle",
            Some(FloatAlign::End | FloatAlign::Outside) => "bottom",
            _ => "top",
        },
    );
    let h_rel = match f.h_rel {
        Anchor::Margin => "page-content",
        Anchor::Page => "page",
        Anchor::LeftMargin => "page-start-margin",
        Anchor::RightMargin => "page-end-margin",
        _ => "paragraph",
    };
    let v_rel = match f.v_rel {
        Anchor::Margin => "page-content",
        Anchor::Page | Anchor::TopMargin | Anchor::BottomMargin => "page",
        _ => "paragraph",
    };
    let mut s = format!(" {wrap} style:horizontal-pos=\"{h}\" style:horizontal-rel=\"{h_rel}\" style:vertical-pos=\"{v}\" style:vertical-rel=\"{v_rel}\"");
    for (k, d) in [("left", f.dist), ("right", f.dist), ("top", f.dist_top), ("bottom", f.dist_bottom)] {
        if d > 0.0 {
            let _ = write!(s, " fo:margin-{k}=\"{}\"", cm(d));
        }
    }
    s
}

/// Place and size; turned about the middle by `rot` degrees, clockwise. `free`: not in a line.
fn spot([x, y, w, h]: [f32; 4], rot: f32, free: bool) -> String {
    let size = format!(" svg:width=\"{}\" svg:height=\"{}\"", cm(w), cm(h));
    if rot != 0.0 {
        let (s, c) = (-rot.to_radians()).sin_cos();
        let (mx, my) = (w / 2.0, h / 2.0);
        // Where the corner goes when the shape turns about it: the middle stays.
        let to = (x + mx - (mx * c + my * s), y + my - (my * c - mx * s));
        return format!("{size} draw:transform=\"rotate ({:.7}) translate ({} {})\"", -rot.to_radians(), cm(to.0), cm(to.1));
    }
    if free {
        format!(" svg:x=\"{}\" svg:y=\"{}\"{size}", cm(x), cm(y))
    } else {
        size
    }
}

/// `draw:transform` of an object `w` by `h`: its corner before the turn and the turn, in
/// degrees clockwise. `None` for one that is skewed or scaled.
pub fn unturned(t: &str, w: f32, h: f32) -> Option<(f32, f32, f32)> {
    // x' = a x + b y + e, y' = -b x + a y + f.
    let (mut a, mut b, mut e, mut f) = (1.0f32, 0.0f32, 0.0f32, 0.0f32);
    for part in t.split(')').filter(|p| !p.trim().is_empty()) {
        let (name, args) = part.split_once('(')?;
        let mut args = args.split([' ', ',']).filter(|v| !v.is_empty());
        match name.trim_matches([' ', ',']) {
            "rotate" => {
                let (s, c) = args.next()?.parse::<f32>().ok().filter(|v| v.is_finite())?.sin_cos();
                (a, b, e, f) = (a * c - b * s, a * s + b * c, e * c + f * s, f * c - e * s);
            }
            "translate" => (e, f) = (e + length(args.next()?)?, f + args.next().map_or(Some(0.0), length)?),
            _ => return None,
        }
    }
    let (mx, my) = (w / 2.0, h / 2.0);
    let turn = (-b.atan2(a).to_degrees()).rem_euclid(360.0);
    let turn = if (turn - turn.round()).abs() < 0.02 { turn.round() % 360.0 } else { turn };
    Some((a * mx + b * my + e - mx, a * my - b * mx + f - my, turn))
}

/// The paths of an outline: SVG's language, or with `odf` that of a shape's own geometry
/// (`N` starts another path, `F` has none filled). `None` when it says more than is known here.
pub fn outline(d: &str, view: &str, odf: bool) -> Option<Freeform> {
    let v: Vec<f32> = view.split([' ', ',']).filter(|w| !w.is_empty()).map_while(|w| w.parse().ok()).collect();
    let [x0, y0, w, h] = v[..] else { return None };
    if d.len() > 1 << 20 || !(w > 0.0 && h > 0.0) {
        return None;
    }
    let mut out = Freeform { w, h, ..Freeform::default() };
    let b = d.as_bytes();
    let (mut i, mut cmd) = (0, 0u8);
    let (mut at, mut start) = ([0.0f32; 2], [0.0f32; 2]);
    let mut cur = FreePath::default();
    fn end(cur: &mut FreePath, out: &mut Freeform) {
        let p = std::mem::take(cur);
        if p.pts.len() > 1 {
            out.paths.push(p);
        }
    }
    loop {
        while i < b.len() && (b[i].is_ascii_whitespace() || b[i] == b',') {
            i += 1;
        }
        if i >= b.len() {
            break;
        }
        if b[i].is_ascii_alphabetic() {
            cmd = b[i];
            i += 1;
            match cmd {
                b'Z' | b'z' => {
                    cur.closed = true;
                    end(&mut cur, &mut out);
                    (at, cmd) = (start, 0);
                }
                b'N' | b'F' | b'S' if odf => {
                    if cmd == b'N' {
                        end(&mut cur, &mut out);
                    }
                    cmd = 0;
                }
                b'M' | b'L' | b'C' => {}
                b'm' | b'l' | b'c' | b'H' | b'h' | b'V' | b'v' if !odf => {}
                _ => return None,
            }
            continue;
        }
        let mut num = || -> Option<f32> {
            while i < b.len() && (b[i].is_ascii_whitespace() || b[i] == b',') {
                i += 1;
            }
            let from = i;
            let mut dot = false;
            while i < b.len() {
                match b[i] {
                    b'+' | b'-' if i == from || matches!(b[i - 1], b'e' | b'E') => {}
                    b'.' if !dot => dot = true,
                    b'e' | b'E' if i > from => dot = true,
                    b'0'..=b'9' => {}
                    _ => break,
                }
                i += 1;
            }
            d.get(from..i)?.parse::<f32>().ok().filter(|v| v.is_finite())
        };
        let rel = if cmd.is_ascii_lowercase() { at } else { [0.0; 2] };
        let put = |p: [f32; 2]| [p[0] - x0, p[1] - y0];
        if cur.pts.is_empty() && !matches!(cmd, b'M' | b'm') {
            cur.pts.push(put(at));
        }
        match cmd.to_ascii_uppercase() {
            b'M' => {
                end(&mut cur, &mut out);
                at = [rel[0] + num()?, rel[1] + num()?];
                start = at;
                cur.pts.push(put(at));
                // What follows without a letter are lines.
                cmd = if cmd == b'm' { b'l' } else { b'L' };
                continue;
            }
            b'L' => at = [rel[0] + num()?, rel[1] + num()?],
            b'H' => at[0] = rel[0] + num()?,
            b'V' => at[1] = rel[1] + num()?,
            b'C' => {
                let mut p = [at, [0.0; 2], [0.0; 2], [0.0; 2]];
                for q in &mut p[1..] {
                    *q = [rel[0] + num()?, rel[1] + num()?];
                }
                for k in 1..12 {
                    let t = k as f32 / 12.0;
                    let u = 1.0 - t;
                    let f = |n: usize| u * u * u * p[0][n] + 3.0 * u * u * t * p[1][n] + 3.0 * u * t * t * p[2][n] + t * t * t * p[3][n];
                    cur.pts.push(put([f(0), f(1)]));
                }
                at = p[3];
            }
            _ => return None,
        }
        cur.pts.push(put(at));
        if out.paths.len() > 256 {
            return None;
        }
    }
    end(&mut cur, &mut out);
    (!out.paths.is_empty()).then(|| out.sanitized())
}

/// The points of `draw:polygon` and `draw:polyline`.
pub fn polygon(points: &str, view: &str, closed: bool) -> Option<Freeform> {
    outline(&format!("M {points}{}", if closed { " Z" } else { "" }), view, false)
}

/// The name and the outline of a shape, in coordinates of [`FULL`].
fn geometry(kind: ShapeKind, w: f32, h: f32, corner: Option<u32>, free: Option<&Freeform>) -> (&'static str, String) {
    let name = match kind {
        ShapeKind::RoundedRectangle => "round-rectangle",
        ShapeKind::Ellipse => "ellipse",
        ShapeKind::FlowchartOr => "flowchart-or",
        ShapeKind::Triangle => "isosceles-triangle",
        ShapeKind::RightTriangle => "right-triangle",
        ShapeKind::Diamond => "diamond",
        ShapeKind::Arrow => "right-arrow",
        ShapeKind::ArrowLeft => "left-arrow",
        ShapeKind::ArrowUp => "up-arrow",
        ShapeKind::ArrowDown => "down-arrow",
        ShapeKind::Star => "star5",
        ShapeKind::Heart => "heart",
        ShapeKind::Freeform | ShapeKind::ElbowConnector | ShapeKind::CurvedConnector => "non-primitive",
        _ => "rectangle",
    };
    let n = |v: f32| (if v.is_finite() { v * FULL } else { 0.0 }).round() as i32;
    let mut d = String::new();
    if let Some(f) = free {
        let (fw, fh) = (if f.w > 0.0 { f.w } else { w.max(0.01) }, if f.h > 0.0 { f.h } else { h.max(0.01) });
        for p in f.paths.iter().filter(|p| p.pts.len() > 1) {
            for (i, q) in p.pts.iter().enumerate() {
                let _ = write!(d, "{}{} {} ", ["M ", "L ", ""][i.min(2)], n(q[0] / fw), n(q[1] / fh));
            }
            d.push_str(if p.closed { "Z N " } else { "F N " });
        }
        return (name, d.trim_end().to_string());
    }
    let d = match kind {
        ShapeKind::Ellipse => "U 10800 10800 10800 10800 0 360 Z N".into(),
        ShapeKind::FlowchartOr => "U 10800 10800 10800 10800 0 360 Z N M 0 10800 L 21600 10800 N M 10800 0 L 10800 21600 N".into(),
        ShapeKind::ElbowConnector => "M 0 0 L 10800 0 10800 21600 21600 21600 F N".into(),
        ShapeKind::CurvedConnector => "M 0 0 C 10800 0 10800 21600 21600 21600 F N".into(),
        _ => match wordcraft_doc::wrap::shape_outline(kind, w, h, corner) {
            Some(p) => {
                for (i, q) in p.iter().enumerate() {
                    let _ = write!(d, "{}{} {} ", ["M ", "L ", ""][i.min(2)], n(q.0), n(q.1));
                }
                d + "Z N"
            }
            None => "M 0 0 L 21600 0 21600 21600 0 21600 Z N".into(),
        },
    };
    (name, d)
}

fn described(alt: &str) -> String {
    if alt.is_empty() { String::new() } else { format!("<svg:desc>{}</svg:desc>", escape(alt)) }
}

/// Fill and outline.
struct Look<'a> {
    fill: Option<&'a Fill>,
    stroke: Option<Rgb>,
    width: f32,
    alpha: f32,
}

/// Where a drawing goes: the anchor and the depth of one in the text, nothing for a member
/// of a group; its place on the page.
struct At<'a> {
    anchor: &'a str,
    place: &'a str,
    rect: [f32; 4],
    float: &'a Float,
    free: bool,
}

impl Gen<'_> {
    /// A shape, group or diagram; nothing for what is none.
    pub fn drawing(&mut self, o: &InlineObject) -> String {
        let Some((w, h, float)) = o.frame() else { return String::new() };
        let free = float.wrap != Wrap::Inline;
        let mut anchor = format!(" text:anchor-type=\"{}\"", if free { "char" } else { "as-char" });
        if free && float.z > 0 {
            let _ = write!(anchor, " draw:z-index=\"{}\"", float.z);
        }
        let place = place(float);
        let rect = if free { [float.x, float.y, w, h] } else { [0.0, 0.0, w, h] };
        self.drawn(o, &At { anchor: &anchor, place: &place, rect, float, free })
    }

    fn drawn(&mut self, o: &InlineObject, at: &At) -> String {
        match o {
            InlineObject::Shape { .. } => self.shape(o, at),
            InlineObject::Image { media, alt, .. } => self.image(media, alt, at),
            InlineObject::Group { canvas, .. } => {
                let mut all = String::new();
                if let Some(c) = canvas.as_ref().filter(|c| c.fill.is_some() || c.stroke.is_some()) {
                    let look = Look { fill: c.fill.as_ref(), stroke: c.stroke, width: c.stroke_width, alpha: 1.0 };
                    all.push_str(&self.outlined(&at.member(at.rect), &look, ("rectangle", geometry(ShapeKind::Rectangle, 1.0, 1.0, None, None).1), "", "", at.float));
                }
                let [x, y, w, h] = at.rect;
                let f = at.float;
                for (r, c) in o.group_rects(x, y, w, h) {
                    // Turned and mirrored with the group, about its middle.
                    let (mut r, mut own) = (r, c.frame().map(|c| c.2.clone()).unwrap_or_default());
                    if f.flip_h {
                        r[0] = 2.0 * x + w - r[0] - r[2];
                        (own.flip_h, own.rot) = (!own.flip_h, -own.rot);
                    }
                    if f.flip_v {
                        r[1] = 2.0 * y + h - r[1] - r[3];
                        (own.flip_v, own.rot) = (!own.flip_v, -own.rot);
                    }
                    if f.rot != 0.0 {
                        let (s, k) = f.rot.to_radians().sin_cos();
                        let (dx, dy) = (r[0] + r[2] / 2.0 - x - w / 2.0, r[1] + r[3] / 2.0 - y - h / 2.0);
                        r[0] = x + w / 2.0 + dx * k - dy * s - r[2] / 2.0;
                        r[1] = y + h / 2.0 + dx * s + dy * k - r[3] / 2.0;
                        own.rot = (own.rot + f.rot).rem_euclid(360.0);
                    }
                    let member = At { anchor: "", place: "", rect: r, float: &own, free: true };
                    all.push_str(&self.drawn(c, &member));
                }
                self.group(all, o.alt_text(), at)
            }
            InlineObject::Graphic { graphic, alt, .. } => {
                let all = self.items(graphic, at);
                self.group(all, alt, at)
            }
            _ => String::new(),
        }
    }

    fn group(&mut self, members: String, alt: &str, at: &At) -> String {
        if members.is_empty() {
            return String::new();
        }
        let style = if at.anchor.is_empty() { String::new() } else { format!(" draw:style-name=\"{}\"", self.style("graphic", "", &format!("<style:graphic-properties{}/>", at.place))) };
        format!("<draw:g{style}{}>{}{members}</draw:g>", at.anchor, described(alt))
    }

    fn image(&mut self, media: &str, alt: &str, at: &At) -> String {
        let Some(name) = self.picture(media) else { return String::new() };
        let style = self.style("graphic", " style:parent-style-name=\"Graphics\"", &format!("<style:graphic-properties{} fo:padding=\"0cm\" fo:border=\"none\"/>", at.place));
        format!(
            "<draw:frame draw:style-name=\"{style}\" draw:name=\"{}\"{}{}><draw:image xlink:href=\"{name}\" xlink:type=\"simple\" xlink:show=\"embed\" xlink:actuate=\"onLoad\"/>{}</draw:frame>",
            self.next("Image"),
            at.anchor,
            spot(at.rect, at.float.rot, at.free),
            described(alt)
        )
    }

    /// One shape with an outline of its own. `extra`: more of its style.
    fn outlined(&mut self, at: &At, look: &Look, geometry: (&str, String), body: &str, extra: &str, turned: &Float) -> String {
        let mut p = match look.stroke {
            Some(c) => format!(" draw:stroke=\"solid\" svg:stroke-width=\"{}\" svg:stroke-color=\"{}\"", cm(look.width.max(0.1)), hex(c)),
            None => " draw:stroke=\"none\"".into(),
        };
        if look.alpha < 1.0 {
            let _ = write!(p, " svg:stroke-opacity=\"{:.0}%\"", look.alpha * 100.0);
        }
        match look.fill {
            Some(f) => {
                let _ = write!(p, " draw:fill=\"solid\" draw:fill-color=\"{}\"", hex(f.main_color()));
                if let Fill::Solid { transparency, .. } = f {
                    if *transparency > 0.0 {
                        let _ = write!(p, " draw:opacity=\"{:.0}%\"", (1.0 - transparency) * 100.0);
                    }
                }
            }
            None => p.push_str(" draw:fill=\"none\""),
        }
        let style = self.style("graphic", "", &format!("<style:graphic-properties{p} draw:auto-grow-height=\"false\"{extra}{}/>", at.place));
        let name = self.next("Shape");
        let mirror = format!("{}{}", if turned.flip_h { " draw:mirror-horizontal=\"true\"" } else { "" }, if turned.flip_v { " draw:mirror-vertical=\"true\"" } else { "" });
        format!(
            "<draw:custom-shape draw:style-name=\"{style}\" draw:name=\"{name}\"{}{}>{}{body}<draw:enhanced-geometry svg:viewBox=\"0 0 21600 21600\"{mirror} draw:type=\"{}\" draw:enhanced-path=\"{}\"/></draw:custom-shape>",
            at.anchor,
            spot(at.rect, turned.rot, at.free),
            described(&turned.alt.text),
            geometry.0,
            geometry.1
        )
    }

    fn shape(&mut self, o: &InlineObject, at: &At) -> String {
        let InlineObject::Shape { kind, fill, stroke, stroke_width, story, freeform, extra, .. } = o else { return String::new() };
        let blocks = story.and_then(|s| self.doc.parts.get(&s)).map(|p| p.blocks.clone()).unwrap_or_default();
        let table = blocks.iter().any(|b| matches!(b.as_ref(), Block::Table(_)));
        let body = match story {
            Some(s) if self.within.contains(s) => return String::new(),
            Some(s) => {
                self.within.push(*s);
                let body: String = blocks.iter().map(|b| self.block(b)).collect();
                self.within.pop();
                body
            }
            None => String::new(),
        };
        // Tables stand only in frames; a frame does not turn, and in a group it has no border.
        if table || *kind == ShapeKind::TextBox && !at.anchor.is_empty() && at.float.rot == 0.0 {
            let border = stroke.map_or("none".into(), |c| format!("{:.2}pt solid {}", stroke_width.max(0.1), hex(c)));
            let fill = fill.as_ref().map_or(" draw:fill=\"none\"".into(), |f| format!(" draw:fill=\"solid\" draw:fill-color=\"{0}\" fo:background-color=\"{0}\"", hex(f.main_color())));
            let style = self.style("graphic", " style:parent-style-name=\"Frame\"", &format!("<style:graphic-properties{}{fill} fo:padding=\"0.15cm\" fo:border=\"{border}\"/>", at.place));
            return format!(
                "<draw:frame draw:style-name=\"{style}\" draw:name=\"{}\"{}{}><draw:text-box>{body}</draw:text-box>{}</draw:frame>",
                self.next("Frame"),
                at.anchor,
                spot(at.rect, 0.0, at.free),
                described(&at.float.alt.text)
            );
        }
        let look = Look { fill: fill.as_ref(), stroke: *stroke, width: *stroke_width, alpha: freeform.as_ref().map_or(1.0, |f| f.alpha) };
        if matches!(kind, ShapeKind::Line | ShapeKind::StraightConnector) {
            return self.line(at, &look, &body);
        }
        let [_, _, w, h] = at.rect;
        // Ink and lines are never filled, whatever they say.
        let open = matches!(kind, ShapeKind::ElbowConnector | ShapeKind::CurvedConnector) || freeform.as_ref().is_some_and(|f| f.ink.is_some());
        let look = Look { fill: look.fill.filter(|_| !open), ..look };
        self.outlined(at, &look, geometry(*kind, w, h, extra.corner, freeform.as_deref()), &body, " draw:textarea-vertical-align=\"top\" fo:padding=\"0.15cm\"", at.float)
    }

    fn line(&mut self, at: &At, look: &Look, body: &str) -> String {
        let ([x, y, w, h], f) = (at.rect, at.float);
        let (s, c) = f.rot.to_radians().sin_cos();
        let to = |px: f32, py: f32| {
            let (dx, dy) = (if f.flip_h { w / 2.0 - px } else { px - w / 2.0 }, if f.flip_v { h / 2.0 - py } else { py - h / 2.0 });
            (cm(x + w / 2.0 + dx * c - dy * s), cm(y + h / 2.0 + dx * s + dy * c))
        };
        let ((x1, y1), (x2, y2)) = (to(0.0, 0.0), to(w, h));
        let color = look.stroke.or(look.fill.map(Fill::main_color)).unwrap_or(Rgb(0, 0, 0));
        let style = self.style("graphic", "", &format!("<style:graphic-properties draw:stroke=\"solid\" svg:stroke-width=\"{}\" svg:stroke-color=\"{}\"{}/>", cm(look.width.max(0.1)), hex(color), at.place));
        format!("<draw:line draw:style-name=\"{style}\" draw:name=\"{}\"{} svg:x1=\"{x1}\" svg:y1=\"{y1}\" svg:x2=\"{x2}\" svg:y2=\"{y2}\">{}{body}</draw:line>", self.next("Line"), at.anchor, described(&f.alt.text))
    }

    /// What a chart or diagram shows, piece by piece.
    fn items(&mut self, g: &Graphic, at: &At) -> String {
        let [x, y, w, h] = at.rect;
        let (gw, gh) = (if g.w > 0.0 { g.w } else { w }, if g.h > 0.0 { g.h } else { h });
        if !(gw > 0.0 && gh > 0.0) {
            return String::new();
        }
        let (sx, sy) = (w / gw, h / gh);
        let to = |r: &[f32; 4]| [x + r[0] * sx, y + r[1] * sy, r[2] * sx, r[3] * sy];
        let still = Float::default();
        let mut out = String::new();
        for i in &g.items {
            match i {
                GraphicItem::Shape { rect, kind, fill, stroke, stroke_width } => {
                    let fill = fill.map(Fill::solid);
                    let look = Look { fill: fill.as_ref(), stroke: *stroke, width: *stroke_width, alpha: 1.0 };
                    let m = at.member(to(rect));
                    if matches!(kind, ShapeKind::Line | ShapeKind::StraightConnector) {
                        out.push_str(&self.line(&At { float: &still, ..m }, &look, ""));
                    } else {
                        out.push_str(&self.outlined(&m, &look, geometry(*kind, m.rect[2], m.rect[3], None, None), "", "", &still));
                    }
                }
                GraphicItem::Path { segs, fill, stroke, stroke_width } => {
                    // Its own frame: the points it goes through and those that bend it.
                    let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
                    let mut grow = |x: f32, y: f32| b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
                    for s in segs {
                        match *s {
                            PathSeg::Move(x, y) | PathSeg::Line(x, y) => grow(x, y),
                            PathSeg::Cubic(a, b, c, d, x, y) => {
                                grow(a, b);
                                grow(c, d);
                                grow(x, y);
                            }
                            PathSeg::Close => {}
                        }
                    }
                    if !(b[2] >= b[0] && b[3] >= b[1]) {
                        continue;
                    }
                    let (bw, bh) = ((b[2] - b[0]).max(0.05), (b[3] - b[1]).max(0.05));
                    let n = |x: f32, y: f32| format!("{:.0} {:.0}", (x - b[0]) / bw * FULL, (y - b[1]) / bh * FULL);
                    let mut d = String::new();
                    for s in segs {
                        let _ = match *s {
                            PathSeg::Move(x, y) => write!(d, "M {} ", n(x, y)),
                            PathSeg::Line(x, y) => write!(d, "L {} ", n(x, y)),
                            PathSeg::Cubic(a, b, c, e, x, y) => write!(d, "C {} {} {} ", n(a, b), n(c, e), n(x, y)),
                            PathSeg::Close => write!(d, "Z "),
                        };
                    }
                    d.push('N');
                    let fill = fill.map(Fill::solid);
                    let look = Look { fill: fill.as_ref(), stroke: *stroke, width: *stroke_width, alpha: 1.0 };
                    out.push_str(&self.outlined(&at.member(to(&[b[0], b[1], bw, bh])), &look, ("non-primitive", d), "", "", &still));
                }
                GraphicItem::Text { rect, text, size, color, bold, align, font } => {
                    let text = label(text);
                    if text.is_empty() {
                        continue;
                    }
                    let c = CharProps { size: Some(size * sy.min(sx)), color: Some(TextColor::Rgb(*color)), bold: bold.then_some(true), font: font.clone(), ..Default::default() };
                    let mut p = Paragraph::with_text(&text, c);
                    p.props.align = Some(match align {
                        TextAlign::Left => Align::Left,
                        TextAlign::Center => Align::Center,
                        TextAlign::Right => Align::Right,
                    });
                    (p.props.space_before, p.props.space_after) = (Some(0.0), Some(0.0));
                    let body = self.paragraph(&p);
                    let look = Look { fill: None, stroke: None, width: 0.0, alpha: 1.0 };
                    out.push_str(&self.outlined(&at.member(to(rect)), &look, geometry(ShapeKind::Rectangle, 1.0, 1.0, None, None), &body, " draw:textarea-vertical-align=\"middle\" fo:wrap-option=\"no-wrap\" fo:padding=\"0cm\"", &still));
                }
                GraphicItem::Image { rect, media } => {
                    let m = at.member(to(rect));
                    out.push_str(&self.image(media, "", &At { float: &still, ..m }));
                }
            }
        }
        out
    }
}

impl<'a> At<'a> {
    fn member(&self, rect: [f32; 4]) -> At<'a> {
        At { anchor: "", place: "", rect, float: self.float, free: true }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use wordcraft_doc::para::GroupChild;
    use wordcraft_doc::{para_block, Document, PartKind};

    fn shape(kind: ShapeKind, w: f32, h: f32) -> InlineObject {
        InlineObject::Shape { kind, w, h, fill: Some(Fill::solid(Rgb(1, 2, 3))), stroke: Some(Rgb(9, 8, 7)), stroke_width: 2.0, float: Float { wrap: Wrap::Square, x: 30.0, y: 40.0, ..Float::default() }, story: None, freeform: None, effects: Default::default(), extra: Default::default() }
    }

    /// What a new .odt with `o` in it has instead, and its XML.
    fn there(o: InlineObject, text: &[(u32, &str)]) -> (Document, InlineObject, String) {
        let mut d = Document::default();
        for (id, t) in text {
            let got = d.add_part(PartKind::TextBox, vec![para_block(Paragraph::with_text(t, CharProps::default()))]);
            assert_eq!(got, *id);
        }
        let mut p = Paragraph::with_text("ab", CharProps::default());
        p.insert_object(1, o, &CharProps::default()).unwrap();
        d.body = vec![para_block(p)];
        let parts = lite_office::keep::parts(&super::super::write_new(&d).unwrap()).unwrap();
        let back = super::super::read::read(&parts).unwrap().doc;
        let o = back.body[0].as_para().unwrap().objects[0].clone();
        (back, o, String::from_utf8(parts["content.xml"].clone()).unwrap())
    }

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.1
    }

    #[test]
    fn shapes_stay_shapes() {
        for kind in [ShapeKind::Rectangle, ShapeKind::Ellipse, ShapeKind::Star, ShapeKind::Diamond, ShapeKind::Triangle, ShapeKind::Arrow, ShapeKind::Heart, ShapeKind::FlowchartOr, ShapeKind::RoundedRectangle] {
            let (_, o, xml) = there(shape(kind, 60.0, 50.0), &[]);
            let InlineObject::Shape { kind: k, w, h, fill, stroke, stroke_width, float, story, freeform, .. } = o else { panic!("{xml}") };
            assert_eq!((k, fill, stroke, story, freeform.is_none(), float.wrap), (kind, Some(Fill::solid(Rgb(1, 2, 3))), Some(Rgb(9, 8, 7)), None, true, Wrap::Square), "{xml}");
            assert!(near(w, 60.0) && near(h, 50.0) && near(stroke_width, 2.0) && near(float.x, 30.0) && near(float.y, 40.0), "{xml}");
        }
    }

    #[test]
    fn turned_and_mirrored_shapes_and_lines() {
        let mut o = shape(ShapeKind::Arrow, 60.0, 20.0);
        (o.float_mut().unwrap().rot, o.float_mut().unwrap().flip_h) = (30.0, true);
        let f = there(o, &[]).1.float_mut().unwrap().clone();
        assert!(near(f.rot, 30.0) && f.flip_h && !f.flip_v && near(f.x, 30.0) && near(f.y, 40.0), "{f:?}");
        let mut o = shape(ShapeKind::Line, 60.0, 20.0);
        o.float_mut().unwrap().flip_v = true;
        let mut o = there(o, &[]).1;
        let f = o.float_mut().unwrap().clone();
        assert!(!f.flip_h && f.flip_v && near(f.x, 30.0) && near(f.y, 40.0), "{f:?}");
        assert!(matches!(o, InlineObject::Shape { kind: ShapeKind::Line, .. }));
    }

    #[test]
    fn a_drawn_outline_comes_back() {
        let mut o = shape(ShapeKind::Freeform, 60.0, 50.0);
        let InlineObject::Shape { freeform, .. } = &mut o else { unreachable!() };
        *freeform = Some(Arc::new(Freeform { w: 10.0, h: 10.0, paths: vec![FreePath { pts: vec![[0.0, 0.0], [10.0, 0.0], [5.0, 10.0]], closed: true }, FreePath { pts: vec![[0.0, 5.0], [10.0, 5.0]], closed: false }], ..Freeform::default() }));
        let (_, o, xml) = there(o, &[]);
        let InlineObject::Shape { freeform: Some(f), .. } = o else { panic!("{xml}") };
        assert_eq!(f.paths.iter().map(|p| (p.pts.len(), p.closed)).collect::<Vec<_>>(), [(3, true), (2, false)]);
        assert!(near(f.paths[0].pts[2][0] / f.w, 0.5) && near(f.paths[0].pts[2][1] / f.h, 1.0));
    }

    #[test]
    fn a_group_with_text_stays_one() {
        let mut member = shape(ShapeKind::TextBox, 40.0, 20.0);
        let InlineObject::Shape { story, .. } = &mut member else { unreachable!() };
        *story = Some(Document::default().add_part(PartKind::TextBox, Vec::new()));
        let id = story.unwrap();
        let children = vec![GroupChild { x: 0.0, y: 0.0, obj: shape(ShapeKind::Ellipse, 30.0, 30.0) }, GroupChild { x: 50.0, y: 10.0, obj: member }];
        let g = InlineObject::Group { w: 180.0, h: 60.0, float: Float { wrap: Wrap::BehindText, x: 10.0, y: 20.0, ..Float::default() }, ch_w: 90.0, ch_h: 30.0, children, canvas: None };
        let (d, o, xml) = there(g, &[(id, "inside")]);
        let InlineObject::Group { w, h, float, children, .. } = &o else { panic!("{xml}") };
        assert!(near(*w, 180.0) && near(*h, 60.0) && near(float.x, 10.0) && near(float.y, 20.0) && float.wrap == Wrap::BehindText, "{xml}");
        assert!(near(children[1].x, 100.0) && near(children[1].y, 20.0));
        let s = stories(&o);
        assert_eq!(d.parts[&s[0]].blocks[0].as_para().unwrap().text, "inside");
    }

    #[test]
    fn a_chart_is_drawn_with_its_labels() {
        let items = vec![
            GraphicItem::Shape { rect: [0.0, 0.0, 100.0, 50.0], kind: ShapeKind::Rectangle, fill: Some(Rgb(255, 255, 255)), stroke: None, stroke_width: 0.0 },
            GraphicItem::Path { segs: vec![PathSeg::Move(10.0, 40.0), PathSeg::Line(50.0, 40.0), PathSeg::Line(90.0, 40.0)], fill: None, stroke: Some(Rgb(1, 1, 1)), stroke_width: 1.0 },
            GraphicItem::Text { rect: [0.0, 0.0, 100.0, 12.0], text: " Sales ".into(), size: 10.0, color: Rgb(0, 0, 0), bold: true, align: TextAlign::Center, font: None },
        ];
        let g = Graphic { items, w: 100.0, h: 50.0, ..Graphic::default() };
        let (d, o, xml) = there(InlineObject::Graphic { w: 200.0, h: 100.0, alt: "A chart".into(), float: Float::default(), graphic: Arc::new(g) }, &[]);
        let InlineObject::Group { children, float, .. } = &o else { panic!("{xml}") };
        assert_eq!((children.len(), float.wrap, o.alt_text()), (3, Wrap::Inline, "A chart"));
        assert_eq!(d.parts[&stories(&o)[0]].blocks[0].as_para().unwrap().text, "Sales");
    }

    #[test]
    fn outlines_are_read_or_left_alone() {
        let f = outline("m1,1 2 0v3h-1.5.5z", "1 1 10 10", false).unwrap();
        assert_eq!((f.paths[0].closed, f.paths[0].pts.last().copied()), (true, Some([1.0, 3.0])));
        for (d, view) in [("M ?f0 0 L 1 1", "0 0 9 9"), ("M 0 0 L 1", "0 0 9 9"), ("M 0 0 L 1 1", "0 0 0 9"), ("A 1 2 3", "0 0 9 9"), ("", "0 0 9 9"), ("5 5", "0 0 9 9")] {
            assert!(outline(d, view, true).is_none(), "{d}");
        }
        assert_eq!(unturned("skewX (0.2)", 1.0, 1.0), None);
        let p = polygon("0,0 4,0 4,4", "0 0 4 4", true).unwrap();
        assert_eq!((p.paths.len(), p.paths[0].pts.len(), p.paths[0].closed), (1, 3, true));
    }
}
