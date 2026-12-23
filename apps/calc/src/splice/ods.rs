//! Changes written into an .ods: `content.xml` for cells, looks, sizes and charts,
//! `settings.xml` for frozen panes and the sheet shown.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use lite_calc_core::engine::{self, Pos, Value};
use lite_calc_core::ods_chart::{self, Lines};
use lite_calc_core::ods_io::{self, OdsStyles};
use lite_calc_core::workbook::{hidden_rows, unseen_rows, CellFormat, Chart, Filter, Freeze, Sheet, Workbook, MAX_SHEETS};
use lite_office::xml::{attrs, declare, escape, escape_attr, set_attr, unescape, Edits, Xml, NONE};

use crate::floats::{self, Geo};

use super::{address, changes, charts, source, Cell, Changes, Parts, Why};

const CONTENT: &str = "content.xml";
const SETTINGS: &str = "settings.xml";
const MANIFEST: &str = "META-INF/manifest.xml";
const ROWS: &str = "table:number-rows-repeated";
const COLS: &str = "table:number-columns-repeated";

type Done<T> = Result<T, Why>;

fn text(p: &Parts, n: &str) -> Done<String> {
    p.get(n).and_then(|b| String::from_utf8(b.clone()).ok()).ok_or(Why("a part is missing"))
}

fn xml(s: &str) -> Done<Xml<'_>> {
    Xml::parse(s).ok_or(Why("not well-formed"))
}

fn kid(x: &Xml, e: usize, name: &str) -> Option<usize> {
    x.children(e).find(|c| x.name(*c) == name)
}

fn many(x: &Xml, e: usize, key: &str) -> u32 {
    x.attr(e, key).and_then(|v| v.parse().ok()).unwrap_or(1).max(1)
}

/// An element (as text) standing for `n` of its kind.
fn times(el: &str, key: &str, n: u32) -> String {
    if n == 0 {
        return String::new();
    }
    let end = tag_end(el);
    format!("{}{}", set_attr(&el[..end], key, (n > 1).then(|| n.to_string()).as_deref()), &el[end..])
}

fn tag_end(el: &str) -> usize {
    let mut q = 0u8;
    for (i, b) in el.bytes().enumerate() {
        match (b, q) {
            (b'"' | b'\'', 0) => q = b,
            (b, _) if b == q && q != 0 => q = 0,
            (b'>', 0) => return i + 1,
            _ => {}
        }
    }
    el.len()
}

/// `tag` as a start tag with `inner` in it.
fn filled(tag: &str, inner: &str) -> String {
    let t = tag.trim_end_matches('>').trim_end_matches('/').trim_end();
    let name = t[1..].split(|c: char| c.is_whitespace()).next().unwrap_or("");
    if inner.is_empty() { format!("{t}/>") } else { format!("{t}>{inner}</{name}>") }
}

/// What is done to one row.
#[derive(Default)]
struct Row {
    cells: BTreeSet<u32>,
    height: Option<Option<u32>>,
    /// How it is hidden now, if it is.
    hidden: Option<Option<&'static str>>,
}

pub fn save(mut p: Parts, base: &Workbook, now: &Workbook, was: &[BTreeMap<String, Value>], values: &[BTreeMap<String, Value>]) -> Done<Parts> {
    let src = text(&p, CONTENT)?;
    let styles = text(&p, "styles.xml").ok();
    let x = xml(&src)?;
    let book = (0..x.els.len()).find(|e| x.name(*e) == "office:spreadsheet").ok_or(Why("no spreadsheet"))?;
    let tables: Vec<usize> = x.children(book).filter(|c| x.name(*c) == "table:table" && !x.attr(*c, "table:name").is_some_and(|n| ods_io::outside(&n))).collect();
    let old = &tables[..tables.len().min(MAX_SHEETS)];
    if old.len() != base.sheets.len() {
        return Err(Why("sheets that do not line up"));
    }
    let mut looks = Looks::new(&x, &src, styles.as_deref());
    let mut settings = text(&p, SETTINGS).ok();
    let forms = engine::Forms::new(now, true);
    let mut out: Vec<(Option<usize>, String)> = Vec::new();
    let empty = (Sheet::default(), BTreeMap::new());
    let renamed: Vec<(String, Option<String>)> = base
        .sheets
        .iter()
        .filter_map(|b| match now.sheets.iter().find(|s| s.origin.id == b.origin.id) {
            Some(s) if s.name == b.name => None,
            Some(s) => Some((b.name.clone(), Some(s.name.clone()))),
            None => Some((b.name.clone(), None)),
        })
        .collect();
    let gone: Vec<usize> = (0..old.len()).filter(|i| !now.sheets.iter().any(|s| s.origin.id == base.sheets[*i].origin.id)).collect();
    for (j, s) in now.sheets.iter().enumerate() {
        let from = source(base, s);
        let copy = from.is_some_and(|f| f.1);
        let mut t = match from {
            Some((i, _)) => x.whole(old[i]).to_string(),
            None => "<table:table><table:table-column/><table:table-row><table:table-cell/></table:table-row></table:table>".to_string(),
        };
        let (a, v) = from.map_or((&empty.0, &empty.1), |(i, _)| (&base.sheets[i], &was[i]));
        if copy {
            t = own_objects(&mut p, &t)?;
            // Its sparklines draw its own cells.
            t = follow_in(&t, &[(a.name.clone(), Some(s.name.clone()))], "calcext:sparkline")?;
        }
        let ch = changes(a, s, v, &values[j]);
        t = body(&t, a, s, v, &values[j], &ch, (&forms, j), &mut looks)?;
        t = draw(&mut p, &t, a, s, copy, || from.map_or(Geo { cols: Lines::new(ods_chart::COL), rows: Lines::new(ods_chart::ROW) }, |(i, _)| Geo::of(&x, old[i], &floats::sizes(&x))))?;
        if a.name != s.name || from.is_none() {
            let e = tag_end(&t);
            t = format!("{}{}", set_attr(&t[..e], "table:name", Some(&s.name)), &t[e..]);
        }
        if a.freeze != s.freeze || copy {
            settings = Some(freeze(settings.as_deref(), &s.name, s.freeze, from.map(|(i, _)| base.sheets[i].name.as_str()).filter(|_| copy))?);
        }
        out.push((from.filter(|f| !f.1).map(|f| f.0), t));
    }
    let mut e = Edits::default();
    if out.len() == old.len() && out.iter().enumerate().all(|(j, o)| o.0 == Some(j)) {
        for (o, t) in old.iter().zip(&out) {
            if x.whole(*o) != t.1 {
                let r = x.range(*o);
                e.put(r.0, r.1, t.1.clone());
            }
        }
    } else {
        for (n, o) in old.iter().enumerate() {
            let r = x.range(*o);
            e.put(r.0, r.1, if n == 0 { out.iter().map(|o| o.1.as_str()).collect::<String>() } else { String::new() });
        }
        for i in &gone {
            for h in hrefs(x.whole(old[*i])) {
                drop_object(&mut p, &h)?;
            }
        }
    }
    looks.finish(&x, book, &mut e)?;
    let mut new = e.apply(&src).ok_or(Why("overlapping changes"))?;
    if !renamed.is_empty() {
        new = follow(&new, &renamed)?;
        let list: Vec<String> = p.keys().filter(|n| n.starts_with("Object ") && n.ends_with("/content.xml")).cloned().collect();
        for n in list {
            let s = follow(&text(&p, &n)?, &renamed)?;
            p.insert(n, s.into_bytes());
        }
        settings = settings.map(|s| entries(&s, &renamed)).transpose()?;
    }
    new = filters(&new, base, now)?;
    if base.active != now.active || !renamed.is_empty() || out.len() != old.len() {
        settings = settings.map(|s| shown(&s, &now.sheets[now.active.min(now.sheets.len() - 1)].name)).transpose()?;
    }
    if new != src {
        p.insert(CONTENT.into(), declare(&new).ok_or(Why("not well-formed"))?.into_bytes());
    }
    if let Some(s) = settings {
        if !p.contains_key(SETTINGS) {
            listed(&mut p, SETTINGS, "text/xml")?;
        }
        p.insert(SETTINGS.into(), s.into_bytes());
    }
    Ok(p)
}

pub fn listed(p: &mut Parts, name: &str, mime: &str) -> Done<()> {
    let m = text(p, MANIFEST)?;
    let at = m.rfind("</").ok_or(Why("no manifest"))?;
    let m = format!("{}<manifest:file-entry manifest:full-path=\"{}\" manifest:media-type=\"{mime}\"/>{}", &m[..at], escape(name), &m[at..]);
    p.insert(MANIFEST.into(), m.into_bytes());
    Ok(())
}

// ---------- Rows, columns, cells ----------

fn body(src: &str, a: &Sheet, b: &Sheet, was: &BTreeMap<String, Value>, values: &BTreeMap<String, Value>, ch: &Changes, forms: (&engine::Forms, usize), looks: &mut Looks) -> Done<String> {
    let mut todo: BTreeMap<u32, Row> = BTreeMap::new();
    for c in ch.all() {
        todo.entry(c.0).or_default().cells.insert(c.1);
    }
    for k in a.row_heights.keys().chain(b.row_heights.keys()) {
        if a.row_heights.get(k) != b.row_heights.get(k) {
            todo.entry(k.parse().unwrap_or(0)).or_default().height = Some(b.row_heights.get(k).copied());
        }
    }
    if a.filter != b.filter || a.hidden_rows != b.hidden_rows {
        let (x, y) = (unseen_rows(a, was), unseen_rows(b, values));
        let filtered = hidden_rows(b, values);
        for r in x.symmetric_difference(&y) {
            todo.entry(*r).or_default().hidden = Some(y.contains(r).then(|| if filtered.contains(r) { "filter" } else { "collapse" }));
        }
    }
    todo.remove(&0);
    if todo.is_empty() && a.col_widths == b.col_widths && a.hidden_cols == b.hidden_cols {
        return Ok(src.to_string());
    }
    let x = xml(src)?;
    if x.inside(0).any(|e| x.name(e) == "table:table") {
        return Err(Why("a table in a table"));
    }
    let mut e = Edits::default();
    let cols: Vec<usize> = x.inside(0).filter(|e| x.name(*e) == "table:table-column").collect();
    let mut given: Vec<(u32, Option<String>)> = Vec::new();
    for c in &cols {
        given.push((many(&x, *c, COLS), x.attr(*c, "table:default-cell-style-name").map(|v| v.into_owned())));
    }
    columns(&x, &cols, a, b, looks, &mut e)?;
    let rows: Vec<usize> = x.inside(0).filter(|e| x.name(*e) == "table:table-row").collect();
    let mut row = 1u32;
    let filled = lite_calc_core::eval::filled(&b.cells, Some(&b.arrays.0));
    let ctx = Ctx { b, values, ch, given: &given, forms, filled: &filled };
    for r in &rows {
        let n = many(&x, *r, ROWS);
        let mine: Vec<u32> = todo.range(row..row.saturating_add(n)).map(|t| *t.0).collect();
        if !mine.is_empty() {
            let el = x.whole(*r);
            let (mut s, mut at) = (String::new(), row);
            for k in mine {
                s.push_str(&times(el, ROWS, k - at));
                s.push_str(&ctx.row(&times(el, ROWS, 1), k, &todo.remove(&k).unwrap_or_default(), looks)?);
                at = k + 1;
            }
            s.push_str(&times(el, ROWS, row + n - at));
            let g = x.range(*r);
            e.put(g.0, g.1, s);
        }
        row = row.saturating_add(n);
    }
    if !todo.is_empty() {
        // Past the last row, outside the groups it is in.
        let at = match rows.last().or(cols.last()) {
            Some(l) => {
                let mut l = *l;
                while x.els[l].parent != 0 && x.els[l].parent != NONE {
                    l = x.els[l].parent;
                }
                x.range(l).1
            }
            None => x.els[0].close.0,
        };
        let mut s = String::new();
        for (k, t) in &todo {
            s.push_str(&times("<table:table-row><table:table-cell/></table:table-row>", ROWS, k - row));
            s.push_str(&ctx.row("<table:table-row/>", *k, t, looks)?);
            row = k + 1;
        }
        e.insert(at, s);
    }
    e.apply(src).ok_or(Why("overlapping changes"))
}

fn columns(x: &Xml, cols: &[usize], a: &Sheet, b: &Sheet, looks: &mut Looks, e: &mut Edits) -> Done<()> {
    // A width, and whether it is hidden: what of them changes.
    type Col = (Option<u32>, Option<bool>);
    let mut want: BTreeMap<u32, Col> = BTreeMap::new();
    for c in a.hidden_cols.symmetric_difference(&b.hidden_cols) {
        want.entry(*c).or_default().1 = Some(b.hidden_cols.contains(c));
    }
    for k in a.col_widths.keys().chain(b.col_widths.keys()) {
        if a.col_widths.get(k) != b.col_widths.get(k) {
            want.entry(k.parse().map_err(|_| Why("a column"))?).or_default().0 = Some(b.col_widths.get(k).copied().unwrap_or(110));
        }
    }
    let mut set = |el: &str, (w, hidden): Col| {
        let el = &hidden.map_or(el.to_string(), |on| set_attr(el, "table:visibility", on.then_some("collapse")));
        let Some(w) = w else { return el.clone() };
        let old = attrs(el).find(|a| a.0 == "table:style-name").map(|a| unescape(a.1).into_owned());
        let s = looks.like("table-column", old.as_deref(), "style:table-column-properties", &[("style:column-width", Some(ods_io::px_to_in(w)))]);
        set_attr(el, "table:style-name", Some(&s))
    };
    let mut col = 0u32;
    for c in cols {
        let n = many(x, *c, COLS);
        let mine: Vec<(u32, Col)> = want.range(col..col.saturating_add(n)).map(|(a, b)| (*a, *b)).collect();
        if !mine.is_empty() {
            let el = x.whole(*c);
            let (mut s, mut at) = (String::new(), col);
            for (k, w) in mine {
                s.push_str(&times(el, COLS, k - at));
                s.push_str(&set(&times(el, COLS, 1), w));
                want.remove(&k);
                at = k + 1;
            }
            s.push_str(&times(el, COLS, col + n - at));
            let g = x.range(*c);
            e.put(g.0, g.1, s);
        }
        col = col.saturating_add(n);
    }
    if want.is_empty() {
        return Ok(());
    }
    let mut s = String::new();
    for (k, w) in want {
        s.push_str(&times("<table:table-column/>", COLS, k - col));
        s.push_str(&set("<table:table-column/>", w));
        col = k + 1;
    }
    let at = match cols.last() {
        Some(l) => {
            let mut l = *l;
            while x.els[l].parent != 0 && x.els[l].parent != NONE {
                l = x.els[l].parent;
            }
            x.range(l).1
        }
        None => x.children(0).find(|c| x.name(*c).starts_with("table:table-") && x.name(*c) != "table:table-source").map_or(x.els[0].close.0, |c| x.range(c).0),
    };
    e.insert(at, s);
    Ok(())
}

struct Ctx<'c> {
    b: &'c Sheet,
    values: &'c BTreeMap<String, Value>,
    ch: &'c Changes,
    /// The columns' own cell styles: how many, which.
    given: &'c [(u32, Option<String>)],
    forms: (&'c engine::Forms<'c>, usize),
    /// The cells array formulas fill.
    filled: &'c HashMap<&'c str, (Pos, usize, usize)>,
}

/// What a cell's content is written in.
const VALUE: [&str; 9] = ["office:value-type", "office:value", "office:currency", "office:date-value", "office:time-value", "office:boolean-value", "office:string-value", "calcext:value-type", "table:formula"];

impl Ctx<'_> {
    /// Row `r`, whose element (for it alone) is `el`, with what changes in it.
    fn row(&self, el: &str, r: u32, t: &Row, looks: &mut Looks) -> Done<String> {
        let x = xml(el)?;
        let mut e = Edits::default();
        let mut tag = x.tag(0).to_string();
        if let Some(h) = t.height {
            let old = x.attr(0, "table:style-name");
            let new = match h {
                Some(h) => vec![("style:row-height", Some(ods_io::px_to_in(h))), ("style:use-optimal-row-height", Some("false".to_string()))],
                None => vec![("style:use-optimal-row-height", Some("true".to_string()))],
            };
            tag = set_attr(&tag, "table:style-name", Some(&looks.like("table-row", old.as_deref(), "style:table-row-properties", &new)));
        }
        if let Some(how) = t.hidden {
            tag = set_attr(&tag, "table:visibility", how);
        }
        let own = x.attr(0, "table:default-cell-style-name").map(|v| v.into_owned());
        let cells: Vec<usize> = x.children(0).filter(|c| matches!(x.name(*c), "table:table-cell" | "table:covered-table-cell")).collect();
        let mut left = t.cells.clone();
        let mut col = 0u32;
        for c in &cells {
            let n = many(&x, *c, COLS);
            let mine: Vec<u32> = left.range(col..col.saturating_add(n)).copied().collect();
            if !mine.is_empty() {
                let el = x.whole(*c);
                let (mut s, mut at) = (String::new(), col);
                for k in mine {
                    s.push_str(&times(el, COLS, k - at));
                    s.push_str(&self.cell(&times(el, COLS, 1), (r, k), own.as_deref(), looks)?);
                    left.remove(&k);
                    at = k + 1;
                }
                s.push_str(&times(el, COLS, col + n - at));
                let g = x.range(*c);
                e.put(g.0, g.1, s);
            }
            col = col.saturating_add(n);
        }
        let mut more = String::new();
        for k in left {
            more.push_str(&times("<table:table-cell/>", COLS, k - col));
            more.push_str(&self.cell("<table:table-cell/>", (r, k), own.as_deref(), looks)?);
            col = k + 1;
        }
        if x.is_empty(0) {
            return Ok(filled(&tag, if more.is_empty() { "<table:table-cell/>" } else { &more }));
        }
        e.put(x.els[0].open.0, x.els[0].open.1, tag);
        if !more.is_empty() {
            e.insert(cells.last().map_or(x.els[0].close.0, |c| x.range(*c).1), more);
        }
        e.apply(el).ok_or(Why("overlapping changes"))
    }

    fn cell(&self, el: &str, at: Cell, row: Option<&str>, looks: &mut Looks) -> Done<String> {
        let x = xml(el)?;
        let key = super::name(at);
        let raw = self.b.cells.get(&key).map(String::as_str).unwrap_or("");
        let mut tag = x.tag(0).to_string();
        let changed = self.ch.content.contains(&at);
        // The style in force: its own, its row's, its column's.
        let style = x.attr(0, "table:style-name").map(|v| v.into_owned()).or_else(|| row.map(String::from)).or_else(|| {
            let mut c = 0;
            self.given.iter().find(|g| { c += g.0; at.1 < c }).and_then(|g| g.1.clone())
        });
        let mut want = self.b.look(&key).cloned().unwrap_or_default();
        if want.num.is_none() && changed {
            want.num = lite_calc_core::xlsx::implied_format(raw);
        }
        if self.ch.look.contains(&at) || changed && looks.differs(style.as_deref(), &want) {
            let s = looks.of(style.as_deref(), &want);
            tag = set_attr(&tag, "table:style-name", Some(&s));
        }
        if !changed && !self.ch.value.contains(&at) {
            return Ok(format!("{tag}{}", &el[x.els[0].open.1..]));
        }
        let formula = x.attr(0, "table:formula").map(|f| f.into_owned());
        for k in VALUE {
            tag = set_attr(&tag, k, None);
        }
        let (raw, array) = lite_calc_core::xlsx::written(self.b, self.forms.0, self.forms.1, &key, raw, self.values, self.filled);
        let made = ods_io::cell_xml(&raw, self.values.get(&key), None, want.num.as_ref());
        let m = xml(&made)?;
        for (k, v, _) in attrs(m.tag(0)) {
            tag = set_attr(&tag, k, Some(&unescape(v)));
        }
        if changed {
            for (k, n) in [("table:number-matrix-columns-spanned", array.map(|a| a.1)), ("table:number-matrix-rows-spanned", array.map(|a| a.0))] {
                tag = set_attr(&tag, k, n.map(|n| n.to_string()).as_deref());
            }
        } else if let Some(f) = formula {
            tag = set_attr(&tag, "table:formula", Some(&f));
        }
        let kept: String = x.children(0).filter(|c| !matches!(x.name(*c), "text:p" | "text:h" | "text:list")).map(|c| x.whole(c)).collect();
        let lettered = self.b.letters(&key).map(|l| {
            let own = looks.font.clone();
            lite_calc_core::rich::ods(&l, &lite_calc_core::setup::Letters::of(&want), &own, &mut |css| looks.put(format!("<style:style style:name=\"{{}}\" style:family=\"text\"><style:text-properties{css}/></style:style>")))
        });
        let text = lettered.as_deref().unwrap_or(m.text(m.inner(0)));
        let link = engine::parse_ref(&key).and_then(|p| self.b.extras.link(p)).filter(|_| !text.is_empty());
        Ok(filled(&tag, &format!("{kept}{}", link.map_or(text.to_string(), |l| ods_io::linked(text, l)))))
    }
}

// ---------- Styles ----------

struct Looks {
    have: HashMap<String, CellFormat>,
    /// The font of cells that name none.
    font: (String, f32),
    /// The automatic styles of the file: family and name, as text.
    auto: HashMap<(String, String), String>,
    made: Vec<(String, String)>,
    n: usize,
    stem: String,
}

impl Looks {
    fn new(x: &Xml, src: &str, styles: Option<&str>) -> Looks {
        let list = kid(x, 0, "office:automatic-styles");
        let auto = list.map(|l| x.children(l).filter(|c| x.name(*c) == "style:style").filter_map(|c| Some(((x.attr(c, "style:family")?.into_owned(), x.attr(c, "style:name")?.into_owned()), x.whole(c).to_string()))).collect()).unwrap_or_default();
        let (have, font) = ods_io::looks(src, styles);
        let stem = (0..).map(|n| format!("Lite{n}_")).find(|s| !src.contains(&format!("\"{s}"))).unwrap_or_default();
        Looks { have, font, auto, made: Vec::new(), n: 0, stem }
    }

    /// Keeps a style (or number format) whose text is `body` with `{}` for its name.
    fn put(&mut self, body: String) -> String {
        if let Some(m) = self.made.iter().find(|m| m.1 == body) {
            return m.0.clone();
        }
        self.n += 1;
        let name = format!("{}{}", self.stem, self.n);
        self.made.push((name.clone(), body));
        name
    }

    /// A style of `family` like the one called `old` with attributes of one element changed.
    fn like(&mut self, family: &str, old: Option<&str>, element: &str, new: &[(&str, Option<String>)]) -> String {
        let s = match old.and_then(|o| self.auto.get(&(family.to_string(), o.to_string()))) {
            Some(s) => s.clone(),
            None => format!("<style:style style:name=\"\" style:family=\"{family}\"{}></style:style>", old.map_or(String::new(), |o| format!(" style:parent-style-name=\"{}\"", escape(o)))),
        };
        let s = part(&s, element, new).unwrap_or(s);
        self.named(&s)
    }

    fn named(&mut self, s: &str) -> String {
        let e = tag_end(s);
        let body = format!("{}{}", set_attr(&s[..e], "style:name", Some("{}")), &s[e..]);
        self.put(body)
    }

    /// Whether a style (or none) looks another way.
    fn differs(&self, old: Option<&str>, want: &CellFormat) -> bool {
        self.have.get(old.unwrap_or("Default")).map_or(!want.is_empty(), |h| h != want)
    }

    /// A cell style like `old` that looks like `want`; what this app does not know of it stays.
    fn of(&mut self, old: Option<&str>, want: &CellFormat) -> String {
        let have = self.have.get(old.unwrap_or("Default")).cloned().unwrap_or_default();
        if have == *want {
            return old.unwrap_or("Default").to_string();
        }
        let mut s = match old.and_then(|o| self.auto.get(&("table-cell".to_string(), o.to_string()))) {
            Some(s) => s.clone(),
            None => format!("<style:style style:name=\"\" style:family=\"table-cell\" style:parent-style-name=\"{}\"></style:style>", escape(old.unwrap_or("Default"))),
        };
        let mut set = |element: &str, list: Vec<(&str, Option<String>)>| {
            if !list.is_empty() {
                if let Some(n) = part(&s, element, &list) {
                    s = n;
                }
            }
        };
        let t = |v: &str| Some(v.to_string());
        let mut cell = Vec::new();
        if have.fill != want.fill {
            cell.push(("fo:background-color", want.fill.clone().or(t("transparent"))));
        }
        if have.border != want.border {
            let (h, w) = (have.border.clone().unwrap_or_default(), want.border.clone().unwrap_or_default());
            for (k, was, now) in [("fo:border-top", h.top, w.top), ("fo:border-bottom", h.bottom, w.bottom), ("fo:border-left", h.left, w.left), ("fo:border-right", h.right, w.right)] {
                if was != now {
                    cell.push((k, Some(now.map_or("none".to_string(), |s| ods_io::border_css(&s)))));
                }
            }
        }
        if have.turn != want.turn {
            cell.extend(ods_io::turn_css(want.turn).map(|(k, v)| (k, Some(v))));
        }
        if have.wrap != want.wrap {
            cell.push(("fo:wrap-option", t(if want.wrap { "wrap" } else { "no-wrap" })));
        }
        if have.valign != want.valign {
            cell.push(("style:vertical-align", want.valign.clone().or(t("automatic"))));
        }
        if (have.unlocked, have.formula_hidden) != (want.unlocked, want.formula_hidden) {
            cell.push(("style:cell-protect", t(ods_io::cell_protect(want).unwrap_or("protected"))));
        }
        let sided = |f: &CellFormat| f.align.is_some() || f.indent > 0;
        if sided(&have) != sided(want) {
            cell.push(("style:text-align-source", t(if sided(want) { "fix" } else { "value-type" })));
        }
        set("style:table-cell-properties", cell);
        let mut para = Vec::new();
        if have.align != want.align || sided(&have) != sided(want) {
            para.push(("fo:text-align", want.align.as_deref().or(sided(want).then_some("left")).map(|a| match a { "left" => "start", "right" => "end", a => a }.to_string())));
        }
        if have.indent != want.indent {
            para.push(("fo:margin-left", Some(format!("{}pt", u32::from(want.indent) * ods_io::INDENT_PT))));
        }
        set("style:paragraph-properties", para);
        let mut text = Vec::new();
        if have.b != want.b {
            let v = if want.b { "bold" } else { "normal" };
            text.extend([("fo:font-weight", t(v)), ("style:font-weight-asian", t(v)), ("style:font-weight-complex", t(v))]);
        }
        if have.i != want.i {
            let v = if want.i { "italic" } else { "normal" };
            text.extend([("fo:font-style", t(v)), ("style:font-style-asian", t(v)), ("style:font-style-complex", t(v))]);
        }
        if have.u != want.u {
            text.extend([("style:text-underline-style", t(if want.u { "solid" } else { "none" })), ("style:text-underline-width", want.u.then(|| "auto".to_string())), ("style:text-underline-color", want.u.then(|| "font-color".to_string()))]);
        }
        if have.s != want.s {
            text.push(("style:text-line-through-style", t(if want.s { "solid" } else { "none" })));
        }
        if have.color != want.color {
            // The color, and no longer the theme's.
            text.push(("fo:color", want.color.clone().or(t("#000000"))));
        }
        if have.size != want.size {
            let v = format!("{}pt", want.size.unwrap_or(self.font.1));
            text.extend(["fo:font-size", "style:font-size-asian", "style:font-size-complex"].map(|k| (k, t(&v))));
        }
        if have.font != want.font {
            // By its name, not by one the file would have to declare.
            let name = Some(want.font.as_deref().unwrap_or(&self.font.0)).filter(|n| !n.is_empty()).map(|n| format!("'{n}'"));
            text.extend(["style:font-name", "style:font-name-asian", "style:font-name-complex"].map(|k| (k, None)));
            text.extend(["fo:font-family", "style:font-family-asian", "style:font-family-complex"].map(|k| (k, name.clone())));
        }
        set("style:text-properties", text);
        if have.num != want.num {
            // Without a word the style it stands on would say.
            let d = self.put(want.num.as_ref().filter(|n| n.kind != "general").map_or("<number:number-style style:name=\"{}\"><number:number number:min-integer-digits=\"1\"/></number:number-style>".into(), |n| OdsStyles::data_xml("{}", n)));
            let e = tag_end(&s);
            s = format!("{}{}", set_attr(&s[..e], "style:data-style-name", Some(&d)), &s[e..]);
        }
        let name = self.named(&s);
        self.have.insert(name.clone(), want.clone());
        name
    }

    fn finish(self, x: &Xml, book: usize, e: &mut Edits) -> Done<()> {
        if self.made.is_empty() {
            return Ok(());
        }
        let all: String = self.made.iter().map(|(n, b)| b.replace("\"{}\"", &format!("\"{n}\"")).replace("\"{}P", &format!("\"{n}P"))).collect();
        match kid(x, 0, "office:automatic-styles") {
            Some(l) if x.is_empty(l) => {
                let r = x.range(l);
                e.put(r.0, r.1, filled(x.tag(l), &all));
            }
            Some(l) => e.insert(x.els[l].close.0, all),
            None => e.insert(x.range(x.els[book].parent).0, format!("<office:automatic-styles>{all}</office:automatic-styles>")),
        }
        Ok(())
    }
}

/// A style with attributes of its `element` changed; the element is made when missing.
fn part(s: &str, element: &str, new: &[(&str, Option<String>)]) -> Option<String> {
    const ORDER: [&str; 5] = ["style:table-column-properties", "style:table-row-properties", "style:table-cell-properties", "style:paragraph-properties", "style:text-properties"];
    let x = Xml::parse(s)?;
    let own = kid(&x, 0, element);
    let mut tag = own.map_or(format!("<{element}/>"), |o| x.tag(o).to_string());
    // One value for all sides gives way to the sides.
    if new.iter().any(|n| n.0.starts_with("fo:border-")) {
        let all = attrs(&tag).find(|a| a.0 == "fo:border").map(|a| a.1.to_string());
        if let Some(v) = all {
            tag = set_attr(&tag, "fo:border", None);
            for k in ["fo:border-top", "fo:border-bottom", "fo:border-left", "fo:border-right"] {
                if !attrs(&tag).any(|a| a.0 == k) {
                    tag = set_attr(&tag, k, Some(&v));
                }
            }
        }
    }
    for (k, v) in new {
        tag = set_attr(&tag, k, v.as_deref());
    }
    let mut e = Edits::default();
    match own {
        Some(o) => e.put(x.els[o].open.0, x.els[o].open.1, tag),
        None if x.is_empty(0) => return Some(filled(x.tag(0), &tag)),
        None => {
            let rank = |n: &str| ORDER.iter().position(|o| *o == n);
            let at = x.children(0).find(|c| rank(x.name(*c)) > rank(element) || !ORDER.contains(&x.name(*c))).map_or(x.els[0].close.0, |c| x.range(c).0);
            e.insert(at, tag);
        }
    }
    e.apply(s)
}

// ---------- Names of sheets ----------

/// Addresses and formulas in what this app does not write itself follow renamed sheets.
fn follow(src: &str, renamed: &[(String, Option<String>)]) -> Done<String> {
    follow_in(src, renamed, "")
}

/// The same in the elements with this name; all without one.
fn follow_in(src: &str, renamed: &[(String, Option<String>)], only: &str) -> Done<String> {
    let x = xml(src)?;
    let mut e = Edits::default();
    for c in (0..x.els.len()).filter(|c| only.is_empty() || x.name(*c) == only) {
        let mut tag = x.tag(c).to_string();
        for (k, v, _) in attrs(x.tag(c)) {
            let l = k.rsplit(':').next().unwrap_or(k);
            let holds = l.ends_with("address") || l.ends_with("addresses") || l.ends_with("ranges") || l == "data-range" || matches!(l, "formula" | "condition" | "expression" | "notify-on-update-of-ranges") || l == "href" && v.starts_with('#') || l == "value" && x.name(c).starts_with("calcext:");
            if !holds || !v.contains('.') {
                continue;
            }
            let was = unescape(v).into_owned();
            let mut n = was.clone();
            for (a, b) in renamed {
                n = rename(&n, a, b.as_deref());
            }
            if n != was {
                tag = set_attr(&tag, k, Some(&n));
            }
        }
        if tag != x.tag(c) {
            e.put(x.els[c].open.0, x.els[c].open.1, tag);
        }
    }
    e.apply(src).ok_or(Why("overlapping changes"))
}

/// `Old.A1`, `$Old.$A$1`, `$'It''s'.A1` with another sheet; one that is gone is `#REF!`.
fn rename(s: &str, old: &str, new: Option<&str>) -> String {
    let quoted = format!("'{}'", old.replace('\'', "''"));
    let to = new.map_or("#REF!".to_string(), engine::quote_sheet);
    let b: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    let mut text = false;
    while i < b.len() {
        if b[i] == '"' {
            text = !text;
        }
        let start = !text && (i == 0 || !(b[i - 1].is_alphanumeric() || matches!(b[i - 1], '_' | '.' | '\'')) && !(out.ends_with('#') || out.ends_with("#$")));
        if start {
            let rest: String = b[i..].iter().take(quoted.chars().count().max(old.chars().count()) + 1).collect();
            let hit = [quoted.as_str(), old].into_iter().find(|n| rest.to_lowercase().starts_with(&format!("{}.", n.to_lowercase())));
            if let Some(n) = hit {
                if new.is_none() && out.ends_with('$') {
                    out.pop();
                }
                out.push_str(&to);
                i += n.chars().count();
                continue;
            }
        }
        // Inside another sheet's quoted name.
        if !text && b[i] == '\'' {
            out.push(b[i]);
            i += 1;
            while i < b.len() {
                out.push(b[i]);
                i += 1;
                if b[i - 1] == '\'' {
                    // Two of them are one in the name.
                    if b.get(i) != Some(&'\'') {
                        break;
                    }
                    out.push(b[i]);
                    i += 1;
                }
            }
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

// ---------- Settings ----------

fn item(name: &str, kind: &str, v: &str) -> String {
    format!("<config:config-item config:name=\"{name}\" config:type=\"{kind}\">{}</config:config-item>", escape(v))
}

fn blank(tables: &str) -> String {
    format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<office:document-settings xmlns:office=\"urn:oasis:names:tc:opendocument:xmlns:office:1.0\" xmlns:config=\"urn:oasis:names:tc:opendocument:xmlns:config:1.0\" office:version=\"1.2\"><office:settings><config:config-item-set config:name=\"ooo:view-settings\"><config:config-item-map-indexed config:name=\"Views\"><config:config-item-map-entry>{}<config:config-item-map-named config:name=\"Tables\">{tables}</config:config-item-map-named></config:config-item-map-entry></config:config-item-map-indexed></config:config-item-set></office:settings></office:document-settings>", item("ViewId", "string", "view1"))
}

fn has_name(x: &Xml, e: usize, element: &str, name: &str) -> bool {
    x.name(e) == element && x.attr(e, "config:name").as_deref() == Some(name)
}

/// The frozen panes of a sheet; `like`: the sheet it is a copy of.
fn freeze(src: Option<&str>, name: &str, f: Freeze, like: Option<&str>) -> Done<String> {
    let src = src.map_or_else(|| blank(""), String::from);
    let x = xml(&src)?;
    let list = (0..x.els.len()).find(|e| has_name(&x, *e, "config:config-item-map-named", "Tables"));
    let entry = |n: &str| list.and_then(|l| x.children(l).find(|c| has_name(&x, *c, "config:config-item-map-entry", n)));
    let own = entry(name);
    let from = own.or_else(|| like.and_then(entry));
    let mut new = vec![
        ("HorizontalSplitMode", "short", u32::from(f.cols > 0) * 2),
        ("VerticalSplitMode", "short", u32::from(f.rows > 0) * 2),
        ("HorizontalSplitPosition", "int", f.cols),
        ("VerticalSplitPosition", "int", f.rows),
        ("ActiveSplitRange", "short", match (f.rows > 0, f.cols > 0) { (true, true) => 3, (false, true) => 3, _ => 2 }),
        ("PositionLeft", "int", 0),
        ("PositionRight", "int", f.cols),
        ("PositionTop", "int", 0),
        ("PositionBottom", "int", f.rows),
    ];
    let mut inner = String::new();
    if let Some(o) = from {
        for c in x.children(o) {
            let n = x.attr(c, "config:name").unwrap_or_default();
            match new.iter().position(|w| w.0 == n) {
                Some(i) => {
                    let w = new.remove(i);
                    inner.push_str(&item(w.0, w.1, &w.2.to_string()));
                }
                None => inner.push_str(x.whole(c)),
            }
        }
    }
    inner.extend(new.iter().map(|w| item(w.0, w.1, &w.2.to_string())));
    let made = format!("<config:config-item-map-entry config:name=\"{}\">{inner}</config:config-item-map-entry>", escape(name));
    let mut e = Edits::default();
    match (own, list) {
        (Some(o), _) => {
            let r = x.range(o);
            e.put(r.0, r.1, made);
        }
        (None, Some(l)) if x.is_empty(l) => {
            let r = x.range(l);
            e.put(r.0, r.1, filled(x.tag(l), &made));
        }
        (None, Some(l)) => e.insert(x.els[l].close.0, made),
        (None, None) => {
            // Settings of a file that says nothing of its views.
            let whole = blank(&made);
            let b = xml(&whole)?;
            let set = (0..b.els.len()).find(|e| b.name(*e) == "config:config-item-set").map(|s| b.whole(s).to_string()).unwrap_or_default();
            let at = (0..x.els.len()).find(|e| x.name(*e) == "office:settings").ok_or(Why("no settings"))?;
            if x.is_empty(at) {
                let r = x.range(at);
                e.put(r.0, r.1, filled(x.tag(at), &set));
            } else {
                e.insert(x.els[at].close.0, set);
            }
        }
    }
    e.apply(&src).ok_or(Why("overlapping changes"))
}

/// The entries of renamed sheets, and without those that are gone.
fn entries(src: &str, renamed: &[(String, Option<String>)]) -> Done<String> {
    let x = xml(src)?;
    let mut e = Edits::default();
    let list = (0..x.els.len()).find(|e| has_name(&x, *e, "config:config-item-map-named", "Tables"));
    for c in list.into_iter().flat_map(|l| x.children(l)) {
        let Some(r) = x.attr(c, "config:name").and_then(|n| renamed.iter().find(|r| r.0 == n)) else { continue };
        match &r.1 {
            Some(n) => e.put(x.els[c].open.0, x.els[c].open.1, set_attr(x.tag(c), "config:name", Some(n))),
            None => {
                let r = x.range(c);
                e.put(r.0, r.1, "");
            }
        }
    }
    e.apply(src).ok_or(Why("overlapping changes"))
}

fn shown(src: &str, name: &str) -> Done<String> {
    let x = xml(src)?;
    let mut e = Edits::default();
    if let Some(c) = (0..x.els.len()).find(|e| has_name(&x, *e, "config:config-item", "ActiveTable")) {
        let r = x.range(c);
        e.put(r.0, r.1, item("ActiveTable", "string", name));
    } else if let Some(l) = (0..x.els.len()).find(|e| has_name(&x, *e, "config:config-item-map-named", "Tables")) {
        e.insert(x.range(l).1, item("ActiveTable", "string", name));
    }
    e.apply(src).ok_or(Why("overlapping changes"))
}

// ---------- Filters ----------

fn filters(src: &str, base: &Workbook, now: &Workbook) -> Done<String> {
    let mut out = src.to_string();
    for s in &now.sheets {
        let from = source(base, s);
        let was = from.and_then(|f| base.sheets[f.0].filter.as_ref());
        let copy = from.is_some_and(|f| f.1);
        if was == s.filter.as_ref() && (!copy || was.is_none()) {
            continue;
        }
        let x = xml(&out)?;
        let book = (0..x.els.len()).find(|e| x.name(*e) == "office:spreadsheet").ok_or(Why("no spreadsheet"))?;
        let list = kid(&x, book, "table:database-ranges");
        let of = |name: &str| list.and_then(|l| {
            x.children(l).find(|c| {
                let Some(a) = x.attr(*c, "table:target-range-address") else { return false };
                x.attr(*c, "table:display-filter-buttons").as_deref() == Some("true") && a.trim_start_matches('$').to_lowercase().starts_with(&format!("{}.", engine::quote_sheet(name).to_lowercase()))
            })
        });
        let own = of(&s.name);
        // A copy of a sheet filters as that does, by whatever.
        let like = from.filter(|_| copy && was == s.filter.as_ref()).and_then(|f| {
            let old = &base.sheets[f.0];
            of(now.sheets.iter().find(|n| n.origin.id == old.origin.id).map_or(&old.name, |n| &n.name))
        });
        let mut e = Edits::default();
        let range = s.filter.as_ref().and_then(|f| Some((f, engine::parse_range(&f.range, s.rows)?)));
        match (own, range) {
            (Some(o), None) => {
                if x.attr(o, "table:name").is_some_and(|n| n.starts_with("__Anonymous_Sheet_DB__")) {
                    let r = x.range(o);
                    e.put(r.0, r.1, "");
                } else {
                    e.put(x.els[o].open.0, x.els[o].open.1, set_attr(x.tag(o), "table:display-filter-buttons", None));
                    if let Some(f) = kid(&x, o, "table:filter") {
                        let r = x.range(f);
                        e.put(r.0, r.1, "");
                    }
                }
            }
            (own, Some((f, (a, b)))) => {
                let q = engine::quote_sheet(&s.name);
                let to = format!("{q}.{}:{q}.{}", engine::ref_name(a), engine::ref_name(b));
                let body = like.map_or_else(|| conditions(f, a.col, b.col), |l| kid(&x, l, "table:filter").map_or(String::new(), |f| x.whole(f).to_string()));
                match own {
                    Some(o) => {
                        let rest: String = x.children(o).filter(|c| x.name(*c) != "table:filter").map(|c| x.whole(c)).collect();
                        let r = x.range(o);
                        e.put(r.0, r.1, filled(&set_attr(x.tag(o), "table:target-range-address", Some(&to)), &format!("{body}{rest}")));
                    }
                    None => {
                        let n = (0..).find(|n| !out.contains(&format!("\"__Anonymous_Sheet_DB__{n}\""))).unwrap_or(0);
                        let new = filled(&format!("<table:database-range table:name=\"__Anonymous_Sheet_DB__{n}\" table:target-range-address=\"{}\" table:display-filter-buttons=\"true\">", escape(&to)), &body);
                        match list {
                            Some(l) if x.is_empty(l) => {
                                let r = x.range(l);
                                e.put(r.0, r.1, filled(x.tag(l), &new));
                            }
                            Some(l) => e.insert(x.els[l].close.0, new),
                            None => {
                                // After the sheets and the names, before pivot tables.
                                let at = x.children(book).find(|c| matches!(x.name(*c), "table:data-pilot-tables" | "table:consolidation" | "table:dde-links")).map_or(x.els[book].close.0, |c| x.range(c).0);
                                e.insert(at, format!("<table:database-ranges>{new}</table:database-ranges>"));
                            }
                        }
                    }
                }
            }
            (None, None) => continue,
        }
        out = e.apply(&out).ok_or(Why("overlapping changes"))?;
    }
    Ok(out)
}

fn conditions(f: &Filter, lo: u32, hi: u32) -> String {
    let mut s = String::new();
    for (letter, c) in &f.columns {
        let Some(n) = engine::parse_col(letter).filter(|n| (lo..=hi).contains(n)).map(|n| n - lo) else { continue };
        if let Some(v) = &c.values {
            let items: String = v.iter().map(|v| format!("<table:filter-set-item table:value=\"{}\"/>", escape_attr(v))).collect();
            s.push_str(&filled(&format!("<table:filter-condition table:field-number=\"{n}\" table:value=\"{}\" table:operator=\"=\">", escape_attr(v.first().map_or("", String::as_str))), &items));
        } else if let Some(c) = &c.condition {
            let c = c.trim();
            let (op, v) = ["<=", ">=", "<>", "<", ">", "="].iter().find_map(|o| c.strip_prefix(o).map(|r| (*o, r.trim()))).unwrap_or(("=", c));
            let kind = if v.parse::<f64>().is_ok() { " table:data-type=\"number\"" } else { "" };
            s.push_str(&format!("<table:filter-condition table:field-number=\"{n}\" table:value=\"{}\" table:operator=\"{}\"{kind}/>", escape(v), escape(if op == "<>" { "!=" } else { op })));
        }
    }
    if s.is_empty() { s } else { format!("<table:filter><table:filter-and>{s}</table:filter-and></table:filter>") }
}

// ---------- Charts ----------

/// The objects a piece of XML shows (`Object 1`).
fn hrefs(s: &str) -> Vec<String> {
    let Some(x) = Xml::parse(s) else { return Vec::new() };
    (0..x.els.len()).filter(|e| matches!(x.name(*e), "draw:object" | "draw:object-ole")).filter_map(|e| x.attr(e, "xlink:href")).map(|h| h.trim_start_matches("./").trim_end_matches('/').to_string()).filter(|h| !h.contains("://") && !h.starts_with("..")).collect()
}

fn drop_object(p: &mut Parts, name: &str) -> Done<()> {
    let mine = |n: &str| n == name || n.starts_with(&format!("{name}/")) || n == format!("ObjectReplacements/{name}");
    let list: Vec<String> = p.keys().filter(|n| mine(n)).cloned().collect();
    for n in list {
        p.remove(&n);
    }
    let m = text(p, MANIFEST)?;
    let x = xml(&m)?;
    let mut e = Edits::default();
    for c in (0..x.els.len()).filter(|c| x.attr(*c, "manifest:full-path").is_some_and(|n| mine(n.trim_end_matches('/')) || mine(&n))) {
        let r = x.range(c);
        e.put(r.0, r.1, "");
    }
    let m = e.apply(&m).ok_or(Why("overlapping changes"))?;
    p.insert(MANIFEST.into(), m.into_bytes());
    Ok(())
}

fn free(p: &Parts) -> String {
    (1..).map(|n| format!("Object {n}")).find(|n| !p.keys().any(|k| k == n || k.starts_with(&format!("{n}/")))).unwrap_or_default()
}

/// A copied sheet gets objects of its own.
fn own_objects(p: &mut Parts, t: &str) -> Done<String> {
    let mut out = t.to_string();
    for h in hrefs(t) {
        let new = free(p);
        let list: Vec<String> = p.keys().filter(|n| **n == h || n.starts_with(&format!("{h}/")) || **n == format!("ObjectReplacements/{h}")).cloned().collect();
        if list.is_empty() {
            continue;
        }
        let m = text(p, MANIFEST)?;
        let x = xml(&m)?;
        let mut more = String::new();
        for c in 0..x.els.len() {
            let Some(n) = x.attr(c, "manifest:full-path").filter(|n| **n == h || n.starts_with(&format!("{h}/")) || **n == format!("ObjectReplacements/{h}")) else { continue };
            more.push_str(&set_attr(x.whole(c), "manifest:full-path", Some(&n.replacen(&h, &new, 1))));
        }
        let at = x.els[0].close.0;
        let m = format!("{}{more}{}", &m[..at], &m[at..]);
        p.insert(MANIFEST.into(), m.into_bytes());
        for n in list {
            let d = p[&n].clone();
            p.insert(n.replacen(&h, &new, 1), d);
        }
        for q in ["./", "./ObjectReplacements/", "", "ObjectReplacements/"] {
            out = out.replace(&format!("xlink:href=\"{q}{h}\""), &format!("xlink:href=\"{q}{new}\""));
        }
    }
    Ok(out)
}

pub fn inch(v: f32) -> String {
    format!("{:.4}in", v / 96.0)
}

fn draw(p: &mut Parts, t: &str, a: &Sheet, b: &Sheet, copy: bool, geo: impl FnOnce() -> Geo) -> Done<String> {
    let pairs = charts(&a.charts, &b.charts, copy);
    let plain = |c: &Chart| Chart { id: String::new(), ..c.clone() };
    let gone: Vec<usize> = (0..a.charts.len()).filter(|i| !pairs.values().any(|v| v == i)).collect();
    let moved: Vec<(usize, usize)> = pairs.iter().map(|(j, i)| (*i, *j)).filter(|(i, j)| plain(&a.charts[*i]) != plain(&b.charts[*j]) || copy).collect();
    let new: Vec<usize> = (0..b.charts.len()).filter(|j| !pairs.contains_key(j)).collect();
    if gone.is_empty() && moved.is_empty() && new.is_empty() {
        return Ok(t.to_string());
    }
    let x = xml(t)?;
    let frames = floats::frames(&x, 0);
    // By the sizes the file has, where none is set here.
    let geo = geo().now(b);
    let frame = |i: usize| a.charts[i].origin.at.checked_sub(1).and_then(|n| frames.get(n).copied()).ok_or(Why("a chart without a place"));
    let mut e = Edits::default();
    let mut shapes = String::new();
    let place = |c: &Chart| {
        let at = address(&c.anchor).unwrap_or((2, 4));
        geo.corner(Pos { row: at.0, col: at.1 })
    };
    for i in gone {
        let f = frame(i)?;
        let r = x.range(f);
        for h in hrefs(x.whole(f)) {
            drop_object(p, &h)?;
        }
        e.put(r.0, r.1, "");
    }
    for (i, j) in moved {
        let (old, new, f) = (&a.charts[i], &b.charts[j], frame(i)?);
        if let Some(h) = hrefs(x.whole(f)).first() {
            let n = format!("{h}/content.xml");
            let s = rechart(&text(p, &n)?, old, new, a, b)?;
            p.insert(n, s.into_bytes());
        }
        if (&old.anchor, old.width, old.height) == (&new.anchor, new.width, new.height) {
            continue;
        }
        let mut tag = x.tag(f).to_string();
        for k in ["table:end-cell-address", "table:end-x", "table:end-y"] {
            tag = set_attr(&tag, k, None);
        }
        tag = set_attr(&set_attr(&tag, "svg:width", Some(&inch(new.width as f32))), "svg:height", Some(&inch(new.height as f32)));
        if old.anchor == new.anchor {
            e.put(x.els[f].open.0, x.els[f].open.1, tag);
            continue;
        }
        // Placed over the sheet, not in a cell, from here on.
        let (l, u) = place(new);
        tag = set_attr(&set_attr(&tag, "svg:x", Some(&inch(l))), "svg:y", Some(&inch(u)));
        let r = x.range(f);
        let whole = format!("{tag}{}", &t[x.els[f].open.1..r.1]);
        if x.name(x.els[f].parent) == "table:shapes" {
            e.put(r.0, r.1, whole);
        } else {
            e.put(r.0, r.1, "");
            shapes.push_str(&whole);
        }
    }
    for j in new {
        let c = &b.charts[j];
        let block = engine::parse_range(&c.range, b.rows);
        if block.is_none() && c.drawn.series.is_empty() {
            return Err(Why("a chart of nothing"));
        }
        let o = free(p);
        p.insert(format!("{o}/content.xml"), ods_chart::chart_xml(&b.name, c, block, b.rows).into_bytes());
        listed(p, &format!("{o}/"), "application/vnd.oasis.opendocument.chart")?;
        listed(p, &format!("{o}/content.xml"), "text/xml")?;
        let (l, u) = place(c);
        shapes.push_str(&format!(
            "<draw:frame draw:name=\"{o}\" svg:x=\"{}\" svg:y=\"{}\" svg:width=\"{}\" svg:height=\"{}\"><draw:object draw:notify-on-update-of-ranges=\"{}\" xlink:href=\"./{o}\" xlink:type=\"simple\" xlink:show=\"embed\" xlink:actuate=\"onLoad\"/></draw:frame>",
            inch(l), inch(u), inch(c.width as f32), inch(c.height as f32), block.map_or(String::new(), |(lo, hi)| escape(&format!("{}:{}", ods_chart::address(c.on(&b.name), lo), engine::ref_name(hi))).into_owned())
        ));
    }
    if !shapes.is_empty() {
        match kid(&x, 0, "table:shapes") {
            Some(s) if x.is_empty(s) => {
                let r = x.range(s);
                e.put(r.0, r.1, filled(x.tag(s), &shapes));
            }
            Some(s) => e.insert(x.els[s].close.0, shapes),
            None => {
                // Before the columns, after what describes the sheet.
                let at = x.children(0).find(|c| !matches!(x.name(*c), "table:title" | "table:desc" | "table:table-source" | "office:dde-source" | "table:scenario" | "office:forms")).map_or(x.els[0].close.0, |c| x.range(c).0);
                e.insert(at, format!("<table:shapes>{shapes}</table:shapes>"));
            }
        }
    }
    e.apply(t).ok_or(Why("overlapping changes"))
}

fn rechart(src: &str, old: &Chart, new: &Chart, was: &Sheet, now: &Sheet) -> Done<String> {
    if (&old.title, &old.range, &old.source, &old.kind, old.header, old.labels) == (&new.title, &new.range, &new.source, &new.kind, new.header, new.labels) {
        // A copy of a sheet shows its own cells.
        return if was.name == now.name { Ok(src.to_string()) } else { follow(src, &[(was.name.clone(), Some(now.name.clone()))]) };
    }
    let cells = engine::parse_range(&new.range, now.rows);
    let made = ods_chart::chart_xml(&now.name, new, cells, now.rows);
    let (x, m) = (xml(src)?, xml(&made)?);
    let find = |x: &Xml, n: &str| (0..x.els.len()).find(|e| x.name(*e) == n);
    let mut e = Edits::default();
    let chart = find(&x, "chart:chart").ok_or(Why("not a chart"))?;
    if old.title != new.title {
        let title = kid(&x, chart, "chart:title");
        let p = title.and_then(|t| kid(&x, t, "text:p"));
        match (title, p) {
            (Some(t), _) if new.title.is_empty() => {
                let r = x.range(t);
                e.put(r.0, r.1, "");
            }
            (_, Some(p)) => {
                let r = x.range(p);
                e.put(r.0, r.1, filled(x.tag(p), &escape(&new.title)));
            }
            _ => e.insert(x.els[chart].open.1, format!("<chart:title><text:p>{}</text:p></chart:title>", escape(&new.title))),
        }
    }
    if (&old.range, &old.source, &old.kind, old.header, old.labels) != (&new.range, &new.source, &new.kind, new.header, new.labels) {
        let (Some(a), Some(b)) = (find(&x, "chart:plot-area"), find(&m, "chart:plot-area")) else { return Err(Why("not a chart")) };
        let series = |x: &Xml, p: usize| x.children(p).filter(|c| x.name(*c) == "chart:series").collect::<Vec<_>>();
        let (sa, sb) = (series(&x, a), series(&m, b));
        let copy = |e: &mut Edits, at: usize, from: usize, keys: &[&str]| {
            let mut tag = x.tag(at).to_string();
            for k in keys {
                if let Some(v) = m.attr(from, k) {
                    tag = set_attr(&tag, k, Some(&v));
                }
            }
            e.put(x.els[at].open.0, x.els[at].open.1, tag);
        };
        if cells.is_none() {
            // Its cells are gone: the numbers it keeps stay, drawn another way.
            let class = m.attr(b, "chart:class").or_else(|| find(&m, "chart:chart").and_then(|c| m.attr(c, "chart:class"))).unwrap_or_default().into_owned();
            for c in std::iter::once(chart).chain(sa) {
                e.put(x.els[c].open.0, x.els[c].open.1, set_attr(x.tag(c), "chart:class", Some(&class)));
            }
            let style = x.attr(a, "chart:style-name");
            let props = (0..x.els.len()).find(|s| x.name(*s) == "style:style" && x.attr(*s, "style:name") == style).and_then(|s| kid(&x, s, "style:chart-properties"));
            if let Some(c) = props {
                e.put(x.els[c].open.0, x.els[c].open.1, set_attr(x.tag(c), "chart:vertical", Some(if new.kind == "bar" { "true" } else { "false" })));
            }
        } else if (&old.kind, old.header, old.labels) == (&new.kind, new.header, new.labels) && sa.len() == sb.len() {
            copy(&mut e, a, b, &["table:cell-range-address"]);
            let domain = |x: &Xml, s: usize| x.children(s).find(|c| x.name(*c) == "chart:domain");
            for (s, t) in sa.iter().zip(&sb) {
                copy(&mut e, *s, *t, &["chart:values-cell-range-address", "chart:label-cell-address"]);
                if let (Some(s), Some(t)) = (domain(&x, *s), domain(&m, *t)) {
                    copy(&mut e, s, t, &["table:cell-range-address"]);
                }
            }
            let cat = |x: &Xml, p: usize| x.inside(p).find(|c| x.name(*c) == "chart:categories");
            if let (Some(s), Some(t)) = (cat(&x, a), cat(&m, b)) {
                copy(&mut e, s, t, &["table:cell-range-address"]);
            }
        } else {
            // Another drawing, with styles of its own; the title and the legend stay.
            let mut body = m.whole(b).to_string();
            let mut styles = String::new();
            if let Some(l) = kid(&m, 0, "office:automatic-styles") {
                for s in m.children(l) {
                    let n = m.attr(s, "style:name").unwrap_or_default();
                    styles.push_str(&m.whole(s).replacen(&format!("\"{n}\""), &format!("\"Lite{n}\""), 1));
                    body = body.replace(&format!("chart:style-name=\"{n}\""), &format!("chart:style-name=\"Lite{n}\""));
                }
            }
            let r = x.range(a);
            e.put(r.0, r.1, body);
            let class = m.attr(find(&m, "chart:chart").ok_or(Why("not a chart"))?, "chart:class").unwrap_or_default().into_owned();
            e.put(x.els[chart].open.0, x.els[chart].open.1, set_attr(x.tag(chart), "chart:class", Some(&class)));
            // The numbers it kept are other ones.
            if let Some(t) = kid(&x, chart, "table:table") {
                let r = x.range(t);
                e.put(r.0, r.1, "");
            }
            match kid(&x, 0, "office:automatic-styles") {
                Some(l) if x.is_empty(l) => {
                    let r = x.range(l);
                    e.put(r.0, r.1, filled(x.tag(l), &styles));
                }
                Some(l) => e.insert(x.els[l].close.0, styles),
                None => e.insert(kid(&x, 0, "office:body").map_or(x.els[0].close.0, |b| x.range(b).0), format!("<office:automatic-styles>{styles}</office:automatic-styles>")),
            }
        }
    }
    declare(&e.apply(src).ok_or(Why("overlapping changes"))?).ok_or(Why("not well-formed"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sheets_are_renamed_in_addresses() {
        for (s, want) in [
            ("$Old.$A$1:.B2", "$New.$A$1:.B2"),
            ("Old.A1 'Old x'.B1", "New.A1 'Old x'.B1"),
            ("of:=[$'It''s'.A1]+[$Old.B2]&\"Old.x\"", "of:=[$'It''s'.A1]+[$New.B2]&\"Old.x\""),
            ("Older.A1:MyOld.B2", "Older.A1:MyOld.B2"),
        ] {
            assert_eq!(rename(s, "Old", Some("New")), want);
        }
        assert_eq!(rename("$'It''s'.A1", "It's", Some("Its two")), "$'Its two'.A1");
        assert_eq!(rename("[$Old.A1]", "Old", None), "[#REF!.A1]");
    }
}
