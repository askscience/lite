//! Pointer and keyboard: hit testing, the toolbar's actions, the menus
//! (edit, recent files, language, More), the dialogs and the shortcuts.

use std::time::Instant;

use lite_ui::app::{Cx, Pointer, BTN_LEFT, BTN_MIDDLE, BTN_RIGHT};
use lite_ui::code::{CodeEvent, Reveal};
use lite_ui::dialog::{DialogEvent, Prompt};
use lite_ui::field::{self, FieldEvent};
use lite_ui::geom::{inflate, inside};
use lite_ui::keys::code;
use lite_ui::menu::{Click, ContextMenu, Entry, Item};
use lite_ui::richtext;
use lite_ui::tabs::StripHit;
use lite_ui::chrome::{Spot, Title};
use lite_ui::{i18n, Key};
use lite_editor_core::store;

use crate::syntax::LANGS;
use crate::tab::Disk;
use crate::view::{self, HEADER};
use crate::{files, notify_widgets, t, Act, Ask, Dialog, Editor, Focus, Hit, MenuFor, FONT_DEFAULT, USER};

const FIELD_TEXT: f32 = 13.5;

// Context menu ids.
const C_UNDO: u32 = 1;
const C_REDO: u32 = 2;
const C_CUT: u32 = 3;
const C_COPY: u32 = 4;
const C_PASTE: u32 = 5;
const C_ALL: u32 = 6;
const C_COMMENT: u32 = 7;
const C_INDENT: u32 = 8;
const C_OUTDENT: u32 = 9;
const C_FIND: u32 = 10;
const C_GOTO: u32 = 11;
const C_WRAP: u32 = 12;
const C_PREVIEW: u32 = 13;
const C_SAVE: u32 = 14;
const C_SAVEAS: u32 = 15;
const C_CLOSE: u32 = 16;
const RECENT_CLEAR: u32 = 999;

/// What is under (x, y).
pub fn hit_at(ed: &Editor, x: f32, y: f32) -> Option<Hit> {
    if let Some((_, h)) = ed.lay.parts.iter().rev().find(|(r, _)| inside(*r, x, y)) {
        return Some(*h);
    }
    if let Some(s) = ed.strip.hit(x, y) {
        return Some(match s {
            StripHit::Tab(i) => Hit::Tab(i),
            StripHit::Close(i) => Hit::TabClose(i),
            StripHit::Add => Hit::TabAdd,
        });
    }
    for (r, k) in ed.bar.hits() {
        if inside(r, x, y) {
            return Some(k.map_or(Hit::More, Hit::Act));
        }
    }
    if ed.lay.lang.2 > 0.0 && inside(ed.lay.lang, x, y) {
        return Some(Hit::Lang);
    }
    if !ed.tabs.is_empty() && inside(ed.lay.edit, x, y) {
        return Some(Hit::Editor);
    }
    if inside(ed.lay.preview, x, y) {
        return Some(Hit::Preview);
    }
    (y < HEADER).then_some(Hit::Header)
}

fn hoverable(h: Hit) -> bool {
    !matches!(h, Hit::Editor | Hit::Preview | Hit::Header | Hit::Search | Hit::ReplField)
}

pub fn pointer(ed: &mut Editor, cx: &mut Cx<Editor>, ev: Pointer) {
    match ev {
        Pointer::Enter { x, y } | Pointer::Motion { x, y } | Pointer::Press { x, y, .. } | Pointer::Release { x, y, .. } => ed.pointer = (x, y),
        _ => {}
    }
    if let Some((fc, _)) = &mut ed.chooser {
        let e = fc.pointer(&ed.text, ev, cx.modifiers());
        return ed.chooser_event(cx, e);
    }
    if ed.dialog.is_some() {
        return dialog_pointer(ed, cx, ev);
    }
    if let Some(m) = &mut ed.lang_menu {
        match ev {
            Pointer::Motion { .. } => cx.mark(ed.id),
            Pointer::Scroll { dy, .. } => {
                if m.scroll(dy) {
                    cx.mark(ed.id);
                }
            }
            Pointer::Press { x, y, .. } => {
                let pick = (0..LANGS.len()).find(|&i| m.row_rect(i).is_some_and(|r| inside(r, x, y)));
                if m.contains(x, y) && pick.is_none() {
                    return;
                }
                ed.lang_menu = None;
                cx.mark(ed.id);
                if let Some(i) = pick {
                    menu_item(ed, cx, MenuFor::Lang, i as u32);
                }
            }
            _ => {}
        }
        return;
    }
    if let Some((m, _)) = &mut ed.menu {
        match ev {
            Pointer::Motion { x, y } => {
                if m.pointer(&ed.text, x, y) {
                    cx.mark(ed.id);
                }
                return;
            }
            Pointer::Press { x, y, .. } => {
                match m.click(&ed.text, x, y) {
                    Click::Item(id) => {
                        let (_, what) = ed.menu.take().expect("menu");
                        cx.mark(ed.id);
                        menu_item(ed, cx, what, id);
                    }
                    Click::Inside => {}
                    Click::Outside => {
                        ed.menu = None;
                        cx.mark(ed.id);
                    }
                }
                return;
            }
            Pointer::Scroll { .. } | Pointer::Release { .. } => return,
            _ => {}
        }
    }
    if ed.bar.menu_open() {
        match ev {
            Pointer::Motion { .. } => {
                cx.mark(ed.id);
                return;
            }
            Pointer::Press { x, y, .. } => {
                let acts = view::actions(ed);
                let row = ed.bar.menu_rows().find(|(r, _)| inside(*r, x, y)).map(|(_, i)| i);
                let inside_menu = ed.bar.menu_contains(x, y);
                ed.bar.close_menu();
                cx.mark(ed.id);
                if let Some(a) = row.and_then(|i| ed.bar.menu_action(&acts, i)) {
                    act(ed, cx, a);
                }
                if inside_menu || ed.bar.more.is_some_and(|r| inside(r, x, y)) {
                    return;
                }
                return;
            }
            Pointer::Scroll { .. } | Pointer::Release { .. } => return,
            _ => {}
        }
    }
    match ev {
        Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
            if let Some(tab) = ed.tabs.get_mut(ed.active) {
                if tab.view.dragging() {
                    if tab.view.drag(x, y, &ed.text) {
                        ed.mark_view(cx);
                    }
                    return;
                }
            }
            let h = hit_at(ed, x, y).filter(|h| hoverable(*h));
            for k in ed.fx.hover(h) {
                if let Some(r) = view::rect_of(ed, k) {
                    cx.mark_area(ed.id, inflate(r, 2.0));
                }
            }
        }
        Pointer::Leave => {
            for k in ed.fx.hover(None) {
                if let Some(r) = view::rect_of(ed, k) {
                    cx.mark_area(ed.id, inflate(r, 2.0));
                }
            }
        }
        Pointer::Release { .. } => {
            if let Some(tab) = ed.tabs.get_mut(ed.active) {
                if tab.view.dragging() {
                    tab.view.release();
                    ed.mark_view(cx);
                }
            }
        }
        Pointer::Scroll { dy } => {
            let (x, y) = ed.pointer;
            let (ctrl, shift) = cx.modifiers();
            if inside(ed.lay.preview, x, y) {
                if ed.preview.scroll.by(dy) {
                    cx.mark_area(ed.id, ed.lay.preview);
                }
            } else if inside(ed.lay.edit, x, y) {
                if ctrl {
                    let f = ed.prefs.font + if dy < 0.0 { 1.0 } else { -1.0 };
                    ed.set_font(cx, f);
                } else if let Some(tab) = ed.tabs.get_mut(ed.active) {
                    if tab.view.scroll_by(dy, shift) {
                        ed.mark_view(cx);
                    }
                }
            }
        }
        Pointer::Press { button, x, y } => press(ed, cx, button, x, y),
    }
}

fn press(ed: &mut Editor, cx: &mut Cx<Editor>, button: u32, x: f32, y: f32) {
    let h = hit_at(ed, x, y);
    if button == BTN_MIDDLE {
        if let Some(Hit::Tab(i)) = h {
            ed.close_tab(cx, i, false);
        }
        return;
    }
    if button == BTN_RIGHT {
        match h {
            Some(Hit::Editor) => {
                set_focus(ed, cx, Focus::Editor);
                if let Some(tab) = ed.tabs.get_mut(ed.active) {
                    let (a, b) = tab.view.selection();
                    let p = tab.view.pos_at(x, y, &ed.text);
                    let off = tab.view.buffer().offset(p);
                    if !(a < b && a <= off && off <= b) {
                        tab.view.press(x, y, false, &ed.text);
                        tab.view.release();
                    }
                }
                ed.mark_view(cx);
                let entries = context_entries(ed);
                open_menu(ed, cx, ContextMenu::at(&ed.text, entries, x, y, (ed.w, ed.h)), MenuFor::Context);
            }
            Some(Hit::Tab(i)) => {
                ed.activate(cx, i);
                let entries = context_entries(ed);
                open_menu(ed, cx, ContextMenu::at(&ed.text, entries, x, y, (ed.w, ed.h)), MenuFor::Context);
            }
            _ => {}
        }
        return;
    }
    if button != BTN_LEFT {
        return;
    }
    let Some(h) = h else { return };
    match h {
        Hit::Header => cx.begin_move(ed.id),
        Hit::Tab(i) => {
            set_focus(ed, cx, Focus::Editor);
            ed.activate(cx, i);
        }
        Hit::TabClose(i) => ed.close_tab(cx, i, false),
        Hit::TabAdd | Hit::New => ed.new_tab(cx),
        Hit::Open => ed.open_dialog(cx),
        Hit::Act(a) => act(ed, cx, a),
        Hit::More => {
            let acts = view::actions(ed);
            ed.bar.toggle_menu(&ed.text, &acts, (ed.w, ed.h));
            ed.fx.reset();
            cx.mark(ed.id);
        }
        Hit::Search => {
            set_focus(ed, cx, Focus::Find);
            let r = field::search_parts(rect(ed, Hit::Search), !ed.find.query.is_empty()).field;
            ed.find.query.click(&ed.text, r, x, FIELD_TEXT);
            ed.mark_find(cx);
        }
        Hit::SearchClear => {
            ed.find.query.set("");
            set_focus(ed, cx, Focus::Find);
            ed.run_find(false);
            ed.relayout(cx);
        }
        Hit::Case | Hit::Word | Hit::Regex => {
            let o = &mut ed.find.opts;
            match h {
                Hit::Case => o.case = !o.case,
                Hit::Word => o.word = !o.word,
                _ => o.regex = !o.regex,
            }
            ed.run_find(false);
            ed.mark_find(cx);
        }
        Hit::Prev => ed.step(cx, -1),
        Hit::Next => ed.step(cx, 1),
        Hit::ReplToggle => {
            ed.find.replace = !ed.find.replace;
            ed.focus = if ed.find.replace { Focus::Replace } else { Focus::Find };
            ed.relayout(cx);
        }
        Hit::FindClose => ed.close_find(cx),
        Hit::ReplField => {
            set_focus(ed, cx, Focus::Replace);
            let r = rect(ed, Hit::ReplField);
            ed.find.with.click(&ed.text, r, x, FIELD_TEXT);
            ed.mark_find(cx);
        }
        Hit::ReplOne => ed.replace_one(cx),
        Hit::ReplAll => ed.replace_all(cx),
        Hit::Reload => {
            if let Some(tab) = ed.tab() {
                let id = tab.id.clone();
                ed.ask(cx, lite_ui::dialog::Confirm::new(t("plugin.editor.confirm.discard").into(), t("plugin.editor.action.discard"), t("plugin.editor.action.cancel"), true), Ask::Discard(id));
            }
        }
        Hit::Keep => keep_mine(ed, cx),
        Hit::Lang => {
            let cur = ed.tab().map_or("plain", |t| t.lang());
            let items: Vec<String> = LANGS.iter().map(|l| l.name.to_string()).collect();
            let sel = LANGS.iter().position(|l| l.id == cur);
            ed.bar.close_menu();
            ed.fx.reset();
            ed.menu = None;
            ed.lang_menu = Some(lite_ui::menu::Menu::open(&ed.text, &items, sel, ed.lay.lang, (ed.w, ed.h)));
            cx.mark(ed.id);
        }
        Hit::Recent(i) => {
            if let Some(p) = ed.recent.get(i).cloned() {
                ed.open_path(cx, &p, None);
            }
        }
        Hit::Editor => {
            set_focus(ed, cx, Focus::Editor);
            let shift = cx.modifiers().1;
            if let Some(tab) = ed.tabs.get_mut(ed.active) {
                tab.view.press(x, y, shift, &ed.text);
            }
            ed.mark_view(cx);
        }
        Hit::Preview => {
            let p = ed.lay.preview;
            let lx = (p.0 + ((p.2 - ed.preview.lay.width).max(40.0) / 2.0).min(28.0)).round();
            let ly = p.1 + 20.0 - ed.preview.scroll.offset();
            if let Some(richtext::Hit::Link(i)) = richtext::hit(&ed.preview.lay, x - lx, y - ly) {
                if let Some(url) = ed.preview.doc.links.get(i as usize) {
                    open_link(url);
                }
            }
        }
    }
}

fn rect(ed: &Editor, h: Hit) -> lite_ui::R {
    view::rect_of(ed, h).unwrap_or((0.0, 0.0, 0.0, 0.0))
}

fn open_link(url: &str) {
    let lower = url.to_ascii_lowercase();
    if !["http://", "https://", "mailto:"].iter().any(|p| lower.starts_with(p)) {
        return;
    }
    let _ = std::process::Command::new("sh").args(["-c", "xdg-open \"$1\" >/dev/null 2>&1 &", "sh", url]).status();
}

fn set_focus(ed: &mut Editor, cx: &mut Cx<Editor>, f: Focus) {
    if ed.focus == f {
        return;
    }
    ed.focus = f;
    let on = ed.has_focus && f == Focus::Editor;
    if let Some(tab) = ed.tabs.get_mut(ed.active) {
        tab.view.focused = on;
        if let Some(r) = tab.view.line_rect(tab.view.cursor().line) {
            cx.mark_area(ed.id, r);
        }
    }
    if ed.lay.find.3 > 0.0 {
        cx.mark_area(ed.id, ed.lay.find);
    }
}

fn open_menu(ed: &mut Editor, cx: &mut Cx<Editor>, m: ContextMenu, what: MenuFor) {
    ed.bar.close_menu();
    ed.fx.reset();
    ed.lang_menu = None;
    ed.menu = Some((m, what));
    cx.mark(ed.id);
}

/// "Keep my version": the banner goes; the next save writes over the disk.
fn keep_mine(ed: &mut Editor, cx: &mut Cx<Editor>) {
    let home = ed.home.clone();
    if let Some(tab) = ed.tab_mut() {
        if let Some(p) = &tab.path {
            if let Some(m) = files::mtime(&files::abs_of(&home, p)) {
                tab.base_mtime = Some(m);
            }
        }
        tab.disk = Disk::Fine;
    }
    ed.schedule_sync();
    ed.relayout(cx);
}

/// Runs a toolbar action.
pub fn act(ed: &mut Editor, cx: &mut Cx<Editor>, a: Act) {
    let i = ed.active;
    match a {
        Act::Open => ed.open_dialog(cx),
        Act::Save => {
            ed.save(cx, i, false, false);
        }
        Act::SaveAs => {
            ed.save(cx, i, true, false);
        }
        Act::Recent => recent_menu(ed, cx),
        Act::Find => ed.open_find(cx, false),
        Act::Replace => ed.open_find(cx, true),
        Act::GoTo => go_to(ed, cx),
        Act::Wrap => {
            let on = !ed.prefs.wrap;
            ed.set_wrap(cx, on);
        }
        Act::Smaller => {
            let f = ed.prefs.font - 1.0;
            ed.set_font(cx, f);
        }
        Act::Bigger => {
            let f = ed.prefs.font + 1.0;
            ed.set_font(cx, f);
        }
        Act::Preview => ed.toggle_preview(cx),
        Act::New => ed.new_tab(cx),
        Act::SaveAll => ed.save_all(cx),
        Act::Reveal => {
            if let Some(p) = ed.tab().and_then(|t| t.path.clone()) {
                let abs = files::abs_of(&ed.home, &p);
                lite_core::bus::send_or_start("lite-files", &format!("open {}", abs.display()));
            }
        }
    }
}

fn recent_menu(ed: &mut Editor, cx: &mut Cx<Editor>) {
    ed.load_recent();
    let mut entries: Vec<Entry> = ed
        .recent
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let folder = files::folder_of(p);
            let label = format!("{}  \u{00b7}  {}", files::base_name(p), if folder.is_empty() { "~" } else { folder });
            Entry::Item(Item::new(i as u32, label, "ui/file"))
        })
        .collect();
    if entries.is_empty() {
        entries.push(Entry::Item(Item::new(0, t("plugin.editor.recent.empty"), "ui/history").disabled(true)));
    } else {
        entries.push(Entry::Separator);
        entries.push(Entry::Item(Item::new(RECENT_CLEAR, t("plugin.editor.recent.clear"), "ui/trash")));
    }
    let anchor = ed.bar.rect_of(Act::Recent).or(ed.bar.more).unwrap_or(ed.lay.bar);
    let m = ContextMenu::open(&ed.text, entries, anchor, (ed.w, ed.h));
    let list = ed.recent.clone();
    open_menu(ed, cx, m, MenuFor::Recent(list));
}

fn go_to(ed: &mut Editor, cx: &mut Cx<Editor>) {
    let Some(tab) = ed.tab() else { return };
    let n = tab.view.line_count().to_string();
    let cur = (tab.view.cursor().line + 1).to_string();
    let mut p = Prompt::new(i18n::tf("plugin.editor.prompt.goTo", &[("n", &n)]), &cur, t("plugin.editor.action.goTo"), t("plugin.editor.action.cancel"));
    p.layout(&ed.text, ed.w, ed.h);
    ed.menu = None;
    ed.dialog = Some(Dialog::GoTo(p));
    ed.fx.reset();
    cx.mark(ed.id);
}

/// "12" or "12:5" (LiteAura's `line[:col]`, a comma works too).
pub fn parse_go_to(s: &str) -> Option<(usize, usize)> {
    let s = s.trim();
    let (l, c) = match s.split_once([':', ',']) {
        Some((l, c)) => (l.trim(), Some(c.trim())),
        None => (s, None),
    };
    let line = l.parse().ok()?;
    let col = match c {
        Some(c) => c.parse().ok()?,
        None => 1,
    };
    Some((line, col))
}

pub fn context_entries(ed: &Editor) -> Vec<Entry> {
    let Some(tab) = ed.tab() else { return Vec::new() };
    let (a, b) = tab.view.selection();
    let sel = b > a;
    let item = |id, key: &'static str, icon| Entry::Item(Item::new(id, t(key), icon));
    let mut v = vec![
        Entry::Item(Item::new(C_UNDO, t("plugin.editor.ctx.undo"), "ui/undo").disabled(!tab.view.can_undo())),
        Entry::Item(Item::new(C_REDO, t("plugin.editor.ctx.redo"), "ui/redo").disabled(!tab.view.can_redo())),
        Entry::Separator,
        Entry::Item(Item::new(C_CUT, t("plugin.editor.ctx.cut"), "ui/scissors").disabled(!sel)),
        Entry::Item(Item::new(C_COPY, t("plugin.editor.ctx.copy"), "ui/copy").disabled(!sel)),
        item(C_PASTE, "plugin.editor.ctx.paste", "ui/clipboard"),
        item(C_ALL, "plugin.editor.ctx.selectAll", "ui/select-all"),
        Entry::Separator,
        Entry::Item(Item::new(C_COMMENT, t("plugin.editor.ctx.comment"), "ui/message-circle").disabled(tab.view.comment.is_none())),
        item(C_INDENT, "plugin.editor.ctx.indent", "ui/indent"),
        item(C_OUTDENT, "plugin.editor.ctx.outdent", "ui/outdent"),
        Entry::Separator,
        item(C_FIND, "plugin.editor.action.find", "ui/search"),
        item(C_GOTO, "plugin.editor.action.goTo", "ui/list-ordered"),
        Entry::Item(Item::new(C_WRAP, t("plugin.editor.action.wrap"), "ui/align-left").checked(ed.prefs.wrap)),
    ];
    if tab.lang() == "markdown" {
        v.push(Entry::Item(Item::new(C_PREVIEW, t("plugin.editor.action.preview"), "ui/eye").checked(ed.prefs.preview)));
    }
    v.push(Entry::Separator);
    v.push(item(C_SAVE, "plugin.editor.action.save", "ui/save"));
    v.push(item(C_SAVEAS, "plugin.editor.action.saveAs", "ui/download"));
    v.push(Entry::Item(Item { danger: true, ..Item::new(C_CLOSE, t("plugin.editor.ctx.closeTab"), "ui/close") }));
    v
}

fn menu_item(ed: &mut Editor, cx: &mut Cx<Editor>, what: MenuFor, id: u32) {
    match what {
        MenuFor::Recent(list) => {
            if id == RECENT_CLEAR {
                let _ = store::forget_recent(&ed.db, USER, None);
                ed.load_recent();
                notify_widgets();
                if ed.tabs.is_empty() {
                    ed.relayout(cx);
                }
            } else if let Some(p) = list.get(id as usize) {
                ed.open_path(cx, p, None);
            }
        }
        MenuFor::Lang => {
            if let Some(l) = LANGS.get(id as usize) {
                if let Some(tab) = ed.tabs.get_mut(ed.active) {
                    tab.set_lang(l.id, &ed.text);
                }
                ed.preview.stale();
                ed.schedule_sync();
                ed.relayout(cx);
            }
        }
        MenuFor::Context => context_action(ed, cx, id),
    }
}

/// Whether a row of the text's menu is none of the toolbar's actions.
pub fn context_only(id: u32) -> bool {
    matches!(id, C_UNDO | C_REDO | C_CUT | C_COPY | C_PASTE | C_ALL | C_COMMENT | C_INDENT | C_OUTDENT | C_CLOSE)
}

/// Its place in the top bar's menus.
pub fn context_spot(id: u32) -> Spot {
    let edit = Spot::new(Title::Edit);
    match id {
        C_UNDO => edit.keys("Ctrl+Z").line(),
        C_REDO => edit.keys("Ctrl+Shift+Z"),
        C_CUT => edit.keys("Ctrl+X").line(),
        C_COPY => edit.keys("Ctrl+C"),
        C_PASTE => edit.keys("Ctrl+V"),
        C_ALL => edit.keys("Ctrl+A"),
        C_COMMENT => edit.keys("Ctrl+/").line(),
        C_CLOSE => Spot::new(Title::File).keys("Ctrl+W").line(),
        _ => edit,
    }
}

pub fn context_action(ed: &mut Editor, cx: &mut Cx<Editor>, id: u32) {
    let i = ed.active;
    if i >= ed.tabs.len() {
        return;
    }
    let changed = match id {
        C_UNDO => ed.tabs[i].view.undo(&ed.text),
        C_REDO => ed.tabs[i].view.redo(&ed.text),
        C_CUT | C_COPY => {
            let tab = &mut ed.tabs[i];
            let sel = tab.view.selected_text();
            if id == C_CUT && sel.is_some() {
                let (a, b) = tab.view.selection();
                tab.view.replace_range(a, b, "", Some((a, a)), &ed.text);
            }
            if let Some(s) = sel {
                ed.set_clipboard(s);
            }
            id == C_CUT
        }
        C_PASTE => {
            ed.focus = Focus::Editor;
            ed.paste(cx);
            false
        }
        C_ALL => {
            ed.tabs[i].view.select_all(&ed.text);
            false
        }
        C_COMMENT => ed.tabs[i].view.toggle_comment(&ed.text),
        C_INDENT => ed.tabs[i].view.indent(&ed.text),
        C_OUTDENT => ed.tabs[i].view.outdent(&ed.text),
        C_FIND => {
            ed.open_find(cx, false);
            false
        }
        C_GOTO => {
            go_to(ed, cx);
            false
        }
        C_WRAP => {
            let on = !ed.prefs.wrap;
            ed.set_wrap(cx, on);
            false
        }
        C_PREVIEW => {
            ed.toggle_preview(cx);
            false
        }
        C_SAVE => {
            ed.save(cx, i, false, false);
            false
        }
        C_SAVEAS => {
            ed.save(cx, i, true, false);
            false
        }
        C_CLOSE => {
            ed.close_tab(cx, i, false);
            false
        }
        _ => false,
    };
    if changed {
        ed.after_edit(cx);
    }
    ed.mark_view(cx);
}

fn dialog_pointer(ed: &mut Editor, cx: &mut Cx<Editor>, ev: Pointer) {
    match ev {
        Pointer::Motion { .. } => cx.mark(ed.id),
        Pointer::Press { x, y, .. } => {
            let e = match &mut ed.dialog {
                Some(Dialog::Confirm(c, _)) => {
                    if inside(c.ok_r, x, y) {
                        DialogEvent::Submit
                    } else if inside(c.cancel_r, x, y) || !inside(c.card, x, y) {
                        DialogEvent::Cancel
                    } else {
                        DialogEvent::None
                    }
                }
                Some(Dialog::GoTo(p)) => {
                    if inside(p.card, x, y) {
                        p.press(&ed.text, x, y)
                    } else {
                        DialogEvent::Cancel
                    }
                }
                None => DialogEvent::None,
            };
            dialog_event(ed, cx, e);
        }
        _ => {}
    }
}

fn dialog_event(ed: &mut Editor, cx: &mut Cx<Editor>, e: DialogEvent) {
    match e {
        DialogEvent::None | DialogEvent::Changed => cx.mark(ed.id),
        DialogEvent::Cancel => {
            ed.dialog = None;
            cx.mark(ed.id);
        }
        DialogEvent::Submit => {
            let Some(d) = ed.dialog.take() else { return };
            cx.mark(ed.id);
            match d {
                Dialog::GoTo(p) => {
                    if let (Some((l, c)), Some(tab)) = (parse_go_to(p.value()), ed.tabs.get_mut(ed.active)) {
                        tab.view.go_to_line(l, c, false, &ed.text);
                        ed.focus = Focus::Editor;
                        ed.mark_view(cx);
                    }
                }
                Dialog::Confirm(_, ask) => match ask {
                    Ask::CloseTab(id) => {
                        if let Some(i) = ed.tabs.iter().position(|t| t.id == id) {
                            ed.close_tab(cx, i, true);
                        }
                    }
                    Ask::Discard(id) => {
                        if let Some(i) = ed.tabs.iter().position(|t| t.id == id) {
                            let home = ed.home.clone();
                            let tab = &mut ed.tabs[i];
                            if let Some(f) = tab.path.as_deref().and_then(|p| files::read(&files::abs_of(&home, p)).ok()) {
                                tab.view.reload(&f.decoded.content, &ed.text);
                                tab.view.mark_saved();
                                tab.hl.reset();
                                tab.eol = f.decoded.eol;
                                tab.encoding = f.decoded.encoding;
                                tab.base_mtime = Some(f.mtime);
                                tab.disk = Disk::Fine;
                            }
                            ed.schedule_sync();
                            ed.relayout(cx);
                        }
                    }
                    Ask::SaveChanged(id) => {
                        if let Some(i) = ed.tabs.iter().position(|t| t.id == id) {
                            ed.save(cx, i, false, true);
                        }
                    }
                    Ask::CloseWindow => ed.close_window(cx, true),
                },
            }
        }
    }
}

// ---------- keyboard ----------

pub fn key(ed: &mut Editor, cx: &mut Cx<Editor>, k: Key) {
    if let Some((fc, _)) = &mut ed.chooser {
        let e = fc.key(k);
        return ed.chooser_event(cx, e);
    }
    if ed.dialog.is_some() {
        let e = match &mut ed.dialog {
            Some(Dialog::GoTo(p)) => {
                if k.ctrl && k.letter == Some('v') {
                    ed.paste(cx);
                    return;
                }
                p.key(k)
            }
            Some(Dialog::Confirm(..)) => match k.code {
                code::ESC => DialogEvent::Cancel,
                code::ENTER => DialogEvent::Submit,
                _ => DialogEvent::None,
            },
            None => DialogEvent::None,
        };
        return dialog_event(ed, cx, e);
    }
    if ed.menu.is_some() || ed.lang_menu.is_some() {
        if k.code == code::ESC {
            ed.menu = None;
            ed.lang_menu = None;
            cx.mark(ed.id);
        }
        return;
    }
    if ed.bar.menu_open() {
        if k.code == code::ESC {
            ed.bar.close_menu();
            cx.mark(ed.id);
        }
        return;
    }
    if shortcut(ed, cx, &k) {
        return;
    }
    match ed.focus {
        Focus::Find | Focus::Replace if ed.find.open => field_key(ed, cx, k),
        _ => editor_key(ed, cx, k),
    }
}

/// LiteAura's `onShortcut`, and the desktop's tab keys.
fn shortcut(ed: &mut Editor, cx: &mut Cx<Editor>, k: &Key) -> bool {
    let letter = k.letter.map(|c| c.to_ascii_lowercase());
    let i = ed.active;
    if k.ctrl && !k.alt {
        match (letter, k.ch) {
            (Some('s'), _) if k.shift => {
                ed.save(cx, i, true, false);
            }
            (Some('s'), _) => {
                ed.save(cx, i, false, false);
            }
            (Some('o'), _) => ed.open_dialog(cx),
            (Some('f'), _) => ed.open_find(cx, false),
            (Some('h'), _) => ed.open_find(cx, true),
            (Some('g'), _) => go_to(ed, cx),
            (Some('n'), _) => ed.new_tab(cx),
            (Some('w'), _) => ed.close_tab(cx, i, false),
            (Some('m'), _) if k.shift => ed.toggle_preview(cx),
            (_, Some('=' | '+')) => {
                let f = ed.prefs.font + 1.0;
                ed.set_font(cx, f);
            }
            (_, Some('-')) => {
                let f = ed.prefs.font - 1.0;
                ed.set_font(cx, f);
            }
            (_, Some('0')) => ed.set_font(cx, FONT_DEFAULT),
            _ if k.code == code::TAB && !ed.tabs.is_empty() => {
                let n = ed.tabs.len();
                let j = if k.shift { (i + n - 1) % n } else { (i + 1) % n };
                ed.activate(cx, j);
            }
            _ => return false,
        }
        return true;
    }
    if k.alt && !k.ctrl && letter == Some('z') {
        let on = !ed.prefs.wrap;
        ed.set_wrap(cx, on);
        return true;
    }
    if k.code == code::F3 {
        ed.step(cx, if k.shift { -1 } else { 1 });
        return true;
    }
    if k.code == code::ESC && ed.find.open {
        ed.close_find(cx);
        return true;
    }
    false
}

fn field_key(ed: &mut Editor, cx: &mut Cx<Editor>, k: Key) {
    let replace = ed.focus == Focus::Replace;
    if k.code == code::TAB {
        if ed.find.replace {
            ed.focus = if replace { Focus::Find } else { Focus::Replace };
            ed.mark_find(cx);
        }
        return;
    }
    if k.ctrl && k.letter == Some('v') {
        ed.paste(cx);
        return;
    }
    if k.ctrl && k.letter == Some('a') {
        return;
    }
    if k.code == code::ENTER {
        if replace {
            if k.ctrl {
                ed.replace_all(cx);
            } else {
                ed.replace_one(cx);
            }
        } else if k.ctrl && ed.find.replace {
            ed.replace_all(cx);
        } else {
            ed.step(cx, if k.shift { -1 } else { 1 });
        }
        return;
    }
    let f = if replace { &mut ed.find.with } else { &mut ed.find.query };
    let e = f.key(k);
    if e == FieldEvent::Changed && !replace {
        let big = ed.tab().is_some_and(|t| t.view.buffer().len() > 500_000);
        ed.find_due = Some(Instant::now() + std::time::Duration::from_millis(if big { 300 } else { 80 }));
        // The clear button comes and goes with the text.
        ed.relayout(cx);
    }
    if e != FieldEvent::Ignored {
        ed.mark_find(cx);
    }
}

fn editor_key(ed: &mut Editor, cx: &mut Cx<Editor>, k: Key) {
    let Some(tab) = ed.tabs.get_mut(ed.active) else { return };
    if k.code == code::ESC {
        return;
    }
    let e = tab.view.key(k, &ed.text);
    match e {
        CodeEvent::Changed => ed.after_edit(cx),
        CodeEvent::Moved => ed.mark_view(cx),
        CodeEvent::Copy(s) => ed.set_clipboard(s),
        CodeEvent::Cut(s) => {
            ed.set_clipboard(s);
            ed.after_edit(cx);
        }
        CodeEvent::Paste => {
            ed.focus = Focus::Editor;
            ed.paste(cx);
        }
        CodeEvent::Ignored => {}
    }
}

// ---------- screenshots and measurements ----------

/// `debug …` messages: put the window in a state to look at (tests,
/// screenshots) or time keystrokes.
pub fn debug(ed: &mut Editor, cx: &mut Cx<Editor>, d: &str) {
    let (cmd, arg) = d.split_once(' ').unwrap_or((d, ""));
    match cmd {
        "find" => {
            ed.find.query.set(arg);
            ed.open_find(cx, false);
        }
        "replace" => {
            ed.find.query.set(arg);
            ed.open_find(cx, true);
        }
        "ctx" => {
            let (x, y) = (ed.lay.edit.0 + ed.lay.edit.2 / 2.0, ed.lay.edit.1 + 60.0);
            let entries = context_entries(ed);
            open_menu(ed, cx, ContextMenu::at(&ed.text, entries, x, y, (ed.w, ed.h)), MenuFor::Context);
        }
        "recent" => recent_menu(ed, cx),
        "lang" => press(ed, cx, BTN_LEFT, ed.lay.lang.0 + 4.0, ed.lay.lang.1 + 4.0),
        "goto" => go_to(ed, cx),
        "more" => {
            let acts = view::actions(ed);
            ed.bar.toggle_menu(&ed.text, &acts, (ed.w, ed.h));
            cx.mark(ed.id);
        }
        "line" => {
            if let (Some((l, c)), Some(tab)) = (parse_go_to(arg), ed.tabs.get_mut(ed.active)) {
                tab.view.go_to_line(l, c, false, &ed.text);
                ed.mark_view(cx);
            }
        }
        "select" => {
            let mut it = arg.split_whitespace().filter_map(|s| s.parse::<usize>().ok());
            if let (Some(a), Some(b), Some(tab)) = (it.next(), it.next(), ed.tabs.get_mut(ed.active)) {
                tab.view.select(a, b, Reveal::Center, &ed.text);
                ed.mark_view(cx);
            }
        }
        "type" => {
            if let Some(tab) = ed.tabs.get_mut(ed.active) {
                if tab.view.insert(&arg.replace("\\n", "\n"), &ed.text) {
                    ed.after_edit(cx);
                }
            }
        }
        "banner" => {
            if let Some(tab) = ed.tab_mut() {
                tab.disk = if arg == "deleted" { Disk::Deleted } else { Disk::Changed };
            }
            ed.relayout(cx);
        }
        "close" => {
            let i = ed.active;
            ed.close_tab(cx, i, false);
        }
        "closeall" => {
            ed.tabs.clear();
            ed.active = 0;
            ed.load_recent();
            ed.watch_folders();
            ed.schedule_sync();
            ed.relayout(cx);
        }
        "wrap" => ed.set_wrap(cx, arg != "off"),
        "preview" => ed.toggle_preview(cx),
        "focus" => {
            ed.has_focus = arg != "off";
            ed.relayout(cx);
        }
        "save" => {
            let i = ed.active;
            ed.save(cx, i, arg == "as", false);
        }
        "open" => ed.open_dialog(cx),
        "keys" => bench_keys(ed, cx, arg.parse().unwrap_or(200)),
        _ => {}
    }
}

/// Types `n` characters through the key path, each followed by the paint it
/// would cost, and prints the time per keystroke (the window's own work:
/// editing, colours and the damaged rows painted).
fn bench_keys(ed: &mut Editor, cx: &mut Cx<Editor>, n: usize) {
    let (w, h) = (ed.w.max(1.0) as u32, ed.h.max(1.0) as u32);
    let mut times = Vec::with_capacity(n);
    for i in 0..n {
        let ch = if i % 10 == 9 { ' ' } else { (b'a' + (i % 26) as u8) as char };
        let k = Key { code: 0, ch: Some(ch), letter: ch.is_ascii_alphabetic().then_some(ch), ctrl: false, shift: false, alt: false };
        let t0 = Instant::now();
        editor_key(ed, cx, k);
        let d = ed.tabs.get_mut(ed.active).and_then(|t| t.view.take_damage()).unwrap_or(ed.lay.edit);
        let (dx, dy) = (d.0.max(0.0).floor() as u32, d.1.max(0.0).floor() as u32);
        let (dw, dh) = ((d.2.ceil() as u32).clamp(1, w - dx.min(w - 1)), (d.3.ceil() as u32).clamp(1, h - dy.min(h - 1)));
        if let Some(mut pm) = lite_ui::tiny_skia::Pixmap::new(dw, dh) {
            let mut cv = lite_ui::Canvas::new(pm.as_mut(), dx, dy, w, h);
            view::paint(ed, &mut cv);
        }
        times.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    times.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let avg = times.iter().sum::<f64>() / times.len().max(1) as f64;
    let p95 = times.get(times.len() * 95 / 100).copied().unwrap_or(0.0);
    let max = times.last().copied().unwrap_or(0.0);
    let lines = ed.tab().map_or(0, |t| t.view.line_count());
    eprintln!("{}: keys {n} on {lines} lines: avg {avg:.3} ms, p95 {p95:.3} ms, max {max:.3} ms", crate::APP);
    cx.mark(ed.id);
}
