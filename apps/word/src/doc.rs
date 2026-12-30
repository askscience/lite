//! An open document: WordCraft's editing session on it, the file it came from
//! and how it goes back there.
//!
//! Saving writes only what changed into that file ([`crate::splice`] for .docx,
//! [`crate::odf`] for .odt), so what the app does not know stays. Only a change that
//! cannot be placed there makes a new file; what that would drop is asked about first.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use lite_office::files;
use lite_office::crypt::{self, Lock};
use lite_office::keep::{self, Lost};
use lite_office::{repair, strict};
use lite_word_core::engine::{self, Design, Format};
use lite_word_core::extras;
use serde_json::{json, Value};
use wordcraft_doc::para::InlineObject;
use wordcraft_doc::{Block, Document, StoryRef};
use wordcraft_engine::Session;

use crate::{odf, splice};

fn trace(s: &str) {
    if std::env::var_os("LITE_WORD_TRACE").is_some() {
        eprintln!("lite-word: {s}");
    }
}

/// The step of what the assistant wrote ([`Doc::follow`]).
pub const FOLLOWED: &str = "Assistant";

/// Where an .odt keeps its design (theme, cover, contents, header).
const DESIGN_PART: &str = "lite/design.json";

pub struct Doc {
    pub s: Session,
    pub path: Option<PathBuf>,
    pub format: Format,
    /// The file's name without extension, or the title of one never saved.
    pub title: String,
    pub design: Design,
    /// The file as it was opened or last saved.
    file: Option<Arc<Vec<u8>>>,
    /// The document as that file has it: a save writes what differs from it.
    base: Option<Document>,
    /// The user agreed to drop it.
    pub accepted: bool,
    pub mtime: Option<SystemTime>,
    saved_rev: u64,
    design_dirty: bool,
    /// The password the file is closed with.
    pub lock: Option<Lock>,
}

/// A document read from bytes, before it becomes a session (made on a worker).
pub struct Loaded {
    pub doc: Document,
    pub format: Format,
    pub design: Design,
    pub file: Arc<Vec<u8>>,
    /// The document as `file` has it, when `doc` was changed since.
    pub base: Option<Document>,
    pub lock: Option<Lock>,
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

/// A document to write on a thread: blocks are shared, so taking one is cheap.
pub struct Snap {
    doc: Document,
    design: Design,
    title: String,
    format: Format,
    file: Option<Arc<Vec<u8>>>,
    base: Option<Document>,
    pub lock: Option<Lock>,
}

impl Snap {
    /// What goes to the disk: closed with the document's password, if it has one.
    /// `often`: one of the copies written while the user types.
    pub fn sealed(&self, bytes: &[u8], format: Format, often: bool) -> Result<Vec<u8>, String> {
        match (&self.lock, lock_kind(format)) {
            (Some(l), Some(k)) if l.kind() == k => if often { l.seal_quick(bytes) } else { l.seal(bytes) },
            (Some(l), Some(k)) => l.of(k).seal(bytes),
            _ => Ok(bytes.to_vec()),
        }
    }

    /// The bytes to write over the document's file, or as a new one of `format`; and what
    /// of the file is not in them, when it had to be written anew.
    pub fn encode(&self, format: Format) -> Result<(Vec<u8>, Vec<Lost>), String> {
        let file = self.file.as_deref().map(|v| v.as_slice()).filter(|v| format == self.format && !v.is_empty());
        let mut lost = Vec::new();
        if let (Some(f), Some(base)) = (file, &self.base) {
            match self.spliced(f, base, format) {
                Some(Ok(b)) => return Ok((b, lost)),
                Some(Err(e)) => {
                    trace(&format!("written anew: {}", e.0));
                    let out = self.anew(format)?;
                    lost = keep::lost(f, &out, true);
                    if lost.is_empty() {
                        lost.push(Lost::Other);
                    }
                    return Ok((out, lost));
                }
                None => {}
            }
        }
        Ok((self.anew(format)?, lost))
    }

    fn anew(&self, format: Format) -> Result<Vec<u8>, String> {
        let out = write(&self.doc, format)?;
        if format == Format::Odt {
            return self.designed(out).map_err(|e| e.0.to_string());
        }
        Ok(out)
    }

    /// The file with only the changes written into it; `None` where that is not done.
    pub fn spliced(&self, file: &[u8], base: &Document, format: Format) -> Option<Result<Vec<u8>, splice::Lost>> {
        if format == Format::Odt {
            return Some(odf::write(&self.doc, file, base).and_then(|b| self.designed(b)));
        }
        if format != Format::Docx {
            return None;
        }
        let read = |b: Vec<u8>| docx(&b).ok();
        Some(splice::save_docx(file, base, &self.doc, &read))
    }

    /// With the design it has, for the next time.
    fn designed(&self, b: Vec<u8>) -> Result<Vec<u8>, splice::Lost> {
        let json = self.design.to_json();
        let had = keep::part(&b, DESIGN_PART);
        if self.design == Design::default() && had.is_none() || had.as_deref() == Some(json.as_bytes()) {
            return Ok(b);
        }
        Ok(keep::put_part(b, DESIGN_PART, json.as_bytes()))
    }

    /// The document this holds: what the file written from it is.
    pub fn into_doc(self) -> Document {
        self.doc
    }

    /// The document as it is exported: composed when it has a design.
    pub fn finished(&self) -> Document {
        if self.design == Design::default() {
            let mut d = self.doc.clone();
            if d.core.title.is_empty() {
                d.core.title = self.title.clone();
            }
            d
        } else {
            engine::compose_page(self.doc.clone(), &self.title, &self.design)
        }
    }

    /// Exports in any format, PDF included.
    pub fn export(&self, format: Format) -> Result<Vec<u8>, String> {
        if format == Format::Pdf {
            engine::export(&self.finished(), format).map_err(|e| e.to_string())
        } else {
            write(&self.finished(), format)
        }
    }
}

/// Which kind of password protection a format has.
fn lock_kind(f: Format) -> Option<crypt::Kind> {
    match f {
        Format::Docx => Some(crypt::Kind::Ooxml),
        Format::Odt => Some(crypt::Kind::Odf),
        _ => None,
    }
}

/// What [`load`] says of a file that needs a password.
pub const LOCKED: &str = "the document is protected with a password";

/// Opens a protected file with `password`, or with the lock it was opened with before.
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

/// Reads `bytes`, named `name`; of a damaged package what is left of it.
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
    let done = |doc: Document, format: Format, design: Design, bytes: Arc<Vec<u8>>| Loaded { doc, format, design, file: bytes, base: None, lock: None, damaged: None };
    if crypt::protected(&bytes).is_some() {
        let known = crypt::open_known(&bytes).ok_or(LOCKED)?;
        return unlocked(name, known).map_err(|e| e.to_string());
    }
    if keep::is_package(&bytes) {
        let parts = keep::parts(&bytes).unwrap_or_default();
        if parts.contains_key(odf::read::CONTENT) {
            let r = odf::read::read(&parts).ok_or("not a readable .odt")?;
            let design = parts.get(DESIGN_PART).and_then(|d| std::str::from_utf8(d).ok()).map(Design::from_json).unwrap_or_default();
            let mut doc = r.doc;
            odf::numbered(&mut doc);
            return Ok(done(doc, Format::Odt, design, bytes));
        }
        // Word's own, whatever the file is called.
        if parts.contains_key("[Content_Types].xml") {
            let doc = docx(&bytes).map_err(|e| e.to_string())?;
            return Ok(done(doc, Format::Docx, Design::default(), bytes));
        }
    }
    let ext = name.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    // Markdown's notes ([^1]) are notes, not text.
    let mut marked: Option<Vec<u8>> = None;
    let mut notes = Vec::new();
    if let (Some(Format::Markdown), Ok(md)) = (Format::parse(ext), std::str::from_utf8(&bytes)) {
        let (md, n) = extras::markdown_notes_in(md, 1);
        (marked, notes) = (Some(md.into_bytes()), n);
    }
    let (doc, mut x) = engine::import(name, marked.as_deref().unwrap_or(&bytes)).map_err(|e| e.to_string())?;
    if !notes.is_empty() {
        x.notes = notes;
    }
    let mut doc = extras::materialize(&doc, &x);
    let format = Format::parse(ext).filter(|f| f.importable()).unwrap_or(Format::Docx);
    if format != Format::Rtf {
        engine::own_fonts(&mut doc);
    }
    Ok(done(doc, format, Design::default(), bytes))
}

fn docx(bytes: &[u8]) -> Result<Document, wordcraft_docx::DocxError> {
    let mut d = wordcraft_docx::read(bytes)?;
    d.ensure_nonempty();
    Ok(d)
}

/// The document as a new file of `format`.
fn write(doc: &Document, format: Format) -> Result<Vec<u8>, String> {
    let err = |e: lite_compat::errors::AppError| e.to_string();
    match format {
        Format::Docx => engine::export(doc, format).map_err(err),
        Format::Odt => odf::write_new(doc).map_err(|e| e.0.to_string()),
        f => {
            let (plain, x) = extras::extract(doc.clone());
            match f {
                Format::Markdown => Ok(engine::content_markdown(&plain, &x).into_bytes()),
                Format::Html => {
                    let html = engine::export(&plain, f).map_err(err)?;
                    Ok(extras::html_with_notes(&String::from_utf8_lossy(&html), &x).into_bytes())
                }
                _ => engine::export(&extras::inline_notes(&plain, &x), f).map_err(err),
            }
        }
    }
}

/// What a document uses that a plain format may not hold, counted.
fn features(doc: &Document) -> [(Lost, usize); 9] {
    let (mut fmt, mut pics, mut notes, mut text, mut tables, mut changes) = (0, 0, 0, 0, 0, 0);
    let (mut shapes, mut formulas, mut fields) = (0, 0, 0);
    extras::each_para(&doc.body, &mut |p| {
        text += p.text.chars().filter(|c| !c.is_whitespace() && !c.is_control() && *c != wordcraft_doc::para::OBJ).count();
        let c = &p.props;
        fmt += usize::from(c.align.is_some_and(|a| a != wordcraft_doc::Align::Left)) + usize::from(c.shading.is_some());
        for r in &p.runs {
            let q = &r.props;
            fmt += [q.bold == Some(true), q.italic == Some(true), q.underline.is_some(), q.color.is_some(), q.size.is_some(), q.font.is_some(), q.highlight.is_some()].iter().filter(|b| **b).count();
            changes += usize::from(q.ins.is_some() || q.del.is_some());
        }
        for o in &p.objects {
            match o {
                InlineObject::NoteRef { .. } => notes += 1,
                InlineObject::CommentStart { .. } | InlineObject::CommentEnd { .. } => {}
                InlineObject::Image { .. } => pics += 1,
                InlineObject::Shape { .. } | InlineObject::Graphic { .. } | InlineObject::Group { .. } => shapes += 1,
                InlineObject::Equation { .. } => formulas += 1,
                InlineObject::Field { .. } | InlineObject::Opaque { .. } => fields += 1,
                _ => {}
            }
        }
    });
    for b in &doc.body {
        tables += usize::from(matches!(b.as_ref(), Block::Table(_)));
    }
    [(Lost::Formatting, fmt + tables), (Lost::Pictures, pics), (Lost::Notes, notes), (Lost::Comments, doc.comments.len()), (Lost::Text, text), (Lost::Changes, changes), (Lost::Drawings, shapes), (Lost::Formulas, formulas), (Lost::Fields, fields)]
}

impl Doc {
    fn session(doc: Document) -> Session {
        let mut s = Session::new(doc);
        // The spelling dictionaries are English only and take memory.
        s.view.proofing = false;
        s.view.marks = false;
        // Its AutoCorrect knows English: only what holds in every language stays.
        let a = &mut s.prefs.autocorrect;
        (a.replace_text, a.two_initial_caps, a.cap_sentences, a.cap_cells, a.cap_days, a.ordinals, a.smart_quotes) = (false, false, false, false, false, false, false);
        s.author = std::env::var("USER").unwrap_or_default();
        s.autosave = false;
        s
    }

    /// A new, untitled document.
    pub fn new(title: &str, content: Document, design: Design) -> Doc {
        let mut content = content;
        content.ensure_nonempty();
        engine::own_fonts(&mut content);
        engine::apply_look(&mut content, &design, &Design::default());
        engine::set_page(&mut content, &design);
        let s = Doc::session(content);
        let saved_rev = s.rev();
        Doc { s, path: None, format: Format::Odt, title: title.to_string(), design, file: None, base: None, accepted: false, mtime: None, saved_rev, design_dirty: false, lock: None }
    }

    pub fn opened(l: Loaded, path: Option<PathBuf>, title: &str) -> Doc {
        let base = l.base.unwrap_or_else(|| l.doc.clone());
        let s = Doc::session(l.doc);
        let saved_rev = s.rev();
        // A damaged file stays as it is: what was read of it is a new document.
        let path = path.filter(|_| l.damaged.is_none());
        let mtime = path.as_deref().and_then(files::mtime);
        let (file, base) = if l.damaged == Some(Damage::Parts) { (None, None) } else { (Some(l.file), Some(base)) };
        Doc { s, title: title.to_string(), format: l.format, design: l.design, file, base, accepted: false, mtime, path, saved_rev, design_dirty: l.damaged.is_some(), lock: l.lock }
    }

    /// The document as its file has it.
    #[cfg(test)]
    pub fn opened_as(&self) -> Option<&Document> {
        self.base.as_ref()
    }

    pub fn dirty(&self) -> bool {
        self.s.rev() != self.saved_rev || self.design_dirty
    }

    /// Marks unsaved work (a recovered copy).
    pub fn set_dirty(&mut self) {
        self.design_dirty = true;
    }

    /// Runs one of WordCraft's commands; `None` when it was refused.
    pub fn run(&mut self, id: &str, params: Value) -> Option<Value> {
        match crate::marks::run(&mut self.s, id, &params) {
            Ok(v) => {
                if id.starts_with("table.insertRow") {
                    engine::mend_merges(&mut self.s.doc.body);
                }
                Some(v)
            }
            Err(e) => {
                if std::env::var_os("LITE_WORD_TRACE").is_some() {
                    eprintln!("lite-word: {id}: {e}");
                }
                None
            }
        }
    }

    /// The name of the document for its recovery copy.
    pub fn slot(&self) -> String {
        self.path.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|| format!("untitled-{}-{}", std::process::id(), self.s.document_id()))
    }

    pub fn snap(&self) -> Snap {
        Snap { doc: self.s.doc.clone(), design: self.design.clone(), title: self.title.clone(), format: self.format, file: self.file.clone(), base: self.base.clone(), lock: self.lock.clone() }
    }

    /// What another format than the document's own does not hold of it.
    pub fn would_lose(&self, format: Format) -> Vec<Lost> {
        if format == self.format {
            return Vec::new();
        }
        let mut v = Vec::new();
        if self.lock.is_some() && lock_kind(format).is_none() {
            v.push(Lost::Password);
        }
        let snap = self.snap();
        if let Ok((out, _)) = snap.encode(format) {
            // Objects and macros are in the file, not in what is shown of it.
            if let Some((own, _)) = self.file.as_ref().and_then(|_| snap.encode(self.format).ok()) {
                v.extend(keep::held(&own).into_iter().zip(keep::held(&out)).filter(|(had, has)| had.1 > has.1).map(|(had, _)| had.0));
            }
            if let Ok(back) = load(&format!("a.{}", format.ext()), out) {
                let (had, has) = (features(&self.s.doc), features(&back.doc));
                // A drawing kept as a picture of it is still there.
                let drawn = has[1].1.saturating_sub(had[1].1);
                for ((k, had), (_, has)) in had.into_iter().zip(has) {
                    let has = if k == Lost::Drawings { has + drawn } else { has };
                    if had > has && (k != Lost::Text || had > has + has / 100) {
                        v.push(k);
                    }
                }
            }
        }
        v.sort();
        v.dedup();
        v
    }

    pub fn rev(&self) -> u64 {
        self.s.rev()
    }

    /// The document, as it was at `rev`, was written to `path` as `bytes`.
    pub fn saved(&mut self, path: &Path, format: Format, bytes: Vec<u8>, rev: u64, was: Document) {
        self.base = Some(was);
        if self.format != format || self.path.as_deref() != Some(path) {
            self.accepted = false;
        }
        self.format = format;
        self.title = files::title_of(path);
        self.path = Some(path.to_path_buf());
        self.mtime = files::mtime(path);
        self.file = Some(Arc::new(bytes));
        self.saved_rev = rev;
        self.design_dirty = false;
    }

    /// Changes the design; the page follows it (one undo step).
    pub fn set_design(&mut self, d: Design) {
        let was = self.design();
        if d == was {
            return;
        }
        let mut doc = self.s.doc.clone();
        engine::apply_look(&mut doc, &d, &was);
        self.s.push_undo("Design", self.s.doc.clone(), self.s.sel.clone());
        self.s.doc = doc;
        self.s.touch();
        self.design = d;
        self.design_dirty = true;
    }

    /// The file was written by another program (the assistant, `by_ai`) while this window
    /// had it as it was: its new content is one more step of this document's history.
    pub fn follow(&mut self, d: Doc, by_ai: bool) {
        let was = std::mem::replace(&mut self.s.doc, d.s.doc);
        self.s.push_undo(if by_ai { FOLLOWED } else { "Document" }, was, self.s.sel.clone());
        // The caret stays where it was, if there is still text.
        let at = self.s.sel.focus.clone();
        let there = self.s.doc.para_at(&at).is_some_and(|p| at.off <= p.text.len() && p.text.is_char_boundary(at.off));
        self.s.sel.focus = if there { at } else { self.s.doc.start_of(StoryRef::Body) };
        self.s.sel.anchor = self.s.sel.focus.clone();
        self.s.touch();
        (self.format, self.design, self.file, self.base, self.mtime, self.lock) = (d.format, d.design, d.file, d.base, d.mtime, d.lock);
        (self.saved_rev, self.design_dirty, self.accepted) = (self.s.rev(), d.design_dirty, false);
    }

    /// The design with the page as the document has it.
    pub fn design(&self) -> Design {
        engine::page_design(&self.s.doc, &self.design)
    }

    /// Headings 1 to 3: block index, level, text.
    pub fn outline(&self) -> Vec<(usize, u8, String)> {
        let head = |b: &Block| {
            let p = b.as_para()?;
            let l: u8 = p.props.style.as_deref()?.strip_prefix("Heading")?.trim().parse().ok()?;
            let s = p.plain_text().replace(['\t', '\n', '\u{c}'], " ").trim().to_string();
            (l <= 3 && !s.is_empty()).then_some((l, s))
        };
        self.s.doc.body.iter().enumerate().filter_map(|(i, b)| head(b).map(|(l, s)| (i, l, s))).collect()
    }

    /// The comment threads in the order of the text.
    pub fn comments(&self) -> Vec<Thread> {
        let d = &self.s.doc;
        let mut order: Vec<u32> = Vec::new();
        extras::each_para(&d.body, &mut |p| {
            for o in &p.objects {
                if let InlineObject::CommentStart { id, .. } = o {
                    if !order.contains(id) {
                        order.push(*id);
                    }
                }
            }
        });
        for (id, c) in &d.comments {
            if c.parent.is_none() && !order.contains(id) {
                order.push(*id);
            }
        }
        let one = |id: u32| {
            let c = d.comments.get(&id)?;
            let text = d.parts.get(&c.part).map(|p| {
                let mut v = Vec::new();
                extras::each_para(&p.blocks, &mut |p| v.push(p.plain_text()));
                v.join("\n")
            });
            Some(Note { id, author: c.author.clone(), date: c.date.clone(), text: text.unwrap_or_default() })
        };
        let top = |id: &u32| d.comments.get(id).is_some_and(|c| c.parent.is_none());
        order
            .iter()
            .filter(|id| top(id))
            .filter_map(|&id| {
                let replies = d.comments.iter().filter(|(_, c)| c.parent == Some(id)).filter_map(|(r, _)| one(*r)).collect();
                Some(Thread { head: one(id)?, resolved: d.comments.get(&id)?.resolved, replies })
            })
            .collect()
    }

    /// Whether the caret is in a table.
    pub fn in_table(&self) -> bool {
        self.s.sel.focus.path.0.len() > 1
    }

    pub fn in_body(&self) -> bool {
        self.s.sel.focus.story == StoryRef::Body
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub id: u32,
    pub author: String,
    pub date: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Thread {
    pub head: Note,
    pub resolved: bool,
    pub replies: Vec<Note>,
}

/// The parameters of a caret move that extends the selection.
pub fn extend(on: bool) -> Value {
    json!({ "extend": on })
}

#[cfg(test)]
mod tests {
    use super::*;
    use wordcraft_doc::para::OBJ;
    use wordcraft_doc::props::CharProps;

    const MD: &str = "# Title\n\nSome **bold** and *italic* text with a [link](https://example.org).\n\n- one\n- two\n\n| A | B |\n|---|---|\n| 1 | 2 |\n\nThe end.";

    fn sample() -> Doc {
        Doc::new("Sample", engine::markdown_to_doc(MD), Design::default())
    }

    fn reopen(d: &Doc, f: Format) -> Doc {
        let bytes = d.snap().encode(f).unwrap().0;
        Doc::opened(load(&format!("a.{}", f.ext()), bytes).unwrap(), None, "Sample")
    }

    fn text(d: &Doc) -> String {
        let mut v = Vec::new();
        extras::each_para(&d.s.doc.body, &mut |p| v.push(p.plain_text()));
        v.join("\n")
    }

    #[test]
    fn types_undoes_and_saves() {
        let mut d = sample();
        assert!(!d.dirty());
        d.run("caret.docEnd", json!({})).unwrap();
        d.run("text.insert", json!({"text": " More."})).unwrap();
        assert!(d.dirty() && text(&d).ends_with("The end. More."));
        for f in [Format::Odt, Format::Docx] {
            let r = reopen(&d, f);
            assert_eq!(text(&r).trim_end(), text(&d).trim_end(), "{f:?}");
            assert_eq!(r.outline().len(), 1);
        }
        d.run("edit.undo", json!({})).unwrap();
        assert!(text(&d).ends_with("The end."));
    }

    #[test]
    fn notes_and_comments_come_back() {
        let mut d = sample();
        d.run("caret.docEnd", json!({})).unwrap();
        d.run("references.footnote", json!({"text": "A note"})).unwrap();
        d.run("insert.closeHeader", json!({}));
        d.run("caret.docStart", json!({})).unwrap();
        d.run("caret.end", extend(true)).unwrap();
        d.run("review.newComment", json!({"text": "Look here"})).unwrap();
        let t = d.comments();
        assert_eq!((t.len(), t[0].head.text.as_str()), (1, "Look here"));
        d.run("review.reply", json!({"id": t[0].head.id, "text": "Seen"})).unwrap();
        for f in [Format::Odt, Format::Docx] {
            let r = reopen(&d, f);
            let t = r.comments();
            assert_eq!((t.len(), t[0].replies.len(), t[0].replies[0].text.as_str()), (1, 1, "Seen"), "{f:?}");
            assert!(features(&r.s.doc).iter().any(|(k, n)| *k == Lost::Notes && *n == 1), "{f:?}");
        }
        assert!(d.would_lose(Format::Txt).contains(&Lost::Comments));
        assert!(!d.would_lose(Format::Odt).contains(&Lost::Comments));
    }

    /// What the pages show, drawing by drawing.
    fn shown(d: &mut Doc) -> Vec<String> {
        let l = d.s.layout();
        let mut v = Vec::new();
        let opts = wordcraft_layout::display::DisplayOptions::default();
        for p in &l.pages {
            let show = wordcraft_layout::display::ItemDisplay::new(&d.s.doc, p);
            v.extend(p.items.iter().flat_map(|i| show.draws(i, &opts)).map(|d| format!("{d:?}")));
        }
        v
    }

    /// The same drawing, places within half a point (files keep hundredths of a cm).
    fn near(a: &str, b: &str) -> bool {
        let split = |s: &str| -> (String, Vec<f64>) {
            let (mut words, mut nums, mut n) = (String::new(), Vec::new(), String::new());
            for c in s.chars().chain([' ']) {
                if c.is_ascii_digit() || (c == '.' && !n.is_empty()) {
                    n.push(c);
                } else {
                    if let Ok(v) = n.parse() {
                        nums.push(v);
                        words.push('#');
                    }
                    n.clear();
                    words.push(c);
                }
            }
            (words, nums)
        };
        let ((wa, na), (wb, nb)) = (split(a), split(b));
        wa == wb && na.len() == nb.len() && na.iter().zip(&nb).all(|(a, b)| (a - b).abs() < 0.5)
    }

    #[test]
    fn everything_the_toolbar_sets_comes_back() {
        let png = {
            let mut out = std::io::Cursor::new(Vec::new());
            image::RgbaImage::from_pixel(40, 20, image::Rgba([200, 40, 40, 255])).write_to(&mut out, image::ImageFormat::Png).unwrap();
            out.into_inner()
        };
        let html = engine::picture_html(&png, "red", 100.0).unwrap();
        let data = html.split("base64,").nth(1).unwrap().split('"').next().unwrap().to_string();
        let cases: Vec<(&str, Value)> = vec![
            ("format.bold", json!({"on": true})), ("format.italic", json!({"on": true})), ("format.underline", json!({"on": true})), ("format.strikethrough", json!({"on": true})),
            ("format.color", json!({"color": "#336699"})), ("format.highlight", json!({"color": "yellow"})), ("format.font", json!({"name": "JetBrains Mono"})), ("format.size", json!({"size": 17.5})),
            ("para.alignCenter", json!({})), ("para.alignRight", json!({})), ("para.justify", json!({})), ("para.bullets", json!({"off": false})), ("para.numbering", json!({"off": false})),
            ("para.style", json!({"style": "Heading3"})), ("para.style", json!({"style": "Quote"})), ("insert.link", json!({"url": "https://example.org/a?b=1&c=2"})),
            ("insert.table", json!({"rows": 3, "cols": 3})), ("text.pageBreak", json!({})), ("text.lineBreak", json!({})), ("text.tab", json!({})), ("references.endnote", json!({})),
            ("insert.picture", json!({"data": data, "width": 60, "alt": "red"})),
        ];
        let mut wrong = Vec::new();
        for (id, p) in &cases {
            let mut d = Doc::new("Sample", engine::markdown_to_doc("First line here.\n\nSecond **mixed** line.\n\nThird."), Design::default());
            d.run("caret.docStart", json!({})).unwrap();
            d.run("caret.down", json!({}));
            d.run("caret.home", json!({}));
            if id.starts_with("format") || *id == "insert.link" {
                d.run("caret.wordRight", extend(true)).unwrap();
            }
            if d.run(id, p.clone()).is_none() { wrong.push(format!("{id}: refused")); continue; }
            let was = shown(&mut d);
            for f in [Format::Odt, Format::Docx] {
                let l = load(&format!("a.{}", f.ext()), d.snap().encode(f).unwrap().0).unwrap();
                let mut r = Doc::opened(l, None, "Sample");
                let now = shown(&mut r);
                let k = (0..was.len().max(now.len())).find(|k| !matches!((was.get(*k), now.get(*k)), (Some(a), Some(b)) if near(a, b)));
                // The mark of an endnote comes back a little smaller: only its text counts.
                let notes = *id == "references.endnote" && was.len() == now.len();
                if let Some(k) = k.filter(|_| !notes) {
                    let cut = |v: &Vec<String>| v.get(k).map(|s| s.chars().take(150).chain(['~']).chain(s.chars().skip(s.chars().count().saturating_sub(200))).collect::<String>());
                    wrong.push(format!("{id} {p} {f:?}: {} / {} drawings, at {k}\n   {:?}\n   {:?}", was.len(), now.len(), cut(&was), cut(&now)));
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n").chars().take(14000).collect::<String>());
    }

    #[test]
    fn markdown_notes_open_as_notes() {
        let md = "# T\n\nText[^1] here.\n\n[^1]: The note\n";
        let d = Doc::opened(load("a.md", md.into()).unwrap(), None, "a");
        assert!(features(&d.s.doc).iter().any(|(k, n)| *k == Lost::Notes && *n == 1));
        let back = String::from_utf8(d.snap().encode(Format::Markdown).unwrap().0).unwrap();
        assert!(back.contains("Text[^1] here") && back.contains("[^1]: The note"), "{back}");
    }

    #[test]
    fn a_password_stays_on_the_file() {
        for f in [Format::Odt, Format::Docx] {
            let other = if f == Format::Odt { Format::Docx } else { Format::Odt };
            let kind = lock_kind(f).unwrap();
            let file = Lock::new("s\u{e9}same", kind).seal(&sample().snap().encode(f).unwrap().0).unwrap();
            assert_eq!(load("a", file.clone()).err().as_deref(), Some(LOCKED));
            assert_eq!(unlock("a", &file, "sesame").err(), Some(crypt::Closed::Wrong));
            let mut d = Doc::opened(unlock("a", &file, "s\u{e9}same").unwrap(), None, "a");
            d.run("caret.docEnd", json!({})).unwrap();
            d.run("text.insert", json!({"text": " Added."})).unwrap();
            let snap = d.snap();
            for (g, often) in [(f, false), (f, true), (other, false)] {
                let (plain, lost) = snap.encode(g).unwrap();
                assert_eq!(lost, vec![]);
                let out = snap.sealed(&plain, g, often).unwrap();
                assert_eq!(crypt::protected(&out), lock_kind(g));
                let back = unlock_again("a", &out, d.lock.as_ref().unwrap()).unwrap();
                assert_eq!(back.format, g);
                assert!(text(&Doc::opened(back, None, "a")).contains("The end. Added."));
            }
            // A format without passwords says so before it takes it off.
            assert!(d.would_lose(Format::Txt).contains(&Lost::Password) && !d.would_lose(other).contains(&Lost::Password));
        }
    }

    /// The protected files of other programs: opened, edited, saved with their password.
    #[test]
    #[ignore = "needs the files"]
    fn protected_files_of_other_programs() {
        let dir = PathBuf::from(std::env::var_os("LITE_CRYPT_FILES").unwrap());
        for (name, pw) in [("bug53475-password-is-pass.docx", "pass"), ("bug53475-password-is-solrcell.docx", "solrcell"), ("protected_agile.docx", "VelvetSweatshop"), ("sha1_correct.odt", "1012345678901234567890123456789012345678901234567890")] {
            let bytes = std::fs::read(dir.join(name)).unwrap();
            let mut d = Doc::opened(unlock(name, &bytes, pw).unwrap(), None, "a");
            let was = text(&d);
            d.run("caret.docStart", json!({})).unwrap();
            d.run("text.insert", json!({"text": "Lite "})).unwrap();
            let snap = d.snap();
            let (plain, lost) = snap.encode(d.format).unwrap();
            assert_eq!(lost, vec![], "{name}");
            let back = Doc::opened(unlock(name, &snap.sealed(&plain, d.format, false).unwrap(), pw).unwrap(), None, "a");
            assert_eq!(text(&back), format!("Lite {was}"), "{name}");
        }
    }

    #[test]
    fn a_note_moves_and_changes_at_once() {
        for f in [Format::Odt, Format::Docx] {
            let first = Doc::new("a", engine::markdown_to_doc("One.\n\nTwo.\n\nThree."), Design::default());
            let mut d = first;
            d.s.sel = wordcraft_engine::Selection::caret(wordcraft_doc::Pos::body(0, 3));
            d.run("references.footnote", json!({"text": "The note"})).unwrap();
            let file = d.snap().encode(f).unwrap().0;
            let mut d = Doc::opened(load(&format!("a.{}", f.ext()), file).unwrap(), None, "a");
            d.s.sel = wordcraft_engine::Selection { anchor: wordcraft_doc::Pos::body(0, 0), focus: wordcraft_doc::Pos::body(1, 0) };
            d.run("edit.cut", json!({})).unwrap();
            d.run("caret.docEnd", json!({})).unwrap();
            d.run("text.newParagraph", json!({})).unwrap();
            d.run("edit.paste", json!({})).unwrap();
            let id = *d.s.doc.parts.iter().filter(|p| p.1.kind == wordcraft_doc::PartKind::Footnote).max_by_key(|p| p.0).unwrap().0;
            d.s.sel = wordcraft_engine::Selection::caret(d.s.doc.end_of(StoryRef::Part(id)));
            d.run("text.insert", json!({"text": " has more"})).unwrap();
            let (b, lost) = d.snap().encode(f).unwrap();
            assert_eq!(lost, vec![], "{f:?}");
            let back = load(&format!("a.{}", f.ext()), b).unwrap().doc;
            assert!(splice::words(&back).iter().any(|w| w.contains("The note has more")), "{f:?} {:?}", splice::words(&back));
        }
    }

    #[test]
    fn plain_formats_say_what_they_drop() {
        let mut d = sample();
        assert_eq!(d.would_lose(Format::Markdown), vec![]);
        assert!(d.would_lose(Format::Txt).contains(&Lost::Formatting));
        d.run("select.all", json!({})).unwrap();
        d.run("format.color", json!({"color": "FF0000"})).unwrap();
        assert!(d.would_lose(Format::Markdown).contains(&Lost::Formatting));
    }

    #[test]
    fn design_sets_the_page_and_stays_in_the_file() {
        let mut d = sample();
        let g = Design { cover: true, toc: true, margin_left: 40.0, ..Design::default() }.with_template_defaults("classic");
        d.set_design(g.clone());
        assert!((d.s.doc.last_section.margin_left - 113.4).abs() < 0.1);
        let r = reopen(&d, Format::Odt);
        assert_eq!(r.design, g);
        assert!((r.s.doc.last_section.margin_left - 113.4).abs() < 0.2);
        // The theme's look is in the file: again after a second save, as it is.
        let again = reopen(&r, Format::Odt);
        for x in [&r, &again] {
            for id in ["Normal", "Heading1", "Heading3", "Title", "Quote"] {
                let look = |d: &Doc| {
                    let mut probe = wordcraft_doc::Document::new();
                    probe.styles = d.s.doc.styles.clone();
                    let p = wordcraft_doc::Paragraph::with_text("x", Default::default()).styled(id);
                    probe.body = vec![wordcraft_doc::para_block(p)];
                    let mut s = Session::new(probe);
                    let v = wordcraft_engine::cmd::format::state(&s);
                    let h = s.layout().pages[0].items.iter().find_map(|i| if let wordcraft_layout::Placed::Lines { para, y, .. } = i { Some((para.lines[0].height, *y)) } else { None });
                    (v["font"].clone(), v["size"].clone(), v["bold"].clone(), v["italic"].clone(), v["color"].clone(), format!("{h:.0?}"))
                };
                assert_eq!(look(x), look(&d), "{id}");
            }
        }
        // Written out with what the design adds: headers and numbers on pages that had none.
        for (template, cover, toc) in [("classic", true, true), ("modern", false, true), ("minimal", true, false), ("", true, false)] {
            let mut d = sample();
            d.set_design(Design { cover, toc, ..Design::default() }.with_template_defaults(template));
            for format in [Format::Odt, Format::Docx] {
                let b = d.snap().export(format).unwrap_or_else(|e| panic!("{template} {format:?}: {e}"));
                let r = Doc::opened(load("x", b).unwrap(), None, "x");
                assert!(text(&r).contains("The end."), "{template} {format:?}");
                let p = &r.s.doc.last_section;
                assert_eq!((p.headers.default.is_some(), p.footers.default.is_some()), (!template.is_empty(), !template.is_empty()), "{template} {format:?}");
            }
        }
        let pdf = d.snap().export(Format::Pdf).unwrap();
        assert!(pdf.starts_with(b"%PDF"));
        let mut s = Session::new(d.snap().finished());
        assert!(s.layout().pages.len() >= 3);
    }

    #[test]
    fn what_the_app_does_not_know_stays() {
        // An .odt from elsewhere: a header, a macro, a chart, names of no one's.
        let d = sample();
        let mut p = keep::parts(&d.snap().encode(Format::Odt).unwrap().0).unwrap();
        let c = String::from_utf8(p["content.xml"].clone()).unwrap();
        p.insert("content.xml".into(), c.replacen("The end.", "The <x:odd xmlns:x=\"urn:odd\" x:a=\"1\"/>end.<draw:frame svg:width=\"5cm\" svg:height=\"3cm\"><draw:object xlink:href=\"./Object 1\"/></draw:frame>", 1).into_bytes());
        p.insert("Object 1/content.xml".into(), b"<office:document-content><office:chart/></office:document-content>".to_vec());
        p.insert("Basic/Standard/m.xml".into(), b"<m/>".to_vec());
        let s = String::from_utf8(p["styles.xml"].clone()).unwrap();
        assert!(s.contains("<style:master-page"), "{s}");
        let at = s.find("<style:master-page").unwrap();
        let end = at + s[at..].find("/>").unwrap();
        p.insert("styles.xml".into(), format!("{}><style:header><text:p>Running head</text:p></style:header></style:master-page>{}", &s[..end], &s[end + 2..]).into_bytes());
        let bytes = keep::write_package(&p).unwrap();
        let mut d = Doc::opened(load("b.odt", bytes.clone()).unwrap(), None, "b");
        assert_eq!(d.snap().encode(Format::Odt).unwrap(), (bytes, vec![]), "nothing done, nothing changed");
        d.run("caret.docEnd", json!({})).unwrap();
        d.run("text.insert", json!({"text": " More."})).unwrap();
        d.run("select.all", json!({})).unwrap();
        d.run("format.italic", json!({"on": true})).unwrap();
        let (b, lost) = d.snap().encode(Format::Odt).unwrap();
        assert_eq!(lost, vec![]);
        let out = keep::parts(&b).unwrap();
        for n in ["Basic/Standard/m.xml", "Object 1/content.xml", "styles.xml"] {
            assert_eq!(out[n], p[n], "{n}");
        }
        let c = String::from_utf8(out["content.xml"].clone()).unwrap();
        assert!(c.contains("<x:odd xmlns:x=\"urn:odd\" x:a=\"1\"/>") && c.contains("<draw:object xlink:href=\"./Object 1\"/></draw:frame>") && c.contains(" More."), "{c}");
    }

    #[test]
    fn a_saved_table_is_as_tall_as_it_was() {
        let mut d = sample();
        let mut r = reopen(&d, Format::Odt);
        let end = |d: &mut Doc| d.s.layout().pages[0].items.iter().map(|i| if let wordcraft_layout::Placed::Lines { y, .. } = i { *y } else { 0.0 }).fold(0.0, f32::max);
        let (a, b) = (end(&mut d), end(&mut r));
        assert!((a - b).abs() < 1.5, "{a} {b}");
    }

    /// `cargo test -p lite-word --release -- --ignored --nocapture speed`
    #[test]
    #[ignore]
    fn speed() {
        let t = std::time::Instant::now();
        let mut md = String::new();
        for i in 0..100 {
            md += &format!("## Chapter {i}\n\n");
            for _ in 0..6 {
                md += &"Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor incididunt ut labore et dolore magna aliqua. ".repeat(5);
                md += "\n\n";
            }
        }
        let mut d = Doc::new("Long", engine::markdown_to_doc(&md), Design::default());
        println!("made {:?}", t.elapsed());
        let t = std::time::Instant::now();
        let n = d.s.layout().pages.len();
        println!("first layout {:?}, {n} pages", t.elapsed());
        d.run("caret.docStart", json!({}));
        for _ in 0..5 {
            let t = std::time::Instant::now();
            d.run("text.insert", json!({"text": "x"}));
            let a = t.elapsed();
            d.s.layout();
            println!("key: command {a:?}, with layout {:?}", t.elapsed());
        }
        for f in [Format::Odt, Format::Docx, Format::Pdf] {
            let t = std::time::Instant::now();
            let b = d.snap().export(f).unwrap();
            println!("{f:?}: {:?}, {} bytes", t.elapsed(), b.len());
            if f != Format::Pdf {
                let t = std::time::Instant::now();
                load(&format!("a.{}", f.ext()), b).unwrap();
                println!("  load and check {:?}", t.elapsed());
            }
        }
        let rss = std::fs::read_to_string("/proc/self/status").unwrap();
        println!("{}", rss.lines().filter(|l| l.starts_with("VmRSS") || l.starts_with("RssAnon")).collect::<Vec<_>>().join(" "));
    }

    /// Runs a command on the paragraph of the body that holds most text.
    fn at_text(d: &mut Doc) -> Option<(usize, usize)> {
        let best = d.s.doc.body.iter().enumerate().filter_map(|(i, b)| b.as_para().map(|p| (i, p))).filter(|(_, p)| p.plain_text().split(' ').count() > 3).max_by_key(|(_, p)| p.text.len())?;
        // A word in its middle, away from objects.
        let (i, p) = best;
        let words: Vec<(usize, &str)> = p.text.match_indices(' ').map(|(k, _)| k + 1).filter_map(|k| Some((k, p.text[k..].split(|c: char| !c.is_alphanumeric()).next()?))).filter(|(k, w)| w.len() > 1 && p.run_ranges().all(|(r, c)| c.del.is_none() || r.end <= *k || r.start >= *k + w.len())).collect();
        let (k, w) = *words.get(words.len() / 2)?;
        let (k, n) = (k, w.len());
        d.s.sel = wordcraft_engine::Selection { anchor: pos(i, k), focus: pos(i, k + n) };
        Some((k, n))
    }

    fn pos(block: usize, off: usize) -> wordcraft_doc::Pos {
        wordcraft_doc::Pos::body(block, off)
    }

    type Change = (&'static str, fn(&mut Doc) -> bool);

    /// Edits as one makes them, each on the file as opened.
    fn changes() -> Vec<Change> {
        fn go(d: &mut Doc, id: &str, p: Value) -> bool {
            d.run(id, p).is_some()
        }
        vec![
            ("start", |d| { d.run("caret.docStart", json!({})); go(d, "text.insert", json!({"text": "Litecorpus "})) }),
            ("typed", |d| at_text(d).is_some() && go(d, "select.collapse", json!({})) && go(d, "text.insert", json!({"text": "X\tY & z"}))),
            ("word", |d| at_text(d).is_some() && go(d, "text.insert", json!({"text": "replaced"}))),
            ("bold", |d| at_text(d).is_some() && go(d, "format.bold", json!({"on": true}))),
            ("look", |d| at_text(d).is_some() && go(d, "format.color", json!({"color": "#336699"})) && go(d, "format.size", json!({"size": 21.0}))),
            ("link", |d| at_text(d).is_some() && go(d, "insert.link", json!({"url": "https://example.org/?a=1&b=2"}))),
            ("split", |d| at_text(d).is_some() && go(d, "select.collapse", json!({})) && go(d, "text.newParagraph", json!({}))),
            ("join", |d| {
                let Some(i) = d.s.doc.body.windows(2).position(|w| w.iter().all(|b| b.as_para().is_some_and(|p| !p.text.is_empty() && p.section.is_none()))) else { return false };
                d.s.sel = wordcraft_engine::Selection { anchor: pos(i + 1, 0), focus: pos(i + 1, 0) };
                go(d, "text.backspace", json!({}))
            }),
            ("delete", |d| {
                let Some(i) = d.s.doc.body.iter().position(|b| b.as_para().is_some_and(|p| p.text.len() > 4 && p.objects.is_empty())) else { return false };
                let n = d.s.doc.body[i].as_para().unwrap().text.len();
                d.s.sel = wordcraft_engine::Selection { anchor: pos(i, 0), focus: pos(i, n) };
                go(d, "text.delete", json!({}))
            }),
            ("center", |d| at_text(d).is_some() && go(d, "para.alignCenter", json!({}))),
            ("style", |d| at_text(d).is_some() && go(d, "para.style", json!({"style": "Heading2"}))),
            ("list", |d| at_text(d).is_some() && go(d, "para.bullets", json!({"off": false}))),
            ("note", |d| at_text(d).is_some() && go(d, "select.collapse", json!({})) && go(d, "references.footnote", json!({"text": "Lite note"}))),
            ("comment", |d| at_text(d).is_some() && go(d, "review.newComment", json!({"text": "Lite comment"}))),
            ("table", |d| at_text(d).is_some() && go(d, "select.collapse", json!({})) && go(d, "insert.table", json!({"rows": 2, "cols": 2}))),
            ("row", |d| {
                let Some(i) = d.s.doc.body.iter().position(|b| b.as_table().is_some()) else { return false };
                let q = wordcraft_doc::Pos::new(StoryRef::Body, wordcraft_doc::Path(vec![i as u32, 0, 0, 0]), 0);
                d.s.sel = wordcraft_engine::Selection { anchor: q.clone(), focus: q };
                go(d, "text.insert", json!({"text": "cell"})) && go(d, "table.insertRowBelow", json!({}))
            }),
            ("move", |d| {
                let Some(i) = d.s.doc.body.windows(2).position(|w| w.iter().all(|b| b.as_para().is_some_and(|p| p.section.is_none() && p.text.len() > 2))) else { return false };
                d.s.sel = wordcraft_engine::Selection { anchor: pos(i, 0), focus: pos(i + 1, 0) };
                go(d, "edit.cut", json!({})) && go(d, "caret.docEnd", json!({})) && go(d, "text.newParagraph", json!({})) && go(d, "edit.paste", json!({}))
            }),
            ("merge", |d| {
                let Some(i) = d.s.doc.body.iter().position(|b| b.as_table().is_some_and(|t| t.rows.len() > 1)) else { return false };
                let at = |r: u32| wordcraft_doc::Pos::new(StoryRef::Body, wordcraft_doc::Path(vec![i as u32, r, 0, 0]), 0);
                d.s.sel = wordcraft_engine::Selection { anchor: at(0), focus: at(1) };
                go(d, "table.merge", json!({}))
            }),
            ("tabs", |d| at_text(d).is_some() && go(d, "para.tabs", json!({"set": [{"pos": 123.0, "align": "right", "leader": "dot"}]}))),
            ("indents", |d| at_text(d).is_some() && go(d, "para.indents", json!({"left": 20.0, "firstLine": -9.0, "right": 14.0}))),
            ("picture", |d| at_text(d).is_some() && go(d, "select.collapse", json!({})) && go(d, "insert.picture", json!({"data": "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==", "width": 30.0, "alt": "dot"}))),
            ("header", |d| go(d, "insert.createHeader", json!({"page": 0})) && go(d, "text.insert", json!({"text": "Lite header"})) && go(d, "insert.closeHeader", json!({}))),
            ("footer", |d| go(d, "insert.createFooter", json!({"page": 0})) && go(d, "insert.pageNumber", json!({"position": "current"})) && go(d, "insert.closeHeader", json!({}))),
            ("margins", |d| { d.s.doc.last_section.margin_left += 10.0; d.s.touch(); true }),
        ]
    }

    /// The document as the format says it.
    fn told(d: &Document, format: Format) -> Document {
        if format == Format::Odt { crate::odf::save::flat(d, true) } else { d.clone() }
    }

    /// The letters by their look, spaces aside: nobody sees which run one is in.
    fn runs(d: &Document, format: Format) -> Vec<(String, CharProps)> {
        let mut v: Vec<(String, CharProps)> = Vec::new();
        extras::each_para(&told(d, format).body, &mut |p| {
            for (r, c) in p.run_ranges() {
                let s: String = p.text[r].chars().filter(|c| *c != OBJ && !c.is_whitespace()).collect();
                if s.is_empty() {
                    continue;
                }
                let mut c = c.clone();
                (c.ins, c.del, c.fmt_change) = (c.ins.map(|_| 0), c.del.map(|_| 0), None);
                if c.link.is_some() {
                    (c.style, c.underline, c.color) = (None, None, None);
                }
                if format == Format::Odt {
                    (c.size_cs, c.bold_cs, c.italic_cs) = (None, None, None);
                }
                match v.last_mut() {
                    Some(l) if l.1 == c => l.0.push_str(&s),
                    _ => v.push((s, c)),
                }
            }
        });
        v
    }

    /// The paragraphs with the numbers they show.
    fn paras(d: &Document, format: Format) -> Vec<(wordcraft_doc::ParaProps, String)> {
        let d = told(d, format);
        let (mut v, mut labels) = (Vec::new(), Vec::new());
        let mut count = wordcraft_doc::numbering::Counters::default();
        extras::each_para(&d.body, &mut |p| {
            let mut q = p.props.clone();
            (q.fmt_change, q.num_change) = (None, None);
            q.numbering = crate::odf::lists::shown(&d, p);
            labels.push(q.numbering.and_then(|n| count.next_label(&d.numbering, n.num, n.level)).map(|l| l.0).unwrap_or_default());
            v.push(q);
        });
        alike(v).into_iter().zip(labels).collect()
    }

    /// Paragraphs as they compare over a save: lists by their order in the document, not by
    /// their number inside; lengths to a tenth of a point, which is finer than a file's own
    /// units; nothing said where what is said is what holds anyway.
    fn alike(mut v: Vec<wordcraft_doc::ParaProps>) -> Vec<wordcraft_doc::ParaProps> {
        let mut lists: Vec<u32> = Vec::new();
        let tenth = |x: &mut f32| *x = (*x * 10.0).round() / 10.0;
        for q in &mut v {
            if let Some(n) = &mut q.numbering {
                let i = lists.iter().position(|l| *l == n.num).unwrap_or_else(|| { lists.push(n.num); lists.len() - 1 });
                n.num = i as u32;
            }
            for x in [&mut q.indent_left, &mut q.indent_right, &mut q.indent_first, &mut q.space_before, &mut q.space_after].into_iter().flatten() {
                tenth(x);
            }
            q.tabs.iter_mut().flatten().for_each(|t| tenth(&mut t.pos));
            (q.indent_left_chars, q.indent_right_chars, q.indent_first_chars) = (None, None, None);
            q.space_after = q.space_after.filter(|x| *x != 0.0);
            q.line_spacing = q.line_spacing.filter(|x| *x != wordcraft_doc::props::LineSpacing::Multiple(1.0));
        }
        v
    }

    #[test]
    fn a_damaged_file_opens_as_a_new_document() {
        for f in [Format::Docx, Format::Odt] {
            let mut d = Doc::new("Sample", Document::new(), Design::default());
            d.run("text.insert", json!({ "text": "What is left of it" }));
            let whole = d.snap().encode(f).unwrap().0;
            let end = whole.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
            let name = format!("a.{}", f.ext());
            // Its list of parts is gone, then a part too.
            let l = load(&name, whole[..end].to_vec()).unwrap();
            assert_eq!(l.damaged, Some(Damage::List));
            let d = Doc::opened(l, Some("/nowhere/a.docx".into()), "a");
            assert!(d.path.is_none() && d.dirty());
            let back = load(&name, d.snap().encode(f).unwrap().0).unwrap();
            assert_eq!((back.damaged, back.doc.body.len()), (None, d.s.doc.body.len()));
            let l = load(&name, whole[..end - 8].to_vec()).unwrap();
            assert_eq!(l.damaged, Some(Damage::Parts));
            let d = Doc::opened(l, None, "a");
            assert!(load(&name, d.snap().encode(f).unwrap().0).unwrap().damaged.is_none());
        }
    }

    /// One file of another program, opened and saved (scripts/office-corpus.py runs it
    /// file by file): LITE_CORPUS_FILE, results and saved copies in LITE_CORPUS_OUT.
    #[test]
    #[ignore = "needs a corpus"]
    fn corpus() {
        let path = PathBuf::from(std::env::var_os("LITE_CORPUS_FILE").unwrap());
        let out = PathBuf::from(std::env::var_os("LITE_CORPUS_OUT").unwrap());
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let say = |v: Value| std::fs::write(out.join("result.json"), v.to_string()).unwrap();
        let t = std::time::Instant::now();
        let l = match load(&name, std::fs::read(&path).unwrap()) {
            Ok(l) => l,
            Err(e) => return say(json!({ "refused": e })),
        };
        if let Some(x) = l.damaged {
            // What is left of it, saved as a new file.
            let (format, d) = (l.format, Doc::opened(l, None, "x"));
            let b = d.snap().encode(format).unwrap().0;
            std::fs::write(out.join(format!("same.{}", format.ext())), &b).unwrap();
            let same = load(&name, b).is_ok_and(|r| r.damaged.is_none() && text(&Doc::opened(r, None, "x")) == text(&d));
            return say(json!({ "damaged": format!("{x:?}"), "same": same, "letters": text(&d).chars().count() }));
        }
        let (format, open_ms) = (l.format, t.elapsed().as_millis() as u64);
        if let Some(dir) = std::env::var_os("LITE_CORPUS_PNG") {
            let layout = wordcraft_layout::layout(&l.doc, &mut wordcraft_layout::LayoutCache::new(), &wordcraft_layout::LayoutOptions::default());
            let v = engine::Preview { doc: l.doc.clone(), layout };
            let w = v.pages()[0].0;
            std::fs::write(Path::new(&dir).join(format!("{name}.png")), v.page_png(0, 400.0 / w).unwrap()).unwrap();
        }
        let mut d = Doc::opened(l, Some(path), "x");
        if std::env::var_os("LITE_CORPUS_EDITS").is_some() {
            let mut all = serde_json::Map::new();
            let path = d.path.clone().unwrap();
            for (id, f) in changes() {
                if std::env::var("LITE_CORPUS_EDITS").is_ok_and(|v| v != "1" && !v.split(',').any(|x| x == id)) {
                    continue;
                }
                let bytes = std::fs::read(&path).unwrap();
                let mut e = Doc::opened(load(&name, bytes.clone()).unwrap(), None, "x");
                if !f(&mut e) {
                    continue;
                }
                let snap = e.snap();
                let r = match snap.spliced(&bytes, snap.base.as_ref().unwrap(), format).unwrap() {
                    Err(l) => json!({ "anew": l.0 }),
                    Ok(b) => {
                        std::fs::write(out.join(format!("e-{id}.{}", format.ext())), &b).unwrap();
                        match load(&name, b) {
                            Err(x) => json!({ "broken": x }),
                            Ok(l) => {
                                let r = Doc::opened(l, None, "x");
                                let (runs, paras) = (|d: &Doc| runs(&d.s.doc, format), |d: &Doc| paras(&d.s.doc, format));
                                if std::env::var_os("LITE_WORD_TRACE").is_some() && text(&r) != text(&e) {
                                    let (a, b) = (text(&e), text(&r));
                                    let k = a.bytes().zip(b.bytes()).position(|(x, y)| x != y).unwrap_or(a.len().min(b.len())).saturating_sub(60);
                                    let cut = |s: &str| String::from_utf8_lossy(&s.as_bytes()[k.min(s.len())..(k + 160).min(s.len())]).into_owned();
                                    eprintln!("WANT {:?}\nGOT  {:?}", cut(&a), cut(&b));
                                }
                                if std::env::var_os("LITE_WORD_TRACE").is_some() {
                                    for (a, b) in paras(&e).iter().zip(&paras(&r)).filter(|(a, b)| a != b).take(9) {
                                        eprintln!("PARA {a:?}\n     {b:?}");
                                    }
                                    for (a, b) in runs(&e).iter().zip(&runs(&r)).filter(|(a, b)| a != b).take(9) {
                                        eprintln!("RUN {a:?}\n    {b:?}");
                                    }
                                }
                                json!({ "text": splice::words(&r.s.doc) == splice::words(&e.s.doc), "runs": runs(&r) == runs(&e), "paras": paras(&r) == paras(&e) })
                            }
                        }
                    }
                };
                all.insert(id.to_string(), r);
            }
            return say(json!({ "edits": all }));
        }
        let was = text(&d);
        let pages = d.s.layout().pages.len();
        let (a, lost) = d.snap().encode(format).unwrap();
        let lost: Vec<String> = lost.iter().map(|l| format!("{l:?}")).collect();
        std::fs::write(out.join(format!("same.{}", format.ext())), &a).unwrap();
        let back = Doc::opened(load(&name, a).unwrap(), None, "x");
        let same = text(&back) == was;
        d.run("caret.docStart", json!({}));
        if d.run("text.insert", json!({"text": "Litecorpus "})).is_none() {
            // A document its author protected: it can be read, not edited.
            std::fs::copy(out.join(format!("same.{}", format.ext())), out.join(format!("edit.{}", format.ext()))).unwrap();
            return say(json!({ "lost": lost, "open_ms": open_ms, "pages": pages, "same": same, "edit": true, "protected": true }));
        }
        let edited = text(&d);
        let b = d.snap().encode(format).unwrap().0;
        std::fs::write(out.join(format!("edit.{}", format.ext())), &b).unwrap();
        let back = Doc::opened(load(&name, b).unwrap(), None, "x");
        let kept = text(&back) == edited;
        say(json!({ "lost": lost, "open_ms": open_ms, "pages": pages, "same": same, "edit": kept, "inserted": edited.contains("Litecorpus ") }));
    }
}
