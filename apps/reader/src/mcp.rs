//! `lite-reader --mcp`: the Reader tools for AI clients, over MCP on stdin and
//! stdout (docs/mcp.md).
//!
//! LiteAura's agent tools (`plugins/reader/src/tools`) with the same names,
//! aliases, parameters and results, on the window's store
//! (`~/.local/share/lite/reader/reader.db`) and the same core. Without `book`
//! a tool works on the book the user read last. After a change the window
//! and the widget read the store again; `reader_open` (and a download asked
//! to open) tells the window to open the book, starting it when it is closed.
//!
//! Discover, downloads, catalogues and arXiv run the core's async code on a
//! small runtime made on first use. Lite has no text-to-speech, so
//! `reader_read_aloud` only says so. A PDF that is not reflowed opens in
//! lite-pdf, as LiteAura opened it in its PDF app.

use std::cell::OnceCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use lite_compat::{AppError, Db};
use lite_mcp::{Args, ServerInfo, Tool, ToolError};
use lite_reader_core::book::{Format, Loaded};
use lite_reader_core::store::{self, BookRow, ListQuery};
use lite_reader_core::{discover, library, paths, reading, reflow};
use serde_json::{json, Value};

use crate::data::{self, USER};
use crate::APP;

const INSTRUCTIONS: &str = include_str!("../mcp/instructions.md");

/// Default and largest amount of text `reader_read` returns.
const READ_DEFAULT: usize = 12_000;
const READ_MAX: usize = 40_000;

/// The store and a runtime for the network calls, made on first use (so
/// `initialize` answers at once).
struct Ctx {
    db: OnceCell<Db>,
    rt: OnceCell<tokio::runtime::Runtime>,
}

impl Ctx {
    fn db(&self) -> Result<&Db, ToolError> {
        if let Some(db) = self.db.get() {
            return Ok(db);
        }
        let db = data::open_db().map_err(ToolError::new)?;
        Ok(self.db.get_or_init(|| db))
    }

    fn block_on<F: std::future::Future>(&self, f: F) -> Result<F::Output, ToolError> {
        if self.rt.get().is_none() {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| ToolError::new(e.to_string()))?;
            let _ = self.rt.set(rt);
        }
        Ok(self.rt.get().expect("runtime").block_on(f))
    }
}

/// Serves until stdin closes; the process exit code.
pub fn run() -> i32 {
    let info = ServerInfo::new(APP, env!("CARGO_PKG_VERSION")).title("Reader");
    match lite_mcp::serve_stdio(&info, INSTRUCTIONS.trim(), tools()) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{APP}: mcp: {e}");
            1
        }
    }
}

/// The window opens `book_id` (at its saved place); a closed window starts.
fn open_window(book_id: &str) {
    lite_core::bus::send_or_start(APP, &data::msg::open(book_id, None));
}

/// A PDF goes to lite-pdf, started on its own.
fn open_in_pdf_app(path: &Path) {
    let _ = std::process::Command::new("sh")
        .arg("-c")
        .arg(r#"setsid "$0" "$1" >/dev/null 2>&1 &"#)
        .arg("lite-pdf")
        .arg(path)
        .status();
}

fn err(e: AppError) -> ToolError {
    ToolError::new(match e {
        AppError::BadRequest(m) | AppError::NotFound(m) | AppError::Internal(m) => m,
        other => other.to_string(),
    })
}

type Run = fn(&Ctx, &Value) -> Result<Value, ToolError>;

const BOOK: &str = "book_id, or part of the title or author. Default: the book being read.";

pub fn tools() -> Vec<Tool> {
    let ctx = Rc::new(Ctx { db: OnceCell::new(), rt: OnceCell::new() });
    let tool = |name: &str, run: Run| {
        let c = ctx.clone();
        Tool::new(name, move |a| run(&c, a))
    };
    let book = json!({ "type": "string", "description": BOOK });
    let chapter = json!({ "type": ["integer", "string"], "description": "1-based number or (part of) the chapter title." });
    let color = json!({ "type": "string", "enum": store::COLORS });
    vec![
        tool("reader_arxiv", arxiv)
            .title("arXiv")
            .description("arXiv helpers: the categories, followed categories, a paper's BibTeX or metadata (default the paper being read). Search papers with reader_discover source \"arxiv\".")
            .aliases(&["arxiv", "arxiv_categories", "arxiv_bibtex", "paper_bibtex"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["categories", "follows", "follow", "unfollow", "bibtex", "paper"] },
                    "category": { "type": "string", "description": "follow/unfollow: a code (cs.LG, math) or a name." },
                    "id": { "type": "string", "description": "bibtex/paper: an arXiv id or address." }
                }
            }))
            .open_world(),
        tool("reader_bookmarks", bookmarks)
            .title("Bookmarks")
            .description("List, add (where the user is reading) or delete a book's bookmarks.")
            .aliases(&["book_bookmarks", "reader_bookmark", "bookmark_page"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["list", "add", "delete"] },
                    "book": book,
                    "label": { "type": "string" },
                    "bookmark_id": { "type": "string", "description": "delete: from action list." }
                }
            })),
        tool("reader_catalogs", catalogs)
            .title("Catalogues")
            .description("The user's OPDS catalogues (a Calibre server, a library): list, add (checks the feed), rename, remove. Passwords are never returned.")
            .aliases(&["opds_catalogs", "reader_catalog", "ebook_catalogs"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["list", "add", "rename", "remove"] },
                    "url": { "type": "string" },
                    "title": { "type": "string" },
                    "username": { "type": "string" },
                    "password": { "type": "string" },
                    "catalog": { "type": "string", "description": "Name or catalog_id." },
                    "confirm": { "type": "boolean", "description": "remove: true once the user agreed." }
                }
            }))
            .open_world(),
        tool("reader_discover", discover_books)
            .title("Discover books")
            .description("Find legally free e-books (Project Gutenberg, Standard Ebooks, the user's OPDS catalogues) or arXiv papers (source arxiv); results in the user's language first. Download one with reader_download.")
            .aliases(&["find_ebook", "search_free_books", "discover_books", "gutenberg_search"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Title and/or author; arXiv: keywords." },
                    "source": { "type": "string", "description": "gutenberg (default), standard, catalog, arxiv, or a catalogue's name." },
                    "author": { "type": "string", "description": "arXiv: an author." },
                    "field": { "type": "string", "enum": ["all", "ti", "abs", "au"], "description": "arXiv: where the words are searched." },
                    "category": { "type": "string", "description": "arXiv: cs.LG, math, quant-ph or a name." },
                    "sort": { "type": "string", "enum": ["latest", "relevance"] },
                    "catalog": { "type": "string", "description": "A catalogue's name or id." },
                    "list": { "type": "string", "enum": ["popular", "fiction", "poetry", "children", "adventure", "mystery", "scifi", "drama", "philosophy", "history"] },
                    "language": { "type": "string", "description": "Two-letter code or \"all\". Default: the user's language." },
                    "page": { "type": "integer", "minimum": 1 },
                    "url": { "type": "string", "description": "A catalogue navigation link from a previous result." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 40 }
                }
            }))
            .read_only()
            .open_world(),
        tool("reader_download", download)
            .title("Download a book")
            .description("Download a free e-book (an id from reader_discover, or its address) into ~/Books, add it to the library and open it; arXiv papers go to ~/Books/Papers. A book already downloaded just opens.")
            .aliases(&["download_ebook", "get_free_book", "reader_get_book"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string" },
                    "url": { "type": "string" },
                    "format": { "type": "string", "enum": ["pdf"], "description": "arXiv: only the PDF." },
                    "open": { "type": "boolean", "description": "Default true." }
                }
            }))
            .open_world(),
        tool("reader_finished", finished)
            .title("Mark finished")
            .description("Mark a book as finished or not.")
            .aliases(&["reader_mark_read", "mark_book_read"])
            .schema(json!({
                "type": "object",
                "properties": { "book": book, "finished": { "type": "boolean", "description": "Default true." } },
                "required": ["book"]
            }))
            .idempotent(),
        tool("reader_highlights", highlights)
            .title("Highlights")
            .description("The user's highlights and notes: list (all_books for every book), add (an exact quote), note (change note or colour), delete, export as markdown (save: also write it to ~/Documents).")
            .aliases(&["book_highlights", "reader_notes", "reader_highlight"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["list", "add", "note", "delete", "export"] },
                    "book": book,
                    "all_books": { "type": "boolean" },
                    "quote": { "type": "string", "description": "add: the exact text from the book." },
                    "note": { "type": "string" },
                    "color": color,
                    "highlight_id": { "type": "string" },
                    "save": { "type": "boolean" }
                }
            })),
        tool("reader_library", library_list)
            .title("Library")
            .description("List or search the user's e-books (EPUB, TXT, MD, CBZ, PDF in ~/Books) and the book being read.")
            .aliases(&["reader_books", "list_books", "my_books", "ebook_library"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "sort": { "type": "string", "enum": ["recent", "title", "author", "added", "progress"] },
                    "filter": { "type": "string", "enum": ["all", "reading", "unread", "finished", "papers"] },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 500 },
                    "rescan": { "type": "boolean", "description": "Look for new files first." }
                }
            }))
            .read_only(),
        tool("reader_open", open)
            .title("Open a book")
            .description("Open a book in the Reader window, optionally at a chapter, percent, phrase or location. A PDF opens in the PDF app unless reflow is true (then it is converted to text once).")
            .aliases(&["open_book", "read_book", "reader_goto", "book_open"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "book": book,
                    "path": { "type": "string", "description": "A file in the home, e.g. Downloads/x.epub." },
                    "reflow": { "type": "boolean" },
                    "chapter": chapter,
                    "percent": { "type": "number", "minimum": 0, "maximum": 100 },
                    "query": { "type": "string", "description": "Jump to the first match." },
                    "location": { "type": "string", "description": "chapter:offset (0-based chapter)." }
                }
            })),
        tool("reader_read", read)
            .title("Read the text")
            .description("The text of a book (default the chapter the user is on); part read_so_far stops at the user's place (no spoilers). Continue with start = next_start when truncated.")
            .aliases(&["reader_text", "read_chapter", "book_text", "reader_chapter"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "book": book,
                    "chapter": chapter,
                    "to_chapter": { "type": ["integer", "string"] },
                    "part": { "type": "string", "enum": ["chapter", "read_so_far", "from_position"] },
                    "max_chars": { "type": "integer", "minimum": 500, "maximum": READ_MAX },
                    "start": { "type": "integer", "minimum": 0 }
                }
            }))
            .read_only(),
        tool("reader_read_aloud", read_aloud)
            .title("Read aloud")
            .description("Read the book aloud (not available in Lite: there is no text-to-speech).")
            .aliases(&["read_aloud", "reader_tts", "reader_speak", "audiobook", "reader_audiobook", "read_book_aloud"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["start", "stop", "pause", "resume", "speed", "sleep"] },
                    "book": book,
                    "chapter": chapter,
                    "location": { "type": "string" },
                    "speed": { "type": "number" },
                    "sleep_minutes": { "type": "number" },
                    "sleep": { "type": "string" }
                }
            })),
        tool("reader_remove", remove)
            .title("Remove a book")
            .description("Remove a book from the library (the file stays); delete_file with confirm also deletes the file and its highlights.")
            .aliases(&["reader_delete", "remove_book"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "book": book,
                    "delete_file": { "type": "boolean" },
                    "confirm": { "type": "boolean", "description": "true once the user agreed to delete the file." }
                },
                "required": ["book"]
            }))
            .destructive(),
        tool("reader_search", search)
            .title("Search a book")
            .description("Find words inside a book (case and accents ignored): hits with location and passage; open one with reader_open location.")
            .aliases(&["search_book", "book_search", "find_in_book"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "book": book,
                    "limit": { "type": "integer", "minimum": 1, "maximum": 200 }
                },
                "required": ["query"]
            }))
            .read_only(),
        tool("reader_settings", settings)
            .title("Reading settings")
            .description("Read (no params) or change how books look in the Reader.")
            .aliases(&["reader_appearance", "reader_theme", "reader_font"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "theme": { "type": "string", "enum": ["auto", "light", "sepia", "dark"] },
                    "font": { "type": "string", "enum": ["book", "serif", "sans", "mono"] },
                    "size": { "type": ["number", "string"], "description": "Percent, 70-200." },
                    "line_height": { "type": "number", "minimum": 1.0, "maximum": 2.4 },
                    "margins": { "type": "string", "enum": ["narrow", "normal", "wide"] },
                    "layout": { "type": "string", "enum": ["paged", "scroll"] },
                    "justify": { "type": "boolean" },
                    "publisher_styles": { "type": "boolean" }
                }
            }))
            .idempotent(),
    ]
}

/* ── Helpers ──────────────────────────────────────────────── */

fn first_str(p: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|k| p.param_str(k)).filter(|s| !s.trim().is_empty())
}

/// The book a call names (`path`, `book`/`book_id`/`title`), else the one being read.
fn target(db: &Db, p: &Value) -> Result<BookRow, ToolError> {
    let home = data::home();
    if let Some(path) = first_str(p, &["path", "file"]) {
        let path = paths::resolve(&home, &path).map_err(ToolError::new)?;
        return library::index_file_blocking(db, USER, &path).map_err(err);
    }
    if let Some(key) = first_str(p, &["book_id", "book", "title", "id", "name"]) {
        if library::scan_due(USER) {
            let _ = library::scan_blocking(db, USER, &home);
        }
        return store::resolve(db, USER, &key).map_err(err);
    }
    store::current(db, USER)
        .map_err(err)?
        .ok_or_else(|| ToolError::new("no book is open: name one (book) or call reader_library first"))
}

fn brief(b: &BookRow) -> Value {
    json!({
        "book_id": b.id,
        "title": b.title,
        "authors": b.authors,
        "series": if b.series.is_empty() { Value::Null } else { json!(b.series) },
        "series_index": b.series_index,
        "format": b.format,
        "progress_percent": (b.progress * 100.0).round(),
        "finished": b.finished,
        "location": b.location(),
        "last_opened": b.opened_at,
    })
}

fn not_pdf(b: &BookRow) -> Result<(), ToolError> {
    if b.format == "pdf" && reflow::cached_package(Path::new(&b.path)).is_none() {
        return Err(ToolError::new(format!(
            "\"{}\" is a PDF that has not been reflowed: call reader_open with reflow: true to read it as text in the Reader (or open it in the PDF app)",
            b.title
        )));
    }
    Ok(())
}

/// A chapter named by a 1-based number or (part of) its title.
fn chapter_param(l: &Loaded, p: &Value, keys: &[&str]) -> Option<usize> {
    for k in keys {
        let Some(v) = p.get(*k) else { continue };
        if let Some(n) = v.as_u64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok())) {
            return Some((n.max(1) as usize - 1).min(l.book.chapters.len().saturating_sub(1)));
        }
        if let Some(s) = v.as_str() {
            let s = s.trim().to_lowercase();
            if s.is_empty() {
                continue;
            }
            if let Some(e) = l.book.toc.iter().find(|e| e.title.to_lowercase().contains(&s)) {
                return Some(e.chapter);
            }
            if let Some(i) = l.book.chapters.iter().position(|c| c.title.to_lowercase().contains(&s)) {
                return Some(i);
            }
        }
    }
    None
}

/// `(chapter, offset, moved)` from `location` and `chapter` (a title starts
/// at its heading), starting from the saved place.
fn place(l: &Loaded, b: &BookRow, p: &Value) -> (usize, usize, bool) {
    let mut chapter = b.pos_chapter.max(0) as usize;
    let mut offset = b.pos_offset.max(0) as usize;
    let mut moved = false;
    if let Some(loc) = p.param_str("location") {
        if let Some((c, o)) = loc.split_once(':') {
            chapter = c.trim().parse().unwrap_or(chapter);
            offset = o.trim().parse().unwrap_or(0);
            moved = true;
        }
    }
    if let Some(c) = chapter_param(l, p, &["chapter", "chapter_title"]) {
        chapter = c;
        offset = 0;
        moved = true;
        if let Some(title) = p.get("chapter").and_then(Value::as_str) {
            if title.trim().parse::<u64>().is_err() {
                if let Some((_, s, _)) = reading::find_quote(l, &b.id, title, Some(c)).filter(|(ci, _, _)| *ci == c) {
                    offset = s;
                }
            }
        }
    }
    (chapter, offset, moved)
}

/// The language Discover uses: `language` ("all" for every one), else the
/// desktop's, else English.
fn discover_lang(p: &Value) -> String {
    if let Some(l) = first_str(p, &["language", "lang"]) {
        let l = l.trim().to_lowercase();
        if matches!(l.as_str(), "all" | "any" | "*") {
            return String::new();
        }
        let code = discover::lang_code(&l);
        if !code.is_empty() {
            return code;
        }
    }
    let code = discover::lang_code(lite_ui::i18n::language());
    if code.is_empty() {
        "en".into()
    } else {
        code
    }
}

fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(n).collect::<String>().trim_end())
    }
}

/// An arXiv paper a download names: `arxiv:<id>`, or an arxiv.org address.
fn arxiv_target(id: Option<&str>, url: Option<&str>) -> Option<String> {
    use discover::arxiv;
    if let Some(i) = id.map(str::trim).filter(|s| !s.is_empty()) {
        return i.strip_prefix("arxiv:").and_then(arxiv::parse_id).map(|(id, v)| format!("{id}{}", v.unwrap_or_default()));
    }
    let u = url.map(str::trim).filter(|s| !s.is_empty())?;
    let parsed = discover::net::check_url(u).ok()?;
    if !arxiv::is_arxiv_host(&parsed) {
        return None;
    }
    arxiv::parse_id(u).map(|(id, v)| format!("{id}{}", v.unwrap_or_default()))
}

/* ── Tools ────────────────────────────────────────────────── */

fn library_list(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let db = c.db()?;
    if p.param_bool("rescan").unwrap_or(false) || library::scan_due(USER) {
        library::scan_blocking(db, USER, &data::home()).map_err(err)?;
    }
    let limit = p.param_u32("limit").unwrap_or(50).clamp(1, 500) as usize;
    let filter = p.param_str("filter").filter(|f| f != "all");
    let rows = store::list(db, USER, &ListQuery { q: first_str(p, &["query", "q", "search", "text"]), sort: p.param_str("sort"), filter, limit: Some(limit) }).map_err(err)?;
    let books: Vec<Value> = rows.iter().map(brief).collect();
    let current = store::current(db, USER).map_err(err)?.map(|b| brief(&b));
    Ok(json!({ "books": books, "count": books.len(), "current": current }))
}

fn open(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let db = c.db()?;
    let home = data::home();
    let mut b = target(db, p)?;
    if b.format == "pdf" {
        let reflowed = reflow::cached_package(Path::new(&b.path)).is_some();
        // Default: the PDF app, unless the PDF was already reflowed.
        let wants = p.param_bool("reflow").unwrap_or(reflowed);
        if wants && !reflowed {
            reflow::convert(Path::new(&b.path), &|_, _| {}).map_err(ToolError::new)?;
            b = library::refresh_file_blocking(db, USER, Path::new(&b.path)).map_err(err)?;
        } else if !wants {
            store::touch(db, USER, &b.id).map_err(err)?;
            open_in_pdf_app(Path::new(&b.path));
            data::notify();
            let rel = paths::home_relative(&home, Path::new(&b.path));
            return Ok(json!({
                "book_id": b.id, "title": b.title, "format": "pdf", "reflowed": false,
                "note": "This is a PDF: it opened in the PDF app. Call again with reflow: true to read it as text in the Reader.",
                "open_file": rel.map(|r| json!({ "app": "lite-pdf", "path": r, "name": b.file_name() })),
            }));
        }
    }
    let l = library::load_with_texts_blocking(db, USER, &b).map_err(err)?;
    let texts = l.texts(&b.id);
    let (mut chapter, mut offset, mut moved) = place(&l, &b, p);
    if let Some(pct) = p.param_f64("percent") {
        let (ch, f) = l.locate(&b.id, (pct / 100.0).clamp(0.0, 1.0));
        chapter = ch;
        offset = (texts.get(ch).map(|t| t.len).unwrap_or(0) as f64 * f) as usize;
        moved = true;
    }
    if let Some(q) = first_str(p, &["query", "text", "quote"]) {
        let hits = reading::search(&l, &b.id, &q, 1);
        let h = hits.first().ok_or_else(|| ToolError::new(format!("\"{q}\" is not in \"{}\"", b.title)))?;
        chapter = h["chapter"].as_u64().unwrap_or(0) as usize;
        offset = h["offset"].as_u64().unwrap_or(0) as usize;
        moved = true;
    }
    chapter = chapter.min(l.book.chapters.len().saturating_sub(1));
    let len = texts.get(chapter).map(|t| t.len).unwrap_or(0);
    offset = offset.min(len);
    let fraction = if len == 0 { 0.0 } else { offset as f64 / len as f64 };
    let b = if moved {
        let progress = l.progress(&b.id, chapter, fraction);
        store::set_position(db, USER, &b.id, &store::Position { chapter: chapter as i64, offset: offset as i64, fraction, progress }).map_err(err)?
    } else {
        store::touch(db, USER, &b.id).map_err(err)?;
        b
    };
    let loc = format!("{chapter}:{offset}");
    lite_core::bus::send_or_start(APP, &data::msg::open(&b.id, Some(&loc)));
    lite_core::bus::send(&lite_core::widgets::bus_name(APP), "refresh");
    let mut v = brief(&b);
    v["chapter"] = json!(chapter);
    v["chapter_number"] = json!(chapter + 1);
    v["chapter_title"] = json!(l.book.chapters.get(chapter).map(|c| c.title.clone()).unwrap_or_default());
    v["chapters"] = json!(l.book.chapters.len());
    v["offset"] = json!(offset);
    v["here"] = json!(texts.get(chapter).map(|t| reading::excerpt_at(t, offset, 160)).unwrap_or_default());
    if l.book.is_reflowed() {
        v["reflowed"] = json!(true);
        v["note"] = json!("Reflowed from a PDF: maths and complex layouts may be imperfect; the original PDF stays available.");
        if let Some((done, total)) = reflow::partial(Path::new(&b.path)) {
            v["reflow_pages"] = json!({ "done": done, "total": total });
            v["note"] = json!(format!("Reflowed from a PDF, only the first {done} of {total} pages (the limit): maths and complex layouts may be imperfect; the original PDF has the rest."));
        }
    }
    Ok(v)
}

fn read(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let db = c.db()?;
    let b = target(db, p)?;
    not_pdf(&b)?;
    let l = library::load_with_texts_blocking(db, USER, &b).map_err(err)?;
    if l.book.format == Format::Cbz {
        return Err(ToolError::new(format!("\"{}\" is a comic (pictures only): there is no text to read", b.title)));
    }
    let texts = l.texts(&b.id);
    let n = l.book.chapters.len();
    if n == 0 {
        return Err(ToolError::new(format!("\"{}\" has no text", b.title)));
    }
    let cur = (b.pos_chapter.max(0) as usize).min(n - 1);
    let first = chapter_param(&l, p, &["chapter", "chapter_title", "from_chapter"]).unwrap_or(cur);
    let last = chapter_param(&l, p, &["to_chapter", "until_chapter"]).unwrap_or(first).max(first).min(n - 1);
    let part = p.param_str("part").unwrap_or_else(|| "chapter".into());
    let max = p.param_u32("max_chars").map(|v| v as usize).unwrap_or(READ_DEFAULT).clamp(500, READ_MAX);
    let mut full = String::new();
    for (ci, t) in texts.iter().enumerate().take(last + 1).skip(first) {
        let body = if ci == cur && part == "from_position" {
            reading::readable_from(t, b.pos_offset.max(0) as usize)
        } else if ci == cur && part == "read_so_far" {
            let all = t.readable.clone();
            let rest = reading::readable_from(t, b.pos_offset.max(0) as usize);
            let keep = all.len().saturating_sub(rest.len());
            // Include the page the user is on.
            let extra: usize = rest.char_indices().nth(1500).map(|(i, _)| i).unwrap_or(rest.len());
            let mut end = (keep + extra).min(all.len());
            while !all.is_char_boundary(end) {
                end -= 1;
            }
            all[..end].to_string()
        } else {
            t.readable.clone()
        };
        if last > first {
            full.push_str(&format!("## {}\n\n", l.book.chapters[ci].title));
        }
        full.push_str(&body);
        full.push_str("\n\n");
    }
    let chars: Vec<char> = full.chars().collect();
    let start = (p.param_u32("start").unwrap_or(0) as usize).min(chars.len());
    let end = (start + max).min(chars.len());
    let text: String = chars[start..end].iter().collect();
    let truncated = end < chars.len();
    let in_ch = texts.get(cur).map(|t| if t.len == 0 { 0.0 } else { b.pos_offset as f64 / t.len as f64 }).unwrap_or(0.0);
    Ok(json!({
        "book_id": b.id,
        "title": b.title,
        "authors": b.authors,
        "chapter": first + 1,
        "to_chapter": last + 1,
        "chapters": n,
        "chapter_title": l.book.chapters[first].title,
        "is_current_chapter": first <= cur && cur <= last,
        "user_chapter": cur + 1,
        "position_percent_in_chapter": (in_ch.clamp(0.0, 1.0) * 100.0).round(),
        "book_progress_percent": (b.progress * 100.0).round(),
        "part": part,
        "text": text.trim(),
        "truncated": truncated,
        "next_start": if truncated { json!(end) } else { Value::Null },
        "total_chars": chars.len(),
    }))
}

fn search(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let q = first_str(p, &["query", "q", "text"]).ok_or_else(|| ToolError::new("query required"))?;
    let db = c.db()?;
    let b = target(db, p)?;
    not_pdf(&b)?;
    let l = library::load_with_texts_blocking(db, USER, &b).map_err(err)?;
    let limit = p.param_u32("limit").unwrap_or(20).clamp(1, 200) as usize;
    let hits = reading::search(&l, &b.id, &q, limit);
    Ok(json!({ "book_id": b.id, "title": b.title, "query": q, "hits": hits, "count": hits.len() }))
}

/// The highlights of `b` as markdown, and a file name for them.
fn export_markdown(b: &BookRow, db: &Db) -> Result<(String, String), ToolError> {
    let titles: Vec<String> = match library::load_row_blocking(b) {
        Ok(l) => l.book.chapters.iter().map(|c| c.title.clone()).collect(),
        Err(_) => Vec::new(),
    };
    let md = store::export_markdown(b, &store::highlights(db, USER, Some(&b.id)).map_err(err)?, &titles);
    let name = lite_compat::util::filename_for_title(&format!("{} highlights", b.title), "md", "highlights");
    Ok((md, name))
}

fn highlights(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let db = c.db()?;
    let action = p.param_str("action").unwrap_or_else(|| "list".into());
    if matches!(action.as_str(), "note" | "update" | "delete" | "remove") {
        let id = first_str(p, &["highlight_id", "id"]).ok_or_else(|| ToolError::new("highlight_id required (from action list)"))?;
        let cur = store::get_highlight(db, USER, &id).map_err(err)?.ok_or_else(|| ToolError::new("highlight not found"))?;
        let book_id = cur["book_id"].as_str().unwrap_or("").to_string();
        if action == "delete" || action == "remove" {
            store::delete_highlight(db, USER, &id).map_err(err)?;
            data::notify();
            return Ok(json!({ "action": "delete", "book_id": book_id, "highlight_id": id, "deleted": true }));
        }
        let h = store::update_highlight(db, USER, &id, p.param_str("note").as_deref(), p.param_str("color").as_deref()).map_err(err)?;
        data::notify();
        return Ok(json!({ "action": "note", "book_id": book_id, "highlight": h }));
    }
    if action == "list" && p.param_bool("all_books").unwrap_or(false) {
        let all = store::highlights(db, USER, None).map_err(err)?;
        let titles: std::collections::HashMap<String, String> = store::all_rows(db, USER).map_err(err)?.into_iter().map(|b| (b.id, b.title)).collect();
        let list: Vec<Value> = all
            .into_iter()
            .take(200)
            .map(|mut h| {
                h["book_title"] = json!(titles.get(h["book_id"].as_str().unwrap_or("")).cloned().unwrap_or_default());
                h
            })
            .collect();
        return Ok(json!({ "action": "list", "highlights": list, "count": list.len() }));
    }
    let b = target(db, p)?;
    not_pdf(&b)?;
    match action.as_str() {
        "add" | "create" => {
            let quote = first_str(p, &["quote", "text"]).ok_or_else(|| ToolError::new("quote required: the exact text to highlight"))?;
            let l = library::load_with_texts_blocking(db, USER, &b).map_err(err)?;
            let (chapter, start, end) = reading::find_quote(&l, &b.id, &quote, Some(b.pos_chapter.max(0) as usize))
                .ok_or_else(|| ToolError::new(format!("that text is not in \"{}\"; quote it exactly", b.title)))?;
            let exact: String = l.texts(&b.id)[chapter].flat.chars().skip(start).take(end - start).collect();
            let h = store::add_highlight(
                db,
                USER,
                &b.id,
                &store::NewHighlight {
                    chapter: chapter as i64,
                    start: start as i64,
                    end: end as i64,
                    quote: &exact,
                    note: &p.param_str("note").unwrap_or_default(),
                    color: &p.param_str("color").unwrap_or_default(),
                },
            )
            .map_err(err)?;
            data::notify();
            Ok(json!({ "action": "add", "book_id": b.id, "title": b.title, "highlight": h }))
        }
        "export" => {
            let (md, name) = export_markdown(&b, db)?;
            let mut out = json!({ "action": "export", "book_id": b.id, "title": b.title, "markdown": md });
            if p.param_bool("save").unwrap_or(false) {
                let home = data::home();
                let folder = first_str(p, &["folder"]).unwrap_or_else(|| "Documents".into());
                let dir = paths::resolve(&home, &folder).map_err(ToolError::new)?;
                std::fs::create_dir_all(&dir).map_err(|e| ToolError::new(format!("cannot create {}: {e}", dir.display())))?;
                let target = paths::unique_in(&dir, &name);
                std::fs::write(&target, md.as_bytes()).map_err(|e| ToolError::new(format!("cannot save: {e}")))?;
                out["path"] = json!(paths::home_relative(&home, &target).unwrap_or_else(|| target.display().to_string()));
            }
            Ok(out)
        }
        _ => {
            let list = store::highlights(db, USER, Some(&b.id)).map_err(err)?;
            Ok(json!({ "action": "list", "book_id": b.id, "title": b.title, "highlights": list, "count": list.len() }))
        }
    }
}

fn bookmarks(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let db = c.db()?;
    let action = p.param_str("action").unwrap_or_else(|| "list".into());
    if action == "delete" || action == "remove" {
        let id = first_str(p, &["bookmark_id", "id"]).ok_or_else(|| ToolError::new("bookmark_id required (from action list)"))?;
        if !store::delete_bookmark(db, USER, &id).map_err(err)? {
            return Err(ToolError::new("bookmark not found"));
        }
        data::notify();
        return Ok(json!({ "action": "delete", "bookmark_id": id, "deleted": true }));
    }
    let b = target(db, p)?;
    not_pdf(&b)?;
    if action == "add" || action == "create" {
        let l = library::load_with_texts_blocking(db, USER, &b).map_err(err)?;
        if l.book.chapters.is_empty() {
            return Err(ToolError::new(format!("\"{}\" has no pages", b.title)));
        }
        let ch = (b.pos_chapter.max(0) as usize).min(l.book.chapters.len() - 1);
        let excerpt = l.texts(&b.id).get(ch).map(|t| reading::excerpt_at(t, b.pos_offset.max(0) as usize, 120)).unwrap_or_default();
        let label = first_str(p, &["label", "name", "note"]).unwrap_or_else(|| l.book.chapters[ch].title.clone());
        let bm = store::add_bookmark(db, USER, &b.id, ch as i64, b.pos_offset, b.progress, &label, &excerpt).map_err(err)?;
        data::notify();
        return Ok(json!({ "action": "add", "book_id": b.id, "title": b.title, "bookmark": bm }));
    }
    let list = store::bookmarks(db, USER, &b.id).map_err(err)?;
    Ok(json!({ "action": "list", "book_id": b.id, "title": b.title, "bookmarks": list, "count": list.len() }))
}

fn settings(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let db = c.db()?;
    let mut patch = p.clone();
    // "120%" as a number.
    if let Some(s) = patch.get("size").and_then(Value::as_str).and_then(|s| s.trim().trim_end_matches('%').trim().parse::<f64>().ok()) {
        patch["size"] = json!(s);
    }
    let s = if patch.as_object().is_none_or(|o| o.is_empty()) {
        store::settings(db, USER).map_err(err)?
    } else {
        let s = store::save_settings(db, USER, &patch).map_err(err)?;
        data::notify();
        s
    };
    Ok(json!({ "settings": s }))
}

fn finished(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let db = c.db()?;
    let b = target(db, p)?;
    let r = store::set_finished(db, USER, &b.id, p.param_bool("finished").unwrap_or(true)).map_err(err)?;
    data::notify();
    Ok(brief(&r))
}

fn remove(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    if first_str(p, &["book_id", "book", "title", "id", "name"]).is_none() {
        return Err(ToolError::new("book required"));
    }
    let db = c.db()?;
    let b = target(db, p)?;
    let delete_file = p.param_bool("delete_file").unwrap_or(false);
    if delete_file {
        if !p.param_bool("confirm").unwrap_or(false) {
            return Err(ToolError::new("deleting the file needs confirm:true (ask the user first)"));
        }
        let path = PathBuf::from(&b.path);
        if !paths::allowed(&data::home(), &path) {
            return Err(ToolError::new("this file is outside the user's home"));
        }
        if path.exists() {
            std::fs::remove_file(&path).map_err(|e| ToolError::new(format!("cannot delete the file: {e}")))?;
        }
    }
    store::remove(db, USER, &b.id, delete_file).map_err(err)?;
    data::notify();
    Ok(json!({ "book_id": b.id, "title": b.title, "removed": true, "file_deleted": delete_file }))
}

fn discover_books(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let db = c.db()?;
    let mut catalog = first_str(p, &["catalog", "catalog_id", "catalogue"]);
    let mut source = first_str(p, &["source"]).unwrap_or_else(|| if catalog.is_some() { "catalog".into() } else { "gutenberg".into() }).to_lowercase();
    if source.contains("standard") {
        source = "standard".into();
    } else if source.contains("arxiv") || source.starts_with("paper") {
        source = "arxiv".into();
    } else if source.contains("gutenberg") {
        source = "gutenberg".into();
    } else if source == "opds" {
        source = "catalog".into();
    } else if source != "catalog" {
        // A catalogue named as the source.
        if discover::store::resolve(db, USER, &source).is_ok() {
            catalog = Some(source.clone());
            source = "catalog".into();
        } else {
            source = "gutenberg".into();
        }
    }
    if source == "catalog" && catalog.is_none() && first_str(p, &["url"]).is_none() {
        return Err(ToolError::new("which catalogue? (catalog: its name or id; reader_catalogs lists them)"));
    }
    let is_arxiv = source == "arxiv";
    let limit = p.param_u32("limit").unwrap_or(10).clamp(1, 40) as usize;
    let q = discover::Query {
        source,
        catalog,
        list: first_str(p, &["list", "topic", "shelf"]),
        query: if is_arxiv { first_str(p, &["query", "q", "search", "title", "keywords"]) } else { first_str(p, &["query", "q", "search", "title", "author"]) }.unwrap_or_default(),
        lang: discover_lang(p),
        page: p.param_u32("page").unwrap_or(1).max(1),
        url: first_str(p, &["url"]),
        author: if is_arxiv { first_str(p, &["author", "authors"]).unwrap_or_default() } else { String::new() },
        field: first_str(p, &["field", "in"]).unwrap_or_default(),
        category: first_str(p, &["category", "cat", "archive"]).map(|c| discover::arxiv::resolve_category(&c)),
        sort: first_str(p, &["sort", "order"]).map(|s| if s.contains("relev") { "relevance".to_string() } else { "latest".to_string() }).unwrap_or_default(),
        limit: if is_arxiv { limit as u32 } else { 0 },
    };
    let res = c.block_on(discover::browse(db, USER, &q))?.map_err(err)?;
    let have = discover::store::downloaded_map(db, USER).map_err(err)?;
    let items: Vec<Value> = res
        .items
        .iter()
        .take(limit)
        .map(|i| {
            let in_library = have.get(&(i.source_key(), i.source_ref()));
            if let Some(a) = &i.arxiv {
                return json!({
                    "id": i.id,
                    "title": i.title,
                    "authors": i.authors,
                    "published": i.published,
                    "updated": a.updated,
                    "version": a.version,
                    "categories": i.subjects,
                    "primary_category": a.primary,
                    "abstract": clip(&i.summary, 700),
                    "comment": a.comment,
                    "journal_ref": a.journal_ref,
                    "page": i.page,
                    "in_library": in_library,
                });
            }
            json!({
                "id": i.id,
                "title": i.title,
                "authors": i.authors,
                "language": i.language,
                "source": i.source,
                "summary": clip(&i.summary, 240),
                "downloads": i.downloads,
                "in_library": in_library,
                "downloadable": i.download.is_some() || i.subsection.is_some(),
            })
        })
        .collect();
    let navigation: Vec<Value> = res.navigation.iter().take(30).map(|n| json!({ "title": n.title, "url": n.url })).collect();
    let catalogs: Vec<Value> = discover::store::list(db, USER).map_err(err)?.iter().map(|c| json!({ "catalog_id": c.id, "title": c.title })).collect();
    Ok(json!({
        "source": res.source,
        "catalog_id": res.catalog_id,
        "title": res.title,
        "list": res.list,
        "lists": res.lists,
        "language": res.lang,
        "lang_missing": res.lang_missing,
        "english_added": res.english_added,
        "items": items,
        "more_items": res.items.len().saturating_sub(limit),
        "navigation": navigation,
        "next_page": res.next_page,
        "next_url": res.next_url,
        "searchable": res.searchable,
        "note": res.note,
        "catalogs": catalogs,
        "query": q.query,
        "category": res.category,
        "sort": res.sort,
        "total": res.total,
        "follows": res.follows,
    }))
}

fn download(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let db = c.db()?;
    let mut id = first_str(p, &["id", "result_id", "item"]);
    let url = first_str(p, &["url", "link", "address"]);
    if id.is_none() && url.is_none() {
        return Err(ToolError::new("id (from reader_discover) or url required"));
    }
    // A bare arXiv id ("2612.06311").
    if let Some(i) = id.clone() {
        if !i.contains(':') && discover::arxiv::parse_id(&i).is_some() {
            id = Some(format!("arxiv:{i}"));
        }
    }
    let home = data::home();
    let (row, already, item_id) = if let Some(paper) = arxiv_target(id.as_deref(), url.as_deref()) {
        let pdf_only = first_str(p, &["format"]).is_some_and(|f| f.eq_ignore_ascii_case("pdf"));
        let item_id = format!("arxiv:{}", discover::arxiv::parse_id(&paper).map(|(i, _)| i).unwrap_or_default());
        let (row, already) = c.block_on(discover::arxiv::save(db, USER, &home, &paper, pdf_only, &|_| {}, &|_, _| {}))?.map_err(err)?;
        (row, already, item_id)
    } else {
        let target = c.block_on(discover::resolve_target(db, USER, id.as_deref(), url.as_deref()))?.map_err(err)?;
        let item_id = target.item.id.clone();
        let (row, already) = c.block_on(discover::download(db, USER, &home, target, &|_, _| {}))?.map_err(err)?;
        (row, already, item_id)
    };
    let open = p.param_bool("open").unwrap_or(true);
    let mut v = brief(&row);
    v["path"] = json!(paths::display(&home, Path::new(&row.path)));
    v["home_path"] = json!(paths::home_relative(&home, Path::new(&row.path)));
    v["already"] = json!(already);
    v["open"] = json!(open);
    v["item_id"] = json!(item_id);
    let reflowed = row.format == "pdf" && reflow::cached_package(Path::new(&row.path)).is_some();
    v["reflowed"] = json!(reflowed);
    data::notify();
    if open {
        if row.format == "pdf" && !reflowed {
            v["open_file"] = json!(paths::home_relative(&home, Path::new(&row.path)).map(|r| json!({ "app": "lite-pdf", "path": r, "name": row.file_name() })));
            open_in_pdf_app(Path::new(&row.path));
        } else {
            let _ = store::touch(db, USER, &row.id);
            open_window(&row.id);
        }
    }
    Ok(v)
}

fn catalogs(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let db = c.db()?;
    let action = first_str(p, &["action"]).unwrap_or_else(|| if p.param_str("url").is_some() { "add".into() } else { "list".into() });
    let mut out = json!({ "action": action });
    match action.as_str() {
        "add" => {
            let url = first_str(p, &["url", "address"]).ok_or_else(|| ToolError::new("add needs the catalogue's url"))?;
            let title = first_str(p, &["title", "name"]).unwrap_or_default();
            let (user, pass) = (p.param_str("username").unwrap_or_default(), p.param_str("password").unwrap_or_default());
            let cat = c.block_on(discover::add_catalog(db, USER, &url, &title, &user, &pass))?.map_err(err)?;
            out["title"] = json!(cat.title);
            out["catalog"] = cat.public_json();
        }
        "rename" | "update" => {
            let key = first_str(p, &["catalog", "catalog_id", "id"]).ok_or_else(|| ToolError::new("which catalogue? (catalog)"))?;
            let cat = discover::store::resolve(db, USER, &key).map_err(err)?;
            let title = first_str(p, &["title", "name"]);
            let cat = discover::store::update(db, USER, &cat.id, title.as_deref(), p.param_str("username").as_deref(), p.param_str("password").as_deref()).map_err(err)?;
            out["title"] = json!(cat.title);
            out["catalog"] = cat.public_json();
        }
        "remove" | "delete" => {
            let key = first_str(p, &["catalog", "catalog_id", "id"]).ok_or_else(|| ToolError::new("which catalogue? (catalog)"))?;
            let cat = discover::store::resolve(db, USER, &key).map_err(err)?;
            if !p.param_bool("confirm").unwrap_or(false) {
                return Err(ToolError::new(format!("removing \"{}\" needs confirm: true (ask the user first)", cat.title)));
            }
            discover::store::remove(db, USER, &cat.id).map_err(err)?;
            out["title"] = json!(cat.title);
            out["catalog_id"] = json!(cat.id);
        }
        "list" => {}
        other => return Err(ToolError::new(format!("unknown action {other}: list, add, rename or remove"))),
    }
    out["catalogs"] = json!(discover::store::list(db, USER).map_err(err)?.iter().map(|c| c.public_json()).collect::<Vec<_>>());
    Ok(out)
}

fn read_aloud(_c: &Ctx, _p: &Value) -> Result<Value, ToolError> {
    Err(ToolError::new(
        "Read aloud is not available in Lite: the desktop has no text-to-speech voice. Tell the user in one sentence; reader_read still gives you the text.",
    ))
}

fn arxiv(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    use discover::arxiv;
    let db = c.db()?;
    let action = first_str(p, &["action"]).unwrap_or_else(|| if p.get("id").is_some() { "paper".into() } else { "categories".into() }).to_lowercase();
    match action.as_str() {
        "follow" | "unfollow" => {
            let cat = first_str(p, &["category", "cat"]).ok_or_else(|| ToolError::new("which category? (category)"))?;
            let follows = arxiv::set_follow(db, USER, &arxiv::resolve_category(&cat), action == "follow").map_err(err)?;
            Ok(json!({ "action": action, "follows": follows }))
        }
        "follows" => Ok(json!({ "action": "follows", "follows": arxiv::follows(db, USER).map_err(err)? })),
        "bibtex" | "paper" | "details" => {
            let id = match first_str(p, &["id", "paper", "url", "arxiv_id"]) {
                Some(i) => i,
                None => {
                    let b = target(db, p)?;
                    b.identifier.strip_prefix("arXiv:").map(str::to_string).ok_or_else(|| ToolError::new(format!("\"{}\" is not an arXiv paper: give its id", b.title)))?
                }
            };
            let paper = c.block_on(arxiv::paper_for(id.trim_start_matches("arxiv:")))?.map_err(ToolError::new)?;
            if action == "bibtex" {
                return Ok(json!({ "action": "bibtex", "id": paper.id, "title": paper.title, "bibtex": arxiv::bibtex(&paper) }));
            }
            Ok(json!({
                "action": "paper",
                "id": format!("arxiv:{}", paper.id),
                "title": paper.title,
                "authors": paper.authors,
                "abstract": paper.summary,
                "published": paper.published,
                "updated": paper.updated,
                "version": paper.version,
                "categories": paper.categories,
                "comment": paper.comment,
                "journal_ref": paper.journal_ref,
                "doi": paper.doi,
                "page": paper.abs_url(),
                "pdf": paper.pdf_url(),
            }))
        }
        _ => Ok(json!({ "action": "categories", "categories": arxiv::categories_json(), "follows": arxiv::follows(db, USER).map_err(err)? })),
    }
}
