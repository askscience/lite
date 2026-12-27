//! What each part of the window holds: the bar, the arranger, the launcher,
//! the builders, the detail panel (editor, devices, mixer) and the browser,
//! as lists of items at their places.

use lite_studio_core::dsp::sample;
use lite_studio_core::edit::{self, kind_label};
use lite_studio_core::engine::{NoteOverride, VoiceConfig, BUS};
use lite_studio_core::voices::{self, ParamDef};
use lite_studio_core::{fx, grid, mods, plug, store};
use lite_ui::button::{ButtonKind, ICON, KEY_SMALL};
use lite_ui::chrome::{self, MenuEntry};
use lite_ui::compact::Action;
use lite_ui::dialog::Confirm;
use lite_ui::pianoroll::{self, PianoRoll};
use lite_ui::stepgrid::{self, StepGrid};
use lite_ui::top::{self, Fill};
use lite_ui::{dial, i18n, timeline, Text, Weight, R};

use crate::notes_fx::{self, NoteFx};
use crate::params::param_label;
use crate::paint::device;
use crate::piano::PIANO_H;
use crate::ui::*;
use lite_studio_core::dj::{self, Key as Dj};
use crate::{Ask, Browse, Drag, Body, Entry, Page, Pane, Preview, Sel, Studio, Tab, BAR, BODIES, FOOTER, PAGES, TABS, V, VIEWS};

/// The arranger's tracks: head column, lane, automation lane.
pub const HEAD_W: f32 = 176.0;
pub const LANE_H: f32 = 52.0;
pub const AUTO_H: f32 = 64.0;
/// A clip with a sound of its own.
pub const OWN: &str = "ui/unlink";
/// The launcher's cells.
pub const CELL_W: f32 = 128.0;
pub const CELL_H: f32 = 44.0;
/// The strip over the detail panel.
pub const STRIP_H: f32 = 36.0;
/// A row of hits.
const HIT_H: f32 = 30.0;
const BROWSER_W: f32 = 320.0;
pub const ROW_H: f32 = 44.0;
/// A module on the patch canvas.
pub const MODULE_W: f32 = 172.0;
pub const PORT_Y: f32 = 34.0;
pub const PORT_DY: f32 = 18.0;

pub fn t(k: &'static str) -> &'static str {
    i18n::t(k)
}

fn body_icon(b: Body) -> (&'static str, &'static str) {
    match b {
        Body::Arranger => ("ui/arranger", "plugin.studio.toolbar.arrangerLabel"),
        Body::Launcher => ("ui/launcher", "plugin.studio.toolbar.launcherLabel"),
        Body::Split => ("ui/layers", "plugin.studio.toolbar.splitLabel"),
        Body::SynthMe => ("ui/synthme", "plugin.studio.toolbar.synthmeLabel"),
        Body::WaveMe => ("ui/waveme", "plugin.studio.toolbar.gridLabel"),
    }
}

/// The names for the strip: short ones, so that the pages all show theirs.
fn body_short(b: Body) -> &'static str {
    match b {
        Body::Arranger => t("plugin.studio.mixer.arranger"),
        Body::Launcher => t("plugin.studio.mixer.launcher"),
        Body::Split => t("plugin.studio.toolbar.splitLabel"),
        Body::SynthMe => "SynthMe",
        Body::WaveMe => "WaveMe",
    }
}

/// "Add track" under the track heads: only its plus where they are narrow.
fn add_track(b: &mut Build, y: f32, hw: f32) {
    if hw < 150.0 {
        b.icon(((hw - 30.0) / 2.0, y, 30.0, 30.0), Hit::AddTrack, "ui/plus", false);
    } else {
        b.button((8.0, y, hw - 16.0, 30.0), Hit::AddTrack, bare(t("plugin.studio.arranger.addTrack")), Some("ui/plus"), ButtonKind::Secondary);
    }
}

/// Labels written "+ Something" for the web's plus: the icon says it here.
pub fn bare(s: &str) -> &str {
    s.trim_start_matches('+').trim_start()
}

/// Knobs with names chosen apart (lists), then the knobs, in rows.
/// A plug-in may have hundreds of controls: this many are shown at a time.
const AT_ONCE: usize = 12;

/// How many times an effect's controls fill the room for them.
pub fn pages(kind: &str) -> usize {
    if plug::is(kind) { plug::defs(kind).len().div_ceil(AT_ONCE).max(1) } else { 1 }
}

fn split_named(defs: &'static [ParamDef]) -> (Vec<&'static ParamDef>, Vec<&'static ParamDef>) {
    defs.iter().partition(|d| !d.choices.is_empty())
}

impl Studio {
    /* ── the window ── */

    pub fn layout(&mut self) {
        if self.w <= 0.0 {
            return;
        }
        self.panes.resize(self.w);
        self.follow_arm();
        let stacked = self.panes.is_stacked();
        let keys = if self.piano.open { PIANO_H } else { 0.0 };
        let room: R = (0.0, BAR, self.w, (self.h - BAR - FOOTER - keys).max(0.0));
        self.layout_bar();
        for v in crate::VIEWS {
            if !matches!(v, V::Browser) || !self.browser_open {
                self.views[v as usize].clear();
            }
        }
        let builder = matches!(self.body, Body::SynthMe | Body::WaveMe);
        let detail_h = if stacked {
            room.3
        } else if builder {
            0.0
        } else if self.detail_open {
            (room.3 * 0.48).clamp(210.0, 330.0).min(room.3 - 80.0).round()
        } else {
            STRIP_H
        };
        let body = if stacked { room } else { (0.0, BAR, self.w, room.3 - detail_h) };
        match self.body {
            Body::Arranger => self.build_arranger(body),
            Body::Launcher => self.build_launcher(body),
            Body::Split => {
                // Side by side while there is room, one over the other else.
                if body.2 >= 900.0 {
                    let w = (body.2 / 2.0).round();
                    self.build_arranger((0.0, body.1, w - 1.0, body.3));
                    self.build_launcher((w, body.1, body.2 - w, body.3));
                } else {
                    let h = (body.3 / 2.0).round();
                    self.build_arranger((0.0, body.1, body.2, h - 1.0));
                    self.build_launcher((0.0, body.1 + h, body.2, body.3 - h));
                }
            }
            Body::SynthMe => self.build_synthme(body),
            Body::WaveMe => self.build_waveme(body),
        }
        if detail_h > 0.0 || stacked {
            let top = if stacked { room.1 } else { body.1 + body.3 };
            let strip = self.build_strip((0.0, top, self.w, STRIP_H));
            if self.detail_open || stacked {
                self.build_detail((0.0, top + strip, self.w, (room.1 + room.3 - top - strip).max(0.0)));
            }
        }
        if self.browser_open || stacked {
            let area = if stacked { room } else { (0.0, room.1, BROWSER_W.min(self.w), room.3) };
            self.build_browser(area);
        }
        if self.piano.open {
            self.build_piano((0.0, room.1 + room.3, self.w, PIANO_H));
        }
        self.place_ask();
        let text = self.text.borrow();
        if let Some(p) = &mut self.prompt {
            p.layout(&text, self.w, self.h);
        }
    }

    /// All the window's commands, for its menu: transport first, then views, then files.
    pub fn actions(&self) -> Vec<Action<'static, Hit>> {
        let on = self.is_sounding();
        let mut v = vec![Action::named(Hit::Play, if on { "ui/stop" } else { "ui/play" }, t(if on { "plugin.studio.toolbar.stop" } else { "plugin.studio.toolbar.play" })).active(on)];
        v.push(Action::named(Hit::Record, "ui/record", t("lite.studio.rec.record")).active(self.rec.on.is_some()));
        v.push(Action::named(Hit::CountIn, "ui/metronome", t("lite.studio.rec.countIn")).active(!self.rec.no_count));
        if self.off_grid() {
            v.push(Action::named(Hit::Snap, "ui/grid", t("lite.studio.rec.snap")));
        }
        v.push(Action::named(Hit::Loop, "ui/loop", t("plugin.studio.toolbar.loop")).active(self.looped));
        v.push(Action::named(Hit::Metronome, "ui/metronome", t("plugin.studio.toolbar.metronome")).active(self.metronome));
        for (i, b) in BODIES.iter().enumerate() {
            let (icon, label) = body_icon(*b);
            v.push(Action::named(Hit::View(i as u8), icon, t(label)).active(self.body == *b));
        }
        v.push(Action::named(Hit::PianoOpen, "ui/keyboard", t("lite.studio.rec.keyboard")).active(self.piano.open));
        v.push(Action::named(Hit::New, "ui/plus", t("plugin.studio.project.new")));
        v.extend(self.page_actions());
        v
    }

    /// The commands of the top: what does not fit is under More.
    fn page_actions(&self) -> Vec<Action<'static, Hit>> {
        let mut v = vec![Action::named(Hit::Mixer, "ui/channels", t("plugin.studio.toolbar.mixer"))];
        if self.songs.on {
            v.push(Action::named(Hit::Song(SongHit::Open), "ui/magic-wand", t("plugin.studio.toolbar.aiLabel")).active(self.browser_open && self.tab == Tab::Song));
        }
        v.push(Action::named(Hit::Save, "ui/save", t("plugin.studio.toolbar.saveProject")));
        v.push(Action::named(Hit::Export, "ui/download", t("plugin.studio.toolbar.exportLabel")));
        // Always there, so the buttons beside them never move.
        for (back, h, icon, label) in [(true, Hit::Undo, "ui/undo", "lite.studio.undo"), (false, Hit::Redo, "ui/redo", "lite.studio.redo")] {
            v.push(Action::named(h, icon, t(label)).disabled(!self.history.can(back)));
        }
        v.push(Action::named(Hit::Open, "ui/folder-open", t("plugin.studio.project.openLabel")).in_menu());
        v.push(Action::named(Hit::SaveAs, "ui/copy", t("plugin.studio.project.saveAs")).in_menu());
        v.push(Action::named(Hit::Rename, "ui/pencil", t("plugin.studio.project.rename")).in_menu());
        v.push(Action::named(Hit::Tempo, "ui/speed", t("plugin.studio.hint.tempo")).in_menu());
        v
    }

    pub fn pages(&self) -> [(Hit, &'static str, &'static str); BODIES.len()] {
        std::array::from_fn(|i| {
            let icon = body_icon(BODIES[i]).0;
            (Hit::View(i as u8), body_short(BODIES[i]), icon)
        })
    }

    /// What the top has: the views, the browser's search, the commands, and the button
    /// for a new project.
    pub fn fill<'a>(&self, pages: &'a [(Hit, &'a str, &'a str)]) -> Fill<'a, Hit> {
        Fill {
            pages,
            page: BODIES.iter().position(|b| *b == self.body).unwrap_or(0),
            search: Some((Hit::Browser, t("plugin.studio.toolbar.browser"))),
            actions: self.page_actions(),
            new: Some((Hit::New, "ui/plus", t("plugin.studio.project.new"))),
            ..Fill::default()
        }
    }

    pub fn menu_list(&self) -> Vec<(Hit, MenuEntry)> {
        use chrome::{Spot, Title};
        chrome::arrange(chrome::from_actions(&self.actions()), |h| match h {
            Hit::Play => Spot::new(Title::Playback).keys("Space"),
            Hit::Record => Spot::new(Title::Playback).keys("R"),
            Hit::CountIn => Spot::new(Title::Playback),
            Hit::Snap => Spot::new(Title::Edit).keys("Q"),
            Hit::Loop => Spot::new(Title::Playback).keys("L").line(),
            Hit::Metronome | Hit::Tempo => Spot::new(Title::Playback),
            Hit::New => Spot::new(Title::File).keys("Ctrl+N"),
            Hit::Open => Spot::new(Title::File).keys("Ctrl+O"),
            Hit::Save => Spot::new(Title::File).keys("Ctrl+S"),
            Hit::SaveAs | Hit::Rename => Spot::new(Title::File),
            Hit::Export => Spot::new(Title::File).keys("Ctrl+Shift+E"),
            Hit::Undo => Spot::new(Title::Edit).keys("Ctrl+Z"),
            Hit::Redo => Spot::new(Title::Edit).keys("Ctrl+Shift+Z"),
            _ => Spot::new(Title::View),
        })
    }

    fn layout_bar(&mut self) {
        let compact = self.compact();
        let pages = self.pages();
        let fill = self.fill(&pages);
        self.top.layout(&*self.text.borrow(), self.w, &fill);
        let mut b = Build::default();
        // The title of the project, between the views and the commands.
        let (mut from, mut to) = (0.0f32, self.w);
        for (r, k) in self.top.hits() {
            if matches!(k, Some(Hit::View(_))) {
                from = from.max(r.0 + r.2 + 12.0);
            } else {
                to = to.min(r.0 - 10.0);
            }
        }
        if to - from >= 100.0 {
            b.field((from, top::CY - 16.0, (to - from).min(260.0), 32.0), F::Title, self.arr.title.clone(), t("plugin.studio.toolbar.titlePlaceholder"), 14.0);
        }
        // The player: play, loop, metronome, the time, the tempo, the audio load.
        let cy = self.h - FOOTER / 2.0;
        let mut x = 14.0;
        b.add((x, cy - KEY_SMALL / 2.0, KEY_SMALL, KEY_SMALL), Some(Hit::Play), Kind::Play);
        x += KEY_SMALL + 8.0;
        for (h, icon, on) in [(Hit::Record, "ui/record", self.rec.on.is_some()), (Hit::Loop, "ui/loop", self.looped), (Hit::Metronome, "ui/metronome", self.metronome)] {
            // Where there is no room it is in the menu.
            if compact && h == Hit::Metronome {
                continue;
            }
            b.icon((x, cy - ICON / 2.0, ICON, ICON), h, icon, on);
            x += ICON + 4.0;
        }
        x += 8.0;
        // Painted from playback.
        b.add((x, cy - 16.0, 98.0, 32.0), None, Kind::Text { s: String::new(), size: 12.5, weight: Weight::Mono, tone: Tone::Fg, at: At::Left });
        x += 98.0;
        b.field((x, cy - 15.0, 52.0, 30.0), F::Bpm, crate::params::number((self.arr.bpm * 100.0).round() / 100.0), "BPM", 13.0);
        x += 56.0;
        if !compact {
            b.text((x, cy - 16.0, 30.0, 32.0), "BPM", 10.0, Tone::Muted, At::Left);
            x += 32.0;
        }
        if self.panes.is_stacked() {
            b.icon((self.w - 14.0 - ICON, cy - ICON / 2.0, ICON, ICON), Hit::Detail, "ui/properties", false);
        }
        if !compact || self.w - x > 14.0 + ICON + 50.0 {
            b.add((x, cy - 16.0, 40.0, 32.0), Some(Hit::Load), Kind::LoadBar);
        }
        self.bar_items = b.items;
    }

    /// Where the footer's words start.
    pub fn words_x(&self) -> f32 {
        self.load_rect().map_or(0.0, |r| r.0 + r.2 + 14.0)
    }

    /// Where the time shows in the bar.
    pub fn time_rect(&self) -> Option<R> {
        self.bar_items.iter().find(|i| matches!(&i.kind, Kind::Text { weight: Weight::Mono, .. })).map(|i| i.r)
    }

    pub fn load_rect(&self) -> Option<R> {
        self.bar_items.iter().find(|i| i.kind == Kind::LoadBar).map(|i| i.r)
    }

    /* ── arranger ── */

    pub fn auto_lanes(&self, t: usize) -> usize {
        let tr = &self.arr.tracks[t];
        let shown = tr.automation.lanes.iter().filter(|l| !l.hidden).count();
        // A track without lines can be opened for its first.
        if self.auto_open.contains(&tr.id) && tr.automation.lanes.is_empty() {
            shown.max(1)
        } else {
            shown
        }
    }

    /// The top of a line's lane, under its track and the lines before it.
    pub fn auto_y(&self, t: usize, lane: usize) -> f32 {
        let above = self.arr.tracks[t].automation.lanes.iter().take(lane).filter(|l| !l.hidden).count();
        self.lane_y(t) + LANE_H + above as f32 * AUTO_H
    }

    /// The top of a track's lane in the arranger's content.
    pub fn lane_y(&self, t: usize) -> f32 {
        (0..t.min(self.arr.tracks.len())).map(|i| LANE_H + self.auto_lanes(i) as f32 * AUTO_H).sum()
    }

    pub fn track_at(&self, y: f32) -> Option<usize> {
        (0..self.arr.tracks.len()).find(|t| {
            let top = self.lane_y(*t);
            y >= top && y < top + LANE_H + self.auto_lanes(*t) as f32 * AUTO_H
        })
    }

    pub fn head_w(&self) -> f32 {
        if self.compact() {
            116.0
        } else {
            HEAD_W
        }
    }

    fn build_arranger(&mut self, area: R) {
        let hw = self.head_w();
        let n = self.arr.tracks.len();
        let main_w = (area.2 - hw).max(0.0);
        // The song, and as much room again to put things in.
        let beats = edit::content_end(&self.arr, &self.lens) + 64.0f64.max(self.scale.beat(main_w));
        let w = self.scale.x(beats);
        let mut b = Build::default();
        b.zone(Zone::Corner).icon((4.0, 0.0, 24.0, timeline::RULER_H), Hit::ZoomOut, "ui/zoom-out", false);
        b.icon((30.0, 0.0, 24.0, timeline::RULER_H), Hit::ZoomFit, "ui/expand", false);
        b.icon((56.0, 0.0, 24.0, timeline::RULER_H), Hit::ZoomIn, "ui/zoom-in", false);
        b.icon((82.0, 0.0, 24.0, timeline::RULER_H), Hit::Cut, "ui/scissors", self.cutting);
        let ruler = (0.0, 0.0, w, timeline::RULER_H);
        b.zone(Zone::Top).add(ruler, Some(Hit::Ruler), Kind::Ruler);
        b.add(timeline::end_grip(ruler, &self.scale, self.arr.length_beats), Some(Hit::EndGrip), Kind::Line);
        for t in 0..n {
            let (y, tr, tn) = (self.lane_y(t), &self.arr.tracks[t], t as u8);
            b.zone(Zone::Main).add((0.0, y, w, LANE_H), Some(Hit::Lane(tn)), Kind::LaneBack { track: tn });
            b.zone(Zone::Left);
            let on = self.arr_clip().is_some_and(|c| c.track == tr.id) || self.sel == Sel::Bus(t);
            b.add((0.0, y, hw, LANE_H), Some(Hit::Head(tn)), Kind::Head { track: tn, on });
            b.field((14.0, y + 4.0, hw - 40.0, 20.0), F::Track(tn), tr.name.clone(), "", 13.0);
            b.icon((hw - 24.0, y + 3.0, 20.0, 20.0), Hit::RemoveTrack(tn), "ui/close", false);
            let by = y + 27.0;
            let (x, gap) = if self.compact() { (5.0, 21.0) } else { (12.0, 23.0) };
            b.letter(x, by, Hit::Mute(tn), "M", tr.mute, false);
            b.letter(x + gap, by, Hit::Solo(tn), "S", tr.solo, true);
            if tr.kind != BUS {
                b.letter(x + gap * 2.0, by, Hit::Arm(tn), "R", self.armed().is_some_and(|a| a.0 == t), false);
            }
            // "+" gives the track a line; the eye hides and shows its lines,
            // with a dot while there are some out of sight.
            let shown = self.auto_lanes(t) > 0;
            b.icon((x + gap * 3.0, by, 20.0, 20.0), Hit::Connect(tn), "ui/plus", self.connect == Some(t));
            b.icon((x + gap * 4.0, by, 20.0, 20.0), Hit::AutoOpen(tn), "ui/eye", shown);
            if tr.automation.lanes.iter().any(|l| l.hidden) {
                b.add((x + gap * 4.0 + 17.0, by, 5.0, 5.0), None, Kind::Dot(tr.color));
            }
            if !self.compact() {
                b.add((131.0, by + 8.0, hw - 141.0, 5.0), None, Kind::Meter(M::Track(tn)));
            }
            let count = if self.auto_lanes(t) == 0 { 0 } else { tr.automation.lanes.len().max(1) };
            for l in 0..count {
                if tr.automation.lanes.get(l).is_some_and(|l| l.hidden) {
                    continue;
                }
                let (ay, ln) = (self.auto_y(t, l), l as u8);
                let has = l < tr.automation.lanes.len();
                b.zone(Zone::Left).select((12.0, ay + 5.0, hw - if self.compact() { 20.0 } else { 82.0 }, 28.0), S::Lane(tn, ln), self.select_label(S::Lane(tn, ln)));
                if !self.compact() {
                    let mut x = hw - 68.0;
                    if has {
                        b.icon((x, ay + 9.0, 20.0, 20.0), Hit::AutoHide(tn, ln), "ui/eye", true);
                    } else {
                        b.icon((x, ay + 9.0, 20.0, 20.0), Hit::AutoAdd(tn), "ui/plus", false);
                    }
                    x += 21.0;
                    if has {
                        b.icon((x, ay + 9.0, 20.0, 20.0), Hit::AutoClear(tn, ln), "ui/eraser", false);
                        b.icon((x + 21.0, ay + 9.0, 20.0, 20.0), Hit::AutoRemove(tn, ln), "ui/close", false);
                    }
                }
                b.zone(Zone::Main).add((0.0, ay, w, AUTO_H), Some(Hit::AutoLane(tn, ln)), Kind::Auto { track: tn, lane: ln });
            }
        }
        let end = self.lane_y(n);
        add_track(b.zone(Zone::Left), end + 10.0, hw);
        b.zone(Zone::Main);
        for (i, c) in self.arr.clips.iter().enumerate() {
            let Some(tr) = edit::track_of(&self.arr, c) else { continue };
            let r = self.clip_rect(i, tr);
            let k = i as u16;
            b.add(r, Some(Hit::Clip(k)), Kind::Clip(k));
            // The edges trim, when the clip is wide enough to have both.
            if r.2 >= 24.0 {
                b.add((r.0, r.1, 7.0, r.3), Some(Hit::ClipStart(k)), Kind::Line);
            }
            b.add((r.0 + r.2 - 7.0, r.1, 7.0, r.3), Some(Hit::ClipEnd(k)), Kind::Line);
        }
        self.views[V::Arr as usize].set(area, (hw, timeline::RULER_H), (w, end + 50.0), b.items);
    }

    /// A clip's place in the arranger's content.
    pub fn clip_rect(&self, i: usize, track: usize) -> R {
        let c = &self.arr.clips[i];
        let x = self.scale.x(c.start.max(0.0));
        (x, self.lane_y(track) + 2.0, (self.scale.x(self.clip_beats(c)) - 1.0).max(6.0), LANE_H - 4.0)
    }

    /* ── launcher ── */

    fn build_launcher(&mut self, area: R) {
        let hw = self.head_w();
        let (n, scenes) = (self.lch.tracks.len(), self.lch.scenes);
        let mut b = Build::default();
        b.zone(Zone::Top);
        for s in 0..scenes {
            b.button((s as f32 * CELL_W + 2.0, 1.0, CELL_W - 4.0, 24.0), Hit::Scene(s as u16), (s + 1).to_string(), Some("ui/play"), ButtonKind::Ghost);
        }
        b.button((scenes as f32 * CELL_W + 2.0, 1.0, CELL_W - 4.0, 24.0), Hit::AddScene, bare(t("plugin.studio.launcher.addScene")), Some("ui/plus"), ButtonKind::Ghost);
        for t in 0..n {
            let (y, tr, tn) = (t as f32 * CELL_H, &self.lch.tracks[t], t as u8);
            b.zone(Zone::Left).add((0.0, y, hw, CELL_H), Some(Hit::LaunchHead(tn)), Kind::LaunchHead { track: tn });
            b.field((14.0, y + 1.0, hw - 40.0, 20.0), F::LaunchTrack(tn), tr.name.clone(), "", 13.0);
            b.icon((hw - 24.0, y + 1.0, 20.0, 20.0), Hit::LaunchRemove(tn), "ui/close", false);
            b.letter(12.0, y + 22.0, Hit::LaunchMute(tn), "M", tr.mute, false);
            b.letter(35.0, y + 22.0, Hit::LaunchSolo(tn), "S", tr.solo, true);
            b.icon((58.0, y + 22.0, 20.0, 20.0), Hit::LaunchStop(tn), "ui/stop", false);
            if !self.compact() {
                b.add((88.0, y + 30.0, hw - 98.0, 5.0), None, Kind::Meter(M::Launch(tn)));
            }
            b.zone(Zone::Main);
            for s in 0..scenes {
                let r = (s as f32 * CELL_W + 2.0, y + 2.0, CELL_W - 4.0, CELL_H - 4.0);
                b.add(r, Some(Hit::Cell(tn, s as u16)), Kind::Cell(tn, s as u16));
                if self.lch.clip(t, s).is_some() {
                    b.add((r.0 + 4.0, r.1 + 8.0, 24.0, 24.0), Some(Hit::CellPlay(tn, s as u16)), Kind::Line);
                }
            }
        }
        let end = n as f32 * CELL_H;
        add_track(b.zone(Zone::Left), end + 8.0, hw);
        self.views[V::Lch as usize].set(area, (hw, 26.0), ((scenes + 1) as f32 * CELL_W, end + 46.0), b.items);
    }

    /* ── builders ── */

    fn build_head(&self, b: &mut Build, area: R, title: &str, f: F, name: &str, hint: &str) {
        let compact = self.compact();
        let mut x = 12.0;
        if !compact {
            let w = self.text.borrow().width(title, 14.0, Weight::Medium);
            b.zone(Zone::Top).text((x, 0.0, w + 4.0, 44.0), title, 14.0, Tone::Fg, At::Left);
            x += w + 16.0;
        }
        let w = (area.2 - x - if compact { 200.0 } else { 420.0 }).clamp(90.0, 240.0);
        b.zone(Zone::Top).field((x, 7.0, w, 30.0), f, name, hint, 13.5);
        x += w + 8.0;
        let playing = self.previewing == Preview::Builder;
        b.icon((x, 6.0, 32.0, 32.0), Hit::BuildPreview, if playing { "ui/stop" } else { "ui/play" }, playing);
        x += 36.0;
        if f == F::MyName {
            b.icon((x, 6.0, 32.0, 32.0), Hit::BuildReset, "ui/refresh", false);
            x += 36.0;
        }
        let save = t(if f == F::MyName { "plugin.studio.synthme.saveInstrument" } else { "plugin.studio.common.save" });
        for (h, label, icon) in [(Hit::BuildApply, t("plugin.studio.common.applyToVoice"), "ui/check"), (Hit::BuildSave, save, "ui/save")] {
            if compact {
                b.icon((x, 6.0, 32.0, 32.0), h, icon, false);
                x += 36.0;
            } else {
                let w = self.text.borrow().width(label, 13.0, Weight::Medium) + 28.0;
                b.button((x, 7.0, w, 30.0), h, label, None, ButtonKind::Secondary);
                x += w + 6.0;
            }
        }
        b.icon((area.2 - 40.0, 6.0, 32.0, 32.0), Hit::BuildClose, "ui/close", false);
    }

    fn build_synthme(&mut self, area: R) {
        let mut b = Build::default();
        self.build_head(&mut b, area, t("plugin.studio.synthme.title"), F::MyName, &self.my.name, t("plugin.studio.synthme.namePlaceholder"));
        b.zone(Zone::Main);
        let w = area.2 - 32.0;
        let mut y = 8.0;
        let section = |b: &mut Build, y: &mut f32, label: &str| {
            b.add((16.0, *y, w, 18.0), None, Kind::Eyebrow(label.to_string()));
            *y += 24.0;
        };
        let knob = |b: &mut Build, f: &mut Flow, p: P| {
            let (x, y) = f.next(dial::W, dial::H);
            b.knob(x, y, p, false);
        };
        let list = |b: &mut Build, f: &mut Flow, s: S, label: String, w: f32| {
            let (x, y) = f.next(w, dial::H);
            b.select((x, y + 14.0, w, 30.0), s, label);
        };
        let keys = |g: &str| crate::params::MY_SYNTH.iter().filter(|d| d.group == g).map(|d| d.key).collect::<Vec<_>>();
        for (label, group) in [("plugin.studio.synthme.oscillators", "o"), ("plugin.studio.synthme.filterDrive", "f"), ("plugin.studio.synthme.envelope", "e")] {
            section(&mut b, &mut y, t(label));
            let mut f = Flow::new(16.0, y, w, 10.0);
            if group == "o" {
                list(&mut b, &mut f, S::MyWave(0), self.select_label(S::MyWave(0)), 116.0);
                list(&mut b, &mut f, S::MyWave(1), self.select_label(S::MyWave(1)), 116.0);
            } else if group == "f" {
                list(&mut b, &mut f, S::MyFilter, self.select_label(S::MyFilter), 116.0);
            }
            for k in keys(group) {
                knob(&mut b, &mut f, P::MySynth(k));
            }
            y = f.bottom() + 14.0;
        }
        section(&mut b, &mut y, t("plugin.studio.synthme.midiEffects"));
        for (i, m) in self.my.midi.iter().enumerate() {
            let mut f = Flow::new(16.0, y, w, 10.0);
            list(&mut b, &mut f, S::MyMidiKind(i as u8), self.select_label(S::MyMidiKind(i as u8)), 132.0);
            let at = NoteFx { mine: true, i: i as u8 };
            let (lists, knobs) = notes_fx::controls(m);
            for k in lists {
                let s = S::Named(at.knob(k));
                list(&mut b, &mut f, s, self.select_label(s), 116.0);
            }
            for k in knobs {
                knob(&mut b, &mut f, at.knob(k));
            }
            let (x, yy) = f.next(28.0, 28.0);
            b.icon((x, yy + 14.0, 28.0, 28.0), Hit::MyMidiRemove(i as u8), "ui/close", false);
            y = f.bottom() + 6.0;
            if notes_fx::columns(m) > 0 {
                self.note_row(&mut b, (16.0, y, w.min(notes_fx::WIDTH + 80.0), 150.0), m, at);
                y += 160.0;
            }
        }
        b.select((16.0, y, 160.0, 30.0), S::AddMyMidi, bare(&self.select_label(S::AddMyMidi)));
        y += 44.0;
        section(&mut b, &mut y, t("plugin.studio.synthme.effects"));
        for (i, e) in self.my.fx.iter().enumerate() {
            b.text((16.0, y, 120.0, 20.0), fx::label(&e.kind), 13.0, Tone::Fg, At::Left);
            b.icon((136.0, y - 3.0, 26.0, 26.0), Hit::MyFxRemove(i as u8), "ui/close", false);
            y += 26.0;
            let mut f = Flow::new(16.0, y, w, 10.0);
            self.fx_controls(&mut b, &mut f, &e.kind, Slot::Mine(i as u8));
            y = f.bottom() + 8.0;
        }
        b.select((16.0, y, 160.0, 30.0), S::AddMyFx, bare(&self.select_label(S::AddMyFx)));
        y += 44.0;
        self.views[V::Build as usize].set(area, (0.0, 44.0), (area.2, y), b.items);
    }

    /// The controls of an effect that are on screen, and which of how many
    /// pages of them that is.
    fn some_knobs(&self, kind: &str, slot: Slot) -> (&'static [ParamDef], usize, usize) {
        let all = fx::param_defs(kind);
        let pages = pages(kind);
        if pages == 1 {
            return (all, 0, 1);
        }
        let page = self.plug_page.get(&slot).map_or(0, |p| p % pages);
        (&all[page * AT_ONCE..all.len().min((page + 1) * AT_ONCE)], page, pages)
    }

    /// An effect's lists and knobs in a flow.
    fn fx_controls(&self, b: &mut Build, f: &mut Flow, kind: &str, slot: Slot) {
        if kind == "eq" {
            let w = f.width().min(420.0);
            let (x, y) = f.next(w, 120.0);
            b.add((x, y, w, 120.0), Some(Hit::Curve(slot)), Kind::Curve(slot));
            f.wrap();
        }
        if plug::is(kind) && plug::known(kind).is_none() {
            let (x, y) = f.next(f.width(), 40.0);
            b.text((x, y, f.width(), 40.0), t("lite.studio.plugin.missing"), 12.5, Tone::Muted, At::Left);
        }
        let (lists, knobs) = split_named(self.some_knobs(kind, slot).0);
        for d in lists {
            let s = S::Named(slot.knob(d.key));
            let (x, y) = f.next(96.0, dial::H);
            b.text((x, y, 96.0, 12.0), param_label(d), 10.0, Tone::Muted, At::Left);
            b.select((x, y + 15.0, 96.0, 28.0), s, self.select_label(s));
        }
        if kind == "convolution" {
            let (x, y) = f.next(28.0, dial::H);
            b.icon((x, y + 15.0, 28.0, 28.0), Hit::PickSpace(slot), "ui/folder", false);
        }
        for d in knobs {
            let (x, y) = f.next(dial::W, dial::H);
            b.knob(x, y, slot.knob(d.key), false);
        }
    }

    /// The ports of a module: name, whether it carries control; inputs, then
    /// outputs.
    pub fn ports(kind: &str) -> (Vec<(&'static str, bool)>, Vec<(&'static str, bool)>) {
        let mut ins: Vec<(&'static str, bool)> = grid::module_inputs(kind).iter().map(|n| (*n, false)).collect();
        if grid::module_has_mod(kind) {
            ins.push(("mod", true));
        }
        (ins, grid::module_outputs(kind).iter().map(|n| (*n, *n == "ctrl")).collect())
    }

    pub fn module_h(kind: &str) -> f32 {
        let (lists, knobs) = split_named(grid::module_params(kind));
        let (ins, outs) = Studio::ports(kind);
        let controls = lists.len() as f32 * 32.0 + knobs.len().div_ceil(3) as f32 * (SMALL_H + 2.0);
        (30.0 + controls + 8.0).max(PORT_Y + ins.len().max(outs.len()) as f32 * PORT_DY + 4.0)
    }

    /// A port's center on the patch canvas.
    pub fn port_at(&self, module: usize, port: usize, input: bool) -> Option<(f32, f32)> {
        let m = self.patch.modules.get(module)?;
        Some((m.x + if input { 0.0 } else { MODULE_W }, m.y + PORT_Y + port as f32 * PORT_DY))
    }

    fn build_waveme(&mut self, area: R) {
        let mut b = Build::default();
        self.build_head(&mut b, area, "WaveMe", F::PatchName, &self.patch.name, t("plugin.studio.grid.namePlaceholder"));
        // The palette, under the head.
        let mut f = Flow::new(12.0, 44.0, area.2 - 24.0, 6.0);
        for (i, k) in grid::MODULE_KINDS.iter().enumerate() {
            if *k == "out" {
                continue;
            }
            let label = module_label(k);
            let w = self.text.borrow().width(&label, 12.5, Weight::Medium) + 24.0;
            let (x, y) = f.next(w, 26.0);
            b.zone(Zone::Top).add((x, y, w, 26.0), Some(Hit::AddModule(i as u8)), Kind::Chip { label, on: false, dot: None });
        }
        let head = f.bottom() + 8.0;
        b.zone(Zone::Main);
        let (mut w, mut h) = (area.2, area.3 - head);
        for m in &self.patch.modules {
            w = w.max(m.x + MODULE_W + 40.0);
            h = h.max(m.y + Studio::module_h(&m.kind) + 40.0);
        }
        b.add((0.0, 0.0, w, h), Some(Hit::Canvas), Kind::Cables);
        for (i, m) in self.patch.modules.iter().enumerate() {
            let k = i as u8;
            b.add((m.x, m.y, MODULE_W, Studio::module_h(&m.kind)), Some(Hit::Module(k)), Kind::Module(k));
            if m.kind != "out" {
                b.icon((m.x + MODULE_W - 26.0, m.y + 4.0, 22.0, 22.0), Hit::ModuleRemove(k), "ui/close", false);
            }
            let (lists, knobs) = split_named(grid::module_params(&m.kind));
            let mut y = m.y + 30.0;
            for d in lists {
                let s = S::Named(P::Patch(k, d.key));
                b.select((m.x + 18.0, y, MODULE_W - 36.0, 28.0), s, self.select_label(s));
                y += 32.0;
            }
            for (n, d) in knobs.iter().enumerate() {
                b.knob(m.x + 17.0 + (n % 3) as f32 * 46.0, y + (n / 3) as f32 * (SMALL_H + 2.0), P::Patch(k, d.key), true);
            }
            let (ins, outs) = Studio::ports(&m.kind);
            for (list, input) in [(ins, true), (outs, false)] {
                for p in 0..list.len() {
                    if let Some((x, y)) = self.port_at(i, p, input) {
                        b.add((x - 10.0, y - 9.0, 20.0, 18.0), Some(Hit::Port(k, p as u8, input)), Kind::Line);
                    }
                }
            }
        }
        self.views[V::Build as usize].set(area, (0.0, head), (w, h), b.items);
    }

    /* ── the detail panel ── */

    /// Places the question in the window. A question about unsaved work has
    /// "Save" too: beside the dialog's own two buttons, else on a row under
    /// them, for which the card grows.
    pub fn place_ask(&mut self) {
        let text = self.text.borrow();
        let Some((d, what)) = &mut self.ask else { return };
        d.layout(&text, self.w, self.h);
        if matches!(what, Ask::OpenProject(_) | Ask::NewProject) && save_width(&text) > d.cancel_r.0 - 8.0 - save_left(d) {
            let row = d.ok_r.3 + 8.0;
            let up = (row / 2.0).round();
            d.card.1 -= up;
            d.card.3 += row;
            d.cancel_r.1 -= up;
            d.ok_r.1 -= up;
        }
    }

    pub fn save_first_rect(&self, text: &Text) -> Option<R> {
        let (d, what) = self.ask.as_ref()?;
        if !matches!(what, Ask::OpenProject(_) | Ask::NewProject) {
            return None;
        }
        let (x, w) = (save_left(d), save_width(text));
        Some(if w <= d.cancel_r.0 - 8.0 - x { (x, d.ok_r.1, w, d.ok_r.3) } else { (x, d.ok_r.1 + d.ok_r.3 + 8.0, d.ok_r.0 + d.ok_r.2 - x, d.ok_r.3) })
    }

    /// The strip over the detail panel: its height, two rows where the page's
    /// tools do not fit beside the pages.
    fn build_strip(&mut self, mut area: R) -> f32 {
        let compact = self.compact();
        let mut b = Build::default();
        let mut x = 8.0;
        if self.panes.is_stacked() {
            b.icon((x, 2.0, 32.0, 32.0), Hit::Back, "ui/chevron-left", false);
            x += 36.0;
        }
        for (i, p) in PAGES.iter().enumerate() {
            let (icon, label) = match p {
                Page::Editor => ("ui/pencil", "plugin.studio.panel.editor"),
                Page::Devices => ("ui/layers", "plugin.studio.panel.devices"),
                Page::Mixer => ("ui/channels", "plugin.studio.panel.mixer"),
                Page::Dj => ("ui/speed", "lite.studio.dj.page"),
            };
            if *p == Page::Dj && !self.shows_launcher() {
                continue;
            }
            let on = self.page == *p && (self.detail_open || self.panes.is_stacked());
            if compact {
                b.icon((x, 3.0, 30.0, 30.0), Hit::Page(i as u8), icon, on);
                x += 32.0;
            } else {
                let w = self.text.borrow().width(t(label), 12.5, Weight::Medium) + 24.0;
                b.add((x, 5.0, w, 26.0), Some(Hit::Page(i as u8)), Kind::Chip { label: t(label).into(), on, dot: None });
                x += w + 4.0;
            }
        }
        // Beside the pages and not one of them: it stays open under each.
        let label = t("lite.studio.rec.keyboard");
        if compact {
            b.icon((x, 3.0, 30.0, 30.0), Hit::PianoOpen, "ui/keyboard", self.piano.open);
            x += 32.0;
        } else {
            let w = self.text.borrow().width(label, 12.5, Weight::Medium) + 24.0;
            b.add((x, 5.0, w, 26.0), Some(Hit::PianoOpen), Kind::Chip { label: label.into(), on: self.piano.open, dot: None });
            x += w + 4.0;
        }
        let mut right = area.2 - 8.0;
        if !self.panes.is_stacked() {
            b.icon((right - 28.0, 4.0, 28.0, 28.0), Hit::Collapse, if self.detail_open { "ui/chevron-down" } else { "ui/chevron-up" }, false);
            right -= 34.0;
        }
        x += 10.0;
        let mut h = STRIP_H;
        if self.detail_open || self.panes.is_stacked() {
            let mut tools = self.page_tools(x);
            if tools.iter().any(|i| i.hit.is_some() && i.r.0 + i.r.2 > right) {
                tools = self.page_tools(8.0);
                tools.iter_mut().for_each(|i| i.r.1 += STRIP_H);
                h += STRIP_H;
            }
            // Words end where the row does.
            tools.iter_mut().filter(|i| i.hit.is_none()).for_each(|i| i.r.2 = i.r.2.min((right - i.r.0).max(0.0)));
            b.items.append(&mut tools);
        }
        area.3 = h;
        // What does not fit even so scrolls sideways.
        let w = b.items.iter().fold(0.0f32, |w, i| w.max(i.r.0 + i.r.2));
        self.views[V::Strip as usize].set(area, (0.0, 0.0), (w + 8.0, h), b.items);
        h
    }

    /// The open page's tools for the strip, from `x`.
    fn page_tools(&self, x: f32) -> Vec<Item> {
        let mut b = Build::default();
        match self.page {
            Page::Editor => self.editor_tools(&mut b, x),
            Page::Devices => match self.connect {
                Some(c) => self.connect_tools(&mut b, x, c),
                None => self.voice_tabs(&mut b, x),
            },
            Page::Mixer | Page::Dj => {}
        }
        b.items
    }

    /// The editor's tools: the clip's name, its pattern, the voice's rhythm.
    fn editor_tools(&self, b: &mut Build, mut x: f32) {
        if let Some(a) = self.audio_clip().and_then(|c| c.audio.as_ref()) {
            b.field((x, 4.0, 180.0, 28.0), F::Clip, a.name.clone(), t("plugin.studio.editor.clipName"), 13.0);
            b.text((x + 190.0, 0.0, 400.0, STRIP_H), a.src.clone(), 11.5, Tone::Muted, At::Left);
            return;
        }
        let Some(p) = self.pattern() else { return };
        let playing = self.previewing == Preview::Pattern;
        b.icon((x, 3.0, 30.0, 30.0), Hit::Preview, if playing { "ui/stop" } else { "ui/play" }, playing);
        x += 34.0;
        b.field((x, 4.0, 116.0, 28.0), F::Clip, p.title.clone(), t("plugin.studio.editor.clipName"), 13.0);
        x += 122.0;
        for (s, w) in [(S::Steps, 100.0), (S::Grid, 78.0), (S::Tuning, 88.0), (S::Swing, 118.0)] {
            b.select((x, 4.0, w, 28.0), s, self.select_label(s));
            x += w + 6.0;
        }
        if let Some(c) = self.arr_clip() {
            b.icon((x, 3.0, 30.0, 30.0), Hit::ClipLoop, "ui/loop", c.looped);
            x += 38.0;
        }
        if self.voice().is_some() {
            b.select((x, 4.0, 58.0, 28.0), S::Hits, self.select_label(S::Hits));
            b.select((x + 62.0, 4.0, 58.0, 28.0), S::Rotation, self.select_label(S::Rotation));
            b.icon((x + 124.0, 3.0, 30.0, 30.0), Hit::Fill, "ui/fill", false);
            b.icon((x + 156.0, 3.0, 30.0, 30.0), Hit::Clear, "ui/eraser", false);
            x += 194.0;
        }
        b.icon((x, 3.0, 30.0, 30.0), Hit::SavePattern, "ui/save", false);
    }

    fn voice_tabs(&self, b: &mut Build, mut x: f32) {
        let Some(p) = self.pattern() else { return };
        for (i, v) in p.voices.iter().enumerate() {
            let label = kind_label(&v.kind).to_string();
            let w = self.text.borrow().width(&label, 12.5, Weight::Medium) + 36.0;
            b.add((x, 5.0, w, 26.0), Some(Hit::Voice(i as u8)), Kind::Chip { label, on: i == self.voice, dot: Some(i as u32) });
            x += w + 4.0;
        }
        b.icon((x, 4.0, 28.0, 28.0), Hit::AddVoice, "ui/plus", false);
        if p.own_sound {
            // These knobs turn in this clip alone: a click ends it.
            let label = t("lite.studio.own.chip");
            let w = self.text.borrow().width(label, 13.0, Weight::Medium) + 46.0;
            b.add((x + 40.0, 4.0, w, 28.0), Some(Hit::Rejoin), Kind::Button { label: label.into(), icon: Some(OWN), kind: ButtonKind::Secondary, on: true });
        }
    }

    /// While a line waits for its knob: what to do, a list by name, a way out.
    fn connect_tools(&self, b: &mut Build, mut x: f32, track: usize) {
        if !self.compact() {
            let s = t(if self.link.is_some() { "lite.studio.mod.hint" } else { "lite.studio.connectHint" });
            let w = self.text.borrow().width(s, 12.5, Weight::Medium) + 8.0;
            b.text((x, 0.0, w, STRIP_H), s, 12.5, Tone::Accent, At::Left);
            x += w + 6.0;
        }
        let s = S::Connect(track as u8);
        b.select((x, 4.0, 150.0, 28.0), s, self.select_label(s));
        b.icon((x + 156.0, 4.0, 28.0, 28.0), Hit::ConnectStop, "ui/close", false);
    }

    fn build_detail(&mut self, area: R) {
        match self.page {
            Page::Dj if self.shows_launcher() => self.build_dj(area),
            Page::Dj => self.build_editor(area),
            Page::Editor => self.build_editor(area),
            Page::Devices => self.build_devices(area),
            Page::Mixer => self.build_mixer(area),
        }
    }

    fn message(&mut self, area: R, key: &'static str) {
        let mut b = Build::default();
        b.text((16.0, 0.0, area.2 - 32.0, area.3.min(120.0)), t(key), 13.0, Tone::Muted, At::Center);
        self.views[V::Detail as usize].set(area, (0.0, 0.0), (area.2, 100.0), b.items);
    }

    /// A cell of the editor's grid, in steps.
    pub fn unit(&self) -> f64 {
        crate::params::GRIDS[self.grid_at].0
    }

    /// The width of a step: the steps take the room there is, within reason, and more
    /// when their parts would be too thin to click.
    pub fn step_w(&self) -> f32 {
        let steps = self.pattern().map_or(16, |p| p.steps) as f32;
        let (least, most) = if self.is_roll() && !self.is_hits() { (22.0, 56.0) } else { (26.0, 44.0) };
        let w = self.view(V::Detail).area.2 - self.notes_head();
        (w / steps).floor().clamp(least, most).max((12.0 / self.unit() as f32).ceil())
    }

    /// The step grid's geometry: a row per voice.
    pub fn grid(&self) -> StepGrid {
        let p = self.pattern();
        let cells = (p.map_or(16.0, |p| p.steps as f64) / self.unit() - 0.01).ceil() as usize;
        StepGrid { steps: cells, rows: p.map_or(0, |p| p.voices.len()), cell: (self.step_w() * self.unit() as f32, HIT_H) }
    }

    /// What is beside the notes: names of drums, or keys.
    fn notes_head(&self) -> f32 {
        if self.is_roll() && !self.is_hits() {
            pianoroll::KEYS_W
        } else {
            self.steps_head()
        }
    }

    fn steps_head(&self) -> f32 {
        if self.compact() {
            96.0
        } else {
            148.0
        }
    }

    /// In steps: the notes of a melody by pitch, those of a kit by pad (the first one on
    /// top), those of one drum in a row.
    pub fn roll(&self) -> PianoRoll {
        let steps = self.pattern().map_or(16, |p| p.steps as usize);
        let (low, high, h) = match self.voice() {
            Some(v) if v.kind == "drumkit" => (0, 15, HIT_H),
            Some(v) if edit::is_one_drum(v) => (0, 0, HIT_H),
            _ => (edit::DEG_LO, edit::DEG_HI, 15.0),
        };
        PianoRoll { steps, low, high, cell: (self.step_w(), h) }
    }

    /// The row of a note on the roll.
    pub fn pitch_of(&self, v: &VoiceConfig, n: &NoteOverride) -> i32 {
        match v.kind.as_str() {
            "drumkit" => 15 - n.degree.rem_euclid(16),
            _ if edit::is_one_drum(v) => 0,
            _ => n.degree + self.octave_steps() * n.octave,
        }
    }

    /// The start of the cell at `x` on the roll, in steps.
    pub fn cell_at(&self, x: f32) -> f64 {
        let (unit, steps) = (self.unit(), self.pattern().map_or(16, |p| p.steps) as f64);
        let last = (steps / unit - 0.01).ceil() - 1.0;
        ((x / self.step_w()) as f64 / unit).floor().clamp(0.0, last.max(0.0)) * unit
    }

    /// What is under a point of the roll. Of a short note only the last third is its end.
    pub fn roll_at(&self, notes: &[pianoroll::Note], x: f32, y: f32) -> Option<pianoroll::Hit> {
        let r = self.roll();
        match r.at(notes, x, y) {
            Some(pianoroll::Hit::End(i)) => {
                let (nx, _, w, _) = r.rect(&notes[i]);
                Some(if x > nx + w * 2.0 / 3.0 { pianoroll::Hit::End(i) } else { pianoroll::Hit::Note(i) })
            }
            h => h,
        }
    }

    /// Notes rather than a row of steps for each voice.
    pub fn is_roll(&self) -> bool {
        self.voice().is_some_and(|v| !edit::is_one_drum(v)) || self.pattern().is_some_and(|p| p.voices.len() == 1)
    }

    /// The selected voice is percussion: its notes are hits.
    pub fn is_hits(&self) -> bool {
        self.voice().is_some_and(|v| !edit::is_melodic(&v.kind))
    }

    fn build_editor(&mut self, area: R) {
        if self.audio_clip().is_some() {
            return self.build_audio(area);
        }
        if self.pattern().is_none() {
            return self.message(area, "plugin.studio.empty.selectClip");
        }
        self.views[V::Detail as usize].area = area;
        let mut b = Build::default();
        let head = self.steps_head();
        if self.is_roll() && !self.is_hits() {
            // The voices of the pattern stay at hand in a row over the roll.
            let r = self.roll();
            let (w, h) = r.size();
            let many = self.pattern().is_some_and(|p| p.voices.len() > 1);
            let tabs = if many { 30.0 } else { 0.0 };
            b.zone(Zone::Corner).add((0.0, 0.0, pianoroll::KEYS_W, tabs), None, Kind::Line);
            b.icon((14.0, tabs - 2.0, 24.0, 24.0), Hit::AddVoice, "ui/plus", false);
            b.zone(Zone::Top).add((0.0, tabs, w, stepgrid::NUMBERS_H), None, Kind::StepNumbers);
            if many {
                self.voice_tabs(&mut b, 0.0);
            }
            b.zone(Zone::Left).add((0.0, 0.0, pianoroll::KEYS_W, h), Some(Hit::Keys), Kind::Keys);
            b.zone(Zone::Main).add((0.0, 0.0, w, h), Some(Hit::Roll), Kind::Roll);
            let v = &mut self.views[V::Detail as usize];
            v.set(area, (pianoroll::KEYS_W, tabs + stepgrid::NUMBERS_H), (w, h), b.items);
            return;
        }
        let roll = self.is_roll();
        let g = self.grid();
        let (w, h) = if roll { self.roll().size() } else { g.size() };
        b.zone(Zone::Top).add((0.0, 0.0, w, stepgrid::NUMBERS_H), None, Kind::StepNumbers);
        b.zone(Zone::Left);
        let kit = self.voice().is_some_and(|v| v.kind == "drumkit");
        let mut bottom = h;
        if let Some(p) = self.pattern() {
            if kit {
                if let Some(v) = p.voices.get(self.voice) {
                    for (i, pad) in v.pads.iter().take(16).enumerate() {
                        b.add((2.0, i as f32 * g.cell.1 + 1.0, head - 6.0, g.cell.1 - 2.0), Some(Hit::PadHead(i as u8)), Kind::Chip { label: pad.name.clone(), on: i == self.pad, dot: Some(pad_color(&pad.kind)) });
                    }
                }
                b.zone(Zone::Left);
            }
            for (i, v) in p.voices.iter().enumerate() {
                if kit && i == self.voice && p.voices.len() == 1 {
                    continue;
                }
                let y = if kit { h + 8.0 + i as f32 * 32.0 } else { i as f32 * g.cell.1 };
                let many = p.voices.len() > 1;
                b.add((2.0, y + 1.0, head - if many { 30.0 } else { 6.0 }, g.cell.1 - 2.0), Some(Hit::Voice(i as u8)), Kind::Chip { label: kind_label(&v.kind).into(), on: i == self.voice, dot: Some(i as u32) });
                if many {
                    b.icon((head - 27.0, y + 3.0, 22.0, 24.0), Hit::RemoveVoice(i as u8), "ui/close", false);
                }
                bottom = bottom.max(y + 32.0);
            }
        }
        b.button((4.0, bottom + 4.0, head - 10.0, 28.0), Hit::AddVoice, bare(t("plugin.studio.editor.addVoice")), Some("ui/plus"), ButtonKind::Ghost);
        let (hit, kind) = if roll { (Hit::Roll, Kind::Roll) } else { (Hit::Steps, Kind::Steps) };
        b.zone(Zone::Main).add((0.0, 0.0, w, h), Some(hit), kind);
        self.views[V::Detail as usize].set(area, (head, stepgrid::NUMBERS_H), (w, bottom + 38.0), b.items);
    }

    fn build_audio(&mut self, area: R) {
        let mut b = Build::default();
        let Some(c) = self.audio_clip() else { return };
        let Some(a) = &c.audio else { return };
        let info = self.infos.get(&a.src).and_then(|i| i.as_ref().ok());
        let mut y = 8.0;
        b.add((16.0, y, area.2 - 32.0, 64.0), None, Kind::Waveform);
        y += 74.0;
        let mut f = Flow::new(16.0, y, area.2 - 32.0, 14.0);
        let tempo = a.follow.then_some(P::ClipTempo);
        for p in [P::ClipGain, P::ClipOffset, P::FadeIn, P::FadeOut, P::ClipPitch].into_iter().chain(tempo) {
            let (x, y) = f.next(dial::W, dial::H);
            b.knob(x, y, p, false);
        }
        let dash = || "\u{2014}".to_string();
        let facts = [
            ("plugin.studio.clip.duration", info.map_or_else(dash, |i| crate::actions::clock(i.duration))),
            ("plugin.studio.clip.length", format!("{} {}", crate::params::number((self.clip_beats(c) / 4.0 * 100.0).round() / 100.0), t("plugin.studio.clip.bars"))),
            ("plugin.studio.clip.tempo", info.and_then(|i| i.bpm).map_or_else(dash, |v| format!("{} BPM", crate::params::number(v)))),
            ("plugin.studio.clip.loudness", info.map_or_else(dash, |i| format!("{:.1} LUFS", i.lufs))),
        ];
        for (k, v) in facts {
            let (x, y) = f.next(110.0, dial::H);
            b.text((x, y + 10.0, 110.0, 16.0), t(k), 11.0, Tone::Muted, At::Left);
            b.text((x, y + 28.0, 110.0, 18.0), v, 13.5, Tone::Fg, At::Left);
        }
        y = f.bottom() + 10.0;
        let label = t("lite.studio.clip.follow");
        let w = self.text.borrow().width(label, 12.5, Weight::Medium) + 24.0;
        b.add((16.0, y, w, 32.0), Some(Hit::Follow), Kind::Chip { label: label.into(), on: a.follow, dot: None });
        let mut x = 16.0 + w + 8.0;
        if let Some(bpm) = info.and_then(|i| i.bpm).filter(|v| !a.follow && (v - self.arr.bpm).abs() > 0.05) {
            let label = i18n::tf("plugin.studio.clip.matchTempo", &[("bpm", &crate::params::number(bpm))]);
            let w = self.text.borrow().width(&label, 13.0, Weight::Medium) + 52.0;
            b.button((x, y, w, 32.0), Hit::MatchTempo, label, Some("ui/metronome"), ButtonKind::Secondary);
            x += w + 8.0;
        }
        let label = t("plugin.studio.clip.fullLength");
        let w = self.text.borrow().width(label, 13.0, Weight::Medium) + 52.0;
        if x + w > area.2 - 16.0 && x > 16.0 {
            x = 16.0;
            y += 38.0;
        }
        b.button((x, y, w, 32.0), Hit::WholeFile, label, Some("ui/select-all"), ButtonKind::Secondary);
        y += 44.0;
        if let Some(m) = &a.made {
            // What an AI song was asked with.
            let by = [m.by.as_str(), m.model.as_str()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" \u{b7} ");
            let text = self.text.borrow();
            for (s, tone) in [(i18n::tf("lite.studio.song.made", &[("name", &by)]), Tone::Muted), (m.style.clone(), Tone::Fg), (m.lyrics.clone(), Tone::Fg)] {
                if s.is_empty() {
                    continue;
                }
                let mut lines = Vec::new();
                text.wrap(&s, 12.5, Weight::Regular, area.2 - 32.0, &mut lines);
                let h = lines.len() as f32 * lite_ui::theme::line(17.0);
                b.add((16.0, y, area.2 - 32.0, h), None, Kind::Note { s, tone });
                y += h + 8.0;
            }
        }
        self.views[V::Detail as usize].set(area, (0.0, 0.0), (area.2, y), b.items);
    }

    /* ── devices ── */

    /// A device card at `x`: its title row, then its lists and knobs in
    /// columns down to `h`. Its width.
    #[allow(clippy::too_many_arguments)]
    fn card(&self, b: &mut Build, x: f32, h: f32, title: &str, color: u32, faded: bool, tools: &[(Hit, &'static str, bool)], lists: &[S], knobs: &[P]) -> f32 {
        self.card_with(b, x, h, title, color, faded, tools, lists, knobs, 0.0)
    }

    /// The same, with `room` left free on its right.
    fn card_with(&self, b: &mut Build, x: f32, h: f32, title: &str, color: u32, faded: bool, tools: &[(Hit, &'static str, bool)], lists: &[S], knobs: &[P], room: f32) -> f32 {
        let rows = (((h - 38.0) / (dial::H + 4.0)).floor() as usize).max(1);
        let step = dial::W + 6.0;
        let list_cols = lists.len().div_ceil(rows * 2);
        let cols = knobs.len().div_ceil(rows);
        let title_w = self.text.borrow().width(title, 12.5, Weight::Medium) + 30.0 + tools.len() as f32 * 24.0;
        let w = (list_cols as f32 * 112.0 + cols as f32 * step + 16.0 + room).max(title_w + 10.0).round();
        b.add((x, 6.0, w, h - 12.0), None, Kind::Card { dot: Some(color), faded });
        b.text((x + 22.0, 8.0, title_w, 22.0), title, 12.5, Tone::Fg, At::Left);
        for (i, (hit, icon, on)) in tools.iter().enumerate() {
            b.icon((x + w - 28.0 - i as f32 * 24.0, 8.0, 22.0, 22.0), *hit, icon, *on);
        }
        for (i, s) in lists.iter().enumerate() {
            let (cx, cy) = (x + 10.0 + (i / (rows * 2)) as f32 * 112.0, 34.0 + (i % (rows * 2)) as f32 * (dial::H + 4.0) / 2.0);
            b.select((cx, cy, 104.0, 28.0), *s, self.select_label(*s));
        }
        let left = x + 8.0 + list_cols as f32 * 112.0;
        for (i, p) in knobs.iter().enumerate() {
            let (cx, cy) = (left + (i / rows) as f32 * step, 34.0 + (i % rows) as f32 * (dial::H + 4.0));
            b.knob(cx, cy, *p, false);
        }
        w
    }

    /// The sound in hand of a drum kit, as if it were an instrument of its own: its
    /// parameters, its level and place, its effects. Where they end.
    fn pad_cards(&self, b: &mut Build, mut x: f32, h: f32, v: &lite_studio_core::engine::VoiceConfig) -> f32 {
        let Some(p) = v.pads.get(self.pad) else { return x };
        let gap = 8.0;
        let defs = voices::param_defs_for(&p.kind);
        let mut groups: Vec<&str> = Vec::new();
        for d in defs {
            if !groups.contains(&d.group) {
                groups.push(d.group);
            }
        }
        for g in groups {
            let (lists, knobs): (Vec<&ParamDef>, Vec<&ParamDef>) = defs.iter().filter(|d| d.group == g).partition(|d| !d.choices.is_empty());
            let lists: Vec<S> = lists.iter().map(|d| S::Named(P::Pad(d.key))).collect();
            let knobs: Vec<P> = knobs.iter().map(|d| P::Pad(d.key)).collect();
            x += self.card(b, x, h, &format!("{} \u{b7} {g}", p.name), device(g), false, &[], &lists, &knobs) + gap;
        }
        for (i, e) in p.fx.iter().enumerate() {
            let n = i as u8;
            let (lists, knobs) = split_named(fx::param_defs(&e.kind));
            let lists: Vec<S> = lists.iter().map(|d| S::Named(P::PadFx(n, d.key))).collect();
            let knobs: Vec<P> = knobs.iter().map(|d| P::PadFx(n, d.key)).collect();
            let tools = [(Hit::PadFxRemove(n), "ui/close", false), (Hit::PadFxPower(n), "ui/power", !e.bypass)];
            x += self.fx_card(b, x, h, e, Slot::Pad(n), &tools, &lists, &knobs) + gap;
        }
        if p.fx.len() < edit::MAX_FX {
            b.select((x, h / 2.0 - 15.0, 140.0, 30.0), S::AddPadFx, bare(&self.select_label(S::AddPadFx)));
            x += 140.0 + gap;
        }
        x + self.card(b, x, h, &format!("{} \u{b7} {}", p.name, t("plugin.studio.device.output")), 7, false, &[], &[], &[P::PadLevel, P::PadPan]) + gap
    }

    /// The row of a note effect, over it what its bars show.
    fn note_row(&self, b: &mut Build, r: R, m: &lite_studio_core::engine::MidiFxConfig, at: NoteFx) {
        let (lanes, shown) = (notes_fx::lanes(&m.kind), self.row_lane_of(m));
        let w = (r.2 + 4.0) / lanes.len().max(1) as f32;
        for (i, lane) in lanes.iter().enumerate() {
            b.add((r.0 + i as f32 * w, r.1, w - 4.0, 24.0), Some(Hit::RowLane(i as u8)), Kind::Chip { label: notes_fx::lane_label(&m.kind, lane).into(), on: *lane == shown, dot: None });
        }
        b.add((r.0, r.1 + 30.0, r.2, r.3 - 30.0), Some(Hit::NoteRow(at)), Kind::NoteRow(at));
    }

    /// An effect's card: an equalizer with its curve, a reverb with the way to
    /// its recorded space.
    #[allow(clippy::too_many_arguments)]
    fn fx_card(&self, b: &mut Build, x: f32, h: f32, e: &lite_studio_core::engine::EffectConfig, slot: Slot, tools: &[(Hit, &'static str, bool)], lists: &[S], knobs: &[P]) -> f32 {
        let mut tools = tools.to_vec();
        let mut room = 0.0;
        match e.kind.as_str() {
            "eq" => room = 330.0,
            "convolution" => {
                tools.push((Hit::PickSpace(slot), "ui/folder", false));
            }
            _ => {}
        }
        let (_, page, pages) = self.some_knobs(&e.kind, slot);
        let mut title = crate::params::fx_title(e).to_string();
        if pages > 1 {
            title += &format!(" \u{b7} {}/{pages}", page + 1);
            tools.push((Hit::MoreKnobs(slot, true), "ui/chevron-right", false));
            tools.push((Hit::MoreKnobs(slot, false), "ui/chevron-left", false));
        }
        let gone = plug::is(&e.kind) && plug::known(&e.kind).is_none();
        if gone {
            room = 210.0;
        }
        let w = self.card_with(b, x, h, &title, device(&e.kind), e.bypass || gone, &tools, lists, knobs, room);
        if gone {
            b.text((x + 10.0, 38.0, w - 20.0, 40.0), t("lite.studio.plugin.missing"), 12.5, Tone::Muted, At::Left);
            return w;
        }
        if room > 0.0 {
            b.add((x + w - room - 2.0, 38.0, room - 8.0, h - 54.0), Some(Hit::Curve(slot)), Kind::Curve(slot));
        }
        w
    }

    /// The controls of a plug-in that is a clip's instrument.
    fn plugin_voice(&self, b: &mut Build, x: f32, h: f32, kind: &str) -> f32 {
        let Some(k) = plug::known(kind) else {
            let w = self.card_with(b, x, h, kind_label(kind), 1, true, &[], &[], &[], 210.0);
            b.text((x + 10.0, 38.0, w - 20.0, 40.0), t("lite.studio.plugin.missing"), 12.5, Tone::Muted, At::Left);
            return w;
        };
        let (defs, page, pages) = self.some_knobs(kind, INSTRUMENT);
        let (lists, knobs) = split_named(defs);
        let lists: Vec<S> = lists.iter().map(|d| S::Named(P::Synth(d.key))).collect();
        let knobs: Vec<P> = knobs.iter().map(|d| P::Synth(d.key)).collect();
        let mut title = if k.vendor.is_empty() { k.name } else { k.vendor }.to_string();
        let mut tools = Vec::new();
        if pages > 1 {
            title += &format!(" \u{b7} {}/{pages}", page + 1);
            tools = vec![(Hit::MoreKnobs(INSTRUMENT, true), "ui/chevron-right", false), (Hit::MoreKnobs(INSTRUMENT, false), "ui/chevron-left", false)];
        }
        self.card(b, x, h, &title, device("Oscillator"), false, &tools, &lists, &knobs)
    }

    /// A track's own devices: its inserts, then its place in the mix.
    fn track_cards(&self, b: &mut Build, mut x: f32, h: f32, t: usize) -> f32 {
        let Some(tr) = self.arr.tracks.get(t) else { return x };
        let (n, gap) = (t as u8, 8.0);
        for (i, e) in tr.fx.iter().enumerate() {
            let i = i as u8;
            let (lists, knobs) = split_named(self.some_knobs(&e.kind, Slot::Track(n, i)).0);
            let mut lists: Vec<S> = lists.iter().map(|d| S::Named(P::TrackFx(n, i, d.key))).collect();
            if fx::listens(&e.kind) {
                lists.push(S::Side(n, i));
            }
            let knobs: Vec<P> = knobs.iter().map(|d| P::TrackFx(n, i, d.key)).collect();
            let tools = [(Hit::InsertRemove(Owner::Track(n), i), "ui/close", false), (Hit::InsertPower(Owner::Track(n), i), "ui/power", !e.bypass)];
            x += self.fx_card(b, x, h, e, Slot::Track(n, i), &tools, &lists, &knobs) + gap;
        }
        if tr.fx.len() < edit::MAX_FX {
            b.select((x, h / 2.0 - 15.0, 140.0, 30.0), S::AddTrackFx(n), bare(&self.select_label(S::AddTrackFx(n))));
            x += 140.0 + gap;
        }
        // Its place in the mix: level and pan above the two sends, then those
        // to buses.
        let step = dial::W + 6.0;
        let knobs: Vec<P> = [P::Level(n), P::SendReverb(n), P::Pan(n), P::SendDelay(n)].into_iter().chain((0..tr.to.len()).map(|k| P::To(n, k as u8))).collect();
        let w = (knobs.len().div_ceil(2) as f32 * step + 16.0).max(self.text.borrow().width(&tr.name, 12.5, Weight::Medium) + 40.0).round();
        b.add((x, 6.0, w, h - 12.0), None, Kind::Card { dot: Some(tr.color), faded: false });
        b.text((x + 22.0, 8.0, w - 30.0, 22.0), &tr.name, 12.5, Tone::Fg, At::Left);
        for (i, p) in knobs.into_iter().enumerate() {
            b.knob(x + 8.0 + (i / 2) as f32 * step, 34.0 + (i % 2) as f32 * (dial::H + 4.0), p, false);
        }
        x += w + gap;
        for (m, md) in tr.mods.iter().enumerate() {
            let i = m as u8;
            let (lists, knobs) = split_named(mods::param_defs(&md.kind));
            let mut lists: Vec<S> = lists.iter().map(|d| S::Named(P::Mod(n, i, d.key))).collect();
            match md.kind.as_str() {
                "steps" => lists.push(S::ModCount(n, i)),
                "follower" => lists.push(S::ModSide(n, i)),
                _ => {}
            }
            let own = knobs.iter().map(|d| P::Mod(n, i, d.key));
            let knobs: Vec<P> = own.chain((0..md.to.len()).map(|k| P::ModTo(n, i, k as u8))).collect();
            let linking = self.connect == Some(t) && self.link == Some(i);
            let tools = [(Hit::ModRemove(n, i), "ui/close", false), (Hit::ModPower(n, i), "ui/power", !md.bypass), (Hit::ModLink(n, i), "ui/link", linking)];
            let room = if md.kind == "steps" { (md.steps.len() as f32 * 10.0).max(160.0) + 8.0 } else { 0.0 };
            let w = self.card_with(b, x, h, &crate::params::mod_label(&md.kind), device("LFO"), md.bypass, &tools, &lists, &knobs, room);
            if room > 0.0 {
                b.add((x + w - room - 4.0, 38.0, room - 4.0, h - 54.0), Some(Hit::Bars(n, i)), Kind::Bars(n, i));
            }
            x += w + gap;
        }
        if tr.mods.len() < mods::MAX_MODS {
            b.select((x, h / 2.0 - 15.0, 140.0, 30.0), S::AddMod(n), self.select_label(S::AddMod(n)));
            x += 140.0 + gap;
        }
        x
    }

    fn build_devices(&mut self, area: R) {
        // A track that plays files, or has nothing selected to edit, shows
        // its own devices.
        let lone = self.audio_clip().and_then(|c| edit::track_of(&self.arr, c)).or(self.connect.filter(|_| self.voice().is_none()));
        let lone = if let Sel::Bus(t) = self.sel { Some(t) } else { lone };
        if let Some(t) = lone {
            let mut b = Build::default();
            let h = area.3.clamp(120.0, 270.0);
            let x = self.track_cards(&mut b, 8.0, h, t);
            self.views[V::Detail as usize].set(area, (0.0, 0.0), (x, h), b.items);
            return;
        }
        let Some(v) = self.voice() else {
            return self.message(area, "plugin.studio.empty.selectClipDevices");
        };
        let mut b = Build::default();
        let h = area.3.clamp(120.0, 270.0);
        let mut x = 8.0;
        let gap = 8.0;
        // The instrument: what it is, where it plays, its presets.
        let melodic = edit::is_melodic(&v.kind);
        let knobs: &[P] = if melodic { &[P::VOctave, P::VDegree] } else { &[] };
        let tools = [(Hit::SavePreset, "ui/star", false), (Hit::Presets, "ui/list", false)];
        x += self.card(&mut b, x, h, kind_label(&v.kind), if voices::is_drum(&v.kind) { 0 } else { 1 }, false, &tools, &[S::Kind], knobs) + gap;
        if v.kind == "drumkit" {
            let (cw, ch) = (74.0, ((h - 44.0) / 4.0).floor().min(40.0));
            let w = cw * 4.0 + 148.0;
            b.add((x, 6.0, w, h - 12.0), None, Kind::Card { dot: Some(0), faded: false });
            for (i, p) in v.pads.iter().take(16).enumerate() {
                b.add((x + 10.0 + (i % 4) as f32 * cw, 14.0 + (i / 4) as f32 * ch, cw - 4.0, ch - 4.0), Some(Hit::Pad(i as u8)), Kind::Chip { label: p.name.clone(), on: i == self.pad, dot: Some(pad_color(&p.kind)) });
            }
            let px = x + 18.0 + cw * 4.0;
            b.text((px, 12.0, 120.0, 18.0), i18n::tf("plugin.studio.device.pad", &[("n", &(self.pad + 1).to_string())]), 11.5, Tone::Muted, At::Left);
            b.field((px, 34.0, 120.0, 28.0), F::Pad, v.pads.get(self.pad).map_or("", |p| &p.name), "", 13.0);
            b.select((px, 68.0, 120.0, 28.0), S::PadKind, self.select_label(S::PadKind));
            x += w + gap;
            x = self.pad_cards(&mut b, x, h, v) + 4.0 * gap;
        }
        if plug::is(&v.kind) {
            x += self.plugin_voice(&mut b, x, h, &v.kind) + gap;
        }
        // One card per group of its parameters.
        let defs = if plug::is(&v.kind) { &[] } else { voices::param_defs_for(&v.kind) };
        let mut groups: Vec<&str> = Vec::new();
        for d in defs {
            if !groups.contains(&d.group) {
                groups.push(d.group);
            }
        }
        for g in groups {
            let of = |named: bool| defs.iter().filter(move |d| d.group == g && d.choices.is_empty() != named);
            let lists: Vec<S> = of(true).map(|d| S::Named(P::Synth(d.key))).collect();
            let knobs: Vec<P> = of(false).map(|d| P::Synth(d.key)).collect();
            if v.kind == "sample" && g == "Sampler" {
                // Only what counts for how it is cut.
                let how = edit::knob_value(v, "slice");
                let knobs: Vec<P> = knobs.into_iter().filter(|p| !matches!(p, P::Synth("sense") if how != sample::ATTACKS) && !matches!(p, P::Synth("parts") if how != sample::EQUAL)).collect();
                let room = 340.0;
                let file = v.sample.as_ref().map(|s| lite_studio_core::sound::stem(s.src.rsplit('/').next().unwrap_or("")).to_string());
                let w = self.card_with(&mut b, x, h, file.as_deref().unwrap_or(g), device(g), false, &[(Hit::PickSound, "ui/folder", false)], &lists, &knobs, room);
                b.add((x + w - room - 2.0, 38.0, room - 8.0, h - 54.0), Some(Hit::Sound), Kind::Sound);
                x += w + gap;
                continue;
            }
            x += self.card(&mut b, x, h, g, device(g), false, &[], &lists, &knobs) + gap;
        }
        for (i, m) in v.midi.iter().enumerate() {
            let at = NoteFx { mine: false, i: i as u8 };
            let (lists, knobs) = notes_fx::controls(m);
            let lists: Vec<S> = lists.into_iter().map(|k| S::Named(at.knob(k))).collect();
            let knobs: Vec<P> = knobs.into_iter().map(|k| at.knob(k)).collect();
            let room = if notes_fx::columns(m) > 0 { notes_fx::WIDTH } else { 0.0 };
            let tools = [(Hit::MidiRemove(i as u8), "ui/close", false)];
            let w = self.card_with(&mut b, x, h, &notes_fx::label(&m.kind), device("MIDI"), false, &tools, &lists, &knobs, room);
            if room > 0.0 {
                self.note_row(&mut b, (x + w - room - 2.0, 34.0, room - 8.0, h - 50.0), m, at);
            }
            x += w + gap;
        }
        for (i, e) in v.fx.iter().enumerate() {
            let n = i as u8;
            let (lists, knobs) = split_named(fx::param_defs(&e.kind));
            let lists: Vec<S> = lists.iter().map(|d| S::Named(P::VFx(n, d.key))).collect();
            let knobs: Vec<P> = knobs.iter().map(|d| P::VFx(n, d.key)).collect();
            let tools = [(Hit::FxRemove(n), "ui/close", false), (Hit::FxPower(n), "ui/power", !e.bypass)];
            x += self.fx_card(&mut b, x, h, e, Slot::Voice(n), &tools, &lists, &knobs) + gap;
        }
        // What can be added, one over the other: an effect on the sound, one on the notes.
        let add: Vec<S> = [(v.fx.len() < edit::MAX_FX, S::AddFx), (v.midi.len() < notes_fx::MAX, S::AddMidi)].into_iter().filter(|a| a.0).map(|a| a.1).collect();
        for (i, s) in add.iter().enumerate() {
            b.select((x, h / 2.0 - 18.0 * add.len() as f32 + 3.0 + i as f32 * 36.0, 140.0, 30.0), *s, bare(&self.select_label(*s)));
        }
        if !add.is_empty() {
            x += 140.0 + gap;
        }
        x += self.card(&mut b, x, h, t("plugin.studio.device.output"), 7, false, &[], &[], &[P::VLevel, P::VPan, P::VAccent]) + gap;
        let bus: Vec<P> = crate::params::BUS.iter().map(|d| P::Bus(d.key)).collect();
        x += self.card(&mut b, x, h, t("plugin.studio.device.patternBus"), 5, false, &[], &[], &bus) + gap;
        // The arranger's track, after the clip's instrument.
        if let Some(t) = self.arr_clip().and_then(|c| edit::track_of(&self.arr, c)) {
            x = self.track_cards(&mut b, x, h, t);
        }
        // Eight macros, each with the knobs it drives under it.
        let mw = 156.0;
        let w = mw * 8.0 + 12.0;
        b.add((x, 6.0, w, h - 12.0), None, Kind::Card { dot: Some(device("macro")), faded: false });
        b.text((x + 22.0, 8.0, 200.0, 22.0), t("plugin.studio.device.macros"), 12.5, Tone::Fg, At::Left);
        for m in 0..8u8 {
            let mx = x + 8.0 + m as f32 * mw;
            b.knob(mx, 34.0, P::Macro(m), false);
            b.icon((mx + dial::W + 4.0, 48.0, 24.0, 24.0), Hit::MacroAdd(m), "ui/plus", false);
            let entries = v.macros.get(m as usize).map_or(0, |m| m.entries.len());
            for e in 0..entries.min(6) {
                let (n, ey) = (e as u8, 110.0 + e as f32 * (SMALL_H + 2.0));
                b.select((mx, ey + 4.0, 82.0, 26.0), S::MacroPath(m, n), self.select_label(S::MacroPath(m, n)));
                b.knob(mx + 82.0, ey - 4.0, P::MacroAmount(m, n), true);
                b.icon((mx + 128.0, ey + 6.0, 20.0, 20.0), Hit::MacroRemove(m, n), "ui/close", false);
            }
        }
        x += w + gap;
        // A long macro list goes on below the panel.
        let entries = v.macros.iter().map(|m| m.entries.len().min(6)).max().unwrap_or(0);
        let deep = 110.0 + entries as f32 * (SMALL_H + 2.0) + 12.0;
        let content = if entries > 0 { deep.max(h) } else { h };
        if content > h {
            for i in b.items.iter_mut().filter(|i| matches!(i.kind, Kind::Card { .. })) {
                i.r.3 = content - 12.0;
            }
        }
        self.views[V::Detail as usize].set(area, (0.0, 0.0), (x, content), b.items);
    }

    /* ── the launcher's live effects ── */

    fn build_dj(&mut self, area: R) {
        let mut b = Build::default();
        let h = area.3.clamp(232.0, 270.0);
        let (mut x, gap) = (8.0, 8.0);
        let switch = |b: &mut Build, r: R, t: u8, k: Dj, label: &str, on: bool, to: f32| {
            b.add(r, Some(Hit::DjSwitch(t, k, (to * 1000.0) as u16)), Kind::Pad { label: label.into(), on });
        };
        let hold = |b: &mut Build, r: R, t: u8, k: Dj, label: &str, on: bool, v: f32| {
            b.add(r, Some(Hit::DjHold(t, k, (v * 1000.0) as u16)), Kind::Pad { label: label.into(), on });
        };
        let held = match self.drag {
            Some(Drag::Hold { track, key }) => Some((track, key, self.dj_value(track, key))),
            _ => None,
        };
        for (i, tr) in self.lch.tracks.iter().take(dj::TRACKS).enumerate() {
            let n = i as u8;
            let (v, w) = (self.dj.tracks[i], 216.0);
            b.add((x, 6.0, w, h - 12.0), None, Kind::Card { dot: Some(tr.color), faded: false });
            b.add((x + 22.0, 8.0, w - 30.0, 22.0), Some(Hit::DjTarget(n)), Kind::Chip { label: tr.name.clone(), on: self.dj_track == n, dot: None });
            for (k, key) in [Dj::Filter, Dj::Echo, Dj::Reverb, Dj::Gate].into_iter().enumerate() {
                b.knob(x + 10.0 + k as f32 * 50.0, 32.0, P::Dj(n, key), true);
            }
            let y = 32.0 + SMALL_H + 8.0;
            b.select((x + 8.0, y, 66.0, 26.0), S::GateRate(n), self.select_label(S::GateRate(n)));
            switch(&mut b, (x + 78.0, y, 54.0, 26.0), n, Dj::LowCut, t("lite.studio.dj.lowCut"), v.low_cut, if v.low_cut { 0.0 } else { 1.0 });
            for (k, (side, label)) in [(1u8, "A"), (2, "B")].into_iter().enumerate() {
                switch(&mut b, (x + 138.0 + k as f32 * 36.0, y, 34.0, 26.0), n, Dj::Side, label, v.side == side, if v.side == side { 0.0 } else { side as f32 });
            }
            let y = y + 34.0;
            for (k, (beats, label)) in [(4.0, "1/1"), (1.0, "1/4"), (0.5, "1/8"), (0.25, "1/16"), (0.125, "1/32")].into_iter().enumerate() {
                let on = held == Some((n, Dj::Repeat, beats));
                hold(&mut b, (x + 8.0 + k as f32 * 40.5, y, 38.0, 30.0), n, Dj::Repeat, label, on, beats);
            }
            let y = y + 34.0;
            hold(&mut b, (x + 8.0, y, 98.0, 30.0), n, Dj::Reverse, t("lite.studio.dj.reverse"), v.reverse, 1.0);
            hold(&mut b, (x + 110.0, y, 98.0, 30.0), n, Dj::Freeze, t("lite.studio.dj.freeze"), v.freeze, 1.0);
            x += w + gap;
        }
        // The master.
        let w = 216.0;
        let m = self.dj.master;
        b.add((x, 6.0, w, h - 12.0), None, Kind::Card { dot: Some(3), faded: false });
        b.text((x + 22.0, 8.0, 100.0, 22.0), t("plugin.studio.mixer.mainName"), 12.5, Tone::Fg, At::Left);
        b.add((x + w - 72.0, 8.0, 64.0, 22.0), Some(Hit::DjDrop), Kind::Pad { label: t("lite.studio.dj.drop").into(), on: false });
        b.knob(x + 10.0, 32.0, P::Dj(0, Dj::MasterFilter), true);
        b.knob(x + 60.0, 32.0, P::Dj(0, Dj::Crossfade), true);
        hold(&mut b, (x + 116.0, 36.0, 92.0, 30.0), 0, Dj::TapeStop, t("lite.studio.dj.tape"), m.tape, 1.0);
        let y = 32.0 + SMALL_H + 8.0;
        let bars = crate::params::RISERS[self.riser_bars] as f32;
        switch(&mut b, (x + 8.0, y, 98.0, 28.0), 0, Dj::Riser, t("lite.studio.dj.riser"), m.riser > 0.0, if m.riser > 0.0 { 0.0 } else { bars });
        b.select((x + 110.0, y + 1.0, 98.0, 26.0), S::RiserBars, self.select_label(S::RiserBars));
        let y = y + 40.0;
        b.text((x + 10.0, y, 96.0, 26.0), t("lite.studio.dj.quant"), 11.5, Tone::Muted, At::Left);
        b.select((x + 110.0, y, 98.0, 26.0), S::Quant, self.select_label(S::Quant));
        x += w + gap;
        // One finger, two effects: the chosen track's filter and echo.
        if let Some(tr) = self.lch.tracks.get(self.dj_track as usize) {
            let w = h - 40.0;
            b.add((x, 6.0, w + 16.0, h - 12.0), None, Kind::Card { dot: Some(tr.color), faded: false });
            b.text((x + 22.0, 8.0, w - 10.0, 22.0), format!("{} \u{b7} XY", tr.name), 12.5, Tone::Fg, At::Left);
            b.add((x + 8.0, 32.0, w, h - 46.0), Some(Hit::DjXy), Kind::Xy);
            x += w + 16.0 + gap;
        }
        self.views[V::Detail as usize].set(area, (0.0, 0.0), (x, h), b.items);
    }

    /* ── mixer ── */

    fn inserts(&self, b: &mut Build, x: f32, y: f32, owner: Owner, list: &[lite_studio_core::engine::EffectConfig]) {
        for (i, e) in list.iter().enumerate() {
            let (n, iy) = (i as u8, y + i as f32 * 21.0);
            b.icon((x, iy, 18.0, 19.0), Hit::InsertPower(owner, n), "ui/power", !e.bypass);
            b.add((x + 19.0, iy, 62.0, 19.0), Some(Hit::Insert(owner, n)), Kind::Chip { label: fx::label(&e.kind).into(), on: self.insert == Some((owner, n)), dot: None });
            b.icon((x + 82.0, iy + 1.0, 17.0, 17.0), Hit::InsertRemove(owner, n), "ui/close", false);
        }
        if list.len() < edit::MAX_FX {
            let s = match owner {
                Owner::Track(t) => S::AddTrackFx(t),
                Owner::Master => S::AddMasterFx,
            };
            b.select((x, y + list.len() as f32 * 21.0 + 2.0, 98.0, 24.0), s, bare(&self.select_label(s)));
        }
    }

    fn build_mixer(&mut self, area: R) {
        // The open insert's knobs take the right side, or the top when narrow.
        let open = self.insert.filter(|(o, i)| self.insert_list(*o).is_some_and(|l| (*i as usize) < l.len()));
        self.insert = open;
        let mut area = area;
        if let Some((o, i)) = open {
            let list = self.insert_list(o).unwrap_or(&[]);
            let e = &list[i as usize];
            let who = match o {
                Owner::Track(t) => self.arr.tracks[t as usize].name.clone(),
                Owner::Master => t("plugin.studio.mixer.mainName").into(),
            };
            let wide = area.2 >= 760.0;
            let w = if wide { 300.0 } else { area.2 };
            let mut b = Build::default();
            let slot = match o {
                Owner::Track(t) => Slot::Track(t, i),
                Owner::Master => Slot::Master(i),
            };
            let (_, page, pages) = self.some_knobs(&e.kind, slot);
            let mut title = format!("{who} \u{b7} {}", crate::params::fx_title(e));
            if pages > 1 {
                title += &format!(" \u{b7} {}/{pages}", page + 1);
                b.icon((w - 62.0, 3.0, 26.0, 26.0), Hit::MoreKnobs(slot, true), "ui/chevron-right", false);
                b.icon((w - 88.0, 3.0, 26.0, 26.0), Hit::MoreKnobs(slot, false), "ui/chevron-left", false);
            }
            b.text((12.0, 0.0, w - if pages > 1 { 102.0 } else { 48.0 }, 32.0), title, 12.5, Tone::Fg, At::Left);
            b.icon((w - 34.0, 3.0, 26.0, 26.0), Hit::InsertClose, "ui/close", false);
            let mut f = Flow::new(10.0, 36.0, w - 20.0, 8.0);
            let kind = e.kind.clone();
            if let Owner::Track(n) = o {
                if fx::listens(&kind) {
                    let (x, y) = f.next(96.0, dial::H);
                    b.text((x, y, 96.0, 12.0), t("lite.studio.bus.hears"), 10.0, Tone::Muted, At::Left);
                    b.select((x, y + 15.0, 96.0, 28.0), S::Side(n, i), self.select_label(S::Side(n, i)));
                }
            }
            self.fx_controls(&mut b, &mut f, &kind, slot);
            let bottom = f.bottom() + 10.0;
            let r = if wide { (area.0 + area.2 - w, area.1, w, area.3) } else { (area.0, area.1, w, bottom.min(area.3 * 0.55)) };
            self.views[V::Insert as usize].set(r, (0.0, 0.0), (w, bottom), b.items);
            area = if wide { (area.0, area.1, area.2 - w - 1.0, area.3) } else { (area.0, area.1 + r.3, area.2, area.3 - r.3) };
        }
        let mut b = Build::default();
        let h = area.3.clamp(206.0, 270.0);
        let gap = 6.0;
        let mut x = 8.0;
        let strip = |b: &mut Build, x: f32, w: f32, dot: Option<u32>, faded: bool| b.add((x, 6.0, w, h - 12.0), None, Kind::Card { dot, faded });
        let fy = 34.0;
        let fh = h - fy - 24.0;
        for (i, tr) in self.arr.tracks.iter().enumerate() {
            let n = i as u8;
            // Two sends and the pan in a column; the sends to buses after it.
            let sw = 212.0 + tr.to.len().div_ceil(3) as f32 * 48.0;
            strip(&mut b, x, sw, Some(tr.color), !lite_studio_core::live::is_open(&self.arr, tr));
            b.text((x + 22.0, 8.0, sw - 78.0, 22.0), tr.name.clone(), 12.5, Tone::Fg, At::Left);
            b.letter(x + sw - 52.0, 9.0, Hit::Mute(n), "M", tr.mute, false);
            b.letter(x + sw - 28.0, 9.0, Hit::Solo(n), "S", tr.solo, true);
            self.inserts(&mut b, x + 8.0, fy, Owner::Track(n), &tr.fx);
            for (k, p) in [P::SendReverb(n), P::SendDelay(n), P::Pan(n)].into_iter().chain((0..tr.to.len()).map(|k| P::To(n, k as u8))).enumerate() {
                b.knob(x + 110.0 + (k / 3) as f32 * 48.0, fy - 2.0 + (k % 3) as f32 * SMALL_H, p, true);
            }
            let below = fy + tr.fx.len() as f32 * 21.0 + if tr.fx.len() < edit::MAX_FX { 28.0 } else { 2.0 };
            for (k, s) in [S::AddSend(n), S::Out(n)].into_iter().enumerate() {
                b.select((x + 8.0, below + k as f32 * 26.0, 98.0, 24.0), s, bare(&self.select_label(s)));
            }
            b.add((x + sw - 54.0, fy, 50.0, fh), Some(Hit::Fader(P::Level(n))), Kind::Fader { p: P::Level(n), meter: M::Track(n) });
            if let Some((_, l)) = self.measure.as_ref().and_then(|m| m.tracks.iter().find(|(id, _)| *id == tr.id)) {
                b.text((x + 8.0, (h - 26.0).max(below + 54.0), 96.0, 16.0), format!("{l:.1} LUFS"), 10.5, Tone::Muted, At::Left);
            }
            x += sw + gap;
        }
        // The returns.
        for (title, knobs, level, meter, hit) in [
            (t("plugin.studio.mixer.reverbReturn"), &["size", "damping", "predelay", "width"][..], P::ReverbLevel, M::Reverb, true),
            (t("plugin.studio.mixer.delayReturn"), &["feedback", "damp", "ping_pong"][..], P::DelayLevel, M::Delay, false),
        ] {
            let w = 162.0;
            strip(&mut b, x, w, Some(device(if hit { "reverb" } else { "delay" })), false);
            b.text((x + 22.0, 8.0, w - 30.0, 22.0), title, 12.5, Tone::Fg, At::Left);
            let mut y = fy - 2.0;
            if !hit {
                b.select((x + 8.0, fy, 92.0, 26.0), S::DelaySync, self.select_label(S::DelaySync));
                y += 32.0;
            }
            for (k, key) in knobs.iter().enumerate() {
                let p = if hit { P::Reverb(key) } else { P::Delay(key) };
                b.knob(x + 8.0 + (k % 2) as f32 * 48.0, y + (k / 2) as f32 * SMALL_H, p, true);
            }
            b.add((x + w - 54.0, fy, 50.0, fh), Some(Hit::Fader(level)), Kind::Fader { p: level, meter });
            x += w + gap;
        }
        // The master.
        let w = 268.0;
        strip(&mut b, x, w, Some(3), false);
        b.text((x + 22.0, 8.0, 120.0, 22.0), t("plugin.studio.mixer.mainName"), 12.5, Tone::Fg, At::Left);
        self.inserts(&mut b, x + 8.0, fy, Owner::Master, &self.arr.master_fx);
        for (k, key) in ["glue", "ceiling", "master_width", "master_drive"].into_iter().enumerate() {
            b.knob(x + 110.0 + (k % 2) as f32 * 48.0, fy - 2.0 + (k / 2) as f32 * SMALL_H, P::Main(key), true);
        }
        b.select((x + 110.0, fy + 2.0 * SMALL_H + 2.0, 94.0, 26.0), S::Loudness, self.select_label(S::Loudness));
        if let Some(m) = &self.measure {
            let y = fy + 2.0 * SMALL_H + 30.0;
            b.text((x + 110.0, y, 100.0, 14.0), format!("{:.1} LUFS", m.lufs), 10.5, Tone::Muted, At::Left);
            b.text((x + 110.0, y + 14.0, 100.0, 14.0), format!("{} dBFS", lite_ui::fader::label(m.peak)), 10.5, Tone::Muted, At::Left);
        }
        b.add((x + w - 56.0, fy, 52.0, fh), Some(Hit::Fader(P::Master)), Kind::Fader { p: P::Master, meter: M::Master });
        x += w + gap;
        if self.shows_launcher() {
            for (i, tr) in self.lch.tracks.iter().enumerate() {
                let (n, w) = (i as u8, 118.0);
                strip(&mut b, x, w, Some(tr.color), tr.mute);
                b.text((x + 22.0, 8.0, w - 28.0, 22.0), tr.name.clone(), 12.5, Tone::Fg, At::Left);
                b.knob(x + 8.0, fy - 2.0, P::LaunchPan(n), true);
                b.letter(x + 8.0, fy + 58.0, Hit::LaunchMute(n), "M", tr.mute, false);
                b.letter(x + 32.0, fy + 58.0, Hit::LaunchSolo(n), "S", tr.solo, true);
                b.add((x + w - 54.0, fy, 50.0, fh), Some(Hit::Fader(P::LaunchLevel(n))), Kind::Fader { p: P::LaunchLevel(n), meter: M::Launch(n) });
                x += w + gap;
            }
        }
        // A long chain of inserts goes on below.
        let most = self.arr.tracks.iter().map(|t| t.fx.len()).chain([self.arr.master_fx.len()]).max().unwrap_or(0);
        let deep = (fy + most.min(8) as f32 * 21.0 + 28.0 + 54.0 + 26.0).max(h);
        if deep > h {
            for i in b.items.iter_mut().filter(|i| matches!(i.kind, Kind::Card { .. })) {
                i.r.3 = deep - 12.0;
            }
        }
        self.views[V::Detail as usize].set(area, (0.0, 0.0), (x, deep), b.items);
    }

    pub fn insert_list(&self, o: Owner) -> Option<&[lite_studio_core::engine::EffectConfig]> {
        match o {
            Owner::Track(t) => self.arr.tracks.get(t as usize).map(|t| t.fx.as_slice()),
            Owner::Master => Some(&self.arr.master_fx),
        }
    }

    /* ── browser ── */

    fn tab_key(tab: Tab) -> &'static str {
        match tab {
            Tab::Projects => "plugin.studio.browser.tab.projects",
            Tab::Audio => "plugin.studio.browser.tab.audio",
            Tab::Patterns => "plugin.studio.browser.tab.patterns",
            Tab::Instruments => "plugin.studio.browser.tab.instruments",
            Tab::Effects => "plugin.studio.browser.tab.effects",
            Tab::Presets => "plugin.studio.browser.tab.presets",
            Tab::Song => "plugin.studio.ai.title",
        }
    }

    fn build_browser(&mut self, area: R) {
        let mut b = Build::default();
        b.zone(Zone::Top);
        let w = area.2;
        let stacked = self.panes.is_stacked();
        let x = if stacked {
            b.icon((8.0, 6.0, 32.0, 32.0), Hit::Back, "ui/chevron-left", false);
            44.0
        } else {
            12.0
        };
        b.field((x, 6.0, w - x - 48.0, 32.0), F::Search, self.search.text(), t("plugin.studio.browser.search"), 13.5);
        b.icon((w - 42.0, 6.0, 32.0, 32.0), if self.search.is_empty() { Hit::BrowserClose } else { Hit::ClearSearch }, "ui/close", false);
        let mut f = Flow::new(12.0, 46.0, w - 20.0, 4.0);
        for (i, tab) in TABS.iter().enumerate().filter(|(_, t)| **t != Tab::Song || self.songs.on) {
            let label = t(Studio::tab_key(*tab)).to_string();
            let cw = self.text.borrow().width(&label, 12.5, Weight::Medium) + 20.0;
            let (cx, cy) = f.next(cw, 26.0);
            b.add((cx, cy, cw, 26.0), Some(Hit::Tab(i as u8)), Kind::Chip { label, on: self.tab == *tab && self.search.is_empty(), dot: None });
        }
        let head = f.bottom() + 8.0;
        b.zone(Zone::Main);
        self.entries.clear();
        let q = self.search.text().trim().to_lowercase();
        let mut y = 0.0;
        if q.is_empty() && self.tab == Tab::Song {
            y = self.build_song(&mut b, w);
        } else if q.is_empty() {
            self.browser_rows(&mut b, w, &mut y, self.tab, &q);
        } else {
            for tab in TABS {
                let (at, rows) = (b.items.len(), self.entries.len());
                b.add((12.0, y + 8.0, w - 24.0, 18.0), None, Kind::Eyebrow(t(Studio::tab_key(tab)).into()));
                self.entries.push(Entry::Header);
                let mut yy = y + 30.0;
                self.browser_rows(&mut b, w, &mut yy, tab, &q);
                if b.items.len() == at + 1 {
                    b.items.truncate(at);
                    self.entries.truncate(rows);
                } else {
                    y = yy;
                }
            }
            if self.entries.is_empty() {
                b.text((16.0, 16.0, w - 32.0, 40.0), t("plugin.studio.browser.noResults"), 13.0, Tone::Muted, At::Center);
            }
        }
        self.views[V::Browser as usize].set(area, (0.0, head), (w, y + 12.0), b.items);
    }

    fn browser_rows(&mut self, b: &mut Build, w: f32, y: &mut f32, tab: Tab, q: &str) {
        let searching = !q.is_empty();
        let hit = |s: &str| !searching || s.to_lowercase().contains(q);
        let mut entries = std::mem::take(&mut self.entries);
        let mut row = |b: &mut Build, y: &mut f32, e: Entry, label: String, sub: String, icon: Option<&'static str>, dot: Option<u32>, on: bool, tools: &[(&'static str, bool)]| {
            let n = entries.len() as u16;
            entries.push(e);
            b.add((6.0, *y, w - 12.0, ROW_H - 2.0), Some(Hit::Row(n)), Kind::Row { label, sub, icon, dot, on });
            for (i, (icon, on)) in tools.iter().rev().enumerate() {
                b.icon((w - 40.0 - i as f32 * 28.0, *y + 7.0, 28.0, 28.0), Hit::RowAction(n, (tools.len() - 1 - i) as u8), icon, *on);
            }
            *y += ROW_H;
        };
        let note = |b: &mut Build, y: &mut f32, s: String| {
            if !searching {
                b.text((16.0, *y + 8.0, w - 32.0, 84.0), s, 12.5, Tone::Muted, At::Center);
                *y += 96.0;
            }
        };
        let bin = ("ui/trash", false);
        if tab == Tab::Audio && !searching && self.songs.on && !self.browse.picks() {
            row(b, y, Entry::Song, t("plugin.studio.library.generate").into(), String::new(), Some("ui/magic-wand"), None, false, &[]);
        }
        match tab {
            Tab::Projects => {
                if !searching {
                    row(b, y, Entry::NewProject, t("plugin.studio.project.new").into(), String::new(), Some("ui/plus"), None, false, &[]);
                }
                if self.arrs.is_empty() {
                    note(b, y, t("plugin.studio.project.emptyHelp").into());
                }
                for (i, a) in self.arrs.iter().enumerate().filter(|(_, a)| hit(&a.1)) {
                    let n = store::arr_meta_json(a)["tracks"].as_i64().unwrap_or(0);
                    let mut sub = format!("{} BPM \u{b7} {}", a.2.round(), i18n::tp("plugin.studio.project.tracks", n, &[("count", &n.to_string())]));
                    let open = self.arr_id.as_deref() == Some(a.0.as_str());
                    if open {
                        sub += &format!(" \u{b7} {}", t("plugin.studio.project.open"));
                    }
                    row(b, y, Entry::Project(i), a.1.clone(), sub, Some("ui/folder"), None, open, &[("ui/pencil", false), ("ui/copy", false), bin]);
                }
            }
            Tab::Song => {}
            Tab::Audio => match &self.files {
                None => note(b, y, t("plugin.studio.library.loading").into()),
                Some(f) if f.is_empty() => note(b, y, t("lite.studio.library.empty").into()),
                Some(f) => {
                    for (i, e) in f.iter().enumerate().filter(|(_, e)| hit(&e.name) && !(e.midi() && self.browse.picks())) {
                        let playing = self.previewing == Preview::File(e.path.clone());
                        let taken = match self.browse {
                            Browse::Sample => self.voice().and_then(|v| v.sample.as_ref()).is_some_and(|s| s.src == e.path),
                            Browse::Space(s) => self.effect(s).is_some_and(|x| x.file.as_ref() == Some(&e.path)),
                            _ => false,
                        };
                        let sub = format!("{} \u{b7} {}", crate::actions::size(e.bytes), if e.generated() { t("plugin.studio.library.aiTag") } else { e.path.rsplit_once('/').map_or("", |p| p.0) });
                        let play = (if playing { "ui/stop" } else { "ui/play" }, playing);
                        let tools: &[_] = if e.midi() { &[("ui/plus", false)] } else { &[play, ("ui/plus", false)] };
                        row(b, y, Entry::Audio(i), lite_studio_core::sound::stem(&e.name).into(), sub, Some(if e.midi() { "ui/keyboard" } else { "ui/music" }), None, playing || taken, tools);
                    }
                }
            },
            Tab::Patterns => {
                if self.patterns.is_empty() {
                    note(b, y, t("plugin.studio.empty.noPatterns").into());
                }
                for (i, p) in self.patterns.iter().enumerate().filter(|(_, p)| hit(&p.1)) {
                    row(b, y, Entry::Pattern(i), p.1.clone(), format!("{} BPM", p.2.round()), Some("ui/play"), None, false, &[("ui/plus", false), bin]);
                }
            }
            Tab::Instruments => {
                for (i, k) in edit::KINDS.iter().enumerate() {
                    let desc = i18n::tn("plugin.studio.kindDesc", k);
                    if hit(kind_label(k)) || hit(desc) {
                        row(b, y, Entry::Kind(i), kind_label(k).into(), desc.into(), None, Some(i as u32), false, &[]);
                    }
                }
                for p in plug::instruments().into_iter().filter(|p| hit(p.name) || hit(p.vendor)) {
                    row(b, y, Entry::Plugin(p.kind), p.name.into(), p.vendor.into(), Some("ui/plugins"), None, false, &[]);
                }
                for (kind, sub) in [("synthme", "plugin.studio.browser.customInstrument"), ("grid", "plugin.studio.browser.modularPatch")] {
                    for (i, p) in self.presets.iter().enumerate().filter(|(_, p)| p.1 == kind && hit(&p.2)) {
                        row(b, y, Entry::Mine(i), p.2.clone(), t(sub).into(), Some(if kind == "grid" { "ui/waveme" } else { "ui/synthme" }), None, false, &[bin]);
                    }
                }
            }
            Tab::Effects => {
                for (i, k) in fx::EFFECT_KINDS.iter().enumerate().filter(|(_, k)| hit(fx::label(k))) {
                    row(b, y, Entry::Effect(i), fx::label(k).into(), t("plugin.studio.browser.audioEffect").into(), Some("ui/fx"), None, false, &[]);
                }
                for p in plug::effects().into_iter().filter(|p| hit(p.name) || hit(p.vendor)) {
                    row(b, y, Entry::Plugin(p.kind), p.name.into(), p.vendor.into(), Some("ui/plugins"), None, false, &[]);
                }
            }
            Tab::Presets => {
                let Some(kind) = self.voice().map(|v| v.kind.clone()) else {
                    note(b, y, t("plugin.studio.empty.selectClipFirst").into());
                    self.entries = entries;
                    return;
                };
                let factory = self.factory[&kind].as_array().cloned().unwrap_or_default();
                let mut any = false;
                for (i, p) in factory.iter().enumerate() {
                    let name = p["name"].as_str().unwrap_or("");
                    any = true;
                    if hit(name) {
                        row(b, y, Entry::Factory(i), name.into(), t("plugin.studio.browser.factoryPreset").into(), Some("ui/star"), None, false, &[]);
                    }
                }
                for (i, p) in self.presets.iter().enumerate().filter(|(_, p)| p.1 == kind) {
                    any = true;
                    if hit(&p.2) {
                        row(b, y, Entry::Preset(i), p.2.clone(), t("plugin.studio.browser.savedPreset").into(), Some("ui/star"), None, false, &[bin]);
                    }
                }
                if !any {
                    note(b, y, i18n::tf("plugin.studio.empty.noPresets", &[("instrument", kind_label(&kind))]));
                }
            }
        }
        self.entries = entries;
    }

    /// What the button under the pointer does, for the ones that are only an
    /// icon or a value.
    pub fn name(&self, h: Hit) -> String {
        let key = match h {
            Hit::Load => return i18n::tf("lite.studio.load", &[("load", &format!("{} %", self.shown.load))]),
            Hit::Browser => "plugin.studio.toolbar.browserHint",
            Hit::View(i) => body_icon(BODIES[i as usize % BODIES.len()]).1,
            Hit::Select(S::Steps) => "plugin.studio.hint.patternLength",
            Hit::Select(S::Grid) => "lite.studio.grid",
            Hit::Select(S::Swing) => "plugin.studio.hint.swing",
            Hit::Select(S::Tuning) => "plugin.studio.hint.tuning",
            Hit::Select(S::Hits) => "plugin.studio.hint.euclideanHits",
            Hit::Select(S::Rotation) => "plugin.studio.hint.rotation",
            Hit::Field(F::Bpm) => "plugin.studio.hint.tempo",
            Hit::Detail => "plugin.studio.panel.pages",
            Hit::Connect(_) | Hit::AutoAdd(_) => "lite.studio.connect",
            Hit::ModLink(..) => "lite.studio.mod.hint",
            Hit::Knob(P::ModTo(t, m, k)) => {
                let path = self.modulator(t, m).and_then(|m| m.to.get(k as usize)).map_or("", |x| &x.param);
                return edit::automatable(&self.arr, t as usize).iter().find(|a| a.path == path).map_or(String::new(), |a| crate::params::target_name(&a.target));
            }
            Hit::AutoOpen(_) => "lite.studio.lines",
            Hit::AutoHide(..) => "lite.studio.hideLine",
            Hit::Rejoin => "lite.studio.own.hint",
            Hit::Cut => "lite.studio.cut",
            Hit::PickSound => "lite.studio.sample.choose",
            Hit::PickSpace(_) => "lite.studio.space.choose",
            Hit::MoreKnobs(..) => "lite.studio.plugin.more",
            Hit::Song(h) => return self.song_name(h).to_string(),
            _ => return self.actions().iter().find(|a| a.id == h).map(|a| a.label.to_string()).unwrap_or_default(),
        };
        t(key).to_string()
    }

    /// The hint under the window for what is shown.
    pub fn hint(&self) -> &'static str {
        if self.piano.open {
            return t("lite.studio.keys.hint");
        }
        t(match (self.page, self.sel) {
            (Page::Devices, _) if self.sound_cuts().is_some() => "lite.studio.sample.hint",
            (Page::Devices | Page::Mixer, _) if VIEWS.iter().any(|v| self.view(*v).items.iter().any(|i| matches!(i.kind, Kind::Curve(_)) && self.view(*v).on_screen(i).is_some())) => "lite.studio.eq.hint",
            (Page::Devices, _) => "plugin.studio.hint.devices",
            (Page::Mixer, _) => "plugin.studio.mixer.faderHint",
            (Page::Dj, _) => "lite.studio.dj.hint",
            (Page::Editor, Sel::None) => "plugin.studio.hint.selectClip",
            _ if self.audio_clip().is_some() => "lite.studio.hint.audio",
            _ if self.is_roll() => "plugin.studio.hint.editorNotes",
            _ if self.voice().is_some_and(|v| v.kind == "drumkit") => "plugin.studio.hint.editorPads",
            _ => "plugin.studio.hint.editorSteps",
        })
    }

    /// Panes that may be shown stacked over the body.
    pub fn pane_of(v: V) -> Pane {
        match v {
            V::Arr | V::Lch | V::Build => Pane::Body,
            V::Strip | V::Detail | V::Insert | V::Piano => Pane::Detail,
            V::Browser => Pane::Browser,
        }
    }
}

/// The dialog's inner edge: as far from the left as its buttons are from the right.
fn save_left(d: &Confirm) -> f32 {
    d.card.0 + (d.card.0 + d.card.2 - d.ok_r.0 - d.ok_r.2)
}

fn save_width(text: &Text) -> f32 {
    (text.width(t("plugin.studio.common.save"), 14.0, Weight::Medium) + 36.0).round()
}

pub fn pad_color(kind: &str) -> u32 {
    voices::DRUM_KINDS.iter().position(|k| *k == kind).unwrap_or(0) as u32
}

/// A module's name in the user's language.
pub fn module_label(kind: &str) -> String {
    match i18n::tn("plugin.studio.grid.module", kind) {
        "" => kind.to_string(),
        s => s.to_string(),
    }
}
