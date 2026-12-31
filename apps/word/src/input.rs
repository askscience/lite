//! Pointer and keys on the page, what the shell's events do, the menus, and the
//! `debug ...` messages headless tests send.

use std::path::Path;

use lite_office::files::{self, Recovery};
use lite_office::shell::Ev;
use lite_ui::app::{Cx, Pointer, BTN_LEFT, BTN_MIDDLE, BTN_RIGHT};
use lite_ui::button::ButtonKind;
use lite_ui::dialog::Form;
use lite_ui::dnd::Dropped;
use lite_ui::field::{self, FieldEvent};
use lite_ui::filechooser::{Filter, Options};
use lite_ui::keys::code;
use lite_ui::menu::{Entry, Item};
use lite_ui::{i18n, Key};
use lite_word_core::engine::{self, Design, Format};
use lite_word_core::templates;
use serde_json::{json, Value};

use crate::view::{self, Hit};
use crate::{doc, face, rule, t, tag, Act, Answer, Next, Pane, Word, APP, FULL, STORE};

const SIZES: [&str; 14] = ["8", "9", "10", "11", "12", "14", "16", "18", "20", "24", "28", "36", "48", "72"];
/// The highlighters documents know (Word's list), without black and white.
const PENS: [([u8; 3], &str); 14] = [
    ([255, 255, 0], "yellow"),
    ([0, 255, 0], "brightGreen"),
    ([0, 255, 255], "turquoise"),
    ([255, 0, 255], "pink"),
    ([0, 0, 255], "blue"),
    ([255, 0, 0], "red"),
    ([0, 0, 128], "darkBlue"),
    ([0, 128, 128], "teal"),
    ([0, 128, 0], "green"),
    ([128, 0, 128], "violet"),
    ([128, 0, 0], "darkRed"),
    ([128, 128, 0], "darkYellow"),
    ([128, 128, 128], "gray50"),
    ([192, 192, 192], "gray25"),
];
static PEN_COLORS: [[u8; 3]; 14] = [
    PENS[0].0, PENS[1].0, PENS[2].0, PENS[3].0, PENS[4].0, PENS[5].0, PENS[6].0, PENS[7].0, PENS[8].0, PENS[9].0, PENS[10].0, PENS[11].0, PENS[12].0, PENS[13].0,
];
const TEMPLATES: [(&str, &str, &str); 5] = [("blank", "ui/doc", "plugin.word.new.blank"), ("letter", "ui/mail", "plugin.word.new.letter"), ("invoice", "ui/calc", "plugin.word.new.invoice"), ("report", "ui/heading", "plugin.word.new.report"), ("notes", "ui/list", "plugin.word.new.notes")];
const EXPORTS: [(Format, &str); 6] = [(Format::Pdf, "PDF"), (Format::Docx, "Word (.docx)"), (Format::Odt, "OpenDocument (.odt)"), (Format::Markdown, "Markdown (.md)"), (Format::Html, "HTML"), (Format::Rtf, "RTF")];

/// `RRGGBB`, with or without #.
pub fn hex(s: &str) -> Option<[u8; 3]> {
    let s = s.trim().trim_start_matches('#');
    if s.len() != 6 || !s.is_ascii() {
        return None;
    }
    let n = u32::from_str_radix(s, 16).ok()?;
    Some([(n >> 16) as u8, (n >> 8) as u8, n as u8])
}

fn code_of(c: [u8; 3]) -> String {
    format!("{:02X}{:02X}{:02X}", c[0], c[1], c[2])
}

/// A template's title and text in the user's language (LiteAura's `templates.js`).
pub fn template(id: &str) -> (String, String) {
    let tr = |k: &str| {
        let s = i18n::t(&format!("plugin.word.tpl.{k}")).to_string();
        s.replace('&', "&amp;").replace('<', "&lt;")
    };
    let today = files::local_time(files::now(), "%-d %B %Y");
    let title = |k: &str| i18n::t(&format!("plugin.word.tpl.{k}")).to_string();
    match id {
        "letter" => (title("letterTitle"), format!("<p>{today}</p><p>{}</p><p>{}</p><p>{}<br>{}</p>", tr("letterGreeting"), tr("letterBody"), tr("letterClosing"), tr("letterName"))),
        "invoice" => (
            title("invoiceTitle"),
            format!(
                "<p><strong>{}:</strong> {}<br><strong>{}:</strong> {}<br><strong>{}:</strong> {today}</p><table><thead><tr><th>{}</th><th>{}</th><th>{}</th></tr></thead><tbody><tr><td>{}</td><td>1</td><td>100,00 €</td></tr><tr><td><strong>{}</strong></td><td></td><td><strong>100,00 €</strong></td></tr></tbody></table><p>{}</p>",
                tr("invoiceFrom"), tr("invoiceFromValue"), tr("invoiceTo"), tr("invoiceToValue"), tr("invoiceDate"), tr("invoiceItem"), tr("invoiceQty"), tr("invoicePrice"), tr("invoiceService"), tr("invoiceTotal"), tr("invoiceTerms")
            ),
        ),
        "report" => (
            title("reportTitle"),
            format!("<p>{}</p><h2>{}</h2><ul><li>{}</li><li>{}</li></ul><h2>{}</h2><p>{}</p>", tr("reportLead"), tr("reportDetails"), tr("reportPoint1"), tr("reportPoint2"), tr("reportConclusions"), tr("reportEnd")),
        ),
        "notes" => (title("notesTitle"), format!("<p>{today}</p><ul><li></li></ul>")),
        _ => (String::new(), String::new()),
    }
}

pub fn offer_recovery(me: &mut Word, cx: &mut Cx<Word>, r: &Recovery) {
    me.sh.ask_recover(cx, &r.title, tag::RECOVER);
}

/// Acts on what the shell made of an event; false when it is the document's.
pub fn event(me: &mut Word, cx: &mut Cx<Word>, e: Ev<Act>) -> bool {
    match e {
        Ev::Pass => return false,
        Ev::Done => {}
        Ev::Do(a) => act(me, cx, a),
        Ev::Home => go(me, cx, true),
        Ev::Document => go(me, cx, false),
        Ev::Open(p) if me.d.path.as_ref() == Some(&p) => go(me, cx, false),
        Ev::Open(p) => me.leave(cx, Next::Open(p)),
        Ev::Title => documents(me, cx),
        Ev::Status(_) => zoom_menu(me, cx),
        Ev::Menu(what, id) => menu(me, cx, what, id),
        Ev::Answer(what, n) => answer(me, cx, what, n),
        Ev::Text(what, s) => text(me, cx, what, s.trim().to_string()),
        Ev::Form(tag::PASSWORD, f) => me.unlock(cx, lite_office::crypt::Secret::new(f.value(0).to_string())),
        Ev::Form(what, f) => form(me, cx, what, &f),
        Ev::Color(what, c) => color(me, cx, what, c),
        Ev::Files(what, p) => {
            if let Some(p) = p.into_iter().next() {
                chosen(me, cx, what, &p);
            }
        }
        Ev::Cancel(tag::SAVE_AS) => me.next = None,
        Ev::Cancel(tag::PASSWORD) => me.locked = None,
        Ev::Cancel(_) => {}
    }
    true
}

/// Where what command `a` opens hangs from.
fn anchor(me: &Word, a: Act) -> lite_ui::R {
    face::anchor(me).unwrap_or_else(|| me.sh.anchor(a))
}

/// The templates of a new document: icon and name, by the number [`menu`] knows.
pub fn templates() -> impl Iterator<Item = (&'static str, &'static str)> {
    TEMPLATES.iter().map(|(_, icon, key)| (*icon, t(key)))
}

/// The first styles of the menu of styles.
pub fn styles() -> [&'static str; 5] {
    ["Normal", "Heading1", "Heading2", "Heading3", "Quote"].map(|id| view::style_label(id).unwrap_or(id))
}

/// What the assistant can be asked: its name, and whether it needs a selection.
pub fn asks() -> impl Iterator<Item = (&'static str, bool)> {
    AI.iter().map(|(k, ..)| (i18n::tn("plugin.word.ai", k), matches!(*k, "improve" | "shorten")))
}

pub fn ask_mark(i: usize) -> &'static str {
    AI[i % AI.len()].3
}

pub fn act(me: &mut Word, cx: &mut Cx<Word>, a: Act) {
    let on = |me: &Word, i: usize| me.look.on[i];
    // Closing the panel of folded tools leaves the page free for the next click.
    if let Some(r) = me.sh.tools.close_panel() {
        cx.mark_area(me.sh.id, lite_ui::geom::inflate(r, 16.0));
    }
    match a {
        Act::Undo | Act::Redo => {
            me.run(cx, if a == Act::Undo { "edit.undo" } else { "edit.redo" }, json!({}));
        }
        Act::Preview => me.toggle_preview(cx),
        Act::Find => {
            if me.find.open {
                close_find(me, cx);
            } else {
                open_find(me, cx, false);
            }
        }
        Act::Comments => me.toggle_pane(cx, Pane::Comments),
        Act::Outline => me.toggle_pane(cx, Pane::Outline),
        Act::Design => design_menu(me, cx),
        Act::Ai => ai_menu(me, cx),
        Act::Print => {
            if lite_core::print::available() {
                let (snap, title) = (me.d.snap(), me.title());
                me.sh.busy = Some(std::time::Instant::now());
                me.jobs.spawn(move || Answer::Printed(lite_office::shell::print(&title, snap.export(Format::Pdf))));
            }
        }
        Act::Export => {
            let rows = EXPORTS.iter().enumerate().map(|(i, (_, n))| Entry::Item(Item::new(i as u32, *n, if i == 0 { "ui/file" } else { "ui/doc" }))).collect();
            let at = anchor(me, a);
            me.sh.menu(cx, rows, at, tag::EXPORT);
        }
        Act::Save => me.save(cx),
        Act::Open => menu(me, cx, tag::DOCUMENTS, 2),
        Act::SaveAs => menu(me, cx, tag::DOCUMENTS, 4),
        Act::Delete => menu(me, cx, tag::DOCUMENTS, 5),
        Act::New => {
            let rows = TEMPLATES.iter().enumerate().map(|(i, (_, icon, key))| Entry::Item(Item::new(i as u32, t(key), icon))).collect();
            let at = anchor(me, a);
            me.sh.menu(cx, rows, at, tag::NEW);
        }
        Act::Style => {
            let mut rows: Vec<Entry> = ["Normal", "Heading1", "Heading2", "Heading3", "Quote"]
                .iter()
                .enumerate()
                .map(|(i, id)| Entry::Item(Item::new(i as u32, view::style_label(id).unwrap_or(id), if i == 0 { "ui/type" } else { "ui/heading" }).checked(me.look.style == view::style_label(id).unwrap_or(id))))
                .collect();
            rows.push(Entry::Separator);
            for (i, id) in ["Title", "Subtitle"].iter().enumerate() {
                let name = me.d.s.doc.styles.get(id).map_or(id.to_string(), |s| s.name.clone());
                rows.push(Entry::Item(Item::new(5 + i as u32, name.clone(), "ui/type").checked(me.look.style == name)));
            }
            let own = view::own_styles(&me.d.s.doc);
            if !own.is_empty() {
                rows.push(Entry::Separator);
            }
            for (i, (_, name)) in own.iter().enumerate() {
                rows.push(Entry::Item(Item::new(100 + i as u32, name.clone(), "ui/type").checked(me.look.style == *name)));
            }
            let at = anchor(me, a);
            me.sh.menu(cx, rows, at, tag::STYLE);
        }
        Act::Font => {
            let mut rows: Vec<Entry> = fonts().iter().enumerate().map(|(i, n)| Entry::Item(Item::new(i as u32, n.clone(), "ui/type").checked(me.look.font == *n))).collect();
            rows.push(Entry::Separator);
            rows.push(Entry::Item(Item::new(1000, t("lite.office.other"), "ui/more")));
            let at = anchor(me, a);
            me.sh.menu(cx, rows, at, tag::FONT);
        }
        Act::Size => {
            let mut rows: Vec<Entry> = SIZES.iter().enumerate().map(|(i, n)| Entry::Item(Item::new(i as u32, *n, "ui/type").checked(me.look.size == *n))).collect();
            rows.push(Entry::Item(Item::new(1000, t("lite.office.other"), "ui/more")));
            let at = anchor(me, a);
            me.sh.menu(cx, rows, at, tag::SIZE);
        }
        Act::Bold => drop(me.run(cx, "format.bold", json!({"on": !on(me, 0)}))),
        Act::Italic => drop(me.run(cx, "format.italic", json!({"on": !on(me, 1)}))),
        Act::Underline => drop(me.run(cx, "format.underline", json!({"on": !on(me, 2)}))),
        Act::Strike => drop(me.run(cx, "format.strikethrough", json!({"on": !on(me, 3)}))),
        Act::Ink => {
            let at = anchor(me, a);
            let now = me.look.ink;
            me.sh.colors(cx, at, t("plugin.word.color.auto"), t("lite.office.customColor"), now, tag::INK);
        }
        Act::Highlight => {
            let at = anchor(me, a);
            let s = lite_ui::swatches::Swatches::with(&PEN_COLORS, at, (me.sh.w, me.sh.h), t("lite.office.none"), "", me.look.highlight);
            me.sh.popup = Some(lite_office::shell::Popup::Colors(s, tag::HIGHLIGHT));
            cx.mark(me.sh.id);
        }
        Act::Left => drop(me.run(cx, "para.alignLeft", json!({}))),
        Act::Center => drop(me.run(cx, "para.alignCenter", json!({}))),
        Act::Right => drop(me.run(cx, "para.alignRight", json!({}))),
        Act::Justify => drop(me.run(cx, "para.justify", json!({}))),
        Act::Bullets => drop(me.run(cx, "para.bullets", json!({"off": me.look.bullets}))),
        Act::Numbers => drop(me.run(cx, "para.numbering", json!({"off": me.look.numbers}))),
        Act::Indent => drop(me.run(cx, if me.look.bullets || me.look.numbers { "para.demote" } else { "para.indent" }, json!({}))),
        Act::Outdent => drop(me.run(cx, if me.look.bullets || me.look.numbers { "para.promote" } else { "para.outdent" }, json!({}))),
        Act::Link => me.sh.prompt(cx, t("plugin.word.dialog.link"), "https://", t("lite.office.ok"), t("lite.office.cancel"), tag::LINK),
        Act::Image => {
            let opts = Options::open(true).title(t("plugin.word.toolbar.image")).filter(Filter::images());
            me.sh.files(cx, opts, tag::PICTURE);
        }
        Act::Table => {
            if me.look.table {
                table_menu(me, cx);
            } else {
                me.run(cx, "insert.table", json!({"rows": 3, "cols": 3}));
            }
        }
        Act::Break => drop(me.run(cx, "text.pageBreak", json!({}))),
        Act::Footnote => drop(me.run(cx, "references.footnote", json!({}))),
        Act::Comment => new_comment(me, cx),
        Act::Clear => drop(me.run(cx, "format.clear", json!({}))),
        Act::RowAdd => drop(me.run(cx, "table.insertRowBelow", json!({}))),
        Act::RowDel => drop(me.run(cx, "table.deleteRow", json!({}))),
        Act::ColAdd => drop(me.run(cx, "table.insertColumnRight", json!({}))),
        Act::ColDel => drop(me.run(cx, "table.deleteColumn", json!({}))),
    }
}

/// The faces every document can count on (built in), then a few of the system's.
fn fonts() -> Vec<String> {
    let mut v: Vec<String> = ["Source Serif 4", "Source Sans 3", "Inter", "JetBrains Mono"].map(String::from).to_vec();
    let all = wordcraft_fonts::FontDb::global();
    for f in ["Liberation Serif", "Liberation Sans", "Liberation Mono", "DejaVu Sans", "DejaVu Serif", "Noto Serif", "Noto Sans", "Roboto", "Carlito", "Caladea", "Arial", "Times New Roman"] {
        if all.has_family(f) && v.len() < 14 {
            v.push(f.to_string());
        }
    }
    v
}

fn new_comment(me: &mut Word, cx: &mut Cx<Word>) {
    if me.d.s.sel.is_collapsed() {
        return me.sh.say(cx, t("plugin.word.comments.selectFirst"), false);
    }
    me.sh.prompt(cx, t("plugin.word.comments.placeholder"), "", t("lite.office.ok"), t("lite.office.cancel"), tag::COMMENT_NEW);
}

// ---------- Menus ----------

/// The menu of the open document, under its tab.
pub fn documents(me: &mut Word, cx: &mut Cx<Word>) {
    let file = me.d.path.is_some();
    let rows = vec![
        Entry::Item(Item::new(3, t("lite.office.save"), "ui/save").disabled(!me.d.dirty())),
        Entry::Item(Item::new(4, t("lite.office.saveAs"), "ui/save")),
        Entry::Item(Item::new(6, format!("{}…", t("plugin.word.toolbar.titleLabel")), "ui/pencil").disabled(file)),
        Entry::Separator,
        Entry::Item(Item::new(5, t("plugin.word.toolbar.deleteDocument"), "ui/trash").disabled(!file)),
    ];
    let at = me.sh.lay.title;
    me.sh.menu(cx, rows, at, tag::DOCUMENTS);
}

/// Shows the start page, or the open document.
fn go(me: &mut Word, cx: &mut Cx<Word>, home: bool) {
    me.sh.go(cx, home);
    me.relayout(cx);
}

fn design_menu(me: &mut Word, cx: &mut Cx<Word>) {
    let d = &me.d.design();
    let theme = |id: u32, name: &str| {
        let on = d.template == name || (name == "plain" && d.template.is_empty());
        Entry::Item(Item::new(id, i18n::t(&format!("plugin.word.design.template.{name}")), "ui/palette").checked(on))
    };
    let rows = vec![
        Entry::Heading(t("plugin.word.design.template").into()),
        theme(1, "plain"),
        theme(2, "classic"),
        theme(3, "modern"),
        theme(4, "minimal"),
        Entry::Separator,
        Entry::Item(Item::new(10, t("plugin.word.design.cover"), "ui/file").checked(d.cover)),
        Entry::Item(Item::new(11, t("plugin.word.design.toc"), "ui/list").checked(d.toc)),
        Entry::Item(Item::new(12, t("plugin.word.design.header"), "ui/heading").checked(d.header)),
        Entry::Item(Item::new(13, t("plugin.word.design.pageNumbers"), "ui/list-ordered").checked(d.page_numbers)),
        Entry::Separator,
        Entry::Submenu(Item::new(0, t("plugin.word.design.paper"), "ui/doc"), vec![Entry::Item(Item::new(20, "A4", "ui/doc").checked(d.paper == "a4")), Entry::Item(Item::new(21, "Letter", "ui/doc").checked(d.paper == "letter"))]),
        Entry::Item(Item::new(30, format!("{}…", t("plugin.word.design.margins")), "ui/crop")),
        Entry::Item(Item::new(31, t("plugin.word.design.accent"), "ui/droplet")),
        Entry::Item(Item::new(32, format!("{}, {}, {}…", t("plugin.word.design.subtitle"), t("plugin.word.design.author"), t("plugin.word.design.date")), "ui/pencil")),
    ];
    let at = anchor(me, Act::Design);
    me.sh.menu(cx, rows, at, tag::DESIGN);
}

const AI: [(&str, &str, &str, &str); 7] = [
    ("improve", "improvePrompt", "improvePrompt", "ui/magic-wand"),
    ("fix", "fixSelPrompt", "fixDocPrompt", "ui/check"),
    ("shorten", "shortenPrompt", "shortenPrompt", "ui/compress"),
    ("continue", "continuePrompt", "continuePrompt", "ui/pencil"),
    ("translate", "translateSelPrompt", "translateDocPrompt", "ui/globe"),
    ("design", "designPrompt", "designPrompt", "ui/palette"),
    ("summary", "summaryPrompt", "summaryPrompt", "ui/list"),
];

fn ai_menu(me: &mut Word, cx: &mut Cx<Word>) {
    let sel = !me.d.s.sel.is_collapsed();
    let rows = AI
        .iter()
        .enumerate()
        .map(|(i, (k, ..))| Entry::Item(Item::new(i as u32, i18n::t(&format!("plugin.word.ai.{k}")), AI[i].3).disabled(!sel && matches!(*k, "improve" | "shorten"))))
        .collect();
    let at = anchor(me, Act::Ai);
    me.sh.menu(cx, rows, at, tag::AI);
}

/// Asks the assistant about this document (saved first: its tools read the file).
fn ask_ai(me: &mut Word, cx: &mut Cx<Word>, i: usize, lang: &str) {
    let saved = me.d.path.is_some() && !me.d.dirty();
    if !saved && !me.board {
        return me.save(cx);
    }
    let (_, sel, whole, _) = AI[i];
    let chosen = me.d.s.selected_text();
    let key = if chosen.is_empty() { whole } else { sel };
    let q = i18n::tf(&format!("plugin.word.ai.{key}"), &[("lang", lang)]);
    let on = if chosen.is_empty() { String::new() } else { format!(" {}: {}", t("plugin.word.ai.selection"), chosen.replace('\n', " ").chars().take(4000).collect::<String>()) };
    ask_about(me, cx, &q, &on);
}

/// Asks `what` about this document, `on` the text it is about. Its tools read the file: work that is not saved is
/// saved first, and the question goes after it.
pub fn ask_about(me: &mut Word, cx: &mut Cx<Word>, what: &str, on: &str) {
    let title = me.title();
    let ask = |path: &Path| format!("{} {what} (doc_id: {}){on}", i18n::tf("plugin.word.ai.prefix", &[("title", &title)]), path.display());
    match me.d.path.clone() {
        Some(p) if !me.d.dirty() => ask_chat(&ask(&p)),
        Some(p) => {
            me.to_ask = Some(ask(&p));
            me.save(cx);
        }
        // Without a file there is nothing to read: first it gets a name.
        None => me.save_as(cx),
    }
}

pub fn ask_chat(q: &str) {
    let msg = format!("ask {q}");
    if !lite_ui::app::send("lite-chat", &msg) {
        let _ = std::process::Command::new("lite-chat").arg(&msg).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn();
    }
}

fn table_menu(me: &mut Word, cx: &mut Cx<Word>) {
    let rows = ["addRow", "deleteRow", "addColumn", "deleteColumn"].iter().zip(["ui/plus", "ui/minus", "ui/plus", "ui/minus"]).enumerate().map(|(i, (k, icon))| Entry::Item(Item::new(i as u32, i18n::t(&format!("plugin.word.table.{k}")), icon))).collect();
    let at = anchor(me, Act::Table);
    me.sh.menu(cx, rows, at, tag::TABLE);
}

pub fn zoom_menu(me: &mut Word, cx: &mut Cx<Word>) {
    let mut rows = vec![Entry::Item(Item::new(0, t("plugin.word.toolbar.fitWidth"), "ui/expand").checked(me.zoom.is_none()))];
    for z in [50u32, 75, 100, 125, 150, 200] {
        rows.push(Entry::Item(Item::new(z, format!("{z}%"), "ui/zoom-in").checked(me.zoom.is_some_and(|x| (x * 100.0).round() as u32 == z))));
    }
    if !me.nav.is_stacked() {
        rows.push(Entry::Separator);
        rows.push(Entry::Item(Item::new(1000, t("lite.office.ruler"), "ui/indent").checked(me.ruler_on)));
    }
    let r = me.sh.lay.status;
    let at = face::anchor(me).unwrap_or((r.0 + r.2 - 60.0, r.1, 50.0, r.3));
    me.sh.menu(cx, rows, at, tag::ZOOM);
}

fn context_menu(me: &mut Word, cx: &mut Cx<Word>, at: (f32, f32)) {
    let none = me.d.s.sel.is_collapsed();
    let mut rows = vec![
        Entry::Item(Item::new(1, t("lite.office.cut"), "ui/scissors").disabled(none)),
        Entry::Item(Item::new(2, t("lite.office.copy"), "ui/copy").disabled(none)),
        Entry::Item(Item::new(3, t("lite.office.paste"), "ui/clipboard")),
        Entry::Separator,
        Entry::Item(Item::new(4, t("plugin.word.ctx.comment"), "ui/message-circle").disabled(none)),
        Entry::Item(Item::new(5, t("plugin.word.ctx.footnote"), "ui/subtitles")),
        Entry::Item(Item::new(6, t("plugin.word.ctx.endnote"), "ui/subtitles")),
        Entry::Item(Item::new(7, t("plugin.word.toolbar.link"), "ui/link")),
    ];
    if me.in_head {
        // Notes have no place in a header.
        rows.retain(|r| !matches!(r, Entry::Item(i) if matches!(i.id, 4..=6)));
        rows.push(Entry::Separator);
        rows.push(Entry::Item(Item::new(12, t("lite.office.pageNumber"), "ui/list-ordered")));
        rows.push(Entry::Item(Item::new(13, t("lite.office.closeHeader"), "ui/check")));
    }
    if me.look.table {
        rows.push(Entry::Separator);
        for (i, k) in ["addRow", "deleteRow", "addColumn", "deleteColumn"].iter().enumerate() {
            rows.push(Entry::Item(Item::new(20 + i as u32, i18n::t(&format!("plugin.word.table.{k}")), if i % 2 == 0 { "ui/plus" } else { "ui/minus" })));
        }
    }
    me.sh.menu_at(cx, rows, at, tag::CONTEXT);
}

fn table_act(me: &mut Word, cx: &mut Cx<Word>, i: u32) {
    act(me, cx, [Act::RowAdd, Act::RowDel, Act::ColAdd, Act::ColDel][i as usize % 4]);
}

pub fn menu(me: &mut Word, cx: &mut Cx<Word>, what: u32, id: u32) {
    match what {
        tag::DOCUMENTS => match id {
            1 => me.leave(cx, Next::New("blank")),
            2 => {
                let mut o = Options::open(false).filter(crate::filter());
                if let Some(d) = me.d.path.as_deref().and_then(Path::parent) {
                    o = o.start(d.to_path_buf());
                }
                me.sh.files(cx, o, tag::OPEN);
            }
            3 => me.save(cx),
            4 => me.save_as(cx),
            5 => {
                let q = i18n::tf("plugin.word.dialog.deleteDoc", &[("title", &me.title())]);
                me.sh.ask(cx, &q, "", &[(t("plugin.word.toolbar.deleteDocument"), ButtonKind::Danger), (t("lite.office.cancel"), ButtonKind::Ghost)], tag::DELETE);
            }
            6 => {
                let title = me.title();
                me.sh.prompt(cx, t("plugin.word.toolbar.titleLabel"), &title, t("lite.office.ok"), t("lite.office.cancel"), tag::TITLE);
            }
            _ => {}
        },
        tag::STYLE if id >= 100 => {
            if let Some((s, _)) = view::own_styles(&me.d.s.doc).get(id as usize - 100) {
                me.run(cx, "para.style", json!({"style": s}));
            }
        }
        tag::STYLE => {
            let s = ["Normal", "Heading1", "Heading2", "Heading3", "Quote", "Title", "Subtitle"][id as usize % 7];
            me.run(cx, "para.style", json!({"style": s}));
        }
        tag::FONT if id == 1000 => {
            let now = me.look.font.clone();
            me.sh.prompt(cx, t("plugin.word.toolbar.font"), &now, t("lite.office.ok"), t("lite.office.cancel"), tag::FONT_NAME);
        }
        tag::FONT => {
            if let Some(f) = fonts().get(id as usize) {
                me.run(cx, "format.font", json!({"name": f}));
            }
        }
        tag::SIZE if id == 1000 => {
            let now = me.look.size.clone();
            me.sh.prompt(cx, t("plugin.word.toolbar.size"), &now, t("lite.office.ok"), t("lite.office.cancel"), tag::FONT_SIZE);
        }
        tag::SIZE => {
            if let Some(n) = SIZES.get(id as usize).and_then(|s| s.parse::<f32>().ok()) {
                me.run(cx, "format.size", json!({"size": n}));
            }
        }
        // A palette's last row: a color by its code.
        tag::INK => me.sh.prompt(cx, t("lite.office.colorCode"), "#", t("lite.office.ok"), t("lite.office.cancel"), tag::INK_CODE),
        tag::ACCENT => me.sh.prompt(cx, t("lite.office.colorCode"), "#", t("lite.office.ok"), t("lite.office.cancel"), tag::ACCENT_CODE),
        tag::DESIGN => design(me, cx, id),
        tag::EXPORT => {
            let f = EXPORTS[id as usize % EXPORTS.len()].0;
            me.export = f;
            let dir = me.d.path.as_deref().and_then(Path::parent).map(Path::to_path_buf).unwrap_or_else(files::documents);
            let o = Options::save(&files::file_name(&me.title(), f.ext())).filter(Filter::new(f.ext(), &[f.ext()])).start(dir);
            me.sh.files(cx, o, tag::EXPORT_TO);
        }
        tag::NEW => {
            let id = TEMPLATES[id as usize % TEMPLATES.len()].0;
            me.leave(cx, Next::New(id));
        }
        tag::AI => {
            if AI[id as usize % AI.len()].0 == "translate" {
                me.sh.prompt(cx, t("plugin.word.ai.translateTo"), "", t("lite.office.ok"), t("lite.office.cancel"), tag::AI_LANG);
            } else {
                ask_ai(me, cx, id as usize % AI.len(), "");
            }
        }
        tag::TABLE => table_act(me, cx, id),
        tag::ZOOM if id == 1000 => {
            me.ruler_on = !me.ruler_on;
            STORE.set_flag(face::ruler_flag(me.board).0, me.ruler_on);
            me.relayout(cx);
        }
        tag::ZOOM => me.set_zoom(cx, (id > 0).then_some(id as f32 / 100.0), None),
        tag::CONTEXT => match id {
            1 => cut(me, cx),
            2 => copy(me),
            3 => paste(me, cx),
            4 => new_comment(me, cx),
            5 => act(me, cx, Act::Footnote),
            6 => drop(me.run(cx, "references.endnote", json!({}))),
            7 => act(me, cx, Act::Link),
            10 | 11 => edit_head(me, cx, me.head_page, id == 10),
            12 => drop(me.run(cx, "insert.pageNumber", json!({"position": "current"}))),
            13 => drop(me.run_quiet(cx, "insert.closeHeader", json!({}))),
            n if n >= 20 => table_act(me, cx, n - 20),
            _ => {}
        },
        _ => {}
    }
}

fn design(me: &mut Word, cx: &mut Cx<Word>, id: u32) {
    let mut d = me.d.design();
    match id {
        1..=4 => {
            let name = engine::TEMPLATES[id as usize - 1];
            d = d.with_template_defaults(if id == 1 { "" } else { name });
        }
        10 => d.cover = !d.cover,
        11 => d.toc = !d.toc,
        12 => d.header = !d.header,
        13 => d.page_numbers = !d.page_numbers,
        20 => d.paper = "a4".into(),
        21 => d.paper = "letter".into(),
        30 => {
            let m = view::margins_text(&d);
            let f = Form::new(t("plugin.word.design.margins"), t("lite.office.ok"), t("lite.office.cancel"))
                .text(t("plugin.word.design.margin.top"), &m[0], "")
                .text(t("plugin.word.design.margin.right"), &m[1], "")
                .text(t("plugin.word.design.margin.bottom"), &m[2], "")
                .text(t("plugin.word.design.margin.left"), &m[3], "");
            return me.sh.form(cx, f, tag::MARGINS);
        }
        31 => {
            let at = anchor(me, Act::Design);
            return me.sh.colors(cx, at, t("plugin.word.design.accentTheme"), t("lite.office.customColor"), hex(&d.accent), tag::ACCENT);
        }
        32 => {
            let f = Form::new(t("plugin.word.design.title"), t("lite.office.ok"), t("lite.office.cancel")).text(t("plugin.word.design.subtitle"), &d.subtitle, "").text(t("plugin.word.design.author"), &d.author, "").text(t("plugin.word.design.date"), &d.date, "");
            return me.sh.form(cx, f, tag::ABOUT);
        }
        _ => return,
    }
    set_design(me, cx, d);
}

fn set_design(me: &mut Word, cx: &mut Cx<Word>, mut d: Design) {
    if d.lang.is_empty() {
        d.lang = i18n::language().to_string();
    }
    if let Err(e) = d.validate_change(&me.d.design()) {
        return me.sh.say(cx, e.to_string(), true);
    }
    me.d.set_design(d);
    if me.preview.take().is_some() {
        me.toggle_preview(cx);
    }
    me.relayout(cx);
}

fn form(me: &mut Word, cx: &mut Cx<Word>, what: u32, f: &Form) {
    let mut d = me.d.design();
    match what {
        tag::MARGINS => {
            let v = |i: usize| f.value(i).trim().replace(',', ".").parse::<f32>().unwrap_or(f32::NAN);
            (d.margin_top, d.margin_right, d.margin_bottom, d.margin_left) = (v(0), v(1), v(2), v(3));
        }
        tag::ABOUT => (d.subtitle, d.author, d.date) = (f.value(0).trim().into(), f.value(1).trim().into(), f.value(2).trim().into()),
        _ => return,
    }
    set_design(me, cx, d);
}

fn color(me: &mut Word, cx: &mut Cx<Word>, what: u32, c: Option<[u8; 3]>) {
    match what {
        tag::INK => drop(me.run(cx, "format.color", json!({"color": c.map_or("auto".into(), code_of)}))),
        tag::HIGHLIGHT => {
            let name = c.and_then(|c| PENS.iter().find(|p| p.0 == c)).map_or("none", |p| p.1);
            me.run(cx, "format.highlight", json!({"color": name}));
        }
        tag::ACCENT => {
            let mut d = me.d.design();
            d.accent = c.map_or(String::new(), |c| format!("#{}", code_of(c)));
            set_design(me, cx, d);
        }
        _ => {}
    }
}

fn text(me: &mut Word, cx: &mut Cx<Word>, what: u32, s: String) {
    if s.is_empty() {
        return;
    }
    match what {
        tag::LINK if s != "https://" => {
            let url = if s.contains(':') { s } else { format!("https://{s}") };
            let mut p = json!({"url": url});
            if me.d.s.sel.is_collapsed() {
                p["text"] = Value::String(url.trim_start_matches("https://").to_string());
            }
            me.run(cx, "insert.link", p);
        }
        tag::FONT_NAME => drop(me.run(cx, "format.font", json!({"name": s}))),
        tag::FONT_SIZE => {
            if let Ok(n) = s.replace(',', ".").parse::<f32>() {
                me.run(cx, "format.size", json!({"size": n.clamp(1.0, 400.0)}));
            }
        }
        tag::INK_CODE => {
            if let Some(c) = hex(&s) {
                color(me, cx, tag::INK, Some(c));
            }
        }
        tag::ACCENT_CODE => {
            if let Some(c) = hex(&s) {
                color(me, cx, tag::ACCENT, Some(c));
            }
        }
        tag::COMMENT_NEW => {
            me.run(cx, "review.newComment", json!({"text": s}));
            if !me.comments_on && !me.nav.is_stacked() {
                me.toggle_pane(cx, Pane::Comments);
            }
        }
        tag::COMMENT_REPLY => drop(me.run(cx, "review.reply", json!({"id": me.about, "text": s}))),
        tag::COMMENT_EDIT => drop(me.run(cx, "review.editComment", json!({"id": me.about, "text": s}))),
        tag::AI_LANG => ask_ai(me, cx, 4, &s),
        tag::TITLE => {
            me.d.title = s;
            me.sync(cx);
        }
        _ => {}
    }
}

fn answer(me: &mut Word, cx: &mut Cx<Word>, what: u32, n: usize) {
    match (what, n) {
        (tag::CHANGED, 0) => me.save(cx),
        (tag::CHANGED, 1) => {
            if let Some(n) = me.next.take() {
                me.go_unsaved(cx, n);
            }
        }
        (tag::CHANGED, _) => me.next = None,
        (tag::LOST, 0) | (tag::DISK, 0) => {
            (me.pending, me.to_ask) = (None, None);
            me.save_as(cx)
        }
        (tag::LOST, 1) => {
            me.d.accepted = true;
            me.write_here(cx);
        }
        (tag::DISK, 1) => {
            me.d.mtime = None;
            me.save(cx);
        }
        (tag::LOST | tag::DISK, _) => (me.next, me.pending, me.to_ask) = (None, None, None),
        (tag::RECOVER, n) => {
            if me.recover.is_empty() {
                return;
            }
            let r = me.recover.remove(0);
            if n == 0 {
                me.restore(cx, r);
            } else {
                STORE.drop_recovered(&r);
                if let Some(r) = me.recover.first().cloned() {
                    offer_recovery(me, cx, &r);
                }
            }
        }
        (tag::DELETE, 0) => {
            if let Some(p) = me.d.path.clone() {
                match files::trash(&p) {
                    Ok(_) => {
                        STORE.forget(&p);
                        crate::notify_widgets();
                        me.new_document(cx, "blank");
                        go(me, cx, true);
                    }
                    Err(e) => me.sh.say(cx, format!("{}: {e}", t("plugin.word.toast.deleteFailed")), true),
                }
            }
        }
        _ => {}
    }
}

/// A file or a name was chosen.
fn chosen(me: &mut Word, cx: &mut Cx<Word>, what: u32, p: &Path) {
    match what {
        tag::OPEN => me.leave(cx, Next::Open(p.to_path_buf())),
        tag::SAVE_AS => {
            let f = Format::parse(&files::ext_of(p)).filter(|f| f.importable()).unwrap_or(Format::Odt);
            me.save_to(cx, p.to_path_buf(), f);
        }
        tag::EXPORT_TO => {
            let (snap, f, p) = (me.d.snap(), me.export, p.to_path_buf());
            me.sh.busy = Some(std::time::Instant::now());
            me.jobs.spawn(move || {
                let result = snap.export(f).and_then(|b| lite_core::paths::write_atomic(&p, &b).map_err(|e| e.to_string()));
                Answer::Exported { path: p, result }
            });
        }
        tag::PICTURE => {
            match std::fs::read(p) {
                Ok(b) => picture(me, cx, &b, &files::title_of(p)),
                Err(e) => me.sh.say(cx, format!("{}: {e}", t("plugin.word.toast.imageFailed")), true),
            }
        }
        _ => {}
    }
}

// ---------- Clipboard ----------

fn copy(me: &mut Word) {
    me.d.run("edit.copy", json!({}));
    let s = me.d.s.clipboard_text.clone();
    if let (Some(c), false) = (&mut me.sh.clip, s.is_empty()) {
        c.set(s);
    }
}

fn cut(me: &mut Word, cx: &mut Cx<Word>) {
    me.run(cx, "edit.cut", json!({}));
    let s = me.d.s.clipboard_text.clone();
    if let (Some(c), false) = (&mut me.sh.clip, s.is_empty()) {
        c.set(s);
    }
}

fn paste(me: &mut Word, cx: &mut Cx<Word>) {
    if let Some(s) = me.sh.clip.as_mut().and_then(|c| c.request()) {
        pasted(me, cx, s);
    }
}

/// Text from the clipboard: into the focused field, or into the document
/// (WordCraft pastes its own copy with its formatting when the text is the same).
pub fn pasted(me: &mut Word, cx: &mut Cx<Word>, s: String) {
    if me.find.what.focused || me.find.with.focused {
        let f = if me.find.what.focused { &mut me.find.what } else { &mut me.find.with };
        f.insert(s.lines().next().unwrap_or(""));
        return find(me, cx);
    }
    if me.preview.is_none() {
        me.run(cx, "edit.paste", json!({"text": s}));
    }
}

// ---------- Find ----------

fn open_find(me: &mut Word, cx: &mut Cx<Word>, replace: bool) {
    me.find.open = true;
    me.find.replace |= replace;
    let s = me.d.s.selected_text();
    if !s.is_empty() && s.len() < 100 && !s.contains('\n') {
        me.find.what.set(&s);
    }
    me.find.what.focused = true;
    me.relayout(cx);
    find(me, cx);
}

fn close_find(me: &mut Word, cx: &mut Cx<Word>) {
    me.find.open = false;
    me.find.what.focused = false;
    me.find.with.focused = false;
    me.d.s.find.query.clear();
    me.d.s.find.highlight = false;
    me.relayout(cx);
}

fn query(me: &Word) -> Value {
    json!({"text": me.find.what.text(), "matchCase": me.find.case, "wholeWord": me.find.word, "special": false})
}

/// Searches again: the count and the marks on the pages.
fn find(me: &mut Word, cx: &mut Cx<Word>) {
    let q = query(me);
    let sel = me.d.s.sel.clone();
    me.d.s.find.highlight = !me.find.what.is_empty();
    me.d.s.find.highlights = None;
    me.find.count = if me.find.what.is_empty() {
        me.d.s.find.query.clear();
        0
    } else {
        me.d.run("edit.find", q);
        me.d.s.find_highlights().len()
    };
    me.d.s.sel = sel;
    cx.mark_area(me.sh.id, me.lay_find);
    cx.mark_area(me.sh.id, me.lay_page);
    me.sync(cx);
}

fn find_step(me: &mut Word, cx: &mut Cx<Word>, back: bool) {
    if me.find.what.is_empty() {
        return;
    }
    let q = query(me);
    me.run(cx, if back { "edit.findPrevious" } else { "edit.findNext" }, q);
    cx.mark_area(me.sh.id, me.lay_page);
}

fn replace(me: &mut Word, cx: &mut Cx<Word>, all: bool) {
    if me.find.what.is_empty() {
        return;
    }
    let mut q = query(me);
    q["with"] = Value::String(me.find.with.text().to_string());
    if all {
        let n = me.find.count;
        me.run(cx, "edit.replaceAll", q);
        let msg = i18n::tp("plugin.word.find.replaced", n as i64, &[]);
        me.sh.say(cx, msg, false);
    } else {
        me.run(cx, "edit.replace", q);
    }
    find(me, cx);
}

// ---------- Pointer ----------

pub fn pointer(me: &mut Word, cx: &mut Cx<Word>, ev: Pointer) {
    match ev {
        Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
            if let Some(unit) = me.drag {
                return drag(me, cx, x, y, unit);
            }
            if me.rule_drag.is_some() {
                return rule::drag(me, cx, x, y);
            }
            let h = view::hit(me, x, y);
            if h != me.hover {
                let old = std::mem::replace(&mut me.hover, h);
                for h in [old, h].into_iter().flatten() {
                    cx.mark_area(me.sh.id, area_of(me, h));
                }
            }
        }
        Pointer::Leave => {
            if let Some(h) = me.hover.take() {
                cx.mark_area(me.sh.id, area_of(me, h));
            }
        }
        Pointer::Release { x, y, .. } => {
            if me.rule_drag.is_some() {
                rule::drag(me, cx, x, y);
                return rule::release(me, cx);
            }
            // A quick drag may end before its last motion was told.
            if let Some(unit) = me.drag.filter(|_| me.sh.moved(x, y)) {
                drag(me, cx, x, y, unit);
            }
            if me.drag.take().is_some() {
                me.sync(cx);
            }
        }
        Pointer::Scroll { dy } => scroll(me, cx, dy),
        Pointer::Press { button, x, y } => press(me, cx, button, x, y),
    }
}

/// What to repaint for a hover on `h`.
fn area_of(me: &Word, h: Hit) -> lite_ui::R {
    match h {
        Hit::Heading(i) => {
            let r = me.lay_outline;
            (r.0, r.1 + view::PANE_HEAD + i as f32 * view::ROW - me.outline_scroll.offset() - 1.0, r.2, view::ROW + 2.0)
        }
        Hit::Back => (me.sh.lay.body.0, me.sh.lay.body.1, 60.0, view::PANE_HEAD + 80.0),
        Hit::AddComment | Hit::Card(_) | Hit::Reply(_) | Hit::Resolve(_) | Hit::Edit(_) | Hit::Delete(_) => me.lay_comments,
        _ => me.lay_find,
    }
}

fn scroll(me: &mut Word, cx: &mut Cx<Word>, dy: f32) {
    let (x, y) = me.sh.pointer;
    let (ctrl, shift) = cx.modifiers();
    if view::on_page(me, x, y) {
        if ctrl {
            let z = me.view.zoom() / FULL * if dy < 0.0 { 1.1 } else { 1.0 / 1.1 };
            return me.set_zoom(cx, Some(z), Some((x, y)));
        }
        let moved = if shift { me.view.scroll_by(dy, 0.0) } else { me.view.scroll_by(0.0, dy) };
        if moved {
            me.view.mark_scrolled(cx, me.sh.id);
            me.scrolled(cx);
        }
    } else if lite_ui::inside(me.lay_outline, x, y) && (!me.nav.is_stacked() || me.nav.top() == Pane::Outline) {
        if me.outline_scroll.by(dy) {
            cx.mark_area(me.sh.id, me.lay_outline);
        }
    } else if lite_ui::inside(me.lay_comments, x, y) && me.comments_scroll.by(dy) {
        cx.mark_area(me.sh.id, me.lay_comments);
    }
}

fn press(me: &mut Word, cx: &mut Cx<Word>, button: u32, x: f32, y: f32) {
    let h = view::hit(me, x, y);
    let field = matches!(h, Some(Hit::What | Hit::With));
    if !field && (me.find.what.focused || me.find.with.focused) {
        me.find.what.focused = false;
        me.find.with.focused = false;
        cx.mark_area(me.sh.id, me.lay_find);
    }
    if let Some(h) = h {
        if button == BTN_LEFT {
            panel_press(me, cx, h, x);
        }
        return;
    }
    if button == BTN_LEFT && rule::press(me, cx, x, y, me.sh.clicks) {
        return;
    }
    if !view::on_page(me, x, y) || me.preview.is_some() {
        return;
    }
    let Some((page, px, py)) = me.view.at_near(x, y) else { return };
    let zone = me.lay.header_footer_zone(page, py).filter(|_| me.d.s.view.mode == wordcraft_layout::ViewMode::Print);
    if button == BTN_RIGHT {
        if let (Some((_, top)), false) = (zone, me.in_head) {
            me.head_page = page;
            let rows = vec![Entry::Item(Item::new(if top { 10 } else { 11 }, t(if top { "lite.office.editHeader" } else { "lite.office.editFooter" }), "ui/pencil"))];
            return me.sh.menu_at(cx, rows, (x, y), tag::CONTEXT);
        }
        // Inside the selection the menu is for it; elsewhere the caret comes along.
        if !me.marks.iter().any(|r| lite_ui::inside(*r, x, y)) {
            set_caret(me, cx, page, px, py, false);
        }
        return context_menu(me, cx, (x, y));
    }
    if button == BTN_MIDDLE || button != BTN_LEFT {
        return;
    }
    let (ctrl, shift) = cx.modifiers();
    if ctrl {
        if let Some(url) = link_at(me, page, px, py) {
            lite_core::open::later(url);
            return;
        }
    }
    // Twice above or below the text: the header or the footer there.
    if let (Some((_, top)), 2, false) = (zone, me.sh.clicks, me.in_head) {
        return edit_head(me, cx, page, top);
    }
    if me.in_head {
        match zone {
            Some((Some(s), _)) => {
                if let Some(p) = me.lay.hit(page, px, py, s) {
                    me.d.s.page_hint = page;
                    me.run_quiet(cx, "caret.set", json!({"pos": p, "extend": shift && me.d.s.sel.anchor.story == s}));
                    match me.sh.clicks {
                        2 => drop(me.run_quiet(cx, "select.word", json!({}))),
                        3 => drop(me.run_quiet(cx, "select.paragraph", json!({}))),
                        _ => {}
                    }
                    me.drag = Some(me.sh.clicks);
                }
                return;
            }
            Some((None, top)) => return edit_head(me, cx, page, top),
            // The text again, where it was clicked.
            None => drop(me.run_quiet(cx, "insert.closeHeader", json!({}))),
        }
    }
    // A click in the notes at the foot of a page edits them.
    let story = me.lay.story_at(page, px, py).filter(|s| matches!(s, wordcraft_doc::StoryRef::Part(id) if me.d.s.doc.parts.get(id).is_some_and(|p| matches!(p.kind, wordcraft_doc::PartKind::Footnote | wordcraft_doc::PartKind::Endnote)))).unwrap_or(wordcraft_doc::StoryRef::Body);
    if let Some(p) = me.lay.hit(page, px, py, story) {
        me.d.s.page_hint = page;
        me.run_quiet(cx, "caret.set", json!({"pos": p, "extend": shift}));
    }
    match me.sh.clicks {
        2 => drop(me.run_quiet(cx, "select.word", json!({}))),
        3 => drop(me.run_quiet(cx, "select.paragraph", json!({}))),
        _ => {}
    }
    me.drag = Some(me.sh.clicks);
}

/// The caret goes into the header (or the footer) of `page`, made when it has none.
fn edit_head(me: &mut Word, cx: &mut Cx<Word>, page: usize, top: bool) {
    me.d.s.page_hint = page;
    me.run(cx, if top { "insert.createHeader" } else { "insert.createFooter" }, json!({"page": page}));
}

/// Where a drop at `at` goes in the document, if it does something there.
pub fn drag_over(me: &mut Word, cx: &mut Cx<Word>, at: Option<(f32, f32)>) -> bool {
    let free = me.preview.is_none() && me.sh.popup.is_none() && !me.loading;
    let to = at.filter(|(x, y)| free && !me.sh.home && view::on_page(me, *x, *y)).and_then(|(x, y)| {
        let (page, px, py) = me.view.at_near(x, y)?;
        let story = if me.in_head { me.d.s.sel.focus.story } else { wordcraft_doc::StoryRef::Body };
        let pos = me.lay.hit(page, px, py, story)?;
        let c = me.lay.caret_on(&pos, page)?;
        let r = me.view.rect_to_screen(c.page, [c.x, c.top, c.x, c.top + c.height]);
        Some((pos, page, (r.0.round() - 1.0, r.1, 2.0, r.3)))
    });
    if to.as_ref().map(|t| t.2) != me.drop_at.as_ref().map(|t| t.2) {
        for t in [&me.drop_at, &to].into_iter().flatten() {
            me.mark_page(cx, t.2);
        }
    }
    me.drop_at = to;
    at.is_some() && free
}

/// Files let go over the window: pictures go into the page, a document opens.
pub fn dropped(me: &mut Word, cx: &mut Cx<Word>, at: (f32, f32), what: Dropped) {
    if me.sh.home {
        // On the start page there is no page to put a picture in.
        if let Dropped::Files(f) = what {
            if let Some(p) = f.into_iter().find(|p| crate::filter().matches(&p.to_string_lossy())) {
                me.leave(cx, Next::Open(p));
            }
        }
        return;
    }
    drag_over(me, cx, Some(at));
    let to = me.drop_at.clone();
    drag_over(me, cx, None);
    if let Some((pos, page, _)) = to {
        me.d.s.page_hint = page;
        me.run_quiet(cx, "caret.set", json!({"pos": pos, "extend": false}));
    }
    match what {
        Dropped::Picture(b) => picture(me, cx, &b, ""),
        Dropped::Files(f) => {
            for p in &f {
                if Filter::images().matches(&p.to_string_lossy()) {
                    chosen(me, cx, tag::PICTURE, p);
                }
            }
            if let Some(p) = f.iter().find(|p| crate::filter().matches(&p.to_string_lossy())) {
                me.leave(cx, Next::Open(p.clone()));
            }
        }
    }
}

fn picture(me: &mut Word, cx: &mut Cx<Word>, b: &[u8], name: &str) {
    match engine::picture_html(b, name, 100.0) {
        Ok(html) => {
            let data = html.split("base64,").nth(1).and_then(|s| s.split('"').next()).unwrap_or("").to_string();
            let width = html.split("width=\"").nth(1).and_then(|s| s.split('"').next()).and_then(|s| s.parse::<f32>().ok()).map(|w| w * 0.75);
            me.run(cx, "insert.picture", json!({"data": data, "width": width, "alt": name}));
        }
        Err(e) => me.sh.say(cx, format!("{}: {e}", t("plugin.word.toast.imageFailed")), true),
    }
}

fn set_caret(me: &mut Word, cx: &mut Cx<Word>, page: usize, x: f32, y: f32, extend: bool) {
    me.d.s.page_hint = page;
    me.run_quiet(cx, "caret.set", json!({"page": page, "x": x, "y": y, "extend": extend}));
}

fn drag(me: &mut Word, cx: &mut Cx<Word>, x: f32, y: f32, clicks: u8) {
    let Some((page, px, py)) = me.view.at_near(x, y) else { return };
    let v = me.lay_page;
    // Past the top or the bottom the pages scroll along.
    let dy = if y < v.1 + 12.0 { -40.0 } else if y > v.1 + v.3 - 12.0 { 40.0 } else { 0.0 };
    if dy != 0.0 && me.view.scroll_by(0.0, dy) {
        me.view.mark_scrolled(cx, me.sh.id);
    }
    let story = me.d.s.sel.anchor.story;
    let Some(p) = me.lay.hit(page, px, py, story) else { return };
    if clicks == 1 {
        if p != me.d.s.sel.focus {
            me.d.s.page_hint = page;
            me.run_quiet(cx, "caret.set", json!({"pos": p, "extend": true}));
        }
    } else {
        let (a, b) = me.d.s.sel.ordered();
        let unit = if clicks == 2 { "word" } else { "paragraph" };
        me.run_quiet(cx, "select.dragUnit", json!({"unit": unit, "pos": p, "start": a, "end": b}));
    }
}

/// The address of the link under a page point.
fn link_at(me: &Word, page: usize, x: f32, y: f32) -> Option<String> {
    let p = me.lay.hit(page, x, y, wordcraft_doc::StoryRef::Body)?;
    let para = me.d.s.doc.para_at(&p)?;
    let url = para.props_at(p.off).link.clone().or_else(|| para.props_at(p.off + 1).link.clone())?;
    let url = url.to_string();
    (url.starts_with("http://") || url.starts_with("https://") || url.starts_with("mailto:")).then_some(url)
}

/// To heading `i` of the outline.
pub fn go_heading(me: &mut Word, cx: &mut Cx<Word>, i: usize) {
    let Some((block, ..)) = me.outline.get(i).cloned() else { return };
    if me.nav.is_stacked() {
        me.nav.back();
        me.relayout(cx);
    }
    me.run_quiet(cx, "caret.set", json!({"pos": wordcraft_doc::Pos::body(block, 0)}));
    if let Some(c) = me.lay.caret_on(&me.d.s.sel.focus, 0) {
        me.view.go_to(c.page, (c.top - 24.0).max(0.0));
        cx.mark_area(me.sh.id, me.lay_page);
    }
}

fn panel_press(me: &mut Word, cx: &mut Cx<Word>, h: Hit, x: f32) {
    let field = |me: &Word, h: Hit| me.parts.iter().find(|p| p.1 == h).map(|p| p.0).unwrap_or_default();
    match h {
        Hit::Back => {
            me.nav.back();
            me.relayout(cx);
        }
        Hit::Heading(i) => go_heading(me, cx, i),
        Hit::AddComment => new_comment(me, cx),
        Hit::Card(id) => show_comment(me, cx, id),
        Hit::Reply(id) => {
            me.about = id;
            me.sh.prompt(cx, t("plugin.word.comments.reply"), "", t("lite.office.ok"), t("lite.office.cancel"), tag::COMMENT_REPLY);
        }
        Hit::Edit(id) => {
            me.about = id;
            let now = me.threads.iter().find(|th| th.head.id == id).map(|th| th.head.text.clone()).unwrap_or_default();
            me.sh.prompt(cx, t("plugin.word.comments.edit"), &now, t("lite.office.ok"), t("lite.office.cancel"), tag::COMMENT_EDIT);
        }
        Hit::Resolve(id) => {
            let on = me.threads.iter().any(|th| th.head.id == id && th.resolved);
            me.run_quiet(cx, "review.resolveComment", json!({"id": id, "resolved": !on}));
        }
        Hit::Delete(id) => drop(me.run_quiet(cx, "review.deleteComment", json!({"id": id}))),
        Hit::What | Hit::With => {
            me.find.what.focused = h == Hit::What;
            me.find.with.focused = h == Hit::With;
            let r = field(me, h);
            if h == Hit::What {
                let parts = field::search_parts(r, !me.find.what.is_empty());
                if parts.clear.is_some_and(|c| x >= c.0) {
                    me.find.what.set("");
                    return find(me, cx);
                }
                me.find.what.click(&me.sh.text, parts.field, x, 13.5);
            } else {
                me.find.with.click(&me.sh.text, r, x, 13.5);
            }
            cx.mark_area(me.sh.id, me.lay_find);
        }
        Hit::Case => {
            me.find.case = !me.find.case;
            find(me, cx);
        }
        Hit::WholeWord => {
            me.find.word = !me.find.word;
            find(me, cx);
        }
        Hit::Prev => find_step(me, cx, true),
        Hit::Next => find_step(me, cx, false),
        Hit::Replace => {
            me.find.replace = !me.find.replace;
            me.relayout(cx);
        }
        Hit::One => replace(me, cx, false),
        Hit::All => replace(me, cx, true),
        Hit::Close => close_find(me, cx),
    }
}

/// Comment `id` is the one looked at: its text is selected.
pub fn show_comment(me: &mut Word, cx: &mut Cx<Word>, id: u32) {
    me.comment = Some(id);
    select_comment(me, cx, id);
    cx.mark_area(me.sh.id, me.lay_comments);
}

/// Selects the text comment `id` is about and shows it.
fn select_comment(me: &mut Word, cx: &mut Cx<Word>, id: u32) {
    use wordcraft_doc::InlineObject;
    let root = me.d.s.doc.comments.get(&id).and_then(|c| c.parent).unwrap_or(id);
    let d = &me.d.s.doc;
    let (mut from, mut to) = (None, None);
    for path in d.para_paths_in(&d.start_of(wordcraft_doc::StoryRef::Body), &d.end_of(wordcraft_doc::StoryRef::Body)) {
        let Some(p) = d.para(wordcraft_doc::StoryRef::Body, &path) else { continue };
        let mut n = 0;
        for (off, _) in p.text.match_indices(wordcraft_doc::para::OBJ) {
            match p.objects.get(n) {
                Some(InlineObject::CommentStart { id, .. }) if *id == root => from = Some(wordcraft_doc::Pos::new(wordcraft_doc::StoryRef::Body, path.clone(), off + 3)),
                Some(InlineObject::CommentEnd { id, .. }) if *id == root => to = Some(wordcraft_doc::Pos::new(wordcraft_doc::StoryRef::Body, path.clone(), off)),
                _ => {}
            }
            n += 1;
        }
    }
    if let Some(a) = from {
        let b = to.unwrap_or_else(|| a.clone());
        me.run_quiet(cx, "select.range", json!({"anchor": a, "focus": b}));
    }
}

// ---------- Keys ----------

pub fn key(me: &mut Word, cx: &mut Cx<Word>, k: Key) {
    let letter = k.letter.map(|c| c.to_ascii_lowercase());
    if me.find.what.focused || me.find.with.focused {
        match k.code {
            code::ESC => return close_find(me, cx),
            code::ENTER | code::F3 if me.find.what.focused => return find_step(me, cx, k.shift),
            code::ENTER => return replace(me, cx, false),
            code::TAB if me.find.replace => {
                let w = me.find.what.focused;
                (me.find.what.focused, me.find.with.focused) = (!w, w);
                return cx.mark_area(me.sh.id, me.lay_find);
            }
            _ => {}
        }
        if k.ctrl && letter == Some('v') {
            return paste(me, cx);
        }
        let what = me.find.what.focused;
        let f = if what { &mut me.find.what } else { &mut me.find.with };
        match f.key(k) {
            FieldEvent::Changed if what => return find(me, cx),
            FieldEvent::Changed | FieldEvent::Moved => return cx.mark_area(me.sh.id, me.lay_find),
            _ => {}
        }
        if !k.ctrl {
            return;
        }
    }
    if k.ctrl && !k.alt {
        match letter {
            Some('p') if lite_core::print::available() => return act(me, cx, Act::Print),
            Some('s') if k.shift => return me.save_as(cx),
            Some('s') => return me.save(cx),
            Some('o') => return menu(me, cx, tag::DOCUMENTS, 2),
            Some('n') => return me.leave(cx, Next::New("blank")),
            Some('w') | Some('q') => return me.leave(cx, Next::Close),
            Some('f') => return open_find(me, cx, false),
            Some('h') => return open_find(me, cx, true),
            Some('0') => return me.set_zoom(cx, None, None),
            Some('=') | Some('+') => return me.set_zoom(cx, Some(me.view.zoom() / FULL * 1.1), None),
            Some('-') => return me.set_zoom(cx, Some(me.view.zoom() / FULL / 1.1), None),
            Some('p') => return me.toggle_preview(cx),
            _ => {}
        }
    }
    if me.preview.is_some() {
        let page = me.lay_page.3 * 0.9;
        let dy = match k.code {
            code::ESC => return me.toggle_preview(cx),
            code::PAGE_DOWN => page,
            code::PAGE_UP => -page,
            code::DOWN => 48.0,
            code::UP => -48.0,
            _ => return,
        };
        if me.view.scroll_by(0.0, dy) {
            me.view.mark_scrolled(cx, me.sh.id);
        }
        return;
    }
    let ext = doc::extend(k.shift);
    if k.ctrl && k.alt {
        match letter {
            Some('f') => act(me, cx, Act::Footnote),
            Some('d') => drop(me.run(cx, "references.endnote", json!({}))),
            Some('m') => new_comment(me, cx),
            Some('1') => drop(me.run(cx, "para.heading1", json!({}))),
            Some('2') => drop(me.run(cx, "para.heading2", json!({}))),
            Some('3') => drop(me.run(cx, "para.heading3", json!({}))),
            Some('0') => drop(me.run(cx, "para.normal", json!({}))),
            _ => typed(me, k),
        }
        return;
    }
    let cmd = match (k.code, k.ctrl) {
        (code::ESC, _) => {
            if me.find.open {
                return close_find(me, cx);
            }
            if me.nav.depth() > 0 {
                me.nav.back();
                return me.relayout(cx);
            }
            if !me.d.in_body() {
                return drop(me.run(cx, "insert.closeHeader", json!({})));
            }
            return drop(me.run(cx, "select.collapse", json!({})));
        }
        (code::LEFT, false) => "caret.left",
        (code::RIGHT, false) => "caret.right",
        (code::UP, false) => "caret.up",
        (code::DOWN, false) => "caret.down",
        (code::HOME, false) => "caret.home",
        (code::END, false) => "caret.end",
        (code::PAGE_UP, _) => "caret.pageUp",
        (code::PAGE_DOWN, _) => "caret.pageDown",
        (code::LEFT, true) => "caret.wordLeft",
        (code::RIGHT, true) => "caret.wordRight",
        (code::UP, true) => "caret.paraUp",
        (code::DOWN, true) => "caret.paraDown",
        (code::HOME, true) => "caret.docStart",
        (code::END, true) => "caret.docEnd",
        (code::BACKSPACE, false) => "text.backspace",
        (code::BACKSPACE, true) => "text.deleteWordBack",
        (code::DELETE, false) => "text.delete",
        (code::DELETE, true) => "text.deleteWordForward",
        (code::ENTER, true) => "text.pageBreak",
        (code::ENTER, false) if k.shift => "text.lineBreak",
        (code::ENTER, false) => "text.newParagraph",
        (code::TAB, _) if k.shift => "text.backTab",
        (code::TAB, _) => "text.tab",
        (code::F3, _) => return find_step(me, cx, k.shift),
        _ => "",
    };
    if !cmd.is_empty() {
        me.typed(cmd, if cmd.starts_with("caret.") { ext } else { json!({}) });
        return;
    }
    if k.ctrl {
        match letter {
            Some('b') => act(me, cx, Act::Bold),
            Some('i') => act(me, cx, Act::Italic),
            Some('u') => act(me, cx, Act::Underline),
            Some('k') => act(me, cx, Act::Link),
            Some('z') if k.shift => act(me, cx, Act::Redo),
            Some('z') => act(me, cx, Act::Undo),
            Some('y') => act(me, cx, Act::Redo),
            Some('a') => drop(me.run_quiet(cx, "select.all", json!({}))),
            Some('c') => copy(me),
            Some('x') => cut(me, cx),
            Some('v') => paste(me, cx),
            Some('l') => act(me, cx, Act::Left),
            Some('e') => act(me, cx, Act::Center),
            Some('r') => act(me, cx, Act::Right),
            Some('j') => act(me, cx, Act::Justify),
            _ => {}
        }
        return;
    }
    typed(me, k);
}

fn typed(me: &mut Word, k: Key) {
    // AltGr comes as Ctrl+Alt on some keymaps: the character decides.
    if let Some(c) = k.ch.filter(|c| !c.is_control()) {
        me.typed("text.insert", json!({"text": c.to_string()}));
    }
}

// ---------- Headless tests ----------

/// `debug ...` messages drive the window without a pointer.
pub fn debug(me: &mut Word, cx: &mut Cx<Word>, d: &str) {
    let (what, rest) = d.split_once(' ').unwrap_or((d, ""));
    match what {
        "type" => drop(me.run(cx, "text.insert", json!({"text": rest}))),
        // debug run <command> <json>
        "run" => {
            let (id, p) = rest.split_once(' ').unwrap_or((rest, "{}"));
            let v = me.run(cx, id, serde_json::from_str(p).unwrap_or(json!({})));
            eprintln!("{APP}: {id}: {v:?}");
        }
        "act" => {
            let all = [Act::Undo, Act::Preview, Act::Find, Act::Comments, Act::Outline, Act::Design, Act::Ai, Act::Export, Act::Save, Act::New, Act::Style, Act::Font, Act::Size, Act::Ink, Act::Highlight, Act::Table, Act::Image, Act::Link];
            if let Some(a) = all.into_iter().find(|a| format!("{a:?}").eq_ignore_ascii_case(rest)) {
                act(me, cx, a);
            }
        }
        "documents" => documents(me, cx),
        "home" => go(me, cx, rest != "off"),
        "tools" => {
            let look = me.look.clone();
            let tools = view::tools(&look, me);
            me.sh.tools.open_panel(&tools, (me.sh.w, me.sh.h));
            cx.mark(me.sh.id);
        }
        "find" => {
            open_find(me, cx, true);
            me.find.what.set(rest);
            find(me, cx);
        }
        "zoom" => me.set_zoom(cx, rest.parse::<f32>().ok().map(|z| z / 100.0), None),
        "scroll" => {
            me.view.scroll_by(0.0, rest.parse().unwrap_or(0.0));
            me.marks = view::marks(me);
            cx.mark_area(me.sh.id, me.lay_page);
        }
        "save" => chosen(me, cx, tag::SAVE_AS, Path::new(rest)),
        "export" => {
            me.export = Format::parse(&files::ext_of(Path::new(rest))).unwrap_or(Format::Pdf);
            chosen(me, cx, tag::EXPORT_TO, Path::new(rest));
        }
        "picture" => chosen(me, cx, tag::PICTURE, Path::new(rest)),
        "template" => {
            if let Some(x) = templates::TEMPLATES.iter().find(|x| x.id == rest) {
                me.new_document(cx, x.id);
            }
        }
        "design" => design(me, cx, rest.parse().unwrap_or(1)),
        "close" => {
            me.sh.popup = None;
            me.sh.close_menu();
            me.sh.tools.close_panel();
            cx.mark(me.sh.id);
        }
        "stats" => {
            let (g, p) = me.painter.held();
            eprintln!("{APP}: pages {} layout {:.1} ms, glyphs {} KB, pictures {} KB, dirty {}", me.lay.pages.len(), me.lay.ms, g / 1024, p / 1024, me.d.dirty());
        }
        "quit" => cx.quit(),
        _ => eprintln!("{APP}: unknown debug command {d:?}"),
    }
}
