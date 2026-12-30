//! Presses, menus, keys and texts of the editor, and what its dialogs answer.

use std::os::fd::BorrowedFd;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use lite_capture_core::editor::ops;
use lite_capture_core::editor::project::TRANSITIONS;
use lite_capture_core::editor::speech::Service;
use lite_ui::dialog::Form;
use lite_ui::keys::{code, Key};
use lite_ui::menu::{Entry, Item};
use lite_ui::textarea::TaEvent;
use lite_ui::timeline::timecode;
use lite_ui::{i18n, Text, R};
use serde_json::{json, Value};

use super::side::{hex, places, services, source_name, trans_name, GOALS, KEY_COLORS, SPEEDS};
use super::track::Kind;
use super::{t, At, Ed, EdChoose, EdForm, EdMenu, Editor, Fld, Mods, Out, Side, TOOLS};

const DOUBLE: Duration = Duration::from_millis(400);

/// The menus' choices.
mod choice {
    pub const SPLIT: u32 = 1;
    pub const RIPPLE: u32 = 2;
    pub const UNLINK: u32 = 3;
    pub const LINK: u32 = 4;
    pub const REVERSE: u32 = 5;
    pub const FREEZE: u32 = 6;
    pub const DISSOLVE: u32 = 7;
    pub const NORMALIZE: u32 = 8;
    pub const DUPLICATE: u32 = 9;
    pub const FAST: u32 = 10;
    pub const NORMAL: u32 = 11;
    pub const DELETE: u32 = 12;
    pub const ADD_VIDEO: u32 = 20;
    pub const ADD_AUDIO: u32 = 21;
    pub const UP: u32 = 22;
    pub const DOWN: u32 = 23;
    pub const RENAME: u32 = 24;
    pub const DROP_TRACK: u32 = 25;
    pub const INSERT: u32 = 30;
    pub const OVERWRITE: u32 = 31;
    pub const NEW_TRACKS: u32 = 32;
    pub const REMOVE: u32 = 33;
    /// The first of a list.
    pub const FIRST: u32 = 100;
}
use choice as m;

/// What can be exported, with the names of the presets.
pub(super) const EXPORTS: [(&str, &str); 6] = [
    ("source", "plugin.capture.export.source"),
    ("1080p", "1080p"),
    ("720p", "720p"),
    ("vertical", "plugin.capture.export.vertical"),
    ("square", "plugin.capture.export.square"),
    ("gif", "GIF"),
];

fn item(id: u32, label: &str, icon: &'static str) -> Entry {
    Entry::Item(Item::new(id, t(label), icon))
}

impl Editor {
    /// The modifiers held now, before what the pointer does.
    pub fn hold(&mut self, mods: Mods) {
        self.mods = mods;
    }

    pub fn press(&mut self, k: Ed, x: f32, y: f32, text: &Text) {
        if k != self.fields.focus.map_or(Ed::Lanes, Ed::Write) {
            self.blur();
        }
        let now = Instant::now();
        let double = self.pressed.is_some_and(|(p, at)| p == k && now.saturating_duration_since(at) < DOUBLE);
        self.pressed = (!double).then_some((k, now));
        let clip = self.sel.last().filter(|s| self.clip(s).is_some()).cloned();
        let set = |v: Value| -> Option<Value> {
            let mut op = json!({"op": "set_clip", "clip": clip.clone()?});
            op.as_object_mut()?.extend(v.as_object()?.clone());
            Some(op)
        };
        let fx = |v: Value| -> Option<Value> {
            let mut op = set(v)?;
            op["op"] = json!("set_fx");
            Some(op)
        };
        let c = clip.as_ref().and_then(|c| self.clip(c));
        let op = match k {
            Ed::Title => return self.out.push(Out::Form(EdForm::Title)),
            Ed::Undo => return self.undo(),
            Ed::Import => return self.out.push(Out::Choose(EdChoose::Import)),
            Ed::Caption => {
                let made = self.op(json!({"op": "add_caption", "at": self.player.time(), "dur": 2.5, "text": t("plugin.capture.editor.newCaption")}));
                if let Some(id) = made.into_iter().next() {
                    self.sel = vec![id];
                    self.show_side(Side::Clip);
                }
                return;
            }
            Ed::Tool(tool) => {
                self.tool = tool;
                return self.out.push(Out::All);
            }
            Ed::Snap => {
                self.snap = !self.snap;
                return self.out.push(Out::All);
            }
            Ed::Ai => return self.show_side(Side::Ai),
            Ed::Export => {
                match &self.export {
                    Some(e) if self.exporting() => e.cancel(),
                    _ => self.export_menu(),
                }
                return;
            }
            Ed::Prev => return self.step_edit(false),
            Ed::Next => return self.step_edit(true),
            Ed::Play => return self.play_pause(),
            Ed::MarkIn => return self.mark(false),
            Ed::MarkOut => return self.mark(true),
            Ed::ClearRange => return self.clear_range(),
            Ed::Fit => {
                self.fit = true;
                return self.out.push(Out::All);
            }
            Ed::Timeline => {
                self.panel = false;
                return self.out.push(Out::All);
            }
            Ed::Side(s) => return self.show_side(s),
            Ed::Section(s) => {
                match self.open.iter().position(|o| *o == s) {
                    Some(i) => {
                        self.open.remove(i);
                    }
                    None => self.open.push(s),
                }
                return self.out.push(Out::Panel);
            }
            Ed::Num(n) => return self.slide_to(n, x),
            Ed::Key(n) => match (c, n.prop()) {
                (Some(c), Some(prop)) => Some(match self.key_here(c, prop) {
                    Some(at) => json!({"op": "delete_key", "clip": c.id, "prop": prop, "t": at}),
                    None => {
                        let u = self.inside(c);
                        json!({"op": "add_key", "clip": c.id, "prop": prop, "t": u, "v": c.value_at(prop, u, n.base(c))})
                    }
                }),
                _ => None,
            },
            Ed::Speed(i) => set(json!({"speed": SPEEDS[i as usize % SPEEDS.len()]})),
            Ed::Reverse => c.and_then(|c| set(json!({"reverse": !c.reverse}))),
            Ed::Place(i) => {
                let (x, y, w, h) = places(self.p.width as f64 / self.p.height as f64)[i as usize % 4];
                let mut v = json!({"rect": {"x": x, "y": y, "w": w, "h": h}});
                // In a corner a camera is a bubble.
                if matches!(i, 1 | 2) {
                    v["radius"] = json!(1);
                }
                set(v)
            }
            Ed::FlipH => c.and_then(|c| fx(json!({"flip_h": !c.fx.flip_h}))),
            Ed::FlipV => c.and_then(|c| fx(json!({"flip_v": !c.fx.flip_v}))),
            Ed::ResetColor => fx(json!({"brightness": 0, "contrast": 1, "saturation": 1, "gamma": 1, "temperature": 6500, "lut": ""})),
            Ed::Lut => return self.out.push(Out::Choose(EdChoose::Lut)),
            Ed::LutOff => fx(json!({"lut": ""})),
            Ed::Chroma => c.and_then(|c| fx(json!({"chroma": if c.fx.chroma.is_empty() { KEY_COLORS[0] } else { "" }}))),
            Ed::KeyDot(i) => fx(json!({"chroma": KEY_COLORS[i as usize % KEY_COLORS.len()]})),
            Ed::Stabilize => c.and_then(|c| fx(json!({"stabilize": !c.fx.stabilize}))),
            Ed::Source => return self.source_menu(),
            Ed::Normalize => clip.map(|c| json!({"op": "normalize", "clips": [c]})),
            Ed::Trans(i) => return self.trans_menu(i),
            Ed::TransDel(i) => c.and_then(|c| self.trans_of(c).nth(i as usize)).map(|x| json!({"op": "delete_transition", "id": x.id})),
            Ed::TransStart | Ed::TransEnd => clip.map(|c| json!({"op": "add_transition", "clip": c, "edge": if k == Ed::TransStart { "in" } else { "out" }, "kind": "dissolve", "dur": 1})),
            Ed::Split => return self.split(clip),
            Ed::Unlink => clip.map(|c| json!({"op": "unlink", "clip": c})),
            Ed::Freeze => clip.map(|c| json!({"op": "freeze_frame", "clip": c, "t": self.player.time(), "dur": 2})),
            Ed::Duplicate => clip.map(|c| json!({"op": "duplicate", "clips": [c]})),
            Ed::Delete => return self.delete(false),
            Ed::ApplyHtml => self.fields.changed(Fld::Html).map(|(id, html)| json!({"op": "update_overlay", "id": id, "html": html})),
            Ed::Write(f) => return self.focus(f, x, y, text),
            Ed::Media(i) => {
                let Some(id) = self.p.media.get(i as usize).map(|m| m.id.clone()) else { return };
                self.media_sel = Some(id);
                self.out.push(Out::Panel);
                if double {
                    return self.place(false);
                }
                return self.grab(k, x, y);
            }
            Ed::Insert => return self.place(true),
            Ed::Overwrite => return self.place(false),
            Ed::Transcribe => return self.transcribe(),
            Ed::Listener => return self.out.push(Out::Form(EdForm::Service(true))),
            Ed::Speaker => return self.out.push(Out::Form(EdForm::Service(false))),
            Ed::LineTime(i) => {
                let Some(at) = self.said.get(i as usize).map(|s| s.from) else { return };
                self.stop_back();
                return self.seek(at);
            }
            Ed::Line(i) => {
                let Some(id) = self.said.get(i as usize).map(|s| s.id.clone()) else { return };
                match self.chosen.iter().position(|c| *c == id) {
                    Some(i) => {
                        self.chosen.remove(i);
                    }
                    None => self.chosen.push(id),
                }
                return self.out.push(Out::Panel);
            }
            Ed::CutLines => {
                let ranges: Vec<_> = self.said.iter().filter(|s| self.chosen.contains(&s.id)).map(|s| [s.from, s.to]).collect();
                self.chosen.clear();
                (!ranges.is_empty()).then(|| json!({"op": "cut_ranges", "ranges": ranges}))
            }
            Ed::Accept(i) | Ed::Reject(i) => {
                let Some(id) = self.p.proposals.get(i as usize).map(|p| p.id.clone()) else { return };
                if matches!(k, Ed::Accept(_)) {
                    self.change(|p| ops::accept(p, &id));
                } else {
                    self.change(|p| {
                        ops::reject(p, &id);
                        Ok(Vec::new())
                    });
                }
                return;
            }
            Ed::Ask => return self.ask(Fld::Ask),
            Ed::Goal(i) => {
                self.goal = i;
                return self.out.push(Out::Panel);
            }
            Ed::EditAll => {
                let guide = self.fields.text(Fld::Guide);
                let guide = if guide.trim().is_empty() { "-" } else { guide.trim() };
                let goal = i18n::tn("plugin.capture.ai.goal", GOALS[self.goal as usize % GOALS.len()]);
                let msg = i18n::tf("plugin.capture.ai.editAllMsg", &[("project", &self.p.id), ("title", &self.p.title), ("goal", goal), ("guide", guide)]);
                return self.chat(msg);
            }
            Ed::KeepStyle => Some(json!({"op": "set_style_user", "locked": !self.p.style.locked})),
            Ed::NewStyle => return self.chat(i18n::tf("plugin.capture.ai.newStyleMsg", &[("project", &self.p.id)])),
            Ed::SpeedAt => None,
            Ed::Preset(i) => return self.export_as(i),
            Ed::Ruler | Ed::Lanes | Ed::Clip(_) => return self.grab(k, x, y),
            Ed::Head(i) => {
                if let Some(id) = self.p.tracks.get(i as usize).filter(|_| double).map(|t| t.id.clone()) {
                    self.out.push(Out::Form(EdForm::Track(id)));
                }
                return;
            }
            Ed::Target(i) => {
                let Some(tr) = self.p.tracks.get(i as usize) else { return };
                let (id, at) = (Some(tr.id.clone()), if tr.kind == "video" { &mut self.target_v } else { &mut self.target_a });
                *at = if *at == id { None } else { id };
                return self.out.push(Out::Area(self.lay.tl));
            }
            Ed::Mute(i) | Ed::Solo(i) | Ed::Hide(i) | Ed::Lock(i) => self.p.tracks.get(i as usize).map(|tr| {
                let (name, on) = match k {
                    Ed::Mute(_) => ("muted", tr.muted),
                    Ed::Solo(_) => ("solo", tr.solo),
                    Ed::Hide(_) => ("hidden", tr.hidden),
                    _ => ("locked", tr.locked),
                };
                json!({"op": "set_track", "track": tr.id, name: !on})
            }),
        };
        if let Some(op) = op {
            self.op(op);
        }
    }

    pub(super) fn play_pause(&mut self) {
        self.stop_back();
        self.player.toggle();
        self.out.push(Out::Area(self.lay.transport));
        self.out.push(Out::Area(self.lay.stage_box));
        // The values under the playhead.
        self.out.push(Out::Panel);
    }

    fn clear_range(&mut self) {
        self.range = (None, None);
        self.out.push(Out::All);
    }

    // ---------- menus ----------

    /// The right button.
    pub fn context(&mut self, k: Ed, x: f32, y: f32) {
        self.blur();
        match k {
            Ed::Clip(n) => {
                let Some(i) = self.items.get(n as usize).cloned() else { return };
                if !self.sel.contains(&i.id) {
                    self.sel = vec![i.id.clone()];
                    self.side = Side::Clip;
                    self.out.push(Out::All);
                } else {
                    // The one under the pointer is the one acted on.
                    self.sel.retain(|s| *s != i.id);
                    self.sel.push(i.id.clone());
                }
                let Kind::Clip(c) = i.kind else {
                    return self.out.push(Out::Menu(vec![item(m::DELETE, "plugin.capture.editor.delete", "ui/trash")], At::Point(x, y), EdMenu::Clip));
                };
                let c = &self.p.clips[c];
                let video = self.p.tracks[i.track].kind == "video";
                let mut v = vec![item(m::SPLIT, "plugin.capture.editor.split", "ui/scissors"), item(m::DUPLICATE, "plugin.capture.insp.duplicate", "ui/copy")];
                if i.linked {
                    v.push(item(m::UNLINK, "plugin.capture.insp.unlink", "ui/unlink"));
                } else if self.clips().len() > 1 {
                    v.push(item(m::LINK, "plugin.capture.menu.link", "ui/link"));
                }
                if c.hold <= 0.0 {
                    v.push(item(m::REVERSE, if c.reverse { "plugin.capture.menu.forward" } else { "plugin.capture.insp.reverse" }, "ui/undo"));
                    if video {
                        v.push(item(m::FREEZE, "plugin.capture.insp.freezeAdd", "ui/snowflake"));
                    }
                }
                if video {
                    v.push(item(m::DISSOLVE, "plugin.capture.menu.transition", "ui/layers"));
                }
                v.push(item(m::NORMALIZE, "plugin.capture.insp.normalize", "ui/volume"));
                v.push(item(m::FAST, "plugin.capture.editor.speed2", "ui/speed"));
                v.push(item(m::NORMAL, "plugin.capture.editor.speed1", "ui/speed"));
                v.push(Entry::Separator);
                v.push(item(m::RIPPLE, "plugin.capture.menu.rippleDelete", "ui/ripple"));
                v.push(item(m::DELETE, "plugin.capture.editor.delete", "ui/trash"));
                self.out.push(Out::Menu(v, At::Point(x, y), EdMenu::Clip));
            }
            Ed::Head(i) | Ed::Target(i) | Ed::Mute(i) | Ed::Solo(i) | Ed::Hide(i) | Ed::Lock(i) => {
                let n = i as usize;
                let Some(tr) = self.p.tracks.get(n) else { return };
                let mut v = vec![item(m::ADD_VIDEO, "plugin.capture.track.addVideo", "ui/video"), item(m::ADD_AUDIO, "plugin.capture.track.addAudio", "ui/volume"), Entry::Separator, item(m::RENAME, "plugin.capture.track.name", "ui/pencil")];
                v.push(Entry::Item(Item::new(m::UP, t("plugin.capture.track.up"), "ui/arrow-up").disabled(n == 0)));
                v.push(Entry::Item(Item::new(m::DOWN, t("plugin.capture.track.down"), "ui/chevron-down").disabled(n + 1 == self.p.tracks.len())));
                if tr.kind != "captions" {
                    v.push(Entry::Separator);
                    v.push(item(m::DROP_TRACK, "plugin.capture.track.delete", "ui/trash"));
                }
                self.out.push(Out::Menu(v, At::Point(x, y), EdMenu::Track(i)));
            }
            Ed::Media(i) => {
                let Some(id) = self.p.media.get(i as usize).map(|m| m.id.clone()) else { return };
                self.media_sel = Some(id);
                self.out.push(Out::Panel);
                let v = vec![
                    item(m::INSERT, "plugin.capture.media.insert", "ui/insert"),
                    item(m::OVERWRITE, "plugin.capture.media.overwrite", "ui/overwrite"),
                    item(m::NEW_TRACKS, "plugin.capture.media.newTracks", "ui/plus"),
                    Entry::Separator,
                    item(m::REMOVE, "plugin.capture.media.remove", "ui/trash"),
                ];
                self.out.push(Out::Menu(v, At::Point(x, y), EdMenu::Media(i)));
            }
            _ => {}
        }
    }

    fn export_menu(&mut self) {
        let mut v = Vec::new();
        if self.range.0.is_some() || self.range.1.is_some() {
            let (a, b) = (self.range.0.unwrap_or(0.0), self.range.1.unwrap_or(self.p.duration()));
            v.push(Entry::Heading(i18n::tf("plugin.capture.export.range", &[("from", &timecode(a, 1)), ("to", &timecode(b, 1))])));
        }
        v.extend(EXPORTS.iter().enumerate().map(|(i, (_, name))| item(m::FIRST + i as u32, name, if i == 5 { "ui/image" } else { "ui/video" })));
        self.out.push(Out::Menu(v, At::Under(Ed::Export), EdMenu::Export));
    }

    fn source_menu(&mut self) {
        let Some(c) = self.sel.last().and_then(|s| self.clip(s)) else { return };
        let Some(md) = self.p.media(&c.media) else { return };
        let v = md.tracks.iter().enumerate().map(|(i, n)| Entry::Item(Item::new(m::FIRST + i as u32, source_name(n), "ui/volume").checked(i as u32 == c.audio_track))).collect();
        self.out.push(Out::Menu(v, At::Under(Ed::Source), EdMenu::Source));
    }

    fn trans_menu(&mut self, i: u8) {
        let Some(now) = self.sel.last().and_then(|s| self.clip(s)).and_then(|c| self.trans_of(c).nth(i as usize)).map(|x| x.kind.clone()) else { return };
        let v = TRANSITIONS.iter().enumerate().map(|(n, (k, _))| Entry::Item(Item::new(m::FIRST + n as u32, trans_name(k), "ui/layers").checked(*k == now))).collect();
        self.out.push(Out::Menu(v, At::Under(Ed::Trans(i)), EdMenu::Trans(i)));
    }

    /// A choice of one of the menus.
    pub fn menu(&mut self, of: EdMenu, id: u32) {
        let nth = id.wrapping_sub(m::FIRST) as usize;
        let clip = self.sel.last().filter(|s| self.clip(s).is_some()).cloned();
        let clips = self.clips();
        let op = match (of, id) {
            (EdMenu::Export, _) => {
                if let Some((p, _)) = EXPORTS.get(nth) {
                    self.start_export(p);
                }
                return;
            }
            (EdMenu::Source, _) => clip.map(|c| json!({"op": "set_clip", "clip": c, "audio_track": nth})),
            (EdMenu::Trans(i), _) => {
                let x = clip.and_then(|c| self.clip(&c)).and_then(|c| self.trans_of(c).nth(i as usize));
                x.zip(TRANSITIONS.get(nth)).map(|(x, k)| json!({"op": "set_transition", "id": x.id, "kind": k.0}))
            }
            (EdMenu::Track(i), _) => {
                let i = i as usize;
                let Some(tr) = self.p.tracks.get(i) else { return };
                match id {
                    m::ADD_VIDEO => Some(json!({"op": "add_track", "kind": "video"})),
                    m::ADD_AUDIO => Some(json!({"op": "add_track", "kind": "audio"})),
                    m::UP if i > 0 => Some(json!({"op": "move_track", "track": tr.id, "index": i - 1})),
                    m::DOWN => Some(json!({"op": "move_track", "track": tr.id, "index": i + 1})),
                    m::DROP_TRACK => Some(json!({"op": "delete_track", "track": tr.id})),
                    m::RENAME => {
                        let id = tr.id.clone();
                        return self.out.push(Out::Form(EdForm::Track(id)));
                    }
                    _ => None,
                }
            }
            (EdMenu::Media(_), m::INSERT) => return self.place(true),
            (EdMenu::Media(_), m::OVERWRITE) => return self.place(false),
            (EdMenu::Media(_), m::NEW_TRACKS) => self.media_sel.as_ref().map(|x| json!({"op": "place_media", "media": x, "at": self.player.time(), "track": "new"})),
            (EdMenu::Media(_), m::REMOVE) => self.media_sel.as_ref().map(|x| json!({"op": "remove_media", "media": x})),
            (_, m::SPLIT) => return self.split(clip),
            (_, m::DELETE) => return self.delete(false),
            (_, m::RIPPLE) => return self.delete(true),
            (_, m::DISSOLVE) => return self.dissolve(clip),
            (_, m::UNLINK) => Some(json!({"op": "unlink", "clips": clips})),
            (_, m::LINK) => Some(json!({"op": "link", "clips": clips})),
            (_, m::NORMALIZE) => Some(json!({"op": "normalize", "clips": clips})),
            (_, m::DUPLICATE) => Some(json!({"op": "duplicate", "clips": clips})),
            (_, m::REVERSE) => clip.as_ref().and_then(|c| self.clip(c)).map(|c| json!({"op": "set_clip", "clip": c.id, "reverse": !c.reverse})),
            (_, m::FREEZE) => clip.map(|c| json!({"op": "freeze_frame", "clip": c, "t": self.player.time(), "dur": 2})),
            (_, m::FAST | m::NORMAL) => clip.map(|c| json!({"op": "set_clip", "clip": c, "speed": if id == m::FAST { 2 } else { 1 }})),
            _ => None,
        };
        if let Some(op) = op {
            self.op(op);
        }
    }

    // ---------- dialogs ----------

    pub fn form(&self, of: &EdForm) -> Form {
        let (save, cancel) = (t("plugin.capture.save"), t("plugin.capture.cancel"));
        match of {
            EdForm::Title => Form::new(t("plugin.capture.editor.title"), save, cancel).text(t("plugin.capture.editor.name"), &self.p.title, ""),
            EdForm::Track(id) => Form::new(t("plugin.capture.track.name"), save, cancel).text(t("plugin.capture.editor.name"), self.p.track(id).map_or("", super::track::track_name), ""),
            EdForm::Service(listen) => {
                let s = if *listen { &self.services.transcribe } else { &self.services.speak };
                let list = services(*listen);
                let names: Vec<&str> = list.iter().map(|(_, n)| n.as_str()).collect();
                let at = list.iter().position(|(id, _)| *id == s.id).unwrap_or(0);
                let mut f = Form::new(t(if *listen { "lite.capture.service.listen" } else { "lite.capture.service.speak" }), save, cancel)
                    .choice(t("lite.capture.service.which"), &names, at)
                    .text(t("lite.capture.service.url"), &s.url, t("lite.capture.service.urlHint"))
                    .text(t("lite.capture.service.model"), &s.model, "");
                if !listen {
                    f = f.text(t("lite.capture.service.voice"), &s.voice, "");
                }
                f
            }
        }
    }

    /// A dialog's answer; an error keeps it open.
    pub fn submit(&mut self, of: &EdForm, f: &Form) -> Result<(), String> {
        match of {
            EdForm::Title => {
                let title = f.value(0).trim();
                if !title.is_empty() && title != self.p.title {
                    let op = json!({"op": "set_project", "title": title});
                    self.op(op);
                }
            }
            EdForm::Track(id) => {
                let name = f.value(0).trim();
                if !name.is_empty() {
                    self.op(json!({"op": "set_track", "track": id, "name": name}));
                }
            }
            EdForm::Service(listen) => {
                let id = services(*listen).into_iter().nth(f.chosen(0)).map(|(id, _)| id).unwrap_or_default();
                let s = Service { id, url: f.value(1).trim().into(), model: f.value(2).trim().into(), voice: if *listen { String::new() } else { f.value(3).trim().into() } };
                s.check().map_err(|e| e.to_string())?;
                self.set_service(*listen, s);
            }
        }
        Ok(())
    }

    /// Files from the chooser.
    pub fn picked(&mut self, what: EdChoose, files: Vec<PathBuf>) {
        match what {
            EdChoose::Import => self.import(files),
            EdChoose::Lut => {
                if let (Some(c), Some(f)) = (self.sel.last().filter(|s| self.clip(s).is_some()).cloned(), files.first()) {
                    self.op(json!({"op": "set_fx", "clip": c, "lut": f}));
                }
            }
        }
    }

    // ---------- texts ----------

    pub fn writing(&self) -> bool {
        self.fields.focus.is_some()
    }

    fn content(&self, x: f32, y: f32) -> (f32, f32) {
        let o = self.on_screen((0.0, 0.0, 0.0, 0.0));
        (x - o.0, y - o.1)
    }

    fn focus(&mut self, f: Fld, x: f32, y: f32, text: &Text) {
        let (cx, cy) = self.content(x, y);
        let shift = self.mods.shift;
        self.fields.focus = Some(f);
        let a = self.fields.area(f);
        a.focused = true;
        a.press(cx, cy, shift, text);
        a.damage_all();
        self.written(f);
    }

    /// Repaints what changed in a text.
    fn written(&mut self, f: Fld) {
        if let Some(r) = self.fields.area(f).take_damage() {
            self.out.push(Out::Area(self.clip_side(self.on_screen(r))));
        }
    }

    fn clip_side(&self, r: R) -> R {
        let v = self.lay.side;
        let (x, y) = (r.0.max(v.0), r.1.max(v.1));
        (x, y, ((r.0 + r.2).min(v.0 + v.2) - x).max(0.0), ((r.1 + r.3).min(v.1 + v.3) - y).max(0.0))
    }

    /// Leaves the text being written; what belongs to the project goes there.
    pub fn blur(&mut self) {
        let Some(f) = self.fields.focus.take() else { return };
        let a = self.fields.area(f);
        a.focused = false;
        a.damage_all();
        self.written(f);
        self.commit(f);
    }

    fn commit(&mut self, f: Fld) {
        if !matches!(f, Fld::Name | Fld::Caption | Fld::Style | Fld::Hex) {
            return;
        }
        let Some((id, now)) = self.fields.changed(f) else { return };
        let op = match f {
            Fld::Name => json!({"op": "update_overlay", "id": id, "name": now}),
            Fld::Caption => json!({"op": "update_caption", "id": id, "text": now}),
            Fld::Style => json!({"op": "set_style_user", "user": now}),
            _ if hex(now.trim()).is_some() => json!({"op": "set_fx", "clip": id, "chroma": now.trim()}),
            _ => return,
        };
        // An item deleted meanwhile takes its text with it.
        if f == Fld::Style || self.items.iter().any(|i| i.id == id) {
            self.op(op);
        }
    }

    pub(super) fn field_drag(&mut self, x: f32, y: f32, text: &Text) {
        let (cx, cy) = self.content(x, y);
        let Some(f) = self.fields.focus else { return };
        let a = self.fields.area(f);
        if a.dragging() && a.drag(cx, cy, text) {
            self.written(f);
        }
    }

    pub(super) fn field_release(&mut self) {
        if let Some(f) = self.fields.focus {
            self.fields.area(f).release();
        }
    }

    /// Sends the text of `f` to the assistant.
    fn ask(&mut self, f: Fld) {
        let s = self.fields.text(f);
        let s = s.trim();
        if s.is_empty() {
            return;
        }
        let (p, title) = (&self.p.id, &self.p.title);
        let msg = match f {
            Fld::AskGraphic => {
                let Some(o) = self.sel.last().and_then(|id| self.p.overlays.iter().find(|o| o.id == *id)) else { return };
                let name = if o.name.is_empty() { &o.id } else { &o.name };
                i18n::tf("plugin.capture.ai.changeGraphic", &[("project", p), ("name", name), ("id", &o.id), ("text", s)])
            }
            Fld::Refine(i) => {
                let Some(x) = self.p.proposals.get(i as usize) else { return };
                i18n::tf("plugin.capture.ai.refine", &[("id", &x.id), ("project", p), ("text", s)])
            }
            _ => i18n::tf("plugin.capture.ai.request", &[("project", p), ("title", title), ("text", s)]),
        };
        self.chat(msg);
        self.fields.empty(f);
        self.out.push(Out::Panel);
    }

    fn field_key(&mut self, f: Fld, k: Key, text: &Text) {
        if k.code == code::ENTER && (f.single() || k.ctrl) {
            return match f {
                Fld::AskGraphic | Fld::Refine(_) | Fld::Ask => self.ask(f),
                Fld::Html => self.press(Ed::ApplyHtml, 0.0, 0.0, text),
                _ => self.blur(),
            };
        }
        match self.fields.area(f).key(k, text) {
            TaEvent::Copy(s) | TaEvent::Cut(s) => {
                if let Some(c) = self.fields.clipboard() {
                    c.set(s);
                }
            }
            TaEvent::Paste => match self.fields.clipboard().map(|c| c.request()) {
                Some(Some(s)) => {
                    self.fields.area(f).insert(&s, text);
                }
                Some(None) => self.fields.pasting = true,
                None => {}
            },
            TaEvent::Ignored if matches!(k.code, code::ESC | code::TAB) => return self.blur(),
            _ => {}
        }
        self.written(f);
    }

    /// The descriptor a paste comes through.
    pub fn paste_fd(&self) -> Option<BorrowedFd<'_>> {
        self.fields.clip.as_ref().map(|c| c.paste_fd().unwrap_or(c.fd()))
    }

    /// The clipboard has something to say.
    pub fn paste(&mut self, text: &Text) {
        let Some(c) = &mut self.fields.clip else { return };
        if c.paste_fd().is_none() {
            return c.dispatch();
        }
        let Some(s) = c.paste_ready() else { return };
        if let (true, Some(f)) = (std::mem::take(&mut self.fields.pasting), self.fields.focus) {
            self.fields.area(f).insert(&s, text);
            self.written(f);
        }
    }

    // ---------- keys ----------

    /// A key; false when the editor has no use for it.
    pub fn key(&mut self, k: Key, text: &Text) -> bool {
        if let Some(f) = self.fields.focus {
            self.field_key(f, k, text);
            return true;
        }
        self.mods = Mods { ctrl: k.ctrl, shift: k.shift, alt: k.alt };
        let frame = 1.0 / self.p.fps.max(1) as f64;
        let now = self.player.time();
        let step = if k.shift { 5.0 } else { frame };
        match k.code {
            code::LEFT => return self.go(now - step),
            code::RIGHT => return self.go(now + step),
            code::HOME => return self.go(0.0),
            code::END => return self.go(self.p.duration()),
            code::UP | code::DOWN => {
                self.stop_back();
                self.step_edit(k.code == code::DOWN);
                return true;
            }
            code::DELETE | code::BACKSPACE => {
                self.delete(k.shift);
                return true;
            }
            code::ESC if self.drag.is_some() => {
                self.drag = None;
                self.out.push(Out::Area(self.lay.tl));
                return true;
            }
            _ => {}
        }
        let Some(c) = k.letter.or(k.ch).map(|c| c.to_ascii_lowercase()) else { return false };
        if k.ctrl {
            match c {
                'k' => {
                    self.op(json!({"op": "razor", "t": now}));
                }
                'c' => self.copied = self.clips(),
                'v' if !self.copied.is_empty() => {
                    self.op(json!({"op": "duplicate", "clips": self.copied, "at": now}));
                }
                'd' => self.dissolve(self.sel.last().filter(|s| self.clip(s).is_some()).cloned()),
                'z' => self.undo(),
                _ => return false,
            }
            return true;
        }
        if k.alt {
            if c == 'x' {
                self.clear_range();
            }
            return c == 'x';
        }
        match c {
            ' ' => self.play_pause(),
            'k' => {
                self.stop_back();
                self.player.pause();
                self.out.push(Out::Area(self.lay.transport));
            }
            'l' => {
                self.stop_back();
                self.player.play();
                self.out.push(Out::Area(self.lay.transport));
            }
            'j' => self.go_back(),
            'i' => self.mark(false),
            'o' => self.mark(true),
            's' => {
                let one = self.sel.last().filter(|s| self.clip(s).is_some()).cloned();
                self.split(one);
            }
            ',' => self.place(true),
            '.' => self.place(false),
            c => match TOOLS.iter().find(|t| t.1 == c) {
                Some((tool, ..)) => {
                    self.tool = *tool;
                    self.out.push(Out::All);
                }
                None => return false,
            },
        }
        true
    }

    fn go(&mut self, at: f64) -> bool {
        self.stop_back();
        self.seek(at);
        true
    }
}
