//! An open spreadsheet: the workbook, its computed values, undo, and how it goes
//! back to its file: what changed is written into the file as it is ([`crate::splice`]).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::SystemTime;

use lite_calc_core::extras::sparks::{self, Spark};
use lite_calc_core::chart::along;
use lite_calc_core::engine::{self, parse_ref, ref_name, Pos, Value};
use lite_calc_core::eval::Area;
use lite_calc_core::locale::Locale;
use lite_calc_core::numfmt::Out;
use lite_calc_core::rules::{self, Bar, Verdict};
use lite_calc_core::setup::Letters;
use lite_calc_core::shared::Shared;
use lite_calc_core::workbook::{self, CellFormat, Chart, Filter, FormatPatch, Freeze, Workbook};
use lite_calc_core::{ods_chart, ods_io, store, xlsx};
use lite_impress::floats::Floats;
use lite_office::crypt::{self, Lock};
use lite_office::files;
use lite_office::keep::{self, Lost};
use lite_office::{repair, strict};
use lite_ui::grid::Block;
use lite_ui::text::Weight;

use crate::floats;

const UNDO_MAX: usize = 200;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    Ods,
    Xlsx,
    Csv,
}

impl Format {
    pub fn of(ext: &str) -> Option<Format> {
        Some(match ext {
            "ods" | "fods" => Format::Ods,
            "xlsx" | "xlsm" => Format::Xlsx,
            "csv" | "tsv" | "txt" => Format::Csv,
            _ => return None,
        })
    }
    pub fn ext(self) -> &'static str {
        match self {
            Format::Ods => "ods",
            Format::Xlsx => "xlsx",
            Format::Csv => "csv",
        }
    }
}

/// The key of a grid cell.
pub fn key(r: usize, c: usize) -> String {
    ref_name(Pos { row: r as u32 + 1, col: c as u32 })
}

/// What a sheet has besides its cells and their formats.
#[derive(Clone, PartialEq)]
struct Meta {
    name: String,
    col_widths: BTreeMap<String, u32>,
    row_heights: BTreeMap<String, u32>,
    rows: u32,
    cols: u32,
    freeze: Freeze,
    charts: Vec<Chart>,
    filter: Option<Filter>,
    hidden_rows: BTreeSet<u32>,
    hidden_cols: BTreeSet<u32>,
}

/// One thing a step puts back; applying it gives the thing to redo.
enum Part {
    Cell(usize, String, Option<String>),
    Look(usize, String, Option<Shared<CellFormat>>),
    /// What a formula that fills several cells fills.
    Area(usize, String, Option<Area>),
    Meta(usize, Box<Meta>),
    Book(Box<Workbook>),
}

struct Step {
    /// What it did and the color of that, where steps have names ([`Doc::named`]).
    name: (String, u32),
    parts: Vec<Part>,
    rev: u64,
    at: Block,
    sheet: usize,
}

/// A cell as it is painted.
pub struct Shown {
    pub text: String,
    /// The color its number format asks for.
    pub color: Option<String>,
    /// Where in the text its number format fills up the cell, and with what.
    pub fill: Option<(usize, char)>,
    pub number: bool,
    /// 0 left, 1 center, 2 right.
    pub align: u8,
    pub error: bool,
    pub look: Option<CellFormat>,
    /// Its letters against those of the workbook's own size.
    pub size: f32,
    pub weight: Weight,
    /// The bar and the picture (a set, which one) of a conditional format.
    pub bar: Option<Bar>,
    pub icon: Option<(String, u8)>,
    pub spark: Option<Spark>,
    /// It leads somewhere.
    pub link: bool,
    /// Its letters, when they do not all look the same.
    pub runs: Option<Vec<Piece>>,
}

/// Letters that look the same.
#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    pub text: String,
    pub look: Letters,
    /// Against letters of the workbook's own size.
    pub size: f32,
    pub weight: Weight,
}

impl Shown {
    pub fn is_bare(&self) -> bool {
        self.text.is_empty() && self.look.is_none() && self.bar.is_none() && self.icon.is_none() && self.spark.is_none()
    }
}

/// Conditional formats are worked out for so many rows and columns at once.
const JUDGED: (u32, u32) = (64, 16);
/// How many of those are kept.
const JUDGED_MAX: usize = 64;

type Judged = HashMap<(u32, u32), HashMap<(u32, u32), Verdict>>;

pub struct Doc {
    pub wb: Workbook,
    pub values: Vec<BTreeMap<String, Value>>,
    formulas: bool,
    pub loc: Locale,
    pub path: Option<PathBuf>,
    pub format: Format,
    pub title: String,
    file: Option<Arc<Vec<u8>>>,
    /// The workbook as that file has it.
    base: Option<Workbook>,
    /// The password the file is closed with.
    pub lock: Option<Lock>,
    /// The pictures and shapes its sheets have.
    pub floats: Option<Arc<Floats>>,
    /// The user agreed to drop what a save could not place.
    pub accepted: bool,
    pub mtime: Option<SystemTime>,
    undo: Vec<Step>,
    redo: Vec<Step>,
    rev: u64,
    next_rev: u64,
    saved_rev: u64,
    /// Every step gets a name: they are the points of a board ([`crate::face`]).
    pub named: bool,
    /// What the change under way is called, when it says so.
    pub doing: Option<(String, u32)>,
    shown: HashMap<(usize, usize), Rc<Shown>>,
    /// What the conditional formats of the active sheet say, by parts of it.
    judged: Judged,
    /// The last totals asked for: they are drawn again far more often than they change.
    counted: std::cell::Cell<Option<Counted>>,
    /// How far the active sheet goes, by the revision and the sheet.
    extent: std::cell::Cell<Option<((u64, usize), (u32, u32))>>,
}

/// The document as it was (its revision, the sheet), the cells, and their totals.
type Counted = ((u64, usize, Block), (f64, usize, usize));

pub struct Loaded {
    pub wb: Workbook,
    pub format: Format,
    pub file: Arc<Vec<u8>>,
    /// The workbook as `file` has it, when `wb` was changed since.
    pub base: Option<Workbook>,
    pub lock: Option<Lock>,
    /// Its pictures and shapes.
    pub floats: Option<Floats>,
    /// The file could only be read in part ([`lite_office::repair`]).
    pub damaged: Option<Damage>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Damage {
    /// Only its list of parts was missing: the rest can still be edited in place.
    List,
    /// Parts are missing: it has to be written anew.
    Parts,
}

/// Reads a file; of a damaged package what is left of it.
pub fn load(name: &str, bytes: Vec<u8>) -> Result<Loaded, String> {
    let bytes = Arc::new(strict::loosened(bytes));
    load_whole(name, bytes.clone()).or_else(|e| {
        let Some(r) = (e != LOCKED && keep::is_package(&bytes)).then(|| repair::package(&bytes)).flatten() else { return Err(e) };
        let mut l = load_whole(name, Arc::new(r.file)).map_err(|_| e)?;
        l.damaged = Some(if r.whole { Damage::List } else { Damage::Parts });
        Ok(l)
    })
}

fn load_whole(name: &str, bytes: Arc<Vec<u8>>) -> Result<Loaded, String> {
    if crypt::protected(&bytes).is_some() {
        let known = crypt::open_known(&bytes).ok_or(LOCKED)?;
        return unlocked(name, known).map_err(|e| e.to_string());
    }
    let kind = store::sniff(&bytes);
    let mut parts = None;
    let (wb, format) = match kind {
        Some("xlsx") => (xlsx::import(&bytes)?, Format::Xlsx),
        Some(_) => {
            let (wb, p) = read_ods(&bytes)?;
            parts = p;
            (wb, Format::Ods)
        }
        None => {
            if bytes.contains(&0) {
                return Err("not a spreadsheet".into());
            }
            let text = std::str::from_utf8(&bytes).map_or_else(|_| bytes.iter().map(|b| *b as char).collect(), str::to_string);
            (store::import_csv(text.trim_start_matches('\u{feff}'), &files::title_of(Path::new(name))), Format::Csv)
        }
    };
    let mut wb = wb;
    // The same file always gives the same ids: the assistant names them between calls.
    for s in &mut wb.sheets {
        s.charts.iter_mut().enumerate().for_each(|(i, c)| c.id = format!("c{}", i + 1));
    }
    let floats = if format == Format::Xlsx { floats::from_xlsx(&bytes, &mut wb) } else { parts.and_then(|p| floats::from_ods(&p, &mut wb)) };
    wb.mark();
    Ok(Loaded { wb, format, file: bytes, base: None, lock: None, floats, damaged: None })
}

fn read_ods(bytes: &[u8]) -> Result<(Workbook, Option<BTreeMap<String, Vec<u8>>>), String> {
    let mut wb = ods_io::import(bytes)?;
    let p = keep::parts(bytes);
    if let Some(p) = &p {
        ods_chart::read(p, &mut wb);
        floats::charts(p, &mut wb);
    }
    Ok((wb, p))
}

/// The workbook in a file of `format`, as this app reads it.
pub fn read(bytes: &[u8], format: Format) -> Option<Workbook> {
    let mut wb = if format == Format::Xlsx { xlsx::import(bytes).ok()? } else { read_ods(bytes).ok()?.0 };
    // Charts get new names each time they are read.
    wb.sheets.iter_mut().flat_map(|s| &mut s.charts).for_each(|c| c.id.clear());
    Some(wb)
}

/// What the workbook model has no place for: the looks of charts, rows past its limits.
fn unmodelled(bytes: &[u8], wb: &Workbook) -> Vec<Lost> {
    let mut out = Vec::new();
    let Some(parts) = keep::parts(bytes) else { return out };
    let text = |n: &str| parts.get(n).map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default();
    let content = text("content.xml");
    // A chart keeps its numbers, title and kind; colors and fonts set elsewhere do not stay.
    let styled = parts.iter().any(|(n, d)| (n.starts_with("Object ") && n.ends_with("/content.xml") && contains(d, "<style:graphic-properties")) || (n.starts_with("xl/charts/chart") && contains(d, "<c:spPr")));
    let mut cells = content.matches("office:value-type=\"").count();
    for (n, d) in &parts {
        if n.starts_with("xl/worksheets/") && n.ends_with(".xml") {
            let s = String::from_utf8_lossy(d);
            cells += s.matches("<v>").count() + s.matches("<is>").count();
        }
    }
    if styled {
        out.push(Lost::Formatting);
    }
    if cells > wb.cell_count() {
        out.push(Lost::Text);
    }
    if parts.iter().any(|(n, d)| n.starts_with("xl/worksheets/sheet") && contains(d, "legacyDrawingHF ")) {
        out.push(Lost::Headers);
    }
    // One picture behind all the cells.
    if parts.iter().any(|(n, d)| n.starts_with("xl/worksheets/sheet") && contains(d, "<picture ")) {
        out.push(Lost::Pictures);
    }
    out
}

/// How many conditional formats and checks of cells a file has.
fn ruled(bytes: &[u8]) -> usize {
    const EACH: [&str; 9] = ["<cfRule ", "<x14:cfRule ", "<dataValidation ", "<x14:dataValidation ", "<calcext:condition ", "<calcext:color-scale", "<calcext:data-bar", "<calcext:icon-set", "<table:content-validation "];
    let parts = keep::parts(bytes).unwrap_or_default();
    parts.iter().filter(|(n, _)| *n == "content.xml" || n.starts_with("xl/worksheets/sheet")).map(|(_, d)| EACH.iter().map(|e| String::from_utf8_lossy(d).matches(e).count()).sum::<usize>()).sum()
}

/// An .ods without its styles: the pages of the sheets are read, those no sheet uses are not
/// missed.
fn unpaged(bytes: &[u8]) -> Vec<u8> {
    let Some(mut p) = keep::parts(bytes) else { return bytes.to_vec() };
    p.remove("styles.xml");
    // The pictures it keeps of its charts are drawn again by who opens it.
    p.retain(|n, _| !n.starts_with("ObjectReplacements/"));
    if let Some(c) = p.get_mut("content.xml") {
        *c = String::from_utf8_lossy(c).replace("<draw:image xlink:href=\"./ObjectReplacements/", "<draw:shown xlink:href=\"./ObjectReplacements/").into_bytes();
    }
    keep::write_package(&p).unwrap_or_else(|| bytes.to_vec())
}

fn contains(data: &[u8], what: &str) -> bool {
    data.windows(what.len()).any(|w| w == what.as_bytes())
}

/// The workbook as a new file of the format, with its pictures and shapes.
pub fn full(wb: &Workbook, all: Option<&Floats>, format: Format) -> Result<Vec<u8>, String> {
    all.map_or_else(|| plain(wb, format), |a| floats::write(wb, a, format).map(|w| w.0))
}

pub fn plain(wb: &Workbook, format: Format) -> Result<Vec<u8>, String> {
    match format {
        Format::Ods => {
            let out = ods_io::export(wb)?;
            if wb.sheets.iter().all(|s| s.charts.is_empty()) {
                return Ok(out);
            }
            let mut p = keep::parts(&out).ok_or("no package")?;
            ods_chart::write(&mut p, wb);
            keep::write_package(&p).ok_or_else(|| "no package".to_string())
        }
        Format::Xlsx => xlsx::export(wb),
        Format::Csv => {
            let s = &wb.sheets[wb.active.min(wb.sheets.len() - 1)];
            let values = &wb.evaluate()[wb.active.min(wb.sheets.len() - 1)];
            let (rows, cols) = s.used_extent();
            let cell = |r: u32, c: u32| {
                let t = values.get(&ref_name(Pos { row: r, col: c })).map(Value::to_text).unwrap_or_default();
                if t.contains([',', '"', '\n']) { format!("\"{}\"", t.replace('"', "\"\"")) } else { t }
            };
            let mut out = String::new();
            for r in 1..=rows {
                out.push_str(&(0..cols).map(|c| cell(r, c)).collect::<Vec<_>>().join(","));
                out.push('\n');
            }
            Ok(out.into_bytes())
        }
    }
}

/// A workbook to write on a thread.
pub struct Snap {
    wb: Workbook,
    format: Format,
    file: Option<Arc<Vec<u8>>>,
    /// The workbook as the file has it.
    base: Option<Workbook>,
    lock: Option<Lock>,
    floats: Option<Arc<Floats>>,
}

/// A written file, still open.
pub struct Written {
    pub bytes: Vec<u8>,
    /// What of the file is not in it: only when a change could not be placed in it.
    pub lost: Vec<Lost>,
    /// The workbook, as the next save compares with it.
    pub base: Workbook,
}

impl Snap {
    pub fn encode(&self, format: Format) -> Result<Written, String> {
        let file = self.file.as_deref().filter(|f| format == self.format && format != Format::Csv && !f.is_empty());
        let mut lost = Vec::new();
        if let (Some(f), Some(base)) = (file, &self.base) {
            match self.spliced(f, base, format) {
                Ok((bytes, back)) => return Ok(Written { bytes, lost, base: self.settled(back.as_ref()) }),
                Err(w) => {
                    crate::splice::trace(&format!("written anew: {}", w.0));
                    let out = full(&self.wb, self.floats.as_deref(), format)?;
                    let out = if format == Format::Ods { keep::carry(f, out) } else { out };
                    lost = keep::lost(f, &out, false);
                    lost.extend(unmodelled(f, base));
                    lost.sort();
                    lost.dedup();
                    if lost.is_empty() {
                        lost.push(Lost::Other);
                    }
                    let back = read(&out, format);
                    return Ok(Written { bytes: out, lost, base: self.baked(back.as_ref(), format) });
                }
            }
        }
        let out = full(&self.wb, self.floats.as_deref(), format)?;
        let back = if format == Format::Csv { None } else { read(&out, format) };
        Ok(Written { bytes: out, lost, base: self.baked(back.as_ref(), format) })
    }

    /// The same after all was written anew: the styles of tables are in their cells.
    fn baked(&self, back: Option<&Workbook>, format: Format) -> Workbook {
        let mut w = self.settled(back);
        if w.has_banding() {
            w.bake();
        }
        if format != Format::Csv {
            w.speak(format == Format::Ods);
        }
        w
    }

    /// The file with what changed written into it, and the workbook it reads as.
    pub fn spliced(&self, file: &[u8], base: &Workbook, format: Format) -> Result<(Vec<u8>, Option<Workbook>), crate::splice::Why> {
        Ok(match crate::splice::save(file, base, &self.wb, format)? {
            Some((b, w)) => (b, Some(w)),
            None => (file.to_vec(), None),
        })
    }

    /// The workbook as it is now, with the places its charts have in the file just written.
    fn settled(&self, back: Option<&Workbook>) -> Workbook {
        let mut w = self.wb.clone();
        let old: HashMap<u64, usize> = self.base.iter().flat_map(|b| &b.sheets).flat_map(|s| &s.charts).map(|c| (c.origin.id, c.origin.at)).collect();
        for (i, s) in w.sheets.iter_mut().enumerate() {
            let mut left: Vec<&Chart> = back.and_then(|b| b.sheets.get(i)).map(|b| b.charts.iter().collect()).unwrap_or_default();
            for c in &mut s.charts {
                let found = left.iter().position(|x| (&x.kind, &x.range, &x.title, &x.anchor) == (&c.kind, &c.range, &c.title, &c.anchor)).or_else(|| left.iter().position(|x| (&x.kind, &x.range, &x.title) == (&c.kind, &c.range, &c.title)));
                match found {
                    Some(k) => c.origin.at = left.remove(k).origin.at,
                    None if back.is_none() => c.origin.at = old.get(&c.origin.id).copied().unwrap_or(0),
                    None => c.origin.at = 0,
                }
            }
        }
        w
    }

    /// What goes to the disk: closed with the document's password, if it has one.
    pub fn sealed(&self, bytes: &[u8], format: Format, often: bool) -> Result<Vec<u8>, String> {
        match (&self.lock, lock_kind(format)) {
            (Some(l), Some(k)) if l.kind() == k => if often { l.seal_quick(bytes) } else { l.seal(bytes) },
            (Some(l), Some(k)) => l.of(k).seal(bytes),
            _ => Ok(bytes.to_vec()),
        }
    }
}

/// Which kind of password protection a format has.
fn lock_kind(f: Format) -> Option<crypt::Kind> {
    match f {
        Format::Xlsx => Some(crypt::Kind::Ooxml),
        Format::Ods => Some(crypt::Kind::Odf),
        Format::Csv => None,
    }
}

/// What [`load`] says of a file that needs a password.
pub const LOCKED: &str = "the document is protected with a password";

/// Opens a protected file with `password`.
pub fn unlock(name: &str, bytes: &[u8], password: &str) -> Result<Loaded, crypt::Closed> {
    unlocked(name, crypt::open(bytes, password)?)
}

pub fn unlock_again(name: &str, bytes: &[u8], lock: &Lock) -> Result<Loaded, crypt::Closed> {
    unlocked(name, lock.open(bytes)?)
}

fn unlocked(name: &str, (package, lock): (Vec<u8>, Lock)) -> Result<Loaded, crypt::Closed> {
    let mut l = load(name, package).map_err(|_| crypt::Closed::Broken)?;
    l.lock = Some(lock);
    Ok(l)
}

impl Doc {
    pub fn new(wb: Workbook, title: &str, loc: Locale) -> Doc {
        let mut loc = loc;
        loc.since_1904 = wb.date1904;
        let mut d = Doc {
            wb,
            values: Vec::new(),
            formulas: false,
            loc,
            path: None,
            format: Format::Ods,
            title: title.into(),
            file: None,
            base: None,
            lock: None,
            floats: None,
            accepted: false,
            mtime: None,
            undo: Vec::new(),
            redo: Vec::new(),
            rev: 0,
            next_rev: 0,
            saved_rev: 0,
            named: false,
            doing: None,
            shown: HashMap::new(),
            counted: Default::default(),
            extent: Default::default(),
            judged: HashMap::new(),
        };
        d.wb.active = d.wb.active.min(d.wb.sheets.len().saturating_sub(1));
        d.wb.mark();
        d.compute();
        d
    }

    pub fn opened(l: Loaded, path: Option<PathBuf>, title: &str, loc: Locale) -> Doc {
        let mut d = Doc::new(l.wb, title, loc);
        let base = l.base.or_else(|| Some(d.wb.clone()));
        // A damaged file stays as it is: what was read of it is a new document.
        let path = path.filter(|_| l.damaged.is_none());
        d.mtime = path.as_deref().and_then(files::mtime);
        (d.path, d.format, d.file, d.base, d.lock) = (path, l.format, Some(l.file), base, l.lock);
        d.floats = l.floats.map(Arc::new);
        if l.damaged == Some(Damage::Parts) {
            (d.file, d.base) = (None, None);
        }
        if l.damaged.is_some() {
            d.set_dirty();
        }
        d
    }

    pub fn dirty(&self) -> bool {
        self.rev != self.saved_rev
    }

    pub fn set_dirty(&mut self) {
        self.next_rev += 1;
        self.rev = self.next_rev;
    }

    pub fn rev(&self) -> u64 {
        self.rev
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn sheet(&self) -> &workbook::Sheet {
        &self.wb.sheets[self.wb.active]
    }

    pub fn slot(&self) -> String {
        self.path.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|| format!("untitled-{}", std::process::id()))
    }

    pub fn snap(&self) -> Snap {
        Snap { wb: self.wb.clone(), format: self.format, file: self.file.clone(), base: self.base.clone(), lock: self.lock.clone(), floats: self.floats.clone() }
    }

    pub fn saved(&mut self, path: &Path, format: Format, w: Written, rev: u64) {
        if self.wb.has_banding() && !w.base.has_banding() {
            // Written into the cells of a new file.
            self.wb.bake();
            self.forget();
        }
        if format != Format::Csv && self.wb.apart != (format == Format::Ods) {
            self.wb.speak(format == Format::Ods);
            self.forget();
        }
        self.title = files::title_of(path);
        self.path = Some(path.to_path_buf());
        self.format = format;
        self.mtime = files::mtime(path);
        self.file = Some(Arc::new(w.bytes));
        self.base = Some(w.base);
        self.saved_rev = rev;
        self.accepted = false;
    }

    /// What another format than the file's own does not hold of it: CSV one sheet's text,
    /// the others what this app writes itself.
    pub fn format_loses(&self, format: Format) -> Vec<Lost> {
        if format != Format::Csv {
            let (Some(f), Some(b), false) = (&self.file, &self.base, self.format == format) else { return Vec::new() };
            if self.format == Format::Csv || f.is_empty() {
                return Vec::new();
            }
            // What its own format written anew would drop.
            let mut v = full(b, self.floats.as_deref(), self.format).map(|n| if self.format == Format::Ods { keep::lost(&unpaged(f), &unpaged(&keep::carry(f, n)), false) } else { keep::lost(f, &n, false) }).unwrap_or_default();
            // Of the pages all is known but the pictures in what is above and below them.
            v.retain(|l| *l != Lost::Headers);
            // Filters, protection and tables are carried; of the rules and checks, all that are read.
            if v.contains(&Lost::Rules) && full(b, self.floats.as_deref(), self.format).is_ok_and(|n| ruled(&n) >= ruled(f)) {
                v.retain(|l| *l != Lost::Rules);
            }
            v.extend(unmodelled(f, b));
            // A password is known by what it comes to, which differs from format to format.
            let guards = self.wb.guard.iter().chain(self.wb.sheets.iter().filter_map(|s| s.setup.guard.as_ref()));
            for (key, rest) in guards.map(|g| g.loses(format == Format::Ods)) {
                v.extend(key.then_some(Lost::Password));
                v.extend(rest.then_some(Lost::Other));
            }
            // And what of the pictures and shapes the other does not take.
            if format == Format::Ods && self.wb.sheets.iter().any(rules::ods::stops_pictures) {
                v.push(Lost::Rules);
            }
            v.extend(self.floats.as_deref().and_then(|a| floats::write(&self.wb, a, format).ok()).into_iter().flat_map(|w| w.1));
            v.extend((format == Format::Xlsx && lite_calc_core::xlsx::leaves_formulas(&self.wb)).then_some(Lost::Formulas));
            v.sort();
            v.dedup();
            return v;
        }
        let mut v = Vec::new();
        if self.lock.is_some() {
            v.push(Lost::Password);
        }
        if self.wb.sheets.len() > 1 {
            v.push(Lost::Text);
        }
        if self.formulas {
            v.push(Lost::Formulas);
        }
        if self.wb.sheets.iter().any(|s| !s.charts.is_empty()) {
            v.push(Lost::Charts);
        }
        if self.wb.sheets.iter().any(|s| !s.extras.floats.is_empty()) {
            v.push(Lost::Drawings);
        }
        if self.wb.sheets.iter().any(|s| !s.formats.is_empty() || !s.under.is_empty()) {
            v.push(Lost::Formatting);
        }
        v
    }

    // ---------- Values ----------

    pub fn compute(&mut self) {
        self.formulas = self.wb.sheets.iter().any(|s| s.cells.values().any(|v| v.trim_start().starts_with('=')));
        self.values = self.wb.settle();
        self.counted.take();
        self.extent.take();
        self.forget();
    }

    fn forget(&mut self) {
        self.shown.clear();
        self.judged.clear();
    }

    /// What the conditional formats make of a cell of the active sheet.
    fn verdict(&mut self, r: usize, c: usize) -> Option<&Verdict> {
        if self.sheet().rules.is_empty() {
            return None;
        }
        let part = (r as u32 / JUDGED.0, c as u32 / JUDGED.1);
        if !self.judged.contains_key(&part) {
            if self.judged.len() >= JUDGED_MAX {
                self.judged.clear();
            }
            let (row, col) = (part.0 * JUDGED.0 + 1, part.1 * JUDGED.1);
            let found = rules::judge(&self.wb, &self.values, self.wb.active, (Pos { row, col }, Pos { row: row + JUDGED.0 - 1, col: col + JUDGED.1 - 1 }));
            self.judged.insert(part, found);
        }
        self.judged.get(&part)?.get(&(r as u32 + 1, c as u32))
    }

    /// After cells of sheet `s` changed: only those when nothing depends on others.
    fn compute_cells(&mut self, s: usize, keys: &[String]) {
        let formula = |v: &str| v.trim_start().starts_with('=');
        self.formulas |= keys.iter().any(|k| self.wb.sheets[s].cells.get(k).is_some_and(|v| formula(v)));
        if self.formulas {
            return self.compute();
        }
        if !self.wb.sheets[s].rules.is_empty() || !self.sheet().extras.sparks.is_empty() {
            self.forget();
        }
        for k in keys {
            match self.wb.sheets[s].cells.get(k) {
                Some(v) => drop(self.values[s].insert(k.clone(), engine::parse_value(v))),
                None => drop(self.values[s].remove(k)),
            }
            if let Some(p) = parse_ref(k) {
                self.shown.remove(&(p.row as usize - 1, p.col as usize));
            }
        }
    }

    pub fn raw(&self, r: usize, c: usize) -> &str {
        self.sheet().cells.get(&key(r, c)).map(String::as_str).unwrap_or("")
    }

    pub fn value(&self, r: usize, c: usize) -> Option<&Value> {
        self.values.get(self.wb.active)?.get(&key(r, c))
    }

    pub fn look(&self, r: usize, c: usize) -> CellFormat {
        self.sheet().look(&key(r, c)).cloned().unwrap_or_default()
    }

    /// A cell's text on any sheet.
    pub fn text(&self, sheet: usize, k: &str) -> String {
        self.seen(sheet, k).text
    }

    fn seen(&self, sheet: usize, k: &str) -> Out {
        self.seen_as(sheet, k, self.wb.sheets[sheet].look(k))
    }

    fn seen_as(&self, sheet: usize, k: &str, look: Option<&CellFormat>) -> Out {
        let s = &self.wb.sheets[sheet];
        s.cells.get(k).map(|raw| self.loc.seen(raw, self.values[sheet].get(k), look.and_then(|l| l.num.as_ref()).or(implied(raw).as_ref()))).unwrap_or_default()
    }

    /// A cell's text and look, kept until it changes.
    pub fn shown(&mut self, r: usize, c: usize) -> Rc<Shown> {
        if let Some(s) = self.shown.get(&(r, c)) {
            return s.clone();
        }
        let k = key(r, c);
        let verdict = self.verdict(r, c).cloned().unwrap_or_default();
        let mut look = self.sheet().look(&k).cloned();
        if let Some(b) = self.wb.banded(self.wb.active, Pos { row: r as u32 + 1, col: c as u32 }, look.as_ref()) {
            look = Some(b);
        }
        if verdict.dress != rules::Dress::default() {
            verdict.dress.on(look.get_or_insert_default());
        }
        let look = look.as_ref();
        let value = self.values[self.wb.active].get(&k);
        let mut seen = self.seen_as(self.wb.active, &k, look);
        if verdict.bare {
            seen.text.clear();
        }
        let align = match (look.and_then(|l| l.align.as_deref()), value) {
            (Some("left"), _) => 0,
            (Some("center"), _) => 1,
            (Some("right"), _) => 2,
            (_, Some(Value::Number(_))) if look.and_then(|l| l.num.as_ref()).is_none_or(|n| n.kind != "text") => 2,
            (_, Some(Value::Error(_) | Value::Bool(_))) => 1,
            _ => 0,
        };
        let own = self.wb.font.as_ref().map_or("", |f| f.0.as_str());
        let runs = self.sheet().letters(&k).filter(|l| l.iter().map(|r| r.0.as_str()).collect::<String>() == seen.text).map(|l| {
            l.into_iter().map(|(text, look)| Piece { size: look.size.map_or(1.0, |s| s / self.wb.font_size()), weight: Weight::of(look.font.as_deref().unwrap_or(own), look.b, look.i), text, look }).collect()
        });
        let p = Pos { row: r as u32 + 1, col: c as u32 };
        let spark = if self.sheet().extras.spark(p) { sparks::drawn(&self.wb, &self.values, self.wb.active, p) } else { None };
        let out = Rc::new(Shown { runs, text: seen.text, color: seen.color, fill: seen.fill, number: matches!(value, Some(Value::Number(_))), align, error: matches!(value, Some(Value::Error(_))), look: look.cloned(), size: self.wb_size(look), weight: self.weight(look), bar: verdict.bar, icon: verdict.icon, spark, link: self.sheet().extras.link(Pos { row: r as u32 + 1, col: c as u32 }).is_some() });
        if self.shown.len() > 20_000 {
            self.shown.clear();
        }
        self.shown.insert((r, c), out.clone());
        out
    }

    fn wb_size(&self, look: Option<&CellFormat>) -> f32 {
        look.and_then(|l| l.size).map_or(1.0, |s| s / self.wb.font_size())
    }

    fn weight(&self, look: Option<&CellFormat>) -> Weight {
        let font = look.and_then(|l| l.font.as_deref()).or(self.wb.font.as_ref().map(|f| f.0.as_str())).unwrap_or("");
        Weight::of(font, look.is_some_and(|l| l.b), look.is_some_and(|l| l.i))
    }

    /// The columns of a width of their own, in the grid's pixels; those that do not show
    /// have none.
    pub fn widths(&self) -> BTreeMap<usize, f32> {
        let s = self.sheet();
        let mut own: BTreeMap<usize, f32> = s.col_widths.iter().filter_map(|(k, v)| Some((k.parse().ok()?, *v as f32))).collect();
        own.extend(s.hidden_cols.iter().map(|c| (*c as usize, 0.0)));
        own
    }

    /// The rows of a height of their own: set, or as high as the letters in them. And those
    /// that do not show.
    pub fn heights(&self) -> (BTreeMap<usize, f32>, BTreeSet<u32>) {
        let s = self.sheet();
        let mut own: BTreeMap<usize, f32> = s.own_heights.iter().filter(|h| *h.1 as f32 > crate::ROW_H).filter_map(|(k, v)| Some((k.checked_sub(1)? as usize, *v as f32))).collect();
        let base = self.wb.font_size();
        let laid = s.cells.keys().filter(|_| !s.under.is_empty()).filter(|k| !s.formats.contains_key(*k)).filter_map(|k| Some((k, s.look(k)?)));
        for (k, f) in s.formats.iter().map(|(k, f)| (k, &**f)).chain(laid) {
            let Some(size) = f.size.filter(|z| *z > base && s.cells.contains_key(k)) else { continue };
            let Some(p) = parse_ref(k) else { continue };
            let h = (crate::view::CELL_TEXT * size / base * 1.3 + 7.0).ceil();
            let r = p.row as usize - 1;
            if h > own.get(&r).copied().unwrap_or(crate::ROW_H) && h <= workbook::MAX_ROW_HEIGHT as f32 {
                own.insert(r, h);
            }
        }
        own.extend(s.row_heights.iter().filter_map(|(k, v)| Some((k.parse::<usize>().ok()?.checked_sub(1)?, *v as f32))));
        let hidden = workbook::unseen_rows(s, &self.values[self.wb.active]);
        own.extend(hidden.iter().map(|r| (*r as usize - 1, 0.0)));
        (own, hidden)
    }

    // ---------- Changes ----------

    fn push(&mut self, parts: Vec<Part>, at: Block) {
        let doing = self.doing.take();
        let name = if self.named { doing.unwrap_or_else(|| self.called(&parts, at)) } else { Default::default() };
        self.undo.push(Step { name, parts, rev: self.rev, at, sheet: self.wb.active });
        if self.undo.len() > UNDO_MAX {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.set_dirty();
    }

    /// What a step that puts `parts` back did.
    fn called(&self, parts: &[Part], at: Block) -> (String, u32) {
        use lite_ui::loom::{AMBER, BLUE, GREEN, PINK, VIOLET};
        let say = |k: &str, hue: u32| (crate::t(k).to_string(), hue);
        match parts {
            [Part::Cell(i, k, _)] => match self.wb.sheets[*i].cells.get(k) {
                Some(raw) => (format!("{k}  {}", self.loc.editable(raw, Some(&engine::parse_value(raw)), self.wb.sheets[*i].look(k).and_then(|l| l.num.as_ref())).replace('\n', " ")), GREEN),
                None => (k.clone(), GREEN),
            },
            [Part::Look(..), ..] => (block_name(at), PINK),
            [Part::Meta(i, old), ..] => {
                let new = self.meta(*i);
                if new.charts != old.charts {
                    say(if new.charts.len() < old.charts.len() { "plugin.calc.chart.delete" } else if new.charts.len() > old.charts.len() { "plugin.calc.chart.add" } else { "plugin.calc.chart.edit" }, BLUE)
                } else if new.filter != old.filter {
                    say("plugin.calc.filter.button", PINK)
                } else if new.freeze != old.freeze {
                    say("plugin.calc.freeze.button", AMBER)
                } else {
                    (block_name(at), AMBER)
                }
            }
            [Part::Book(old), ..] => {
                let names = |w: &Workbook| w.sheets.iter().map(|s| s.name.clone()).collect::<Vec<_>>();
                let (a, b) = (names(old), names(&self.wb));
                match a.len().cmp(&b.len()) {
                    std::cmp::Ordering::Less => say("plugin.calc.tabs.add", VIOLET),
                    std::cmp::Ordering::Greater => say("plugin.calc.tabs.delete", VIOLET),
                    std::cmp::Ordering::Equal if a != b => say("plugin.calc.tabs.label", VIOLET),
                    std::cmp::Ordering::Equal => say("plugin.calc.sort.button", AMBER),
                }
            }
            _ => (block_name(at), GREEN),
        }
    }

    /// The steps, those undone after the others, and how many are done.
    pub fn points(&self) -> (Vec<(String, u32)>, usize) {
        (self.undo.iter().chain(self.redo.iter().rev()).map(|s| s.name.clone()).collect(), self.undo.len())
    }

    /// Puts texts in cells of the active sheet (`None` empties one), as one step.
    pub fn set_cells(&mut self, cells: Vec<(usize, usize, Option<String>)>, at: Block) -> bool {
        self.set_all(cells, Vec::new(), at)
    }

    /// The changes, with what they mean for array formulas of the file: another formula
    /// typed in the first cell fills the same cells, and without it they keep their values.
    fn with_arrays(&mut self, mut cells: Vec<(usize, usize, Option<String>)>) -> Vec<(usize, usize, Option<String>)> {
        let i = self.wb.active;
        if self.wb.sheets[i].arrays.0.is_empty() {
            return cells;
        }
        let mut more = Vec::new();
        for (r, c, v) in &cells {
            let k = key(*r, *c);
            let sheet = &mut self.wb.sheets[i];
            if sheet.array_at(&k).is_none() || v.as_ref() == sheet.cells.get(&k) {
                continue;
            }
            let Some(a) = sheet.arrays.0.get_mut(&k) else { continue };
            match v {
                Some(v) if cells.len() == 1 && v.starts_with('=') => a.raw.push(v.clone()),
                _ => {
                    for (h, raw) in &a.held {
                        if let (Some(p), Some(v), true) = (parse_ref(h), self.values[i].get(h), sheet.cells.get(h) == Some(raw)) {
                            more.push((p.row as usize - 1, p.col as usize, Some(lite_calc_core::xlsx::value_text(v))));
                        }
                    }
                }
            }
        }
        more.retain(|m| !cells.iter().any(|c| (c.0, c.1) == (m.0, m.1)));
        cells.extend(more);
        cells
    }

    /// The cells a formula typed alone fills besides its own, when it comes to a list and
    /// nothing stands in its way; the ones it filled before are emptied.
    fn spread(&self, cells: &[(usize, usize, Option<String>)]) -> Option<(Vec<(usize, usize, Option<String>)>, String, Area)> {
        let [(r, c, Some(v))] = cells else { return None };
        let i = self.wb.active;
        let (rows, cols, vals) = lite_calc_core::more::spread(&self.wb, &self.values, i, Pos { row: *r as u32 + 1, col: *c as u32 }, v)?;
        let (k, sheet) = (key(*r, *c), &self.wb.sheets[i]);
        let was: Vec<&String> = sheet.arrays.0.get(&k).filter(|_| sheet.array_at(&k).is_some()).map_or(Vec::new(), |a| a.held.iter().filter(|h| sheet.cells.get(&h.0) == Some(&h.1)).map(|h| &h.0).collect());
        let mut held = Vec::new();
        let mut out = Vec::new();
        for (n, x) in vals.iter().enumerate().skip(1) {
            let (r, c) = (r + n / cols as usize, c + n % cols as usize);
            let k = key(r, c);
            if sheet.cells.contains_key(&k) && !was.contains(&&k) {
                return None;
            }
            let mut x = lite_calc_core::xlsx::value_text(x);
            if x.is_empty() {
                x = workbook::NOTHING.into();
            }
            held.push((k, x.clone()));
            out.push((r, c, Some(x)));
        }
        for p in was.iter().filter(|w| !held.iter().any(|h| h.0 == ***w)).filter_map(|w| parse_ref(w)) {
            out.push((p.row as usize - 1, p.col as usize, None));
        }
        Some((out, k, Area { raw: vec![v.clone()], rows, cols, held }))
    }

    /// Texts and formats together (a paste).
    pub fn set_all(&mut self, cells: Vec<(usize, usize, Option<String>)>, looks: Vec<(usize, usize, Option<CellFormat>)>, at: Block) -> bool {
        let i = self.wb.active;
        let mut parts = Vec::new();
        let mut keys = Vec::new();
        let spread = self.spread(&cells);
        let mut cells = self.with_arrays(cells);
        let area = spread.map(|(more, k, area)| {
            cells.retain(|c| !more.iter().any(|m| (m.0, m.1) == (c.0, c.1)));
            cells.extend(more);
            (k, area)
        });
        for (r, c, v) in cells {
            let k = key(r, c);
            let v = v.filter(|v| !v.is_empty()).map(|v| v.chars().take(workbook::MAX_CELL_VALUE_LEN).collect::<String>());
            let sheet = &mut self.wb.sheets[i];
            if let Some(v) = &v {
                sheet.retype(&k, v);
            }
            let old = match &v {
                Some(v) => sheet.cells.insert(k.clone(), v.clone()),
                None => sheet.cells.remove(&k),
            };
            if old != v {
                keys.push(k.clone());
                parts.push(Part::Cell(i, k, old));
            }
        }
        let mut looked = false;
        for (r, c, v) in looks {
            let k = key(r, c);
            let sheet = &mut self.wb.sheets[i];
            let old = sheet.set_look(&k, v);
            if old.as_ref() != sheet.formats.get(&k) {
                looked = true;
                parts.push(Part::Look(i, k, old));
            }
        }
        if parts.is_empty() {
            return false;
        }
        if let Some((k, a)) = area {
            let old = self.wb.sheets[i].arrays.0.insert(k.clone(), a);
            parts.push(Part::Area(i, k, old));
        }
        self.wb.sheets[i].fit();
        self.push(parts, at);
        if looked {
            self.shown.clear();
        }
        self.compute_cells(i, &keys);
        true
    }

    /// Goes on with the cells of `from` over `to`, a block that reaches past one side of it;
    /// `skip` are the rows that do not show.
    pub fn fill(&mut self, from: Block, to: Block, other: bool, skip: &std::collections::BTreeSet<u32>, lists: &[Vec<String>]) -> bool {
        use lite_calc_core::fill::{fill, Source};
        let down = to.r0 < from.r0 || to.r1 > from.r1;
        let back = to.r0 < from.r0 || to.c0 < from.c0;
        let shows = |i: &usize| !down || !skip.contains(&(*i as u32 + 1));
        let ((a, b), (lo, hi)) = if down { ((from.r0, from.r1), (to.r0, to.r1)) } else { ((from.c0, from.c1), (to.c0, to.c1)) };
        let mut src: Vec<usize> = (a..=b).filter(shows).collect();
        let mut new: Vec<usize> = if back { (lo..a).filter(shows).collect() } else { (b + 1..=hi).filter(shows).collect() };
        if back {
            src.reverse();
            new.reverse();
        }
        let (mut cells, mut looks) = (Vec::new(), Vec::new());
        let i = self.wb.active;
        for across in if down { from.c0..=from.c1 } else { from.r0..=from.r1 } {
            let at = |along: usize| if down { (along, across) } else { (across, along) };
            let keys: Vec<String> = src.iter().map(|x| { let (r, c) = at(*x); key(r, c) }).collect();
            let sheet = &self.wb.sheets[i];
            let line: Vec<Source> = keys
                .iter()
                .map(|k| Source {
                    raw: sheet.cells.get(k).map_or("", String::as_str),
                    value: self.values[i].get(k),
                    unit: match sheet.look(k).and_then(|f| f.num.as_ref()) {
                        Some(n) if n.kind == "time" => 1.0 / 24.0,
                        Some(n) if n.is_date_like() => 1.0,
                        _ => 0.0,
                    },
                })
                .collect();
            for (x, next) in new.iter().zip(fill(&line, new.len(), back, other, &self.loc, lists)) {
                let ((r, c), (r0, c0)) = (at(*x), at(src[next.from]));
                // Under a merged cell nothing would show.
                if sheet.merged.iter().any(|(a, b)| (a.row as usize - 1..b.row as usize).contains(&r) && (a.col as usize..=b.col as usize).contains(&c) && (a.row as usize - 1, a.col as usize) != (r, c)) {
                    continue;
                }
                let raw = line[next.from].raw;
                let v = next.text.unwrap_or_else(|| if raw.trim_start().starts_with('=') { engine::shift_formula(raw, r as i64 - r0 as i64, c as i64 - c0 as i64) } else { raw.to_string() });
                cells.push((r, c, Some(v)));
                looks.push((r, c, sheet.look(&keys[next.from]).cloned()));
            }
        }
        self.set_all(cells, looks, to)
    }

    pub fn format(&mut self, b: Block, p: &FormatPatch) {
        let i = self.wb.active;
        let (lo, hi) = corners(b);
        let old: Vec<(String, Option<Shared<CellFormat>>)> = (b.r0..=b.r1).flat_map(|r| (b.c0..=b.c1).map(move |c| key(r, c))).map(|k| { let f = self.wb.sheets[i].formats.get(&k).cloned(); (k, f) }).collect();
        workbook::format_range(&mut self.wb.sheets[i], lo, hi, p);
        let parts: Vec<Part> = old.into_iter().filter(|(k, f)| self.wb.sheets[i].formats.get(k) != f.as_ref()).map(|(k, f)| Part::Look(i, k, f)).collect();
        if !parts.is_empty() {
            self.push(parts, b);
            self.shown.clear();
        }
    }

    fn meta(&self, i: usize) -> Meta {
        let s = &self.wb.sheets[i];
        Meta { name: s.name.clone(), col_widths: s.col_widths.clone(), row_heights: s.row_heights.clone(), rows: s.rows, cols: s.cols, freeze: s.freeze, charts: s.charts.clone(), filter: s.filter.clone(), hidden_rows: s.hidden_rows.clone(), hidden_cols: s.hidden_cols.clone() }
    }

    fn set_meta(&mut self, i: usize, m: Meta) -> Meta {
        let old = self.meta(i);
        let s = &mut self.wb.sheets[i];
        (s.name, s.col_widths, s.row_heights, s.rows, s.cols, s.freeze, s.charts, s.filter, s.hidden_rows, s.hidden_cols) = (m.name, m.col_widths, m.row_heights, m.rows, m.cols, m.freeze, m.charts, m.filter, m.hidden_rows, m.hidden_cols);
        old
    }

    /// Changes the active sheet's sizes, frozen panes, filter or charts, as one step.
    pub fn change(&mut self, at: Block, f: impl FnOnce(&mut workbook::Sheet)) {
        let i = self.wb.active;
        let old = self.meta(i);
        f(&mut self.wb.sheets[i]);
        self.wb.mark();
        if self.meta(i) != old {
            self.push(vec![Part::Meta(i, Box::new(old))], at);
        }
    }

    /// Changes the workbook as a whole (sheets, a sort), as one step.
    pub fn book<T>(&mut self, at: Block, f: impl FnOnce(&mut Workbook) -> Result<T, String>) -> Result<T, String> {
        let old = self.wb.clone();
        let r = f(&mut self.wb);
        if r.is_err() {
            self.wb = old;
            return r;
        }
        self.wb.mark();
        if self.wb != old {
            let sheet = old.active;
            self.push(vec![Part::Book(Box::new(old))], at);
            if let Some(s) = self.undo.last_mut() {
                s.sheet = sheet;
            }
            self.compute();
        }
        r
    }

    fn apply(&mut self, s: Step) -> Step {
        let rev = std::mem::replace(&mut self.rev, s.rev);
        let sheet = std::mem::replace(&mut self.wb.active, s.sheet);
        let mut parts = Vec::with_capacity(s.parts.len());
        for p in s.parts.into_iter().rev() {
            parts.push(match p {
                Part::Cell(i, k, v) => {
                    let c = &mut self.wb.sheets[i].cells;
                    let old = match v {
                        Some(v) => c.insert(k.clone(), v),
                        None => c.remove(&k),
                    };
                    Part::Cell(i, k, old)
                }
                Part::Look(i, k, v) => {
                    let c = &mut self.wb.sheets[i].formats;
                    let old = match v {
                        Some(v) => c.insert(k.clone(), v),
                        None => c.remove(&k),
                    };
                    Part::Look(i, k, old)
                }
                Part::Area(i, k, v) => {
                    let c = &mut self.wb.sheets[i].arrays.0;
                    let old = match v {
                        Some(v) => c.insert(k.clone(), v),
                        None => c.remove(&k),
                    };
                    Part::Area(i, k, old)
                }
                Part::Meta(i, m) => Part::Meta(i, Box::new(self.set_meta(i, *m))),
                Part::Book(b) => Part::Book(Box::new(std::mem::replace(&mut self.wb, *b))),
            });
        }
        self.wb.active = s.sheet.min(self.wb.sheets.len() - 1);
        self.compute();
        Step { name: s.name, parts, rev, at: s.at, sheet }
    }

    /// Undoes (or redoes) a step: where it was.
    pub fn step(&mut self, back: bool) -> Option<Block> {
        let s = if back { self.undo.pop() } else { self.redo.pop() }?;
        let at = s.at;
        let inverse = self.apply(s);
        if back { &mut self.redo } else { &mut self.undo }.push(inverse);
        Some(at)
    }

    pub fn show_sheet(&mut self, i: usize) {
        self.wb.active = i.min(self.wb.sheets.len() - 1);
        self.forget();
    }

    /// The cells around (r, c) that hold something, without a gap (LiteAura's "table
    /// around the cell").
    pub fn table_around(&self, r: usize, c: usize) -> Block {
        let mut b = Block { r0: r, c0: c, r1: r, c1: c };
        let full = |r: usize, c: usize| !self.raw(r, c).is_empty();
        loop {
            let was = b;
            let row = |r: usize| (b.c0.saturating_sub(1)..=b.c1 + 1).any(|c| full(r, c));
            if b.r0 > 0 && row(b.r0 - 1) {
                b.r0 -= 1;
            }
            if b.r1 + 1 < self.sheet().rows as usize && row(b.r1 + 1) {
                b.r1 += 1;
            }
            let col = |c: usize| (b.r0.saturating_sub(1)..=b.r1 + 1).any(|r| full(r, c));
            if b.c0 > 0 && col(b.c0 - 1) {
                b.c0 -= 1;
            }
            if b.c1 + 1 < self.sheet().cols as usize && col(b.c1 + 1) {
                b.c1 += 1;
            }
            if b == was {
                return b;
            }
        }
    }

    /// Where Ctrl+arrow goes: the edge of the data, or the sheet's.
    pub fn jump(&self, (r, c): (usize, usize), dr: i32, dc: i32) -> (usize, usize) {
        // The cells of this row or column that hold something.
        let down = dr != 0;
        let full: std::collections::BTreeSet<i64> = self.sheet().cells.iter().filter(|(_, v)| !v.is_empty()).filter_map(|(k, _)| parse_ref(k)).map(|p| (p.row as usize - 1, p.col as usize)).filter(|p| if down { p.1 == c } else { p.0 == r }).map(|p| if down { p.0 } else { p.1 } as i64).collect();
        let (mut at, last, step) = if down { (r as i64, self.sheet().rows as i64 - 1, i64::from(dr)) } else { (c as i64, self.sheet().cols as i64 - 1, i64::from(dc)) };
        if full.contains(&at) && full.contains(&(at + step)) {
            // Inside the data: to its last cell.
            while full.contains(&(at + step)) {
                at += step;
            }
        } else {
            // Over the gap to the next, or to the edge.
            at = if step > 0 { full.range(at + 1..).next().copied().unwrap_or(last) } else { full.range(..at).next_back().copied().unwrap_or(0) };
        }
        if down { (at as usize, c) } else { (r, at as usize) }
    }

    /// [`Sheet::used_extent`] of the active sheet, counted once: it goes through every cell.
    pub fn extent(&self) -> (u32, u32) {
        let now = (self.rev, self.wb.active);
        if let Some((_, e)) = self.extent.get().filter(|e| e.0 == now) {
            return e;
        }
        let e = self.sheet().used_extent();
        self.extent.set(Some((now, e)));
        e
    }

    /// Sum, average and count of the numbers in `b`, and how many cells hold something.
    pub fn totals(&self, b: Block) -> (f64, usize, usize) {
        let now = (self.rev, self.wb.active, b);
        if let Some((_, t)) = self.counted.get().filter(|c| c.0 == now) {
            return t;
        }
        let (mut sum, mut n, mut all) = (0.0, 0, 0);
        for (k, v) in &self.values[self.wb.active] {
            let Some(p) = parse_ref(k) else { continue };
            if b.contains(p.row as usize - 1, p.col as usize) && !matches!(v, Value::Empty) {
                all += 1;
                if let Value::Number(x) = v {
                    sum += x;
                    n += 1;
                }
            }
        }
        self.counted.set(Some((now, (sum, n, all))));
        (sum, n, all)
    }

    /// The numbers, names and looks a chart draws.
    pub fn chart_data(&mut self, ch: &Chart) -> Drawing {
        let home = self.wb.active;
        let look = ch.laid(self.wb.sheets[home].rows);
        let read = ch.look().is_some();
        // The sheet of some cells; those another file has, or none, are as this one keeps them.
        let sheet = |d: &Doc, on: &str| {
            let on = if on.is_empty() && !read { ch.source.as_str() } else { on };
            if on.is_empty() { Some(home) } else { d.wb.sheets.iter().position(|s| s.name.eq_ignore_ascii_case(on)) }
        };
        let mut out = Drawing { stacked: look.stacked, shares: look.shares, legend: look.legend, ..Drawing::default() };
        let round = ch.kind == "pie";
        for (i, l) in look.lines.iter().enumerate() {
            let kept = ch.drawn.series.get(i);
            let values = match l.numbers.as_ref().and_then(|c| Some((sheet(self, &c.0)?, c.1))) {
                Some((at, (a, b))) => {
                    let used = self.wb.sheets[at].used_extent().0.max(a.row);
                    along((a, Pos { row: b.row.min(used), ..b }), false).into_iter().map(|p| if let Some(Value::Number(n)) = self.values.get(at).and_then(|v| v.get(&ref_name(p))) { Some(*n) } else { None }).collect()
                }
                None => kept.map(|k| k.1.clone()).unwrap_or_default(),
            };
            let name = match l.name.as_ref().and_then(|c| Some((sheet(self, &c.0)?, c.1))) {
                Some((at, c)) => along(c, false).into_iter().map(|p| self.text(at, &ref_name(p))).filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" "),
                None => kept.map(|k| k.0.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| (i + 1).to_string()),
            };
            out.series.push(lite_ui::plot::Series { name, values });
            out.kinds.push(crate::view::kind_of(&l.kind, look.hole));
            out.second.push(l.second);
            out.mute.push(l.mute);
            out.joined.push(l.joined);
            if l.kind == "scatter" {
                // Where there are words the points stand one after the other.
                let there: Vec<Option<f64>> = match l.places.as_ref().and_then(|c| Some((sheet(self, &c.0)?, c.1))) {
                    Some((at, c)) => along(c, false).into_iter().map(|p| if let Some(Value::Number(n)) = self.values.get(at).and_then(|v| v.get(&ref_name(p))) { Some(*n) } else { None }).collect(),
                    None => ch.drawn.names.iter().map(|n| n.trim().parse().ok()).collect(),
                };
                out.xs.push(there.into_iter().enumerate().map(|(i, v)| v.unwrap_or(i as f64 + 1.0)).collect());
            }
            if !round {
                out.colors.push(crate::view::hex(&l.color));
            }
        }
        let n = out.series.iter().map(|s| s.values.len()).max().unwrap_or(0);
        if look.shares {
            lite_ui::plot::shares(&mut out.series);
        }
        if let Some(l) = look.lines.first().filter(|_| round) {
            out.colors = (0..n).map(|i| crate::view::hex(&l.points.get(&(i as u32)).cloned())).collect();
        }
        let places = look.lines.iter().find_map(|l| l.places.as_ref()).and_then(|c| Some((sheet(self, &c.0)?, c.1)));
        out.names = places.map(|(at, c)| along(c, true).into_iter().take(n).map(|p| self.text(at, &ref_name(p))).collect()).unwrap_or_else(|| ch.drawn.names.iter().take(n).cloned().collect());
        out.names.extend((out.names.len()..n).map(|i| (i + 1).to_string()));
        out.kind = crate::view::kind_of(&ch.kind, look.hole);
        out.across = look.across;
        out.along = look.along;
        // A page is read from the top down, bars go from the bottom up.
        out.flip = (ch.kind == "bar") != look.reversed;
        out.up = look.up.into_iter().map(|a| lite_ui::plot::Axis { title: a.title, ends: a.ends }).collect();
        out.says = match look.says.as_str() {
            "value" => lite_ui::plot::Says::Value,
            "percent" => lite_ui::plot::Says::Percent,
            _ => lite_ui::plot::Says::Nothing,
        };
        out
    }
}

/// A chart ready to be drawn.
#[derive(Default)]
pub struct Drawing {
    pub kind: lite_ui::plot::Kind,
    pub kinds: Vec<lite_ui::plot::Kind>,
    pub names: Vec<String>,
    pub series: Vec<lite_ui::plot::Series>,
    pub colors: Vec<Option<lite_ui::tiny_skia::Color>>,
    pub stacked: bool,
    pub shares: bool,
    pub legend: bool,
    pub across: String,
    pub up: Vec<lite_ui::plot::Axis>,
    pub second: Vec<bool>,
    pub says: lite_ui::plot::Says,
    pub mute: Vec<bool>,
    pub joined: Vec<bool>,
    pub xs: Vec<Vec<f64>>,
    pub along: (Option<f64>, Option<f64>),
    pub flip: bool,
}

impl Drawing {
    pub fn plot<'a>(&'a self, title: &'a str) -> lite_ui::plot::Plot<'a> {
        lite_ui::plot::Plot { kind: self.kind, title, categories: &self.names, series: &self.series, colors: &self.colors, stacked: self.stacked, legend: self.legend, kinds: &self.kinds, across: &self.across, up: &self.up, second: &self.second, says: self.says, mute: &self.mute, joined: &self.joined, xs: &self.xs, along: self.along, flip: self.flip }
    }
}

/// A format a typed number brings along (`10%`, `€ 5`) shows it as typed already.
fn implied(_raw: &str) -> Option<lite_calc_core::numfmt::NumFormat> {
    None
}

pub fn corners(b: Block) -> (Pos, Pos) {
    (Pos { row: b.r0 as u32 + 1, col: b.c0 as u32 }, Pos { row: b.r1 as u32 + 1, col: b.c1 as u32 })
}

/// `B2`, or `B2:D9`.
pub fn block_name(b: Block) -> String {
    if b.is_cell() {
        key(b.r0, b.c0)
    } else {
        format!("{}:{}", key(b.r0, b.c0), key(b.r1, b.c1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(r: usize, c: usize) -> Block {
        Block { r0: r, c0: c, r1: r, c1: c }
    }

    fn doc() -> Doc {
        let mut d = Doc::new(Workbook::default(), "t", Locale::of("it", "VERO", "FALSO"));
        let cells = [(0, 0, "Item"), (0, 1, "Price"), (1, 0, "Tea"), (1, 1, "4.50"), (2, 0, "Rice"), (2, 1, "2"), (3, 1, "=SUM(B2:B3)")];
        d.set_cells(cells.iter().map(|(r, c, v)| (*r, *c, Some(v.to_string()))).collect(), at(0, 0));
        d
    }

    #[test]
    fn edits_compute_and_undo() {
        let mut d = doc();
        assert_eq!(d.shown(3, 1).text, "6,5");
        d.set_cells(vec![(2, 1, Some("10".into()))], at(2, 1));
        assert_eq!((d.shown(3, 1).text.as_str(), d.shown(3, 1).align), ("14,5", 2));
        d.format(Block { r0: 1, c0: 1, r1: 3, c1: 1 }, &FormatPatch { b: Some(true), ..Default::default() });
        assert!(d.look(3, 1).b);
        assert_eq!(d.step(true), Some(Block { r0: 1, c0: 1, r1: 3, c1: 1 }));
        assert!(!d.look(3, 1).b);
        d.step(true);
        assert_eq!(d.shown(3, 1).text, "6,5");
        d.step(false);
        assert_eq!(d.shown(3, 1).text, "14,5");
        d.book(at(0, 0), |w| w.add_sheet(Some("Two"), None)).unwrap();
        assert_eq!(d.wb.sheets.len(), 2);
        d.step(true);
        assert_eq!(d.wb.sheets.len(), 1);
        while d.step(true).is_some() {}
        assert!(!d.dirty() && d.sheet().cells.is_empty());
    }

    #[test]
    fn values_without_formulas_match_a_full_pass() {
        let mut d = Doc::new(Workbook::default(), "t", Locale::of("en", "TRUE", "FALSE"));
        for (i, v) in ["12", "'12", "TRUE", "text", "10%", "€ 5", " x "].iter().enumerate() {
            d.set_cells(vec![(i, 0, Some(v.to_string()))], at(i, 0));
        }
        assert_eq!(d.values, d.wb.evaluate());
    }

    #[test]
    fn a_dragged_corner_fills() {
        let mut d = doc();
        let raw = |d: &Doc, r, c| d.raw(r, c).to_string();
        d.set_cells(vec![(0, 5, Some("1".into())), (1, 5, Some("3".into())), (0, 6, Some("=F1*2".into())), (1, 6, Some("=F2*2".into()))], at(0, 5));
        let from = Block { r0: 0, c0: 5, r1: 1, c1: 6 };
        assert!(d.fill(from, Block { r1: 4, ..from }, false, &[3u32].into(), &[]));
        assert_eq!((raw(&d, 2, 5), raw(&d, 3, 5), raw(&d, 4, 5)), (String::new(), "5".into(), "7".into()), "a hidden row is left alone");
        assert_eq!((raw(&d, 3, 6), raw(&d, 4, 6)), ("=F4*2".into(), "=F5*2".into()));
        assert_eq!(d.value(4, 6), Some(&Value::Number(14.0)));
        // One step to undo; and to the left.
        d.step(true);
        assert_eq!(raw(&d, 4, 5), "");
        let one = Block { r0: 1, c0: 5, r1: 1, c1: 5 };
        assert!(d.fill(one, Block { c0: 3, ..one }, true, &Default::default(), &[]));
        assert_eq!((raw(&d, 1, 4), raw(&d, 1, 3)), ("2".into(), "1".into()));
    }

    #[test]
    fn moves_and_tables() {
        let d = doc();
        assert_eq!(d.table_around(1, 1), Block { r0: 0, c0: 0, r1: 3, c1: 1 });
        assert_eq!(d.jump((0, 1), 1, 0), (3, 1));
        assert_eq!(d.jump((3, 1), 1, 0), (99, 1));
        assert_eq!(d.jump((99, 0), -1, 0), (2, 0));
        assert_eq!(d.totals(Block { r0: 1, c0: 0, r1: 3, c1: 1 }), (13.0, 3, 5));
    }

    #[test]
    fn a_changed_cell_and_a_format_leave_the_rest() {
        for f in [Format::Xlsx, Format::Ods] {
            let d = doc();
            let mut parts = keep::parts(&d.snap().encode(f).unwrap().bytes).unwrap();
            // Something this app does not know.
            let (part, tag) = if f == Format::Xlsx { ("xl/worksheets/sheet1.xml", "</worksheet>") } else { ("content.xml", "</office:spreadsheet>") };
            let extra = if f == Format::Xlsx { "<conditionalFormatting sqref=\"A1\"/>" } else { "<table:content-validations><table:content-validation table:name=\"v\"/></table:content-validations>" };
            let s = String::from_utf8(parts[part].clone()).unwrap().replace(tag, &format!("{extra}{tag}"));
            parts.insert(part.into(), s.into_bytes());
            let l = load("a", keep::write_package(&parts).unwrap()).unwrap();
            let mut d = Doc::opened(l, None, "a", Locale::of("en", "TRUE", "FALSE"));
            assert!(!d.dirty());
            d.set_cells(vec![(1, 1, Some("5".into())), (8, 3, Some("new".into()))], at(1, 1));
            let w = d.snap().encode(f).unwrap();
            assert_eq!(w.lost, vec![], "{f:?}");
            let b = w.bytes;
            assert!(String::from_utf8_lossy(&keep::parts(&b).unwrap()[part]).contains(extra));
            let back = Doc::opened(load("a", b).unwrap(), None, "a", Locale::of("en", "TRUE", "FALSE"));
            assert_eq!(back.wb.sheets[0].cells, d.wb.sheets[0].cells);
            d.format(at(0, 0), &FormatPatch { b: Some(true), ..Default::default() });
            let w = d.snap().encode(f).unwrap();
            assert!(w.lost.is_empty() && String::from_utf8_lossy(&keep::parts(&w.bytes).unwrap()[part]).contains(extra), "{f:?}");
        }
    }

    /// Excel calls a file with broken syntax in it damaged.
    #[test]
    fn a_broken_formula_goes_into_an_xlsx_as_text() {
        for f in [Format::Ods, Format::Xlsx] {
            let mut d = Doc::opened(load("a", doc().snap().encode(f).unwrap().bytes).unwrap(), None, "a", Locale::of("en", "TRUE", "FALSE"));
            d.set_cells(vec![(0, 4, Some("=SUM(A1:".into())), (1, 4, Some("=1+1".into()))], at(0, 4));
            let w = d.snap().encode(f).unwrap();
            assert_eq!(w.lost, vec![], "{f:?}");
            let back = load("a", w.bytes).unwrap().wb;
            assert_eq!(back.sheets[0].cells["E2"], "=1+1");
            assert_eq!(back.sheets[0].cells["E1"].starts_with('\''), f == Format::Xlsx, "{}", back.sheets[0].cells["E1"]);
        }
    }

    #[test]
    fn a_formula_of_several_values_fills_their_cells() {
        for f in [Format::Ods, Format::Xlsx] {
            let mut d = Doc::opened(load("a", doc().snap().encode(f).unwrap().bytes).unwrap(), None, "a", Locale::of("en", "TRUE", "FALSE"));
            let shown = |d: &mut Doc| (0..4).map(|r| d.shown(r, 4).text.clone()).collect::<Vec<_>>();
            d.set_cells(vec![(0, 4, Some("=SORT(A1:A3)".into()))], at(0, 4));
            assert_eq!(shown(&mut d), ["Item", "Rice", "Tea", ""]);
            d.set_cells(vec![(1, 0, Some("Zest".into()))], at(1, 0));
            assert_eq!(shown(&mut d), ["Item", "Rice", "Zest", ""]);
            // Again with fewer, and back.
            d.set_cells(vec![(0, 4, Some("=SORT(A2:A3)".into()))], at(0, 4));
            assert_eq!(shown(&mut d), ["Rice", "Zest", "", ""]);
            d.step(true);
            assert_eq!(shown(&mut d), ["Item", "Rice", "Zest", ""]);
            let w = d.snap().encode(f).unwrap();
            assert_eq!(w.lost, vec![], "{f:?}");
            let mut back = Doc::opened(load("a", w.bytes).unwrap(), None, "a", Locale::of("en", "TRUE", "FALSE"));
            assert_eq!(shown(&mut back), ["Item", "Rice", "Zest", ""]);
            back.set_cells(vec![(1, 0, Some("Basil".into()))], at(1, 0));
            assert_eq!(shown(&mut back), ["Basil", "Item", "Rice", ""], "{f:?}");
            // Nothing is written over.
            d.set_cells(vec![(1, 5, Some("mine".into()))], at(1, 5));
            d.set_cells(vec![(0, 5, Some("=SORT(A1:A3)".into()))], at(0, 5));
            assert_eq!((d.shown(1, 5).text.as_str(), d.raw(2, 5)), ("mine", ""));
        }
    }

    #[test]
    fn letters_that_look_as_their_cell_go_on_doing_so() {
        let mut d = doc();
        d.format(at(1, 0), &FormatPatch { i: Some(true), ..Default::default() });
        let mut p = keep::parts(&full(&d.wb, None, Format::Xlsx).unwrap()).unwrap();
        let part = p.iter().find(|(_, b)| String::from_utf8_lossy(b).contains("Tea</t>")).unwrap().0.clone();
        let s = String::from_utf8(p[&part].clone()).unwrap();
        let t = s.replacen("Tea</t>", "Tea</t></r>", 1);
        let a = t[..t.find("Tea</t>").unwrap()].rfind("<t").unwrap();
        let look = lite_calc_core::xlsx::default_font(std::str::from_utf8(&p["xl/styles.xml"]).unwrap()).unwrap_or((workbook::FONT.0.into(), workbook::FONT.1));
        let t = format!("{}<r><rPr><i/><sz val=\"{}\"/><rFont val=\"{}\"/></rPr>{}", &t[..a], look.1, look.0, &t[a..]);
        p.insert(part, t.into_bytes());
        let mut e = Doc::opened(load("a.xlsx", keep::write_package(&p).unwrap()).unwrap(), None, "a", d.loc);
        e.format(at(1, 0), &FormatPatch { b: Some(true), ..Default::default() });
        let w = e.snap().encode(Format::Xlsx).unwrap();
        assert!(w.lost.is_empty());
        let back = load("a.xlsx", w.bytes).unwrap().wb;
        assert!(back.sheets[0].letters("A2").is_none() && back.sheets[0].look("A2").is_some_and(|f| f.b && f.i));

        let mut p = keep::parts(&full(&d.wb, None, Format::Ods).unwrap()).unwrap();
        let s = String::from_utf8(p["content.xml"].clone()).unwrap();
        let s = s.replacen("</office:automatic-styles>", "<style:style style:name=\"TT\" style:family=\"text\"><style:text-properties fo:font-style=\"italic\"/></style:style></office:automatic-styles>", 1);
        let t = s.replacen("<text:p>Tea</text:p>", "<text:p><text:span text:style-name=\"TT\">Tea</text:span></text:p>", 1);
        assert_ne!(s, t);
        p.insert("content.xml".into(), t.into_bytes());
        let mut e = Doc::opened(load("a.ods", keep::write_package(&p).unwrap()).unwrap(), None, "a", d.loc);
        e.format(at(1, 0), &FormatPatch { i: Some(false), ..Default::default() });
        let w = e.snap().encode(Format::Ods).unwrap();
        assert!(w.lost.is_empty());
        let back = load("a.ods", w.bytes).unwrap().wb;
        assert!(back.sheets[0].letters("A2").is_none() && back.sheets[0].look("A2").is_none_or(|f| !f.i));
    }

    /// Cells an array formula leaves empty fill again when it comes to more.
    /// `wb` as a file with one of its parts changed.
    fn patched(wb: &Workbook, format: Format, part: &str, f: impl Fn(String) -> String) -> Loaded {
        let mut p = keep::parts(&full(wb, None, format).unwrap()).unwrap();
        let text = String::from_utf8(p[part].clone()).unwrap();
        let new = f(text.clone());
        assert_ne!(text, new);
        p.insert(part.into(), new.into_bytes());
        load("a", keep::write_package(&p).unwrap()).unwrap()
    }

    #[test]
    fn a_database_range_is_the_same_cells_from_everywhere() {
        let mut wb = Workbook::default();
        for (k, v) in [("A1", "n"), ("A2", "2"), ("A3", "3"), ("C5", "=SUM(A1:A3)")] {
            wb.sheets[0].cells.insert(k.into(), v.into());
        }
        wb.sheets[0].name = "S".into();
        let list = "<table:database-ranges><table:database-range table:name=\"sales\" table:target-range-address=\"S.A1:S.A3\"/></table:database-ranges></office:spreadsheet>";
        let mut l = patched(&wb, Format::Ods, "content.xml", |t| t.replace("</office:spreadsheet>", list));
        assert_eq!(l.wb.names.iter().find(|n| n.name == "sales").map(|n| n.body.as_str()), Some("S!$A$1:$A$3"));
        l.wb.sheets[0].cells.insert("C5".into(), "=SUM(sales)".into());
        assert_eq!(l.wb.evaluate()[0]["C5"], Value::Number(5.0));
    }

    #[test]
    fn a_list_without_room_stays_one_in_the_file() {
        let mut wb = Workbook::default();
        for (k, v) in [("A1", "3"), ("A2", "1"), ("C1", "=SORT(A1:A2)"), ("C2", "7")] {
            wb.sheets[0].cells.insert(k.into(), v.into());
        }
        wb.sheets[0].arrayed(vec![(parse_ref("C1").unwrap(), 1, 1)]);
        let mut p = keep::parts(&full(&wb, None, Format::Xlsx).unwrap()).unwrap();
        let sheet = "xl/worksheets/sheet1.xml";
        let text = String::from_utf8(p[sheet].clone()).unwrap();
        let i = text.find("<c r=\"C1\"").unwrap();
        let end = i + text[i..].find("</c>").unwrap() + 4;
        p.insert(sheet.into(), format!("{}<c r=\"C1\" t=\"e\" cm=\"1\" vm=\"1\"><f t=\"array\" ref=\"C1\">_xlfn._xlws.SORT(A1:A2)</f><v>#VALUE!</v></c>{}", &text[..i], &text[end..]).into_bytes());
        let main = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
        let rich = "http://schemas.microsoft.com/office/spreadsheetml/2017/richdata";
        for (name, text) in [
            ("xl/metadata.xml", format!("<metadata xmlns=\"{main}\" xmlns:xlrd=\"{rich}\"><metadataTypes><metadataType name=\"XLDAPR\"/><metadataType name=\"XLRICHVALUE\"/></metadataTypes><futureMetadata name=\"XLRICHVALUE\"><bk><extLst><ext uri=\"x\"><xlrd:rvb i=\"0\"/></ext></extLst></bk></futureMetadata><cellMetadata><bk><rc t=\"1\" v=\"0\"/></bk></cellMetadata><valueMetadata><bk><rc t=\"2\" v=\"0\"/></bk></valueMetadata></metadata>")),
            ("xl/richData/rdrichvalue.xml", format!("<rvData xmlns=\"{rich}\"><rv s=\"0\"><v>0</v><v>8</v></rv></rvData>")),
            ("xl/richData/rdrichvaluestructure.xml", format!("<rvStructures xmlns=\"{rich}\"><s t=\"_error\"><k n=\"colOffset\"/><k n=\"errorType\"/></s></rvStructures>")),
        ] {
            p.insert(name.into(), text.into_bytes());
        }
        let mut d = Doc::opened(load("a", keep::write_package(&p).unwrap()).unwrap(), None, "a", Locale::of("en", "TRUE", "FALSE"));
        assert_eq!(d.values[0]["C1"].to_text(), "#SPILL!");
        d.set_cells(vec![(0, 0, Some("5".into()))], at(0, 0));
        let cell = |d: &Doc| {
            let w = d.snap().encode(Format::Xlsx).unwrap();
            assert!(w.lost.is_empty(), "{:?}", w.lost);
            let t = String::from_utf8(keep::parts(&w.bytes).unwrap()[sheet].clone()).unwrap();
            let i = t.find("<c r=\"C1\"").unwrap();
            t[i..i + t[i..].find("</c>").unwrap()].to_string()
        };
        let c = cell(&d);
        assert!(c.contains("cm=\"1\" vm=\"1\"") && c.contains("#VALUE!"), "{c}");
        // One value needs no more room.
        d.set_cells(vec![(0, 2, Some("=SORT(A1:A1)".into()))], at(0, 2));
        let c = cell(&d);
        assert!(!c.contains("vm=") && c.contains("<v>5</v>"), "{c}");
    }

    #[test]
    fn a_filter_goes_by_what_shows_where_that_counts() {
        let mut wb = Workbook { as_shown: true, ..Default::default() };
        let s = &mut wb.sheets[0];
        for (k, v) in [("A1", "n"), ("A2", "8.0689"), ("A3", "3"), ("A4", "8.2")] {
            s.cells.insert(k.into(), v.into());
            s.formats.insert(k.into(), workbook::CellFormat { num: lite_calc_core::numfmt::NumFormat::from_code("0"), ..Default::default() }.into());
        }
        for format in [Format::Ods, Format::Xlsx] {
            let mut d = Doc::opened(load("a", full(&wb, None, format).unwrap()).unwrap(), None, "a", Locale::of("en", "TRUE", "FALSE"));
            d.change(at(0, 0), |s| s.filter = Some(Filter { range: "A1:A4".into(), columns: [("A".to_string(), workbook::FilterCol { values: Some(vec!["8".into()]), ..Default::default() })].into() }));
            let w = d.snap().encode(format).unwrap();
            assert!(w.lost.is_empty(), "{format:?} {:?}", w.lost);
            let e = Doc::opened(load("a", w.bytes).unwrap(), None, "a", d.loc);
            assert_eq!(e.wb.sheets[0].filter.as_ref().unwrap().columns["A"].values, Some(vec!["8".to_string()]), "{format:?}");
            assert_eq!(workbook::unseen_rows(&e.wb.sheets[0], &e.values[0]), [3].into(), "{format:?}");
        }
    }

    #[test]
    fn a_new_height_leaves_a_row_hidden_with_the_others() {
        let mut wb = Workbook::default();
        wb.sheets[0].cells.insert("A1".into(), "x".into());
        let l = patched(&wb, Format::Xlsx, "xl/worksheets/sheet1.xml", |t| t.replace("<sheetFormatPr ", "<sheetFormatPr zeroHeight=\"1\" "));
        let mut d = Doc::opened(l, None, "a", Locale::of("en", "TRUE", "FALSE"));
        assert!(d.wb.sheets[0].hidden_rows.contains(&2) && !d.wb.sheets[0].hidden_rows.contains(&1));
        d.change(at(0, 0), |s| { s.row_heights.insert("2".into(), 47); });
        let w = d.snap().encode(Format::Xlsx).unwrap();
        assert!(w.lost.is_empty(), "{:?}", w.lost);
        let back = load("a", w.bytes).unwrap().wb;
        assert!(back.sheets[0].hidden_rows.contains(&2) && back.sheets[0].row_heights["2"] == 47);
    }

    #[test]
    fn what_a_formula_leaves_empty_stays_its_own() {
        for format in [Format::Xlsx, Format::Ods] {
            let mut wb = Workbook::default();
            for (k, v) in [("A1", "2"), ("A2", "5"), ("A3", "8"), ("C1", "4"), ("B1", "=IF(A1:A3>C1,A1:A3,\"\")")] {
                wb.sheets[0].cells.insert(k.into(), v.into());
            }
            wb.sheets[0].arrayed(vec![(parse_ref("B1").unwrap(), 3, 1)]);
            let d = Doc::new(wb, "x", Locale::of("en", "TRUE", "FALSE"));
            let mut e = Doc::opened(load("a", d.snap().encode(format).unwrap().bytes).unwrap(), None, "a", d.loc);
            let now = |e: &Doc| (1..=3).map(|r| e.values[0].get(&format!("B{r}")).map_or(String::new(), Value::to_text)).collect::<Vec<_>>();
            assert_eq!(now(&e), ["", "5", "8"], "{format:?}");
            for (c1, want) in [("1", ["2", "5", "8"]), ("6", ["", "", "8"])] {
                e.set_cells(vec![(0, 2, Some(c1.into()))], at(0, 2));
                assert_eq!(now(&e), want, "{format:?}");
                let w = e.snap().encode(format).unwrap();
                assert!(w.lost.is_empty(), "{format:?} {:?}", w.lost);
                assert_eq!(now(&Doc::opened(load("a", w.bytes).unwrap(), None, "a", d.loc)), want, "{format:?}");
            }
            // One of its cells typed over while the others come to nothing.
            e.set_cells(vec![(0, 2, Some("9".into())), (1, 1, Some("10%".into()))], at(0, 2));
            assert_eq!(now(&e), ["", "0.1", ""], "{format:?}");
            assert!(e.snap().encode(format).unwrap().lost.is_empty(), "{format:?}");
        }
    }

    #[test]
    fn charts_stay_in_both_formats() {
        for f in [Format::Ods, Format::Xlsx] {
            let mut d = doc();
            d.change(at(0, 0), |s| s.charts.push(Chart { id: "c".into(), range: "A1:B3".into(), title: "T".into(), anchor: "D2".into(), ..Default::default() }));
            let l = load("a", d.snap().encode(f).unwrap().bytes).unwrap();
            assert_eq!((l.wb.sheets[0].charts[0].range.as_str(), l.wb.sheets[0].charts[0].title.as_str()), ("A1:B3", "T"));
            // A cell changed next to it is still a small change.
            let mut e = Doc::opened(l, None, "a", d.loc);
            e.set_cells(vec![(1, 1, Some("9".into()))], at(1, 1));
            assert_eq!(e.snap().encode(f).unwrap().lost, vec![], "{f:?}");
        }
    }

    #[test]
    fn a_sheet_that_is_all_chart_stays_one() {
        let mut d = doc();
        let mut s = workbook::Sheet::named("Chart");
        s.charts.push(Chart { id: "c".into(), range: "A1:B3".into(), source: d.wb.sheets[0].name.clone(), title: "T".into(), anchor: "A1".into(), ..Default::default() });
        d.wb.sheets.push(s);
        let mut p = keep::parts(&full(&d.wb, None, Format::Xlsx).unwrap()).unwrap();
        let path = crate::splice::xlsx::sheets(&p)[1].1.clone();
        let own = String::from_utf8(p[&path].clone()).unwrap();
        let a = own.find("<drawing ").unwrap();
        let drawing = &own[a..a + own[a..].find("/>").unwrap() + 2];
        p.insert(path.clone(), format!("<chartsheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><sheetViews><sheetView workbookViewId=\"0\"/></sheetViews>{drawing}</chartsheet>").into_bytes());
        let name = p.keys().find(|k| k.starts_with("xl/drawings/drawing")).unwrap().clone();
        let s = String::from_utf8(p[&name].clone()).unwrap().replace("oneCellAnchor", "absoluteAnchor");
        let (b, e) = (s.find("<xdr:from>").unwrap(), s.find("</xdr:from>").unwrap() + "</xdr:from>".len());
        p.insert(name, format!("{}<xdr:pos x=\"0\" y=\"0\"/>{}", &s[..b], &s[e..]).into_bytes());
        let mut e = Doc::opened(load("a.xlsx", keep::write_package(&p).unwrap()).unwrap(), None, "a", d.loc);
        assert_eq!((e.wb.sheets.len(), e.wb.sheets[1].charts.len()), (2, 1));
        // A change elsewhere, and of the chart itself, leave it what it is.
        e.wb.active = 0;
        e.set_cells(vec![(1, 1, Some("9".into()))], at(1, 1));
        e.wb.active = 1;
        e.change(at(0, 0), |s| s.charts[0].title = "New".into());
        let w = e.snap().encode(Format::Xlsx).unwrap();
        let q = keep::parts(&w.bytes).unwrap();
        assert!(w.lost.is_empty() && String::from_utf8_lossy(&q[&path]).contains("<chartsheet"), "{:?}", w.lost);
        assert_eq!(load("a.xlsx", w.bytes).unwrap().wb.sheets[1].charts[0].title, "New");
        // With something in a cell it is a sheet like the others.
        e.set_cells(vec![(8, 1, Some("7".into()))], at(8, 1));
        let w = e.snap().encode(Format::Xlsx).unwrap();
        assert!(w.lost.is_empty() && !keep::parts(&w.bytes).unwrap().contains_key(&path), "{:?}", w.lost);
        let l = load("a.xlsx", w.bytes).unwrap();
        assert_eq!((l.wb.sheets[1].cells["B9"].as_str(), l.wb.sheets[1].charts[0].title.as_str(), l.wb.sheets[1].name.as_str()), ("7", "New", "Chart"));
    }

    #[test]
    fn csv_says_what_it_drops() {
        let d = doc();
        assert_eq!(d.format_loses(Format::Csv), vec![Lost::Formulas]);
        let b = d.snap().encode(Format::Csv).unwrap().bytes;
        assert_eq!(String::from_utf8(b).unwrap(), "Item,Price\nTea,4.5\nRice,2\n,6.5\n");
        assert!(d.format_loses(Format::Ods).is_empty());
    }

    #[test]
    fn everything_set_comes_back_from_both_formats() {
        let sheet = |name: &str| -> workbook::Sheet {
            serde_json::from_value(serde_json::json!({
                "name": name, "rows": 100, "cols": 26,
                "cells": { "A1": "Name", "B1": "Sum", "C1": "Day", "A2": "  two  spaces & <b>", "B2": "-12.5", "C2": "2026-12-21", "A3": "line\nbreak", "B3": "=ROUND(B2*2,1)&\"x\"", "C3": "'007", "A4": "TRUE", "B4": "=SUM(B2:B2)", "D9": "é€😀" },
                "formats": {
                    "A1": { "b": true, "i": true, "u": true, "s": true, "color": "#112233", "fill": "#ffeedd", "align": "center", "valign": "middle", "wrap": true },
                    "B2": { "num": { "kind": "currency", "decimals": 3, "thousands": true, "symbol": "€" }, "align": "right", "valign": "top" },
                    "C2": { "num": { "kind": "date" } }, "B4": { "num": { "kind": "percent", "decimals": 1 } },
                    "H20": { "fill": "#00ff00", "border": { "top": "thin", "right": "medium", "bottom": "thick", "left": "dashed" } }
                },
                "col_widths": { "0": 173, "1": 91 }, "row_heights": { "2": 47 },
                "freeze": { "rows": 1, "cols": 2 },
                "charts": [{ "id": "c1", "kind": "line", "range": "A1:B4", "title": "L & R", "anchor": "E5", "width": 333, "height": 222, "header": true, "labels": false }],
                "filter": { "range": "A1:C4", "columns": { "B": { "condition": ">1" }, "A": { "values": ["Name", "TRUE"] } } }
            })).unwrap()
        };
        let mut wb = Workbook { sheets: vec![sheet("One"), sheet("It's 2")], ..Default::default() };
        wb.active = 1;
        wb.sheets[0].merge(parse_ref("A1").unwrap(), parse_ref("B1").unwrap());
        wb.sheets[0].merge(parse_ref("C3").unwrap(), parse_ref("D9").unwrap());
        for f in [Format::Ods, Format::Xlsx] {
            let d = Doc::new(wb.clone(), "x", Locale::of("en", "TRUE", "FALSE"));
            let l = load(&format!("x.{}", f.ext()), d.snap().encode(f).unwrap().bytes).unwrap();
            for (a, b) in d.wb.sheets.iter().zip(&l.wb.sheets) {
                assert_eq!(a.merged, b.merged, "{f:?}");
                let (a, b) = (serde_json::to_value(a).unwrap(), serde_json::to_value(b).unwrap());
                for (k, v) in a.as_object().unwrap() {
                    assert_eq!(&b[k], v, "{f:?} {k}");
                }
            }
            assert_eq!((l.wb.sheets.len(), l.wb.active), (2, 1));
        }
    }

    type Change = (&'static str, fn(&mut Doc) -> bool);

    /// Edits as one makes them, each on the file as opened.
    fn edits() -> Vec<Change> {
        /// The first cell that holds a word or a number (`formula`: a formula).
        fn cell(d: &Doc, formula: bool) -> Option<(usize, usize)> {
            d.sheet().cells.iter().find(|(_, v)| v.starts_with('=') == formula).and_then(|(k, _)| parse_ref(k)).map(|p| (p.row as usize - 1, p.col as usize))
        }
        fn look(d: &mut Doc, p: FormatPatch) -> bool {
            let Some((r, c)) = cell(d, false) else { return false };
            d.format(Block { r0: r, c0: c, r1: r + 1, c1: c + 1 }, &p);
            true
        }
        fn first(d: &Doc) -> Block {
            let (r, c) = cell(d, false).unwrap_or((0, 0));
            d.table_around(r, c)
        }
        vec![
            ("text", |d| cell(d, false).is_some_and(|(r, c)| d.set_cells(vec![(r, c, Some("Lite & <corpus>".into()))], at(r, c)))),
            ("number", |d| cell(d, false).is_some_and(|(r, c)| d.set_cells(vec![(r, c, Some("1234.5".into())), (r + 1, c + 1, Some("10%".into()))], at(r, c)))),
            ("formula", |d| cell(d, true).is_some_and(|(r, c)| d.set_cells(vec![(r, c, Some("=1+2".into()))], at(r, c)))),
            ("empty", |d| cell(d, false).is_some_and(|(r, c)| d.set_cells(vec![(r, c, None)], at(r, c)))),
            ("beyond", |d| d.set_cells(vec![(97, 20, Some("far".into())), (0, 21, Some("=SUM(A1:A9)".into()))], at(97, 20))),
            ("bold", |d| look(d, FormatPatch { b: Some(true), ..Default::default() })),
            ("look", |d| look(d, FormatPatch { color: Some(Some("#336699".into())), fill: Some(Some("#ffeecc".into())), align: Some(Some("center".into())), wrap: Some(true), border: Some(("all".into(), "thin".into())), num: Some(workbook::num_format_from("number", Some(3), Some(true), None).flatten()), ..Default::default() })),
            ("code", |d| look(d, FormatPatch { num: Some(lite_calc_core::numfmt::NumFormat::from_code("_($* #,##0.00_);[Red]_($* \\(#,##0.00\\);_($* \"-\"??_);_(@_)")), ..Default::default() })),
            ("fraction", |d| look(d, FormatPatch { num: Some(lite_calc_core::numfmt::NumFormat::from_code("[<100]# ??/??;0.00E+00")), ..Default::default() })),
            ("plain", |d| look(d, FormatPatch { clear: true, ..Default::default() })),
            ("font", |d| look(d, FormatPatch { size: Some(Some(17.5)), font: Some(Some("Lite & Serif".into())), turn: Some(-90), indent: Some(2), ..Default::default() })),
            ("hide", |d| { d.change(at(0, 0), |s| { let on = !s.hidden_rows.remove(&2); if on { s.hidden_rows.insert(2); } if !s.hidden_cols.remove(&1) { s.hidden_cols.insert(1); } s.hidden_rows.insert(90); }); true }),
            ("sizes", |d| { d.change(at(0, 0), |s| { s.col_widths.insert("1".into(), 173); s.row_heights.insert("2".into(), 47); }); true }),
            ("freeze", |d| { let f = d.sheet().freeze; d.change(at(0, 0), |s| s.freeze = if f.rows == 1 { Freeze::default() } else { Freeze { rows: 1, cols: 1 } }); true }),
            ("filter", |d| {
                let b = first(d);
                if d.sheet().filter.is_some() || b.r1 == b.r0 { return false }
                let (letter, shown) = (engine::col_name(b.c0 as u32), workbook::filter_text(d.values[d.wb.active].get(&key(b.r1, b.c0))));
                let range = block_name(b);
                d.change(b, |s| s.filter = Some(Filter { range, columns: [(letter, workbook::FilterCol { values: Some(vec![shown]), ..Default::default() })].into() }));
                true
            }),
            ("unfilter", |d| { let had = d.sheet().filter.is_some(); d.change(at(0, 0), |s| { s.unhide_filtered(); s.filter = None }); had }),
            ("sort", |d| {
                let b = first(d);
                if b.r1 < b.r0 + 2 { return false }
                let (lo, hi) = corners(b);
                let i = d.wb.active;
                let v = d.values[i].clone();
                d.book(b, |w| { workbook::sort_range(&mut w.sheets[i], &v, lo, hi, &[(lo.col, true)], true).map(|_| ()) }).is_ok()
            }),
            ("addsheet", |d| d.book(at(0, 0), |w| { let i = w.add_sheet(Some("Lite new"), Some(0))?; w.sheets[i].cells.insert("B2".into(), "5".into()); w.sheets[i].formats.insert("B2".into(), CellFormat { b: true, ..Default::default() }.into()); Ok(()) }).is_ok()),
            ("rename", |d| d.book(at(0, 0), |w| w.rename_sheet(0, "Lite's name")).is_ok()),
            ("delsheet", |d| d.wb.sheets.len() > 1 && d.book(at(0, 0), |w| w.delete_sheet(0)).is_ok()),
            ("copysheet", |d| d.book(at(0, 0), |w| w.duplicate_sheet(0, None)).is_ok()),
            ("movesheet", |d| d.wb.sheets.len() > 1 && d.book(at(0, 0), |w| w.move_sheet(0, 1)).is_ok()),
            ("chart", |d| { let r = block_name(first(d)); let mut c = Chart { id: "n".into(), range: if r.contains(':') { r } else { "A1:B3".into() }, title: "Lite".into(), anchor: "D3".into(), ..Default::default() }; workbook::sanitize_chart(&mut c); d.change(at(0, 0), |s| s.charts.push(c)); true }),
            ("chartmove", |d| {
                let Some(i) = d.wb.sheets.iter().position(|s| !s.charts.is_empty()) else { return false };
                d.show_sheet(i);
                d.change(at(0, 0), |s| { let c = &mut s.charts[0]; c.anchor = "C7".into(); c.width = 400; c.height = 260; });
                true
            }),
            ("chartedit", |d| {
                let Some(i) = d.wb.sheets.iter().position(|s| !s.charts.is_empty()) else { return false };
                d.show_sheet(i);
                d.change(at(0, 0), |s| { let c = &mut s.charts[0]; c.title = "Lite title".into(); c.kind = if c.kind == "pie" { "line".into() } else { "pie".into() }; });
                true
            }),
            ("chartgone", |d| {
                let Some(i) = d.wb.sheets.iter().position(|s| !s.charts.is_empty()) else { return false };
                d.show_sheet(i);
                d.change(at(0, 0), |s| drop(s.charts.remove(0)));
                true
            }),
        ]
    }

    /// Fonts, turned texts, colored borders and what is hidden: written anew, read, and
    /// changed in place, in both formats.
    #[test]
    fn looks_and_hidden_lines_stay_in_both_formats() {
        let loc = Locale::of("en", "TRUE", "FALSE");
        let mut wb = Workbook { font: Some(("Liberation Serif".into(), 10.0)), ..Default::default() };
        let look = CellFormat { size: Some(18.0), font: Some("Courier New".into()), turn: 45, indent: 1, border: Some(workbook::Borders { top: Some("thick #ff0000".into()), left: Some("thin".into()), ..Default::default() }), align: Some("left".into()), ..Default::default() };
        let s = &mut wb.sheets[0];
        for r in 1..=6 {
            s.cells.insert(format!("A{r}"), format!("{r}"));
        }
        s.formats.insert("A1".into(), look.clone().into());
        s.formats.insert("A2".into(), CellFormat { turn: workbook::STACKED, ..Default::default() }.into());
        s.hidden_rows.extend([3, 5]);
        s.hidden_cols.insert(2);
        for format in [Format::Ods, Format::Xlsx] {
            let bytes = full(&wb, None, format).unwrap();
            let back = read(&bytes, format).unwrap();
            assert_eq!(back.font, wb.font, "{format:?}");
            let b = &back.sheets[0];
            assert_eq!(b.formats, wb.sheets[0].formats, "{format:?}");
            assert_eq!((&b.hidden_rows, &b.hidden_cols), (&wb.sheets[0].hidden_rows, &wb.sheets[0].hidden_cols), "{format:?}");
            let mut d = Doc::opened(load(&format!("a.{}", format.ext()), bytes).unwrap(), None, "x", loc);
            assert_eq!(d.heights().0.get(&2), Some(&0.0));
            assert!(d.heights().0[&0] > 24.0);
            let one = Block { r0: 0, c0: 0, r1: 1, c1: 0 };
            d.format(one, &FormatPatch { size: Some(None), font: Some(Some("Arial".into())), turn: Some(-90), indent: Some(0), ..Default::default() });
            d.change(one, |s| {
                s.hidden_rows.remove(&3);
                s.hidden_rows.insert(2);
                s.hidden_cols.insert(4);
                s.hidden_cols.remove(&2);
            });
            let snap = d.snap();
            let (_, now) = snap.spliced(snap.file.as_deref().unwrap(), snap.base.as_ref().unwrap(), format).unwrap();
            let n = &now.unwrap().sheets[0];
            assert_eq!(*n.formats["A1"], CellFormat { size: None, font: Some("Arial".into()), turn: -90, indent: 0, ..look.clone() }, "{format:?}");
            assert_eq!((n.hidden_rows.iter().copied().collect::<Vec<_>>(), n.hidden_cols.iter().copied().collect::<Vec<_>>()), (vec![2, 5], vec![4]), "{format:?}");
        }
    }

    /// Put into the file, not written anew: the sparklines of a copied sheet draw the copy.
    #[test]
    fn a_copied_sheet_draws_its_own_cells() {
        let at = |s: &str| parse_ref(s).unwrap();
        let mut wb = Workbook::default();
        for (k, v) in [("A1", "2"), ("B1", "5"), ("C1", "3")] {
            wb.sheets[0].cells.insert(k.into(), v.into());
        }
        wb.sheets[0].extras.sparks = vec![sparks::Sparks { list: vec![(at("D1"), Some((String::new(), (at("A1"), at("C1")))))], ..Default::default() }];
        for format in [Format::Ods, Format::Xlsx] {
            let bytes = full(&wb, None, format).unwrap();
            let mut d = Doc::opened(load(&format!("a.{}", format.ext()), bytes).unwrap(), None, "x", Locale::of("en", "TRUE", "FALSE"));
            d.book(Block { r0: 0, c0: 0, r1: 0, c1: 0 }, |w| w.duplicate_sheet(0, None)).unwrap();
            let snap = d.snap();
            let (_, now) = snap.spliced(snap.file.as_deref().unwrap(), snap.base.as_ref().unwrap(), format).unwrap();
            let now = now.unwrap();
            assert_eq!(now.sheets[1].extras.sparks[0].list, now.sheets[0].extras.sparks[0].list, "{format:?}");
            assert!(now.sheets[1].extras.sparks[0].list[0].1.as_ref().unwrap().0.is_empty(), "{format:?}");
        }
    }

    /// One file of another program, opened, saved and edited (scripts/office-corpus.py runs
    /// it file by file): LITE_CORPUS_FILE, results and saved copies in LITE_CORPUS_OUT.
    #[test]
    #[ignore = "needs a corpus"]
    fn corpus() {
        let path = PathBuf::from(std::env::var_os("LITE_CORPUS_FILE").unwrap());
        let out = PathBuf::from(std::env::var_os("LITE_CORPUS_OUT").unwrap());
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let say = |v: serde_json::Value| std::fs::write(out.join("result.json"), v.to_string()).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let loc = Locale::of("en", "TRUE", "FALSE");
        let t = std::time::Instant::now();
        let l = match load(&name, bytes.clone()) {
            Ok(l) => l,
            Err(e) => return say(serde_json::json!({ "refused": e })),
        };
        if let Some(x) = l.damaged {
            // What is left of it, saved as a new file.
            let cells: usize = l.wb.sheets.iter().map(|s| s.cells.len()).sum();
            let format = l.format;
            let b = Doc::opened(l, None, "x", loc).snap().encode(format).unwrap().bytes;
            let same = load(&name, b).is_ok_and(|r| r.damaged.is_none() && r.wb.sheets.iter().map(|s| s.cells.len()).sum::<usize>() == cells);
            return say(serde_json::json!({ "damaged": format!("{x:?}"), "same": same, "cells": cells }));
        }
        let ms = t.elapsed().as_millis() as u64;
        let format = l.format;
        let mut d = Doc::opened(l, None, "x", loc);
        let same = d.snap().encode(format).unwrap();
        assert!(d.lock.is_some() || same.bytes == lite_office::strict::loosened(bytes.clone()), "an untouched file changed");
        let ext = path.extension().unwrap().to_string_lossy().into_owned();
        let want = std::env::var("LITE_CORPUS_EDITS").unwrap_or_default();
        let mut all = serde_json::Map::new();
        for (id, f) in edits().into_iter().filter(|e| want.is_empty() || want == "1" || want.split(',').any(|w| w == e.0)) {
            let mut e = Doc::opened(load(&name, bytes.clone()).unwrap(), None, "x", loc);
            if !f(&mut e) {
                continue;
            }
            let snap = e.snap();
            let r = match snap.spliced(snap.file.as_deref().unwrap(), snap.base.as_ref().unwrap(), format) {
                Err(w) => serde_json::json!({ "anew": w.0 }),
                // The splice itself compared what it reads back with what was meant.
                Ok((b, back)) => {
                    std::fs::write(out.join(format!("e-{id}.{ext}")), &b).unwrap();
                    serde_json::json!({ "text": back.is_some() || snap.base.as_ref() == Some(&snap.wb), "runs": true, "paras": true })
                }
            };
            all.insert(id.into(), r);
        }
        let errors = d.values.iter().flat_map(|v| v.values()).filter(|v| matches!(v, Value::Error(engine::ErrorKind::Name))).count();
        // What the formulas come to here, against what the program that wrote the file saved.
        let (mut told, mut other) = (0, Vec::new());
        if let Some(wb) = read(d.snap().file.as_deref().unwrap_or(&bytes), format) {
            let t = std::time::Instant::now();
            for ((s, got), n) in wb.sheets.iter().zip(wb.evaluate()).zip(1..) {
                for (cell, k) in &s.kept.0 {
                    let v = got.get(cell).cloned().unwrap_or(Value::Empty);
                    told += 1;
                    let same = match (&v, &k.value) {
                        (Value::Number(a), Value::Number(b)) => (a - b).abs() <= 1e-7 * a.abs().max(b.abs()).max(1e-6),
                        (a, b) => a.to_text() == b.to_text(),
                    };
                    if !same && other.len() < 200 {
                        other.push(format!("{n}!{cell} {} = {} not {}", k.raw, v.to_text(), k.value.to_text()));
                    }
                }
            }
            all.insert("work ms".into(), serde_json::json!(t.elapsed().as_millis() as u64));
        }
        let work = all.remove("work ms");
        // The same cells in the other format: what they show and how they look.
        let mut converted = Vec::new();
        let to = if format == Format::Ods { Format::Xlsx } else { Format::Ods };
        let made = full(&d.wb, d.floats.as_deref(), to).ok();
        if let Some(b) = &made {
            std::fs::write(out.join(format!("c.{}", to.ext())), b).unwrap();
        }
        // The looks of tables are those of their cells there.
        d.wb.bake();
        match made.and_then(|b| load(&format!("x.{}", to.ext()), b).ok()) {
            None => converted.push("not readable".to_string()),
            Some(Loaded { wb, floats: drawn, .. }) => {
                for (a, b) in d.wb.sheets.iter().zip(&wb.sheets) {
                    let (x, y) = (&a.extras.floats, &b.extras.floats);
                    let told = x.iter().zip(y).find_map(|(p, q)| Some(floats::same((p, a, d.floats.as_deref()?), (q, b, drawn.as_ref()?))).flatten());
                    if let Some(w) = told.or_else(|| (x.len() + a.charts.len() != y.len() + b.charts.len()).then(|| format!("{} for {}", y.len(), x.len()))) {
                        converted.push(format!("{}: pictures and shapes: {w}", a.name));
                    }
                }
                let plain = |w: &Workbook| w.font.clone().unwrap_or((workbook::FONT.0.into(), workbook::FONT.1));
                if plain(&wb) != plain(&d.wb) && !plain(&d.wb).0.is_empty() {
                    converted.push(format!("{:?} now {:?}", d.wb.font, wb.font));
                }
                for (a, b) in d.wb.sheets.iter().zip(&wb.sheets) {
                    let near = |x: &BTreeMap<String, u32>, y: &BTreeMap<String, u32>, own: u32| x.keys().chain(y.keys()).all(|k| x.get(k).copied().unwrap_or(own).abs_diff(y.get(k).copied().unwrap_or(own)) <= 1);
                    if a.hidden_cols != b.hidden_cols || !a.hidden_to(b.rows).is_subset(&b.hidden_to(a.rows)) || a.hidden != b.hidden && !b.hidden && d.wb.sheets[d.wb.active].name != a.name {
                        converted.push(format!("{}: hidden {:?} {:?} now {:?} {:?}", a.name, a.hidden_rows, a.hidden_cols, b.hidden_rows, b.hidden_cols));
                    }
                    if !near(&a.col_widths, &b.col_widths, 110) || !near(&a.row_heights, &b.row_heights, 30) {
                        converted.push(format!("{}: sizes", a.name));
                    }
                    let joined = |s: &workbook::Sheet| s.merged.iter().map(|(a, b)| (ref_name(*a), ref_name(*b))).collect::<BTreeSet<_>>();
                    if let Some(w) = a.setup.told(&b.setup) {
                        converted.push(format!("{}: {w}", a.name));
                    }
                    if let Some(k) = a.rich.keys().chain(b.rich.keys()).find(|k| a.letters(k) != b.letters(k)) {
                        converted.push(format!("{}!{k}: letters {:?} now {:?}", a.name, a.letters(k), b.letters(k)));
                    }
                    if a.charts.len() > b.charts.len() {
                        converted.push(format!("{}: {} charts for {}", a.name, b.charts.len(), a.charts.len()));
                    }
                    if let Some(w) = a.charts.iter().zip(&b.charts).find_map(|(x, y)| x.laid(a.rows).told(&y.laid(b.rows))) {
                        converted.push(format!("{}: chart {w}", a.name));
                    }
                    if a.freeze != b.freeze || joined(a) != joined(b) || a.filter.is_some() != b.filter.is_some() {
                        converted.push(format!("{}: freeze {:?} {:?} merged {} {}", a.name, a.freeze, b.freeze, a.merged.len(), b.merged.len()));
                    }
                }
                // Worked out again, as every program does with it.
                let (was, again) = (d.wb.evaluate(), wb.evaluate());
                for (n, s) in d.wb.sheets.iter().enumerate().filter(|(n, _)| *n < wb.sheets.len()) {
                    let close = |a: Option<&Value>, b: Option<&Value>| match (a, b) {
                        (Some(Value::Number(a)), Some(Value::Number(b))) => (a - b).abs() <= 1e-9 * a.abs().max(1.0),
                        _ => a == b,
                    };
                    let list = s.cells.iter().filter(|c| c.1.starts_with('=') && !["RAND", "NOW", "TODAY", "INFO", "CELL"].iter().any(|w| c.1.to_uppercase().contains(w)));
                    if let Some((k, f)) = list.filter(|c| !close(was[n].get(c.0), again[n].get(c.0))).next() {
                        converted.push(format!("{}!{k}: {f} is {:?} now {:?} {:?}", s.name, was[n].get(k), wb.sheets[n].cells.get(k), again[n].get(k)));
                    }
                }
                let mut e = Doc::new(wb, "x", loc);
                e.values.clone_from(&d.values);
                for (n, s) in d.wb.sheets.iter().enumerate().filter(|(n, _)| *n < e.wb.sheets.len()) {
                    let (x, y) = (&s.extras, &e.wb.sheets[n].extras);
                    let full = |x: &lite_calc_core::extras::Extras| x.links.iter().filter(|l| l.from != l.to || s.cells.contains_key(&ref_name(l.from))).map(|l| (l.from.row, l.from.col, l.target.to_lowercase())).collect::<BTreeSet<_>>();
                    let words = |x: &lite_calc_core::extras::Extras| x.notes.iter().map(|(k, n)| (k.clone(), n.text.replace('\r', "").trim().to_string(), n.author.clone())).collect::<Vec<_>>();
                    if x.sparks != y.sparks {
                        converted.push(format!("{}: sparklines {:?} now {:?}", s.name, x.sparks, y.sparks));
                    }
                    if words(x) != words(y) {
                        converted.push(format!("{}: notes {:?} now {:?}", s.name, words(x), words(y)));
                    }
                    if x.links.iter().all(|l| l.from == l.to) && full(x) != full(y) {
                        converted.push(format!("{}: links {:?} now {:?}", s.name, full(x), full(y)));
                    }
                    let asked = |x: &lite_calc_core::extras::Extras| x.checks.iter().map(|c| {
                        let first = c.ranges.iter().map(|r| (r.0.row, r.0.col)).min();
                        let what = format!("{:?}", c.what);
                        // Cells that are gone have no name to keep.
                        let what = if what.contains("#REF!") { "gone".into() } else { what };
                        (first, format!("{what} {} {} {:?} {:?} {:?}", c.blank, c.arrow, c.alert, c.error, c.hint))
                    }).collect::<BTreeSet<_>>();
                    let other = asked(x).symmetric_difference(&asked(y)).cloned().collect::<Vec<_>>();
                    if !other.is_empty() {
                        converted.push(format!("{}: checks {} now {}, {other:?}", s.name, x.checks.len(), y.checks.len()));
                    }
                    // Empty cells, near and far.
                    let last = s.used_extent().0;
                    for (r, c) in [1, 2, last + 1, last + 70, 5000, 900_000].into_iter().flat_map(|r| (0..40).map(move |c| (r as usize, c))) {
                        let k = key(r, c);
                        if s.formats.contains_key(&k) || s.cells.contains_key(&k) {
                            continue;
                        }
                        let bare = |w: &Workbook| w.sheets[n].look(&k).map(|f| CellFormat { num: None, size: f.size.filter(|s| *s != w.font_size()), ..f.clone() }).filter(|f| !f.is_empty());
                        if bare(&d.wb) != bare(&e.wb) {
                            converted.push(format!("{}!{k}: empty {:?} now {:?}", s.name, bare(&d.wb), bare(&e.wb)));
                            break;
                        }
                    }
                    let area = (Pos { row: 1, col: 0 }, Pos { row: 300, col: 40 });
                    let (a, b) = (rules::judge(&d.wb, &d.values, n, area), rules::judge(&e.wb, &e.values, n, area));
                    // What a cell comes to look like, whatever its rules leave out.
                    let whole = |w: &Workbook, v: Option<&Verdict>, k: &(u32, u32)| {
                        let v = v.cloned().unwrap_or_default();
                        let mut f = w.sheets[n].look(&key(k.0 as usize - 1, k.1 as usize)).cloned().unwrap_or_default();
                        v.dress.on(&mut f);
                        let num = f.num.take().filter(|n| n.kind != "general").map(|n| lite_calc_core::ods_io::OdsStyles::data_xml("n", &n));
                        (f, num, v.bar, v.icon, v.bare)
                    };
                    if let Some((k, x, y)) = a.keys().chain(b.keys()).map(|k| (k, whole(&d.wb, a.get(k), k), whole(&e.wb, b.get(k), k))).find(|x| x.1 != x.2) {
                        converted.push(format!("{}: rules at {k:?} {x:?} now {y:?}", s.name));
                    }
                    let rest = |f: Option<&CellFormat>| f.map(|f| CellFormat { num: None, ..f.clone() }).filter(|f| !f.is_empty());
                    for k in s.cells.keys().chain(s.formats.keys()) {
                        let (a, b) = (d.seen(n, k), e.seen(n, k));
                        let looks = (rest(s.look(k)), rest(e.wb.sheets[n].look(k)));
                        if (&a.text, &a.color) != (&b.text, &b.color) {
                            let code = |w: &Workbook| w.sheets[n].look(k).and_then(|f| f.num.as_ref()).map(|f| f.code());
                            converted.push(format!("{}!{k} {:?} {:?} {:?} now {:?} {:?} {:?}", n + 1, a.text, a.color, code(&d.wb), b.text, b.color, code(&e.wb)));
                        } else if looks.0 != looks.1 {
                            converted.push(format!("{}!{k} {:?} now {:?}", n + 1, looks.0, looks.1));
                        }
                    }
                }
            }
        }
        let loses = format!("{:?}", d.format_loses(to));
        let many = converted.len();
        converted.truncate(12);
        say(serde_json::json!({ "edits": all, "open ms": ms, "work ms": work, "cells": d.wb.cell_count(), "unknown": errors, "told": told, "other": other, "converted": many, "loses": loses, "conversions": converted }));
    }
}
