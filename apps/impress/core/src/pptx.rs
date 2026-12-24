//! PowerPoint (`.pptx`, Office Open XML) export and import.
//!
//! **Export** draws every slide from the same layout description the editor
//! and the `.odp` writer use (`odp_spec`): the background (solid or a
//! gradient), the accent rules, each text box at its place with its font,
//! size, weight, colour, fixed line height, tracking and bullets. The
//! layout's title/subtitle/body boxes are real placeholders (with an explicit
//! position), so PowerPoint's outline and accessibility tools see them.
//! Elements become pictures (`p:pic`), text boxes and shapes (`p:sp`), lines
//! and arrows (`p:cxnSp`) and tables (`a:tbl`). Speaker notes are notes
//! slides; transitions are `p:transition`.
//!
//! Everything the importer needs to restore a deck written here exactly is in
//! the shape names: the slide's `p:cSld name` carries
//! `la:layout=…;side=…;transition=…;reveal=…;fit=…`, layout boxes are named
//! `la:box:<field>` and elements `la:<kind>:<id>;key=value;…`.
//!
//! **Import** restores such files exactly and approximates foreign ones:
//! title placeholders become the slide title, a centred title makes a title
//! slide, one body placeholder makes a content slide (its paragraphs are the
//! bullets), two make a two-column slide; free text boxes, pictures, tables
//! and simple shapes become elements at their place.

use std::collections::HashMap;

use roxmltree::{Document, Node};

use lite_compat::errors::AppError;
use lite_compat::odp;
use lite_compat::odp_spec::{self as spec, Background, Palette, TextBox, VAlign};

use crate::model::{self, DeckSlide, Element};
use crate::package::{contain_box, cover_crop, ext_for_mime, picture_from_bytes, xml_escape, Package, PackageWriter, Picture, MAX_PICTURE, MAX_PICTURES};

const NS_P: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";
const NS_A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const NS_R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const NS_PKG_REL: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

/// EMU per page pixel: the 640 px page is 12 192 000 EMU (13.333 in) wide.
const EMU_PER_PX: f64 = 19050.0;
const SLIDE_CX: i64 = 12_192_000;
const SLIDE_CY: i64 = 6_858_000;

const DECL: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";
const NSDECL: &str = "xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\"";

fn emu(px: f64) -> i64 {
    (px * EMU_PER_PX).round() as i64
}

/// Hundredths of a point (font sizes, paragraph spacing).
fn pt100(px: f64) -> i64 {
    (spec::px_to_pt(px) * 100.0).round() as i64
}

fn hex(c: &str) -> String {
    c.trim_start_matches('#').to_ascii_uppercase()
}

fn srgb_fill(c: &str) -> String {
    format!("<a:solidFill><a:srgbClr val=\"{}\"/></a:solidFill>", hex(c))
}

fn fmt_num(v: f64) -> String {
    let r = (v * 100.0).round() / 100.0;
    if r.fract() == 0.0 {
        format!("{}", r as i64)
    } else {
        format!("{r}")
    }
}

// ─────────────────────────────────────────────────────────────
// Export
// ─────────────────────────────────────────────────────────────

/// Build a `.pptx` from a deck. `pictures` is keyed by media id (the part
/// after `media:`); a picture element whose media is missing is left out.
pub fn deck_to_pptx(title: &str, theme: &str, slides: &[DeckSlide], pictures: &HashMap<String, Picture>) -> Result<Vec<u8>, AppError> {
    let theme = odp::normalize_theme(theme);
    let palette = spec::palette(&theme);

    // One package part per distinct picture.
    let mut media: Vec<(String, String)> = Vec::new(); // (media id, part name)
    let mut media_part = |id: &str| -> Option<String> {
        let pic = pictures.get(id)?;
        if let Some((_, part)) = media.iter().find(|(m, _)| m == id) {
            return Some(part.clone());
        }
        let part = format!("image{}.{}", media.len() + 1, ext_for_mime(&pic.mime));
        media.push((id.to_string(), part.clone()));
        Some(part)
    };

    let mut slide_parts: Vec<(String, String)> = Vec::new(); // (slide xml, rels xml)
    let mut notes_parts: Vec<Option<String>> = Vec::new();
    for (i, slide) in slides.iter().enumerate() {
        let mut rels: Vec<(String, String, String)> = vec![("rId1".into(), format!("{REL}/slideLayout"), "../slideLayouts/slideLayout1.xml".into())];
        let has_notes = !slide.base.notes.trim().is_empty();
        if has_notes {
            rels.push(("rId2".into(), format!("{REL}/notesSlide"), format!("../notesSlides/notesSlide{}.xml", i + 1)));
        }
        let mut image_rel = |id: &str| -> Option<String> {
            let part = media_part(id)?;
            let target = format!("../media/{part}");
            if let Some((rid, _, _)) = rels.iter().find(|(_, _, t)| *t == target) {
                return Some(rid.clone());
            }
            let rid = format!("rId{}", rels.len() + 1);
            rels.push((rid.clone(), format!("{REL}/image"), target));
            Some(rid)
        };
        let xml = slide_xml(slide, &palette, pictures, &mut image_rel);
        slide_parts.push((xml, rels_xml(&rels)));
        notes_parts.push(has_notes.then(|| notes_xml(&slide.base.notes)));
    }

    let mut w = PackageWriter::new();
    w.deflated("[Content_Types].xml", content_types(slides.len(), &notes_parts).as_bytes())?;
    w.deflated(
        "_rels/.rels",
        rels_xml_pkg(&[
            ("rId1", format!("{REL}/officeDocument"), "ppt/presentation.xml".into()),
            ("rId2", "http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties".into(), "docProps/core.xml".into()),
            ("rId3", format!("{REL}/extended-properties"), "docProps/app.xml".into()),
        ])
        .as_bytes(),
    )?;
    w.deflated("docProps/core.xml", core_xml(title).as_bytes())?;
    w.deflated("docProps/app.xml", app_xml(slides.len()).as_bytes())?;
    w.deflated("ppt/presentation.xml", presentation_xml(slides.len()).as_bytes())?;

    let mut prels: Vec<(String, String, String)> = vec![
        ("rId1".into(), format!("{REL}/slideMaster"), "slideMasters/slideMaster1.xml".into()),
        ("rId2".into(), format!("{REL}/notesMaster"), "notesMasters/notesMaster1.xml".into()),
        ("rId3".into(), format!("{REL}/theme"), "theme/theme1.xml".into()),
        ("rId4".into(), format!("{REL}/presProps"), "presProps.xml".into()),
        ("rId5".into(), format!("{REL}/viewProps"), "viewProps.xml".into()),
        ("rId6".into(), format!("{REL}/tableStyles"), "tableStyles.xml".into()),
    ];
    for i in 0..slides.len() {
        prels.push((format!("rId{}", 7 + i), format!("{REL}/slide"), format!("slides/slide{}.xml", i + 1)));
    }
    w.deflated("ppt/_rels/presentation.xml.rels", rels_xml(&prels).as_bytes())?;
    w.deflated("ppt/presProps.xml", format!("{DECL}<p:presentationPr {NSDECL}/>").as_bytes())?;
    w.deflated(
        "ppt/viewProps.xml",
        format!("{DECL}<p:viewPr {NSDECL}><p:gridSpacing cx=\"76200\" cy=\"76200\"/></p:viewPr>").as_bytes(),
    )?;
    w.deflated(
        "ppt/tableStyles.xml",
        format!("{DECL}<a:tblStyleLst xmlns:a=\"{NS_A}\" def=\"{{5C22544A-7EE6-4342-B048-85BDC9FD1C3A}}\"/>").as_bytes(),
    )?;
    w.deflated("ppt/theme/theme1.xml", theme_xml(&palette, "LiteAura").as_bytes())?;
    w.deflated("ppt/theme/theme2.xml", theme_xml(&palette, "LiteAura Notes").as_bytes())?;
    w.deflated("ppt/slideMasters/slideMaster1.xml", master_xml(&palette).as_bytes())?;
    w.deflated(
        "ppt/slideMasters/_rels/slideMaster1.xml.rels",
        rels_xml(&[
            ("rId1".into(), format!("{REL}/slideLayout"), "../slideLayouts/slideLayout1.xml".into()),
            ("rId2".into(), format!("{REL}/theme"), "../theme/theme1.xml".into()),
        ])
        .as_bytes(),
    )?;
    w.deflated("ppt/slideLayouts/slideLayout1.xml", layout_xml().as_bytes())?;
    w.deflated(
        "ppt/slideLayouts/_rels/slideLayout1.xml.rels",
        rels_xml(&[("rId1".into(), format!("{REL}/slideMaster"), "../slideMasters/slideMaster1.xml".into())]).as_bytes(),
    )?;
    w.deflated("ppt/notesMasters/notesMaster1.xml", notes_master_xml().as_bytes())?;
    w.deflated(
        "ppt/notesMasters/_rels/notesMaster1.xml.rels",
        rels_xml(&[("rId1".into(), format!("{REL}/theme"), "../theme/theme2.xml".into())]).as_bytes(),
    )?;
    for (i, (xml, rels)) in slide_parts.iter().enumerate() {
        w.deflated(&format!("ppt/slides/slide{}.xml", i + 1), xml.as_bytes())?;
        w.deflated(&format!("ppt/slides/_rels/slide{}.xml.rels", i + 1), rels.as_bytes())?;
    }
    for (i, notes) in notes_parts.iter().enumerate() {
        if let Some(xml) = notes {
            w.deflated(&format!("ppt/notesSlides/notesSlide{}.xml", i + 1), xml.as_bytes())?;
            w.deflated(
                &format!("ppt/notesSlides/_rels/notesSlide{}.xml.rels", i + 1),
                rels_xml(&[
                    ("rId1".into(), format!("{REL}/notesMaster"), "../notesMasters/notesMaster1.xml".into()),
                    ("rId2".into(), format!("{REL}/slide"), format!("../slides/slide{}.xml", i + 1)),
                ])
                .as_bytes(),
            )?;
        }
    }
    for (id, part) in &media {
        if let Some(pic) = pictures.get(id) {
            w.stored(&format!("ppt/media/{part}"), &pic.bytes)?;
        }
    }
    w.finish()
}

fn rels_xml(rels: &[(String, String, String)]) -> String {
    let mut s = format!("{DECL}<Relationships xmlns=\"{NS_PKG_REL}\">");
    for (id, ty, target) in rels {
        s.push_str(&format!("<Relationship Id=\"{id}\" Type=\"{ty}\" Target=\"{}\"/>", xml_escape(target)));
    }
    s.push_str("</Relationships>");
    s
}

fn rels_xml_pkg(rels: &[(&str, String, String)]) -> String {
    let owned: Vec<(String, String, String)> = rels.iter().map(|(a, b, c)| (a.to_string(), b.clone(), c.clone())).collect();
    rels_xml(&owned)
}

fn content_types(slides: usize, notes: &[Option<String>]) -> String {
    let pml = "application/vnd.openxmlformats-officedocument.presentationml";
    let mut s = format!(
        "{DECL}<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
         <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
         <Default Extension=\"xml\" ContentType=\"application/xml\"/>\
         <Default Extension=\"png\" ContentType=\"image/png\"/>\
         <Default Extension=\"jpeg\" ContentType=\"image/jpeg\"/>\
         <Default Extension=\"jpg\" ContentType=\"image/jpeg\"/>\
         <Default Extension=\"gif\" ContentType=\"image/gif\"/>\
         <Default Extension=\"bmp\" ContentType=\"image/bmp\"/>\
         <Default Extension=\"webp\" ContentType=\"image/webp\"/>\
         <Override PartName=\"/ppt/presentation.xml\" ContentType=\"{pml}.presentation.main+xml\"/>\
         <Override PartName=\"/ppt/slideMasters/slideMaster1.xml\" ContentType=\"{pml}.slideMaster+xml\"/>\
         <Override PartName=\"/ppt/slideLayouts/slideLayout1.xml\" ContentType=\"{pml}.slideLayout+xml\"/>\
         <Override PartName=\"/ppt/notesMasters/notesMaster1.xml\" ContentType=\"{pml}.notesMaster+xml\"/>\
         <Override PartName=\"/ppt/theme/theme1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.theme+xml\"/>\
         <Override PartName=\"/ppt/theme/theme2.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.theme+xml\"/>\
         <Override PartName=\"/ppt/presProps.xml\" ContentType=\"{pml}.presProps+xml\"/>\
         <Override PartName=\"/ppt/viewProps.xml\" ContentType=\"{pml}.viewProps+xml\"/>\
         <Override PartName=\"/ppt/tableStyles.xml\" ContentType=\"{pml}.tableStyles+xml\"/>\
         <Override PartName=\"/docProps/core.xml\" ContentType=\"application/vnd.openxmlformats-package.core-properties+xml\"/>\
         <Override PartName=\"/docProps/app.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.extended-properties+xml\"/>"
    );
    for i in 1..=slides {
        s.push_str(&format!("<Override PartName=\"/ppt/slides/slide{i}.xml\" ContentType=\"{pml}.slide+xml\"/>"));
    }
    for (i, n) in notes.iter().enumerate() {
        if n.is_some() {
            s.push_str(&format!("<Override PartName=\"/ppt/notesSlides/notesSlide{}.xml\" ContentType=\"{pml}.notesSlide+xml\"/>", i + 1));
        }
    }
    s.push_str("</Types>");
    s
}

fn core_xml(title: &str) -> String {
    format!(
        "{DECL}<cp:coreProperties xmlns:cp=\"http://schemas.openxmlformats.org/package/2006/metadata/core-properties\" \
         xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:dcterms=\"http://purl.org/dc/terms/\" \
         xmlns:dcmitype=\"http://purl.org/dc/dcmitype/\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\">\
         <dc:title>{}</dc:title><dc:creator>LiteAura Impress</dc:creator></cp:coreProperties>",
        xml_escape(title)
    )
}

fn app_xml(slides: usize) -> String {
    format!(
        "{DECL}<Properties xmlns=\"http://schemas.openxmlformats.org/officeDocument/2006/extended-properties\" \
         xmlns:vt=\"http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes\">\
         <Application>LiteAura Impress</Application><PresentationFormat>Widescreen</PresentationFormat><Slides>{slides}</Slides></Properties>"
    )
}

fn presentation_xml(slides: usize) -> String {
    let mut ids = String::new();
    for i in 0..slides {
        ids.push_str(&format!("<p:sldId id=\"{}\" r:id=\"rId{}\"/>", 256 + i, 7 + i));
    }
    let sld = if slides > 0 { format!("<p:sldIdLst>{ids}</p:sldIdLst>") } else { String::new() };
    format!(
        "{DECL}<p:presentation {NSDECL} saveSubsetFonts=\"1\">\
         <p:sldMasterIdLst><p:sldMasterId id=\"2147483648\" r:id=\"rId1\"/></p:sldMasterIdLst>\
         <p:notesMasterIdLst><p:notesMasterId r:id=\"rId2\"/></p:notesMasterIdLst>{sld}\
         <p:sldSz cx=\"{SLIDE_CX}\" cy=\"{SLIDE_CY}\"/><p:notesSz cx=\"6858000\" cy=\"9144000\"/>\
         <p:defaultTextStyle><a:lvl1pPr><a:defRPr sz=\"1800\"><a:latin typeface=\"{t}\"/></a:defRPr></a:lvl1pPr></p:defaultTextStyle>\
         </p:presentation>",
        t = spec::FONT_TEXT
    )
}

fn theme_xml(p: &Palette, name: &str) -> String {
    let c = |n: &str, v: &str| format!("<a:{n}><a:srgbClr val=\"{}\"/></a:{n}>", hex(v));
    let fills = "<a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill>".repeat(3);
    let lines: String = [9525, 25400, 38100]
        .iter()
        .map(|w| format!("<a:ln w=\"{w}\"><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill></a:ln>"))
        .collect();
    format!(
        "{DECL}<a:theme xmlns:a=\"{NS_A}\" name=\"{name}\"><a:themeElements>\
         <a:clrScheme name=\"{name}\">{dk1}{lt1}{dk2}{lt2}{a1}{a2}{a3}{a4}{a5}{a6}{hl}{fhl}</a:clrScheme>\
         <a:fontScheme name=\"{name}\"><a:majorFont><a:latin typeface=\"{disp}\"/><a:ea typeface=\"\"/><a:cs typeface=\"\"/></a:majorFont>\
         <a:minorFont><a:latin typeface=\"{text}\"/><a:ea typeface=\"\"/><a:cs typeface=\"\"/></a:minorFont></a:fontScheme>\
         <a:fmtScheme name=\"{name}\"><a:fillStyleLst>{fills}</a:fillStyleLst><a:lnStyleLst>{lines}</a:lnStyleLst>\
         <a:effectStyleLst><a:effectStyle><a:effectLst/></a:effectStyle><a:effectStyle><a:effectLst/></a:effectStyle><a:effectStyle><a:effectLst/></a:effectStyle></a:effectStyleLst>\
         <a:bgFillStyleLst>{fills}</a:bgFillStyleLst></a:fmtScheme></a:themeElements><a:objectDefaults/><a:extraClrSchemeLst/></a:theme>",
        dk1 = c("dk1", &p.ink),
        lt1 = c("lt1", &p.light),
        dk2 = c("dk2", &p.dark_a),
        lt2 = c("lt2", "#f1f5f9"),
        a1 = c("accent1", &p.accent),
        a2 = c("accent2", &p.dark_b),
        a3 = c("accent3", &p.section_b),
        a4 = c("accent4", &p.body),
        a5 = c("accent5", &p.dark_a),
        a6 = c("accent6", &model::mix(&p.accent, "#ffffff", 0.5)),
        hl = c("hlink", &p.accent),
        fhl = c("folHlink", &p.section_b),
        disp = spec::FONT_DISPLAY,
        text = spec::FONT_TEXT,
    )
}

const GROUP_HEAD: &str = "<p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr>\
<p:grpSpPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"0\" cy=\"0\"/><a:chOff x=\"0\" y=\"0\"/><a:chExt cx=\"0\" cy=\"0\"/></a:xfrm></p:grpSpPr>";

fn master_xml(p: &Palette) -> String {
    let ph = |id: u32, name: &str, ty: &str, x: f64, y: f64, w: f64, h: f64| {
        format!(
            "<p:sp><p:nvSpPr><p:cNvPr id=\"{id}\" name=\"{name}\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"{ty}\"{idx}/></p:nvPr></p:nvSpPr>\
             <p:spPr><a:xfrm><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></p:spPr>\
             <p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:endParaRPr lang=\"en-US\"/></a:p></p:txBody></p:sp>",
            emu(x),
            emu(y),
            emu(w),
            emu(h),
            idx = if ty == "body" { " idx=\"1\"" } else { "" }
        )
    };
    let level = |size: f64, font: &str, color: &str, bold: bool| {
        format!(
            "<a:lvl1pPr marL=\"0\" indent=\"0\"><a:buNone/><a:defRPr sz=\"{}\" b=\"{}\">{}<a:latin typeface=\"{font}\"/></a:defRPr></a:lvl1pPr>",
            pt100(size),
            if bold { 1 } else { 0 },
            srgb_fill(color)
        )
    };
    format!(
        "{DECL}<p:sldMaster {NSDECL}><p:cSld><p:bg><p:bgPr>{bg}<a:effectLst/></p:bgPr></p:bg><p:spTree>{GROUP_HEAD}{t}{b}</p:spTree></p:cSld>\
         <p:clrMap bg1=\"lt1\" tx1=\"dk1\" bg2=\"lt2\" tx2=\"dk2\" accent1=\"accent1\" accent2=\"accent2\" accent3=\"accent3\" accent4=\"accent4\" accent5=\"accent5\" accent6=\"accent6\" hlink=\"hlink\" folHlink=\"folHlink\"/>\
         <p:sldLayoutIdLst><p:sldLayoutId id=\"2147483649\" r:id=\"rId1\"/></p:sldLayoutIdLst>\
         <p:txStyles><p:titleStyle>{ts}</p:titleStyle><p:bodyStyle>{bs}</p:bodyStyle><p:otherStyle>{os}</p:otherStyle></p:txStyles></p:sldMaster>",
        bg = srgb_fill(&p.light),
        t = ph(2, "Title Placeholder 1", "title", 52.0, 16.0, 536.0, 70.0),
        b = ph(3, "Text Placeholder 2", "body", 52.0, 120.0, 536.0, 212.0),
        ts = level(32.0, spec::FONT_DISPLAY, &p.ink, true),
        bs = level(19.0, spec::FONT_TEXT, &p.body, false),
        os = level(19.0, spec::FONT_TEXT, &p.body, false),
    )
}

fn layout_xml() -> String {
    format!(
        "{DECL}<p:sldLayout {NSDECL} type=\"blank\" preserve=\"1\"><p:cSld name=\"Blank\"><p:spTree>{GROUP_HEAD}</p:spTree></p:cSld>\
         <p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sldLayout>"
    )
}

/// The theme pages of notes get when the deck has none to share.
pub fn notes_theme_xml() -> String {
    theme_xml(&spec::palette(""), "Notes")
}

/// The page all pages of notes stand on.
pub fn notes_master_xml() -> String {
    format!(
        "{DECL}<p:notesMaster {NSDECL}><p:cSld><p:spTree>{GROUP_HEAD}\
         <p:sp><p:nvSpPr><p:cNvPr id=\"2\" name=\"Slide Image Placeholder 1\"/><p:cNvSpPr><a:spLocks noGrp=\"1\" noRot=\"1\" noChangeAspect=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"sldImg\" idx=\"2\"/></p:nvPr></p:nvSpPr>\
         <p:spPr><a:xfrm><a:off x=\"381000\" y=\"685800\"/><a:ext cx=\"6096000\" cy=\"3429000\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></p:spPr></p:sp>\
         <p:sp><p:nvSpPr><p:cNvPr id=\"3\" name=\"Notes Placeholder 2\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"body\" sz=\"quarter\" idx=\"3\"/></p:nvPr></p:nvSpPr>\
         <p:spPr><a:xfrm><a:off x=\"685800\" y=\"4400550\"/><a:ext cx=\"5486400\" cy=\"3600450\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></p:spPr>\
         <p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:endParaRPr lang=\"en-US\"/></a:p></p:txBody></p:sp>\
         </p:spTree></p:cSld>\
         <p:clrMap bg1=\"lt1\" tx1=\"dk1\" bg2=\"lt2\" tx2=\"dk2\" accent1=\"accent1\" accent2=\"accent2\" accent3=\"accent3\" accent4=\"accent4\" accent5=\"accent5\" accent6=\"accent6\" hlink=\"hlink\" folHlink=\"folHlink\"/>\
         <p:notesStyle><a:lvl1pPr><a:defRPr sz=\"1200\"/></a:lvl1pPr></p:notesStyle></p:notesMaster>"
    )
}

fn notes_xml(notes: &str) -> String {
    let paras: String = notes
        .trim_matches('\n')
        .split('\n')
        .map(|l| {
            let l = l.trim_end();
            if l.is_empty() {
                "<a:p><a:endParaRPr lang=\"en-US\"/></a:p>".to_string()
            } else {
                format!("<a:p><a:r><a:rPr lang=\"en-US\" dirty=\"0\"/><a:t>{}</a:t></a:r></a:p>", xml_escape(l))
            }
        })
        .collect();
    format!(
        "{DECL}<p:notes {NSDECL}><p:cSld><p:spTree>{GROUP_HEAD}\
         <p:sp><p:nvSpPr><p:cNvPr id=\"2\" name=\"Slide Image Placeholder 1\"/><p:cNvSpPr><a:spLocks noGrp=\"1\" noRot=\"1\" noChangeAspect=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"sldImg\"/></p:nvPr></p:nvSpPr><p:spPr/></p:sp>\
         <p:sp><p:nvSpPr><p:cNvPr id=\"3\" name=\"Notes Placeholder 2\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"body\" idx=\"1\"/></p:nvPr></p:nvSpPr><p:spPr/>\
         <p:txBody><a:bodyPr/><a:lstStyle/>{paras}</p:txBody></p:sp></p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:notes>"
    )
}

/* ── one slide ──────────────────────────────────────────────── */

struct Ids(u32);
impl Ids {
    fn next(&mut self) -> u32 {
        self.0 += 1;
        self.0
    }
}

fn filled(slide: &DeckSlide, field: &str) -> bool {
    let b = &slide.base;
    match field {
        "title" => !b.title.trim().is_empty(),
        "subtitle" => !b.subtitle.trim().is_empty(),
        "body" => !b.body.trim().is_empty(),
        "attribution" => !b.attribution.trim().is_empty(),
        _ => false,
    }
}

/// The paragraphs a layout box shows (the same rules as the `.odp` writer).
fn field_paragraphs(slide: &DeckSlide, field: &str) -> Vec<String> {
    let b = &slide.base;
    let clean = |v: &[String]| v.iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect::<Vec<_>>();
    let lines = |s: &str| {
        let s = s.trim_matches('\n');
        if s.trim().is_empty() {
            Vec::new()
        } else {
            s.split('\n').map(|l| l.trim_end().to_string()).collect()
        }
    };
    match field {
        "title" => lines(&b.title.replace('\n', " ")),
        "subtitle" => lines(&b.subtitle),
        "body" => lines(&b.body),
        "attribution" => lines(&b.attribution),
        "bullets" => clean(&b.bullets),
        "columns.0" => clean(b.columns.first().map(Vec::as_slice).unwrap_or(&[])),
        "columns.1" => clean(b.columns.get(1).map(Vec::as_slice).unwrap_or(&[])),
        _ => Vec::new(),
    }
}

fn xfrm(x: f64, y: f64, w: f64, h: f64) -> String {
    format!(
        "<a:xfrm><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/></a:xfrm>",
        emu(x),
        emu(y),
        emu(w.max(0.0)),
        emu(h.max(0.0))
    )
}

fn body_pr(anchor: &str, inset_px: f64) -> String {
    let i = emu(inset_px);
    format!("<a:bodyPr wrap=\"square\" lIns=\"{i}\" tIns=\"{i}\" rIns=\"{i}\" bIns=\"{i}\" anchor=\"{anchor}\" rtlCol=\"0\"><a:noAutofit/></a:bodyPr>")
}

struct Run<'a> {
    size: f64,
    bold: bool,
    italic: bool,
    color: &'a str,
    font: &'a str,
    tracking_em: f64,
}

fn rpr(r: &Run) -> String {
    let sz = pt100(r.size).clamp(100, 400_000);
    let spc = if r.tracking_em != 0.0 {
        format!(" spc=\"{}\"", (r.tracking_em * spec::px_to_pt(r.size) * 100.0).round() as i64)
    } else {
        String::new()
    };
    format!(
        "<a:rPr lang=\"en-US\" sz=\"{sz}\" b=\"{}\" i=\"{}\"{spc} dirty=\"0\">{}<a:latin typeface=\"{f}\"/><a:cs typeface=\"{f}\"/></a:rPr>",
        if r.bold { 1 } else { 0 },
        if r.italic { 1 } else { 0 },
        srgb_fill(r.color),
        f = r.font
    )
}

struct Para<'a> {
    align: &'a str,
    line_px: f64,
    gap_px: f64,
    bullet: Option<&'a str>, // bullet colour
}

fn para(text: &str, p: &Para, r: &Run) -> String {
    let mut ppr = String::new();
    let (mar, ind) = if p.bullet.is_some() { (emu(spec::BULLET_INDENT_PX), -emu(spec::BULLET_INDENT_PX)) } else { (0, 0) };
    ppr.push_str(&format!("<a:pPr marL=\"{mar}\" indent=\"{ind}\" algn=\"{}\">", p.align));
    ppr.push_str(&format!("<a:lnSpc><a:spcPts val=\"{}\"/></a:lnSpc>", pt100(p.line_px).clamp(0, 158_400)));
    ppr.push_str("<a:spcBef><a:spcPts val=\"0\"/></a:spcBef>");
    ppr.push_str(&format!("<a:spcAft><a:spcPts val=\"{}\"/></a:spcAft>", pt100(p.gap_px).clamp(0, 158_400)));
    match p.bullet {
        Some(color) => ppr.push_str(&format!(
            "<a:buClr><a:srgbClr val=\"{}\"/></a:buClr><a:buSzPct val=\"{}\"/><a:buFont typeface=\"{}\"/><a:buChar char=\"{}\"/>",
            hex(color),
            (spec::BULLET_RELATIVE * 100_000.0).round() as i64,
            spec::FONT_FALLBACK,
            spec::BULLET_CHAR
        )),
        None => ppr.push_str("<a:buNone/>"),
    }
    ppr.push_str("</a:pPr>");
    if text.is_empty() {
        let sz = pt100(r.size).clamp(100, 400_000);
        format!("<a:p>{ppr}<a:endParaRPr lang=\"en-US\" sz=\"{sz}\" dirty=\"0\"/></a:p>")
    } else {
        format!("<a:p>{ppr}<a:r>{}<a:t>{}</a:t></a:r></a:p>", rpr(r), xml_escape(text))
    }
}

fn anchor_of(v: VAlign) -> &'static str {
    match v {
        VAlign::Top => "t",
        VAlign::Middle => "ctr",
        VAlign::Bottom => "b",
    }
}

fn anchor_name(v: &str) -> &'static str {
    match v {
        "middle" => "ctr",
        "bottom" => "b",
        _ => "t",
    }
}

fn align_name(a: &str) -> &'static str {
    match a {
        "center" => "ctr",
        "right" => "r",
        _ => "l",
    }
}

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

fn slide_xml(slide: &DeckSlide, p: &Palette, pictures: &HashMap<String, Picture>, image_rel: &mut dyn FnMut(&str) -> Option<String>) -> String {
    let b = &slide.base;
    let layout_name = odp::normalize_layout(&b.layout);
    let layout = spec::layout(&layout_name);
    let side = slide.image_side.as_str();
    let fit = b.fit.clamp(spec::MIN_FIT, 1.0);
    let mut ids = Ids(1);
    let mut tree = String::new();

    let elements = |behind: bool, ids: &mut Ids, tree: &mut String, image_rel: &mut dyn FnMut(&str) -> Option<String>| {
        for (z, e) in slide.elements.iter().enumerate().filter(|(_, e)| e.behind == behind) {
            tree.push_str(&element_xml(e, z, p, layout.dark, pictures, ids, image_rel));
        }
    };
    elements(true, &mut ids, &mut tree, image_rel);

    for r in &layout.rules {
        if !filled(slide, r.with) {
            continue;
        }
        let (x, w) = model::side_box(side, r.x, r.w, true);
        let adj = if r.w.min(r.h) > 0.0 { ((r.radius / r.w.min(r.h)) * 100_000.0).round().min(50_000.0) as i64 } else { 0 };
        tree.push_str(&format!(
            "<p:sp><p:nvSpPr><p:cNvPr id=\"{}\" name=\"la:rule\"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr>{}\
             <a:prstGeom prst=\"roundRect\"><a:avLst><a:gd name=\"adj\" fmla=\"val {adj}\"/></a:avLst></a:prstGeom>{}<a:ln><a:noFill/></a:ln></p:spPr></p:sp>",
            ids.next(),
            xfrm(x, r.y, w, r.h),
            srgb_fill(p.get(r.color))
        ));
    }

    let mut body_idx = 0;
    for t in &layout.texts {
        let paras: Vec<String> = match t.literal {
            Some(text) if t.with.is_some_and(|w| filled(slide, w)) => vec![text.to_string()],
            Some(_) => continue,
            None => field_paragraphs(slide, t.field),
        };
        if paras.is_empty() {
            continue;
        }
        tree.push_str(&layout_box_xml(t, &layout_name, side, fit, &paras, p, &mut ids, &mut body_idx));
    }

    elements(false, &mut ids, &mut tree, image_rel);

    let bg = match layout.background {
        Background::Solid(c) => srgb_fill(p.get(c)),
        Background::Gradient { from, to, angle } => {
            let ang = (((angle - 90.0) % 360.0 + 360.0) % 360.0 * 60_000.0).round() as i64;
            format!(
                "<a:gradFill rotWithShape=\"1\"><a:gsLst><a:gs pos=\"0\"><a:srgbClr val=\"{}\"/></a:gs><a:gs pos=\"100000\"><a:srgbClr val=\"{}\"/></a:gs></a:gsLst><a:lin ang=\"{ang}\" scaled=\"0\"/></a:gradFill>",
                hex(p.get(from)),
                hex(p.get(to))
            )
        }
    };
    let name = format!(
        "la:layout={layout_name};side={};transition={};reveal={};fit={}",
        if side.is_empty() { "none" } else { side },
        odp::normalize_transition(&b.transition),
        odp::normalize_reveal(&b.reveal),
        fmt_num(fit)
    );
    let transition = match odp::normalize_transition(&b.transition).as_str() {
        "fade" => "<p:transition spd=\"med\"><p:fade/></p:transition>",
        "slide" => "<p:transition spd=\"med\"><p:cover dir=\"l\"/></p:transition>",
        "push" => "<p:transition spd=\"med\"><p:push dir=\"l\"/></p:transition>",
        "zoom" => "<p:transition spd=\"med\"><p:zoom/></p:transition>",
        _ => "",
    };
    format!(
        "{DECL}<p:sld {NSDECL}><p:cSld name=\"{}\"><p:bg><p:bgPr>{bg}<a:effectLst/></p:bgPr></p:bg><p:spTree>{GROUP_HEAD}{tree}</p:spTree></p:cSld>\
         <p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr>{transition}</p:sld>",
        xml_escape(&name)
    )
}

#[allow(clippy::too_many_arguments)]
fn layout_box_xml(t: &TextBox, layout: &str, side: &str, fit: f64, paras: &[String], p: &Palette, ids: &mut Ids, body_idx: &mut u32) -> String {
    let (x, w) = model::side_box(side, t.x, t.w, false);
    let scale = if t.shrink { fit } else { 1.0 };
    let size = t.size * scale;
    let field = if t.literal.is_some() { "mark" } else { t.field };
    let ph = match t.role {
        spec::Role::Title => Some(if layout == "title" { "<p:ph type=\"ctrTitle\"/>".to_string() } else { "<p:ph type=\"title\"/>".to_string() }),
        spec::Role::Sub if layout == "title" => Some("<p:ph type=\"subTitle\" idx=\"1\"/>".to_string()),
        spec::Role::Sub | spec::Role::Body | spec::Role::Attrib => {
            *body_idx += 1;
            Some(format!("<p:ph type=\"body\" idx=\"{}\"/>", 10 + *body_idx))
        }
        spec::Role::Mark => None,
    };
    let run = Run {
        size,
        bold: t.weight >= 600,
        italic: false,
        color: p.get(t.color),
        font: if t.display { spec::FONT_DISPLAY } else { spec::FONT_TEXT },
        tracking_em: t.tracking,
    };
    let pp = Para {
        align: if t.center { "ctr" } else { "l" },
        line_px: size * t.line,
        gap_px: t.gap * scale,
        bullet: if t.list { Some(p.accent.as_str()) } else { None },
    };
    let body: String = paras.iter().map(|s| para(s, &pp, &run)).collect();
    let (cnv, nvpr) = match &ph {
        Some(ph) => ("<p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr>".to_string(), format!("<p:nvPr>{ph}</p:nvPr>")),
        None => ("<p:cNvSpPr txBox=\"1\"/>".to_string(), "<p:nvPr/>".to_string()),
    };
    format!(
        "<p:sp><p:nvSpPr><p:cNvPr id=\"{}\" name=\"la:box:{field}\"/>{cnv}{nvpr}</p:nvSpPr><p:spPr>{}<a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom><a:noFill/><a:ln><a:noFill/></a:ln></p:spPr>\
         <p:txBody>{}<a:lstStyle/>{body}</p:txBody></p:sp>",
        ids.next(),
        xfrm(x, t.y, w, t.h),
        body_pr(anchor_of(t.valign), 0.0)
    )
}

fn fill_xml(token: &str, p: &Palette, dark: bool) -> String {
    match model::resolve_color(token, p, dark) {
        Some(c) => srgb_fill(&c),
        None => "<a:noFill/>".into(),
    }
}

fn ln_xml(token: &str, width_px: f64, p: &Palette, dark: bool, arrow: bool) -> String {
    match model::resolve_color(token, p, dark) {
        Some(c) => format!(
            "<a:ln w=\"{}\">{}{}</a:ln>",
            emu(width_px),
            srgb_fill(&c),
            if arrow { "<a:tailEnd type=\"triangle\"/>" } else { "" }
        ),
        None => "<a:ln><a:noFill/></a:ln>".into(),
    }
}

fn text_paras(text: &str, run: &Run, align: &str) -> String {
    let pp = Para { align, line_px: run.size * 1.25, gap_px: 0.0, bullet: None };
    let lines: Vec<&str> = if text.is_empty() { vec![""] } else { text.split('\n').collect() };
    lines.iter().map(|l| para(l.trim_end_matches('\r'), &pp, run)).collect()
}

/// One element; `z` is its place in the slide's element list (the file
/// paints `behind` elements first, the importer restores the list order).
fn element_xml(e: &Element, z: usize, p: &Palette, dark: bool, pictures: &HashMap<String, Picture>, ids: &mut Ids, image_rel: &mut dyn FnMut(&str) -> Option<String>) -> String {
    let mut pairs: Vec<(&str, String)> = vec![("z", z.to_string())];
    if e.behind {
        pairs.push(("behind", String::new()));
    }
    match e.kind.as_str() {
        "image" => {
            let Some(mid) = e.src.strip_prefix("media:") else { return String::new() };
            let Some(pic) = pictures.get(mid) else { return String::new() };
            let Some(rid) = image_rel(mid) else { return String::new() };
            pairs.push(("fit", e.fit.clone()));
            pairs.push(("box", format!("{},{},{},{}", fmt_num(e.x), fmt_num(e.y), fmt_num(e.w), fmt_num(e.h))));
            let (bx, by, bw, bh, crop) = if e.fit == "cover" {
                let (l, t, r, b) = cover_crop(e.w, e.h, pic.width, pic.height);
                let f = |v: f64| (v * 100_000.0).round() as i64;
                (e.x, e.y, e.w, e.h, format!("<a:srcRect l=\"{}\" t=\"{}\" r=\"{}\" b=\"{}\"/>", f(l), f(t), f(r), f(b)))
            } else {
                let (x, y, w, h) = contain_box(e.x, e.y, e.w, e.h, pic.width, pic.height);
                (x, y, w, h, String::new())
            };
            format!(
                "<p:pic><p:nvPicPr><p:cNvPr id=\"{}\" name=\"{}\" descr=\"{}\"/><p:cNvPicPr><a:picLocks noChangeAspect=\"1\"/></p:cNvPicPr><p:nvPr/></p:nvPicPr>\
                 <p:blipFill><a:blip r:embed=\"{rid}\"/>{crop}<a:stretch><a:fillRect/></a:stretch></p:blipFill>\
                 <p:spPr>{}<a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></p:spPr></p:pic>",
                ids.next(),
                kv_name("image", &e.id, &pairs),
                xml_escape(&e.alt),
                xfrm(bx, by, bw, bh)
            )
        }
        "text" => {
            pairs.extend([
                ("size", fmt_num(e.size)),
                ("color", e.color.clone()),
                ("align", e.align.clone()),
                ("valign", e.valign.clone()),
                ("fill", e.fill.clone()),
            ]);
            if e.bold {
                pairs.push(("b", String::new()));
            }
            if e.italic {
                pairs.push(("i", String::new()));
            }
            let color = model::resolve_color(&e.color, p, dark).unwrap_or_else(|| p.ink.clone());
            let run = Run { size: e.size, bold: e.bold, italic: e.italic, color: &color, font: spec::FONT_TEXT, tracking_em: 0.0 };
            let inset = if e.fill == "none" { 0.0 } else { 8.0 };
            format!(
                "<p:sp><p:nvSpPr><p:cNvPr id=\"{}\" name=\"{}\"/><p:cNvSpPr txBox=\"1\"/><p:nvPr/></p:nvSpPr><p:spPr>{}<a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom>{}<a:ln><a:noFill/></a:ln></p:spPr>\
                 <p:txBody>{}<a:lstStyle/>{}</p:txBody></p:sp>",
                ids.next(),
                kv_name("text", &e.id, &pairs),
                xfrm(e.x, e.y, e.w, e.h),
                fill_xml(&e.fill, p, dark),
                body_pr(anchor_name(&e.valign), inset),
                text_paras(&e.text, &run, align_name(&e.align))
            )
        }
        "shape" => {
            pairs.extend([
                ("shape", e.shape.clone()),
                ("fill", e.fill.clone()),
                ("stroke", e.stroke.clone()),
                ("sw", fmt_num(e.stroke_width)),
            ]);
            if e.shape == "line" || e.shape == "arrow" {
                let (x0, y0) = (e.x.min(e.x + e.w), e.y.min(e.y + e.h));
                let flips = format!("{}{}", if e.w < 0.0 { " flipH=\"1\"" } else { "" }, if e.h < 0.0 { " flipV=\"1\"" } else { "" });
                return format!(
                    "<p:cxnSp><p:nvCxnSpPr><p:cNvPr id=\"{}\" name=\"{}\"/><p:cNvCxnSpPr/><p:nvPr/></p:nvCxnSpPr><p:spPr>\
                     <a:xfrm{flips}><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/></a:xfrm><a:prstGeom prst=\"line\"><a:avLst/></a:prstGeom>{}</p:spPr></p:cxnSp>",
                    ids.next(),
                    kv_name("shape", &e.id, &pairs),
                    emu(x0),
                    emu(y0),
                    emu(e.w.abs()),
                    emu(e.h.abs()),
                    ln_xml(&e.stroke, e.stroke_width, p, dark, e.shape == "arrow")
                );
            }
            let txt = if e.text.is_empty() {
                "<p:txBody><a:bodyPr anchor=\"ctr\"/><a:lstStyle/><a:p><a:endParaRPr lang=\"en-US\"/></a:p></p:txBody>".to_string()
            } else {
                pairs.extend([("size", fmt_num(e.size)), ("color", e.color.clone()), ("align", e.align.clone())]);
                if e.bold {
                    pairs.push(("b", String::new()));
                }
                let color = model::resolve_color(&e.color, p, dark).unwrap_or_else(|| p.light.clone());
                let run = Run { size: e.size, bold: e.bold, italic: false, color: &color, font: spec::FONT_TEXT, tracking_em: 0.0 };
                format!("<p:txBody>{}<a:lstStyle/>{}</p:txBody>", body_pr("ctr", 6.0), text_paras(&e.text, &run, align_name(&e.align)))
            };
            format!(
                "<p:sp><p:nvSpPr><p:cNvPr id=\"{}\" name=\"{}\"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr>{}<a:prstGeom prst=\"{}\"><a:avLst/></a:prstGeom>{}{}</p:spPr>{txt}</p:sp>",
                ids.next(),
                kv_name("shape", &e.id, &pairs),
                xfrm(e.x, e.y, e.w, e.h),
                if e.shape == "ellipse" { "ellipse" } else { "rect" },
                fill_xml(&e.fill, p, dark),
                ln_xml(&e.stroke, e.stroke_width, p, dark, false)
            )
        }
        "table" => {
            pairs.push(("size", fmt_num(e.size)));
            pairs.push(("header", if e.header { "1".into() } else { "0".into() }));
            let c = model::table_colors(p, dark);
            let cols = e.rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
            let nrows = e.rows.len().max(1);
            let col_w = emu(e.w / cols as f64);
            let row_h = emu(e.h / nrows as f64);
            let mut grid = String::new();
            for _ in 0..cols {
                grid.push_str(&format!("<a:gridCol w=\"{col_w}\"/>"));
            }
            let border = |side: &str| format!("<a:{side} w=\"9525\">{}</a:{side}>", srgb_fill(&c.line));
            let mut rows = String::new();
            for (ri, row) in e.rows.iter().enumerate() {
                let head = e.header && ri == 0;
                let data_index = if e.header { ri.wrapping_sub(1) } else { ri };
                let fill = if head {
                    c.head_fill.clone()
                } else if data_index % 2 == 1 {
                    c.band.clone()
                } else {
                    c.fill.clone()
                };
                let color = if head { c.head_text.clone() } else { c.text.clone() };
                let run = Run { size: e.size, bold: head, italic: false, color: &color, font: spec::FONT_TEXT, tracking_em: 0.0 };
                rows.push_str(&format!("<a:tr h=\"{row_h}\">"));
                for ci in 0..cols {
                    let text = row.get(ci).map(String::as_str).unwrap_or("");
                    rows.push_str(&format!(
                        "<a:tc><a:txBody><a:bodyPr/><a:lstStyle/>{}</a:txBody><a:tcPr marL=\"{m}\" marR=\"{m}\" marT=\"{mv}\" marB=\"{mv}\" anchor=\"ctr\">{}{}{}{}{}</a:tcPr></a:tc>",
                        text_paras(text, &run, "l"),
                        border("lnL"),
                        border("lnR"),
                        border("lnT"),
                        border("lnB"),
                        srgb_fill(&fill),
                        m = emu(6.0),
                        mv = emu(3.0)
                    ));
                }
                rows.push_str("</a:tr>");
            }
            format!(
                "<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id=\"{}\" name=\"{}\"/><p:cNvGraphicFramePr><a:graphicFrameLocks noGrp=\"1\"/></p:cNvGraphicFramePr><p:nvPr/></p:nvGraphicFramePr>\
                 <p:xfrm><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/></p:xfrm>\
                 <a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/table\"><a:tbl><a:tblPr firstRow=\"{}\" bandRow=\"1\"/>\
                 <a:tblGrid>{grid}</a:tblGrid>{rows}</a:tbl></a:graphicData></a:graphic></p:graphicFrame>",
                ids.next(),
                kv_name("table", &e.id, &pairs),
                emu(e.x),
                emu(e.y),
                emu(e.w),
                emu(e.h),
                if e.header { 1 } else { 0 }
            )
        }
        _ => String::new(),
    }
}

// ─────────────────────────────────────────────────────────────
// Import
// ─────────────────────────────────────────────────────────────

/// Read a `.pptx` into slides. Pictures go through `store`, which returns
/// the media id the element refers to (`media:<id>`).
pub fn pptx_to_deck(bytes: &[u8], store: &mut dyn FnMut(Picture) -> Result<String, AppError>) -> Result<Vec<DeckSlide>, AppError> {
    let mut pkg = Package::open(bytes)?;
    let main = rels_of(&mut pkg, "")
        .into_iter()
        .find(|r| r.ty.ends_with("/officeDocument"))
        .map(|r| r.target)
        .unwrap_or_else(|| "ppt/presentation.xml".into());
    if !pkg.has(&main) {
        return Err(AppError::BadRequest("Not a PowerPoint presentation (no ppt/presentation.xml)".into()));
    }
    let pres = pkg.text(&main)?;
    let doc = Document::parse(&pres).map_err(|e| AppError::BadRequest(format!("Invalid presentation.xml: {e}")))?;
    let root = doc.root_element();
    let (cx, cy) = root
        .descendants()
        .find(|n| n.has_tag_name((NS_P, "sldSz")))
        .map(|n| (attr_f(&n, "cx").unwrap_or(SLIDE_CX as f64), attr_f(&n, "cy").unwrap_or(SLIDE_CY as f64)))
        .unwrap_or((SLIDE_CX as f64, SLIDE_CY as f64));
    let scale = (model::PAGE_W / cx.max(1.0)).min(model::PAGE_H / cy.max(1.0));
    let base = Tf { sx: scale, sy: scale, tx: (model::PAGE_W - cx * scale) / 2.0, ty: (model::PAGE_H - cy * scale) / 2.0 };

    let rels = rels_of(&mut pkg, &main);
    let mut slide_paths = Vec::new();
    for id in root.descendants().filter(|n| n.has_tag_name((NS_P, "sldId"))) {
        if let Some(rid) = id.attribute((NS_R, "id")) {
            if let Some(r) = rels.iter().find(|r| r.id == rid) {
                slide_paths.push(r.target.clone());
            }
        }
    }

    let mut ctx = ImportCtx { pictures: 0, seen: HashMap::new(), store };
    let mut slides = Vec::new();
    for path in slide_paths.into_iter().take(model::MAX_SLIDES) {
        if !pkg.has(&path) {
            continue;
        }
        let slide = read_slide(&mut pkg, &path, base, &mut ctx)?;
        slides.push(model::canonical_slide(slide));
    }
    Ok(slides)
}

struct ImportCtx<'a> {
    pictures: usize,
    /// Package part → media id: a picture used twice is stored once.
    seen: HashMap<String, String>,
    store: &'a mut dyn FnMut(Picture) -> Result<String, AppError>,
}

#[derive(Clone, Copy)]
struct Tf {
    sx: f64,
    sy: f64,
    tx: f64,
    ty: f64,
}

impl Tf {
    fn x(&self, v: f64) -> f64 {
        v * self.sx + self.tx
    }
    fn y(&self, v: f64) -> f64 {
        v * self.sy + self.ty
    }
}

struct Rel {
    id: String,
    ty: String,
    target: String,
}

/// The relationships of a part (`""` = the package), targets resolved to
/// package paths.
fn rels_of(pkg: &mut Package, part: &str) -> Vec<Rel> {
    let (dir, file) = match part.rfind('/') {
        Some(i) => (&part[..i], &part[i + 1..]),
        None => ("", part),
    };
    let rels_path = if dir.is_empty() { format!("_rels/{file}.rels") } else { format!("{dir}/_rels/{file}.rels") };
    let Ok(xml) = pkg.text(&rels_path) else { return Vec::new() };
    let Ok(doc) = Document::parse(&xml) else { return Vec::new() };
    doc.descendants()
        .filter(|n| n.tag_name().name() == "Relationship")
        .filter(|n| n.attribute("TargetMode") != Some("External"))
        .filter_map(|n| {
            Some(Rel {
                id: n.attribute("Id")?.to_string(),
                ty: n.attribute("Type").unwrap_or("").to_string(),
                target: resolve_target(dir, n.attribute("Target")?),
            })
        })
        .collect()
}

fn resolve_target(dir: &str, target: &str) -> String {
    let mut parts: Vec<&str> = if let Some(abs) = target.strip_prefix('/') {
        return normalize_path(abs.split('/').collect());
    } else {
        dir.split('/').filter(|s| !s.is_empty()).collect()
    };
    parts.extend(target.split('/'));
    normalize_path(parts)
}

fn normalize_path(parts: Vec<&str>) -> String {
    let mut out: Vec<&str> = Vec::new();
    for p in parts {
        match p {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            p => out.push(p),
        }
    }
    out.join("/")
}

fn attr_f(n: &Node, name: &str) -> Option<f64> {
    n.attribute(name)?.parse().ok()
}

fn child<'a, 'i>(n: &Node<'a, 'i>, ns: &str, name: &str) -> Option<Node<'a, 'i>> {
    n.children().find(|c| c.has_tag_name((ns, name)))
}

fn desc<'a, 'i>(n: &Node<'a, 'i>, ns: &str, name: &str) -> Option<Node<'a, 'i>> {
    n.descendants().find(|c| c.has_tag_name((ns, name)))
}

/// Paragraph texts of a text body (`a:br` as a space).
fn paragraphs(body: &Node) -> Vec<String> {
    body.children()
        .filter(|c| c.has_tag_name((NS_A, "p")))
        .map(|p| {
            let mut s = String::new();
            for n in p.descendants() {
                if n.has_tag_name((NS_A, "t")) {
                    s.push_str(n.text().unwrap_or(""));
                } else if n.has_tag_name((NS_A, "br")) {
                    s.push(' ');
                }
            }
            s
        })
        .collect()
}

/// A shape's box on the page, with its flips.
fn shape_box(n: &Node, tf: Tf) -> Option<(f64, f64, f64, f64, bool, bool)> {
    let x = n.descendants().find(|c| c.has_tag_name((NS_A, "xfrm")) || c.has_tag_name((NS_P, "xfrm")))?;
    let off = child(&x, NS_A, "off")?;
    let ext = child(&x, NS_A, "ext")?;
    let (ox, oy) = (attr_f(&off, "x")?, attr_f(&off, "y")?);
    let (ex, ey) = (attr_f(&ext, "cx").unwrap_or(0.0), attr_f(&ext, "cy").unwrap_or(0.0));
    let flip_h = x.attribute("flipH").is_some_and(|v| v == "1" || v == "true");
    let flip_v = x.attribute("flipV").is_some_and(|v| v == "1" || v == "true");
    Some((tf.x(ox), tf.y(oy), ex * tf.sx, ey * tf.sy, flip_h, flip_v))
}

fn kv_parse(name: &str) -> Option<(String, String, HashMap<String, String>)> {
    let rest = name.strip_prefix("la:")?;
    let mut parts = rest.split(';');
    let head = parts.next()?;
    let (kind, id) = head.split_once(':')?;
    let mut kv = HashMap::new();
    for p in parts {
        match p.split_once('=') {
            Some((k, v)) => kv.insert(k.to_string(), v.to_string()),
            None => kv.insert(p.to_string(), String::new()),
        };
    }
    Some((kind.to_string(), id.to_string(), kv))
}

fn srgb_of(n: Option<Node>) -> Option<String> {
    let n = n?;
    if child(&n, NS_A, "noFill").is_some() {
        return Some("none".into());
    }
    let solid = child(&n, NS_A, "solidFill")?;
    if let Some(c) = child(&solid, NS_A, "srgbClr") {
        return c.attribute("val").map(|v| format!("#{}", v.to_ascii_lowercase()));
    }
    Some("accent".into())
}

fn picture_for(pkg: &mut Package, rels: &[Rel], rid: &str, ctx: &mut ImportCtx) -> Option<String> {
    if ctx.pictures >= MAX_PICTURES {
        return None;
    }
    let target = &rels.iter().find(|r| r.id == rid)?.target;
    if let Some(id) = ctx.seen.get(target) {
        return Some(format!("media:{id}"));
    }
    let bytes = pkg.bytes(target, MAX_PICTURE).ok()?;
    let pic = picture_from_bytes(bytes).ok()?;
    let id = (ctx.store)(pic).ok()?;
    ctx.pictures += 1;
    ctx.seen.insert(target.clone(), id.clone());
    Some(format!("media:{id}"))
}

/// What a foreign slide's placeholders and shapes hold.
#[derive(Default)]
struct Found {
    title: Option<String>,
    ctr_title: bool,
    subtitle: Option<String>,
    bodies: Vec<Vec<String>>,
    own_fields: Vec<(String, Vec<String>)>,
    /// Element id → its place in the deck's element list (own files).
    z: HashMap<String, usize>,
}

fn read_slide(pkg: &mut Package, path: &str, tf: Tf, ctx: &mut ImportCtx) -> Result<DeckSlide, AppError> {
    let xml = pkg.text(path)?;
    let doc = Document::parse(&xml).map_err(|e| AppError::BadRequest(format!("Invalid slide {path}: {e}")))?;
    let rels = rels_of(pkg, path);
    let root = doc.root_element();
    let mut slide = DeckSlide::blank();

    let csld = child(&root, NS_P, "cSld");
    let own = csld.and_then(|c| c.attribute("name")).filter(|n| n.starts_with("la:layout="));
    if let Some(name) = own {
        for kv in name.trim_start_matches("la:").split(';') {
            if let Some((k, v)) = kv.split_once('=') {
                match k {
                    "layout" => slide.base.layout = v.to_string(),
                    "side" => slide.image_side = v.to_string(),
                    "transition" => slide.base.transition = v.to_string(),
                    "reveal" => slide.base.reveal = v.to_string(),
                    "fit" => slide.base.fit = v.parse().unwrap_or(1.0),
                    _ => {}
                }
            }
        }
    } else if let Some(tr) = desc(&root, NS_P, "transition") {
        let effect = tr.children().find(|c| c.is_element()).map(|c| c.tag_name().name().to_string()).unwrap_or_default();
        slide.base.transition = match effect.as_str() {
            "" => "none",
            "fade" | "dissolve" => "fade",
            "cover" | "pull" | "wipe" | "split" => "slide",
            "push" => "push",
            "zoom" | "circle" | "diamond" | "plus" => "zoom",
            _ => "fade",
        }
        .into();
    }

    let mut found = Found::default();
    if let Some(tree) = csld.and_then(|c| child(&c, NS_P, "spTree")) {
        walk(pkg, &rels, &tree, tf, own.is_some(), &mut slide, &mut found, ctx);
    }

    if !found.z.is_empty() {
        let z = &found.z;
        slide.elements.sort_by_key(|e| z.get(&e.id).copied().unwrap_or(usize::MAX));
    }
    if own.is_some() {
        for (field, paras) in found.own_fields {
            let b = &mut slide.base;
            match field.as_str() {
                "title" => b.title = paras.join(" "),
                "subtitle" => b.subtitle = paras.join("\n"),
                "body" => b.body = paras.join("\n"),
                "attribution" => b.attribution = paras.join("\n"),
                "bullets" => b.bullets = paras,
                "columns.0" | "columns.1" => {
                    let i = if field.ends_with('1') { 1 } else { 0 };
                    while b.columns.len() <= i {
                        b.columns.push(Vec::new());
                    }
                    b.columns[i] = paras;
                }
                _ => {}
            }
        }
    } else {
        let b = &mut slide.base;
        let bodies: Vec<Vec<String>> = found
            .bodies
            .into_iter()
            .map(|v| v.into_iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect::<Vec<_>>())
            .filter(|v| !v.is_empty())
            .collect();
        b.title = found.title.unwrap_or_default().trim().to_string();
        if found.ctr_title || (found.subtitle.is_some() && bodies.is_empty()) {
            b.layout = "title".into();
            b.subtitle = found.subtitle.unwrap_or_else(|| bodies.first().map(|v| v.join("\n")).unwrap_or_default());
        } else if bodies.len() >= 2 {
            b.layout = "two-column".into();
            b.columns = bodies.into_iter().take(2).collect();
        } else if let Some(body) = bodies.into_iter().next() {
            b.layout = "content".into();
            b.bullets = body;
        } else if !b.title.is_empty() {
            b.layout = "section".into();
        } else {
            b.layout = "blank".into();
        }
    }

    // Speaker notes.
    if let Some(notes) = rels.iter().find(|r| r.ty.ends_with("/notesSlide")).map(|r| r.target.clone()) {
        if let Ok(nx) = pkg.text(&notes) {
            if let Ok(nd) = Document::parse(&nx) {
                for sp in nd.descendants().filter(|n| n.has_tag_name((NS_P, "sp"))) {
                    let ph = desc(&sp, NS_P, "ph");
                    if ph.and_then(|p| p.attribute("type")) == Some("body") {
                        if let Some(body) = child(&sp, NS_P, "txBody") {
                            slide.base.notes = paragraphs(&body).join("\n").trim_matches('\n').to_string();
                        }
                        break;
                    }
                }
            }
        }
    }
    Ok(slide)
}

#[allow(clippy::too_many_arguments)]
fn walk(pkg: &mut Package, rels: &[Rel], tree: &Node, tf: Tf, own: bool, slide: &mut DeckSlide, found: &mut Found, ctx: &mut ImportCtx) {
    for n in tree.children().filter(|c| c.is_element()) {
        let name_of = |n: &Node| n.descendants().find(|c| c.has_tag_name((NS_P, "cNvPr"))).and_then(|c| c.attribute("name")).unwrap_or("").to_string();
        match n.tag_name().name() {
            "grpSp" => {
                let mut inner = tf;
                if let Some(x) = child(&n, NS_P, "grpSpPr").and_then(|g| child(&g, NS_A, "xfrm")) {
                    let g = |tag: &str, a: &str| child(&x, NS_A, tag).and_then(|c| attr_f(&c, a));
                    let (ox, oy) = (g("off", "x").unwrap_or(0.0), g("off", "y").unwrap_or(0.0));
                    let (ex, ey) = (g("ext", "cx").unwrap_or(0.0), g("ext", "cy").unwrap_or(0.0));
                    let (cox, coy) = (g("chOff", "x").unwrap_or(ox), g("chOff", "y").unwrap_or(oy));
                    let (cex, cey) = (g("chExt", "cx").unwrap_or(ex), g("chExt", "cy").unwrap_or(ey));
                    let kx = if cex > 0.0 { ex / cex } else { 1.0 };
                    let ky = if cey > 0.0 { ey / cey } else { 1.0 };
                    // child v → ox + (v - cox) * kx, then the parent transform.
                    inner = Tf { sx: tf.sx * kx, sy: tf.sy * ky, tx: tf.x(ox - cox * kx), ty: tf.y(oy - coy * ky) };
                }
                walk(pkg, rels, &n, inner, own, slide, found, ctx);
            }
            "pic" => {
                if slide.elements.len() >= model::MAX_ELEMENTS {
                    continue;
                }
                let Some(rid) = desc(&n, NS_A, "blip").and_then(|b| b.attribute((NS_R, "embed"))) else { continue };
                let Some(src) = picture_for(pkg, rels, rid, ctx) else { continue };
                let Some((x, y, w, h, _, _)) = shape_box(&n, tf) else { continue };
                let name = name_of(&n);
                let alt = n.descendants().find(|c| c.has_tag_name((NS_P, "cNvPr"))).and_then(|c| c.attribute("descr")).unwrap_or("").to_string();
                let mut e = Element { kind: "image".into(), src, x, y, w, h, alt, fit: "contain".into(), header: true, ..Default::default() };
                if let Some((_, id, kv)) = kv_parse(&name) {
                    note_z(found, &id, &kv);
                    e.id = id;
                    e.behind = kv.contains_key("behind");
                    if let Some(f) = kv.get("fit") {
                        e.fit = f.clone();
                    }
                    if let Some(b) = kv.get("box") {
                        let v: Vec<f64> = b.split(',').filter_map(|s| s.parse().ok()).collect();
                        if v.len() == 4 {
                            (e.x, e.y, e.w, e.h) = (v[0], v[1], v[2], v[3]);
                        }
                    }
                }
                slide.elements.push(e);
            }
            "graphicFrame" => {
                let Some(tbl) = desc(&n, NS_A, "tbl") else { continue };
                if slide.elements.len() >= model::MAX_ELEMENTS {
                    continue;
                }
                let Some((x, y, w, h, _, _)) = shape_box(&n, tf) else { continue };
                let rows: Vec<Vec<String>> = tbl
                    .children()
                    .filter(|c| c.has_tag_name((NS_A, "tr")))
                    .map(|tr| {
                        tr.children()
                            .filter(|c| c.has_tag_name((NS_A, "tc")))
                            .map(|tc| child(&tc, NS_A, "txBody").map(|b| paragraphs(&b).join("\n")).unwrap_or_default())
                            .collect()
                    })
                    .collect();
                let first_row = child(&tbl, NS_A, "tblPr").and_then(|p| p.attribute("firstRow")).is_some_and(|v| v == "1" || v == "true");
                let mut e = Element { kind: "table".into(), x, y, w, h, rows, header: first_row, ..Default::default() };
                if let Some((_, id, kv)) = kv_parse(&name_of(&n)) {
                    note_z(found, &id, &kv);
                    e.id = id;
                    e.behind = kv.contains_key("behind");
                    e.size = kv.get("size").and_then(|s| s.parse().ok()).unwrap_or(0.0);
                    e.header = kv.get("header").map(|v| v == "1").unwrap_or(true);
                } else if let Some(sz) = desc(&tbl, NS_A, "rPr").and_then(|r| attr_f(&r, "sz")) {
                    e.size = sz / 100.0 / spec::px_to_pt(1.0);
                }
                slide.elements.push(e);
            }
            "sp" | "cxnSp" => read_shape(&n, tf, own, slide, found, &name_of(&n)),
            _ => {}
        }
    }
}

fn note_z(found: &mut Found, id: &str, kv: &HashMap<String, String>) {
    if let Some(z) = kv.get("z").and_then(|v| v.parse().ok()) {
        found.z.insert(id.to_string(), z);
    }
}

fn read_shape(n: &Node, tf: Tf, own: bool, slide: &mut DeckSlide, found: &mut Found, name: &str) {
    let body = child(n, NS_P, "txBody");
    let paras = body.map(|b| paragraphs(&b)).unwrap_or_default();
    let has_text = paras.iter().any(|p| !p.trim().is_empty());
    let sppr = child(n, NS_P, "spPr");
    let geom = sppr.and_then(|s| child(&s, NS_A, "prstGeom")).and_then(|g| g.attribute("prst")).unwrap_or("").to_string();

    if own {
        if let Some(field) = name.strip_prefix("la:box:") {
            if field != "mark" {
                found.own_fields.push((field.to_string(), paras));
            }
            return;
        }
        if name == "la:rule" {
            return;
        }
    }

    // Placeholders (foreign files).
    if let Some(ph) = desc(n, NS_P, "ph").filter(|_| !name.starts_with("la:")) {
        let ty = ph.attribute("type").unwrap_or("body");
        match ty {
            "title" | "ctrTitle" => {
                if found.title.is_none() {
                    found.title = Some(paras.join(" "));
                    found.ctr_title |= ty == "ctrTitle";
                }
                return;
            }
            "subTitle" => {
                found.subtitle = Some(paras.join("\n"));
                return;
            }
            "body" | "obj" => {
                found.bodies.push(paras);
                return;
            }
            // Dates, footers, slide numbers, pictures placeholders without picture.
            _ => return,
        }
    }
    if slide.elements.len() >= model::MAX_ELEMENTS {
        return;
    }
    let Some((x, y, w, h, flip_h, flip_v)) = shape_box(n, tf) else { return };
    let run = body.and_then(|b| desc(&b, NS_A, "rPr"));
    let size_px = run.and_then(|r| attr_f(&r, "sz")).map(|sz| sz / 100.0 / spec::px_to_pt(1.0));
    let bold = run.and_then(|r| r.attribute("b")).is_some_and(|v| v == "1" || v == "true");
    let italic = run.and_then(|r| r.attribute("i")).is_some_and(|v| v == "1" || v == "true");
    let run_color = run.and_then(|r| child(&r, NS_A, "solidFill")).and_then(|f| child(&f, NS_A, "srgbClr")).and_then(|c| c.attribute("val")).map(|v| format!("#{}", v.to_ascii_lowercase()));
    let align = body
        .and_then(|b| desc(&b, NS_A, "pPr"))
        .and_then(|p| p.attribute("algn"))
        .map(|a| match a {
            "ctr" => "center",
            "r" => "right",
            _ => "left",
        })
        .unwrap_or("")
        .to_string();
    let anchor = body.and_then(|b| child(&b, NS_A, "bodyPr")).and_then(|b| b.attribute("anchor")).map(|a| match a {
        "ctr" => "middle",
        "b" => "bottom",
        _ => "top",
    });
    let text = paras.join("\n");

    if let Some((kind, id, kv)) = kv_parse(name) {
        note_z(found, &id, &kv);
        let get = |k: &str| kv.get(k).cloned().unwrap_or_default();
        let num = |k: &str| kv.get(k).and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0);
        let mut e = Element { kind: kind.clone(), id, behind: kv.contains_key("behind"), header: true, ..Default::default() };
        match kind.as_str() {
            "text" => {
                (e.x, e.y, e.w, e.h) = (x, y, w, h);
                e.text = text;
                e.size = num("size");
                e.color = get("color");
                e.align = get("align");
                e.valign = get("valign");
                e.fill = get("fill");
                e.bold = kv.contains_key("b");
                e.italic = kv.contains_key("i");
            }
            "shape" => {
                e.shape = get("shape");
                e.fill = get("fill");
                e.stroke = get("stroke");
                e.stroke_width = num("sw");
                if e.shape == "line" || e.shape == "arrow" {
                    e.x = if flip_h { x + w } else { x };
                    e.y = if flip_v { y + h } else { y };
                    e.w = if flip_h { -w } else { w };
                    e.h = if flip_v { -h } else { h };
                } else {
                    (e.x, e.y, e.w, e.h) = (x, y, w, h);
                    if has_text {
                        e.text = text;
                        e.size = num("size");
                        e.color = get("color");
                        e.align = get("align");
                        e.bold = kv.contains_key("b");
                    }
                }
            }
            _ => return,
        }
        slide.elements.push(e);
        return;
    }

    // Foreign shapes.
    let txbox = n.descendants().find(|c| c.has_tag_name((NS_P, "cNvSpPr"))).and_then(|c| c.attribute("txBox")).is_some_and(|v| v == "1");
    let fill = srgb_of(sppr);
    let line_node = sppr.and_then(|s| child(&s, NS_A, "ln"));
    let stroke = line_node.and_then(|l| {
        if child(&l, NS_A, "noFill").is_some() {
            Some("none".to_string())
        } else {
            child(&l, NS_A, "solidFill").map(|f| child(&f, NS_A, "srgbClr").and_then(|c| c.attribute("val")).map(|v| format!("#{}", v.to_ascii_lowercase())).unwrap_or_else(|| "accent".into()))
        }
    });
    let stroke_w = line_node.and_then(|l| attr_f(&l, "w")).map(|w| w / EMU_PER_PX).unwrap_or(0.0);
    let is_line = n.tag_name().name() == "cxnSp" || matches!(geom.as_str(), "line" | "straightConnector1");
    if is_line {
        let arrow = line_node.is_some_and(|l| {
            [("tailEnd"), ("headEnd")].iter().any(|t| child(&l, NS_A, t).and_then(|e| e.attribute("type")).is_some_and(|v| v != "none"))
        });
        slide.elements.push(Element {
            kind: "shape".into(),
            shape: if arrow { "arrow" } else { "line" }.into(),
            x: if flip_h { x + w } else { x },
            y: if flip_v { y + h } else { y },
            w: if flip_h { -w } else { w },
            h: if flip_v { -h } else { h },
            stroke: stroke.unwrap_or_else(|| "accent".into()),
            stroke_width: stroke_w,
            header: true,
            ..Default::default()
        });
        return;
    }
    let shape_geom = matches!(geom.as_str(), "rect" | "roundRect" | "ellipse");
    let has_fill = fill.as_deref().is_some_and(|f| f != "none");
    if shape_geom && !txbox && has_fill {
        let mut e = Element {
            kind: "shape".into(),
            shape: if geom == "ellipse" { "ellipse" } else { "rect" }.into(),
            x,
            y,
            w,
            h,
            fill: fill.unwrap_or_default(),
            stroke: stroke.unwrap_or_else(|| "none".into()),
            stroke_width: stroke_w,
            header: true,
            ..Default::default()
        };
        if has_text {
            e.text = text;
            e.size = size_px.unwrap_or(0.0);
            e.color = run_color.unwrap_or_default();
            e.bold = bold;
            e.align = align;
        }
        slide.elements.push(e);
    } else if has_text {
        slide.elements.push(Element {
            kind: "text".into(),
            x,
            y,
            w,
            h,
            text,
            size: size_px.unwrap_or(18.0 / spec::px_to_pt(1.0)),
            color: run_color.unwrap_or_else(|| "auto".into()),
            bold,
            italic,
            align,
            valign: anchor.unwrap_or("top").into(),
            fill: fill.unwrap_or_else(|| "none".into()),
            header: true,
            ..Default::default()
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A valid 1×1 PNG.
    const PNG: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06,
        0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0xF8, 0xCF, 0xC0, 0xF0, 0x1F, 0x00, 0x05, 0x00,
        0x01, 0xFF, 0x89, 0x99, 0x3D, 0x1D, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];

    fn slide(v: serde_json::Value) -> DeckSlide {
        model::canonical_slide(serde_json::from_value(v).unwrap())
    }

    fn deck() -> Vec<DeckSlide> {
        vec![
            slide(json!({ "layout": "title", "title": "Hello & <world>", "subtitle": "Sub", "transition": "fade", "notes": "Say hi\nthen go" })),
            slide(json!({ "layout": "section", "title": "Part one", "transition": "push" })),
            slide(json!({ "layout": "content", "title": "Points", "bullets": ["One", "Two", "Three"], "reveal": "bullets", "fit": 0.8, "transition": "slide",
                "image_side": "left",
                "elements": [
                    { "id": "img1", "kind": "image", "src": "media:pic1", "x": 0, "y": 0, "w": 320, "h": 360, "fit": "cover", "alt": "A photo" },
                    { "id": "bg1", "kind": "image", "src": "media:pic1", "x": 10, "y": 20, "w": 200, "h": 100, "behind": true }
                ] })),
            slide(json!({ "layout": "two-column", "title": "Compare", "columns": [["a", "b"], ["c"]], "transition": "zoom" })),
            slide(json!({ "layout": "quote", "body": "To be\nor not", "attribution": "Hamlet" })),
            slide(json!({ "layout": "blank", "body": "Free text",
                "elements": [
                    { "id": "t1", "kind": "text", "text": "Line 1\nLine 2", "x": 40, "y": 30, "w": 200, "h": 60, "size": 24, "color": "accent", "bold": true, "italic": true, "align": "center", "valign": "middle", "fill": "#ffeedd" },
                    { "id": "r1", "kind": "shape", "shape": "rect", "x": 300, "y": 40, "w": 100, "h": 50, "fill": "accent", "text": "Box" },
                    { "id": "o1", "kind": "shape", "shape": "ellipse", "x": 420, "y": 40, "w": 80, "h": 80, "fill": "none", "stroke": "#ff0000", "stroke_width": 3 },
                    { "id": "l1", "kind": "shape", "shape": "line", "x": 100, "y": 300, "w": 200, "h": -50 },
                    { "id": "a1", "kind": "shape", "shape": "arrow", "x": 500, "y": 300, "w": -100, "h": 20 },
                    { "id": "tb1", "kind": "table", "x": 40, "y": 150, "w": 360, "h": 120, "rows": [["H1", "H2"], ["1", "2"], ["3", "4"]], "header": false, "size": 12 }
                ] })),
        ]
    }

    fn pictures() -> HashMap<String, Picture> {
        let mut m = HashMap::new();
        m.insert("pic1".to_string(), picture_from_bytes(PNG.to_vec()).unwrap());
        m
    }

    #[test]
    fn export_is_a_complete_package() {
        let bytes = deck_to_pptx("My deck", "ocean", &deck(), &pictures()).unwrap();
        let mut pkg = Package::open(&bytes).unwrap();
        let names = pkg.names();
        for part in [
            "[Content_Types].xml",
            "_rels/.rels",
            "docProps/core.xml",
            "docProps/app.xml",
            "ppt/presentation.xml",
            "ppt/_rels/presentation.xml.rels",
            "ppt/slideMasters/slideMaster1.xml",
            "ppt/slideLayouts/slideLayout1.xml",
            "ppt/theme/theme1.xml",
            "ppt/notesMasters/notesMaster1.xml",
            "ppt/notesSlides/notesSlide1.xml",
            "ppt/slides/slide6.xml",
            "ppt/media/image1.png",
            "ppt/presProps.xml",
            "ppt/viewProps.xml",
            "ppt/tableStyles.xml",
        ] {
            assert!(names.iter().any(|n| n == part), "missing {part}");
        }
        assert_eq!(names.iter().filter(|n| n.starts_with("ppt/media/")).count(), 1, "one part per picture");
        for n in names.iter().filter(|n| n.ends_with(".xml") || n.ends_with(".rels")) {
            let xml = pkg.text(n).unwrap();
            Document::parse(&xml).unwrap_or_else(|e| panic!("{n}: {e}"));
        }
        let s3 = pkg.text("ppt/slides/slide3.xml").unwrap();
        assert!(s3.contains("<a:srcRect"), "cover crops");
        assert!(s3.contains("buChar"), "bullets");
        let s1 = pkg.text("ppt/slides/slide1.xml").unwrap();
        assert!(s1.contains("type=\"ctrTitle\"") && s1.contains("<p:fade/>") && s1.contains("gradFill"));
    }

    #[test]
    fn own_files_round_trip() {
        let original = deck();
        let bytes = deck_to_pptx("My deck", "aurora", &original, &pictures()).unwrap();
        let mut stored = 0;
        let mut store = |p: Picture| -> Result<String, AppError> {
            assert_eq!(p.mime, "image/png");
            stored += 1;
            Ok(format!("new{stored}"))
        };
        let back = pptx_to_deck(&bytes, &mut store).unwrap();
        assert_eq!(back.len(), original.len());
        for (a, b) in original.iter().zip(&back) {
            assert_eq!(a.base.layout, b.base.layout);
            assert_eq!(a.base.title, b.base.title);
            assert_eq!(a.base.subtitle, b.base.subtitle);
            assert_eq!(a.base.bullets, b.base.bullets);
            assert_eq!(a.base.body, b.base.body);
            assert_eq!(a.base.attribution, b.base.attribution);
            assert_eq!(a.base.notes, b.base.notes);
            assert_eq!(a.base.transition, b.base.transition);
            assert_eq!(a.base.reveal, b.base.reveal);
            assert!((a.base.fit - b.base.fit).abs() < 1e-6);
            assert_eq!(a.image_side, b.image_side);
            assert_eq!(a.elements.len(), b.elements.len(), "{:?}", b.elements);
            for (x, y) in a.elements.iter().zip(&b.elements) {
                assert_eq!((x.kind.as_str(), x.id.as_str(), x.shape.as_str(), x.behind), (y.kind.as_str(), y.id.as_str(), y.shape.as_str(), y.behind));
                for (u, v) in [(x.x, y.x), (x.y, y.y), (x.w, y.w), (x.h, y.h)] {
                    assert!((u - v).abs() < 0.5, "{x:?} vs {y:?}");
                }
                assert_eq!((x.text.as_str(), x.color.as_str(), x.fill.as_str(), x.stroke.as_str()), (y.text.as_str(), y.color.as_str(), y.fill.as_str(), y.stroke.as_str()));
                assert_eq!((x.size, x.bold, x.italic, x.align.as_str(), x.fit.as_str()), (y.size, y.bold, y.italic, y.align.as_str(), y.fit.as_str()));
                assert_eq!((&x.rows, x.header, x.stroke_width), (&y.rows, y.header, y.stroke_width));
            }
        }
        assert_eq!(back[3].base.columns, vec![vec!["a", "b"], vec!["c"]]);
        assert_eq!(back[2].elements[0].src, "media:new1");
        assert_eq!(back[2].elements[1].src, "media:new1", "one picture, stored once");
        assert_eq!(stored, 1);
    }

    fn build_pptx(slides: &[&str], extra: &[(&str, Vec<u8>)], slide_rels: &[&str]) -> Vec<u8> {
        let mut w = PackageWriter::new();
        w.deflated("_rels/.rels", rels_xml_pkg(&[("rId1", format!("{REL}/officeDocument"), "ppt/presentation.xml".into())]).as_bytes()).unwrap();
        let ids: String = (0..slides.len()).map(|i| format!("<p:sldId id=\"{}\" r:id=\"rId{}\"/>", 256 + i, i + 1)).collect();
        // 4:3 on purpose.
        w.deflated("ppt/presentation.xml", format!("{DECL}<p:presentation {NSDECL}><p:sldIdLst>{ids}</p:sldIdLst><p:sldSz cx=\"9144000\" cy=\"6858000\"/></p:presentation>").as_bytes()).unwrap();
        let rels: Vec<(String, String, String)> = (0..slides.len()).map(|i| (format!("rId{}", i + 1), format!("{REL}/slide"), format!("slides/slide{}.xml", i + 1))).collect();
        w.deflated("ppt/_rels/presentation.xml.rels", rels_xml(&rels).as_bytes()).unwrap();
        for (i, s) in slides.iter().enumerate() {
            w.deflated(&format!("ppt/slides/slide{}.xml", i + 1), format!("{DECL}<p:sld {NSDECL}><p:cSld><p:spTree>{s}</p:spTree></p:cSld></p:sld>").as_bytes()).unwrap();
            if let Some(r) = slide_rels.get(i) {
                w.deflated(&format!("ppt/slides/_rels/slide{}.xml.rels", i + 1), r.as_bytes()).unwrap();
            }
        }
        for (name, data) in extra {
            w.stored(name, data).unwrap();
        }
        w.finish().unwrap()
    }

    fn ph_sp(ty: &str, texts: &[&str]) -> String {
        let paras: String = texts.iter().map(|t| format!("<a:p><a:r><a:t>{t}</a:t></a:r></a:p>")).collect();
        format!("<p:sp><p:nvSpPr><p:cNvPr id=\"2\" name=\"x\"/><p:cNvSpPr/><p:nvPr><p:ph type=\"{ty}\"/></p:nvPr></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/>{paras}</p:txBody></p:sp>")
    }

    #[test]
    fn foreign_files_are_approximated() {
        let s1 = format!("{}{}", ph_sp("ctrTitle", &["Welcome"]), ph_sp("subTitle", &["By me"]));
        let s2 = format!(
            "{}{}<p:pic><p:nvPicPr><p:cNvPr id=\"4\" name=\"Picture 3\" descr=\"cat\"/><p:cNvPicPr/><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:embed=\"rId7\"/></p:blipFill>\
             <p:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"4572000\" cy=\"3429000\"/></a:xfrm></p:spPr></p:pic>\
             <p:grpSp><p:nvGrpSpPr><p:cNvPr id=\"5\" name=\"g\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x=\"914400\" y=\"0\"/><a:ext cx=\"914400\" cy=\"914400\"/><a:chOff x=\"0\" y=\"0\"/><a:chExt cx=\"914400\" cy=\"914400\"/></a:xfrm></p:grpSpPr>\
             <p:sp><p:nvSpPr><p:cNvPr id=\"6\" name=\"tb\"/><p:cNvSpPr txBox=\"1\"/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"914400\" cy=\"457200\"/></a:xfrm></p:spPr>\
             <p:txBody><a:bodyPr/><a:p><a:r><a:rPr sz=\"2400\" b=\"1\"><a:solidFill><a:srgbClr val=\"FF0000\"/></a:solidFill></a:rPr><a:t>Note</a:t></a:r></a:p></p:txBody></p:sp></p:grpSp>",
            ph_sp("title", &["Agenda"]),
            ph_sp("body", &["First", "Second"])
        );
        let s3 = ph_sp("title", &["Only a title"]);
        let rels2 = rels_xml(&[("rId7".into(), format!("{REL}/image"), "../media/image1.png".into())]);
        let bytes = build_pptx(&[&s1, &s2, &s3, ""], &[("ppt/media/image1.png", PNG.to_vec())], &["", &rels2]);
        let mut store = |_p: Picture| -> Result<String, AppError> { Ok("m1".into()) };
        let back = pptx_to_deck(&bytes, &mut store).unwrap();
        assert_eq!(back.len(), 4);
        assert_eq!((back[0].base.layout.as_str(), back[0].base.title.as_str(), back[0].base.subtitle.as_str()), ("title", "Welcome", "By me"));
        assert_eq!((back[1].base.layout.as_str(), back[1].base.title.as_str()), ("content", "Agenda"));
        assert_eq!(back[1].base.bullets, vec!["First", "Second"]);
        let img = back[1].elements.iter().find(|e| e.kind == "image").expect("picture");
        assert_eq!((img.src.as_str(), img.alt.as_str()), ("media:m1", "cat"));
        // 4:3 → height-limited scale 360/6858000, centred horizontally (80 px each side).
        assert!((img.x - 80.0).abs() < 0.5 && (img.w - 240.0).abs() < 0.5 && (img.h - 180.0).abs() < 0.5, "{img:?}");
        let txt = back[1].elements.iter().find(|e| e.kind == "text").expect("text box");
        assert_eq!((txt.text.as_str(), txt.color.as_str(), txt.bold), ("Note", "#ff0000", true));
        assert!((txt.x - (80.0 + 48.0)).abs() < 0.5, "group offset applied: {txt:?}");
        assert_eq!(back[2].base.layout, "section");
        assert_eq!(back[3].base.layout, "blank");
    }

    #[test]
    fn not_a_pptx() {
        let mut store = |_p: Picture| -> Result<String, AppError> { Ok("x".into()) };
        assert!(matches!(pptx_to_deck(b"hello", &mut store), Err(AppError::BadRequest(_))));
        let empty = PackageWriter::new().finish().unwrap();
        assert!(matches!(pptx_to_deck(&empty, &mut store), Err(AppError::BadRequest(_))));
    }

    #[test]
    fn paths_resolve() {
        assert_eq!(resolve_target("ppt/slides", "../media/image1.png"), "ppt/media/image1.png");
        assert_eq!(resolve_target("", "ppt/presentation.xml"), "ppt/presentation.xml");
        assert_eq!(resolve_target("ppt/slides", "/ppt/media/a.png"), "ppt/media/a.png");
    }
}
