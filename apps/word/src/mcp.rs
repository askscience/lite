//! `lite-word --mcp`: Word's tools for AI clients, over MCP on stdin and stdout
//! (docs/mcp.md). Ported from LiteAura's Word agent tools: the same names, aliases,
//! parameters and results, on the user's files instead of a table. `doc_id` is a
//! file's path (or its title). A tool refuses to write over a file holding content
//! the app would drop, unless told `allow_loss`.

use std::path::{Path, PathBuf};

use lite_mcp::{Args, ServerInfo, Tool, ToolError};
use lite_office::files;
use lite_word_core::engine::{self, Design, Format};
use lite_word_core::extras::{self, Comment, Extras, Mark, Note, NoteKind};
use lite_word_core::find::{self, Query};
use lite_word_core::templates;
use serde_json::{json, Value};
use wordcraft_doc::{Document, Pos};
use wordcraft_engine::Session;

use crate::doc::{self, Doc};
use crate::{APP, STORE};

const INSTRUCTIONS: &str = include_str!("../mcp/instructions.md");
pub const AI_AUTHOR: &str = "Assistant";
const IMAGE_MAX: u64 = 25 * 1024 * 1024;

/// Serves until stdin closes; the process exit code.
pub fn run() -> i32 {
    let info = ServerInfo::new(APP, env!("CARGO_PKG_VERSION")).title("Word");
    match lite_mcp::serve_stdio(&info, INSTRUCTIONS.trim(), tools()) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{APP}: mcp: {e}");
            1
        }
    }
}

fn err(m: impl Into<String>) -> ToolError {
    ToolError::new(m)
}

/// A document file being worked on: its text with note and comment marks, and those.
struct Work {
    path: PathBuf,
    format: Format,
    doc: Document,
    extras: Extras,
    design: Design,
    file: Vec<u8>,
    lock: Option<lite_office::crypt::Lock>,
    /// The document as the file has it.
    base: Document,
}

impl Work {
    fn open(a: &Value) -> Result<Work, ToolError> {
        let path = STORE.target(a.param_str_any(&["doc_id", "id", "path"]).as_deref()).map_err(err)?;
        Work::read(&path)
    }

    fn read(path: &Path) -> Result<Work, ToolError> {
        let bytes = std::fs::read(path)?;
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let l = doc::load(&name, bytes).map_err(|e| if e == doc::LOCKED { err(format!("{e}: only the user can open it, in Word")) } else { err(e) })?;
        if l.damaged.is_some() {
            return Err(err("the file is damaged: Word can open what is left of it and save that as a new file"));
        }
        let (doc, extras) = extras::extract(l.doc);
        let base = extras::materialize(&doc, &extras);
        Ok(Work { base, path: path.to_path_buf(), format: l.format, doc, extras, design: l.design, file: l.file.to_vec(), lock: l.lock })
    }

    /// The document with its file, as Word itself has it open.
    fn whole(&self) -> Doc {
        let doc = extras::materialize(&self.doc, &self.extras);
        Doc::opened(doc::Loaded { doc, format: self.format, design: self.design.clone(), file: std::sync::Arc::new(self.file.clone()), base: Some(self.base.clone()), lock: self.lock.clone(), damaged: None }, None, &self.title())
    }

    fn title(&self) -> String {
        files::title_of(&self.path)
    }

    fn id(&self) -> String {
        self.path.to_string_lossy().into_owned()
    }

    fn reply(&self) -> Value {
        json!({ "doc_id": self.id(), "title": self.title() })
    }

    /// Writes the document back over its file.
    fn save(&self, a: &Value) -> Result<(), ToolError> {
        let mut x = self.extras.clone();
        extras::prune_to(&self.doc, &mut x);
        let l = doc::Loaded { doc: extras::materialize(&self.doc, &x), format: self.format, design: self.design.clone(), file: std::sync::Arc::new(self.file.clone()), base: Some(self.base.clone()), lock: self.lock.clone(), damaged: None };
        let snap = Doc::opened(l, None, &self.title()).snap();
        let (bytes, lost) = snap.encode(self.format).map_err(err)?;
        if !lost.is_empty() && a.param_bool("allow_loss") != Some(true) {
            let what: Vec<String> = lost.iter().map(|l| format!("{l:?}").to_lowercase()).collect();
            return Err(err(format!("This change to \"{}\" cannot be written without removing content of the file ({}). Ask the user, then call again with allow_loss: true", self.title(), what.join(", "))));
        }
        STORE.write(&self.path, &snap.sealed(&bytes, self.format, false).map_err(err)?)?;
        changed(&self.path);
        Ok(())
    }

    /// Runs commands on the text (the marks stay in it) and takes the result.
    fn edit(&mut self, f: impl FnOnce(&mut Session) -> Result<(), String>) -> Result<(), ToolError> {
        let mut s = Session::new(std::mem::take(&mut self.doc));
        s.prefs.autocorrect.enabled = false;
        let r = f(&mut s);
        self.doc = s.doc.clone();
        r.map_err(err)
    }
}

/// The window reloads the file, the widgets their list.
fn changed(path: &Path) {
    STORE.touch(path);
    lite_core::bus::send(APP, &format!("changed {}", path.display()));
    crate::notify_widgets();
}

fn run_cmd(s: &mut Session, id: &str, p: Value) -> Result<(), String> {
    crate::marks::run(s, id, &p).map(|_| ()).map_err(|e| e.to_string())
}

/// Puts `new` at the caret, in an empty paragraph. A paste lends its first paragraph
/// to the one it lands in, so that one gets the style and list it had.
fn paste_blocks(s: &mut Session, new: &Document) -> Result<(), String> {
    let at = s.sel.ordered().0;
    run_cmd(s, "edit.paste", json!({ "html": engine::doc_to_html(new), "text": "" }))?;
    let Some(first) = new.body.first().and_then(|b| b.as_para()) else { return Ok(()) };
    let end = s.sel.clone();
    run_cmd(s, "select.range", json!({ "anchor": at, "focus": at }))?;
    if let Some(id) = &first.props.style {
        run_cmd(s, "para.style", json!({ "style": id }))?;
    }
    if let Some(n) = &first.props.numbering {
        let bullet = new.numbering.level(n.num, n.level).is_some_and(|l| matches!(l.format, wordcraft_doc::section::NumFormat::Bullet));
        run_cmd(s, if bullet { "para.bullets" } else { "para.numbering" }, json!({ "off": false }))?;
    }
    s.sel = end;
    Ok(())
}

/// The first Markdown heading of `content`, else its first line, without marks.
fn title_from(content: &str) -> Option<String> {
    let lines: Vec<&str> = content.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let pick = lines.iter().find(|l| l.starts_with('#')).or_else(|| lines.first())?;
    let clean: String = pick.trim_start_matches('#').trim().replace('*', "").chars().take(80).collect();
    let clean = clean.trim().to_string();
    (!clean.is_empty()).then_some(clean)
}

fn content(a: &Value) -> Result<String, ToolError> {
    a.param_str("content").filter(|c| !c.trim().is_empty()).ok_or_else(|| err("content required (non-empty)"))
}

fn create(a: &Value) -> Result<Value, ToolError> {
    let template = match a.param_str("template").filter(|t| !t.trim().is_empty()) {
        Some(t) => Some(templates::find(&t).ok_or_else(|| err(format!("Unknown template \"{t}\": use one of {}", templates::ids())))?),
        None => None,
    };
    let given = a.param_str("content").unwrap_or_default();
    let text = if given.trim().is_empty() { template.map(|t| t.markdown(&templates::today())).unwrap_or_default() } else { given };
    let title = a.param_str_any(&["title", "name"]).map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).or_else(|| title_from(&text)).unwrap_or_else(|| "Untitled".into());
    let (doc, notes) = engine::markdown_to_content(&text, 1);
    let mut look = doc;
    let design = template.map(|t| t.design("")).unwrap_or_default();
    engine::own_fonts(&mut look);
    engine::apply_look(&mut look, &design, &Design::default());
    engine::set_page(&mut look, &design);
    let path = files::free_path(&files::documents(), &files::file_name(&title, "odt"));
    let w = Work { path, format: Format::Odt, base: Document::new(), doc: look, extras: Extras { notes, comments: Vec::new() }, design, file: Vec::new(), lock: None };
    w.save(a)?;
    Ok(w.reply())
}

fn write(a: &Value) -> Result<Value, ToolError> {
    let text = content(a)?;
    let mut w = Work::open(a)?;
    let (new, notes) = engine::markdown_to_content(&text, w.extras.next_note_id());
    w.extras = Extras { notes, comments: Vec::new() };
    w.edit(|s| {
        run_cmd(s, "select.all", json!({"whole": true}))?;
        run_cmd(s, "text.delete", json!({}))?;
        run_cmd(s, "para.normal", json!({}))?;
        paste_blocks(s, &new)
    })?;
    w.save(a)?;
    Ok(w.reply())
}

fn append(a: &Value) -> Result<Value, ToolError> {
    let text = content(a)?;
    let mut w = Work::open(a)?;
    let (new, notes) = engine::markdown_to_content(&text, w.extras.next_note_id());
    w.extras.notes.extend(notes);
    w.edit(|s| {
        run_cmd(s, "caret.docEnd", json!({}))?;
        let end = s.sel.focus.clone();
        if s.doc.para_at(&end).is_some_and(|p| !p.text.is_empty()) {
            run_cmd(s, "text.newParagraph", json!({}))?;
        }
        run_cmd(s, "para.normal", json!({}))?;
        paste_blocks(s, &new)
    })?;
    w.save(a)?;
    Ok(w.reply())
}

fn edit(a: &Value) -> Result<Value, ToolError> {
    let old = a.param_str("old").filter(|s| !s.is_empty()).ok_or_else(|| err("old required: the text to change"))?;
    let new = a.param_str("new").unwrap_or_default();
    let mut w = Work::open(a)?;
    let exact = Query { needle: &old, match_case: true, whole_word: false };
    let mut n = find::replace_in_doc(&mut w.doc, &exact, &new, Some(1));
    if n == 0 {
        n = find::replace_in_doc(&mut w.doc, &Query::new(&old), &new, Some(1));
    }
    if n == 0 {
        let now: String = engine::content_markdown(&w.doc, &w.extras).chars().take(6000).collect();
        return Err(err(format!("Text \"{old}\" not found in the document. Current content: {now}")));
    }
    w.save(a)?;
    Ok(w.reply())
}

fn read(a: &Value) -> Result<Value, ToolError> {
    let w = Work::open(a)?;
    let mut v = w.reply();
    v["content"] = json!(engine::content_markdown(&w.doc, &w.extras));
    v["format"] = json!("markdown");
    v["hint"] = json!("Change a passage with doc_edit, add with doc_append; doc_write replaces everything.");
    Ok(v)
}

fn list(_: &Value) -> Result<Value, ToolError> {
    let docs: Vec<Value> = STORE.recent().iter().map(|r| json!({ "doc_id": r.path.to_string_lossy(), "title": r.title, "updated_at": files::local_time(r.at, "%Y-%m-%d %H:%M:%S") })).collect();
    Ok(json!({ "count": docs.len(), "documents": docs }))
}

fn delete(a: &Value) -> Result<Value, ToolError> {
    let id = a.param_str_any(&["doc_id", "id"]).ok_or_else(|| err("doc_id required"))?;
    let path = STORE.target(Some(&id)).map_err(err)?;
    files::trash(&path)?;
    STORE.forget(&path);
    crate::notify_widgets();
    Ok(json!({ "doc_id": path.to_string_lossy() }))
}

fn design(a: &Value) -> Result<Value, ToolError> {
    let mut w = Work::open(a)?;
    let was = engine::page_design(&w.doc, &w.design);
    let mut d = was.clone();
    if let Some(t) = a.param_str("template") {
        d = d.with_template_defaults(t.trim());
    }
    for (k, f) in [("cover", &mut d.cover), ("toc", &mut d.toc), ("header", &mut d.header), ("page_numbers", &mut d.page_numbers)] {
        if let Some(v) = a.param_bool(k) {
            *f = v;
        }
    }
    for (k, f) in [("paper", &mut d.paper), ("subtitle", &mut d.subtitle), ("author", &mut d.author), ("date", &mut d.date), ("lang", &mut d.lang), ("accent", &mut d.accent)] {
        if let Some(v) = a.param_str(k) {
            *f = v;
        }
    }
    for (k, f) in [("margin_top", &mut d.margin_top), ("margin_right", &mut d.margin_right), ("margin_bottom", &mut d.margin_bottom), ("margin_left", &mut d.margin_left)] {
        if let Some(v) = a.get(k).and_then(|v| v.as_f64().or_else(|| v.as_str()?.trim().parse().ok())) {
            *f = v as f32;
        }
    }
    d.validate_change(&was)?;
    engine::apply_look(&mut w.doc, &d, &was);
    w.design = d;
    w.save(a)?;
    let mut v = w.reply();
    v["design"] = serde_json::to_value(&w.design).unwrap_or_default();
    Ok(v)
}

fn export(a: &Value) -> Result<Value, ToolError> {
    let f = a.param_str("format").unwrap_or_else(|| "docx".into());
    let format = Format::parse(&f).ok_or_else(|| err(format!("Unknown format \"{f}\": use docx, pdf, odt, md or html")))?;
    let w = Work::open(a)?;
    let l = doc::Loaded { doc: extras::materialize(&w.doc, &w.extras), format: w.format, design: w.design.clone(), file: std::sync::Arc::new(Vec::new()), base: None, lock: None, damaged: None };
    let bytes = Doc::opened(l, None, &w.title()).snap().export(format).map_err(err)?;
    // Pages have everything the text shows.
    let lost = if format == Format::Pdf { Vec::new() } else { w.whole().would_lose(format) };
    let path = files::free_path(&files::documents(), &files::file_name(&w.title(), format.ext()));
    lite_core::paths::write_atomic(&path, &bytes)?;
    let mut v = w.reply();
    v["format"] = json!(format.ext());
    v["filename"] = json!(path.file_name().unwrap_or_default().to_string_lossy());
    v["path"] = json!(path.to_string_lossy());
    if !lost.is_empty() {
        v["left_out"] = json!(lost.iter().map(|l| format!("{l:?}").to_lowercase()).collect::<Vec<_>>());
    }
    Ok(v)
}

fn import(a: &Value) -> Result<Value, ToolError> {
    let p = a.param_str_any(&["path", "file"]).ok_or_else(|| err("path required"))?;
    let p = files::in_home(&p).map_err(err)?;
    let w = Work::read(&p)?;
    changed(&p);
    if !lite_ui::app::send(APP, &format!("open {}", p.display())) && std::env::var_os("WAYLAND_DISPLAY").is_some() {
        lite_core::widgets::open_app(APP, Some(&format!("open {}", p.display())));
    }
    let v = w.reply();
    Ok(v)
}

fn insert_image(a: &Value) -> Result<Value, ToolError> {
    let p = a.param_str_any(&["path", "file"]).ok_or_else(|| err("path required (a picture in the user's files)"))?;
    let p = files::in_home(&p).map_err(err)?;
    let meta = std::fs::metadata(&p).map_err(|_| err(format!("Picture not found: {}", p.display())))?;
    if !meta.is_file() || meta.len() > IMAGE_MAX {
        return Err(err("Not a picture file under 25 MB"));
    }
    let caption = a.param_str("caption").map(|c| c.trim().to_string()).filter(|c| !c.is_empty());
    let width = a.get("width").and_then(Value::as_f64).unwrap_or(100.0).clamp(10.0, 100.0) as f32;
    let html = engine::picture_html(&std::fs::read(&p)?, caption.as_deref().unwrap_or(""), width)?;
    let data = html.split("base64,").nth(1).and_then(|s| s.split('"').next()).unwrap_or("").to_string();
    let w_pt = html.split("width=\"").nth(1).and_then(|s| s.split('"').next()).and_then(|s| s.parse::<f32>().ok()).map(|w| w * 0.75);
    let after = a.param_str("after").filter(|s| !s.trim().is_empty());
    let mut w = Work::open(a)?;
    let at = after.as_ref().and_then(|s| block_with(&w.doc, s));
    w.edit(|s| {
        let last = s.doc.body.len().saturating_sub(1);
        let i = at.unwrap_or(last);
        match s.doc.body.get(i).and_then(|b| b.as_para()).map(|p| p.len()) {
            Some(n) => {
                let end = Pos::body(i, n);
                run_cmd(s, "select.range", json!({ "anchor": end, "focus": end }))?;
                if n > 0 {
                    run_cmd(s, "text.newParagraph", json!({}))?;
                }
            }
            // A table: before what follows it, or at the end.
            None => {
                run_cmd(s, "caret.docEnd", json!({}))?;
                if i < last {
                    let start = Pos::body(i + 1, 0);
                    run_cmd(s, "select.range", json!({ "anchor": start, "focus": start }))?;
                    run_cmd(s, "text.newParagraph", json!({}))?;
                    run_cmd(s, "select.range", json!({ "anchor": start, "focus": start }))?;
                }
            }
        }
        run_cmd(s, "para.normal", json!({}))?;
        run_cmd(s, "insert.picture", json!({ "data": data, "width": w_pt, "alt": caption }))?;
        run_cmd(s, "para.alignCenter", json!({}))?;
        if let Some(c) = &caption {
            run_cmd(s, "caret.end", json!({}))?;
            run_cmd(s, "text.newParagraph", json!({}))?;
            run_cmd(s, "format.italic", json!({ "on": true }))?;
            run_cmd(s, "text.insert", json!({ "text": c }))?;
        }
        Ok(())
    })?;
    w.save(a)?;
    let mut v = w.reply();
    if after.is_some() && at.is_none() {
        v["note"] = json!("The text in `after` was not found: the picture is at the end");
    }
    Ok(v)
}

/// The top-level block holding `text` (any case).
fn block_with(d: &Document, text: &str) -> Option<usize> {
    (0..d.body.len()).find(|&i| {
        let mut hit = false;
        extras::each_para(&vec![d.body[i].clone()], &mut |p| hit |= find::find_ci(&extras::strip(&p.plain_text()), text.trim()).is_some());
        hit
    })
}

fn query<'a>(a: &Value, needle: &'a str) -> Query<'a> {
    Query { needle, match_case: a.param_bool("match_case").unwrap_or(false), whole_word: a.param_bool("whole_word").unwrap_or(false) }
}

fn find_in(a: &Value) -> Result<Value, ToolError> {
    let s = a.param_str_any(&["text", "find"]).filter(|s| !s.is_empty()).ok_or_else(|| err("text required"))?;
    let w = Work::open(a)?;
    let (n, matches) = find::find_in_doc(&w.doc, &query(a, &s), 20);
    let mut v = w.reply();
    v["count"] = json!(n);
    v["matches"] = json!(matches);
    Ok(v)
}

fn replace(a: &Value) -> Result<Value, ToolError> {
    let s = a.param_str_any(&["find", "old", "text"]).filter(|s| !s.is_empty()).ok_or_else(|| err("find required"))?;
    let with = a.param_str_any(&["replace", "new", "with"]).unwrap_or_default();
    let mut w = Work::open(a)?;
    let limit = (a.param_bool("all") == Some(false)).then_some(1);
    let n = find::replace_in_doc(&mut w.doc, &query(a, &s), &with, limit);
    if n == 0 {
        return Err(err(format!("\"{s}\" is not in the document")));
    }
    w.save(a)?;
    let mut v = w.reply();
    v["replaced"] = json!(n);
    Ok(v)
}

fn comments(a: &Value) -> Result<Value, ToolError> {
    let w = Work::open(a)?;
    let anchors = extras::anchors(&w.doc);
    let all = a.param_bool("resolved") != Some(false);
    let mut out = Vec::new();
    for m in extras::doc_marks(&w.doc) {
        let Mark::Start(id) = m else { continue };
        let Some(c) = w.extras.comment(id).filter(|c| c.parent.is_none() && (all || !c.resolved)) else { continue };
        let replies: Vec<Value> = w.extras.replies(id).map(|r| json!({ "comment_id": r.id, "author": r.author, "date": r.date, "text": r.text })).collect();
        out.push(json!({ "comment_id": id, "anchor": anchors.get(&id), "author": c.author, "date": c.date, "text": c.text, "resolved": c.resolved, "replies": replies }));
    }
    let mut v = w.reply();
    v["count"] = json!(out.len());
    v["comments"] = json!(out);
    Ok(v)
}

/// Puts `before` and `after` around the first `anchor`, exact case first.
fn place(doc: &mut Document, anchor: &str, before: &str, after: &str) -> Result<(), ToolError> {
    let exact = Query { needle: anchor, match_case: true, whole_word: false };
    if find::wrap_first(doc, &exact, before, after) || find::wrap_first(doc, &Query::new(anchor), before, after) {
        Ok(())
    } else {
        Err(err(format!("\"{anchor}\" is not in the document; quote a short exact passage (doc_read shows the text)")))
    }
}

fn comment(a: &Value) -> Result<Value, ToolError> {
    let action = a.param_str("action").unwrap_or_else(|| "add".into()).trim().to_ascii_lowercase();
    let text = a.param_str("text").map(|t| t.trim().to_string()).unwrap_or_default();
    let mut w = Work::open(a)?;
    let now = files::local_time(files::now(), "%Y-%m-%dT%H:%M:%S");
    let target = a.param_u32("comment_id");
    let known = |x: &Extras| target.and_then(|id| x.comment(id)).cloned().ok_or_else(|| err("needs the `comment_id` of an existing comment (see doc_comments)"));
    let need = |t: &str| if t.is_empty() { Err(err(format!("{action} needs `text`"))) } else { Ok(()) };
    let new = |x: &Extras, parent: Option<u32>| Comment { id: x.next_comment_id(), parent, author: AI_AUTHOR.into(), date: now.clone(), text: text.clone(), resolved: false };
    let id = match action.as_str() {
        "add" | "new" => {
            let anchor = a.param_str_any(&["anchor", "on"]).filter(|s| !s.trim().is_empty()).ok_or_else(|| err("add needs `anchor` (the text to comment on) and `text`"))?;
            need(&text)?;
            let c = new(&w.extras, None);
            place(&mut w.doc, &anchor, &Mark::Start(c.id).token(), &Mark::End(c.id).token())?;
            w.extras.comments.push(c.clone());
            c.id
        }
        "reply" | "answer" => {
            let to = known(&w.extras)?;
            need(&text)?;
            let c = new(&w.extras, Some(to.parent.unwrap_or(to.id)));
            w.extras.comments.push(c.clone());
            c.id
        }
        "resolve" | "reopen" | "unresolve" | "edit" => {
            let c = known(&w.extras)?;
            if action == "edit" {
                need(&text)?;
            }
            for x in w.extras.comments.iter_mut().filter(|x| x.id == c.id) {
                match action.as_str() {
                    "edit" => x.text = text.clone(),
                    _ => x.resolved = action == "resolve",
                }
            }
            c.id
        }
        "delete" | "remove" => {
            let c = known(&w.extras)?;
            w.extras.comments.retain(|x| x.id != c.id && x.parent != Some(c.id));
            c.id
        }
        other => return Err(err(format!("Unknown action \"{other}\": use add, reply, resolve, reopen, edit or delete"))),
    };
    w.save(a)?;
    let mut v = w.reply();
    v["action"] = json!(action);
    v["comment_id"] = json!(id);
    Ok(v)
}

fn footnote(a: &Value) -> Result<Value, ToolError> {
    let action = a.param_str("action").unwrap_or_else(|| "add".into()).trim().to_ascii_lowercase();
    let text = a.param_str("text").map(|t| t.trim().to_string()).unwrap_or_default();
    let kind = NoteKind::parse(&a.param_str("kind").unwrap_or_default()).ok_or_else(|| err("kind must be \"footnote\" or \"endnote\""))?;
    let mut w = Work::open(a)?;
    let mut v = w.reply();
    v["action"] = json!(action);
    v["kind"] = json!(kind);
    match action.as_str() {
        "add" | "new" | "insert" => {
            let after = a.param_str_any(&["after", "anchor"]).filter(|s| !s.trim().is_empty() && !text.is_empty()).ok_or_else(|| err("add needs `after` (the text the note follows) and `text`"))?;
            let id = w.extras.next_note_id();
            place(&mut w.doc, &after, "", &Mark::Note(id).token())?;
            w.extras.notes.push(Note { id, kind, text });
            if let Some((k, n)) = w.extras.numbers(&extras::doc_marks(&w.doc)).get(&id) {
                v["number"] = json!(extras::note_label(*k, *n));
            }
        }
        "edit" | "delete" | "remove" => {
            let n = a.param_u32("number").ok_or_else(|| err("needs `number`: the note as numbered in the document"))? as usize;
            let nums = w.extras.numbers(&extras::doc_marks(&w.doc));
            let id = nums.iter().find(|(_, (k, m))| *k == kind && *m == n).map(|(id, _)| *id).ok_or_else(|| err(format!("There is no note {n}")))?;
            if action == "edit" {
                if text.is_empty() {
                    return Err(err("edit needs the new `text`"));
                }
                w.extras.notes.iter_mut().filter(|x| x.id == id).for_each(|x| x.text = text.clone());
            } else {
                w.extras.notes.retain(|x| x.id != id);
            }
            v["number"] = json!(n);
        }
        other => return Err(err(format!("Unknown action \"{other}\": use add, edit or delete"))),
    }
    w.save(a)?;
    Ok(v)
}

fn list_templates(_: &Value) -> Result<Value, ToolError> {
    let v: Vec<Value> = templates::TEMPLATES.iter().map(|t| json!({ "id": t.id, "summary": t.summary, "design": t.design(""), "skeleton": t.skeleton })).collect();
    Ok(json!({ "templates": v }))
}

/// An object schema: `props` as `name: type or schema`, `need` the required ones.
fn schema(mut props: Value, need: &[&str], id: bool, writes: bool) -> Value {
    let p = props.as_object_mut().expect("an object");
    for v in p.values_mut() {
        if let Some(t) = v.as_str() {
            *v = json!({ "type": t });
        }
    }
    if id {
        p.insert("doc_id".into(), json!({ "type": "string", "description": "File path or title; default: the document used last" }));
    }
    if writes {
        p.insert("allow_loss".into(), json!({ "type": "boolean", "description": "Write even when content Word cannot keep is removed" }));
    }
    json!({ "type": "object", "properties": props, "required": need })
}

pub fn tools() -> Vec<Tool> {
    let md = json!({ "type": "string", "description": "Markdown" });
    vec![
        Tool::new("doc_create", create).description("Create a document from Markdown content, a template, or both.").aliases(&["create_document", "new_document"]).schema(schema(json!({ "title": "string", "content": md, "template": { "type": "string", "enum": ["blank", "letter", "invoice", "report", "notes"] } }), &[], false, false)),
        Tool::new("doc_write", write).description("Replace the whole text of a document; its notes and comments go too.").aliases(&["write_document", "update_document"]).destructive().schema(schema(json!({ "content": md }), &["content"], true, true)),
        Tool::new("doc_edit", edit).description("Replace the first occurrence of `old` with `new`, keeping its formatting.").aliases(&["edit_document", "modify_document", "change_document", "replace_text"]).schema(schema(json!({ "old": "string", "new": "string" }), &["old"], true, true)),
        Tool::new("doc_append", append).description("Add Markdown content at the end of a document.").aliases(&["append_text", "add_to_document"]).schema(schema(json!({ "content": md }), &["content"], true, true)),
        Tool::new("doc_read", read).description("Read a document as Markdown, notes as [^1].").aliases(&["read_document", "open_document", "doc_open"]).read_only().schema(schema(json!({}), &[], true, false)),
        Tool::new("doc_list", list).description("List the recent documents, latest first.").aliases(&["list_documents", "documents"]).read_only().schema(schema(json!({}), &[], false, false)),
        Tool::new("doc_delete", delete).description("Move a document to the Trash.").aliases(&["delete_document", "remove_document"]).destructive().schema(schema(json!({ "doc_id": "string" }), &["doc_id"], false, false)),
        Tool::new("doc_design", design)
            .description("Set the look of the exported pages: template, cover, contents, header, page numbers, paper, margins (mm). Only the keys given change; a template turns on header and page numbers.")
            .aliases(&["doc_layout", "format_document", "style_document"])
            .idempotent()
            .schema(schema(
                json!({ "template": { "type": "string", "enum": ["plain", "classic", "modern", "minimal"] }, "cover": "boolean", "toc": "boolean", "header": "boolean", "page_numbers": "boolean", "paper": { "type": "string", "enum": ["a4", "letter"] }, "subtitle": "string", "author": "string", "date": "string", "lang": "string", "accent": { "type": "string", "description": "#RRGGBB" }, "margin_top": "number", "margin_right": "number", "margin_bottom": "number", "margin_left": "number" }),
                &[], true, true,
            )),
        Tool::new("doc_export", export).description("Save a copy in Documents as docx, pdf, odt, md or html, composed with the design.").aliases(&["export_document", "save_document_as", "doc_save_as"]).schema(schema(json!({ "format": { "type": "string", "enum": ["docx", "pdf", "odt", "md", "html"] } }), &[], true, false)),
        Tool::new("doc_import", import).description("Open a file from the user's home in Word (.odt, .docx, .rtf, .md, .html, .txt).").aliases(&["import_document"]).schema(schema(json!({ "path": "string" }), &["path"], false, false)),
        Tool::new("doc_insert_image", insert_image)
            .description("Put a picture file into a document, after the paragraph holding `after` or at the end.")
            .aliases(&["insert_image", "doc_add_image", "add_picture"])
            .schema(schema(json!({ "path": "string", "after": "string", "caption": "string", "width": { "type": "number", "description": "Percent of the text width, 10 to 100" } }), &["path"], true, true)),
        Tool::new("doc_find", find_in).description("Count and show where a text occurs.").aliases(&["find_in_document", "doc_search"]).read_only().schema(schema(json!({ "text": "string", "match_case": "boolean", "whole_word": "boolean" }), &["text"], true, false)),
        Tool::new("doc_replace", replace).description("Replace every occurrence of a text (or the first, with all: false).").aliases(&["replace_in_document", "doc_replace_all", "find_replace"]).schema(schema(json!({ "find": "string", "replace": "string", "match_case": "boolean", "whole_word": "boolean", "all": "boolean" }), &["find"], true, true)),
        Tool::new("doc_comments", comments).description("List the comment threads in the order of the text.").aliases(&["list_comments", "doc_list_comments"]).read_only().schema(schema(json!({ "resolved": { "type": "boolean", "description": "false leaves resolved threads out" } }), &[], true, false)),
        Tool::new("doc_comment", comment)
            .description("Add a comment on the text `anchor`, or reply to, resolve, reopen, edit or delete comment `comment_id`.")
            .aliases(&["comment_document", "add_comment", "doc_add_comment"])
            .schema(schema(json!({ "action": { "type": "string", "enum": ["add", "reply", "resolve", "reopen", "edit", "delete"] }, "anchor": "string", "text": "string", "comment_id": "integer" }), &[], true, true)),
        Tool::new("doc_footnote", footnote)
            .description("Add a footnote or endnote after the text `after`, or edit or delete the note shown as `number`.")
            .aliases(&["add_footnote", "doc_add_footnote", "doc_endnote", "add_endnote"])
            .schema(schema(json!({ "action": { "type": "string", "enum": ["add", "edit", "delete"] }, "after": "string", "text": "string", "kind": { "type": "string", "enum": ["footnote", "endnote"] }, "number": "integer" }), &[], true, true)),
        Tool::new("doc_templates", list_templates).description("List the templates doc_create takes.").aliases(&["list_templates", "document_templates"]).read_only().schema(schema(json!({}), &[], false, false)),
    ]
}

