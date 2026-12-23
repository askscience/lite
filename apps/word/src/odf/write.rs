//! New content as OpenDocument XML: paragraphs, runs, tables, notes, comments, and the
//! automatic styles they need. What was in the file already is not written here
//! ([`super::save`]).

use std::collections::HashMap;

use lite_office::xml::escape;
use wordcraft_doc::numbering::Level;
use wordcraft_doc::para::{InlineObject, NoteKind, Paragraph, Wrap};
use wordcraft_doc::props::{Align, Borders, CellProps, CharProps, NumRef, ParaProps, RowProps, VAlign, VMerge};
use wordcraft_doc::section::NumFormat;
use wordcraft_doc::styles::{PartSet, TablePart};
use wordcraft_doc::table::Table;
use wordcraft_doc::{Block, Blocks, Document};

use super::props::{self, cm, List};
use super::read::{style_name, OUTLINE};

pub struct Gen<'a> {
    pub doc: &'a Document,
    /// The automatic styles made: family, what is in them, name.
    pub made: Vec<(&'static str, String, String)>,
    /// List styles made, by the document's list.
    lists: HashMap<u32, String>,
    list_xml: Vec<String>,
    /// List styles the file has.
    pub known_lists: Vec<String>,
    /// Pictures used: their name in the file, their key in the document.
    pub pictures: Vec<(String, String)>,
    /// The names comments have in the file.
    pub comments: HashMap<u32, String>,
    prefix: &'static str,
    count: usize,
    /// Objects of the file and their XML: one that moved stays what it was.
    pub known: Vec<(&'a InlineObject, &'a str)>,
    /// The notes and boxes being written: a note's text holds its own mark.
    within: Vec<u32>,
}

fn attrs(l: &List) -> String {
    l.iter().map(|(k, v)| format!(" {k}=\"{}\"", escape(v))).collect()
}

/// Text as it stands in a paragraph: white space that would be read as less is spelled
/// out. `before` and `after`: what it goes between.
pub fn letters(s: &str, before: Option<char>, after: Option<char>) -> String {
    let mut out = String::new();
    let mut last = before;
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            ' ' => {
                let next = it.peek().copied().or(after);
                // After an edge or another space, and before one, a space is nothing.
                if last.is_none_or(|l| matches!(l, ' ' | '\n' | '\t')) || next.is_none_or(|n| n == ' ') {
                    let mut n = 1;
                    while it.next_if_eq(&' ').is_some() {
                        n += 1;
                    }
                    out.push_str(&if n == 1 { "<text:s/>".to_string() } else { format!("<text:s text:c=\"{n}\"/>") });
                    last = Some('s');
                    continue;
                }
                out.push(' ');
            }
            '\t' => out.push_str("<text:tab/>"),
            '\n' => out.push_str("<text:line-break/>"),
            '\u{c}' | '\u{e}' => {}
            '\u{FFFC}' => {}
            c if (c as u32) < 32 => {}
            c => out.push_str(&escape(c.encode_utf8(&mut [0; 4]))),
        }
        last = Some(c);
    }
    out
}

impl<'a> Gen<'a> {
    /// `file`: what is written already, whose names are not given again.
    pub fn new(doc: &'a Document, prefix: &'static str, file: &[&str]) -> Gen<'a> {
        let quoted = format!("\"{prefix}");
        let number = |s: &str| s.trim_start_matches('L').split('"').next().and_then(|n| n.parse::<usize>().ok()).filter(|n| *n < usize::MAX / 2);
        let count = file.iter().flat_map(|f| f.match_indices(&quoted).filter_map(|(at, _)| number(&f[at + quoted.len()..]))).max().unwrap_or(0);
        Gen { doc, made: Vec::new(), lists: HashMap::new(), list_xml: Vec::new(), known_lists: Vec::new(), pictures: Vec::new(), comments: HashMap::new(), prefix, count, known: Vec::new(), within: Vec::new() }
    }

    /// The automatic styles made, as they go in the file.
    pub fn styles(&self) -> String {
        let mut s: String = self.made.iter().map(|(_, xml, _)| xml.as_str()).collect();
        s.push_str(&self.list_xml.concat());
        s
    }

    /// Something else among the automatic styles.
    pub fn raw(&mut self, xml: String) {
        self.list_xml.push(xml);
    }

    /// An automatic style: `head` more attributes, `body` its property elements.
    pub fn style(&mut self, family: &'static str, head: &str, body: &str) -> String {
        let key = format!(" style:family=\"{family}\"{head}>{body}</style:style>");
        if let Some((_, _, n)) = self.made.iter().find(|(_, xml, _)| xml.ends_with(&key) && xml.starts_with("<style:style style:name=\"")) {
            return n.clone();
        }
        self.count += 1;
        let name = format!("{}{}", self.prefix, self.count);
        self.made.push((family, format!("<style:style style:name=\"{name}\"{key}"), name.clone()));
        name
    }

    pub fn paragraph_style(&mut self, parent: &str, p: &ParaProps, text: &str) -> String {
        let a = props::para_attrs(p);
        let tabs = props::tabs_xml(p);
        if a.is_empty() && tabs.is_none() && text.is_empty() {
            return parent.to_string();
        }
        let body = format!("<style:paragraph-properties{}>{}</style:paragraph-properties>{text}", attrs(&a), tabs.unwrap_or_default());
        self.style("paragraph", &format!(" style:parent-style-name=\"{}\"", escape(parent)), &body)
    }

    /// The span style for letters, if they need one.
    pub fn text_style(&mut self, c: &CharProps) -> Option<String> {
        let a = props::text_attrs(c);
        let named = c.style.as_deref().map(style_name);
        match (a.is_empty(), named) {
            (true, n) => n,
            (false, n) => Some(self.style("text", &n.map_or(String::new(), |n| format!(" style:parent-style-name=\"{}\"", escape(&n))), &format!("<style:text-properties{}/>", attrs(&a)))),
        }
    }

    /// Letters and objects of a paragraph. `before`, `after`: what they stand between.
    pub fn inline(&mut self, p: &Paragraph, before: Option<char>, after: Option<char>) -> String {
        let mut out = String::new();
        let mut objects = p.objects.iter();
        let mut last = before;
        for (r, c) in p.run_ranges() {
            let text = &p.text[r.clone()];
            let next = p.text[r.end..].chars().next().or(after);
            let mut body = String::new();
            let mut from = 0;
            for (i, ch) in text.char_indices() {
                if ch == wordcraft_doc::para::OBJ {
                    body.push_str(&letters(&text[from..i], last, Some('x')));
                    from = i + ch.len_utf8();
                    let xml = objects.next().map(|o| self.object(o)).unwrap_or_default();
                    // A note's own mark is not written: nor the space after it.
                    if xml.is_empty() {
                        if last.is_none() && text[from..].starts_with(' ') {
                            from += 1;
                        }
                    } else {
                        body.push_str(&xml);
                        last = Some('x');
                    }
                }
            }
            body.push_str(&letters(text.get(from..).unwrap_or(""), last, next));
            last = text.chars().next_back().or(last);
            if c.del.is_some() || body.is_empty() {
                continue;
            }
            let mut look = c.clone();
            (look.link, look.ins, look.del, look.fmt_change) = (None, None, None, None);
            // The link itself can have the style.
            let named = look.style.clone().filter(|_| c.link.is_some());
            if named.is_some() {
                look.style = None;
            }
            // The mark of a note is raised by the note's own style.
            if text.chars().all(|c| c == wordcraft_doc::para::OBJ) {
                look.vert_align = None;
            }
            let body = match self.text_style(&look) {
                Some(s) => format!("<text:span text:style-name=\"{}\">{body}</text:span>", escape(&s)),
                None => body,
            };
            out.push_str(&match &c.link {
                Some(l) => {
                    let s = named.filter(|n| n != "Internet_20_link").map_or(String::new(), |n| format!(" text:style-name=\"{0}\" text:visited-style-name=\"{0}\"", escape(&style_name(&n))));
                    format!("<text:a xlink:type=\"simple\" xlink:href=\"{}\"{s}>{body}</text:a>", escape(l))
                }
                None => body,
            });
        }
        out
    }

    fn picture(&mut self, key: &str) -> Option<String> {
        if let Some(p) = self.pictures.iter().find(|p| p.1 == key) {
            return Some(p.0.clone());
        }
        let data = self.doc.media.get(key)?;
        let ext = match image::guess_format(data) {
            Ok(image::ImageFormat::Jpeg) => "jpg",
            Ok(image::ImageFormat::Gif) => "gif",
            Ok(image::ImageFormat::Bmp) => "bmp",
            Ok(image::ImageFormat::Tiff) => "tif",
            Ok(image::ImageFormat::WebP) => "webp",
            Ok(_) => "png",
            Err(_) => key.rsplit_once('.').map_or("png", |e| e.1),
        };
        // Named by what is in it, so that the same picture is there once.
        let h = data.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3));
        let name = format!("Pictures/{h:016X}{:08X}.{ext}", data.len());
        self.pictures.push((name.clone(), key.to_string()));
        Some(name)
    }

    pub fn annotation(&mut self, id: u32) -> String {
        let Some(c) = self.doc.comments.get(&id) else { return String::new() };
        let name = self.comment_name(id);
        let parent = c.parent.map(|p| self.comment_name(p));
        let body: String = self.doc.parts.get(&c.part).map(|p| p.blocks.clone()).unwrap_or_default().iter().map(|b| self.block(b)).collect();
        format!(
            "<office:annotation office:name=\"{}\"{}{}><dc:creator>{}</dc:creator><dc:date>{}</dc:date>{body}</office:annotation>",
            escape(&name),
            if c.resolved { " loext:resolved=\"true\"" } else { "" },
            parent.map_or(String::new(), |p| format!(" loext:parent-name=\"{}\"", escape(&p))),
            escape(&c.author),
            escape(c.date.trim_end_matches('Z')),
        )
    }

    pub fn comment_name(&mut self, id: u32) -> String {
        self.comments.entry(id).or_insert_with(|| format!("__Lite__{id}_{:x}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64))).clone()
    }

    fn object(&mut self, o: &InlineObject) -> String {
        if let Some(k) = self.known.iter().find(|k| k.0 == o) {
            return k.1.to_string();
        }
        match o {
            InlineObject::Image { media, w, h, alt, float, .. } => {
                let Some(name) = self.picture(media) else { return String::new() };
                let place = if float.wrap == Wrap::Inline {
                    self.style("graphic", " style:parent-style-name=\"Graphics\"", "<style:graphic-properties style:vertical-pos=\"middle\" style:vertical-rel=\"line\" fo:padding=\"0cm\" fo:border=\"none\"/>")
                } else {
                    self.style("graphic", " style:parent-style-name=\"Graphics\"", "<style:graphic-properties style:wrap=\"parallel\" style:horizontal-pos=\"from-left\" style:horizontal-rel=\"paragraph\" style:vertical-pos=\"from-top\" style:vertical-rel=\"paragraph\" fo:padding=\"0cm\" fo:border=\"none\"/>")
                };
                self.count += 1;
                format!(
                    "<draw:frame draw:style-name=\"{place}\" draw:name=\"Image{}\" text:anchor-type=\"{}\"{} svg:width=\"{}\" svg:height=\"{}\"><draw:image xlink:href=\"{name}\" xlink:type=\"simple\" xlink:show=\"embed\" xlink:actuate=\"onLoad\"/>{}</draw:frame>",
                    self.count,
                    if float.wrap == Wrap::Inline { "as-char" } else { "char" },
                    if float.wrap == Wrap::Inline { String::new() } else { format!(" svg:x=\"{}\" svg:y=\"{}\"", cm(float.x), cm(float.y)) },
                    cm(*w),
                    cm(*h),
                    if alt.is_empty() { String::new() } else { format!("<svg:desc>{}</svg:desc>", escape(alt)) }
                )
            }
            InlineObject::Shape { story: Some(s), .. } | InlineObject::NoteRef { id: s, .. } if self.within.contains(s) => String::new(),
            InlineObject::Shape { w, h, float, story: Some(s), .. } => {
                self.within.push(*s);
                let body: String = self.doc.parts.get(s).map(|p| p.blocks.clone()).unwrap_or_default().iter().map(|b| self.block(b)).collect();
                self.within.pop();
                let style = self.style("graphic", " style:parent-style-name=\"Frame\"", "<style:graphic-properties style:wrap=\"parallel\" fo:padding=\"0.15cm\" fo:border=\"0.5pt solid #000000\"/>");
                self.count += 1;
                format!(
                    "<draw:frame draw:style-name=\"{style}\" draw:name=\"Frame{}\" text:anchor-type=\"{}\" svg:x=\"{}\" svg:y=\"{}\" svg:width=\"{}\" svg:height=\"{}\"><draw:text-box>{body}</draw:text-box></draw:frame>",
                    self.count,
                    if float.wrap == Wrap::Inline { "as-char" } else { "paragraph" },
                    cm(float.x),
                    cm(float.y),
                    cm(*w),
                    cm(*h)
                )
            }
            InlineObject::NoteRef { kind, id, custom } => {
                let foot = *kind == NoteKind::Footnote;
                self.within.push(*id);
                let mut body: String = self.doc.parts.get(id).map(|p| p.blocks.clone()).unwrap_or_default().iter().map(|b| match b.as_ref() {
                    Block::Para(p) if p.props.style.is_none() => {
                        let mut p = p.clone();
                        p.props.style = Some(if foot { "Footnote" } else { "Endnote" }.into());
                        self.block(&Block::Para(p))
                    }
                    b => self.block(b),
                }).collect();
                self.within.pop();
                if body.is_empty() {
                    body = "<text:p/>".into();
                }
                self.count += 1;
                format!(
                    "<text:note text:id=\"lite{}\" text:note-class=\"{}\"><text:note-citation{}>{}</text:note-citation><text:note-body>{body}</text:note-body></text:note>",
                    self.count,
                    if foot { "footnote" } else { "endnote" },
                    if custom.is_empty() { String::new() } else { format!(" text:label=\"{}\"", escape(custom)) },
                    if custom.is_empty() { "1".into() } else { escape(custom) }
                )
            }
            InlineObject::CommentStart { id } => self.annotation(*id),
            InlineObject::CommentEnd { id } => {
                let mut s = format!("<office:annotation-end office:name=\"{}\"/>", escape(&self.comment_name(*id)));
                let replies: Vec<u32> = self.doc.comments.iter().filter(|(_, c)| c.parent == Some(*id)).map(|(i, _)| *i).collect();
                for r in replies {
                    s.push_str(&self.annotation(r));
                }
                s
            }
            InlineObject::BookmarkStart { name } => format!("<text:bookmark-start text:name=\"{}\"/>", escape(name)),
            InlineObject::BookmarkEnd { name } => format!("<text:bookmark-end text:name=\"{}\"/>", escape(name)),
            InlineObject::Field { instr, result, .. } => match instr.split_whitespace().next().unwrap_or("") {
                "PAGE" => format!("<text:page-number text:select-page=\"current\">{}</text:page-number>", escape(result)),
                "NUMPAGES" => format!("<text:page-count>{}</text:page-count>", escape(result)),
                "TITLE" => format!("<text:title>{}</text:title>", escape(result)),
                "AUTHOR" => format!("<text:initial-creator>{}</text:initial-creator>", escape(result)),
                _ => letters(result, Some('x'), Some('x')),
            },
            InlineObject::Equation { linear, .. } => letters(linear, Some('x'), Some('x')),
            InlineObject::Opaque { format, xml, text } => if format == "odt" { xml.clone() } else { letters(text, Some('x'), Some('x')) },
            _ => String::new(),
        }
    }

    /// Whether the paragraph is a heading, and of which level.
    pub fn heading(&self, p: &ParaProps) -> Option<u8> {
        let from = |s: &str| self.doc.styles.chain(s).iter().rev().find_map(|k| k.para.outline_level);
        p.outline_level.or_else(|| p.style.as_deref().and_then(from)).filter(|l| *l < 9).map(|l| l + 1)
    }

    /// The start tag of a paragraph, and its name. `text`: the text properties its style
    /// has to carry.
    pub fn open(&mut self, p: &ParaProps, text: &str) -> (String, &'static str) {
        let parent = p.style.as_deref().map_or("Standard".into(), style_name);
        let mut own = p.clone();
        (own.style, own.outline_level) = (None, None);
        let style = self.paragraph_style(&parent, &own, text);
        match self.heading(p) {
            Some(l) => (format!("<text:h text:style-name=\"{}\" text:outline-level=\"{l}\">", escape(&style)), "text:h"),
            None => (format!("<text:p text:style-name=\"{}\">", escape(&style)), "text:p"),
        }
    }

    pub fn paragraph(&mut self, p: &Paragraph) -> String {
        let (open, name) = self.open(&p.props, "");
        format!("{open}{}</{name}>", self.inline(p, None, None))
    }

    /// A block, a list paragraph without its list.
    pub fn block(&mut self, b: &Block) -> String {
        match b {
            Block::Para(p) => self.paragraph(p),
            Block::Table(t) => self.table(t),
        }
    }

    /// Blocks with the lists around those that are in one.
    pub fn blocks(&mut self, b: &Blocks) -> String {
        let mut out = String::new();
        let mut open: Option<NumRef> = None;
        for b in b {
            let num = b.as_para().and_then(|p| p.props.numbering);
            let xml = self.block(b);
            match num {
                Some(n) => {
                    out.push_str(&self.listed(n, &xml, open.is_some_and(|o| o.num == n.num)));
                }
                None => out.push_str(&xml),
            }
            if num.is_some() {
                open = num;
            }
        }
        out
    }

    /// A paragraph as an item of a list of its own.
    pub fn listed(&mut self, n: NumRef, xml: &str, goes_on: bool) -> String {
        // The chapters' numbers are the headings' own, not a list.
        if self.doc.numbering.abstract_of(n.num).is_some_and(|a| a.name.as_deref() == Some(OUTLINE)) {
            return xml.to_string();
        }
        let style = self.list_style(n.num);
        let deep = usize::from(n.level.min(8));
        let first = format!("<text:list text:style-name=\"{}\"{}><text:list-item>", escape(&style), if goes_on { " text:continue-numbering=\"true\"" } else { "" });
        format!("{first}{}{xml}{}</text:list-item></text:list>", "<text:list><text:list-item>".repeat(deep), "</text:list-item></text:list>".repeat(deep))
    }

    fn list_style(&mut self, num: u32) -> String {
        if let Some(s) = self.lists.get(&num) {
            return s.clone();
        }
        let n = &self.doc.numbering;
        let abs = n.nums.iter().find(|x| x.id == num).and_then(|x| n.abstracts.iter().find(|a| a.id == x.abstract_id));
        if let Some(name) = abs.and_then(|a| a.name.clone()).filter(|n| self.known_lists.contains(n)) {
            self.lists.insert(num, name.clone());
            return name;
        }
        self.count += 1;
        let name = format!("{}L{}", self.prefix, self.count);
        let mut xml = format!("<text:list-style style:name=\"{name}\">");
        for l in 0..9u8 {
            if let Some(v) = n.level(num, l) {
                xml.push_str(&level(v, l + 1));
            }
        }
        xml.push_str("</text:list-style>");
        self.list_xml.push(xml);
        self.lists.insert(num, name.clone());
        name
    }

    pub fn cell_attrs(p: &CellProps) -> List {
        let mut a: List = Vec::new();
        if p.borders.is_some() {
            let plain = p.borders.map(|b| {
                let bare = |b: Option<wordcraft_doc::props::Border>| b.map(|b| wordcraft_doc::props::Border { space: 0.0, ..b });
                Borders { top: bare(b.top), left: bare(b.left), bottom: bare(b.bottom), right: bare(b.right), ..Default::default() }
            });
            props::border_attrs(plain.as_ref(), &mut a);
        }
        if let Some([t, l, b, r]) = p.margins {
            a.extend([("fo:padding-top", cm(t)), ("fo:padding-left", cm(l)), ("fo:padding-bottom", cm(b)), ("fo:padding-right", cm(r))]);
        }
        a.extend(p.shading.map(|c| ("fo:background-color", props::hex(c))));
        a.extend(p.valign.map(|v| ("style:vertical-align", match v {
            VAlign::Top => "top",
            VAlign::Center => "middle",
            VAlign::Bottom => "bottom",
        }.to_string())));
        a
    }

    pub fn row_attrs(p: &RowProps) -> List {
        let mut a: List = Vec::new();
        if let Some(h) = p.height {
            a.push((if p.height_rule == wordcraft_doc::props::HeightRule::Exact { "style:row-height" } else { "style:min-row-height" }, cm(h)));
        }
        if p.cant_split {
            a.push(("fo:keep-together", "always".into()));
        }
        a
    }

    pub fn column(&mut self, w: f32) -> String {
        let s = self.style("table-column", "", &format!("<style:table-column-properties style:column-width=\"{}\"/>", cm(w)));
        format!("<table:table-column table:style-name=\"{s}\"/>")
    }

    /// The start tag of a cell with its spans.
    pub fn cell_open(&mut self, p: &CellProps, rows: usize) -> String {
        let a = Gen::cell_attrs(p);
        let style = if a.is_empty() { String::new() } else { format!(" table:style-name=\"{}\"", self.style("table-cell", "", &format!("<style:table-cell-properties{}/>", attrs(&a)))) };
        let mut s = format!("<table:table-cell{style}");
        if p.span > 1 || rows > 1 {
            s.push_str(&format!(" table:number-columns-spanned=\"{}\" table:number-rows-spanned=\"{rows}\"", p.span.max(1)));
        }
        s + " office:value-type=\"string\">"
    }

    pub fn table(&mut self, t: &Table) -> String {
        // There are no table styles here: what one gives goes on every cell.
        let from = t.props.style.as_deref().and_then(|s| self.doc.styles.table_style(s));
        let look = t.props.borders.or_else(|| from.as_ref().and_then(|s| s.parts.borders));
        let margins = t.props.cell_margins.or(from.as_ref().and_then(|s| s.parts.cell_margins)).filter(|m| m.iter().any(|v| *v > 0.0));
        let width: f32 = t.grid.iter().sum();
        let align = match t.props.align {
            Some(Align::Center) => "center",
            Some(Align::Right) => "right",
            _ if t.props.indent.is_some() => "left",
            _ => "margins",
        };
        let own = format!("<style:table-properties style:width=\"{}\" table:align=\"{align}\"{} table:border-model=\"collapsing\"/>", cm(width), t.props.indent.map_or(String::new(), |v| format!(" fo:margin-left=\"{}\"", cm(v))));
        let style = self.style("table", "", &own);
        self.count += 1;
        let mut s = format!("<table:table table:name=\"Lite{}\" table:style-name=\"{style}\">", self.count);
        for w in &t.grid {
            s.push_str(&self.column(*w));
        }
        let last = t.rows.len();
        let reach = reaches(t);
        for (i, r) in t.rows.iter().enumerate() {
            let a = Gen::row_attrs(&r.props);
            let style = if a.is_empty() { String::new() } else { format!(" table:style-name=\"{}\"", self.style("table-row", "", &format!("<style:table-row-properties{}/>", attrs(&a)))) };
            let (open, close) = if r.props.header { ("<table:table-header-rows>", "</table:table-header-rows>") } else { ("", "") };
            s.push_str(&format!("{open}<table:table-row{style}>"));
            let mut col = 0;
            let cols: usize = r.cells.iter().map(|c| c.span()).sum();
            for (n, c) in r.cells.iter().enumerate() {
                let mut p = c.props.clone();
                let sides = (i == 0, i + 1 == last, col == 0, col + c.span() == cols);
                let edges = |b: &Borders| Borders {
                    top: if sides.0 { b.top } else { b.between },
                    bottom: if sides.1 { b.bottom } else { b.between },
                    left: if sides.2 { b.left } else { b.inside_v },
                    right: if sides.3 { b.right } else { b.inside_v },
                    ..Default::default()
                };
                let mut lines = look.as_ref().map(edges);
                let mut text = None;
                if let Some(st) = &from {
                    let (mut para, mut chr) = (st.para.clone(), CharProps::default());
                    let bands = (st.parts.band_size.unwrap_or(0), st.parts.col_band_size.unwrap_or(0));
                    for part in PartSet::of_cell(&t.props.look, bands, (i, last), (col, c.span(), cols)).iter() {
                        let f = st.part(part);
                        chr.overlay(&f.chr);
                        para.align = f.align.or(para.align);
                        p.shading = c.props.shading.or(f.fill).or(p.shading);
                        p.valign = c.props.valign.or(f.v_align).or(p.valign);
                        if let Some(b) = f.borders.filter(|_| part != TablePart::WholeTable) {
                            let b = if part.is_row() {
                                Borders { top: b.top, bottom: b.bottom, ..edges(&b) }
                            } else if part.is_column() {
                                Borders { left: b.left, right: b.right, ..edges(&b) }
                            } else {
                                Borders { between: None, inside_v: None, ..b }
                            };
                            lines.get_or_insert_with(Borders::default).overlay(&b);
                        }
                    }
                    text = Some((para, chr));
                }
                if let (Some(l), Some(own)) = (&mut lines, &c.props.borders) {
                    l.overlay(own);
                }
                p.borders = lines.or(p.borders);
                p.margins = p.margins.or(margins).or(Some([0.0, 5.4, 0.0, 5.4]));
                let rows = reach[i][n];
                if rows == 0 {
                    s.push_str(&"<table:covered-table-cell/>".repeat(c.span()));
                } else {
                    s.push_str(&self.cell_open(&p, rows));
                    let styled = text.map(|(para, chr)| c.blocks.iter().map(|b| self.in_table(b, &para, &chr)).collect::<Blocks>());
                    s.push_str(&self.blocks(styled.as_ref().unwrap_or(&c.blocks)));
                    s.push_str("</table:table-cell>");
                    s.push_str(&"<table:covered-table-cell/>".repeat(c.span() - 1));
                }
                col += c.span();
            }
            s.push_str(&format!("</table:table-row>{close}"));
        }
        s.push_str("</table:table>");
        s
    }
}

/// What `$from` says and none of `$over` does, put into `$to`.
macro_rules! fill {
    ($to:expr, $from:expr, $over:expr, $($f:ident)+) => { $(if $to.$f.is_none() && $over.iter().all(|o| o.$f.is_none()) { $to.$f = $from.$f.clone(); })+ };
}

impl Gen<'_> {
    /// A paragraph of a table with what the table's style gives its text: the paragraph's own
    /// style, Normal too, and its own look win over it.
    fn in_table(&self, b: &std::sync::Arc<Block>, para: &ParaProps, chr: &CharProps) -> std::sync::Arc<Block> {
        let Some(p) = b.as_para() else { return b.clone() };
        let chain = |s: &str| self.doc.styles.chain(s);
        let own = chain(p.props.style.as_deref().unwrap_or("Normal"));
        let mut q = p.clone();
        let over: Vec<&ParaProps> = own.iter().map(|s| &s.para).collect();
        fill!(q.props, para, over, align space_before space_after line_spacing indent_left indent_right indent_first keep_next keep_lines);
        if *chr != CharProps::default() {
            for r in &mut q.runs {
                let mut over: Vec<&CharProps> = own.iter().map(|s| &s.chr).collect();
                if let Some(s) = &r.props.style {
                    over.extend(chain(s).iter().map(|s| &s.chr));
                }
                fill!(r.props, chr, over, font size bold italic underline color caps small_caps shading spacing);
            }
        }
        std::sync::Arc::new(Block::Para(q))
    }
}

/// Over how many rows every cell of a table goes; 0 for one that a cell above covers.
pub fn reaches(t: &Table) -> Vec<Vec<usize>> {
    let mut out: Vec<Vec<usize>> = t.rows.iter().map(|r| vec![1; r.cells.len()]).collect();
    let at = |r: &wordcraft_doc::table::Row, col: usize| {
        let mut x = r.first_grid();
        r.cells.iter().position(|c| {
            let was = x;
            x += c.span();
            was == col
        })
    };
    for i in 0..t.rows.len() {
        let mut col = t.rows[i].first_grid();
        for c in 0..t.rows[i].cells.len() {
            let cell = &t.rows[i].cells[c];
            if cell.props.vmerge == VMerge::Restart {
                let under: Vec<usize> = t.rows[i + 1..].iter().map_while(|r| at(r, col).filter(|k| r.cells[*k].props.vmerge == VMerge::Continue)).collect();
                out[i][c] = 1 + under.len();
                for (n, k) in under.iter().enumerate() {
                    out[i + 1 + n][*k] = 0;
                }
            }
            col += cell.span();
        }
    }
    out
}

/// One level of a list style.
pub fn level(l: &Level, n: u8) -> String {
    let place = format!(
        "<style:list-level-properties text:list-level-position-and-space-mode=\"label-alignment\"><style:list-level-label-alignment text:label-followed-by=\"listtab\" text:list-tab-stop-position=\"{0}\" fo:text-indent=\"{1}\" fo:margin-left=\"{0}\"/></style:list-level-properties>",
        cm(l.indent),
        cm(-l.hanging)
    );
    let look = attrs(&props::text_attrs(&l.chr));
    let place = if look.is_empty() { place } else { format!("{place}<style:text-properties{look}/>") };
    if l.format == NumFormat::Bullet {
        let c = l.text.chars().next().filter(|c| !('\u{F000}'..'\u{F900}').contains(c)).unwrap_or('•');
        return format!("<text:list-level-style-bullet text:level=\"{n}\" text:bullet-char=\"{}\">{place}</text:list-level-style-bullet>", escape(&c.to_string()));
    }
    let f = match l.format {
        NumFormat::LowerLetter => "a",
        NumFormat::UpperLetter => "A",
        NumFormat::LowerRoman => "i",
        NumFormat::UpperRoman => "I",
        NumFormat::None => "",
        _ => "1",
    };
    // "%1.%2)" is two numbers and a bracket.
    let (pre, post) = (l.text.split('%').next().unwrap_or(""), l.text.rsplit('%').next().map(|t| t.trim_start_matches(|c: char| c.is_ascii_digit())).unwrap_or(""));
    let shown = l.text.matches('%').count().max(1);
    format!(
        "<text:list-level-style-number text:level=\"{n}\"{}{} style:num-format=\"{f}\"{}{}>{place}</text:list-level-style-number>",
        if pre.is_empty() { String::new() } else { format!(" style:num-prefix=\"{}\"", escape(pre)) },
        if post.is_empty() { String::new() } else { format!(" style:num-suffix=\"{}\"", escape(post)) },
        if l.start != 1 { format!(" text:start-value=\"{}\"", l.start) } else { String::new() },
        if shown > 1 { format!(" text:display-levels=\"{shown}\"") } else { String::new() }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spaces_stay() {
        assert_eq!(letters("a b", Some('x'), Some('y')), "a b");
        assert_eq!(letters(" a ", None, None), "<text:s/>a<text:s/>");
        assert_eq!(letters("a   b", Some('x'), None), "a<text:s text:c=\"3\"/>b");
        assert_eq!(letters(" a", Some(' '), Some('b')), "<text:s/>a");
        assert_eq!(letters("<\t\n>", None, None), "&lt;<text:tab/><text:line-break/>&gt;");
    }
}
