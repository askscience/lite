//! Footnotes, endnotes and comments.
//!
//! WordCraft's ODT and HTML codecs skip notes and annotations, so the plugin
//! carries them itself:
//!
//! - **In the content** a note reference or a comment's start/end is a
//!   *marker*: a few private-use characters in the text
//!   (`U+E000 N7 U+E001` for note 7, `C3`/`c3` for the start/end of comment 3).
//!   Markers travel unchanged through every WordCraft codec (HTML for the
//!   window, Markdown for the agent), so formatting around them survives.
//! - **Beside the content** an [`Extras`] holds what the markers point to:
//!   each note's kind and text, each comment's author, date, text, replies and
//!   resolved state.
//! - **At rest** both live in the `.odt` itself: `text:note` elements and
//!   `office:annotation` / `office:annotation-end` ranges, written into and
//!   read out of `content.xml` around WordCraft's own ODT codec
//!   ([`odt_read`], [`odt_write`]).
//! - **On export** ([`materialize`]) markers become WordCraft's real objects
//!   (`NoteRef` with a footnote/endnote part, `CommentStart`/`CommentEnd`
//!   with a comment), so `.docx` gets Word footnotes and comments and the
//!   layout puts footnotes at the bottom of their page in the preview and the
//!   PDF. Reading a `.docx` does the reverse ([`extract`]).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Cursor, Read, Write};
use std::ops::Range;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use lite_compat::errors::AppError;
use wordcraft_doc::para::{NoteKind as WcNoteKind, OBJ};
use wordcraft_doc::props::{CharProps, VertAlign};
use wordcraft_doc::{para_block, Block, Blocks, Document, InlineObject, Paragraph, PartKind};

/// Opens a marker.
pub const OPEN: char = '\u{E000}';
/// Closes a marker.
pub const CLOSE: char = '\u{E001}';

/// Longest note or comment text kept.
pub const MAX_TEXT: usize = 8000;

/// What a marker stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mark {
    /// A footnote or endnote reference (its [`Note`] id).
    Note(u32),
    /// The start of a comment's range (its [`Comment`] id).
    Start(u32),
    /// The end of a comment's range.
    End(u32),
}

impl Mark {
    /// The marker as text.
    pub fn token(self) -> String {
        match self {
            Mark::Note(i) => format!("{OPEN}N{i}{CLOSE}"),
            Mark::Start(i) => format!("{OPEN}C{i}{CLOSE}"),
            Mark::End(i) => format!("{OPEN}c{i}{CLOSE}"),
        }
    }

    fn parse(body: &str) -> Option<Mark> {
        let mut chars = body.chars();
        let kind = chars.next()?;
        let id: u32 = chars.as_str().parse().ok()?;
        Some(match kind {
            'N' => Mark::Note(id),
            'C' => Mark::Start(id),
            'c' => Mark::End(id),
            _ => return None,
        })
    }
}

/// Every well-formed marker in `s`, in order: its byte range and meaning.
pub fn marks(s: &str) -> Vec<(Range<usize>, Mark)> {
    let mut out = Vec::new();
    if !s.contains(OPEN) {
        return out;
    }
    let mut i = 0;
    while let Some(p) = s[i..].find(OPEN) {
        let a = i + p;
        let body_at = a + OPEN.len_utf8();
        let Some(q) = s[body_at..].find([CLOSE, OPEN]) else { break };
        let end = body_at + q;
        if s[end..].starts_with(OPEN) {
            i = end;
            continue;
        }
        let b = end + CLOSE.len_utf8();
        if let Some(m) = Mark::parse(&s[body_at..end]) {
            out.push((a..b, m));
        }
        i = b;
    }
    out
}

/// `s` without markers (and without stray marker characters).
pub fn strip(s: &str) -> String {
    if !s.contains(OPEN) && !s.contains(CLOSE) {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut last = 0;
    for (r, _) in marks(s) {
        out.push_str(&s[last..r.start]);
        last = r.end;
    }
    out.push_str(&s[last..]);
    out.retain(|c| c != OPEN && c != CLOSE);
    out
}

/// A footnote or an endnote.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NoteKind {
    #[default]
    Footnote,
    Endnote,
}

impl NoteKind {
    pub fn parse(s: &str) -> Option<NoteKind> {
        match s.trim().to_ascii_lowercase().as_str() {
            "footnote" | "foot" | "fn" | "" => Some(NoteKind::Footnote),
            "endnote" | "end" | "en" => Some(NoteKind::Endnote),
            _ => None,
        }
    }
    fn odf(self) -> &'static str {
        match self {
            NoteKind::Footnote => "footnote",
            NoteKind::Endnote => "endnote",
        }
    }
}

/// A note: what a [`Mark::Note`] points to.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Note {
    pub id: u32,
    #[serde(default)]
    pub kind: NoteKind,
    #[serde(default)]
    pub text: String,
}

/// A comment or a reply (`parent` set): what [`Mark::Start`]/[`Mark::End`] point to.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Comment {
    pub id: u32,
    /// The comment this one answers; replies have no range of their own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<u32>,
    #[serde(default)]
    pub author: String,
    /// ISO 8601 (`2026-12-05T10:30:00`).
    #[serde(default)]
    pub date: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub resolved: bool,
}

/// The notes and comments of one document.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Extras {
    #[serde(default)]
    pub notes: Vec<Note>,
    #[serde(default)]
    pub comments: Vec<Comment>,
}

impl Extras {
    pub fn is_empty(&self) -> bool {
        self.notes.is_empty() && self.comments.is_empty()
    }
    pub fn note(&self, id: u32) -> Option<&Note> {
        self.notes.iter().find(|n| n.id == id)
    }
    pub fn comment(&self, id: u32) -> Option<&Comment> {
        self.comments.iter().find(|c| c.id == id)
    }
    pub fn next_note_id(&self) -> u32 {
        self.notes.iter().map(|n| n.id).max().unwrap_or(0) + 1
    }
    pub fn next_comment_id(&self) -> u32 {
        self.comments.iter().map(|c| c.id).max().unwrap_or(0) + 1
    }
    /// Replies to comment `id`, in order.
    pub fn replies(&self, id: u32) -> impl Iterator<Item = &Comment> {
        self.comments.iter().filter(move |c| c.parent == Some(id))
    }

    /// Keep what the content still points to: notes with a marker, comments
    /// with a start marker (and their replies). Texts are capped.
    pub fn prune(&mut self, present: &HashSet<Mark>) {
        self.notes.retain(|n| present.contains(&Mark::Note(n.id)));
        let roots: HashSet<u32> = self
            .comments
            .iter()
            .filter(|c| c.parent.is_none() && present.contains(&Mark::Start(c.id)))
            .map(|c| c.id)
            .collect();
        self.comments.retain(|c| match c.parent {
            None => roots.contains(&c.id),
            Some(p) => roots.contains(&p),
        });
        for n in &mut self.notes {
            cap(&mut n.text);
        }
        for c in &mut self.comments {
            cap(&mut c.text);
            cap(&mut c.author);
        }
    }

    /// Footnotes and endnotes numbered in the order `order` gives their
    /// markers (each kind counted on its own): `id → number`.
    pub fn numbers(&self, order: &[Mark]) -> HashMap<u32, (NoteKind, usize)> {
        let mut out = HashMap::new();
        let mut count = [0usize; 2];
        for m in order {
            if let Mark::Note(id) = m {
                if out.contains_key(id) {
                    continue;
                }
                if let Some(n) = self.note(*id) {
                    let k = usize::from(n.kind == NoteKind::Endnote);
                    count[k] += 1;
                    out.insert(*id, (n.kind, count[k]));
                }
            }
        }
        out
    }
}

fn cap(s: &mut String) {
    if s.len() > MAX_TEXT {
        let mut end = MAX_TEXT;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s.truncate(end);
    }
}

/// A note's number as shown: `1, 2, 3` for footnotes, `i, ii, iii` for endnotes.
pub fn note_label(kind: NoteKind, n: usize) -> String {
    match kind {
        NoteKind::Footnote => n.to_string(),
        NoteKind::Endnote => roman(n),
    }
}

fn roman(mut n: usize) -> String {
    const T: &[(usize, &str)] = &[
        (1000, "m"), (900, "cm"), (500, "d"), (400, "cd"), (100, "c"), (90, "xc"),
        (50, "l"), (40, "xl"), (10, "x"), (9, "ix"), (5, "v"), (4, "iv"), (1, "i"),
    ];
    let mut s = String::new();
    for (v, r) in T {
        while n >= *v {
            s.push_str(r);
            n -= v;
        }
    }
    s
}

/* ── Walking the document ───────────────────────────────────── */

/// Every paragraph of `blocks`, tables included, mutably.
pub fn each_para_mut(blocks: &mut Blocks, f: &mut dyn FnMut(&mut Paragraph)) {
    for b in blocks.iter_mut() {
        match Arc::make_mut(b) {
            Block::Para(p) => f(p),
            Block::Table(t) => {
                for row in &mut t.rows {
                    for cell in &mut row.cells {
                        each_para_mut(&mut cell.blocks, f);
                    }
                }
            }
        }
    }
}

/// Every paragraph of `blocks`, tables included.
pub fn each_para(blocks: &Blocks, f: &mut dyn FnMut(&Paragraph)) {
    for b in blocks {
        match b.as_ref() {
            Block::Para(p) => f(p),
            Block::Table(t) => {
                for row in &t.rows {
                    for cell in &row.cells {
                        each_para(&cell.blocks, f);
                    }
                }
            }
        }
    }
}

/// The markers of the body, in reading order.
pub fn doc_marks(doc: &Document) -> Vec<Mark> {
    let mut out = Vec::new();
    each_para(&doc.body, &mut |p| {
        if p.text.contains(OPEN) {
            out.extend(marks(&p.text).into_iter().map(|(_, m)| m));
        }
    });
    out
}

/// The text each comment covers (up to 200 characters), by comment id.
pub fn anchors(doc: &Document) -> HashMap<u32, String> {
    let mut open: Vec<u32> = Vec::new();
    let mut out: HashMap<u32, String> = HashMap::new();
    each_para(&doc.body, &mut |p| {
        let mut last = 0;
        let found = marks(&p.text);
        let push = |open: &Vec<u32>, s: &str, out: &mut HashMap<u32, String>| {
            let s: String = s.chars().filter(|c| *c != OBJ).collect();
            for id in open {
                let e = out.entry(*id).or_default();
                if e.chars().count() < 200 {
                    e.push_str(&s);
                }
            }
        };
        for (r, m) in found {
            push(&open, &p.text[last..r.start], &mut out);
            last = r.end;
            match m {
                Mark::Start(id) => {
                    out.entry(id).or_default();
                    open.push(id);
                }
                Mark::End(id) => open.retain(|o| *o != id),
                Mark::Note(_) => {}
            }
        }
        push(&open, &p.text[last..], &mut out);
        push(&open, " ", &mut out);
    });
    for v in out.values_mut() {
        let t: String = v.split_whitespace().collect::<Vec<_>>().join(" ");
        *v = t.chars().take(200).collect();
    }
    out
}

/// Drop notes and comments the body no longer points to.
pub fn prune_to(doc: &Document, extras: &mut Extras) {
    let present: HashSet<Mark> = doc_marks(doc).into_iter().collect();
    extras.prune(&present);
}

/// Replace the markers of every body paragraph: `f(mark, props)` gives what
/// takes a marker's place (nothing, text or an object).
#[allow(clippy::large_enum_variant)] // short-lived, one per marker
enum Swap {
    Drop,
    Text(String, CharProps),
    Object(InlineObject, CharProps),
}

fn swap_marks(doc: &mut Document, f: &mut dyn FnMut(Mark, &CharProps) -> Swap) {
    each_para_mut(&mut doc.body, &mut |p| {
        if !p.text.contains(OPEN) && !p.text.contains(CLOSE) {
            return;
        }
        let found = marks(&p.text);
        for (r, m) in found.into_iter().rev() {
            let props = p.props_at(r.start + 1).clone();
            if p.delete(r.start, r.end).is_err() {
                continue;
            }
            match f(m, &props) {
                Swap::Drop => {}
                Swap::Text(s, pr) => {
                    let _ = p.insert_text(r.start, &s, &pr);
                }
                Swap::Object(o, pr) => {
                    let _ = p.insert_object(r.start, o, &pr);
                }
            }
        }
        // Stray marker characters (a half-deleted marker) go.
        while let Some(at) = p.text.find([OPEN, CLOSE]) {
            let len = p.text[at..].chars().next().map(char::len_utf8).unwrap_or(1);
            if p.delete(at, at + len).is_err() {
                break;
            }
        }
    });
}

/* ── Export: markers → WordCraft objects ────────────────────── */

/// `doc` with its markers turned into real notes and comments, for `.docx`,
/// PDF and the page preview. Notes and comments the body does not point to
/// are left out.
pub fn materialize(doc: &Document, extras: &Extras) -> Document {
    let mut d = doc.clone();
    // Comments (roots and replies) first, so the ranges can point at them.
    let mut comment_ids: HashMap<u32, u32> = HashMap::new();
    // Numbers that follow from the extras' own: the same note is the same part in two
    // states of a document, which is how a save finds what changed.
    let from = d.parts.keys().chain(d.comments.keys()).next_back().copied().unwrap_or(0).max(100_000) / 100_000 * 100_000;
    let present: HashSet<Mark> = doc_marks(&d).into_iter().collect();
    for c in &extras.comments {
        let root = c.parent.unwrap_or(c.id);
        if !present.contains(&Mark::Start(root)) {
            continue;
        }
        let blocks: Blocks = text_paragraphs(&c.text, &CharProps::default()).into_iter().map(para_block).collect();
        let (id, part) = (from + c.id, from + 2 * c.id);
        d.parts.insert(part, wordcraft_doc::Part { kind: PartKind::Comment, blocks, ..Default::default() });
        comment_ids.insert(c.id, id);
        d.comments.insert(
            id,
            wordcraft_doc::Comment {
                author: c.author.clone(),
                initials: initials(&c.author),
                date: c.date.clone(),
                parent: c.parent.and_then(|p| comment_ids.get(&p).copied()),
                resolved: c.resolved,
                part,
                durable_id: None,
                date_utc: None,
            },
        );
    }
    let mut note_parts: HashMap<u32, (WcNoteKind, u32)> = HashMap::new();
    let mut notes_to_add: Vec<(u32, Note)> = Vec::new();
    // Note parts are added after the walk (the walk borrows the body).
    for n in &extras.notes {
        if present.contains(&Mark::Note(n.id)) {
            let planned = from + 2 * n.id + 1;
            let kind = if n.kind == NoteKind::Endnote { WcNoteKind::Endnote } else { WcNoteKind::Footnote };
            note_parts.insert(n.id, (kind, planned));
            notes_to_add.push((planned, n.clone()));
        }
    }
    let mut seen_end: HashSet<u32> = HashSet::new();
    swap_marks(&mut d, &mut |m, props| match m {
        Mark::Note(id) => match note_parts.get(&id) {
            Some(&(kind, part)) => {
                let mut pr = props.clone();
                pr.vert_align = Some(VertAlign::Superscript);
                Swap::Object(InlineObject::NoteRef { kind, id: part, custom: String::new() }, pr)
            }
            None => Swap::Drop,
        },
        Mark::Start(id) => match comment_ids.get(&id) {
            Some(&cid) => Swap::Object(InlineObject::CommentStart { id: cid }, props.clone()),
            None => Swap::Drop,
        },
        Mark::End(id) => match comment_ids.get(&id) {
            Some(&cid) if seen_end.insert(cid) => Swap::Object(InlineObject::CommentEnd { id: cid }, props.clone()),
            _ => Swap::Drop,
        },
    });
    for (part_id, n) in notes_to_add {
        let kind = if n.kind == NoteKind::Endnote { WcNoteKind::Endnote } else { WcNoteKind::Footnote };
        let small = CharProps { size: Some(9.0), ..Default::default() };
        let mut paras = text_paragraphs(&format!(" {}", n.text.trim()), &small);
        if let Some(first) = paras.first_mut() {
            let mark = CharProps { size: Some(9.0), vert_align: Some(VertAlign::Superscript), ..Default::default() };
            let _ = first.insert_object(0, InlineObject::NoteRef { kind, id: part_id, custom: String::new() }, &mark);
        }
        for p in &mut paras {
            p.props.space_after = Some(0.0);
        }
        let pk = if kind == WcNoteKind::Endnote { PartKind::Endnote } else { PartKind::Footnote };
        d.parts.insert(part_id, wordcraft_doc::Part { kind: pk, blocks: paras.into_iter().map(para_block).collect(), ..Default::default() });
    }
    // A comment whose end marker went missing ends where it starts.
    let starts: Vec<u32> = comment_ids.values().copied().filter(|c| !seen_end.contains(c)).collect();
    if !starts.is_empty() {
        let replies: HashSet<u32> = d.comments.iter().filter(|(_, c)| c.parent.is_some()).map(|(id, _)| *id).collect();
        let open: HashSet<u32> = starts.into_iter().filter(|c| !replies.contains(c)).collect();
        each_para_mut(&mut d.body, &mut |p| {
            let at: Vec<(usize, u32)> = p
                .objects_with_offsets()
                .filter_map(|(off, o)| match o {
                    InlineObject::CommentStart { id } if open.contains(id) => Some((off, *id)),
                    _ => None,
                })
                .collect();
            for (off, id) in at.into_iter().rev() {
                let props = p.props_at(off + OBJ.len_utf8()).clone();
                let _ = p.insert_object(off + OBJ.len_utf8(), InlineObject::CommentEnd { id }, &props);
            }
        });
    }
    d
}

fn initials(name: &str) -> String {
    name.split_whitespace().filter_map(|w| w.chars().next()).take(3).collect::<String>().to_uppercase()
}

/// Paragraphs for a plain text, one per line.
fn text_paragraphs(text: &str, props: &CharProps) -> Vec<Paragraph> {
    let lines: Vec<&str> = text.split('\n').collect();
    lines.iter().map(|l| Paragraph::with_text(l.trim_end_matches('\r'), props.clone())).collect()
}

/* ── Import: WordCraft objects → markers ────────────────────── */

/// The plain text of a story, its own note mark left out.
fn story_text(blocks: &Blocks) -> String {
    let mut lines = Vec::new();
    each_para(blocks, &mut |p| {
        let mut s = String::new();
        let mut k = 0;
        for c in p.text.chars() {
            if c == OBJ {
                if let Some(o) = p.objects.get(k) {
                    if !matches!(o, InlineObject::NoteRef { .. } | InlineObject::CommentStart { .. } | InlineObject::CommentEnd { .. }) {
                        s.push_str(o.plain_text());
                    }
                }
                k += 1;
            } else {
                s.push(c);
            }
        }
        lines.push(s);
    });
    lines.join("\n").trim().to_string()
}

/// Turn a read document's notes and comments (a `.docx`) into markers and
/// [`Extras`]; the note and comment parts are dropped from the document.
pub fn extract(mut doc: Document) -> (Document, Extras) {
    let mut extras = Extras::default();
    let has_objects = {
        let mut any = false;
        each_para(&doc.body, &mut |p| {
            any |= p.objects.iter().any(|o| matches!(o, InlineObject::NoteRef { .. } | InlineObject::CommentStart { .. } | InlineObject::CommentEnd { .. }));
        });
        any
    };
    if !has_objects {
        return (doc, extras);
    }
    // Comments: ids in file order.
    let mut cmap: BTreeMap<u32, u32> = BTreeMap::new();
    for (i, (wid, _)) in doc.comments.iter().enumerate() {
        cmap.insert(*wid, i as u32 + 1);
    }
    for (wid, c) in &doc.comments {
        let text = doc.parts.get(&c.part).map(|p| story_text(&p.blocks)).unwrap_or_default();
        extras.comments.push(Comment {
            id: cmap[wid],
            parent: c.parent.and_then(|p| cmap.get(&p).copied()),
            author: c.author.clone(),
            date: c.date.clone(),
            text,
            resolved: c.resolved,
        });
    }
    let parts = doc.parts.clone();
    let mut note_ids: HashMap<u32, u32> = HashMap::new();
    let mut next_note = 1u32;
    each_para_mut(&mut doc.body, &mut |p| {
        let found: Vec<(usize, InlineObject)> = p
            .objects_with_offsets()
            .filter(|(_, o)| matches!(o, InlineObject::NoteRef { .. } | InlineObject::CommentStart { .. } | InlineObject::CommentEnd { .. }))
            .map(|(off, o)| (off, o.clone()))
            .collect();
        // Note ids in reading order, before replacing from the end.
        for (_, o) in &found {
            if let InlineObject::NoteRef { kind, id, .. } = o {
                note_ids.entry(*id).or_insert_with(|| {
                    let n = next_note;
                    next_note += 1;
                    extras.notes.push(Note {
                        id: n,
                        kind: if *kind == WcNoteKind::Endnote { NoteKind::Endnote } else { NoteKind::Footnote },
                        text: parts.get(id).map(|p| story_text(&p.blocks)).unwrap_or_default(),
                    });
                    n
                });
            }
        }
        for (off, o) in found.into_iter().rev() {
            let props = p.props_at(off + OBJ.len_utf8()).clone();
            let mut props = props;
            props.vert_align = None;
            let token = match o {
                InlineObject::NoteRef { id, .. } => note_ids.get(&id).map(|n| Mark::Note(*n).token()),
                InlineObject::CommentStart { id } => cmap.get(&id).map(|c| Mark::Start(*c).token()),
                InlineObject::CommentEnd { id } => cmap.get(&id).map(|c| Mark::End(*c).token()),
                _ => None,
            };
            if p.delete(off, off + OBJ.len_utf8()).is_ok() {
                if let Some(t) = token {
                    let _ = p.insert_text(off, &t, &props);
                }
            }
        }
    });
    // Notes extracted out of the doc, sorted in id order for stable output.
    extras.notes.sort_by_key(|n| n.id);
    doc.parts.retain(|_, p| !matches!(p.kind, PartKind::Footnote | PartKind::Endnote | PartKind::Comment));
    doc.comments.clear();
    prune_to(&doc, &mut extras);
    (doc, extras)
}

/* ── Text exports (Markdown, HTML, plain text, RTF) ─────────── */

/// Markdown with its markers resolved: note references as `[^n]` with the
/// definitions at the end, comment markers removed. What the agent reads and
/// what `.md` export writes.
pub fn markdown_with_notes(md: &str, extras: &Extras) -> String {
    let found = marks(md);
    if found.is_empty() {
        return strip(md);
    }
    let order: Vec<Mark> = found.iter().map(|(_, m)| *m).collect();
    let nums = extras.numbers(&order);
    let mut out = String::with_capacity(md.len() + 64);
    let mut last = 0;
    for (r, m) in &found {
        out.push_str(&md[last..r.start]);
        last = r.end;
        if let Mark::Note(id) = m {
            if let Some((kind, n)) = nums.get(id) {
                out.push_str(&format!("[^{}]", md_label(*kind, *n)));
            }
        }
    }
    out.push_str(&md[last..]);
    let mut out = strip(&out);
    let mut defs: Vec<(NoteKind, usize, &Note)> =
        nums.iter().filter_map(|(id, (k, n))| extras.note(*id).map(|note| (*k, *n, note))).collect();
    defs.sort_by_key(|(k, n, _)| (*k == NoteKind::Endnote, *n));
    if !defs.is_empty() {
        out = out.trim_end().to_string();
        out.push_str("\n\n");
        for (k, n, note) in defs {
            out.push_str(&format!("[^{}]: {}\n", md_label(k, n), note.text.trim().replace('\n', " ")));
        }
    }
    out.trim_end().to_string()
}

/// Footnotes are `[^1]`, endnotes `[^e1]` in Markdown (so the two stay apart).
fn md_label(kind: NoteKind, n: usize) -> String {
    match kind {
        NoteKind::Footnote => n.to_string(),
        NoteKind::Endnote => format!("e{n}"),
    }
}

/// The agent's Markdown with `[^label]` references and `[^label]: text`
/// definitions turned into note markers. Labels starting with `e`
/// (`[^e1]`) are endnotes. Returns the Markdown to import and the notes;
/// a reference without a definition stays as written.
pub fn markdown_notes_in(md: &str, first_id: u32) -> (String, Vec<Note>) {
    if !md.contains("[^") {
        return (md.to_string(), Vec::new());
    }
    let mut defs: HashMap<String, String> = HashMap::new();
    let mut body_lines: Vec<&str> = Vec::new();
    for line in md.lines() {
        let t = line.trim_start();
        if let Some(rest) = t.strip_prefix("[^") {
            if let Some(close) = rest.find("]:") {
                let label = rest[..close].trim().to_string();
                if !label.is_empty() && !label.contains(char::is_whitespace) {
                    defs.insert(label, rest[close + 2..].trim().to_string());
                    continue;
                }
            }
        }
        body_lines.push(line);
    }
    let body = body_lines.join("\n");
    let mut notes = Vec::new();
    let mut ids: HashMap<String, u32> = HashMap::new();
    let mut out = String::with_capacity(body.len());
    let mut rest = body.as_str();
    while let Some(p) = rest.find("[^") {
        out.push_str(&rest[..p]);
        let after = &rest[p + 2..];
        match after.find(']') {
            Some(close) if defs.contains_key(after[..close].trim()) => {
                let label = after[..close].trim().to_string();
                let id = *ids.entry(label.clone()).or_insert_with(|| {
                    let id = first_id + notes.len() as u32;
                    let kind = if label.starts_with('e') && label.len() > 1 { NoteKind::Endnote } else { NoteKind::Footnote };
                    notes.push(Note { id, kind, text: defs[&label].clone() });
                    id
                });
                out.push_str(&Mark::Note(id).token());
                rest = &after[close + 1..];
            }
            _ => {
                out.push_str("[^");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    (out, notes)
}

/// Exported HTML with its markers resolved: numbered note references and
/// the notes listed at the end; comment markers removed.
pub fn html_with_notes(html: &str, extras: &Extras) -> String {
    let found = marks(html);
    if found.is_empty() {
        return strip(html);
    }
    let order: Vec<Mark> = found.iter().map(|(_, m)| *m).collect();
    let nums = extras.numbers(&order);
    let mut out = String::with_capacity(html.len() + 256);
    let mut last = 0;
    for (r, m) in &found {
        out.push_str(&html[last..r.start]);
        last = r.end;
        if let Mark::Note(id) = m {
            if let Some((kind, n)) = nums.get(id) {
                let l = note_label(*kind, *n);
                let a = format!("{}{}", if *kind == NoteKind::Endnote { "en" } else { "fn" }, n);
                out.push_str(&format!("<sup id=\"ref-{a}\"><a href=\"#{a}\">{l}</a></sup>"));
            }
        }
    }
    out.push_str(&html[last..]);
    let mut list: Vec<(NoteKind, usize, &Note)> =
        nums.iter().filter_map(|(id, (k, n))| extras.note(*id).map(|note| (*k, *n, note))).collect();
    list.sort_by_key(|(k, n, _)| (*k == NoteKind::Endnote, *n));
    let mut notes = String::new();
    if !list.is_empty() {
        notes.push_str("<hr><section class=\"notes\">");
        for (k, n, note) in list {
            let a = format!("{}{}", if k == NoteKind::Endnote { "en" } else { "fn" }, n);
            notes.push_str(&format!(
                "<p id=\"{a}\"><sup>{}</sup> {} <a href=\"#ref-{a}\">\u{21a9}</a></p>",
                note_label(k, n),
                wordcraft_formats::html::esc(note.text.trim())
            ));
        }
        notes.push_str("</section>");
    }
    let out = strip(&out);
    match out.rfind("</body>") {
        Some(at) => format!("{}{}{}", &out[..at], notes, &out[at..]),
        None => out + &notes,
    }
}

/// `doc` with note references as `[n]` text and the notes as paragraphs at
/// the end; comment markers removed. For plain text and RTF.
pub fn inline_notes(doc: &Document, extras: &Extras) -> Document {
    let mut d = doc.clone();
    let order = doc_marks(&d);
    let nums = extras.numbers(&order);
    swap_marks(&mut d, &mut |m, props| match m {
        Mark::Note(id) => match nums.get(&id) {
            Some((k, n)) => Swap::Text(format!("[{}]", note_label(*k, *n)), props.clone()),
            None => Swap::Drop,
        },
        _ => Swap::Drop,
    });
    let mut list: Vec<(NoteKind, usize, &Note)> =
        nums.iter().filter_map(|(id, (k, n))| extras.note(*id).map(|note| (*k, *n, note))).collect();
    list.sort_by_key(|(k, n, _)| (*k == NoteKind::Endnote, *n));
    if !list.is_empty() {
        d.body.push(para_block(Paragraph::new()));
        for (k, n, note) in list {
            d.body.push(para_block(Paragraph::with_text(
                &format!("[{}] {}", note_label(k, n), note.text.trim().replace('\n', " ")),
                CharProps::default(),
            )));
        }
    }
    d
}

/* ── ODT: content.xml in and out ────────────────────────────── */

const NS_DC: &str = "http://purl.org/dc/elements/1.1/";
const NS_LOEXT: &str = "urn:org:documentfoundation:names:experimental:office:xmlns:loext:1.0";

fn xml_esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            c if c == OPEN || c == CLOSE => {}
            c if (c as u32) < 0x20 && c != '\t' && c != '\n' => {}
            c => o.push(c),
        }
    }
    o
}

fn unescape(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut o = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(p) = rest.find('&') {
        o.push_str(&rest[..p]);
        let after = &rest[p..];
        let Some(semi) = after.find(';').filter(|&i| i <= 10) else {
            o.push('&');
            rest = &after[1..];
            continue;
        };
        let ent = &after[1..semi];
        let ch = match ent {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            e if e.starts_with("#x") || e.starts_with("#X") => u32::from_str_radix(&e[2..], 16).ok().and_then(char::from_u32),
            e if e.starts_with('#') => e[1..].parse().ok().and_then(char::from_u32),
            _ => None,
        };
        match ch {
            Some(c) => {
                o.push(c);
                rest = &after[semi + 1..];
            }
            None => {
                o.push('&');
                rest = &after[1..];
            }
        }
    }
    o.push_str(rest);
    o
}

/// Does `s` start with the tag `<name` (and not a longer name)?
fn starts_tag(s: &str, name: &str) -> bool {
    let b = s.as_bytes();
    s.len() > name.len() + 1
        && b[0] == b'<'
        && s[1..].starts_with(name)
        && matches!(b[name.len() + 1], b' ' | b'>' | b'/' | b'\n' | b'\t' | b'\r')
}

/// The value of attribute `name` in a start tag.
fn attr(tag: &str, name: &str) -> Option<String> {
    let mut from = 0;
    while let Some(p) = tag[from..].find(name) {
        let at = from + p;
        let before_ok = at > 0 && tag.as_bytes()[at - 1].is_ascii_whitespace();
        let rest = tag[at + name.len()..].trim_start();
        if before_ok {
            if let Some(rest) = rest.strip_prefix('=') {
                let rest = rest.trim_start();
                let q = rest.chars().next()?;
                if q == '"' || q == '\'' {
                    let end = rest[1..].find(q)?;
                    return Some(unescape(&rest[1..1 + end]));
                }
            }
        }
        from = at + name.len();
    }
    None
}

/// The text of an ODF fragment: paragraphs on their own lines, spaces, tabs
/// and line breaks kept, every other element dropped.
fn odf_text(s: &str) -> String {
    let mut o = String::new();
    let mut rest = s;
    while let Some(p) = rest.find('<') {
        o.push_str(&unescape(&rest[..p]));
        let Some(end) = rest[p..].find('>') else { break };
        let tag = &rest[p..p + end + 1];
        if starts_tag(tag, "text:s") {
            let n: usize = attr(tag, "text:c").and_then(|c| c.parse().ok()).unwrap_or(1).min(100);
            o.push_str(&" ".repeat(n));
        } else if starts_tag(tag, "text:tab") {
            o.push('\t');
        } else if starts_tag(tag, "text:line-break") || tag.starts_with("</text:p") || tag.starts_with("</text:h") {
            o.push('\n');
        }
        rest = &rest[p + end + 1..];
    }
    o.push_str(&unescape(rest));
    strip(o.trim())
}

/// The part of `s` between `<name …>` and `</name>` (first occurrence).
fn inner<'a>(s: &'a str, name: &str) -> Option<&'a str> {
    let open = format!("<{name}");
    let mut from = 0;
    loop {
        let p = s[from..].find(&open)? + from;
        if starts_tag(&s[p..], name) {
            let gt = s[p..].find('>')? + p;
            if s.as_bytes()[gt - 1] == b'/' {
                return Some("");
            }
            let close = format!("</{name}>");
            let end = s[gt..].find(&close)? + gt;
            return Some(&s[gt + 1..end]);
        }
        from = p + open.len();
    }
}

/// Take the notes and annotations out of an ODT `content.xml`: each becomes
/// a marker in the text, its content an entry of the returned [`Extras`].
pub fn content_in(xml: &str) -> (String, Extras) {
    let mut extras = Extras::default();
    if !xml.contains("<text:note") && !xml.contains("<office:annotation") {
        return (xml.to_string(), extras);
    }
    // Annotation names that have an end: the others are point comments.
    let mut ends: HashSet<String> = HashSet::new();
    {
        let mut from = 0;
        while let Some(p) = xml[from..].find("<office:annotation-end") {
            let at = from + p;
            let gt = xml[at..].find('>').map(|g| at + g + 1).unwrap_or(xml.len());
            if let Some(n) = attr(&xml[at..gt], "office:name") {
                ends.insert(n);
            }
            from = gt;
        }
    }
    let mut names: HashMap<String, u32> = HashMap::new();
    let mut out = String::with_capacity(xml.len());
    let mut i = 0;
    while let Some(p) = xml[i..].find('<') {
        let a = i + p;
        out.push_str(&xml[i..a]);
        let s = &xml[a..];
        if starts_tag(s, "text:note") {
            let close = "</text:note>";
            let end = s.find(close).map(|e| e + close.len()).unwrap_or(s.len());
            let el = &s[..end];
            let head = &el[..el.find('>').unwrap_or(el.len())];
            let kind = if attr(head, "text:note-class").as_deref() == Some("endnote") { NoteKind::Endnote } else { NoteKind::Footnote };
            let text = inner(el, "text:note-body").map(odf_text).unwrap_or_default();
            let id = extras.next_note_id();
            extras.notes.push(Note { id, kind, text });
            out.push_str(&Mark::Note(id).token());
            i = a + end;
            continue;
        }
        if starts_tag(s, "office:annotation-end") {
            let end = s.find('>').map(|e| e + 1).unwrap_or(s.len());
            if let Some(id) = attr(&s[..end], "office:name").and_then(|n| names.get(&n).copied()) {
                out.push_str(&Mark::End(id).token());
            }
            i = a + end;
            continue;
        }
        if starts_tag(s, "office:annotation") {
            let gt = s.find('>').unwrap_or(s.len().saturating_sub(1));
            let head = &s[..gt + 1];
            let (el, end) = if head.ends_with("/>") {
                (head, gt + 1)
            } else {
                let close = "</office:annotation>";
                let e = s.find(close).map(|e| e + close.len()).unwrap_or(s.len());
                (&s[..e], e)
            };
            let name = attr(head, "office:name");
            let parent = attr(head, "loext:parent-name").and_then(|n| names.get(&n).copied());
            let author = inner(el, "dc:creator").map(odf_text).unwrap_or_default();
            let date = inner(el, "dc:date").map(odf_text).unwrap_or_default();
            // The comment's text: its paragraphs, without the metadata.
            let mut body = el[head.len().min(el.len())..].to_string();
            for meta in ["dc:creator", "dc:date", "meta:date-string"] {
                while let (Some(s0), Some(e0)) = (body.find(&format!("<{meta}")), body.find(&format!("</{meta}>"))) {
                    if e0 < s0 {
                        break;
                    }
                    body.replace_range(s0..e0 + meta.len() + 3, "");
                }
            }
            let text = odf_text(body.trim_end_matches("</office:annotation>"));
            let resolved = attr(head, "loext:resolved").as_deref() == Some("true");
            let id = extras.next_comment_id();
            extras.comments.push(Comment { id, parent, author, date, text, resolved });
            if parent.is_none() {
                match name {
                    Some(n) if ends.contains(&n) => {
                        names.insert(n, id);
                        out.push_str(&Mark::Start(id).token());
                    }
                    other => {
                        if let Some(n) = other {
                            names.insert(n, id);
                        }
                        out.push_str(&Mark::Start(id).token());
                        out.push_str(&Mark::End(id).token());
                    }
                }
            } else if let Some(n) = name {
                names.insert(n, id);
            }
            i = a + end;
            continue;
        }
        out.push('<');
        i = a + 1;
    }
    out.push_str(&xml[i..]);
    (out, extras)
}

fn annotation_xml(c: &Comment, parent: Option<u32>) -> String {
    let mut s = format!("<office:annotation office:name=\"__Annotation__{}\"", c.id);
    if let Some(p) = parent {
        s.push_str(&format!(" loext:parent-name=\"__Annotation__{p}\""));
    }
    if c.resolved {
        s.push_str(" loext:resolved=\"true\"");
    }
    s.push('>');
    if !c.author.is_empty() {
        s.push_str(&format!("<dc:creator>{}</dc:creator>", xml_esc(&c.author)));
    }
    if !c.date.is_empty() {
        s.push_str(&format!("<dc:date>{}</dc:date>", xml_esc(&c.date)));
    }
    for line in c.text.split('\n') {
        s.push_str(&format!("<text:p>{}</text:p>", xml_esc(line)));
    }
    s.push_str("</office:annotation>");
    s
}

/// Put the notes and annotations into an ODT `content.xml` written with
/// markers: each marker becomes its `text:note` / `office:annotation` /
/// `office:annotation-end`.
pub fn content_out(xml: &str, extras: &Extras) -> String {
    let found = marks(xml);
    if found.is_empty() && !xml.contains([OPEN, CLOSE]) {
        return xml.to_string();
    }
    let order: Vec<Mark> = found.iter().map(|(_, m)| *m).collect();
    let nums = extras.numbers(&order);
    let started: HashSet<u32> = order.iter().filter_map(|m| if let Mark::Start(i) = m { Some(*i) } else { None }).collect();
    let mut out = String::with_capacity(xml.len() + 1024);
    let mut last = 0;
    let mut done_notes: HashSet<u32> = HashSet::new();
    let mut open: HashSet<u32> = HashSet::new();
    for (r, m) in &found {
        out.push_str(&xml[last..r.start]);
        last = r.end;
        match *m {
            Mark::Note(id) => {
                if let (Some(note), Some((kind, n))) = (extras.note(id), nums.get(&id)) {
                    if !done_notes.insert(id) {
                        continue;
                    }
                    let prefix = if *kind == NoteKind::Endnote { "edn" } else { "ftn" };
                    out.push_str(&format!(
                        "<text:note text:id=\"{prefix}{id}\" text:note-class=\"{}\"><text:note-citation>{}</text:note-citation><text:note-body>",
                        kind.odf(),
                        note_label(*kind, *n)
                    ));
                    for line in note.text.split('\n') {
                        out.push_str(&format!("<text:p>{}</text:p>", xml_esc(line)));
                    }
                    out.push_str("</text:note-body></text:note>");
                }
            }
            Mark::Start(id) => {
                if let Some(c) = extras.comment(id).filter(|c| c.parent.is_none()) {
                    if open.insert(id) {
                        out.push_str(&annotation_xml(c, None));
                        for reply in extras.replies(id) {
                            out.push_str(&annotation_xml(reply, Some(id)));
                        }
                    }
                }
            }
            Mark::End(id) => {
                if started.contains(&id) && open.remove(&id) {
                    out.push_str(&format!("<office:annotation-end office:name=\"__Annotation__{id}\"/>"));
                }
            }
        }
    }
    out.push_str(&xml[last..]);
    out.retain(|c| c != OPEN && c != CLOSE);
    ensure_namespaces(out)
}

/// The root element declares the `dc:` and `loext:` prefixes the
/// annotations use.
fn ensure_namespaces(mut xml: String) -> String {
    let Some(root) = xml.find("<office:document-content") else { return xml };
    let Some(gt) = xml[root..].find('>').map(|g| root + g) else { return xml };
    let head = xml[root..gt].to_string();
    let mut add = String::new();
    if !head.contains("xmlns:dc=") {
        add.push_str(&format!(" xmlns:dc=\"{NS_DC}\""));
    }
    if !head.contains("xmlns:loext=") {
        add.push_str(&format!(" xmlns:loext=\"{NS_LOEXT}\""));
    }
    if !add.is_empty() {
        let at = if xml[..gt].ends_with('/') { gt - 1 } else { gt };
        xml.insert_str(at, &add);
    }
    xml
}

/// The `.odt` package with its `content.xml` replaced by `f(content)`; every
/// other entry copied as it is. `None` when `f` changes nothing.
fn rewrite_content(odt: &[u8], f: impl FnOnce(&str) -> Option<String>) -> Result<Option<Vec<u8>>, AppError> {
    let bad = |e: &dyn std::fmt::Display| AppError::Internal(format!("Not a valid .odt file: {e}"));
    let mut zin = zip::ZipArchive::new(Cursor::new(odt)).map_err(|e| bad(&e))?;
    let content = {
        let mut file = zin.by_name("content.xml").map_err(|e| bad(&e))?;
        let mut s = String::new();
        file.read_to_string(&mut s).map_err(|e| bad(&e))?;
        s
    };
    let Some(new_content) = f(&content) else { return Ok(None) };
    let mut zout = zip::ZipWriter::new(Cursor::new(Vec::with_capacity(odt.len() + 1024)));
    for i in 0..zin.len() {
        let file = zin.by_index_raw(i).map_err(|e| bad(&e))?;
        if file.name() == "content.xml" {
            drop(file);
            let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
            zout.start_file("content.xml", opts).map_err(|e| bad(&e))?;
            zout.write_all(new_content.as_bytes()).map_err(|e| bad(&e))?;
        } else {
            zout.raw_copy_file(file).map_err(|e| bad(&e))?;
        }
    }
    let cursor = zout.finish().map_err(|e| bad(&e))?;
    Ok(Some(cursor.into_inner()))
}

/// Read stored `.odt` bytes: the document (markers in its text) and its notes
/// and comments.
pub fn odt_read(odt: &[u8]) -> Result<(Document, Extras), AppError> {
    let mut extras = Extras::default();
    let rewritten = rewrite_content(odt, |xml| {
        if !xml.contains("<text:note") && !xml.contains("<office:annotation") {
            return None;
        }
        let (x, e) = content_in(xml);
        extras = e;
        Some(x)
    })?;
    let bytes = rewritten.as_deref().unwrap_or(odt);
    let mut doc = wordcraft_formats::odt::import(bytes).map_err(|e| AppError::Internal(format!("Not a valid .odt file: {e}")))?;
    doc.ensure_nonempty();
    prune_to(&doc, &mut extras);
    Ok((doc, extras))
}

/// Write a document with markers and its notes and comments as `.odt` bytes.
pub fn odt_write(doc: &Document, extras: &Extras) -> Result<Vec<u8>, AppError> {
    let bytes = wordcraft_formats::odt::export(doc).map_err(|e| AppError::Internal(format!("ODT write failed: {e}")))?;
    let has_marks = {
        let mut any = false;
        each_para(&doc.body, &mut |p| any |= p.text.contains(OPEN));
        any
    };
    if !has_marks {
        return Ok(bytes);
    }
    Ok(rewrite_content(&bytes, |xml| Some(content_out(xml, extras)))?.unwrap_or(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markers_parse_and_strip() {
        let s = format!("a{}b{}c{}d", Mark::Note(3).token(), Mark::Start(12).token(), Mark::End(12).token());
        let m: Vec<Mark> = marks(&s).into_iter().map(|(_, m)| m).collect();
        assert_eq!(m, vec![Mark::Note(3), Mark::Start(12), Mark::End(12)]);
        assert_eq!(strip(&s), "abcd");
        // Broken markers: ignored when parsing, removed when stripping.
        let broken = format!("x{OPEN}N{OPEN}C2{CLOSE}y{CLOSE}z{OPEN}Q1{CLOSE}");
        assert_eq!(marks(&broken).into_iter().map(|(_, m)| m).collect::<Vec<_>>(), vec![Mark::Start(2)]);
        assert_eq!(strip(&broken), "xNyzQ1");
    }

    #[test]
    fn roman_numbers() {
        assert_eq!(note_label(NoteKind::Endnote, 4), "iv");
        assert_eq!(note_label(NoteKind::Endnote, 14), "xiv");
        assert_eq!(note_label(NoteKind::Footnote, 14), "14");
    }

    #[test]
    fn markdown_notes_round_trip() {
        let (md, notes) = markdown_notes_in("Water boils[^1] at sea level[^e1].\n\n[^1]: At 100 °C.\n[^e1]: Roughly.\n", 1);
        assert_eq!(notes.len(), 2);
        assert_eq!(notes[1].kind, NoteKind::Endnote);
        assert!(md.contains(&Mark::Note(1).token()) && !md.contains("[^1]:"));
        let extras = Extras { notes, comments: vec![] };
        let back = markdown_with_notes(&md, &extras);
        assert!(back.contains("Water boils[^1] at sea level[^e1]."), "{back}");
        assert!(back.contains("[^1]: At 100 °C.") && back.contains("[^e1]: Roughly."), "{back}");
        // A reference without a definition stays text.
        assert_eq!(markdown_notes_in("x[^9] y", 1).0, "x[^9] y");
    }

    #[test]
    fn content_xml_round_trip() {
        let extras = Extras {
            notes: vec![Note { id: 1, kind: NoteKind::Footnote, text: "A & B".into() }, Note { id: 2, kind: NoteKind::Endnote, text: "End".into() }],
            comments: vec![
                Comment { id: 1, author: "Ann".into(), date: "2026-12-05T10:00:00".into(), text: "Check <this>".into(), ..Default::default() },
                Comment { id: 2, parent: Some(1), author: "Bob".into(), text: "Done".into(), resolved: false, ..Default::default() },
            ],
        };
        let xml = format!(
            "<?xml version=\"1.0\"?><office:document-content xmlns:office=\"o\" xmlns:text=\"t\"><office:body><office:text><text:p>One{}two{} {}three{}</text:p></office:text></office:body></office:document-content>",
            Mark::Note(1).token(),
            Mark::Note(2).token(),
            Mark::Start(1).token(),
            Mark::End(1).token()
        );
        let out = content_out(&xml, &extras);
        assert!(out.contains("text:note-class=\"footnote\"><text:note-citation>1</text:note-citation>"), "{out}");
        assert!(out.contains("<text:note-citation>i</text:note-citation>"), "{out}");
        assert!(out.contains("<dc:creator>Ann</dc:creator>") && out.contains("Check &lt;this&gt;"), "{out}");
        assert!(out.contains("loext:parent-name=\"__Annotation__1\""), "{out}");
        assert!(out.contains("<office:annotation-end office:name=\"__Annotation__1\"/>"), "{out}");
        assert!(out.contains("xmlns:dc=") && out.contains("xmlns:loext="), "{out}");
        assert!(!out.contains(OPEN));
        let (back, got) = content_in(&out);
        assert!(strip(&back).contains("<text:p>Onetwo three</text:p>"), "{back}");
        assert_eq!(got.notes, extras.notes);
        assert_eq!(got.comments.len(), 2);
        assert_eq!(got.comments[0].text, "Check <this>");
        assert_eq!(got.comments[1].parent, Some(1));
        assert_eq!(marks(&back).into_iter().map(|(_, m)| m).collect::<Vec<_>>(), vec![Mark::Note(1), Mark::Note(2), Mark::Start(1), Mark::End(1)]);
    }

    #[test]
    fn libreoffice_annotations_without_an_end_are_point_comments() {
        let xml = "<office:document-content><text:p>Hi<office:annotation><dc:creator>Eve</dc:creator><dc:date>2024-01-01T00:00:00</dc:date><text:p>Note <text:s text:c=\"2\"/>here</text:p></office:annotation> there</text:p></office:document-content>";
        let (out, extras) = content_in(xml);
        assert_eq!(extras.comments.len(), 1);
        assert_eq!(extras.comments[0].author, "Eve");
        assert_eq!(extras.comments[0].text, "Note   here");
        assert!(out.contains(&format!("Hi{}{} there", Mark::Start(1).token(), Mark::End(1).token())), "{out}");
    }
}
