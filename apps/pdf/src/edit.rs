//! The changes a document takes, from the window or the assistant: each one is
//! bytes in, bytes out through the core (PdfCraft's annotations, marks and page
//! organisation; the plugin's own find and replace). The routes LiteAura's
//! window called become these, run on a worker thread.

use std::sync::Arc;

use lite_compat::errors::AppError;
use lite_pdf_core::{craft, ops, stream_edit};

#[derive(Clone, Debug)]
pub enum Op {
    Rotate { pages: Option<Vec<usize>>, degrees: i32 },
    /// The document becomes exactly these pages, in this order.
    Reorder(Vec<usize>),
    /// One page moved to a new place.
    Move { from: usize, to: usize },
    DeletePages(Vec<usize>),
    Duplicate(usize),
    InsertBlank { after: Option<usize>, count: usize },
    Merge(Arc<Vec<u8>>),
    /// A comment: `rects` are `[x, y, width, height]` in PDF points.
    Annotate { page: usize, kind: String, rects: Vec<[f32; 4]>, text: String, color: Option<[f32; 3]>, font_size: f32 },
    Ink { page: usize, strokes: Vec<Vec<[f64; 2]>>, color: Option<[f32; 3]> },
    Watermark { pages: Option<Vec<usize>>, text: String },
    HeaderFooter(Box<[String; 6]>),
    RemoveMarks(String),
    DeleteComment { page: usize, index: usize },
    CommentText { page: usize, index: usize, text: String },
    Reply { page: usize, index: usize, text: String },
    Replace { page: Option<usize>, old: String, new: String },
}

/// What an edit gave: the new bytes and, for Replace, how many spots changed.
pub struct Applied {
    pub bytes: Vec<u8>,
    pub replaced: usize,
}

impl Op {
    /// Runs the edit on `bytes`. `author` signs new comments.
    pub fn apply(&self, bytes: &[u8], author: &str) -> Result<Applied, AppError> {
        let done = |bytes| Ok(Applied { bytes, replaced: 0 });
        match self {
            Op::Rotate { pages, degrees } => {
                if degrees % 90 != 0 {
                    return Err(AppError::BadRequest("degrees must be a multiple of 90".into()));
                }
                done(ops::rotate(bytes, pages.as_deref().filter(|p| !p.is_empty()), *degrees)?)
            }
            Op::Reorder(order) => {
                if order.is_empty() {
                    return Err(AppError::BadRequest("order must list at least one page".into()));
                }
                done(ops::select_pages(bytes, order)?)
            }
            Op::Move { from, to } => {
                let n = ops::page_count(bytes)?;
                if *from >= n || *to >= n {
                    return Err(AppError::NotFound("page out of range".into()));
                }
                let mut order: Vec<usize> = (0..n).collect();
                let p = order.remove(*from);
                order.insert(*to, p);
                done(ops::select_pages(bytes, &order)?)
            }
            Op::DeletePages(pages) => done(ops::delete_pages(bytes, pages)?),
            Op::Duplicate(p) => done(ops::duplicate_page(bytes, *p)?),
            Op::InsertBlank { after, count } => done(ops::insert_blank(bytes, *after, *count)?),
            Op::Merge(other) => {
                ops::validate(other)?;
                done(ops::merge(bytes, other)?)
            }
            Op::Annotate { page, kind, rects, text, color, font_size } => done(ops::annotate(bytes, *page, kind, rects, text, *color, *font_size, author)?),
            Op::Ink { page, strokes, color } => done(ops::ink(bytes, *page, strokes.clone(), *color, author)?),
            Op::Watermark { pages, text } => {
                if text.trim().is_empty() {
                    return Err(AppError::BadRequest("text required".into()));
                }
                done(ops::add_watermark(bytes, pages.as_deref().filter(|p| !p.is_empty()), text.trim())?)
            }
            Op::HeaderFooter(slots) => done(craft::header_footer(bytes, (**slots).clone(), 9.0)?),
            Op::RemoveMarks(kind) => done(craft::remove_marks(bytes, kind)?),
            Op::DeleteComment { page, index } => done(craft::delete_comment(bytes, *page, *index)?),
            Op::CommentText { page, index, text } => done(craft::set_comment_text(bytes, *page, *index, text)?),
            Op::Reply { page, index, text } => done(craft::reply(bytes, *page, *index, text, author)?),
            Op::Replace { page, old, new } => {
                if old.is_empty() {
                    return Err(AppError::BadRequest("old required".into()));
                }
                let (bytes, report) = match page {
                    Some(p) => stream_edit::replace_text(bytes, *p, old, new)?,
                    None => stream_edit::replace_text_pages(bytes, None, old, new)?,
                };
                Ok(Applied { bytes, replaced: report.replaced })
            }
        }
    }

    /// The history label's catalog key (LiteAura's `plugin.pdf.history.*`).
    pub fn label_key(&self) -> &'static str {
        match self {
            Op::Rotate { .. } => "plugin.pdf.history.rotate",
            Op::Reorder(_) | Op::Move { .. } => "plugin.pdf.history.reorder",
            Op::DeletePages(_) => "plugin.pdf.history.deletePages",
            Op::Duplicate(_) => "plugin.pdf.history.duplicate",
            Op::InsertBlank { .. } => "plugin.pdf.history.insertPage",
            Op::Merge(_) => "plugin.pdf.history.merge",
            Op::Annotate { kind, .. } if kind == "note" => "plugin.pdf.history.note",
            Op::Annotate { .. } => "plugin.pdf.history.annotate",
            Op::Ink { .. } => "plugin.pdf.history.draw",
            Op::Watermark { .. } => "plugin.pdf.history.watermark",
            Op::HeaderFooter(_) => "plugin.pdf.history.headerFooter",
            Op::RemoveMarks(_) => "plugin.pdf.history.removeMarks",
            Op::DeleteComment { .. } => "plugin.pdf.history.deleteComment",
            Op::CommentText { .. } => "plugin.pdf.history.editComment",
            Op::Reply { .. } => "plugin.pdf.history.reply",
            Op::Replace { .. } => "plugin.pdf.history.replace",
        }
    }

    /// The English label (the assistant's results, the disk history).
    pub fn label(&self) -> &'static str {
        match self.label_key() {
            "plugin.pdf.history.rotate" => "rotate",
            "plugin.pdf.history.reorder" => "reorder pages",
            "plugin.pdf.history.deletePages" => "delete pages",
            "plugin.pdf.history.duplicate" => "duplicate page",
            "plugin.pdf.history.insertPage" => "insert page",
            "plugin.pdf.history.merge" => "append PDF",
            "plugin.pdf.history.note" => "add comment",
            "plugin.pdf.history.draw" => "draw",
            "plugin.pdf.history.watermark" => "add watermark",
            "plugin.pdf.history.headerFooter" => "edit header & footer",
            "plugin.pdf.history.removeMarks" => "remove marks",
            "plugin.pdf.history.deleteComment" => "delete comment",
            "plugin.pdf.history.editComment" => "edit comment",
            "plugin.pdf.history.reply" => "reply",
            "plugin.pdf.history.replace" => "replace text",
            _ => "add mark",
        }
    }

    /// Whether every page stays where it was (so the old pictures can stand in
    /// for the new ones until they are drawn).
    pub fn keeps_pages(&self) -> bool {
        !matches!(self, Op::Rotate { .. } | Op::Reorder(_) | Op::Move { .. } | Op::DeletePages(_) | Op::Duplicate(_) | Op::InsertBlank { .. } | Op::Merge(_))
    }
}

/// Who signs comments made in the window: the user's full name, else the login.
pub fn author() -> String {
    let user = std::env::var("USER").unwrap_or_default();
    let full = std::fs::read_to_string("/etc/passwd").ok().and_then(|p| {
        p.lines().find(|l| l.split(':').next() == Some(user.as_str())).and_then(|l| l.split(':').nth(4)).map(|g| g.split(',').next().unwrap_or("").trim().to_string())
    });
    full.filter(|s| !s.is_empty()).unwrap_or(if user.is_empty() { "Lite".into() } else { user })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(pages: usize) -> Vec<u8> {
        let md: String = (0..pages).map(|i| format!("# Page {}\n\nHello world.\n\n\\pagebreak\n\n", i + 1)).collect();
        lite_pdf_core::ops::create(&md, "", "markdown").unwrap()
    }

    #[test]
    fn page_edits() {
        let b = sample(3);
        let n = ops::page_count(&b).unwrap();
        assert!(n >= 3, "{n}");
        let r = Op::DeletePages(vec![0]).apply(&b, "t").unwrap();
        assert_eq!(ops::page_count(&r.bytes).unwrap(), n - 1);
        let r = Op::Duplicate(0).apply(&b, "t").unwrap();
        assert_eq!(ops::page_count(&r.bytes).unwrap(), n + 1);
        let r = Op::Move { from: 0, to: n - 1 }.apply(&b, "t").unwrap();
        assert!(ops::extract_text(&r.bytes, n - 1).unwrap().contains("Page 1"));
        assert!(Op::Rotate { pages: None, degrees: 45 }.apply(&b, "t").is_err());
        let r = Op::Rotate { pages: Some(vec![0]), degrees: 90 }.apply(&b, "t").unwrap();
        let pages = crate::doc::scan(&Arc::new(r.bytes)).unwrap();
        assert_eq!(pages[0].rotation, 90);
    }

    #[test]
    fn comments_and_marks() {
        let b = sample(1);
        let r = Op::Annotate { page: 0, kind: "highlight".into(), rects: vec![[50.0, 700.0, 100.0, 14.0]], text: String::new(), color: None, font_size: 12.0 }.apply(&b, "Ann").unwrap();
        let c = craft::comments(&r.bytes).unwrap();
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].author.as_deref(), Some("Ann"));
        let r2 = Op::DeleteComment { page: 0, index: c[0].index }.apply(&r.bytes, "Ann").unwrap();
        assert!(craft::comments(&r2.bytes).unwrap().is_empty());
        let w = Op::Watermark { pages: None, text: "DRAFT".into() }.apply(&b, "x").unwrap();
        assert_eq!(craft::marks(&w.bytes).unwrap(), vec!["watermark".to_string()]);
        let r = Op::Replace { page: None, old: "Hello".into(), new: "Hallo".into() }.apply(&b, "x").unwrap();
        assert_eq!(r.replaced, 1);
        assert!(Op::Watermark { pages: None, text: "x".into() }.keeps_pages() && !Op::Duplicate(0).keeps_pages());
    }
}
