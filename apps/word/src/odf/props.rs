//! OpenDocument's formatting attributes and WordCraft's properties, both ways.

use lite_office::xml::{attrs, unescape, Xml};
use wordcraft_doc::props::{Align, Border, BorderStyle, Borders, CharProps, Highlight, LineSpacing, ParaProps, Rgb, TabAlign, TabLeader, TabStop, TextColor, Underline, VertAlign};

/// Attributes to write: name and value, unescaped.
pub type List = Vec<(&'static str, String)>;

/// Points from a length.
pub fn length(v: &str) -> Option<f32> {
    let v = v.trim();
    let cut = v.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(v.len());
    let n: f32 = v[..cut].trim().parse().ok().filter(|n: &f32| n.is_finite())?;
    let k = match &v[cut..] {
        "pt" => 1.0,
        "cm" => 72.0 / 2.54,
        "mm" => 72.0 / 25.4,
        "in" | "inch" => 72.0,
        "pc" | "pi" => 12.0,
        "px" => 0.75,
        "" if n == 0.0 => 1.0,
        _ => return None,
    };
    Some((n * k).clamp(-20_000.0, 20_000.0))
}

/// A length as LibreOffice writes them.
pub fn cm(pt: f32) -> String {
    let v = (f64::from(pt) * 2.54 / 72.0 * 1000.0).round() / 1000.0;
    format!("{}cm", if v == 0.0 { 0.0 } else { v })
}

fn points(v: f32) -> String {
    format!("{}pt", (f64::from(v) * 100.0).round() / 100.0)
}

pub fn percent(v: &str) -> Option<f32> {
    v.trim().strip_suffix('%')?.trim().parse::<f32>().ok().map(|n| n / 100.0)
}

pub fn color(v: &str) -> Option<Rgb> {
    let n = u32::from_str_radix(v.trim().strip_prefix('#').filter(|h| h.len() == 6)?, 16).ok()?;
    Some(Rgb((n >> 16) as u8, (n >> 8) as u8, n as u8))
}

pub fn hex(c: Rgb) -> String {
    format!("#{:02x}{:02x}{:02x}", c.0, c.1, c.2)
}

/// The attributes of an element, to look up.
pub struct Attrs<'a>(Vec<(&'a str, &'a str)>);

impl<'a> Attrs<'a> {
    pub fn of(tag: &'a str) -> Attrs<'a> {
        Attrs(attrs(tag).map(|a| (a.0, a.1)).collect())
    }

    pub fn get(&self, name: &str) -> Option<&'a str> {
        self.0.iter().find(|a| a.0 == name).map(|a| a.1)
    }

    pub fn len(&self, name: &str) -> Option<f32> {
        self.get(name).and_then(length)
    }
}

pub fn border(v: &str, space: f32) -> Option<Border> {
    let mut b = Border { style: BorderStyle::Single, width: 0.5, color: None, space };
    for w in v.split_whitespace() {
        match w {
            "none" | "hidden" => return None,
            "double" => b.style = BorderStyle::Double,
            "dotted" => b.style = BorderStyle::Dotted,
            "dashed" => b.style = BorderStyle::Dashed,
            "dash-dot" => b.style = BorderStyle::DotDash,
            _ => {
                if let Some(c) = color(w) {
                    b.color = Some(c);
                } else if let Some(n) = length(w) {
                    b.width = n;
                }
            }
        }
    }
    (b.width > 0.0).then_some(b)
}

fn border_text(b: Option<&Border>) -> String {
    match b.filter(|b| b.style != BorderStyle::None) {
        None => "none".into(),
        Some(b) => {
            let style = match b.style {
                BorderStyle::Double | BorderStyle::Triple => "double",
                BorderStyle::Dotted => "dotted",
                BorderStyle::Dashed => "dashed",
                BorderStyle::DotDash => "dash-dot",
                _ => "solid",
            };
            format!("{} {style} {}", points(b.width), hex(b.color.unwrap_or(Rgb(0, 0, 0))))
        }
    }
}

/// The borders in `fo:border` and its four sides; the inner `Option`s say none.
pub fn borders(a: &Attrs) -> Option<Borders> {
    let any = ["fo:border", "fo:border-top", "fo:border-bottom", "fo:border-left", "fo:border-right"].iter().any(|k| a.get(k).is_some());
    let pad = a.len("fo:padding").unwrap_or(0.0);
    let side = |n: &str| a.get(&format!("fo:border-{n}")).or_else(|| a.get("fo:border")).and_then(|v| border(v, a.len(&format!("fo:padding-{n}")).unwrap_or(pad)));
    any.then(|| Borders { top: side("top"), left: side("left"), bottom: side("bottom"), right: side("right"), ..Default::default() })
}

pub fn border_attrs(b: Option<&Borders>, out: &mut List) {
    let none = Borders::default();
    let b = b.unwrap_or(&none);
    for (k, pad, side) in [
        ("fo:border-top", "fo:padding-top", &b.top),
        ("fo:border-left", "fo:padding-left", &b.left),
        ("fo:border-bottom", "fo:padding-bottom", &b.bottom),
        ("fo:border-right", "fo:padding-right", &b.right),
    ] {
        out.push((k, border_text(side.as_ref())));
        if let Some(s) = side.as_ref().filter(|s| s.space > 0.0) {
            // All its digits, so that it reads back as the same space.
            out.push((pad, format!("{}pt", s.space)));
        }
    }
}

/// `style:paragraph-properties`.
pub fn para(x: &Xml, e: usize) -> ParaProps {
    let a = Attrs::of(x.tag(e));
    let all = a.len("fo:margin");
    let yes = |k: &str, on: &str| a.get(k).map(|v| v == on);
    let mut p = ParaProps {
        space_before: a.len("fo:margin-top").or(all),
        space_after: a.len("fo:margin-bottom").or(all),
        indent_left: a.len("fo:margin-left").or(all),
        indent_right: a.len("fo:margin-right").or(all),
        indent_first: a.len("fo:text-indent"),
        line_spacing: match a.get("fo:line-height") {
            Some("normal") => Some(LineSpacing::Multiple(1.0)),
            Some(v) => percent(v).filter(|n| *n > 0.0).map(LineSpacing::Multiple).or_else(|| length(v).filter(|n| *n > 0.0).map(LineSpacing::Exactly)),
            None => a.len("style:line-height-at-least").filter(|n| *n > 0.0).map(LineSpacing::AtLeast),
        },
        align: match a.get("fo:text-align") {
            Some("center") => Some(Align::Center),
            Some("end" | "right") => Some(Align::Right),
            Some("justify") => Some(Align::Justify),
            Some("start" | "left") => Some(Align::Left),
            _ => None,
        },
        keep_next: yes("fo:keep-with-next", "always"),
        keep_lines: yes("fo:keep-together", "always"),
        page_break_before: yes("fo:break-before", "page"),
        contextual_spacing: yes("style:contextual-spacing", "true"),
        widow_control: a.get("fo:orphans").or(a.get("fo:widows")).map(|v| v != "0"),
        bidi: a.get("style:writing-mode").map(|v| v.starts_with("rl")),
        borders: borders(&a),
        ..Default::default()
    };
    if let Some(v) = a.get("fo:background-color") {
        p.shading = color(v);
    }
    for c in x.children(e) {
        match x.name(c) {
            "style:tab-stops" => {
                let mut tabs = Vec::new();
                for t in x.children(c).filter(|t| x.name(*t) == "style:tab-stop") {
                    let a = Attrs::of(x.tag(t));
                    let Some(pos) = a.len("style:position") else { continue };
                    tabs.push(TabStop {
                        pos,
                        align: match a.get("style:type") {
                            Some("center") => TabAlign::Center,
                            Some("right") => TabAlign::Right,
                            Some("char") => TabAlign::Decimal,
                            _ => TabAlign::Left,
                        },
                        leader: match (a.get("style:leader-style"), a.get("style:leader-text").or_else(|| a.get("style:leader-char"))) {
                            (None | Some("none"), _) => TabLeader::None,
                            (_, Some("-")) => TabLeader::Hyphen,
                            (_, Some("_")) => TabLeader::Underscore,
                            (_, Some("·")) => TabLeader::MiddleDot,
                            (Some("solid"), _) => TabLeader::Underscore,
                            _ => TabLeader::Dot,
                        },
                    });
                }
                p.tabs = Some(tabs);
            }
            "style:drop-cap" => {
                let a = Attrs::of(x.tag(c));
                p.drop_cap = a.get("style:lines").and_then(|v| v.parse().ok()).filter(|n| (2..=10).contains(n));
                p.drop_cap_distance = a.len("style:distance").filter(|_| p.drop_cap.is_some());
            }
            _ => {}
        }
    }
    p
}

pub fn para_attrs(p: &ParaProps) -> List {
    let mut o: List = Vec::new();
    for (k, v) in [("fo:margin-top", p.space_before), ("fo:margin-bottom", p.space_after), ("fo:margin-left", p.indent_left), ("fo:margin-right", p.indent_right), ("fo:text-indent", p.indent_first)] {
        o.extend(v.map(|v| (k, cm(v))));
    }
    match p.line_spacing {
        Some(LineSpacing::Multiple(m)) => o.push(("fo:line-height", format!("{}%", (m * 100.0).round()))),
        Some(LineSpacing::Exactly(v)) => o.push(("fo:line-height", points(v))),
        Some(LineSpacing::AtLeast(v)) => o.push(("style:line-height-at-least", points(v))),
        None => {}
    }
    o.extend(p.align.map(|a| {
        ("fo:text-align", match a {
            Align::Center => "center",
            Align::Right => "end",
            Align::Left => "start",
            _ => "justify",
        }.to_string())
    }));
    let mut flag = |k, v: Option<bool>, on: &str, off: &str| o.extend(v.map(|v| (k, if v { on } else { off }.to_string())));
    flag("fo:keep-with-next", p.keep_next, "always", "auto");
    flag("fo:keep-together", p.keep_lines, "always", "auto");
    flag("fo:break-before", p.page_break_before, "page", "auto");
    flag("style:contextual-spacing", p.contextual_spacing, "true", "false");
    flag("fo:orphans", p.widow_control, "2", "0");
    flag("fo:widows", p.widow_control, "2", "0");
    flag("style:writing-mode", p.bidi, "rl-tb", "lr-tb");
    o.extend(p.shading.map(|c| ("fo:background-color", hex(c))));
    if p.borders.is_some() {
        border_attrs(p.borders.as_ref(), &mut o);
    }
    o
}

/// The tab stops as an element, when the paragraph has its own.
pub fn tabs_xml(p: &ParaProps) -> Option<String> {
    let mut s = String::from("<style:tab-stops>");
    for t in p.tabs.as_ref()?.iter().filter(|t| t.align != TabAlign::Clear) {
        s.push_str(&format!("<style:tab-stop style:position=\"{}\"", cm(t.pos)));
        match t.align {
            TabAlign::Center => s.push_str(" style:type=\"center\""),
            TabAlign::Right => s.push_str(" style:type=\"right\""),
            TabAlign::Decimal => s.push_str(" style:type=\"char\" style:char=\",\""),
            _ => {}
        }
        let lead = match t.leader {
            TabLeader::None => None,
            TabLeader::Dot => Some(("dotted", ".")),
            TabLeader::Hyphen => Some(("dash", "-")),
            TabLeader::Underscore => Some(("solid", "_")),
            TabLeader::MiddleDot => Some(("dotted", "·")),
        };
        if let Some((style, text)) = lead {
            s.push_str(&format!(" style:leader-style=\"{style}\" style:leader-text=\"{text}\""));
        }
        s.push_str("/>");
    }
    s.push_str("</style:tab-stops>");
    Some(s)
}

/// The family in a CSS-like list, without its quotes.
pub fn family(v: &str) -> Option<String> {
    let v = unescape(v);
    let f = v.split(',').next().unwrap_or("").trim().trim_matches(['\'', '"']).trim().to_string();
    (!f.is_empty()).then_some(f)
}

/// `style:text-properties`. `faces` names the fonts declared; `size` is what a size in
/// percent is of.
pub fn text(tag: &str, faces: &dyn Fn(&str) -> Option<String>, size: Option<f32>) -> CharProps {
    let a = Attrs::of(tag);
    let font = |name: &str, fam: &str| a.get(name).and_then(faces).or_else(|| a.get(fam).and_then(family));
    let bold = |v: &str| v == "bold" || v.parse::<u32>().is_ok_and(|n| n >= 600);
    let line = a.get("style:text-underline-style");
    let back = a.get("fo:background-color").and_then(color);
    CharProps {
        font: font("style:font-name", "fo:font-family"),
        font_ea: font("style:font-name-asian", "style:font-family-asian"),
        font_cs: font("style:font-name-complex", "style:font-family-complex"),
        size: a.get("fo:font-size").and_then(|v| length(v).or_else(|| Some(percent(v)? * size?))).filter(|v| (1.0..=1638.0).contains(v)),
        size_cs: a.get("style:font-size-complex").and_then(length).filter(|v| (1.0..=1638.0).contains(v)),
        bold: a.get("fo:font-weight").map(bold),
        bold_cs: a.get("style:font-weight-complex").map(bold),
        italic_cs: a.get("style:font-style-complex").map(|v| v != "normal"),
        italic: a.get("fo:font-style").map(|v| v != "normal"),
        underline: line.map(|v| match (v, a.get("style:text-underline-type"), a.get("style:text-underline-width")) {
            ("none", ..) => Underline::None,
            ("wave", Some("double"), _) => Underline::DoubleWave,
            ("wave", ..) => Underline::Wave,
            (_, Some("double"), _) => Underline::Double,
            ("dotted", ..) => Underline::Dotted,
            ("dash" | "long-dash", ..) => Underline::Dash,
            ("dot-dash", ..) => Underline::DotDash,
            ("dot-dot-dash", ..) => Underline::DotDotDash,
            (_, _, Some("bold" | "thick")) => Underline::Thick,
            _ if a.get("style:text-underline-mode") == Some("skip-white-space") => Underline::Words,
            _ => Underline::Single,
        }),
        underline_color: a.get("style:text-underline-color").and_then(color),
        strike: a.get("style:text-line-through-style").map(|v| v != "none"),
        double_strike: a.get("style:text-line-through-type").filter(|v| *v == "double").map(|_| true),
        color: if a.get("style:use-window-font-color") == Some("true") { Some(TextColor::Auto) } else { a.get("fo:color").and_then(color).map(TextColor::Rgb) },
        // A marker's color is one: that is how the pen shows it.
        highlight: back.and_then(|c| Highlight::ALL.iter().copied().find(|h| h.rgb() == Some(c))),
        shading: back.filter(|c| !Highlight::ALL.iter().any(|h| h.rgb() == Some(*c))),
        vert_align: a.get("style:text-position").and_then(|v| v.split_whitespace().next()).map(|v| match (v, percent(v)) {
            ("super", _) => VertAlign::Superscript,
            ("sub", _) => VertAlign::Subscript,
            (_, Some(n)) if n > 0.0 => VertAlign::Superscript,
            (_, Some(n)) if n < 0.0 => VertAlign::Subscript,
            _ => VertAlign::Baseline,
        }),
        caps: a.get("fo:text-transform").map(|v| v == "uppercase"),
        small_caps: a.get("fo:font-variant").map(|v| v == "small-caps"),
        spacing: a.get("fo:letter-spacing").and_then(|v| if v == "normal" { Some(0.0) } else { length(v) }),
        scale: a.get("style:text-scale").and_then(percent).filter(|v| (0.01..=6.0).contains(v)),
        // Word kerns from a size up; here it is on or off.
        kern: a.get("style:letter-kerning").map(|v| if v == "true" { 1.0 } else { 0.0 }),
        hidden: a.get("text:display").map(|v| v == "none"),
        outline: a.get("style:text-outline").map(|v| v == "true"),
        shadow: a.get("fo:text-shadow").map(|v| v != "none"),
        lang: a.get("fo:language").filter(|v| !matches!(*v, "none" | "zxx")).map(|l| match a.get("fo:country") {
            Some(c) if c != "none" => format!("{l}-{c}"),
            _ => l.to_string(),
        }),
        ..Default::default()
    }
}

pub fn text_attrs(c: &CharProps) -> List {
    let mut o: List = Vec::new();
    if let Some(f) = &c.font {
        let f = f.replace('\'', "");
        o.push(("fo:font-family", if f.contains(' ') { format!("'{f}'") } else { f }));
    }
    for (k, f) in [("style:font-family-asian", &c.font_ea), ("style:font-family-complex", &c.font_cs)] {
        o.extend(f.as_ref().map(|f| (k, if f.contains(' ') { format!("'{}'", f.replace('\'', "")) } else { f.clone() })));
    }
    if let Some(v) = c.size {
        for (k, v) in [("fo:font-size", v), ("style:font-size-asian", v), ("style:font-size-complex", c.size_cs.unwrap_or(v))] {
            o.push((k, points(v)));
        }
    }
    if let Some(v) = c.bold {
        for (k, v) in [("fo:font-weight", v), ("style:font-weight-asian", v), ("style:font-weight-complex", c.bold_cs.unwrap_or(v))] {
            o.push((k, if v { "bold" } else { "normal" }.into()));
        }
    }
    if let Some(v) = c.italic {
        for (k, v) in [("fo:font-style", v), ("style:font-style-asian", v), ("style:font-style-complex", c.italic_cs.unwrap_or(v))] {
            o.push((k, if v { "italic" } else { "normal" }.into()));
        }
    }
    if let Some(u) = c.underline {
        let (style, kind, width) = match u {
            Underline::None => ("none", None, "auto"),
            Underline::Double => ("solid", Some("double"), "auto"),
            Underline::DoubleWave => ("wave", Some("double"), "auto"),
            Underline::Wave => ("wave", None, "auto"),
            Underline::Dotted => ("dotted", None, "auto"),
            Underline::Dash => ("dash", None, "auto"),
            Underline::DotDash => ("dot-dash", None, "auto"),
            Underline::DotDotDash => ("dot-dot-dash", None, "auto"),
            Underline::Thick => ("solid", None, "bold"),
            Underline::Single | Underline::Words => ("solid", None, "auto"),
        };
        o.push(("style:text-underline-style", style.into()));
        if u != Underline::None {
            o.extend(kind.map(|k| ("style:text-underline-type", k.to_string())));
            o.push(("style:text-underline-width", width.into()));
            o.push(("style:text-underline-color", c.underline_color.map_or("font-color".into(), hex)));
        }
        if u == Underline::Words {
            o.push(("style:text-underline-mode", "skip-white-space".into()));
        }
    }
    if c.strike.is_some() || c.double_strike.is_some() {
        let on = c.strike == Some(true) || c.double_strike == Some(true);
        o.push(("style:text-line-through-style", if on { "solid" } else { "none" }.into()));
        if c.double_strike == Some(true) {
            o.push(("style:text-line-through-type", "double".into()));
        }
    }
    match c.color {
        Some(TextColor::Rgb(v)) => o.push(("fo:color", hex(v))),
        Some(TextColor::Auto) => o.push(("style:use-window-font-color", "true".into())),
        None => {}
    }
    let back = c.highlight.map(|h| h.rgb()).or(c.shading.map(Some));
    o.extend(back.map(|b| ("fo:background-color", b.map_or("transparent".into(), hex))));
    o.extend(c.vert_align.map(|v| {
        ("style:text-position", match v {
            VertAlign::Superscript => "super 58%",
            VertAlign::Subscript => "sub 58%",
            VertAlign::Baseline => "0% 100%",
        }.to_string())
    }));
    o.extend(c.caps.map(|v| ("fo:text-transform", if v { "uppercase" } else { "none" }.to_string())));
    o.extend(c.small_caps.map(|v| ("fo:font-variant", if v { "small-caps" } else { "normal" }.to_string())));
    o.extend(c.spacing.map(|v| ("fo:letter-spacing", points(v))));
    o.extend(c.scale.map(|v| ("style:text-scale", format!("{}%", (v * 100.0).round()))));
    o.extend(c.kern.map(|v| ("style:letter-kerning", (v > 0.0 && c.size.is_none_or(|s| s >= v)).to_string())));
    o.extend(c.hidden.map(|v| ("text:display", if v { "none" } else { "true" }.to_string())));
    o.extend(c.outline.map(|v| ("style:text-outline", v.to_string())));
    o.extend(c.shadow.map(|v| ("fo:text-shadow", if v { "1pt 1pt" } else { "none" }.to_string())));
    if let Some(l) = &c.lang {
        let (l, r) = l.split_once('-').unwrap_or((l, "none"));
        o.push(("fo:language", l.into()));
        o.push(("fo:country", r.into()));
    }
    o
}

/// What takes text from looking like `was` to `now`, said outright: what `now` leaves to
/// the style gets the style's value (`base`), since something around it may say otherwise.
pub fn text_change(was: &CharProps, now: &CharProps, base: &CharProps) -> List {
    let (w, n) = (text_attrs(was), text_attrs(now));
    let mut out: List = n.iter().filter(|a| !w.contains(a)).cloned().collect();
    for (k, _) in w.iter().filter(|a| !n.iter().any(|b| b.0 == a.0)) {
        let v = text_attrs(base).into_iter().find(|b| b.0 == *k).map(|b| b.1).unwrap_or_else(|| match *k {
            "fo:color" => return_auto(&mut out),
            "fo:font-size" | "style:font-size-asian" | "style:font-size-complex" => "12pt".into(),
            "fo:background-color" => "transparent".into(),
            "style:text-position" => "0% 100%".into(),
            "fo:text-transform" | "fo:text-shadow" | "style:text-underline-style" | "style:text-line-through-style" => "none".into(),
            "style:text-scale" => "100%".into(),
            "style:text-outline" | "style:letter-kerning" => "false".into(),
            "text:display" => "true".into(),
            _ => "normal".into(),
        });
        if !v.is_empty() && !out.iter().any(|a| a.0 == *k) && !matches!(*k, "fo:font-family" | "style:font-family-asian" | "style:font-family-complex" if v == "normal") {
            out.push((k, v));
        }
    }
    out
}

fn return_auto(out: &mut List) -> String {
    out.push(("style:use-window-font-color", "true".into()));
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_written_reads_the_same() {
        let c = CharProps {
            font: Some("Liberation Mono".into()),
            size: Some(17.5),
            size_cs: Some(17.5),
            bold: Some(true),
            bold_cs: Some(false),
            italic: Some(false),
            italic_cs: Some(false),
            underline: Some(Underline::Double),
            strike: Some(true),
            color: Some(TextColor::Rgb(Rgb(1, 2, 3))),
            highlight: Some(Highlight::Yellow),
            vert_align: Some(VertAlign::Subscript),
            caps: Some(true),
            small_caps: Some(false),
            spacing: Some(2.0),
            scale: Some(0.8),
            hidden: Some(false),
            lang: Some("it-IT".into()),
            ..Default::default()
        };
        let tag = |l: List| l.into_iter().fold("<a".to_string(), |s, (k, v)| format!("{s} {k}=\"{v}\"")) + "/>";
        assert_eq!(text(&tag(text_attrs(&c)), &|_| None, None), c);
        let p = ParaProps {
            space_before: Some(length("0.5cm").unwrap()),
            indent_first: Some(length("-1cm").unwrap()),
            line_spacing: Some(LineSpacing::Multiple(1.15)),
            align: Some(Align::Justify),
            keep_next: Some(true),
            page_break_before: Some(false),
            widow_control: Some(true),
            shading: Some(Rgb(9, 9, 9)),
            borders: Some(Borders { top: Some(Border { style: BorderStyle::Double, width: 1.5, color: Some(Rgb(0, 0, 255)), space: 4.0 }), ..Default::default() }),
            tabs: Some(vec![TabStop { pos: length("2cm").unwrap(), align: TabAlign::Right, leader: TabLeader::Dot }, TabStop { pos: length("5cm").unwrap(), align: TabAlign::Left, leader: TabLeader::None }]),
            ..Default::default()
        };
        let s = format!("{}{}</a>", tag(para_attrs(&p)).trim_end_matches("/>").to_string() + ">", tabs_xml(&p).unwrap());
        assert_eq!(para(&Xml::parse(&s).unwrap(), 0), p);
    }

    #[test]
    fn changes_are_said_outright() {
        let was = CharProps { bold: Some(true), color: Some(TextColor::Rgb(Rgb(1, 1, 1))), ..Default::default() };
        let l = text_change(&was, &CharProps { italic: Some(true), ..Default::default() }, &CharProps::default());
        assert!(l.contains(&("fo:font-weight", "normal".into())) && l.contains(&("fo:font-style", "italic".into())) && l.contains(&("style:use-window-font-color", "true".into())) && !l.iter().any(|a| a.0 == "fo:color"));
        assert_eq!(text_change(&was, &was, &was), vec![]);
    }
}
