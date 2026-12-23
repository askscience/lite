//! A new .odt: an empty document with the styles and the page of the one to save, for
//! [`super::save`] to write the text into.

use lite_office::xml::escape;
use wordcraft_doc::styles::StyleKind;
use wordcraft_doc::Document;

use super::props::{self, cm};
use super::read::{Parts, CONTENT, STYLES};
use super::save::named;

const NS: &str = r#"xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0" xmlns:xlink="http://www.w3.org/1999/xlink" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:meta="urn:oasis:names:tc:opendocument:xmlns:meta:1.0" xmlns:svg="urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0" xmlns:loext="urn:org:documentfoundation:names:experimental:office:xmlns:loext:1.0""#;

pub fn blank(d: &Document) -> Parts {
    let mut p = Parts::new();
    let mut put = |n: &str, s: String| p.insert(n.into(), s.into_bytes());
    put("mimetype", "application/vnd.oasis.opendocument.text".into());
    put("META-INF/manifest.xml", r#"<?xml version="1.0" encoding="UTF-8"?>
<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0" manifest:version="1.3"><manifest:file-entry manifest:full-path="/" manifest:version="1.3" manifest:media-type="application/vnd.oasis.opendocument.text"/><manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/><manifest:file-entry manifest:full-path="styles.xml" manifest:media-type="text/xml"/><manifest:file-entry manifest:full-path="meta.xml" manifest:media-type="text/xml"/></manifest:manifest>"#.into());
    let c = &d.core;
    let now = lite_office::files::local_time(lite_office::files::now(), "%Y-%m-%dT%H:%M:%S");
    put("meta.xml", format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<office:document-meta {NS} office:version=\"1.3\"><office:meta><meta:generator>Lite Word</meta:generator><dc:title>{}</dc:title><meta:initial-creator>{}</meta:initial-creator><dc:creator>{}</dc:creator><meta:creation-date>{now}</meta:creation-date><dc:date>{now}</dc:date></office:meta></office:document-meta>",
        escape(&c.title), escape(&c.creator), escape(&c.creator)
    ));
    let list = |l: props::List| -> String { l.iter().map(|(k, v)| format!(" {k}=\"{}\"", escape(v))).collect() };
    let s = &d.styles;
    let mut out = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<office:document-styles {NS} office:version=\"1.3\"><office:styles><style:default-style style:family=\"paragraph\"><style:paragraph-properties{} style:tab-stop-distance=\"{}\"/><style:text-properties{}/></style:default-style><style:default-style style:family=\"table\"><style:table-properties table:border-model=\"collapsing\"/></style:default-style>",
        list(props::para_attrs(&s.default_para)),
        cm(if d.settings.default_tab > 1.0 { d.settings.default_tab } else { 35.45 }),
        list(props::text_attrs(&s.default_chr))
    );
    for t in &s.styles {
        match t.kind {
            StyleKind::Paragraph => out.push_str(&named(t, "paragraph")),
            StyleKind::Character => out.push_str(&named(t, "text")),
            _ => {}
        }
    }
    out.push_str("<style:style style:name=\"Graphics\" style:family=\"graphic\"/><style:style style:name=\"Frame\" style:family=\"graphic\"/>");
    out.push_str("<text:notes-configuration text:note-class=\"footnote\" style:num-format=\"1\" text:start-value=\"0\" text:footnotes-position=\"page\" text:start-numbering-at=\"document\"/><text:notes-configuration text:note-class=\"endnote\" style:num-format=\"i\" text:start-value=\"0\"/>");
    let p1 = &d.last_section;
    out.push_str(&format!(
        "</office:styles><office:automatic-styles><style:page-layout style:name=\"Mpm1\"><style:page-layout-properties fo:page-width=\"{}\" fo:page-height=\"{}\" style:num-format=\"1\" style:print-orientation=\"{}\" fo:margin-top=\"{}\" fo:margin-bottom=\"{}\" fo:margin-left=\"{}\" fo:margin-right=\"{}\"/><style:header-style/><style:footer-style/></style:page-layout></office:automatic-styles><office:master-styles><style:master-page style:name=\"Standard\" style:page-layout-name=\"Mpm1\"/></office:master-styles></office:document-styles>",
        cm(p1.page_w), cm(p1.page_h), if p1.landscape { "landscape" } else { "portrait" }, cm(p1.margin_top), cm(p1.margin_bottom), cm(p1.margin_left), cm(p1.margin_right)
    ));
    put(STYLES, out);
    put(CONTENT, format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<office:document-content {NS} office:version=\"1.3\"><office:automatic-styles/><office:body><office:text><text:p text:style-name=\"Standard\"/></office:text></office:body></office:document-content>"));
    p
}
