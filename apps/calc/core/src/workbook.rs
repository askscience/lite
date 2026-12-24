//! The workbook model: several named sheets, each with its cells, cell
//! formats, column widths, row heights, frozen panes, an autofilter and
//! charts. Stored as one JSON document in `spreadsheets.workbook`; rows
//! written before workbooks existed are read from the single-sheet columns.
//!
//! Everything that changes a workbook the same way for the window and the AI
//! lives here: sheet operations (add, rename, delete, duplicate, move, with
//! formulas following a renamed or deleted sheet), formatting a range,
//! sorting a range, which rows a filter hides, and the limits.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value as Json};

use crate::engine::{self, col_name, parse_range, parse_ref, ref_name, Pos, Value, MAX_COLS, MAX_ROWS};
use crate::eval::{self, Area, Input, Kept, Name, Output, Table};
use crate::numfmt::NumFormat;
use crate::shared::Shared;

/// Most merged blocks kept of a sheet.
pub const MAX_MERGED: usize = 65_536;
pub const MAX_SHEETS: usize = 64;
/// Cells holding a value, across every sheet of a workbook.
pub const MAX_CELLS: usize = 1_000_000;
/// What a cell can hold, as in other programs.
pub const MAX_CELL_VALUE_LEN: usize = 32_767;
/// The text of all the cells read from a file, in bytes.
const MAX_TEXT: usize = 64 << 20;
pub const MAX_CHARTS: usize = 256;
pub const MAX_NAME_LEN: usize = 31;
/// Names of sheets in files of programs that allow more.
const MAX_FILE_NAME_LEN: usize = 255;
pub const DEFAULT_ROWS: u32 = 100;
pub const DEFAULT_COLS: u32 = 26;
// In pixels. Files have columns a hair wide, as spaces between others, and as wide as 255
// letters.
pub const MIN_COL_WIDTH: u32 = 1;
pub const MAX_COL_WIDTH: u32 = 1800;
pub const MIN_ROW_HEIGHT: u32 = 1;
pub const MAX_ROW_HEIGHT: u32 = 560;

fn no_formats(f: &Shared<BTreeMap<String, Shared<CellFormat>>>) -> bool {
    f.is_empty()
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// Borders of a cell side by side: `thin`, `medium`, `thick` or `dashed`, and a color
/// after it when it is not black: `thin #aabbcc`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Borders {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub top: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub right: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bottom: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub left: Option<String>,
}

impl Borders {
    pub fn is_empty(&self) -> bool {
        self.top.is_none() && self.right.is_none() && self.bottom.is_none() && self.left.is_none()
    }
}

/// A side's style and its color.
pub fn border_parts(side: &str) -> (&str, Option<&str>) {
    side.split_once(' ').map_or((side, None), |(s, c)| (s, Some(c)))
}

/// A side as it is kept.
pub fn border_side(style: &str, color: Option<String>) -> String {
    color.filter(|c| c != "#000000").map_or(style.to_string(), |c| format!("{style} {c}"))
}

pub const BORDER_STYLES: &[&str] = &["thin", "medium", "thick", "dashed"];

/// How one cell looks. Every field is optional; a cell without a format
/// entry looks plain.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CellFormat {
    #[serde(skip_serializing_if = "is_false")]
    pub b: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub i: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub u: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub s: bool,
    /// Text colour, `#rrggbb`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Fill colour, `#rrggbb`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fill: Option<String>,
    /// `left`, `center` or `right`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub align: Option<String>,
    /// `top`, `middle` or `bottom`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub valign: Option<String>,
    #[serde(skip_serializing_if = "is_false")]
    pub wrap: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub border: Option<Borders>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub num: Option<NumFormat>,
    /// In points; the workbook's own when `None`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<f32>,
    /// A font by name; the workbook's own when `None`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
    /// How far the text is turned, in degrees to the left (90: it goes up); [`STACKED`]:
    /// its letters stand one under the other.
    #[serde(skip_serializing_if = "is_zero")]
    pub turn: i16,
    /// Steps the text stands away from its side.
    #[serde(skip_serializing_if = "is_none")]
    pub indent: u8,
    /// It may be typed in though its sheet is protected.
    #[serde(skip_serializing_if = "is_false")]
    pub unlocked: bool,
    /// Its formula does not show while its sheet is protected.
    #[serde(skip_serializing_if = "is_false")]
    pub formula_hidden: bool,
}

pub const STACKED: i16 = 255;

fn is_zero(n: &i16) -> bool {
    *n == 0
}
fn is_none(n: &u8) -> bool {
    *n == 0
}

pub const SIZES: (f32, f32) = (1.0, 409.0);

/// A font size as files write it: tenths of a point at most.
pub fn clean_size(s: f32) -> Option<f32> {
    s.is_finite().then(|| (s.clamp(SIZES.0, SIZES.1) * 100.0).round() / 100.0)
}

/// A font's name without quotes; nothing when there is none.
pub fn clean_font(s: &str) -> Option<String> {
    let s: String = s.split(['"', '\'', ',']).find(|p| !p.trim().is_empty())?.chars().filter(|c| !c.is_control() && !"<>&;".contains(*c)).take(64).collect();
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_string())
}

impl CellFormat {
    pub fn is_empty(&self) -> bool {
        *self == CellFormat::default()
    }

    /// Drop what is malformed: unknown alignments, colours that are not
    /// `#rrggbb`, unknown border styles and number kinds.
    pub fn sanitize(&mut self) {
        self.color = self.color.take().and_then(|c| clean_color(&c));
        self.fill = self.fill.take().and_then(|c| clean_color(&c));
        self.size = self.size.and_then(clean_size);
        self.font = self.font.take().and_then(|f| clean_font(&f));
        if !(-90..=90).contains(&self.turn) && self.turn != STACKED {
            self.turn = 0;
        }
        self.indent = self.indent.min(15);
        if !matches!(self.align.as_deref(), Some("left" | "center" | "right")) {
            self.align = None;
        }
        // Where a text stands by itself.
        if self.valign.as_deref() == Some("bottom") {
            self.valign = None;
        }
        // A step away is away from a side.
        if self.indent > 0 && self.align.is_none() {
            self.align = Some("left".into());
        }
        if !matches!(self.valign.as_deref(), Some("top" | "middle" | "bottom")) {
            self.valign = None;
        }
        if let Some(b) = &mut self.border {
            for side in [&mut b.top, &mut b.right, &mut b.bottom, &mut b.left] {
                *side = side.take().and_then(|s| {
                    let (style, color) = border_parts(&s);
                    BORDER_STYLES.contains(&style).then(|| border_side(style, color.and_then(clean_color)))
                });
            }
            if b.is_empty() {
                self.border = None;
            }
        }
        if let Some(n) = &mut self.num {
            if !crate::numfmt::KINDS.contains(&n.kind.as_str()) {
                self.num = None;
            } else {
                n.decimals = n.decimals.map(|d| d.min(10));
                n.symbol = n.symbol.take().map(|s| s.chars().take(4).collect());
                n.code = n.code.take().map(|c| c.chars().take(255).collect());
                if n.kind == "general" && n.code.is_none() {
                    self.num = None;
                }
            }
        }
    }
}

/// `#abc`, `#aabbcc`, `aabbcc` → `#aabbcc` (lower case).
pub fn clean_color(c: &str) -> Option<String> {
    let h = c.trim().trim_start_matches('#');
    let full = match h.len() {
        3 => h.chars().flat_map(|ch| [ch, ch]).collect::<String>(),
        6 => h.to_string(),
        8 => h[2..].to_string(), // ARGB from .xlsx
        _ => return None,
    };
    full.chars().all(|ch| ch.is_ascii_hexdigit()).then(|| format!("#{}", full.to_ascii_lowercase()))
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Freeze {
    pub rows: u32,
    pub cols: u32,
}

/// Which sheet or chart of the opened file this is, however it is renamed, moved or
/// changed since. Two that are otherwise alike are equal.
#[derive(Debug, Clone, Copy, Default)]
pub struct Origin {
    /// Its own number, 0 until [`Workbook::mark`].
    pub id: u64,
    /// The one it is a copy of.
    pub of: u64,
    /// Its place in the file: a chart's in its sheet's drawing, from 1.
    pub at: usize,
}

impl PartialEq for Origin {
    fn eq(&self, _: &Origin) -> bool {
        true
    }
}

/// What the file says of formulas this engine cannot work out, by cell.
#[derive(Debug, Clone, Default)]
pub struct Cached(
    pub BTreeMap<String, Kept>,
    /// From an .ods file, which takes formulas an .xlsx may not hold.
    pub bool,
);

impl PartialEq for Cached {
    fn eq(&self, _: &Cached) -> bool {
        true
    }
}

/// The array formulas of a file that fill cells beside their own, or work on lists.
#[derive(Debug, Clone, Default)]
pub struct Arrays(pub BTreeMap<String, Area>);

impl PartialEq for Arrays {
    fn eq(&self, _: &Arrays) -> bool {
        true
    }
}

/// How much more a file being read may bring: some repeat a long text in thousands of
/// cells.
pub struct Room {
    cells: usize,
    text: usize,
}

impl Default for Room {
    fn default() -> Room {
        Room { cells: MAX_CELLS, text: MAX_TEXT }
    }
}

impl Room {
    /// Whether there is a place for `v`; it is taken then.
    pub fn take(&mut self, v: &str) -> bool {
        let ok = self.cells > 0 && self.text >= v.len();
        if ok {
            self.cells -= 1;
            self.text -= v.len();
        }
        ok
    }

    pub fn is_full(&self) -> bool {
        self.cells == 0
    }
}

/// The part of a text a cell can hold.
pub fn cell_text(s: &str) -> &str {
    if s.len() < MAX_CELL_VALUE_LEN {
        return s;
    }
    s.char_indices().nth(MAX_CELL_VALUE_LEN - 1).map_or(s, |(i, _)| &s[..i])
}

pub const CHART_KINDS: &[&str] = &["bar", "column", "line", "area", "pie", "scatter", "radar"];

/// The numbers the file keeps with a chart, for one whose cells are not in this workbook.
#[derive(Debug, Clone, Default)]
pub struct Drawn {
    pub names: Vec<String>,
    pub series: Vec<(String, Vec<Option<f64>>)>,
    /// How that file draws it ([`crate::chart`]).
    pub look: Option<std::sync::Arc<crate::chart::Look>>,
}

impl PartialEq for Drawn {
    fn eq(&self, _: &Drawn) -> bool {
        true
    }
}

/// The sheet of a chart whose cells are gone.
pub const NOWHERE: &str = "#REF!";

/// A chart drawn from a range of its own sheet or another, placed over the grid with
/// its top-left corner at `anchor`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Chart {
    pub id: String,
    /// `bar` (horizontal), `column`, `line`, `area` or `pie`.
    pub kind: String,
    pub range: String,
    /// The sheet the range is on; empty for its own.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub source: String,
    pub title: String,
    pub anchor: String,
    pub width: u32,
    pub height: u32,
    /// The first row names the series.
    pub header: bool,
    /// The first column names the categories.
    pub labels: bool,
    #[serde(skip)]
    pub origin: Origin,
    #[serde(skip)]
    pub drawn: Drawn,
}

impl Chart {
    /// The name of the sheet it reads, for a chart on the sheet `own`.
    pub fn on<'a>(&'a self, own: &'a str) -> &'a str {
        if self.source.is_empty() { own } else { &self.source }
    }

    /// Its cells as one writes them: `A1:B9`, `'My data'!A1:B9`.
    pub fn cells(&self) -> String {
        if self.source.is_empty() || self.range.is_empty() { self.range.clone() } else { format!("{}!{}", engine::quote_sheet(&self.source), self.range) }
    }

    /// Reads `A1:B9` or `Sheet!A1:B9` as its cells; `own` is the sheet the chart is on.
    pub fn set_cells(&mut self, text: &str, own: &str) {
        let (sheet, range) = split_sheet(text);
        self.source = sheet.filter(|s| !s.eq_ignore_ascii_case(own)).unwrap_or_default();
        self.range = range.trim().to_uppercase().replace('$', "");
    }
}

/// `'It''s'!A1:B2` as the sheet's name and the rest.
pub fn split_sheet(text: &str) -> (Option<String>, &str) {
    match text.trim().trim_start_matches('(').rsplit_once('!') {
        Some((s, r)) if !s.ends_with("#REF") => {
            let s = s.trim().trim_start_matches('$');
            let s = s.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')).map_or_else(|| s.to_string(), |s| s.replace("''", "'"));
            (Some(s), r)
        }
        Some((_, r)) => (Some(NOWHERE.into()), r),
        None => (None, text.trim()),
    }
}

impl Default for Chart {
    fn default() -> Self {
        Chart {
            id: String::new(),
            kind: "column".into(),
            range: String::new(),
            source: String::new(),
            title: String::new(),
            anchor: "E2".into(),
            width: 480,
            height: 300,
            header: true,
            labels: true,
            origin: Origin::default(),
            drawn: Drawn::default(),
        }
    }
}

/// One filtered column: the cell texts to show, and/or a condition
/// (`>100`, `<>x`, `apple*`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FilterCol {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub values: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub condition: Option<String>,
    /// A second one, and whether both have to be met.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub second: Option<(bool, String)>,
}

/// A cell that holds a text of no letters.
pub const NOTHING: &str = "'";

/// How a file names a value of a filter.
pub enum FilterWord {
    Text(String),
    Day(i64, u32, u32),
}

/// An autofilter: the range (its first row is the header with the buttons)
/// and the columns filtered, by column letter.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Filter {
    pub range: String,
    pub columns: BTreeMap<String, FilterCol>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sheet {
    pub name: String,
    pub cells: Shared<BTreeMap<String, String>>,
    #[serde(skip_serializing_if = "no_formats")]
    pub formats: Shared<BTreeMap<String, Shared<CellFormat>>>,
    /// Column index (0-based, as text) → width in CSS pixels.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub col_widths: BTreeMap<String, u32>,
    /// Row number (1-based, as text) → height in CSS pixels.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub row_heights: BTreeMap<String, u32>,
    pub rows: u32,
    pub cols: u32,
    pub freeze: Freeze,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub charts: Vec<Chart>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filter: Option<Filter>,
    /// Rows (from 1) that do not show, whatever the filter says.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub hidden_rows: BTreeSet<u32>,
    /// Every row from this one to the end of the sheet is hidden: `hidden_rows` has those
    /// of them that are in the grid, others are put there as the grid grows.
    #[serde(skip)]
    pub hidden_rest: Option<u32>,
    /// Those of the hidden rows that a filter of the file hides besides `filter`.
    #[serde(skip)]
    pub sifted: BTreeSet<u32>,
    /// Columns (from 0) that do not show.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub hidden_cols: BTreeSet<u32>,
    /// The tab itself is hidden in the program the file comes from.
    #[serde(skip_serializing_if = "is_false")]
    pub hidden: bool,
    /// The heights the file gives rows that follow what is in them, in pixels.
    #[serde(skip)]
    pub own_heights: BTreeMap<u32, u32>,
    /// Cells shown as one, by their corners: the first one holds what shows.
    #[serde(skip)]
    pub merged: Vec<(Pos, Pos)>,
    /// The conditional formats of the file, first the one that counts first.
    #[serde(skip)]
    pub rules: Vec<crate::rules::Rule>,
    /// Its notes, links and what may be typed in its cells.
    #[serde(skip)]
    pub extras: crate::extras::Extras,
    /// Cells whose letters do not all look the same, with each text they have had.
    #[serde(skip)]
    pub rich: BTreeMap<String, Vec<crate::rich::Rich>>,
    /// Its tab, groups, protection and paper.
    #[serde(skip)]
    pub setup: crate::setup::Setup,
    /// The looks of cells that are not in `formats`.
    #[serde(skip)]
    pub under: Under,
    #[serde(skip)]
    pub origin: Origin,
    #[serde(skip)]
    pub kept: Cached,
    #[serde(skip)]
    pub arrays: Arrays,
}

impl Default for Sheet {
    fn default() -> Self {
        Sheet {
            name: "Sheet1".into(),
            cells: Default::default(),
            formats: Default::default(),
            col_widths: BTreeMap::new(),
            row_heights: BTreeMap::new(),
            rows: DEFAULT_ROWS,
            cols: DEFAULT_COLS,
            freeze: Freeze::default(),
            charts: Vec::new(),
            filter: None,
            hidden_rows: BTreeSet::new(),
            hidden_rest: None,
            sifted: BTreeSet::new(),
            hidden_cols: BTreeSet::new(),
            hidden: false,
            own_heights: BTreeMap::new(),
            merged: Vec::new(),
            rules: Vec::new(),
            extras: Default::default(),
            rich: BTreeMap::new(),
            setup: Default::default(),
            under: Under::default(),
            origin: Origin::default(),
            kept: Cached::default(),
            arrays: Arrays::default(),
        }
    }
}

impl Sheet {
    pub fn named(name: &str) -> Sheet {
        Sheet { name: name.to_string(), ..Default::default() }
    }

    /// Its formulas after the sheet `old` was renamed, or deleted.
    pub fn follow(&mut self, old: &str, new: Option<&str>) {
        let word = |v: &mut String| {
            if v.trim_start().starts_with('=') {
                *v = engine::rename_sheet_in_formula(v, old, new);
            }
        };
        self.cells.values_mut().for_each(word);
        self.kept.0.values_mut().for_each(|k| word(&mut k.raw));
        self.arrays.0.values_mut().for_each(|a| a.raw.iter_mut().for_each(word));
        crate::rules::follow(self, old, new);
        self.extras.follow(old, new);
    }

    /// Notes the array formulas of a file, by their cells, with how many rows and columns
    /// each fills, once all cells are read.
    pub fn arrayed(&mut self, list: Vec<(Pos, u32, u32)>) {
        for (p, rows, cols) in list {
            let key = ref_name(p);
            let Some(raw) = self.cells.get(&key).filter(|r| r.starts_with('=')).cloned() else { continue };
            let (rows, cols) = (rows.min(MAX_ROWS - p.row + 1), cols.min(MAX_COLS - p.col));
            // The cells it leaves empty now are its own too.
            if rows as usize * cols as usize <= 20_000 {
                for (r, c) in (0..rows).flat_map(|r| (0..cols).map(move |c| (r, c))).skip(1) {
                    self.cells.entry(ref_name(Pos { row: p.row + r, col: p.col + c })).or_insert_with(|| NOTHING.into());
                }
            }
            let held = if rows as usize * cols as usize <= MAX_CELLS {
                (0..rows).flat_map(|r| (0..cols).map(move |c| (r, c))).skip(1).map(|(r, c)| ref_name(Pos { row: p.row + r, col: p.col + c })).filter_map(|k| Some((k.clone(), self.cells.get(&k).filter(|r| !r.starts_with('='))?.clone()))).collect()
            } else {
                Vec::new()
            };
            self.arrays.0.insert(key, Area { raw: vec![raw], rows, cols, held });
        }
    }

    /// How a cell looks: by itself, else as its row or column.
    pub fn look(&self, key: &str) -> Option<&CellFormat> {
        self.formats.get(key).map(|f| &**f).or_else(|| self.under.at(parse_ref(key).filter(|_| !self.under.is_empty())?)).filter(|f| !f.is_empty())
    }

    /// Gives a cell a look; returns what was noted of it before.
    pub fn set_look(&mut self, key: &str, look: Option<CellFormat>) -> Option<Shared<CellFormat>> {
        self.lay_look(key, look.map(Shared::from))
    }

    /// The same with a look that other cells have too.
    pub fn lay_look(&mut self, key: &str, look: Option<Shared<CellFormat>>) -> Option<Shared<CellFormat>> {
        let under = if self.under.is_empty() { None } else { parse_ref(key).and_then(|p| self.under.at(p)) };
        let look = look.unwrap_or_default();
        if under.map_or(look.is_empty(), |u| *u == *look) {
            // Asked first: a change of what is shared makes a copy.
            if self.formats.contains_key(key) { self.formats.remove(key) } else { None }
        } else {
            self.formats.insert(key.to_string(), look)
        }
    }

    /// The rows and columns an array formula in a cell fills.
    pub fn array_at(&self, key: &str) -> Option<(u32, u32)> {
        self.arrays.0.get(key).filter(|a| self.cells.get(key).is_some_and(|r| a.raw.contains(r))).map(|a| (a.rows, a.cols))
    }

    /// Before its filter changes: the rows it hid show again.
    pub fn unhide_filtered(&mut self) {
        let Some((a, b)) = self.filter.as_ref().filter(|f| !f.columns.is_empty()).and_then(|f| parse_range(&f.range, self.rows)) else { return };
        self.hidden_rows.retain(|r| *r <= a.row || *r > b.row);
    }

    /// The bottom-right corner any cell, format or chart reaches.
    pub fn used_extent(&self) -> (u32, u32) {
        let mut rows = 0;
        let mut cols = 0;
        for k in self.cells.keys().chain(self.formats.keys()) {
            if let Some(p) = parse_ref(k) {
                rows = rows.max(p.row);
                cols = cols.max(p.col + 1);
            }
        }
        (rows, cols)
    }

    /// Notes that the cells from `a` to `b` show as one.
    pub fn merge(&mut self, a: Pos, b: Pos) {
        let b = Pos { row: b.row.min(MAX_ROWS), col: b.col.min(MAX_COLS - 1) };
        if self.merged.len() < MAX_MERGED && (a.row < b.row || a.col < b.col) && a.row <= b.row && a.col <= b.col {
            self.merged.push((a, b));
        }
    }

    /// Make the grid at least as big as what it holds (and within limits).
    pub fn fit(&mut self) {
        let (r, c) = self.merged.iter().fold(self.used_extent(), |(r, c), m| (r.max(m.1.row), c.max(m.1.col + 1)));
        let (r, c) = self.extras.notes.keys().filter_map(|k| parse_ref(k)).fold((r, c), |(r, c), p| (r.max(p.row), c.max(p.col + 1)));
        self.lengthen(r);
        self.cols = self.cols.max(c).clamp(1, MAX_COLS);
    }

    /// Makes the grid at least `rows` long.
    pub fn lengthen(&mut self, rows: u32) {
        let rows = self.rows.max(rows).clamp(1, MAX_ROWS);
        if let Some(from) = self.hidden_rest {
            self.hidden_rows.extend(from.max(self.rows + 1)..=rows);
        }
        self.rows = rows;
    }

    /// The rows from `from` to the end do not show.
    pub fn hide_rest(&mut self, from: u32) {
        self.hidden_rest = Some(from);
        self.hidden_rows.retain(|r| *r < from);
        self.hidden_rows.extend(from..=self.rows);
    }

    /// The hidden rows as they would be in a grid of `rows`.
    pub fn hidden_to(&self, rows: u32) -> BTreeSet<u32> {
        let mut h = self.hidden_rows.clone();
        if let Some(from) = self.hidden_rest {
            h.extend(from.max(self.rows + 1)..=rows);
        }
        h
    }
}

/// Columns from one to another, and the look of their cells.
pub type Span = (u32, u32, std::sync::Arc<CellFormat>);

/// The looks a file gives whole columns and rows, and with them the cells that are not
/// listed one by one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Under {
    /// First row, last row, and what is in them: a row without a look has none.
    pub rows: BTreeMap<u32, (u32, Vec<Span>)>,
    /// Of the rows not in `rows`, below the row `after`.
    pub cols: Vec<Span>,
    pub after: u32,
}

impl Under {
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty() && self.cols.is_empty()
    }

    pub fn at(&self, p: Pos) -> Option<&CellFormat> {
        if self.is_empty() {
            return None;
        }
        let list = match self.rows.range(..=p.row).next_back().filter(|r| r.1 .0 >= p.row) {
            Some((_, (_, l))) => l,
            None if p.row > self.after => &self.cols,
            None => return None,
        };
        list.iter().find(|s| (s.0..=s.1).contains(&p.col)).map(|s| &*s.2)
    }

    /// Cells of one row, in order, as spans of the same look.
    pub fn spans<'a>(cells: impl Iterator<Item = (u32, &'a CellFormat)>) -> Vec<Span> {
        let mut out: Vec<Span> = Vec::new();
        // A row has thousands of cells of the same few looks.
        let mut last: Option<(&CellFormat, bool)> = None;
        for (c, f) in cells {
            let same = last.is_some_and(|l| std::ptr::eq(l.0, f));
            let plain = if let (true, Some(l)) = (same, last) { l.1 } else { f.is_empty() };
            last = Some((f, plain));
            if plain {
                continue;
            }
            match out.last_mut() {
                Some(l) if l.1 + 1 == c && (same || *l.2 == *f) => l.1 = c,
                _ => out.push((c, c, f.clone().into())),
            }
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Workbook {
    pub sheets: Vec<Sheet>,
    /// The sheet the window last showed (and the AI reads by default).
    pub active: usize,
    /// The names and tables of the file, for the formulas that use them.
    #[serde(skip)]
    pub names: Vec<Name>,
    #[serde(skip)]
    pub tables: Vec<Table>,
    /// Its dates count from 1904-01-01.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub date1904: bool,
    /// Its rules compare numbers with numbers only, as the programs of .ods files do; for the
    /// others any text is more than a number.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub apart: bool,
    /// The look of cells that have none, when that is not plain.
    #[serde(skip)]
    pub plain: Option<CellFormat>,
    /// The font cells have that name no other, and its size in points.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font: Option<(String, f32)>,
    /// Its sheets may not be added, moved, renamed or deleted.
    #[serde(skip)]
    pub guard: Option<crate::setup::Guard>,
    /// What its formulas read in other files.
    #[serde(skip)]
    pub outside: crate::outside::Outside,
    /// Formulas may read themselves.
    #[serde(skip)]
    pub round: Option<eval::Round>,
    /// It counts with the numbers its cells show, not with all their digits.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub as_shown: bool,
}

/// What a workbook that names no font is written with.
pub const FONT: (&str, f32) = ("Calibri", 11.0);

impl Default for Workbook {
    fn default() -> Self {
        Workbook { sheets: vec![Sheet::default()], active: 0, names: Vec::new(), tables: Vec::new(), date1904: false, apart: false, plain: None, font: None, guard: None, outside: Default::default(), round: None, as_shown: false }
    }
}

/// Column letters or a 0-based index as text → index.
pub fn col_index(s: &str) -> Option<u32> {
    let t = s.trim();
    if let Ok(n) = t.parse::<u32>() {
        return Some(n);
    }
    engine::parse_col(t)
}

impl Workbook {
    /// A workbook from a stored row: the JSON document when there is one,
    /// else the single sheet of the older columns.
    pub fn load(workbook_json: &str, cells_json: &str, widths_json: &str, rows: i64, cols: i64) -> Workbook {
        if !workbook_json.trim().is_empty() {
            if let Ok(mut wb) = serde_json::from_str::<Workbook>(workbook_json) {
                wb.sanitize_lenient();
                return wb;
            }
        }
        let mut sheet = Sheet {
            cells: parse_legacy_cells(cells_json).into(),
            rows: rows.clamp(1, MAX_ROWS as i64) as u32,
            cols: cols.clamp(1, MAX_COLS as i64) as u32,
            ..Default::default()
        };
        if let Ok(widths) = serde_json::from_str::<BTreeMap<String, Json>>(widths_json) {
            for (k, v) in widths {
                if let (Ok(c), Some(w)) = (k.parse::<u32>(), v.as_f64()) {
                    sheet.col_widths.insert(c.to_string(), (w.round() as u32).clamp(MIN_COL_WIDTH, MAX_COL_WIDTH));
                }
            }
        }
        sheet.fit();
        Workbook { sheets: vec![sheet], ..Default::default() }
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{}".into())
    }

    /// The size of a cell that names none, in points.
    pub fn font_size(&self) -> f32 {
        self.font.as_ref().map_or(FONT.1, |f| f.1)
    }

    pub fn cell_count(&self) -> usize {
        self.sheets.iter().map(|s| s.cells.len()).sum()
    }

    /// The sheet a `sheet` param names: its name (case-insensitive) or its
    /// 1-based position; None for the active one.
    pub fn find_sheet(&self, name: Option<&str>) -> Option<usize> {
        match name.map(str::trim).filter(|n| !n.is_empty()) {
            None => Some(self.active.min(self.sheets.len().saturating_sub(1))),
            Some(n) => self
                .sheets
                .iter()
                .position(|s| s.name.eq_ignore_ascii_case(n))
                .or_else(|| n.parse::<usize>().ok().filter(|i| (1..=self.sheets.len()).contains(i)).map(|i| i - 1)),
        }
    }

    /// Repair what the window or an old row may hold, without refusing:
    /// unique valid names, sizes within limits, bad refs dropped.
    pub fn sanitize_lenient(&mut self) {
        if self.sheets.is_empty() {
            self.sheets.push(Sheet::default());
        }
        self.sheets.truncate(MAX_SHEETS);
        let mut seen: BTreeSet<String> = BTreeSet::new();
        for (i, sheet) in self.sheets.iter_mut().enumerate() {
            let mut name = clean_sheet_name(&sheet.name).unwrap_or_else(|| format!("Sheet{}", i + 1));
            let base = name.clone();
            let mut n = 2;
            while seen.contains(&name.to_lowercase()) {
                name = format!("{} ({n})", base.chars().take(MAX_NAME_LEN - 5).collect::<String>());
                n += 1;
            }
            seen.insert(name.to_lowercase());
            sheet.name = name;
            sheet.cells = std::mem::take(&mut sheet.cells)
                .into_iter()
                .filter_map(|(k, v)| {
                    let key = k.trim().to_uppercase();
                    let p = parse_ref(&key)?;
                    (p.row <= MAX_ROWS && p.col < MAX_COLS && !v.trim().is_empty() && v.chars().count() <= MAX_CELL_VALUE_LEN)
                        .then(|| (ref_name(p), v))
                })
                .collect();
            let under = &sheet.under;
            // The looks met so far, by where they are: many cells share one.
            let mut clean: HashMap<usize, (Shared<CellFormat>, Shared<CellFormat>)> = HashMap::new();
            sheet.formats = std::mem::take(&mut sheet.formats)
                .into_iter()
                .filter_map(|(k, f)| {
                    let p = parse_ref(&k.trim().to_uppercase())?;
                    let entry = clean.entry(Shared::place(&f)).or_insert_with(|| {
                        let mut c = CellFormat::clone(&f);
                        c.sanitize();
                        (f, c.into())
                    });
                    let f = entry.1.clone();
                    (p.row <= MAX_ROWS && p.col < MAX_COLS && (!f.is_empty() || under.at(p).is_some())).then(|| (ref_name(p), f))
                })
                .collect();
            sheet.col_widths = std::mem::take(&mut sheet.col_widths)
                .into_iter()
                .filter_map(|(k, w)| {
                    let c: u32 = k.parse().ok()?;
                    (c < MAX_COLS).then(|| (c.to_string(), w.clamp(MIN_COL_WIDTH, MAX_COL_WIDTH)))
                })
                .collect();
            sheet.row_heights = std::mem::take(&mut sheet.row_heights)
                .into_iter()
                .filter_map(|(k, h)| {
                    let r: u32 = k.parse().ok()?;
                    (1..=MAX_ROWS).contains(&r).then(|| (r.to_string(), h.clamp(MIN_ROW_HEIGHT, MAX_ROW_HEIGHT)))
                })
                .collect();
            sheet.fit();
            sheet.freeze.rows = sheet.freeze.rows.min(sheet.rows.saturating_sub(1)).min(50);
            sheet.freeze.cols = sheet.freeze.cols.min(sheet.cols.saturating_sub(1)).min(20);
            sheet.charts.truncate(MAX_CHARTS);
            let mut ids = BTreeSet::new();
            for c in &mut sheet.charts {
                sanitize_chart(c);
                while c.id.is_empty() || !ids.insert(c.id.clone()) {
                    c.id = new_chart_id();
                }
            }
            if let Some(f) = &mut sheet.filter {
                if parse_range(&f.range, sheet.rows).is_none() {
                    sheet.filter = None;
                } else {
                    f.columns = std::mem::take(&mut f.columns)
                        .into_iter()
                        .filter_map(|(k, v)| col_index(&k).map(|c| (col_name(c), v)))
                        .collect();
                }
            }
        }
        if self.active >= self.sheets.len() {
            self.active = 0;
        }
    }

    /// Check a workbook coming in (from the window or a tool): the lenient
    /// repairs, then the hard limits as an error.
    pub fn validate(&mut self) -> Result<(), String> {
        if self.sheets.len() > MAX_SHEETS {
            return Err(format!("Too many sheets (max {MAX_SHEETS})"));
        }
        for s in &self.sheets {
            for (k, v) in &s.cells {
                if v.chars().count() > MAX_CELL_VALUE_LEN {
                    return Err(format!("Value in {}!{k} is too long (max {MAX_CELL_VALUE_LEN} chars)", s.name));
                }
            }
        }
        self.sanitize_lenient();
        if self.cell_count() > MAX_CELLS {
            return Err(format!("Too many cells (max {MAX_CELLS})"));
        }
        Ok(())
    }

    /// Compute every sheet.
    pub fn evaluate(&self) -> Vec<BTreeMap<String, Value>> {
        self.work().values
    }

    fn work(&self) -> Output {
        crate::numfmt::since_1904(self.date1904);
        let digits: Vec<_> = self.sheets.iter().map(|s| |k: &str| s.look(k)?.num.as_ref()?.digits()).collect();
        // From what they last were, or are in the file.
        let round = self.round.as_ref().map(|r| {
            let mut r = r.clone();
            for (i, s) in self.sheets.iter().enumerate() {
                for (k, v) in s.kept.0.iter().filter(|(k, v)| s.cells.get(*k) == Some(&v.raw)) {
                    r.last.entry((i, k.clone())).or_insert_with(|| v.value.clone());
                }
            }
            r
        });
        let run = |hidden: &[BTreeSet<u32>]| {
            let mut input: Vec<Input> = (self.sheets.iter().zip(&digits).enumerate())
                .map(|(i, (s, d))| Input {
                    arrays: Some(&s.arrays.0).filter(|a| !a.is_empty()),
                    kept: Some(&s.kept.0).filter(|k| !k.is_empty()),
                    hidden: hidden.get(i).filter(|h| !h.is_empty()),
                    concealed: Some(&s.hidden_rows).filter(|h| !h.is_empty()),
                    digits: self.as_shown.then_some(d as &dyn Fn(&str) -> Option<i32>),
                    ..Input::new(&s.name, &s.cells)
                })
                .collect();
            input.extend(self.outside.sheets.iter().map(|s| Input::new(&s.name, &s.cells)));
            let mut out = eval::evaluate(&input, &self.names, &self.tables, round.as_ref());
            out.values.truncate(self.sheets.len());
            out
        };
        let out = run(&[]);
        // Some functions leave out the rows a filter hides, and what is hidden follows from
        // the values.
        let filtered = self.sheets.iter().any(|s| !s.sifted.is_empty() || s.filter.as_ref().is_some_and(|f| !f.columns.is_empty())) || self.tables.iter().any(|t| t.filtered);
        let asks = |v: &String| v.starts_with('=') && ["SUBTOT", "AGGREGA"].iter().any(|w| v.as_bytes().windows(w.len()).any(|x| x.eq_ignore_ascii_case(w.as_bytes())));
        if !filtered || !self.sheets.iter().flat_map(|s| s.cells.values()).any(asks) {
            return out;
        }
        let hidden: Vec<BTreeSet<u32>> = self.sheets.iter().zip(&out.values).map(|(s, v)| self.left_out(s, v)).collect();
        run(&hidden)
    }

    /// The rows of a sheet that filters hide, its own and those of tables.
    pub fn left_out(&self, s: &Sheet, values: &BTreeMap<String, Value>) -> BTreeSet<u32> {
        let mut h = hidden_rows(s, values);
        for t in self.tables.iter().filter(|t| t.filtered && t.sheet == s.name) {
            h.extend(s.hidden_rows.range(t.area.0.row..=t.area.1.row.max(t.area.0.row)));
        }
        h.extend(s.sifted.intersection(&s.hidden_rows));
        h
    }

    /// After reading: a filter lets through what formulas come to now, where the file has
    /// what they came to then.
    pub fn meet_filters(&mut self) {
        // By sheet and column: what a value of the file is by now.
        type Moved = Vec<(usize, String, BTreeMap<String, BTreeSet<String>>)>;
        let asked = |s: &Sheet| -> Vec<(String, u32, Pos, Pos)> {
            let Some((f, (a, b))) = s.filter.as_ref().and_then(|f| Some((f, parse_range(&f.range, s.rows)?))) else { return Vec::new() };
            f.columns.iter().filter(|c| c.1.values.is_some()).filter_map(|(k, _)| Some((k.clone(), col_index(k)?, a, b))).collect()
        };
        let kept = |s: &Sheet, row: u32, col: u32| {
            let k = ref_name(Pos { row, col });
            s.kept.0.get(&k).filter(|k2| s.cells.get(&k) == Some(&k2.raw)).map(|v| (k, filter_text(Some(&v.value))))
        };
        if !self.as_shown && !self.sheets.iter().any(|s| asked(s).iter().any(|(_, c, a, b)| (a.row + 1..=b.row).any(|r| kept(s, r, *c).is_some()))) {
            return;
        }
        let values = self.evaluate();
        let mut moved: Moved = Vec::new();
        for (i, s) in self.sheets.iter().enumerate() {
            for (letter, c, a, b) in asked(s) {
                let mut now: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
                for row in a.row + 1..=b.row {
                    let (was, k) = match kept(s, row, c) {
                        Some((k, was)) => (was, k),
                        None => {
                            let k = ref_name(Pos { row, col: c });
                            // Counting with what it shows, a number is not what was typed.
                            let typed = s.cells.get(&k).filter(|r| self.as_shown && !r.starts_with('=')).map(|r| engine::parse_value(r));
                            (filter_text(typed.as_ref().or(values[i].get(&k))), k)
                        }
                    };
                    now.entry(was).or_default().insert(filter_text(values[i].get(&k)));
                }
                moved.push((i, letter, now));
            }
        }
        for (i, letter, now) in moved {
            let list = self.sheets[i].filter.as_mut().and_then(|f| f.columns.get_mut(&letter)).and_then(|c| c.values.as_mut());
            if let Some(list) = list {
                let new: BTreeSet<String> = list.iter().flat_map(|v| now.get(v).cloned().unwrap_or_else(|| [v.clone()].into())).collect();
                if new != list.iter().cloned().collect() {
                    *list = new.into_iter().collect();
                }
            }
        }
    }

    /// Compute every sheet; from now on a value of the file stands for a formula this
    /// engine cannot read only while the cells it reads are what they are now.
    pub fn settle(&mut self) -> Vec<BTreeMap<String, Value>> {
        let out = self.work();
        if let Some(r) = self.round.as_mut().filter(|_| out.rounds) {
            let sheets = &self.sheets;
            r.last = out.values.iter().enumerate().flat_map(|(i, v)| v.iter().filter(move |(k, _)| sheets[i].cells.get(*k).is_some_and(|c| c.starts_with('='))).map(move |(k, v)| ((i, k.clone()), v.clone()))).collect();
        }
        if self.sheets.iter().any(|s| s.kept.0.values().any(|k| k.seen.is_none())) {
            let mut left: Vec<BTreeMap<String, Kept>> = self.sheets.iter_mut().map(|s| std::mem::take(&mut s.kept.0)).collect();
            for (i, cell, n) in out.seen {
                if let Some(mut k) = left.get_mut(i).and_then(|l| l.remove(&cell)) {
                    k.seen = k.seen.or(Some(n));
                    self.sheets[i].kept.0.insert(cell, k);
                }
            }
        }
        out.values
    }

    /// Writes the plain formulas of a file as they are written here ([`engine::Forms`]).
    pub fn from_file(&mut self, ods: bool) {
        let forms = engine::Forms::new(self, ods);
        let new: Vec<(usize, String, String)> = self
            .sheets
            .iter()
            .enumerate()
            .flat_map(|(i, s)| s.cells.iter().filter(|(k, _)| s.array_at(k).is_none()).map(move |(k, v)| (i, k, v)))
            .filter_map(|(i, k, v)| Some((i, k.clone(), forms.read(v, i, parse_ref(k)?)?)))
            .collect();
        drop(forms);
        for (i, k, v) in new {
            let s = &mut self.sheets[i];
            if let Some(kept) = s.kept.0.get_mut(&k) {
                kept.raw = v.clone();
            }
            s.cells.insert(k, v);
        }
    }

    /// Names and tables after the sheet `old` was renamed, or deleted.
    fn names_follow(&mut self, old: &str, new: Option<&str>) {
        let is = |s: &str| s.eq_ignore_ascii_case(old);
        if new.is_none() {
            self.names.retain(|n| !n.sheet.as_deref().is_some_and(is));
            self.tables.retain(|t| !is(&t.sheet));
        }
        for n in &mut self.names {
            let body = engine::rename_sheet_in_formula(&format!("={}", n.body), old, new);
            n.body = body[1..].to_string();
            if let (Some(s), Some(new)) = (&mut n.sheet, new) {
                if is(s) {
                    *s = new.into();
                }
            }
        }
        for t in self.tables.iter_mut().filter(|t| is(&t.sheet)) {
            t.sheet = new.unwrap_or_default().into();
        }
    }

    /* ── sheet operations ───────────────────────────────────── */

    fn unique_name(&self, wanted: &str, skip: Option<usize>) -> String {
        let base = clean_sheet_name(&short(wanted)).unwrap_or_else(|| "Sheet".into());
        let taken = |n: &str| self.sheets.iter().enumerate().any(|(i, s)| Some(i) != skip && s.name.eq_ignore_ascii_case(n));
        if !taken(&base) {
            return base;
        }
        let stem: String = base.chars().take(MAX_NAME_LEN - 4).collect();
        (2..1000).map(|n| format!("{stem} {n}")).find(|n| !taken(n)).unwrap_or(base)
    }

    /// Gives every sheet and chart without a number of its own one.
    pub fn mark(&mut self) {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        for s in &mut self.sheets {
            for o in std::iter::once(&mut s.origin).chain(s.charts.iter_mut().map(|c| &mut c.origin)) {
                if o.id == 0 {
                    o.id = NEXT.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
    }

    /// The next free `Sheet<n>` name.
    pub fn next_sheet_name(&self) -> String {
        (self.sheets.len() + 1..).map(|n| format!("Sheet{n}")).find(|n| !self.sheets.iter().any(|s| s.name.eq_ignore_ascii_case(n))).unwrap()
    }

    /// Add a sheet at `position` (end by default); returns its index.
    pub fn add_sheet(&mut self, name: Option<&str>, position: Option<usize>) -> Result<usize, String> {
        if self.sheets.len() >= MAX_SHEETS {
            return Err(format!("A workbook holds at most {MAX_SHEETS} sheets"));
        }
        let name = match name {
            Some(n) if !n.trim().is_empty() => self.unique_name(n, None),
            _ => self.next_sheet_name(),
        };
        let at = position.unwrap_or(self.sheets.len()).min(self.sheets.len());
        let mut new = Sheet::named(&name);
        new.under.cols.extend(self.plain.clone().map(|f| (0, MAX_COLS - 1, f.into())));
        self.sheets.insert(at, new);
        if self.active >= at && self.sheets.len() > 1 && at <= self.active {
            self.active += 1;
        }
        Ok(at)
    }

    /// Rename a sheet; formulas that read it follow.
    pub fn rename_sheet(&mut self, idx: usize, new_name: &str) -> Result<String, String> {
        let clean = clean_sheet_name(&short(new_name)).ok_or_else(|| "A sheet name cannot be empty or use : \\ / ? * [ ]".to_string())?;
        if self.sheets.iter().enumerate().any(|(i, s)| i != idx && s.name.eq_ignore_ascii_case(&clean)) {
            return Err(format!("There is already a sheet called \"{clean}\""));
        }
        let old = self.sheets.get(idx).ok_or("No such sheet")?.name.clone();
        self.sheets.iter_mut().for_each(|s| s.follow(&old, Some(&clean)));
        self.sheets[idx].name = clean.clone();
        self.charts_follow(&old, Some(&clean));
        self.names_follow(&old, Some(&clean));
        Ok(clean)
    }

    /// Shortens the names of sheets that not every program takes.
    pub fn shorten_names(&mut self) {
        for i in 0..self.sheets.len() {
            if self.sheets[i].name.chars().count() > MAX_NAME_LEN {
                let name = self.unique_name(&self.sheets[i].name.clone(), Some(i));
                let _ = self.rename_sheet(i, &name);
            }
        }
    }

    /// Charts reading the sheet `old` read it by its new name, or nothing any more.
    pub fn charts_follow(&mut self, old: &str, new: Option<&str>) {
        self.sheets.iter_mut().flat_map(|s| &mut s.charts).for_each(|c| c.lines_follow(old, new));
    }

    /// Delete a sheet (never the last one); refs to it become `#REF!`.
    pub fn delete_sheet(&mut self, idx: usize) -> Result<Sheet, String> {
        if self.sheets.len() <= 1 {
            return Err("A workbook keeps at least one sheet".into());
        }
        if idx >= self.sheets.len() {
            return Err("No such sheet".into());
        }
        let removed = self.sheets.remove(idx);
        self.sheets.iter_mut().for_each(|s| s.follow(&removed.name, None));
        self.charts_follow(&removed.name, None);
        self.names_follow(&removed.name, None);
        if self.active >= self.sheets.len() || self.active > idx {
            self.active = self.active.saturating_sub(1).min(self.sheets.len() - 1);
        }
        Ok(removed)
    }

    /// Copy a sheet next to itself (`Name (2)`); returns the copy's index.
    pub fn duplicate_sheet(&mut self, idx: usize, name: Option<&str>) -> Result<usize, String> {
        if self.sheets.len() >= MAX_SHEETS {
            return Err(format!("A workbook holds at most {MAX_SHEETS} sheets"));
        }
        let mut copy = self.sheets.get(idx).ok_or("No such sheet")?.clone();
        if self.cell_count() + copy.cells.len() > MAX_CELLS {
            return Err(format!("Too many cells (max {MAX_CELLS})"));
        }
        let wanted = name.map(str::to_string).unwrap_or_else(|| format!("{} (2)", copy.name));
        copy.name = self.unique_name(&wanted, None);
        copy.origin = Origin { of: copy.origin.id, ..Default::default() };
        for c in &mut copy.charts {
            c.id = new_chart_id();
            c.origin = Origin { of: c.origin.id, ..Default::default() };
        }
        self.sheets.insert(idx + 1, copy);
        Ok(idx + 1)
    }

    /// Move a sheet to another position (formulas are by name: untouched).
    pub fn move_sheet(&mut self, idx: usize, to: usize) -> Result<usize, String> {
        if idx >= self.sheets.len() {
            return Err("No such sheet".into());
        }
        let to = to.min(self.sheets.len() - 1);
        let active_name = self.sheets.get(self.active).map(|s| s.name.clone());
        let s = self.sheets.remove(idx);
        self.sheets.insert(to, s);
        if let Some(n) = active_name {
            self.active = self.sheets.iter().position(|s| s.name == n).unwrap_or(0);
        }
        Ok(to)
    }
}

/// A valid sheet name (trimmed, not longer than files have them, none of `: \ / ? * [ ]`,
/// not starting or ending with `'`), or None.
pub fn clean_sheet_name(name: &str) -> Option<String> {
    let n: String = name.trim().chars().filter(|c| !c.is_control()).take(MAX_FILE_NAME_LEN).collect();
    let n = n.trim().trim_matches('\'').trim().to_string();
    if n.is_empty() || n.contains([':', '\\', '/', '?', '*', '[', ']']) {
        return None;
    }
    Some(n)
}

/// As much of a name as every program takes.
fn short(name: &str) -> String {
    name.trim().chars().take(MAX_NAME_LEN).collect()
}

pub fn new_chart_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..8].to_string()
}

pub fn sanitize_chart(c: &mut Chart) {
    if !CHART_KINDS.contains(&c.kind.as_str()) {
        c.kind = "column".into();
    }
    c.title = c.title.chars().take(120).collect();
    // Files have charts as small as a word and as large as a poster.
    c.width = c.width.clamp(24, 8000);
    c.height = c.height.clamp(24, 8000);
    if parse_ref(&c.anchor).is_none() {
        c.anchor = "E2".into();
    }
    c.anchor = c.anchor.to_uppercase();
    c.range = c.range.trim().to_uppercase().replace('$', "");
    // As many series as a chart takes, and the names beside them.
    if let Some((a, mut b)) = parse_range(&c.range, MAX_ROWS) {
        let most = a.col + crate::chart::LINES_MAX as u32;
        if b.col > most {
            b.col = most;
            c.range = format!("{}:{}", ref_name(a), ref_name(b));
        }
    }
}

fn parse_legacy_cells(json: &str) -> BTreeMap<String, String> {
    if json.trim().is_empty() {
        return BTreeMap::new();
    }
    // Rows written before intake normalization may contain JSON numbers.
    serde_json::from_str::<BTreeMap<String, Json>>(json)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(k, v)| {
            let s = match v {
                Json::String(s) => s,
                Json::Number(n) => n.to_string(),
                Json::Bool(b) => b.to_string(),
                _ => return None,
            };
            Some((k, s))
        })
        .collect()
}

/* ── formatting a range ─────────────────────────────────────── */

/// A change to the formats of a range: each `Some` field is set (an empty
/// string or `none` clears it); `clear` first resets everything.
#[derive(Debug, Clone, Default)]
pub struct FormatPatch {
    pub clear: bool,
    pub b: Option<bool>,
    pub i: Option<bool>,
    pub u: Option<bool>,
    pub s: Option<bool>,
    pub color: Option<Option<String>>,
    pub fill: Option<Option<String>>,
    pub align: Option<Option<String>>,
    pub valign: Option<Option<String>>,
    pub wrap: Option<bool>,
    /// `all`, `outer`, `inner`, `none`, `top`, `bottom`, `left`, `right`,
    /// with a style.
    pub border: Option<(String, String)>,
    pub num: Option<Option<NumFormat>>,
    pub size: Option<Option<f32>>,
    pub turn: Option<i16>,
    pub indent: Option<u8>,
    pub font: Option<Option<String>>,
}

impl FormatPatch {
    pub fn is_empty(&self) -> bool {
        !self.clear
            && self.b.is_none()
            && self.i.is_none()
            && self.u.is_none()
            && self.s.is_none()
            && self.color.is_none()
            && self.fill.is_none()
            && self.align.is_none()
            && self.valign.is_none()
            && self.wrap.is_none()
            && self.border.is_none()
            && self.num.is_none()
            && self.size.is_none()
            && self.turn.is_none()
            && self.indent.is_none()
            && self.font.is_none()
    }
}

/// Apply a patch to every cell of a range; returns how many cells changed.
pub fn format_range(sheet: &mut Sheet, a: Pos, b: Pos, patch: &FormatPatch) -> usize {
    let mut changed = 0;
    for row in a.row..=b.row {
        for col in a.col..=b.col {
            let key = ref_name(Pos { row, col });
            let had = sheet.look(&key).cloned().unwrap_or_default();
            // Whether it is protected is not a look.
            let mut f = if patch.clear { CellFormat { unlocked: had.unlocked, formula_hidden: had.formula_hidden, ..Default::default() } } else { had };
            if let Some(v) = patch.b { f.b = v; }
            if let Some(v) = patch.i { f.i = v; }
            if let Some(v) = patch.u { f.u = v; }
            if let Some(v) = patch.s { f.s = v; }
            if let Some(v) = &patch.color { f.color = v.clone(); }
            if let Some(v) = &patch.fill { f.fill = v.clone(); }
            if let Some(v) = &patch.align { f.align = v.clone(); }
            if let Some(v) = &patch.valign { f.valign = v.clone(); }
            if let Some(v) = patch.wrap { f.wrap = v; }
            if let Some(v) = &patch.num { f.num = v.clone(); }
            if let Some(v) = &patch.size { f.size = *v; }
            if let Some(v) = patch.turn { f.turn = v; }
            if let Some(v) = patch.indent { f.indent = v; }
            if let Some(v) = &patch.font { f.font = v.clone(); }
            if let Some((mode, style)) = &patch.border {
                let mut bd = f.border.clone().unwrap_or_default();
                let st = Some(style.clone());
                let (top, bottom, left, right) = (row == a.row, row == b.row, col == a.col, col == b.col);
                match mode.as_str() {
                    "all" => bd = Borders { top: st.clone(), right: st.clone(), bottom: st.clone(), left: st },
                    "outer" => {
                        if top { bd.top = st.clone(); }
                        if bottom { bd.bottom = st.clone(); }
                        if left { bd.left = st.clone(); }
                        if right { bd.right = st; }
                    }
                    "inner" => {
                        if !top { bd.top = st.clone(); }
                        if !bottom { bd.bottom = st.clone(); }
                        if !left { bd.left = st.clone(); }
                        if !right { bd.right = st; }
                    }
                    "top" if top => bd.top = st,
                    "bottom" if bottom => bd.bottom = st,
                    "left" if left => bd.left = st,
                    "right" if right => bd.right = st,
                    "none" => bd = Borders::default(),
                    _ => {}
                }
                f.border = if bd.is_empty() { None } else { Some(bd) };
            }
            f.sanitize();
            if sheet.look(&key).map_or(!f.is_empty(), |l| *l != f) {
                changed += 1;
            }
            sheet.set_look(&key, Some(f));
        }
    }
    changed
}

/// The number format a word names: `number`, `percent`, `currency`, `date`,
/// `time`, `datetime`, `text`, `general` (or a format code like `0.00%`).
pub fn num_format_from(kind: &str, decimals: Option<u8>, thousands: Option<bool>, symbol: Option<String>) -> Option<Option<NumFormat>> {
    let k = kind.trim().to_lowercase();
    let k = match k.as_str() {
        "none" | "plain" | "" => "general".to_string(),
        "percentage" | "%" => "percent".into(),
        "money" | "eur" | "euro" | "usd" | "dollar" => "currency".into(),
        "integer" | "decimal" | "float" => "number".into(),
        "date_time" | "date-time" | "timestamp" => "datetime".into(),
        other => other.to_string(),
    };
    if k == "general" {
        return Some(None);
    }
    if crate::numfmt::KINDS.contains(&k.as_str()) {
        let symbol = if k == "currency" {
            Some(symbol.unwrap_or_else(|| if kind.to_lowercase().contains("usd") || kind.to_lowercase().contains("dollar") { "$".into() } else { "€".into() }))
        } else {
            None
        };
        let decimals = decimals.or(match k.as_str() {
            "number" | "currency" => Some(2),
            "percent" => Some(0),
            _ => None,
        });
        return Some(Some(NumFormat { kind: k.clone(), decimals, thousands: thousands.unwrap_or(k == "currency"), symbol, code: None }));
    }
    // A format code.
    NumFormat::from_code(kind).map(Some)
}

/* ── sorting ────────────────────────────────────────────────── */

/// Sort the rows of a range by one or more columns (absolute column
/// indexes, `true` = descending). `header` keeps the first row in place.
/// Values and formats move with their row; formulas are shifted by the rows
/// they moved. Empty cells sort last either way. Returns the rows sorted.
pub fn sort_range(
    sheet: &mut Sheet,
    values: &BTreeMap<String, Value>,
    a: Pos,
    b: Pos,
    keys: &[(u32, bool)],
    header: bool,
) -> Result<usize, String> {
    if keys.is_empty() {
        return Err("Name the column to sort by".into());
    }
    for (c, _) in keys {
        if *c < a.col || *c > b.col {
            return Err(format!("Sort column {} is outside the range", col_name(*c)));
        }
    }
    let first = if header { a.row + 1 } else { a.row };
    if first > b.row {
        return Ok(0);
    }
    if sheet.merged.iter().any(|(p, q)| p.row <= b.row && q.row >= first && p.col <= b.col && q.col >= a.col) {
        return Err("The range has merged cells".into());
    }
    let inside = |k: &str| parse_ref(k).is_some_and(|p| (first..=b.row).contains(&p.row) && (a.col..=b.col).contains(&p.col));
    if sheet.arrays.0.iter().any(|(k, x)| !x.held.is_empty() && sheet.array_at(k).is_some() && (inside(k) || x.held.iter().any(|h| inside(&h.0)))) {
        return Err("The range has cells of an array formula".into());
    }
    let rows: Vec<u32> = (first..=b.row).collect();
    let value_at = |row: u32, col: u32| values.get(&ref_name(Pos { row, col })).cloned().unwrap_or(Value::Empty);
    let mut order = rows.clone();
    order.sort_by(|&x, &y| {
        for &(col, desc) in keys {
            let (vx, vy) = (value_at(x, col), value_at(y, col));
            let ex = matches!(vx, Value::Empty) || matches!(&vx, Value::Text(s) if s.is_empty());
            let ey = matches!(vy, Value::Empty) || matches!(&vy, Value::Text(s) if s.is_empty());
            let ord = match (ex, ey) {
                (true, true) => std::cmp::Ordering::Equal,
                (true, false) => std::cmp::Ordering::Greater,
                (false, true) => std::cmp::Ordering::Less,
                _ => {
                    let o = engine::compare(&vx, &vy);
                    if desc { o.reverse() } else { o }
                }
            };
            if ord != std::cmp::Ordering::Equal {
                return ord;
            }
        }
        std::cmp::Ordering::Equal
    });
    // Take the rows out, then put them back in their new order.
    let mut taken: Vec<(BTreeMap<u32, String>, BTreeMap<u32, CellFormat>)> = Vec::new();
    for &row in &rows {
        let mut cells = BTreeMap::new();
        let mut fmts = BTreeMap::new();
        for col in a.col..=b.col {
            let key = ref_name(Pos { row, col });
            if let Some(v) = sheet.cells.remove(&key) {
                cells.insert(col, v);
            }
            if let Some(f) = sheet.look(&key) {
                fmts.insert(col, f.clone());
            }
            sheet.formats.remove(&key);
        }
        taken.push((cells, fmts));
    }
    for (i, &src_row) in order.iter().enumerate() {
        let dst_row = rows[i];
        let (cells, fmts) = &taken[(src_row - first) as usize];
        for (col, v) in cells {
            let moved = if v.trim_start().starts_with('=') {
                engine::shift_formula(v, dst_row as i64 - src_row as i64, 0)
            } else {
                v.clone()
            };
            sheet.cells.insert(ref_name(Pos { row: dst_row, col: *col }), moved);
        }
        for col in a.col..=b.col {
            sheet.set_look(&ref_name(Pos { row: dst_row, col }), fmts.get(&col).cloned());
        }
    }
    Ok(rows.len())
}

/* ── filters ────────────────────────────────────────────────── */

/// The text a filter compares: the computed value as plain text.
pub fn filter_text(v: Option<&Value>) -> String {
    v.map(Value::to_text).unwrap_or_default()
}

/// A value as files name it in a filter: a day, or the text its cell shows.
fn filter_word(look: Option<&CellFormat>, v: &Value) -> FilterWord {
    let num = look.and_then(|l| l.num.as_ref()).filter(|n| n.kind != "general");
    match (v, num) {
        (Value::Number(n), Some(f)) if matches!(f.kind.as_str(), "date" | "datetime") => {
            let (y, m, d) = crate::numfmt::ymd_from_serial(*n);
            FilterWord::Day(y, m, d)
        }
        (Value::Number(n), Some(f)) => FilterWord::Text(crate::numfmt::format_with_code(*n, &f.code())),
        _ => FilterWord::Text(v.to_text()),
    }
}

/// The values chosen in column `col` of a sheet's filter as files name them.
pub fn filter_words(sheet: &Sheet, values: &BTreeMap<String, Value>, col: u32, chosen: &[String]) -> Vec<FilterWord> {
    let mut left: BTreeSet<&String> = chosen.iter().collect();
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    let rows = sheet.filter.as_ref().and_then(|f| parse_range(&f.range, sheet.rows)).map_or(1..1, |(a, b)| a.row + 1..b.row + 1);
    for row in rows {
        let k = ref_name(Pos { row, col });
        let Some(v) = values.get(&k) else { continue };
        let plain = filter_text(Some(v));
        if !chosen.contains(&plain) {
            continue;
        }
        left.remove(&plain);
        let word = filter_word(sheet.look(&k), v);
        let id = match &word {
            FilterWord::Text(t) => t.clone(),
            FilterWord::Day(y, m, d) => format!("{y}-{m}-{d}"),
        };
        if seen.insert(id) {
            out.push(word);
        }
    }
    // What no cell holds now, and the empty ones.
    out.extend(chosen.iter().filter(|c| left.contains(c)).map(|c| FilterWord::Text(c.clone())));
    out
}

/// Before the year, month or day of a filter that lets all days of it through, while a
/// file is read.
pub(crate) const DAYS: char = '\u{1}';

/// After reading: the values a filter lets through are known by what cells hold, not by what
/// they show. What the file shows its filter lets through, however it says so.
pub fn read_filter(sheet: &mut Sheet) {
    let Some(f) = &sheet.filter else { return };
    let Some((a, b)) = parse_range(&f.range, sheet.rows) else { return };
    let mut new: Vec<(String, Vec<String>)> = Vec::new();
    for (letter, c) in &f.columns {
        let (Some(col), Some(list)) = (col_index(letter), &c.values) else { continue };
        let mut found = BTreeSet::new();
        let mut used = BTreeSet::new();
        for row in a.row + 1..=b.row {
            let k = ref_name(Pos { row, col });
            let v = match sheet.cells.get(&k) {
                Some(raw) if raw.starts_with('=') => sheet.kept.0.get(&k).map_or(Value::Empty, |k| k.value.clone()),
                Some(raw) => engine::parse_value(raw),
                None => Value::Empty,
            };
            let plain = filter_text(Some(&v));
            let word = match filter_word(sheet.look(&k), &v) {
                FilterWord::Text(t) => t,
                FilterWord::Day(y, m, d) => format!("{y:04}-{m:02}-{d:02}"),
            };
            let day = |l: &&String| l.strip_prefix(DAYS).is_some_and(|l| matches!(filter_word(sheet.look(&k), &v), FilterWord::Day(..)) && word.starts_with(l));
            let said = list.iter().find(|l| **l == word || day(l)).or_else(|| list.iter().find(|l| **l == plain));
            if let Some(l) = said {
                used.insert(l.clone());
            }
            if said.is_some() || !sheet.hidden_rows.contains(&row) {
                found.insert(plain);
            }
        }
        let mut now: Vec<String> = list.iter().filter(|l| !used.contains(*l) && !l.starts_with(DAYS)).cloned().collect();
        now.extend(found.into_iter().filter(|p| !list.contains(p) || used.contains(p)));
        new.push((letter.clone(), now));
    }
    if let Some(f) = &mut sheet.filter {
        for (letter, list) in new {
            if let Some(c) = f.columns.get_mut(&letter) {
                c.values = Some(list);
            }
        }
    }
}

/// The rows a sheet's filter hides.
pub fn hidden_rows(sheet: &Sheet, values: &BTreeMap<String, Value>) -> BTreeSet<u32> {
    let mut hidden = BTreeSet::new();
    let Some(f) = &sheet.filter else { return hidden };
    let Some((a, b)) = parse_range(&f.range, sheet.rows) else { return hidden };
    type Asked = (engine::Criterion, Option<(bool, engine::Criterion)>);
    let conds: Vec<(u32, &FilterCol, Option<Asked>)> = f
        .columns
        .iter()
        .filter_map(|(k, fc)| {
            let c = col_index(k)?;
            let of = |s: &str| engine::Criterion::new(&Value::Text(s.to_string()));
            let crit = fc.condition.as_deref().filter(|s| !s.trim().is_empty()).map(|s| (of(s), fc.second.as_ref().map(|(both, s)| (*both, of(s)))));
            Some((c, fc, crit))
        })
        .collect();
    // What the file hides in a filtered list, its filter hides: it may be of a kind that is
    // not known here.
    if !conds.is_empty() {
        hidden.extend(sheet.hidden_rows.range((a.row + 1).min(b.row)..=b.row));
    }
    for row in a.row + 1..=b.row {
        for (col, fc, crit) in &conds {
            let v = values.get(&ref_name(Pos { row, col: *col }));
            let text = filter_text(v);
            let by_values = fc.values.as_ref().is_some_and(|vals| !vals.contains(&text));
            let v = v.unwrap_or(&Value::Empty);
            let by_cond = crit.as_ref().is_some_and(|(c, second)| {
                let first = c.matches(v);
                !second.as_ref().map_or(first, |(both, c)| if *both { first && c.matches(v) } else { first || c.matches(v) })
            });
            if by_values || by_cond {
                hidden.insert(row);
                break;
            }
        }
    }
    hidden
}

/// The rows that do not show: those the filter hides and those hidden by hand.
pub fn unseen_rows(sheet: &Sheet, values: &BTreeMap<String, Value>) -> BTreeSet<u32> {
    let mut h = hidden_rows(sheet, values);
    h.extend(&sheet.hidden_rows);
    h
}

/* ── JSON for the AI ────────────────────────────────────────── */

/// A sheet's layout and look as the AI reads it (cells and values apart).
pub fn sheet_meta_json(sheet: &Sheet) -> Json {
    let mut m = serde_json::Map::new();
    m.insert("name".into(), json!(sheet.name));
    m.insert("rows".into(), json!(sheet.rows));
    m.insert("cols".into(), json!(sheet.cols));
    if sheet.freeze.rows > 0 || sheet.freeze.cols > 0 {
        m.insert("freeze".into(), json!(sheet.freeze));
    }
    if !sheet.hidden_rows.is_empty() {
        m.insert("hidden_rows".into(), json!(sheet.hidden_rows));
        if let Some(from) = sheet.hidden_rest {
            m.insert("hidden_from".into(), json!(from));
        }
    }
    if !sheet.hidden_cols.is_empty() {
        m.insert("hidden_cols".into(), json!(sheet.hidden_cols.iter().map(|c| col_name(*c)).collect::<Vec<_>>()));
    }
    if !sheet.formats.is_empty() {
        m.insert("formats".into(), json!(sheet.formats));
    }
    if !sheet.under.is_empty() {
        // The other cells of these rows and columns.
        let area = |(lo, hi): (u32, u32), s: &Span| json!({ "range": format!("{}{lo}:{}{hi}", col_name(s.0), col_name(s.1)), "format": *s.2 });
        let u = &sheet.under;
        let rows = u.rows.iter().flat_map(|(lo, (hi, l))| l.iter().map(move |s| area((*lo, *hi), s)));
        m.insert("area_formats".into(), rows.chain(u.cols.iter().map(|s| area((u.after + 1, MAX_ROWS), s))).take(200).collect());
    }
    if let Some(Json::Object(x)) = crate::extras::to_json(sheet) {
        m.extend(x);
    }
    if !sheet.charts.is_empty() {
        m.insert("charts".into(), json!(sheet.charts));
    }
    if let Some(f) = &sheet.filter {
        m.insert("filter".into(), json!(f));
    }
    Json::Object(m)
}

/* ── zip helpers shared by the codecs ───────────────────────── */

/// Largest single entry read out of an `.ods` / `.xlsx` archive.
pub const MAX_ZIP_ENTRY: u64 = 64 * 1024 * 1024;

/// One archive entry as text, refusing entries that inflate past the cap.
pub fn zip_text(archive: &mut zip::ZipArchive<std::io::Cursor<&[u8]>>, name: &str) -> Option<Result<String, String>> {
    use std::io::Read;
    // Names of parts do not mind their case.
    let own = archive.file_names().find(|n| *n == name).or_else(|| archive.file_names().find(|n| n.eq_ignore_ascii_case(name)))?.to_string();
    let file = archive.by_name(&own).ok()?;
    let mut buf = Vec::new();
    let read = file.take(MAX_ZIP_ENTRY + 1).read_to_end(&mut buf);
    Some(match read {
        Err(e) => Err(format!("cannot read {name}: {e}")),
        Ok(_) if buf.len() as u64 > MAX_ZIP_ENTRY => Err(format!("{name} is too large")),
        Ok(_) => String::from_utf8(buf).map_err(|_| format!("{name} is not UTF-8")),
    })
}

pub fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            // In an attribute they would be read as spaces.
            '\t' | '\n' | '\r' => out.push_str(&format!("&#{};", c as u32)),
            c if (c as u32) < 0x20 => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wb(sheets: &[(&str, &[(&str, &str)])]) -> Workbook {
        Workbook {
            sheets: sheets
                .iter()
                .map(|(n, cells)| Sheet { name: n.to_string(), cells: cells.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(), ..Default::default() })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn a_chart_of_a_whole_row_stays_within_bounds() {
        let mut c = Chart { range: "A1:XFD2".into(), ..Chart::default() };
        sanitize_chart(&mut c);
        assert_eq!(c.range, "A1:IV2");
        assert_eq!(crate::xlsx::chart_refs(&c, MAX_ROWS).unwrap().series.len(), 255);
    }

    #[test]
    fn narrow_and_wide_lines_of_files_stay() {
        let mut w = Workbook::default();
        w.sheets[0].col_widths = [("1", 7), ("2", 1500)].map(|(k, v)| (k.to_string(), v)).into();
        w.sheets[0].row_heights = [("1", 5), ("2", 540)].map(|(k, v)| (k.to_string(), v)).into();
        let was = w.clone();
        w.sanitize_lenient();
        assert_eq!((&w.sheets[0].col_widths, &w.sheets[0].row_heights), (&was.sheets[0].col_widths, &was.sheets[0].row_heights));
        for back in [crate::xlsx::import(&crate::xlsx::export(&w).unwrap()), crate::ods_io::import(&crate::ods_io::export(&w).unwrap())] {
            let s = &back.unwrap().sheets[0];
            for (k, v) in &was.sheets[0].col_widths {
                assert!(s.col_widths[k].abs_diff(*v) <= 1, "column {k}: {}", s.col_widths[k]);
            }
            for (k, v) in &was.sheets[0].row_heights {
                assert!(s.row_heights[k].abs_diff(*v) <= 1, "row {k}: {}", s.row_heights[k]);
            }
        }
    }

    #[test]
    fn old_rows_become_a_one_sheet_workbook() {
        let w = Workbook::load("", r#"{"A1":"x","B2":5}"#, r#"{"1":200,"99":0.2}"#, 100, 26);
        assert_eq!(w.sheets.len(), 1);
        assert_eq!(w.sheets[0].name, "Sheet1");
        assert_eq!(w.sheets[0].cells["B2"], "5");
        assert_eq!(w.sheets[0].col_widths["1"], 200);
        assert_eq!(w.sheets[0].col_widths["99"], MIN_COL_WIDTH);
        let json = w.to_json();
        assert_eq!(Workbook::load(&json, "", "", 1, 1), w);
    }

    #[test]
    fn sheets_are_renamed_deleted_duplicated_and_moved() {
        let mut w = wb(&[("Data", &[("A1", "2")]), ("Sum", &[("A1", "=Data!A1*2"), ("A2", "=SUM(Data!A1:A3)")])]);
        assert_eq!(w.rename_sheet(0, "My data").unwrap(), "My data");
        assert_eq!(w.sheets[1].cells["A1"], "='My data'!A1*2");
        assert!(w.rename_sheet(1, "my DATA").is_err());
        assert!(w.rename_sheet(1, "a/b").is_err());
        let i = w.duplicate_sheet(0, None).unwrap();
        assert_eq!(w.sheets[i].name, "My data (2)");
        assert_eq!(w.add_sheet(Some("Sum"), None).unwrap(), 3);
        assert_eq!(w.sheets[3].name, "Sum 2");
        w.move_sheet(3, 0).unwrap();
        assert_eq!(w.sheets[0].name, "Sum 2");
        let removed = w.delete_sheet(1).unwrap();
        assert_eq!(removed.name, "My data");
        let sum = w.sheets.iter().find(|s| s.name == "Sum").unwrap();
        assert_eq!(sum.cells["A1"], "=#REF!*2");
        let mut one = wb(&[("Only", &[])]);
        assert!(one.delete_sheet(0).is_err());
    }

    #[test]
    fn names_are_made_unique_and_valid() {
        let mut w = wb(&[("A", &[]), ("a", &[]), ("", &[]), ("x[1]", &[])]);
        w.sanitize_lenient();
        let names: Vec<&str> = w.sheets.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["A", "a (2)", "Sheet3", "Sheet4"]);
    }

    #[test]
    fn a_range_is_sorted_by_two_columns_with_a_header() {
        let mut w = wb(&[("S", &[
            ("A1", "Name"), ("B1", "Team"), ("C1", "Score"),
            ("A2", "Ann"), ("B2", "red"), ("C2", "7"),
            ("A3", "Bob"), ("B3", "blue"), ("C3", "9"),
            ("A4", "Cy"), ("B4", "red"), ("C4", "9"),
            ("A5", "Di"), ("B5", ""), ("C5", "1"),
            ("D2", "=C2*2"), ("D3", "=C3*2"), ("D4", "=C4*2"), ("D5", "=C5*2"),
        ])]);
        w.sheets[0].formats.insert("A3".into(), CellFormat { b: true, ..Default::default() }.into());
        let values = w.evaluate().remove(0);
        let (a, b) = parse_range("A1:D5", 100).unwrap();
        let n = sort_range(&mut w.sheets[0], &values, a, b, &[(1, false), (2, true)], true).unwrap();
        assert_eq!(n, 4);
        let s = &w.sheets[0];
        let col_a: Vec<&str> = (1..=5).map(|r| s.cells.get(&format!("A{r}")).map(String::as_str).unwrap_or("")).collect();
        assert_eq!(col_a, vec!["Name", "Bob", "Cy", "Ann", "Di"]);
        assert_eq!(s.cells["D2"], "=C2*2");
        assert!(s.formats["A2"].b);
        assert!(!s.formats.contains_key("A3"));
    }

    #[test]
    fn a_filter_lets_whole_years_and_months_through() {
        let mut s = Sheet::named("One");
        for (k, v) in [("A1", "Day"), ("A2", "42796.25"), ("A3", "42536.5"), ("A4", "41913.5"), ("A5", "41883")] {
            s.cells.insert(k.into(), v.into());
            s.formats.insert(k.into(), CellFormat { num: Some(NumFormat { kind: "date".into(), ..Default::default() }), ..Default::default() }.into());
        }
        // Row 2 is hidden by hand, rows 3 and 5 by the filter.
        s.hidden_rows.extend([2, 3, 5]);
        let list = ["2017", "2014-10"].map(|d| format!("{DAYS}{d}"));
        s.filter = Some(Filter { range: "A1:A5".into(), columns: [("A".to_string(), FilterCol { values: Some(list.to_vec()), ..Default::default() })].into() });
        read_filter(&mut s);
        let mut got = s.filter.unwrap().columns["A"].values.clone().unwrap();
        got.sort();
        assert_eq!(got, ["41913.5", "42796.25"]);
    }

    #[test]
    fn a_filter_hides_rows_by_value_and_condition() {
        let mut w = wb(&[("S", &[("A1", "Fruit"), ("B1", "Kg"), ("A2", "apple"), ("B2", "5"), ("A3", "pear"), ("B3", "50"), ("A4", "apple"), ("B4", "80")])]);
        w.sheets[0].filter = Some(Filter {
            range: "A1:B4".into(),
            columns: [("A".to_string(), FilterCol { values: Some(vec!["apple".into()]), ..Default::default() })].into_iter().collect(),
        });
        let values = w.evaluate().remove(0);
        assert_eq!(hidden_rows(&w.sheets[0], &values), [3].into_iter().collect());
        w.sheets[0].filter.as_mut().unwrap().columns.insert("B".into(), FilterCol { condition: Some(">10".into()), ..Default::default() });
        assert_eq!(hidden_rows(&w.sheets[0], &values), [2, 3].into_iter().collect());
    }

    #[test]
    fn cells_look_as_their_columns() {
        let red = CellFormat { fill: Some("#ff0000".into()), ..Default::default() };
        let mut s = Sheet { under: Under { rows: [(5, (5, Vec::new()))].into(), cols: vec![(1, 2, red.clone().into())], after: 0 }, ..Default::default() };
        assert_eq!(s.look("B9"), Some(&red));
        assert_eq!((s.look("B5"), s.look("D9")), (None, None));
        s.set_look("B9", None);
        assert_eq!((s.look("B9"), s.formats.len()), (None, 1));
        s.set_look("B9", Some(red.clone()));
        assert!(s.formats.is_empty());
        let at = |r, c| Pos { row: r, col: c };
        format_range(&mut s, at(1, 1), at(1, 1), &FormatPatch { b: Some(true), ..Default::default() });
        assert_eq!(s.look("B1"), Some(&CellFormat { b: true, ..red.clone() }));
        format_range(&mut s, at(2, 1), at(2, 1), &FormatPatch { clear: true, ..Default::default() });
        assert_eq!(s.look("B2"), None);
        s.cells.extend([("B1".to_string(), "2".to_string()), ("B2".to_string(), "1".to_string())]);
        let values = [("B1".to_string(), Value::Number(2.0)), ("B2".to_string(), Value::Number(1.0))].into();
        sort_range(&mut s, &values, at(1, 1), at(2, 1), &[(1, false)], false).unwrap();
        assert_eq!((s.look("B1"), s.look("B2").map(|f| f.b)), (None, Some(true)));
    }

    #[test]
    fn ranges_take_formats() {
        let mut s = Sheet::default();
        let (a, b) = parse_range("A1:B2", 100).unwrap();
        let patch = FormatPatch { b: Some(true), fill: Some(Some("#FF0".into())), border: Some(("outer".into(), "thin".into())), ..Default::default() };
        assert_eq!(format_range(&mut s, a, b, &patch), 4);
        assert_eq!(s.formats["A1"].fill.as_deref(), Some("#ffff00"));
        let a1 = s.formats["A1"].border.clone().unwrap();
        assert_eq!((a1.top.as_deref(), a1.left.as_deref(), a1.right.as_deref()), (Some("thin"), Some("thin"), None));
        let clear = FormatPatch { clear: true, ..Default::default() };
        format_range(&mut s, a, b, &clear);
        assert!(s.formats.is_empty());
        let nf = num_format_from("currency", None, None, None).unwrap().unwrap();
        assert_eq!((nf.kind.as_str(), nf.decimals, nf.symbol.as_deref()), ("currency", Some(2), Some("€")));
        assert_eq!(num_format_from("general", None, None, None), Some(None));
        assert_eq!(num_format_from("0.000", None, None, None).unwrap().unwrap().decimals, Some(3));
    }

    #[test]
    fn a_sheet_hidden_to_its_end_stays_so() {
        let mut w = Workbook::default();
        let s = &mut w.sheets[0];
        s.cells.insert("A1".into(), "1".into());
        s.hidden_rows.insert(3);
        s.hide_rest(11);
        assert!(s.hidden_rows.contains(&11) && s.hidden_rows.contains(&s.rows) && !s.hidden_rows.contains(&10));
        // One of them shown again, and something in a row further down.
        s.hidden_rows.remove(&12);
        s.cells.insert("B5000".into(), "2".into());
        s.fit();
        assert!(s.hidden_rows.contains(&5000) && !s.hidden_rows.contains(&12));
        let want = s.hidden_to(9000);
        for ods in [false, true] {
            let bytes = if ods { crate::ods_io::export(&w) } else { crate::xlsx::export(&w) }.unwrap();
            let back = if ods { crate::ods_io::import(&bytes) } else { crate::xlsx::import(&bytes) }.unwrap();
            assert_eq!(back.sheets[0].hidden_to(9000), want, "{ods}");
        }
    }
}
