//! Going live: the destinations in the side panel, their dialog, and how they do
//! while a stream runs.

use lite_capture_core::destinations::{Destination, Input, Store};
use lite_capture_core::live::{Link, LinkState};
use lite_capture_core::platforms::PLATFORMS;
use lite_ui::app::Cx;
use lite_ui::button::{Button, ButtonKind};
use lite_ui::column::{Column, Ink};
use lite_ui::dialog::{Confirm, DialogEvent, Form, FormPart};
use lite_ui::{i18n, Text};

use crate::{icons, size_label, Ask, Capturer, FormFor, Hit, PickFor};

/// The fields of the dialog.
const PLATFORM: usize = 0;
const NAME: usize = 1;
const SERVER: usize = 2;
const KEY: usize = 3;
/// Room for the two tools of a row.
const TOOLS: f32 = 74.0;

/// Where the destinations are kept.
pub fn store() -> Store {
    Store::open(&lite_core::paths::data_dir("capture"))
}

/// The destinations' group of the side panel.
pub fn lay_out(c: &mut Column<Hit>, t: &Text, list: &[Destination], also_record: bool) {
    c.heading(i18n::t("plugin.capture.live.label"));
    if list.is_empty() {
        c.para(t, i18n::t("plugin.capture.live.empty"), Ink::Muted);
    }
    for (i, d) in list.iter().enumerate().take(u8::MAX as usize) {
        let i = i as u8;
        let hint = if d.has_key() { d.hint.as_str() } else { i18n::t("plugin.capture.live.noKey") };
        let (top, right) = (c.top(), c.width());
        c.keep(TOOLS);
        c.toggle(t, &d.name, hint, d.on, Hit::Dest(i));
        c.keep(0.0);
        let (x, y) = (lite_ui::column::PAD + right, (top + c.top() - 4.0) / 2.0);
        c.tool_at(x - 53.0, y, "ui/pencil", false, Hit::DestEdit(i));
        c.tool_at(x - 17.0, y, "ui/trash", false, Hit::DestRemove(i));
    }
    c.wide_button(Button::new(i18n::t("plugin.capture.live.add"), ButtonKind::Secondary).icon(icons::plus), Hit::DestAdd);
    c.toggle(t, i18n::t("plugin.capture.live.alsoRecord"), "", also_record, Hit::AlsoRecord);
}

/// How the destinations of a running stream do.
pub fn lay_out_links(c: &mut Column<Hit>, links: &[Link]) {
    c.heading(i18n::t("plugin.capture.live.label"));
    for l in links {
        let mut sub = match (l.state, &l.error) {
            (LinkState::Waiting, Some(e)) => e.clone(),
            (LinkState::Live, _) => size_label(l.sent),
            _ => "\u{2026}".into(),
        };
        if l.dropped > 0 {
            sub = format!("{sub} \u{00b7} {}", i18n::tf("plugin.capture.stats.dropped", &[("n", &l.dropped.to_string())]));
        }
        c.row_full("ui/broadcast", &l.name, &sub, false, l.state == LinkState::Live, None, None);
    }
}

/// The names of a stream's destinations, in one line.
pub fn names(links: &[Link]) -> String {
    links.iter().map(|l| l.name.as_str()).collect::<Vec<_>>().join(", ")
}

impl Capturer {
    /// Starts to stream to the destinations that are turned on.
    pub(crate) fn go_live(&mut self, cx: &mut Cx<Self>) {
        let ids: Vec<String> = self.dests.list.iter().filter(|d| d.on).map(|d| d.id.clone()).collect();
        let p = self.prefs.clone();
        let keep = p.also_record;
        self.start_live(cx, p, None, ids, keep);
    }

    /// The same for the destinations `ids`; `keep`: also a recording.
    pub(crate) fn start_live(&mut self, cx: &mut Cx<Self>, p: crate::Prefs, window: Option<String>, ids: Vec<String>, keep: bool) {
        if self.busy() {
            return;
        }
        if ids.is_empty() {
            if self.side.reveal(Hit::DestAdd) {
                self.relayout(cx);
            }
            return self.toast(cx, i18n::t("plugin.capture.toast.noDestination").into(), true);
        }
        match self.dests.addresses(&ids) {
            Ok((to, kbps)) => {
                self.going = Some((to, kbps, keep));
                self.start(cx, p, window, PickFor::Live);
            }
            Err(e) => self.toast(cx, e.to_string(), true),
        }
    }

    pub(crate) fn edit_destination(&mut self, cx: &mut Cx<Self>, i: Option<usize>) {
        let t = i18n::t;
        let d = i.and_then(|i| self.dests.list.get(i));
        let title = if d.is_some() { t("plugin.capture.live.editTitle") } else { t("plugin.capture.live.addTitle") };
        let of = d.and_then(|d| PLATFORMS.iter().position(|p| p.id == d.platform)).unwrap_or(0);
        let all: Vec<&str> = PLATFORMS.iter().map(|p| p.name).collect();
        let hint = d.map_or("", |d| d.hint.as_str());
        let mut f = Form::new(title, t("plugin.capture.save"), t("plugin.capture.cancel"))
            .choice(t("plugin.capture.live.platform"), &all, of)
            .text(t("plugin.capture.live.name"), d.map_or("", |d| d.name.as_str()), "")
            .text(t("plugin.capture.live.server"), d.map_or("", |d| d.server.as_str()), "")
            .password(t("plugin.capture.live.key"), hint);
        // With a destination there, only its key is likely to change.
        f.set_focus(Some(if d.is_some() { KEY } else { NAME }));
        self.form = Some((f, FormFor::Dest(d.map(|d| d.id.clone()))));
        self.form_help();
        self.relayout(cx);
    }

    /// The help under the server follows the platform.
    fn form_help(&mut self) {
        let Some((f, FormFor::Dest(_))) = &mut self.form else { return };
        let p = &PLATFORMS[f.chosen(PLATFORM).min(PLATFORMS.len() - 1)];
        f.fields[SERVER].hint = if p.server.is_empty() {
            i18n::t("plugin.capture.live.helpBoth").into()
        } else {
            format!("{} {}", p.server, i18n::t("plugin.capture.live.helpServer"))
        };
    }

    pub(crate) fn form_event(&mut self, cx: &mut Cx<Self>, e: DialogEvent) {
        match e {
            e if matches!(self.form, Some((_, FormFor::Edit(_)))) => {
                self.form_done(e);
                self.relayout(cx);
                return self.edited(cx);
            }
            DialogEvent::None => {}
            DialogEvent::Changed => self.form_help(),
            DialogEvent::Cancel => self.form = None,
            DialogEvent::Submit => self.save_destination(),
        }
        self.relayout(cx);
    }

    fn save_destination(&mut self) {
        let Some((f, FormFor::Dest(id))) = &mut self.form else { return };
        let p = &PLATFORMS[f.chosen(PLATFORM).min(PLATFORMS.len() - 1)];
        // A server left from another platform would send the key to the wrong one.
        let typed = f.value(SERVER).trim().to_string();
        let others = PLATFORMS.iter().any(|o| o.id != p.id && !o.server.is_empty() && o.server == typed);
        let new = Input { platform: p.id, name: f.value(NAME), server: if others { "" } else { &typed }, key: Some(f.value(KEY)) };
        match self.dests.put(id.as_deref(), &new) {
            Ok(_) => self.form = None,
            Err(e) => f.error = e.to_string(),
        }
    }

    pub(crate) fn ask_remove(&mut self, cx: &mut Cx<Self>, i: usize) {
        let Some(d) = self.dests.list.get(i) else { return };
        let msg = i18n::tf("plugin.capture.live.removeAsk", &[("name", &d.name)]);
        let c = Confirm::new(msg, i18n::t("plugin.capture.live.remove"), i18n::t("plugin.capture.cancel"), true);
        self.dialog = Some((c, Ask::Remove(d.id.clone())));
        self.relayout(cx);
    }

    pub(crate) fn turn_destination(&mut self, cx: &mut Cx<Self>, i: usize) {
        let Some((id, on)) = self.dests.list.get(i).map(|d| (d.id.clone(), !d.on)) else { return };
        if let Err(e) = self.dests.turn(&id, on) {
            self.toast(cx, e.to_string(), true);
        }
        self.relayout(cx);
    }

    /// The parts of the dialog, for the pointer.
    pub(crate) fn form_hit(&self, x: f32, y: f32) -> Option<FormPart> {
        let (f, _) = self.form.as_ref()?;
        f.parts().into_iter().rev().find(|(r, _)| lite_ui::inside(*r, x, y)).map(|(_, p)| p)
    }
}

