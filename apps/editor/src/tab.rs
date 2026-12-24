//! One open file: its text in lite-ui's code view, its syntax state, how it
//! is stored on disk (line endings, encoding, modification time) and whether
//! the disk changed under it.

use lite_editor_core::fsx::{Encoding, Eol};
use lite_ui::code::{edit, CodeView, IndentRules};
use lite_ui::i18n;
use lite_ui::text::Metrics;

use crate::files;
use crate::highlight::Highlight;
use crate::syntax;

/// What the disk did to a tab's file while it has unsaved changes (LiteAura's banner).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Disk {
    Fine,
    Changed,
    Deleted,
}

pub struct Tab {
    pub id: String,
    /// Home-relative or absolute; None for a new file.
    pub path: Option<String>,
    /// "Untitled n" of a new file.
    pub untitled: u32,
    pub view: CodeView,
    pub hl: Highlight,
    pub eol: Eol,
    pub encoding: Encoding,
    /// The file's modification time when it was read or saved.
    pub base_mtime: Option<i64>,
    pub disk: Disk,
    /// Restored from the session but not read yet (read when first shown).
    pub loaded: bool,
    /// Restored state waiting for the first show: dirty with a stored draft, the cursor.
    pub restore_dirty: bool,
    pub restore_cursor: Option<usize>,
    /// The revision the session last stored, and whether it was dirty then.
    pub synced: Option<(u64, bool)>,
}

fn new_id() -> String {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let ms = lite_editor_core::store::now_ms();
    format!("t{ms:x}{}", N.fetch_add(1, Ordering::Relaxed))
}

impl Tab {
    pub fn new(path: Option<String>, untitled: u32, lang: &'static str, font: f32) -> Tab {
        Tab {
            id: new_id(),
            path,
            untitled,
            view: CodeView::new(font),
            hl: Highlight::new(lang),
            eol: Eol::Lf,
            encoding: Encoding::Utf8,
            base_mtime: None,
            disk: Disk::Fine,
            loaded: true,
            restore_dirty: false,
            restore_cursor: None,
            synced: None,
        }
    }

    pub fn with_id(mut self, id: &str) -> Tab {
        if !id.is_empty() {
            self.id = id.to_string();
        }
        self
    }

    /// The label of the tab (LiteAura's `tabTitle`).
    pub fn title(&self) -> String {
        match &self.path {
            Some(p) => files::base_name(p).to_string(),
            None if self.untitled > 1 => i18n::tf("plugin.editor.tab.untitledN", &[("n", &self.untitled.to_string())]),
            None => i18n::t("plugin.editor.tab.untitled").to_string(),
        }
    }

    pub fn dirty(&self) -> bool {
        !self.view.is_clean()
    }

    /// Whether it has changes that are not on disk, read already or not.
    pub fn unsaved(&self) -> bool {
        if self.loaded { self.dirty() } else { self.restore_dirty }
    }

    pub fn lang(&self) -> &'static str {
        self.hl.lang()
    }

    /// Puts `content` in the view and sets what follows from the language:
    /// the comment syntax, the indent rules and the indent unit.
    pub fn load_text(&mut self, content: &str, m: &impl Metrics) {
        self.view.set_text(content, m);
        self.hl.reset();
        self.apply_lang(m);
    }

    /// The language changed (or the text): comment, indent rules, indent unit.
    pub fn apply_lang(&mut self, _m: &impl Metrics) {
        let lang = self.lang();
        self.view.comment = syntax::comment_syntax(lang);
        self.view.indent_rules = IndentRules { colon: matches!(lang, "python" | "yaml"), tags: matches!(lang, "html" | "xml") };
        let fallback = if matches!(lang, "yaml" | "json") { "  " } else { "    " };
        let buf = self.view.buffer();
        let n = buf.line_count().min(2000);
        self.view.indent_unit = edit::detect_indent((0..n).map(|i| buf.line(i)), fallback);
    }

    pub fn set_lang(&mut self, lang: &'static str, m: &impl Metrics) {
        self.hl.set_lang(lang);
        self.apply_lang(m);
        self.view.damage_all();
    }
}

/// The language for a file name and its first line.
pub fn detect_lang(name: &str, content: &str) -> &'static str {
    match syntax::detect(name) {
        "plain" if !name.to_lowercase().ends_with(".txt") => syntax::sniff(content).unwrap_or("plain"),
        id => id,
    }
}
