//! The open document: its file, its bytes, the pages' geometry, what was read
//! from it in the background (bookmarks, links, page labels, comments and
//! page marks) and the window's undo history.
//!
//! Edits work on the bytes in memory (each one a new version, the old kept for
//! Undo) and Save writes them to the file; LiteAura kept every version in its
//! database, Lite keeps them in memory under a byte budget, so a 20 MB file
//! cannot fill the netbook's RAM with copies.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use lite_pdf_core::craft::Comment;
use pdfcraft_render::{DestView, Link, OutlineItem, PageInfo};

/// Undo versions kept: LiteAura's 25 steps, fewer when they weigh more than this.
pub const UNDO_STEPS: usize = 25;
pub const UNDO_BYTES: usize = 64 * 1024 * 1024;

/// One row of the bookmarks list (the tree, flattened).
#[derive(Clone, Debug, PartialEq)]
pub struct OutlineRow {
    pub title: String,
    pub page: Option<usize>,
    /// Where on the page, in page points from its top (when the bookmark says).
    pub y: Option<f32>,
    pub depth: usize,
    pub bold: bool,
    pub italic: bool,
}

pub struct Doc {
    pub path: PathBuf,
    pub bytes: Arc<Vec<u8>>,
    /// The bytes as last read or saved: unsaved changes when they differ.
    pub saved: Arc<Vec<u8>>,
    pub pages: Vec<PageInfo>,
    /// Bumps with every new version of the bytes; background answers carry it.
    pub gen: u64,
    /// Read in the background (`None` until then).
    pub outline: Option<Vec<OutlineRow>>,
    pub links: Vec<Link>,
    pub comments: Option<Vec<Comment>>,
    pub marks: Vec<String>,
    pub undo: Vec<(String, Arc<Vec<u8>>)>,
    pub redo: Vec<(String, Arc<Vec<u8>>)>,
    /// The file's modification time when read or saved (to see outside changes).
    pub mtime: Option<std::time::SystemTime>,
}

/// The pages of a PDF with their displayed size, straight from the parser:
/// the first thing the window needs, before anything else is read.
pub fn scan(bytes: &Arc<Vec<u8>>) -> Result<Vec<PageInfo>, String> {
    use hayro::hayro_syntax::page::Rotation;
    use hayro::hayro_syntax::{LoadPdfError, Pdf};
    let pdf = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| Pdf::new(bytes.clone())))
        .map_err(|_| "the parser crashed".to_string())?
        .map_err(|e| match e {
            LoadPdfError::Decryption(_) => "the document is protected by a password".to_string(),
            LoadPdfError::Invalid => "this file is not a readable PDF".to_string(),
        })?;
    let pages: Vec<PageInfo> = pdf
        .pages()
        .iter()
        .enumerate()
        .map(|(i, page)| {
            let (w, h) = page.render_dimensions();
            let c = page.intersected_crop_box();
            let rotation = match page.rotation() {
                Rotation::None => 0,
                Rotation::Horizontal => 90,
                Rotation::Flipped => 180,
                Rotation::FlippedHorizontal => 270,
            };
            let (w, h) = if w.is_finite() && h.is_finite() && w >= 1.0 && h >= 1.0 { (w, h) } else { (612.0, 792.0) };
            PageInfo { width: w, height: h, label: (i + 1).to_string(), crop: [c.x0 as f32, c.y0 as f32, c.x1 as f32, c.y1 as f32], rotation }
        })
        .collect();
    if pages.is_empty() {
        return Err("the document has no pages".into());
    }
    Ok(pages)
}

/// The bookmarks tree as rows, each with its page and the point it goes to.
pub fn flatten(items: &[OutlineItem], pages: &[PageInfo], depth: usize, out: &mut Vec<OutlineRow>) {
    for it in items {
        let y = match (it.page.and_then(|p| pages.get(p)), it.view) {
            (Some(pg), DestView::Xyz { left, top, .. }) => {
                let [_, fy] = pg.dest_fraction(left, top, 0);
                fy.map(|f| f * pg.height)
            }
            (Some(pg), DestView::FitH { top }) => pg.dest_fraction(None, top, 0)[1].map(|f| f * pg.height),
            (Some(pg), DestView::FitR { rect }) => pg.dest_fraction(Some(rect[0]), Some(rect[3]), 0)[1].map(|f| f * pg.height),
            _ => None,
        };
        out.push(OutlineRow { title: it.title.trim().to_string(), page: it.page, y, depth, bold: it.bold, italic: it.italic });
        flatten(&it.children, pages, depth + 1, out);
    }
}

pub fn mtime(path: &Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

impl Doc {
    pub fn new(path: PathBuf, bytes: Arc<Vec<u8>>, pages: Vec<PageInfo>) -> Doc {
        let mtime = mtime(&path);
        Doc {
            path,
            saved: bytes.clone(),
            bytes,
            pages,
            gen: 1,
            outline: None,
            links: Vec::new(),
            comments: None,
            marks: Vec::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            mtime,
        }
    }

    pub fn dirty(&self) -> bool {
        !Arc::ptr_eq(&self.bytes, &self.saved)
    }

    /// The file name, for the title.
    pub fn name(&self) -> String {
        self.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    }

    /// A new version from an edit: the old one goes on the undo list.
    pub fn commit(&mut self, label: String, bytes: Arc<Vec<u8>>, pages: Vec<PageInfo>) {
        let old = std::mem::replace(&mut self.bytes, bytes);
        self.undo.push((label, old));
        self.redo.clear();
        self.trim_undo();
        self.changed(pages);
    }

    fn trim_undo(&mut self) {
        while self.undo.len() > UNDO_STEPS || (self.undo.len() > 1 && self.undo.iter().map(|u| u.1.len()).sum::<usize>() > UNDO_BYTES) {
            self.undo.remove(0);
        }
    }

    /// Steps back (or forward with `redo`): the label of the step, or `None`
    /// when there is nothing to step.
    pub fn step(&mut self, redo: bool) -> Option<(String, Arc<Vec<u8>>)> {
        let (from, to) = if redo { (&mut self.redo, &mut self.undo) } else { (&mut self.undo, &mut self.redo) };
        let (label, bytes) = from.pop()?;
        let cur = std::mem::replace(&mut self.bytes, bytes.clone());
        to.push((label.clone(), cur));
        Some((label, bytes))
    }

    /// After the bytes changed: what was read from the old ones is stale.
    pub fn changed(&mut self, pages: Vec<PageInfo>) {
        self.pages = pages;
        self.gen += 1;
        self.outline = None;
        self.links.clear();
        self.comments = None;
        self.marks.clear();
    }

    /// The page sizes the view lays out.
    pub fn sizes(&self) -> Vec<(f32, f32)> {
        self.pages.iter().map(|p| (p.width, p.height)).collect()
    }

    /// A rectangle in page view points ([x0, y0, x1, y1], y down) as the
    /// annotation tools take it: `[x, y, width, height]` in PDF user space.
    pub fn user_rect(&self, page: usize, r: [f32; 4]) -> [f32; 4] {
        let Some(p) = self.pages.get(page) else { return [0.0; 4] };
        let u = p.view_rect_to_user([r[0].min(r[2]), r[1].min(r[3]), r[0].max(r[2]), r[1].max(r[3])]);
        [u[0], u[1], u[2] - u[0], u[3] - u[1]]
    }

    /// A user-space rectangle [x0, y0, x1, y1] in page view points.
    pub fn view_rect(&self, page: usize, r: [f32; 4]) -> [f32; 4] {
        let Some(p) = self.pages.get(page) else { return [0.0; 4] };
        let a = p.user_to_view(r[0], r[1]);
        let b = p.user_to_view(r[2], r[3]);
        [a[0].min(b[0]), a[1].min(b[1]), a[0].max(b[0]), a[1].max(b[1])]
    }

    /// A view point in user space.
    pub fn user_point(&self, page: usize, x: f32, y: f32) -> [f32; 2] {
        self.pages.get(page).map_or([x, y], |p| p.view_to_user(x, y))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(pages: usize) -> Arc<Vec<u8>> {
        let md: String = (0..pages).map(|i| format!("# Page {}\n\nText.\n\n\\pagebreak\n\n", i + 1)).collect();
        Arc::new(lite_pdf_core::ops::create(&md, "", "markdown").unwrap())
    }

    #[test]
    fn scans_pages_and_rejects_junk() {
        let b = sample(1);
        let pages = scan(&b).unwrap();
        assert!(!pages.is_empty());
        assert!((pages[0].width - 595.0).abs() < 2.0 || (pages[0].width - 612.0).abs() < 2.0, "{}", pages[0].width);
        assert!(scan(&Arc::new(b"not a pdf".to_vec())).is_err());
    }

    #[test]
    fn undo_and_redo_versions() {
        let b = sample(1);
        let pages = scan(&b).unwrap();
        let mut d = Doc::new(PathBuf::from("/tmp/x.pdf"), b.clone(), pages.clone());
        assert!(!d.dirty());
        d.commit("rotate".into(), Arc::new(vec![1]), pages.clone());
        assert!(d.dirty());
        assert_eq!(d.gen, 2);
        let (label, back) = d.step(false).unwrap();
        assert_eq!(label, "rotate");
        assert!(Arc::ptr_eq(&back, &b));
        assert!(!d.dirty());
        assert!(d.step(false).is_none());
        d.step(true).unwrap();
        assert_eq!(*d.bytes, vec![1]);
    }

    #[test]
    fn rects_go_to_user_space_and_back() {
        let b = sample(1);
        let pages = scan(&b).unwrap();
        let d = Doc::new(PathBuf::from("/tmp/x.pdf"), b, pages);
        let h = d.pages[0].height;
        let u = d.user_rect(0, [10.0, 20.0, 110.0, 40.0]);
        assert!((u[0] - 10.0).abs() < 0.01 && (u[1] - (h - 40.0)).abs() < 0.01 && (u[2] - 100.0).abs() < 0.01 && (u[3] - 20.0).abs() < 0.01, "{u:?}");
        let v = d.view_rect(0, [u[0], u[1], u[0] + u[2], u[1] + u[3]]);
        assert!((v[0] - 10.0).abs() < 0.01 && (v[1] - 20.0).abs() < 0.01, "{v:?}");
    }
}
