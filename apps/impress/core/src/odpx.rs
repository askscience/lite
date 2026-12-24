//! `.odp` with everything the SDK codec does not know: pictures, tables,
//! text boxes and shapes, and picture-side layouts.
//!
//! **Export.** The SDK writer (`odp::slides_to_odp`) draws each slide's
//! layout from `odp_spec`; this module then opens that package and adds, per
//! page, the slide's elements (pictures under `Pictures/`, tables as
//! `table:table` frames, `draw:frame` text boxes, `draw:rect` /
//! `draw:ellipse` / `draw:line` shapes with an arrow marker) and, on a
//! picture slide, moves the layout frames into the free half
//! ([`model::side_box`], the editor's own geometry).
//!
//! **Import.** Elements are taken out of `content.xml` first (ours carry a
//! `la:<kind>:<id>;key=value` name that restores them exactly; foreign
//! pictures, tables and shapes are read as well), then the cleaned
//! `content.xml` goes to the SDK reader for the layout text, so a picture's
//! caption or a table's cells never end up as bullets.

use std::collections::HashMap;

use roxmltree::Node;

use lite_compat::errors::AppError;
use lite_compat::odp;
use lite_compat::odp_spec::{self as spec, Palette};

use crate::model::{self, DeckSlide, Element};
use crate::package::{self, contain_box, cover_crop, ext_for_mime, xml_escape, Package, PackageWriter, Picture};

const NS_OFFICE: &str = "urn:oasis:names:tc:opendocument:xmlns:office:1.0";
const NS_DRAW: &str = "urn:oasis:names:tc:opendocument:xmlns:drawing:1.0";
const NS_TEXT: &str = "urn:oasis:names:tc:opendocument:xmlns:text:1.0";
const NS_SVG: &str = "urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0";
const NS_PRESENTATION: &str = "urn:oasis:names:tc:opendocument:xmlns:presentation:1.0";
const NS_TABLE: &str = "urn:oasis:names:tc:opendocument:xmlns:table:1.0";
const NS_STYLE: &str = "urn:oasis:names:tc:opendocument:xmlns:style:1.0";
const NS_XLINK: &str = "http://www.w3.org/1999/xlink";
const NS_FO: &str = "urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0";

/// Line height of text boxes, shape labels and table cells (all writers and
/// the editor).
pub const TEXT_LINE: f64 = 1.25;

fn px_from_cm(cm: f64) -> f64 {
    cm * spec::PAGE_PX.0 / spec::PAGE_CM.0
}

/// An ODF length (`1.2cm`, `12mm`, `1in`, `10pt`, `40px`) in page px.
pub fn length_px(v: &str) -> Option<f64> {
    let v = v.trim();
    let split = v.find(|c: char| c.is_ascii_alphabetic() || c == '%').unwrap_or(v.len());
    let (num, unit) = v.split_at(split);
    let n: f64 = num.trim().parse().ok()?;
    let cm = match unit {
        "cm" | "" => n,
        "mm" => n / 10.0,
        "in" => n * 2.54,
        "pt" => n * 2.54 / 72.0,
        "pc" => n * 2.54 / 6.0,
        "px" => return Some(n),
        _ => return None,
    };
    Some(px_from_cm(cm))
}

fn num(v: f64) -> String {
    let s = format!("{:.2}", v);
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/* ── names that restore an element ──────────────────────────── */

fn kv_name(kind: &str, id: &str, pairs: &[(&str, String)]) -> String {
    let mut s = format!("la:{kind}:{id}");
    for (k, v) in pairs {
        if v.is_empty() {
            s.push_str(&format!(";{k}"));
        } else {
            s.push_str(&format!(";{k}={v}"));
        }
    }
    xml_escape(&s)
}

fn kv_parse(name: &str) -> Option<(String, String, HashMap<String, String>)> {
    let rest = name.strip_prefix("la:")?;
    let mut parts = rest.split(';');
    let head = parts.next()?;
    let (kind, id) = head.split_once(':').unwrap_or((head, ""));
    let mut kv = HashMap::new();
    for p in parts {
        match p.split_once('=') {
            Some((k, v)) => kv.insert(k.to_string(), v.to_string()),
            None => kv.insert(p.to_string(), String::new()),
        };
    }
    Some((kind.to_string(), id.to_string(), kv))
}

/* ── export ─────────────────────────────────────────────────── */

#[derive(Default)]
struct Styles {
    xml: String,
    n: usize,
    arrow: bool,
}

impl Styles {
    fn next(&mut self, prefix: &str) -> String {
        self.n += 1;
        format!("{prefix}{}", self.n)
    }

    fn paragraph(&mut self, size: f64, bold: bool, italic: bool, color: &str, align: &str) -> String {
        let name = self.next("laP");
        self.xml.push_str(&format!(
            "<style:style style:name=\"{name}\" style:family=\"paragraph\"><style:paragraph-properties fo:margin-top=\"0cm\" fo:margin-bottom=\"0cm\" \
             fo:line-height=\"{lh}\" fo:text-align=\"{align}\"/><style:text-properties style:font-name=\"{font}\" fo:font-family=\"&apos;{font}&apos;\" \
             style:font-family-generic=\"swiss\" fo:font-size=\"{fs}\" fo:font-weight=\"{w}\" fo:font-style=\"{st}\" fo:color=\"{color}\"/></style:style>",
            lh = spec::cm(size * TEXT_LINE),
            align = match align {
                "center" => "center",
                "right" => "end",
                _ => "start",
            },
            font = spec::FONT_TEXT,
            fs = spec::pt(size),
            w = if bold { "bold" } else { "normal" },
            st = if italic { "italic" } else { "normal" },
        ));
        name
    }

    fn graphic(&mut self, props: &str) -> String {
        let name = self.next("laG");
        self.xml.push_str(&format!(
            "<style:style style:name=\"{name}\" style:family=\"graphic\"><style:graphic-properties {props}/></style:style>"
        ));
        name
    }
}

fn fill_props(token: &str, p: &Palette, dark: bool) -> String {
    match model::resolve_color(token, p, dark) {
        Some(c) => format!("draw:fill=\"solid\" draw:fill-color=\"{c}\""),
        None => "draw:fill=\"none\"".into(),
    }
}

fn stroke_props(token: &str, width: f64, p: &Palette, dark: bool) -> String {
    match model::resolve_color(token, p, dark) {
        Some(c) => format!("draw:stroke=\"solid\" svg:stroke-color=\"{c}\" svg:stroke-width=\"{}\"", spec::cm(width)),
        None => "draw:stroke=\"none\"".into(),
    }
}

fn geometry(x: f64, y: f64, w: f64, h: f64) -> String {
    format!("svg:x=\"{}\" svg:y=\"{}\" svg:width=\"{}\" svg:height=\"{}\"", spec::cm(x), spec::cm(y), spec::cm(w), spec::cm(h))
}

fn paragraphs(text: &str, style: &str) -> String {
    text.split('\n')
        .map(|l| format!("<text:p text:style-name=\"{style}\">{}</text:p>", xml_escape(l.trim_end_matches('\r'))))
        .collect()
}

/// One element as ODF drawing markup (its styles go to `styles`).
fn element_xml(e: &Element, p: &Palette, dark: bool, pictures: &HashMap<String, Picture>, styles: &mut Styles) -> String {
    let mut pairs: Vec<(&str, String)> = Vec::new();
    if e.behind {
        pairs.push(("behind", String::new()));
    }
    match e.kind.as_str() {
        "image" => {
            let Some(mid) = e.src.strip_prefix("media:") else { return String::new() };
            let Some(pic) = pictures.get(mid) else { return String::new() };
            pairs.push(("fit", e.fit.clone()));
            pairs.push(("box", format!("{},{},{},{}", num(e.x), num(e.y), num(e.w), num(e.h))));
            let (bx, by, bw, bh, clip) = if e.fit == "cover" {
                // fo:clip is measured on the picture's own size (96 dpi).
                let (l, t, r, b) = cover_crop(e.w, e.h, pic.width, pic.height);
                let nat = |px: u32| px as f64 / 96.0 * 2.54;
                let (nw, nh) = (nat(pic.width), nat(pic.height));
                (e.x, e.y, e.w, e.h, format!(" fo:clip=\"rect({:.3}cm, {:.3}cm, {:.3}cm, {:.3}cm)\"", t * nh, r * nw, b * nh, l * nw))
            } else {
                let (x, y, w, h) = contain_box(e.x, e.y, e.w, e.h, pic.width, pic.height);
                (x, y, w, h, String::new())
            };
            let g = styles.graphic(&format!("draw:stroke=\"none\" draw:fill=\"none\"{clip}"));
            let alt = if e.alt.is_empty() { String::new() } else { format!("<svg:title>{}</svg:title>", xml_escape(&e.alt)) };
            format!(
                "<draw:frame draw:name=\"{}\" draw:style-name=\"{g}\" {}><draw:image xlink:href=\"Pictures/{mid}.{}\" xlink:type=\"simple\" xlink:show=\"embed\" xlink:actuate=\"onLoad\"/>{alt}</draw:frame>",
                kv_name("image", &e.id, &pairs),
                geometry(bx, by, bw, bh),
                ext_for_mime(&pic.mime)
            )
        }
        "text" => {
            pairs.extend([("size", num(e.size)), ("color", e.color.clone()), ("align", e.align.clone()), ("valign", e.valign.clone()), ("fill", e.fill.clone())]);
            if e.bold {
                pairs.push(("b", String::new()));
            }
            if e.italic {
                pairs.push(("i", String::new()));
            }
            let color = model::resolve_color(&e.color, p, dark).unwrap_or_else(|| p.ink.clone());
            let ps = styles.paragraph(e.size, e.bold, e.italic, &color, &e.align);
            let pad = spec::cm(if e.fill == "none" { 0.0 } else { 8.0 });
            let g = styles.graphic(&format!(
                "draw:stroke=\"none\" {} draw:textarea-vertical-align=\"{}\" draw:auto-grow-height=\"false\" draw:auto-grow-width=\"false\" \
                 fo:min-height=\"0cm\" fo:padding-top=\"{pad}\" fo:padding-bottom=\"{pad}\" fo:padding-left=\"{pad}\" fo:padding-right=\"{pad}\" fo:wrap-option=\"wrap\"",
                fill_props(&e.fill, p, dark),
                e.valign
            ));
            format!(
                "<draw:frame draw:name=\"{}\" draw:style-name=\"{g}\" draw:text-style-name=\"{ps}\" {}><draw:text-box>{}</draw:text-box></draw:frame>",
                kv_name("text", &e.id, &pairs),
                geometry(e.x, e.y, e.w, e.h),
                paragraphs(&e.text, &ps)
            )
        }
        "shape" => {
            pairs.extend([("shape", e.shape.clone()), ("fill", e.fill.clone()), ("stroke", e.stroke.clone()), ("sw", num(e.stroke_width))]);
            if e.shape == "line" || e.shape == "arrow" {
                let mut props = stroke_props(&e.stroke, e.stroke_width, p, dark);
                if e.shape == "arrow" {
                    styles.arrow = true;
                    props.push_str(&format!(" draw:marker-end=\"LaArrow\" draw:marker-end-width=\"{}\"", spec::cm((e.stroke_width * 4.0).max(8.0))));
                }
                let g = styles.graphic(&props);
                return format!(
                    "<draw:line draw:name=\"{}\" draw:style-name=\"{g}\" svg:x1=\"{}\" svg:y1=\"{}\" svg:x2=\"{}\" svg:y2=\"{}\"><text:p/></draw:line>",
                    kv_name("shape", &e.id, &pairs),
                    spec::cm(e.x),
                    spec::cm(e.y),
                    spec::cm(e.x + e.w),
                    spec::cm(e.y + e.h)
                );
            }
            let mut text = String::new();
            let mut text_style = String::new();
            if !e.text.is_empty() {
                pairs.extend([("size", num(e.size)), ("color", e.color.clone()), ("align", e.align.clone())]);
                if e.bold {
                    pairs.push(("b", String::new()));
                }
                let color = model::resolve_color(&e.color, p, dark).unwrap_or_else(|| p.light.clone());
                let ps = styles.paragraph(e.size, e.bold, false, &color, &e.align);
                text = paragraphs(&e.text, &ps);
                text_style = format!(" draw:text-style-name=\"{ps}\"");
            }
            let pad = spec::cm(6.0);
            let g = styles.graphic(&format!(
                "{} {} draw:textarea-vertical-align=\"middle\" draw:textarea-horizontal-align=\"justify\" fo:padding-top=\"{pad}\" fo:padding-bottom=\"{pad}\" fo:padding-left=\"{pad}\" fo:padding-right=\"{pad}\"",
                fill_props(&e.fill, p, dark),
                stroke_props(&e.stroke, e.stroke_width, p, dark)
            ));
            let tag = if e.shape == "ellipse" { "draw:ellipse" } else { "draw:rect" };
            format!(
                "<{tag} draw:name=\"{}\" draw:style-name=\"{g}\"{text_style} {}>{text}</{tag}>",
                kv_name("shape", &e.id, &pairs),
                geometry(e.x, e.y, e.w, e.h)
            )
        }
        "table" => {
            pairs.push(("size", num(e.size)));
            pairs.push(("header", if e.header { "1".into() } else { "0".into() }));
            let c = model::table_colors(p, dark);
            let cols = e.rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
            let nrows = e.rows.len().max(1);
            let col = styles.next("laCol");
            let row = styles.next("laRow");
            styles.xml.push_str(&format!(
                "<style:style style:name=\"{col}\" style:family=\"table-column\"><style:table-column-properties style:column-width=\"{}\"/></style:style>\
                 <style:style style:name=\"{row}\" style:family=\"table-row\"><style:table-row-properties style:row-height=\"{}\"/></style:style>",
                spec::cm(e.w / cols as f64),
                spec::cm(e.h / nrows as f64)
            ));
            let cell = |fill: &str, text: &str, bold: bool, styles: &mut Styles| -> (String, String) {
                let name = styles.next("laCell");
                styles.xml.push_str(&format!(
                    "<style:style style:name=\"{name}\" style:family=\"table-cell\"><style:graphic-properties draw:fill=\"solid\" draw:fill-color=\"{fill}\" \
                     draw:textarea-vertical-align=\"middle\" fo:padding-top=\"{pv}\" fo:padding-bottom=\"{pv}\" fo:padding-left=\"{ph}\" fo:padding-right=\"{ph}\"/>\
                     <style:paragraph-properties fo:border=\"0.75pt solid {line}\"/></style:style>",
                    pv = spec::cm(3.0),
                    ph = spec::cm(6.0),
                    line = c.line
                ));
                let ps = styles.paragraph(e.size, bold, false, text, "left");
                (name, ps)
            };
            let head = if e.header { Some(cell(&c.head_fill, &c.head_text, true, styles)) } else { None };
            let body = cell(&c.fill, &c.text, false, styles);
            let band = cell(&c.band, &c.text, false, styles);
            let mut rows = String::new();
            for (ri, r) in e.rows.iter().enumerate() {
                let data_index = if e.header { ri.wrapping_sub(1) } else { ri };
                let (cs, ps) = match &head {
                    Some(h) if ri == 0 => h,
                    _ if data_index % 2 == 1 => &band,
                    _ => &body,
                };
                rows.push_str(&format!("<table:table-row table:style-name=\"{row}\">"));
                for ci in 0..cols {
                    let text = r.get(ci).map(String::as_str).unwrap_or("");
                    rows.push_str(&format!("<table:table-cell table:style-name=\"{cs}\">{}</table:table-cell>", paragraphs(text, ps)));
                }
                rows.push_str("</table:table-row>");
            }
            format!(
                "<draw:frame draw:name=\"{}\" {}><table:table><table:table-column table:style-name=\"{col}\" table:number-columns-repeated=\"{cols}\"/>{rows}</table:table></draw:frame>",
                kv_name("table", &e.id, &pairs),
                geometry(e.x, e.y, e.w, e.h)
            )
        }
        _ => String::new(),
    }
}

/// Move a page's layout frames (and accent rules) into the half a picture
/// slide leaves free.
fn remap_side(seg: &str, side: &str) -> String {
    let mut out = String::with_capacity(seg.len());
    let mut rest = seg;
    while let Some(pos) = rest.find('<') {
        out.push_str(&rest[..pos]);
        let tail = &rest[pos..];
        let end = tail.find('>').map(|i| i + 1).unwrap_or(tail.len());
        let tag = &tail[..end];
        if tag.starts_with("<draw:frame ") || tag.starts_with("<draw:rect ") {
            let keep_width = tag.starts_with("<draw:rect ");
            let x = attr_in(tag, "svg:x").and_then(|v| length_px(&v));
            let w = attr_in(tag, "svg:width").and_then(|v| length_px(&v));
            if let (Some(x), Some(w)) = (x, w) {
                let (nx, nw) = model::side_box(side, x, w, keep_width);
                let t = replace_attr(tag, "svg:x", &spec::cm(nx));
                out.push_str(&replace_attr(&t, "svg:width", &spec::cm(nw)));
            } else {
                out.push_str(tag);
            }
        } else {
            out.push_str(tag);
        }
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

fn attr_in(tag: &str, name: &str) -> Option<String> {
    let key = format!(" {name}=\"");
    let start = tag.find(&key)? + key.len();
    let end = tag[start..].find('"')? + start;
    Some(tag[start..end].to_string())
}

fn replace_attr(tag: &str, name: &str, value: &str) -> String {
    let key = format!(" {name}=\"");
    let Some(start) = tag.find(&key).map(|i| i + key.len()) else { return tag.to_string() };
    let Some(end) = tag[start..].find('"').map(|i| i + start) else { return tag.to_string() };
    format!("{}{}{}", &tag[..start], value, &tag[end..])
}

/// A deck as `.odp`: the SDK's layout pages plus the elements.
pub fn deck_to_odp(theme: &str, slides: &[DeckSlide], pictures: &HashMap<String, Picture>) -> Result<Vec<u8>, AppError> {
    let base: Vec<_> = slides.iter().map(|s| s.base.clone()).collect();
    let bytes = odp::slides_to_odp(theme, &base)?;
    if slides.iter().all(|s| s.elements.is_empty() && (s.image_side.is_empty() || s.image_side == "none")) {
        return Ok(bytes);
    }
    let palette = spec::palette(&odp::normalize_theme(theme));
    let mut pkg = Package::open(&bytes)?;
    let mut content = pkg.text("content.xml")?;
    // The SDK header declares no table namespace.
    if !content.contains("xmlns:table=") {
        content = content.replacen(
            "office:version=\"1.2\">",
            "xmlns:table=\"urn:oasis:names:tc:opendocument:xmlns:table:1.0\" office:version=\"1.2\">",
            1,
        );
    }

    let mut styles = Styles::default();
    let mut used: Vec<String> = Vec::new();
    let mut out = String::with_capacity(content.len() * 2);
    let mut cursor = 0;
    for slide in slides {
        let Some(start) = content[cursor..].find("<draw:page ").map(|i| i + cursor) else { break };
        let open_end = content[start..].find('>').map(|i| i + start + 1).unwrap_or(content.len());
        let close = content[open_end..].find("</draw:page>").map(|i| i + open_end).unwrap_or(content.len());
        let seg_end = content[open_end..close].find("<presentation:notes").map(|i| i + open_end).unwrap_or(close);
        let side = slide.image_side.as_str();
        let dark = spec::layout(&slide.base.layout).dark;
        let mut behind = String::new();
        let mut front = String::new();
        if side == "left" || side == "right" {
            behind.push_str(&format!("<draw:g draw:name=\"la:slide;side={side}\"/>"));
        }
        for e in &slide.elements {
            let xml = element_xml(e, &palette, dark, pictures, &mut styles);
            if let Some(mid) = e.src.strip_prefix("media:") {
                if !xml.is_empty() && !used.iter().any(|u| u == mid) {
                    used.push(mid.to_string());
                }
            }
            if e.behind { behind.push_str(&xml) } else { front.push_str(&xml) }
        }
        let seg = &content[open_end..seg_end];
        out.push_str(&content[cursor..open_end]);
        out.push_str(&behind);
        if side == "left" || side == "right" {
            out.push_str(&remap_side(seg, side));
        } else {
            out.push_str(seg);
        }
        out.push_str(&front);
        cursor = seg_end;
    }
    out.push_str(&content[cursor..]);
    let content = out.replacen("</office:automatic-styles>", &format!("{}</office:automatic-styles>", styles.xml), 1);

    let mut styles_xml = pkg.text("styles.xml")?;
    if styles.arrow {
        styles_xml = styles_xml.replacen(
            "<office:styles>",
            "<office:styles><draw:marker draw:name=\"LaArrow\" svg:viewBox=\"0 0 20 30\" svg:d=\"M10 0l-10 30h20z\"/>",
            1,
        );
    }
    let mut manifest = pkg.text("META-INF/manifest.xml")?;
    let mut entries = String::new();
    for mid in &used {
        if let Some(pic) = pictures.get(mid) {
            entries.push_str(&format!(
                " <manifest:file-entry manifest:full-path=\"Pictures/{mid}.{}\" manifest:media-type=\"{}\"/>\n",
                ext_for_mime(&pic.mime),
                pic.mime
            ));
        }
    }
    manifest = manifest.replacen("</manifest:manifest>", &format!("{entries}</manifest:manifest>"), 1);

    let mut w = PackageWriter::new();
    w.stored("mimetype", b"application/vnd.oasis.opendocument.presentation")?;
    for name in pkg.names() {
        match name.as_str() {
            "mimetype" => {}
            "content.xml" => w.deflated(&name, content.as_bytes())?,
            "styles.xml" => w.deflated(&name, styles_xml.as_bytes())?,
            "META-INF/manifest.xml" => w.deflated(&name, manifest.as_bytes())?,
            _ => {
                let data = pkg.bytes(&name, package::MAX_XML_PART)?;
                w.deflated(&name, &data)?;
            }
        }
    }
    for mid in &used {
        if let Some(pic) = pictures.get(mid) {
            w.stored(&format!("Pictures/{mid}.{}", ext_for_mime(&pic.mime)), &pic.bytes)?;
        }
    }
    w.finish()
}

/* ── import ─────────────────────────────────────────────────── */

/// What the graphic styles of a foreign file say about a shape.
#[derive(Default, Clone)]
struct ShapeStyle {
    fill: Option<String>,
    stroke: Option<String>,
    stroke_width: Option<f64>,
    arrow: bool,
}

fn shape_styles(doc: &roxmltree::Document) -> HashMap<String, ShapeStyle> {
    let mut map = HashMap::new();
    for n in doc.descendants().filter(|n| n.has_tag_name((NS_STYLE, "style"))) {
        let Some(name) = n.attribute((NS_STYLE, "name")) else { continue };
        let Some(g) = n.children().find(|c| c.has_tag_name((NS_STYLE, "graphic-properties"))) else { continue };
        let mut s = ShapeStyle::default();
        if g.attribute((NS_DRAW, "fill")) == Some("solid") {
            s.fill = g.attribute((NS_DRAW, "fill-color")).map(str::to_string);
        } else if g.attribute((NS_DRAW, "fill")) == Some("none") {
            s.fill = Some("none".into());
        }
        match g.attribute((NS_DRAW, "stroke")) {
            Some("none") => s.stroke = Some("none".into()),
            Some(_) | None => s.stroke = g.attribute((NS_SVG, "stroke-color")).map(str::to_string),
        }
        s.stroke_width = g.attribute((NS_SVG, "stroke-width")).and_then(length_px);
        s.arrow = g.attribute((NS_DRAW, "marker-end")).is_some_and(|m| !m.is_empty());
        map.insert(name.to_string(), s);
    }
    map
}

fn attr_px(n: &Node, local: &str) -> Option<f64> {
    n.attribute((NS_SVG, local)).and_then(length_px)
}

fn node_text(n: &Node) -> String {
    let mut lines = Vec::new();
    for p in n.descendants().filter(|d| d.has_tag_name((NS_TEXT, "p")) || d.has_tag_name((NS_TEXT, "h"))) {
        let mut s = String::new();
        for d in p.descendants() {
            if d.is_text() {
                s.push_str(d.text().unwrap_or(""));
            } else if d.has_tag_name((NS_TEXT, "s")) || d.has_tag_name((NS_TEXT, "tab")) || d.has_tag_name((NS_TEXT, "line-break")) {
                s.push(' ');
            }
        }
        lines.push(s);
    }
    lines.join("\n").trim_matches('\n').to_string()
}

fn kv_num(kv: &HashMap<String, String>, k: &str) -> f64 {
    kv.get(k).and_then(|v| v.parse().ok()).unwrap_or(0.0)
}

fn kv_str(kv: &HashMap<String, String>, k: &str) -> String {
    kv.get(k).cloned().unwrap_or_default()
}

struct Importer<'a> {
    pkg: &'a mut Package,
    store: &'a mut dyn FnMut(Picture) -> Result<String, AppError>,
    pictures: HashMap<String, Option<String>>,
    count: usize,
    styles: HashMap<String, ShapeStyle>,
}

impl Importer<'_> {
    fn picture(&mut self, href: &str) -> Option<String> {
        let href = href.trim_start_matches("./").trim_end_matches('/').to_string();
        if let Some(id) = self.pictures.get(&href) {
            return id.clone();
        }
        let id = if self.count >= package::MAX_PICTURES || href.contains("://") {
            None
        } else {
            self.count += 1;
            self.pkg
                .bytes(&href, package::MAX_PICTURE)
                .ok()
                .and_then(|b| package::picture_from_bytes(b).ok())
                .and_then(|pic| (self.store)(pic).ok())
        };
        self.pictures.insert(href, id.clone());
        id
    }

    /// The element a page child stands for, if it is one (`None` leaves the
    /// node to the SDK reader).
    fn element(&mut self, n: &Node) -> Option<Element> {
        let name = n.attribute((NS_DRAW, "name")).unwrap_or("");
        let own = kv_parse(name);
        let tag = n.tag_name().name();
        let box_of = |n: &Node| (attr_px(n, "x").unwrap_or(0.0), attr_px(n, "y").unwrap_or(0.0), attr_px(n, "width").unwrap_or(0.0), attr_px(n, "height").unwrap_or(0.0));
        let mut e = Element { header: true, ..Default::default() };
        if let Some((kind, id, kv)) = &own {
            e.id = id.clone();
            e.behind = kv.contains_key("behind");
            e.kind = kind.clone();
        }
        let (x, y, w, h) = box_of(n);
        (e.x, e.y, e.w, e.h) = (x, y, w, h);
        match (tag, n.tag_name().namespace()) {
            ("frame", Some(NS_DRAW)) => {
                if let Some(img) = n.children().find(|c| c.has_tag_name((NS_DRAW, "image"))) {
                    if n.children().any(|c| c.has_tag_name((NS_DRAW, "object"))) {
                        return None;
                    }
                    let href = img.attribute((NS_XLINK, "href"))?;
                    let mid = self.picture(href)?;
                    e.kind = "image".into();
                    e.src = format!("media:{mid}");
                    e.alt = n
                        .children()
                        .find(|c| c.has_tag_name((NS_SVG, "title")) || c.has_tag_name((NS_SVG, "desc")))
                        .and_then(|c| c.text())
                        .unwrap_or("")
                        .to_string();
                    e.fit = "contain".into();
                    if let Some((_, _, kv)) = &own {
                        e.fit = kv_str(kv, "fit");
                        let b: Vec<f64> = kv_str(kv, "box").split(',').filter_map(|v| v.parse().ok()).collect();
                        if b.len() == 4 {
                            (e.x, e.y, e.w, e.h) = (b[0], b[1], b[2], b[3]);
                        }
                    }
                    return Some(e);
                }
                if let Some(table) = n.children().find(|c| c.has_tag_name((NS_TABLE, "table"))) {
                    e.kind = "table".into();
                    e.rows = table
                        .descendants()
                        .filter(|r| r.has_tag_name((NS_TABLE, "table-row")))
                        .map(|r| {
                            r.children()
                                .filter(|c| c.has_tag_name((NS_TABLE, "table-cell")) || c.has_tag_name((NS_TABLE, "covered-table-cell")))
                                .map(|c| node_text(&c))
                                .collect()
                        })
                        .collect();
                    if let Some((_, _, kv)) = &own {
                        e.size = kv_num(kv, "size");
                        e.header = kv_str(kv, "header") != "0";
                    }
                    return Some(e);
                }
                let (kind, _, kv) = own.as_ref()?;
                if kind != "text" {
                    return None;
                }
                e.text = node_text(n);
                e.size = kv_num(kv, "size");
                e.color = kv_str(kv, "color");
                e.align = kv_str(kv, "align");
                e.valign = kv_str(kv, "valign");
                e.fill = kv_str(kv, "fill");
                e.bold = kv.contains_key("b");
                e.italic = kv.contains_key("i");
                Some(e)
            }
            ("rect" | "ellipse" | "custom-shape", Some(NS_DRAW)) => {
                if own.is_none() && name == "Accent" {
                    return None; // the SDK's accent rule belongs to the layout
                }
                e.kind = "shape".into();
                e.text = node_text(n);
                match &own {
                    Some((_, _, kv)) => {
                        e.shape = kv_str(kv, "shape");
                        e.fill = kv_str(kv, "fill");
                        e.stroke = kv_str(kv, "stroke");
                        e.stroke_width = kv_num(kv, "sw");
                        e.size = kv_num(kv, "size");
                        e.color = kv_str(kv, "color");
                        e.align = kv_str(kv, "align");
                        e.bold = kv.contains_key("b");
                    }
                    None => {
                        let geo = n
                            .children()
                            .find(|c| c.has_tag_name((NS_DRAW, "enhanced-geometry")))
                            .and_then(|g| g.attribute((NS_DRAW, "type")))
                            .unwrap_or("");
                        e.shape = if tag == "ellipse" || geo.contains("ellipse") || geo == "circle" { "ellipse".into() } else { "rect".into() };
                        let st = n.attribute((NS_DRAW, "style-name")).and_then(|s| self.styles.get(s)).cloned().unwrap_or_default();
                        e.fill = st.fill.unwrap_or_default();
                        e.stroke = st.stroke.unwrap_or_else(|| "none".into());
                        e.stroke_width = st.stroke_width.unwrap_or(0.0);
                        if !e.text.is_empty() {
                            e.color = "auto".into();
                        }
                    }
                }
                Some(e)
            }
            ("line" | "connector", Some(NS_DRAW)) => {
                let (x1, y1, x2, y2) = (attr_px(n, "x1")?, attr_px(n, "y1")?, attr_px(n, "x2")?, attr_px(n, "y2")?);
                e.kind = "shape".into();
                (e.x, e.y, e.w, e.h) = (x1, y1, x2 - x1, y2 - y1);
                match &own {
                    Some((_, _, kv)) => {
                        e.shape = kv_str(kv, "shape");
                        e.fill = kv_str(kv, "fill");
                        e.stroke = kv_str(kv, "stroke");
                        e.stroke_width = kv_num(kv, "sw");
                    }
                    None => {
                        let st = n.attribute((NS_DRAW, "style-name")).and_then(|s| self.styles.get(s)).cloned().unwrap_or_default();
                        e.shape = if st.arrow { "arrow".into() } else { "line".into() };
                        e.stroke = st.stroke.filter(|s| s != "none").unwrap_or_else(|| "ink".into());
                        e.stroke_width = st.stroke_width.unwrap_or(0.0).max(1.0);
                    }
                }
                Some(e)
            }
            _ => None,
        }
    }

    /// Walk a page (and foreign groups), collecting elements and the byte
    /// ranges they occupy in `content.xml`.
    fn walk(&mut self, parent: &Node, slide_side: &mut String, elements: &mut Vec<Element>, ranges: &mut Vec<std::ops::Range<usize>>) {
        for n in parent.children().filter(|n| n.is_element()) {
            if n.has_tag_name((NS_PRESENTATION, "notes")) {
                continue;
            }
            if n.has_tag_name((NS_DRAW, "g")) {
                let name = n.attribute((NS_DRAW, "name")).unwrap_or("");
                if let Some(rest) = name.strip_prefix("la:slide") {
                    if let Some(side) = rest.split(';').find_map(|p| p.strip_prefix("side=")) {
                        *slide_side = side.to_string();
                    }
                    ranges.push(n.range());
                    continue;
                }
                self.walk(&n, slide_side, elements, ranges);
                continue;
            }
            if elements.len() >= model::MAX_ELEMENTS {
                continue;
            }
            if let Some(e) = self.element(&n) {
                elements.push(e);
                ranges.push(n.range());
            }
        }
    }
}

/// Read an `.odp`: layout text through the SDK reader, elements here.
/// Pictures go through `store`, which returns their media id.
pub fn odp_to_deck(bytes: &[u8], store: &mut dyn FnMut(Picture) -> Result<String, AppError>) -> Result<Vec<DeckSlide>, AppError> {
    let mut pkg = Package::open(bytes)?;
    let xml = pkg.text("content.xml")?;
    let doc = roxmltree::Document::parse(&xml).map_err(|e| AppError::BadRequest(format!("Invalid ODP content.xml: {e}")))?;
    let styles = shape_styles(&doc);
    let mut imp = Importer { pkg: &mut pkg, store, pictures: HashMap::new(), count: 0, styles };

    let mut per_page: Vec<(String, Vec<Element>)> = Vec::new();
    let mut ranges: Vec<std::ops::Range<usize>> = Vec::new();
    if let Some(pres) = doc.descendants().find(|n| n.has_tag_name((NS_OFFICE, "presentation"))) {
        for page in pres.children().filter(|n| n.has_tag_name((NS_DRAW, "page"))) {
            if page.attribute((NS_PRESENTATION, "class")) == Some("notes") {
                continue;
            }
            if per_page.len() >= model::MAX_SLIDES {
                break;
            }
            let mut side = String::from("none");
            let mut elements = Vec::new();
            imp.walk(&page, &mut side, &mut elements, &mut ranges);
            per_page.push((side, elements));
        }
    }

    // The layout text: the SDK reader on content.xml without the elements.
    ranges.sort_by_key(|r| r.start);
    let mut cleaned = String::with_capacity(xml.len());
    let mut at = 0;
    for r in &ranges {
        if r.start < at {
            continue;
        }
        cleaned.push_str(&xml[at..r.start]);
        at = r.end;
    }
    cleaned.push_str(&xml[at..]);
    let mut w = PackageWriter::new();
    w.stored("mimetype", b"application/vnd.oasis.opendocument.presentation")?;
    w.deflated("content.xml", cleaned.as_bytes())?;
    let base = odp::odp_to_slides(&w.finish()?)?;

    let mut slides: Vec<DeckSlide> = base.into_iter().take(model::MAX_SLIDES).map(DeckSlide::from_base).collect();
    for (i, (side, elements)) in per_page.into_iter().enumerate() {
        if i >= slides.len() {
            if elements.is_empty() {
                continue;
            }
            let mut blank = DeckSlide::blank();
            blank.base.layout = "blank".into();
            slides.push(blank);
        }
        let s = &mut slides[i];
        s.image_side = side;
        s.elements = elements;
    }
    let _ = NS_FO;
    Ok(slides.into_iter().map(model::canonical_slide).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A 2×1 PNG (red, blue).
    pub const PNG: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02,
        0x00, 0x00, 0x00, 0x7B, 0x40, 0xE8, 0xDD, 0x00, 0x00, 0x00, 0x0F, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0xF8, 0xCF, 0xC0, 0x00, 0x00, 0x00, 0xFF, 0xFF,
        0x03, 0x00, 0x06, 0x05, 0x02, 0xFE, 0x8C, 0x6B, 0x2C, 0x52, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];

    fn deck() -> Vec<DeckSlide> {
        let slides: Vec<DeckSlide> = serde_json::from_value(json!([
            { "layout": "title", "title": "Hello", "subtitle": "World", "transition": "fade", "notes": "Say hi",
              "elements": [{ "id": "bg", "kind": "image", "src": "media:pic1", "x": 0, "y": 0, "w": 640, "h": 360, "fit": "cover", "behind": true, "alt": "Sky" }] },
            { "layout": "content", "title": "Facts", "bullets": ["One", "Two"], "image_side": "left",
              "elements": [
                { "id": "p", "kind": "image", "src": "media:pic1", "x": 0, "y": 0, "w": 320, "h": 360, "fit": "cover" },
                { "id": "t1", "kind": "table", "rows": [["A", "B"], ["1", "2"], ["3", "4"]], "x": 340, "y": 200, "w": 260, "h": 120, "header": false }
              ] },
            { "layout": "blank", "elements": [
                { "id": "tx", "kind": "text", "text": "Free\ntext", "x": 40, "y": 40, "w": 200, "h": 80, "size": 24, "bold": true, "color": "accent", "align": "center", "fill": "#eeeeee" },
                { "id": "r", "kind": "shape", "shape": "rect", "x": 300, "y": 40, "w": 100, "h": 60, "text": "Box" },
                { "id": "o", "kind": "shape", "shape": "ellipse", "x": 420, "y": 40, "w": 100, "h": 60, "fill": "none", "stroke": "ink", "stroke_width": 3 },
                { "id": "a", "kind": "shape", "shape": "arrow", "x": 500, "y": 300, "w": -200, "h": -50 }
            ] }
        ]))
        .unwrap();
        slides.into_iter().map(model::canonical_slide).collect()
    }

    fn pictures() -> HashMap<String, Picture> {
        let mut m = HashMap::new();
        m.insert("pic1".to_string(), package::picture_from_bytes(PNG.to_vec()).unwrap());
        m
    }

    #[test]
    fn export_is_a_valid_package_with_the_elements() {
        let bytes = deck_to_odp("ocean", &deck(), &pictures()).unwrap();
        let mut pkg = Package::open(&bytes).unwrap();
        assert_eq!(pkg.names()[0], "mimetype");
        let content = pkg.text("content.xml").unwrap();
        roxmltree::Document::parse(&content).expect("content.xml parses");
        roxmltree::Document::parse(&pkg.text("styles.xml").unwrap()).expect("styles.xml parses");
        let manifest = pkg.text("META-INF/manifest.xml").unwrap();
        assert!(manifest.contains("Pictures/pic1.png"));
        assert!(pkg.has("Pictures/pic1.png"));
        assert_eq!(content.matches("Pictures/pic1.png").count(), 2);
        assert!(content.contains("<table:table>") && content.contains("draw:marker-end=\"LaArrow\""));
        assert!(pkg.text("styles.xml").unwrap().contains("LaArrow"));
        // The content slide's title frame moved into the right half.
        assert!(content.contains("la:slide;side=left"));
    }

    #[test]
    fn round_trip_restores_elements_and_text() {
        let original = deck();
        let bytes = deck_to_odp("aurora", &original, &pictures()).unwrap();
        let mut stored = Vec::new();
        let back = odp_to_deck(&bytes, &mut |pic: Picture| {
            stored.push(pic.mime.clone());
            Ok(format!("new{}", stored.len()))
        })
        .unwrap();
        assert_eq!(stored, vec!["image/png"], "a picture used twice is stored once");
        assert_eq!(back.len(), 3);
        assert_eq!((back[0].base.title.as_str(), back[0].base.notes.as_str(), back[0].base.transition.as_str()), ("Hello", "Say hi", "fade"));
        assert_eq!(back[1].base.bullets, vec!["One", "Two"], "a table's cells never become bullets");
        assert_eq!(back[1].image_side, "left");
        for (a, b) in original.iter().zip(&back) {
            assert_eq!(a.elements.len(), b.elements.len());
            for (x, y) in a.elements.iter().zip(&b.elements) {
                assert_eq!((x.id.as_str(), x.kind.as_str(), x.behind), (y.id.as_str(), y.kind.as_str(), y.behind));
                for (p, q) in [(x.x, y.x), (x.y, y.y), (x.w, y.w), (x.h, y.h)] {
                    assert!((p - q).abs() < 0.5, "{} geometry {p} vs {q}", x.id);
                }
                assert_eq!((x.text.as_str(), &x.rows, x.header, x.fit.as_str()), (y.text.as_str(), &y.rows, y.header, y.fit.as_str()));
                assert_eq!((x.shape.as_str(), x.fill.as_str(), x.stroke.as_str(), x.size, x.bold), (y.shape.as_str(), y.fill.as_str(), y.stroke.as_str(), y.size, y.bold));
                if x.kind == "image" {
                    assert_eq!(y.src, "media:new1");
                    assert_eq!(x.alt, y.alt);
                }
            }
        }
    }

    #[test]
    fn plain_decks_export_exactly_as_the_sdk_writes_them() {
        let slides: Vec<DeckSlide> = vec![model::canonical_slide(serde_json::from_value(json!({ "title": "x" })).unwrap())];
        let ours = deck_to_odp("aurora", &slides, &HashMap::new()).unwrap();
        let sdk = odp::slides_to_odp("aurora", &[slides[0].base.clone()]).unwrap();
        // Part by part: every part also has the time it was written, in steps of two seconds.
        let parts = |bytes: Vec<u8>| -> Vec<(String, bool, Vec<u8>)> {
            let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
            (0..zip.len())
                .map(|i| {
                    let mut f = zip.by_index(i).unwrap();
                    let mut data = Vec::new();
                    std::io::Read::read_to_end(&mut f, &mut data).unwrap();
                    (f.name().to_string(), f.compression() == zip::CompressionMethod::Stored, data)
                })
                .collect()
        };
        assert_eq!(parts(ours), parts(sdk));
    }

    #[test]
    fn foreign_pictures_and_shapes_are_read() {
        let content = r##"<?xml version="1.0" encoding="UTF-8"?>
<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:svg="urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0" xmlns:presentation="urn:oasis:names:tc:opendocument:xmlns:presentation:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:xlink="http://www.w3.org/1999/xlink" xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0" office:version="1.2">
<office:automatic-styles><style:style style:name="gr1" style:family="graphic"><style:graphic-properties draw:fill="solid" draw:fill-color="#ff0000" draw:stroke="none"/></style:style></office:automatic-styles>
<office:body><office:presentation>
<draw:page draw:name="p1" presentation:class="outline">
<draw:frame presentation:class="title" svg:x="2cm" svg:y="1cm" svg:width="20cm" svg:height="2cm"><draw:text-box><text:p>Foreign title</text:p></draw:text-box></draw:frame>
<draw:frame svg:x="1cm" svg:y="4cm" svg:width="7cm" svg:height="7cm"><draw:image xlink:href="Pictures/x.png"/></draw:frame>
<draw:custom-shape draw:style-name="gr1" svg:x="14cm" svg:y="5cm" svg:width="4cm" svg:height="2cm"><text:p>Label</text:p><draw:enhanced-geometry draw:type="ellipse"/></draw:custom-shape>
</draw:page>
</office:presentation></office:body></office:document-content>"##;
        let mut w = PackageWriter::new();
        w.stored("mimetype", b"application/vnd.oasis.opendocument.presentation").unwrap();
        w.deflated("content.xml", content.as_bytes()).unwrap();
        w.stored("Pictures/x.png", PNG).unwrap();
        let bytes = w.finish().unwrap();
        let slides = odp_to_deck(&bytes, &mut |_p| Ok("m1".into())).unwrap();
        assert_eq!(slides.len(), 1);
        assert_eq!(slides[0].base.title, "Foreign title");
        assert!(!slides[0].base.bullets.iter().any(|b| b.contains("Label")), "{:?}", slides[0].base.bullets);
        let e = &slides[0].elements;
        assert_eq!(e.len(), 2);
        assert_eq!((e[0].kind.as_str(), e[0].src.as_str()), ("image", "media:m1"));
        assert!((e[0].w - px_from_cm(7.0)).abs() < 0.01);
        assert_eq!((e[1].shape.as_str(), e[1].fill.as_str(), e[1].text.as_str()), ("ellipse", "#ff0000", "Label"));
    }

    #[test]
    fn lengths() {
        assert_eq!(length_px("28cm"), Some(640.0));
        assert!((length_px("10mm").unwrap() - px_from_cm(1.0)).abs() < 1e-9);
        assert_eq!(length_px("12px"), Some(12.0));
        assert_eq!(length_px("bogus"), None);
    }
}
