//! The Edit view in the window: opens projects, carries the pointer and the
//! keys to the editor and does what it asks of the window.

use std::path::PathBuf;

use lite_capture_core::editor::{export, media, ops};
use lite_ui::app::{Cx, Pointer, BTN_LEFT};
use lite_ui::canvas::Canvas;
use lite_ui::compact::Action;
use lite_ui::dialog::DialogEvent;
use lite_ui::filechooser::{Event as ChooserEvent, FileChooser, Filter, Options};
use lite_ui::menu::ContextMenu;
use lite_ui::{i18n, theme, Weight, R};

use crate::editor::{At, Ed, EdChoose, Editor, Mods, Out};
use crate::{announce_file, home, Capturer, FormFor, Hit, MenuFor, View, APP, BAR};

/// A question for the assistant, as from the other apps.
fn ask_chat(q: &str) {
    let msg = format!("ask {q}");
    if !lite_ui::app::send("lite-chat", &msg) {
        crate::quiet(std::process::Command::new("lite-chat").arg(&msg));
    }
}

impl Capturer {
    /// The editor while its view shows.
    pub(crate) fn editing(&mut self) -> Option<&mut Editor> {
        self.editor.as_mut().filter(|_| self.view == View::Edit)
    }

    pub(crate) fn open_project(&mut self, cx: &mut Cx<Self>, id: &str) {
        if self.editor.as_ref().is_none_or(|e| e.id() != id) {
            // The old one lets the preview go before the new one takes it.
            self.editor = None;
            match Editor::open(&home(), id, self.wake.waker()) {
                Ok(e) => self.editor = Some(e),
                Err(e) => return self.toast(cx, e, true),
            }
        }
        self.show(cx, View::Edit);
        self.relayout(cx);
    }

    /// A new project with these files in a row.
    pub(crate) fn new_project(&mut self, cx: &mut Cx<Self>, title: Option<&str>, files: Vec<PathBuf>) {
        match ops::create(&home(), Some(title.unwrap_or(i18n::t("plugin.capture.library.untitled"))), &[]) {
            Ok(p) => {
                self.open_project(cx, &p.id);
                if let Some(e) = &mut self.editor {
                    e.import(files);
                }
                self.edited(cx);
            }
            Err(e) => self.toast(cx, e, true),
        }
    }

    /// Someone else changed the project `id`.
    pub(crate) fn project_changed(&mut self, cx: &mut Cx<Self>, id: &str) {
        if let Some(e) = self.editor.as_mut().filter(|e| e.id() == id) {
            if ops::load(&home(), id).is_err() {
                self.editor = None;
                self.relayout(cx);
            } else {
                e.refresh();
                self.edited(cx);
            }
        }
        if self.view == View::Library {
            self.load();
            self.relayout(cx);
        }
    }

    /// Does what the editor left for the window.
    pub(crate) fn edited(&mut self, cx: &mut Cx<Self>) {
        let Some(e) = &mut self.editor else { return };
        let list = std::mem::take(&mut e.out);
        let shows = self.view == View::Edit && self.win.is_some();
        let (mut all, mut panel, mut areas) = (false, false, Vec::<R>::new());
        for o in list {
            match o {
                Out::Area(r) => areas.push(r),
                Out::Panel => panel = true,
                Out::All => all = true,
                Out::Say(msg, error) => {
                    if self.win.is_some() {
                        self.toast(cx, msg, error);
                    } else {
                        crate::announce(i18n::t("plugin.capture.title"), &msg);
                    }
                }
                Out::Menu(entries, at, of) => {
                    let bounds = (self.w, self.h);
                    let m = match at {
                        At::Point(x, y) => ContextMenu::at(&self.text, entries, x, y, bounds),
                        At::Under(k) => {
                            let r = self.rect_of(Hit::Ed(k)).or(self.bar.area()).unwrap_or((0.0, BAR, 0.0, 0.0));
                            ContextMenu::open(&self.text, entries, r, bounds)
                        }
                    };
                    self.menu = Some((m, MenuFor::Ed(of)));
                    all = true;
                }
                Out::Form(of) => {
                    if let Some(e) = &self.editor {
                        self.form = Some((e.form(&of), FormFor::Edit(of)));
                    }
                    all = true;
                }
                Out::Choose(what) => self.choose(cx, what),
                Out::Chat(msg) => ask_chat(&msg),
                Out::Exported(f) => {
                    let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    let done = i18n::t("plugin.capture.export.done");
                    announce_file(done, &name, &f);
                    if self.win.is_some() {
                        self.toast(cx, format!("{done} \u{00b7} {name}"), false);
                    }
                }
            }
        }
        if shows {
            if all {
                self.relayout(cx);
            } else {
                if let (true, Some(e)) = (panel, &mut self.editor) {
                    e.lay_out_side(&self.text);
                    areas.push(e.side());
                }
                for r in areas {
                    if r.2 > 0.0 && r.3 > 0.0 {
                        self.mark(cx, r);
                    }
                }
            }
        } else if all && self.win.is_some() {
            self.relayout(cx);
        }
    }

    // ---------- the file chooser ----------

    fn choose(&mut self, cx: &mut Cx<Self>, what: EdChoose) {
        let t = i18n::t;
        let opts = match what {
            EdChoose::Import => Options::open(true).title(t("plugin.capture.editor.import")).filter(Filter::new(t("plugin.capture.editor.media"), &media::EXTENSIONS.concat())),
            EdChoose::Lut => Options::open(false).title("LUT").filter(Filter::new("LUT", &["cube"])),
        };
        let mut fc = FileChooser::open(opts);
        fc.layout(&self.text, self.w, self.h);
        self.menu = None;
        self.fx.reset();
        self.chooser = Some((fc, what));
        self.relayout(cx);
    }

    pub(crate) fn chooser_event(&mut self, cx: &mut Cx<Self>, ev: ChooserEvent) {
        match ev {
            ChooserEvent::None => {}
            ChooserEvent::Repaint(Some(r)) => self.mark(cx, r),
            ChooserEvent::Repaint(None) => {
                if let Some(id) = self.win {
                    cx.mark(id);
                }
            }
            ChooserEvent::Cancel => {
                self.chooser = None;
                self.relayout(cx);
            }
            ChooserEvent::Chosen(files) => {
                let Some((_, what)) = self.chooser.take() else { return };
                if let Some(e) = &mut self.editor {
                    e.picked(what, files);
                }
                self.relayout(cx);
                self.edited(cx);
            }
        }
    }

    // ---------- input ----------

    fn mods(cx: &Cx<Self>) -> Mods {
        let (ctrl, shift) = cx.modifiers();
        Mods { ctrl, shift, alt: cx.alt() }
    }

    pub(crate) fn press_editor(&mut self, cx: &mut Cx<Self>, k: Ed, x: f32, y: f32) {
        let mods = Self::mods(cx);
        if let Some(e) = &mut self.editor {
            e.hold(mods);
            e.press(k, x, y, &self.text);
        }
        self.edited(cx);
    }

    pub(crate) fn editor_context(&mut self, cx: &mut Cx<Self>, k: Ed, x: f32, y: f32) {
        if let Some(e) = &mut self.editor {
            e.context(k, x, y);
        }
        self.edited(cx);
    }

    pub(crate) fn editor_wheel(&mut self, cx: &mut Cx<Self>, dy: f32) {
        let (mods, (x, y)) = (Self::mods(cx), self.at);
        if let Some(e) = &mut self.editor {
            e.hold(mods);
            e.wheel(dy, x, y);
        }
        self.edited(cx);
    }

    /// The pointer while the editor holds something; true when it was for it.
    pub(crate) fn editor_drag(&mut self, cx: &mut Cx<Self>, ev: &Pointer) -> bool {
        if self.chooser.is_some() || self.form.is_some() || self.dialog.is_some() {
            return false;
        }
        let mods = Self::mods(cx);
        let Some(e) = self.editor.as_mut().filter(|e| self.view == View::Edit && e.dragging()) else { return false };
        e.hold(mods);
        match *ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => e.motion(x, y, &self.text),
            Pointer::Release { button: BTN_LEFT, x, y } => e.release(x, y),
            _ => return false,
        }
        self.edited(cx);
        true
    }

    // ---------- the bar ----------

    /// The editor's part of the bar.
    pub(crate) fn editor_actions(&self) -> Option<Vec<Action<'static, Hit>>> {
        let e = self.editor.as_ref().filter(|_| self.view == View::Edit)?;
        Some(e.actions().into_iter().map(|a| a.map(Hit::Ed)).collect())
    }

    pub(crate) fn paint_editor(&mut self, cv: &mut Canvas) {
        let Some(e) = &self.editor else {
            let r = (0.0, BAR, self.w, self.h - BAR);
            return self.empty.paint_in(cv, &mut self.text, r, "ui/scissors", i18n::t("plugin.capture.editor.empty"), i18n::t("plugin.capture.editor.emptyHint"));
        };
        let r = self.title_r;
        if r.2 > 0.0 && cv.visible(r.0, r.1, r.2, r.3) {
            lite_ui::widgets::highlight(cv, r, 8.0, 0.08, self.fx.get(Hit::Ed(Ed::Title)));
            self.text.draw_fit(cv, &e.title(), r.0 + 8.0, r.1 + 21.0, 14.0, Weight::Medium, theme::current().color("palette.text"), r.2 - 16.0);
        }
        let fx = &self.fx;
        e.paint(cv, &mut self.text, |k| fx.get(Hit::Ed(k)));
        e.paint_progress(cv, (0.0, BAR - 3.0, self.w, 3.0));
    }

    /// Nothing is left to do here once the window is closed.
    pub(crate) fn idle(&self) -> bool {
        !self.busy() && export::running() == 0
    }

    /// The window is gone: the editor stays only for a running export.
    pub(crate) fn leave_editor(&mut self) {
        self.chooser = None;
        if let Some(e) = &mut self.editor {
            e.blur();
            e.rest();
            if export::running() == 0 {
                self.editor = None;
            }
        }
    }

    pub(crate) fn form_done(&mut self, e: DialogEvent) {
        match e {
            DialogEvent::Cancel => self.form = None,
            DialogEvent::Submit => {
                let Some((f, FormFor::Edit(of))) = &mut self.form else { return };
                match self.editor.as_mut().map(|e| e.submit(of, f)) {
                    Some(Err(e)) => f.error = e,
                    _ => self.form = None,
                }
            }
            _ => {}
        }
    }

    /// `debug editor`: the editor's state for the tests.
    pub(crate) fn debug_editor(&self) {
        let v = self.editor.as_ref().map_or(serde_json::Value::Null, Editor::debug);
        eprintln!("editor-state {v}");
    }
}
