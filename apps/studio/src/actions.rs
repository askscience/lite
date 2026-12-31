//! What the window does to the project: editing, playing, saving, exporting,
//! the browser's lists, messages from the assistant and other programs.

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use lite_studio_core::scope::Spot;
use lite_studio_core::dsp::sample::{self, SampleConfig};
use lite_studio_core::files::AudioInfo;
use lite_studio_core::{midi, sound};
use lite_studio_core::edit::{self, Launcher};
use lite_studio_core::engine::{self, EffectConfig, MacroAssignment, MacroConfig, TrackConfig, VoiceConfig, BUS};
use lite_studio_core::live::Deck;
use lite_studio_core::rt::{Event as PlayerEvent, LaunchState};
use lite_studio_core::{mods, share, store};
use lite_ui::app::Cx;
use lite_ui::dialog::{Confirm, Prompt};
use lite_ui::fader::Meter;
use lite_ui::field::TextField;
use lite_ui::timeline::{self, Scale};
use lite_ui::{i18n, R};

use crate::ui::*;
use crate::work::{Done, Work};
use crate::{data_dir, Ask, Body, Browse, Entry, Page, Pane, Preview, Sel, Studio, Tab, APP, AUTOSAVE, BODIES, PAGES, TABS, USER, V, VIEWS};

/// Bar, beat and sixteenth, and the clock.
pub fn write_time(out: &mut String, sixteenth: u64, secs: f64) {
    use std::fmt::Write;
    let _ = write!(out, "{}.{}.{} {}", sixteenth / 16 + 1, sixteenth / 4 % 4 + 1, sixteenth % 4 + 1, clock(secs));
}

/// "1:23.4".
pub fn clock(secs: f64) -> String {
    let t = (secs.max(0.0) * 10.0).floor() as u64;
    format!("{}:{:02}.{}", t / 600, t / 10 % 60, t % 10)
}

pub fn size(bytes: u64) -> String {
    if bytes >= 1 << 20 {
        format!("{:.1} MB", bytes as f64 / 1048576.0)
    } else {
        format!("{} KB", bytes.div_ceil(1024))
    }
}

/// The launcher as it was left.
pub fn load_launcher() -> Launcher {
    let mut l: Launcher = std::fs::read(data_dir().join("launcher.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    l.clips.values_mut().flat_map(|t| t.values_mut()).for_each(edit::fill_pads);
    l
}

fn t(k: &'static str) -> &'static str {
    i18n::t(k)
}

impl Studio {
    /* ── after an edit ── */

    /// The project changed: playback follows, the save is on its way.
    pub fn edited(&mut self) {
        edit::name_clips(&mut self.arr, &mut self.next_uid);
        // A drag is one step: it is taken when it is let go.
        if self.drag.is_none() {
            self.remember();
        }
        self.version += 1;
        self.dirty = true;
        if self.arr_id.is_some() {
            self.save_at = Some(Instant::now() + AUTOSAVE);
        }
        self.follow_edit();
    }

    pub fn remember(&mut self) {
        let at = self.history.at();
        if self.history.commit(&self.arr, &self.lch) {
            self.face_edited(at);
        }
    }

    /// One step back, or forth.
    pub fn undo(&mut self, cx: &mut Cx<Self>, back: bool) {
        self.steps(cx, back, 1);
    }

    /// To the `i`-th of the states the history has.
    pub fn go_to(&mut self, cx: &mut Cx<Self>, i: usize) {
        let at = self.history.at();
        self.steps(cx, i < at, i.abs_diff(at));
    }

    fn steps(&mut self, cx: &mut Cx<Self>, back: bool, n: usize) {
        let Some((arr, lch)) = (0..n).map_while(|_| self.history.step(back)).last() else { return };
        // Loops that are gone stop.
        for t in lch.tracks.len()..self.lch.tracks.len() {
            self.stop_track(t, true);
        }
        (self.arr, self.lch) = (arr, lch);
        // Not saved with the project: without them the clips would share one sketch.
        edit::name_clips(&mut self.arr, &mut self.next_uid);
        (self.insert, self.connect, self.cut_at) = (None, None, None);
        self.picks.clips.clear();
        self.sketches.borrow_mut().clear();
        self.note = None;
        self.face_moved();
        self.scenes.resize(self.lch.tracks.len(), None);
        self.check_selection();
        self.version += 1;
        self.dirty = true;
        if self.arr_id.is_some() {
            self.save_at = Some(Instant::now() + AUTOSAVE);
        }
        self.follow_edit();
        self.relayout(cx);
    }

    /// Playback after an edit, whatever was edited.
    fn follow_edit(&mut self) {
        self.moving = mods::moving(&self.arr);
        self.lch.bpm = self.arr.bpm;
        self.player.sync(&self.arr);
        self.player.sync_launcher(&self.lch.set_for(&self.scenes));
        match self.previewing {
            Preview::Pattern => {
                if let Some(p) = self.pattern().cloned() {
                    self.player.preview_changed(&p, false);
                }
            }
            _ => {}
        }
        self.want_measure();
    }

    /// Measures the mix when someone looks at the numbers or a loudness
    /// target needs them, once the edits pause.
    pub fn want_measure(&mut self) {
        let target = self.arr.fx.get("loudness").copied().unwrap_or(0.0);
        if target == 0.0 {
            self.player.set_trim(0.0);
        }
        let looked_at = self.page == Page::Mixer && (self.detail_open || self.panes.is_stacked());
        let wanted = (target != 0.0 || looked_at) && !self.arr.clips.is_empty() && self.measured != self.version + 1;
        self.measure_at = wanted.then(|| Instant::now() + Duration::from_millis(if self.minimal { 2500 } else { 500 }));
    }

    pub fn start_measure(&mut self) {
        // A machine busy playing does not measure too.
        if self.is_sounding() && self.player.shared.load() > 0.35 {
            self.measure_at = Some(Instant::now() + Duration::from_secs(2));
            return;
        }
        self.measured = self.version + 1;
        self.worker.send(Work::Measure(std::sync::Arc::new(self.arr.clone()), self.version));
    }

    pub fn check_selection(&mut self) {
        let ok = match self.sel {
            Sel::None => true,
            Sel::Arr(i) => i < self.arr.clips.len(),
            Sel::Lch(t, s) => self.lch.clip(t, s).is_some(),
            Sel::Bus(t) => self.arr.tracks.get(t).is_some_and(|t| t.kind == BUS),
        };
        if !ok {
            self.sel = Sel::None;
        }
        let n = self.pattern().map_or(0, |p| p.voices.len());
        self.voice = self.voice.min(n.saturating_sub(1));
        self.want_infos();
    }

    /// Edited, and laid out again.
    pub fn changed(&mut self, cx: &mut Cx<Self>) {
        self.check_selection();
        self.edited();
        self.relayout(cx);
    }

    /// The selected clip has another length: the others make room.
    pub fn refit(&mut self, cx: &mut Cx<Self>) {
        if let Sel::Arr(i) = self.sel {
            self.sel = Sel::Arr(edit::make_room(&mut self.arr, i, &self.lens));
            edit::fit_length(&mut self.arr, &self.lens);
        }
        self.changed(cx);
    }

    pub fn select_clip(&mut self, cx: &mut Cx<Self>, sel: Sel) {
        // Outside the group, the group goes.
        if !matches!(sel, Sel::Arr(i) if self.arr.clips.get(i).is_some_and(|c| self.picks.clips.contains(&c.uid))) {
            self.picks.clips.clear();
        }
        if self.sel != sel {
            self.stop_pattern_preview();
            self.sel = sel;
            self.voice = 0;
            self.note = None;
            // The roll's scroll is not for an audio clip's page.
            self.views[V::Detail as usize].sy.jump(0.0);
            self.check_selection();
            // Another track's knobs cannot take this line.
            if self.connect.is_some() && self.arr_clip().and_then(|c| edit::track_of(&self.arr, c)) != self.connect {
                self.connect = None;
            }
        }
        if self.is_roll() {
            self.show_notes();
        }
        self.relayout(cx);
    }

    /// Scrolls the piano roll to the notes there are.
    pub fn show_notes(&mut self) {
        self.layout();
        let notes = self.roll_notes();
        let r = self.roll();
        let (lo, hi) = notes.iter().fold((i32::MAX, i32::MIN), |(a, b), n| (a.min(n.pitch), b.max(n.pitch)));
        let mid = if notes.is_empty() { self.voice().map_or(0, |v| self.octave_steps() * v.octave) } else { (lo + hi) / 2 };
        let v = &mut self.views[V::Detail as usize];
        let h = v.zone_rect(Zone::Main).3;
        v.sy.jump((r.row_y(mid) - h / 2.0).max(0.0));
    }

    /// Degrees in an octave of the pattern's tuning.
    pub fn octave_steps(&self) -> i32 {
        lite_studio_core::engine::octave_steps(self.pattern().map_or("edo12", |p| p.tuning.as_str()))
    }

    /// Reads the audio files the project and the window show.
    fn want_infos(&mut self) {
        let patterns = self.arr.clips.iter().map(|c| &c.pattern).chain(self.lch.clips.values().flat_map(|row| row.values()));
        let samples = patterns.flat_map(|p| &p.voices).filter_map(|v| v.sample.as_ref()).map(|s| s.src.clone()).filter(|s| !s.is_empty());
        let missing: std::collections::BTreeSet<String> = self.arr.clips.iter().filter_map(|c| c.audio.as_ref()).map(|a| a.src.clone()).chain(samples).filter(|s| !self.infos.contains_key(s)).collect();
        for m in missing {
            self.infos.insert(m.clone(), Err(String::new()));
            self.worker.send(Work::Info(m));
        }
    }

    /* ── lists and files ── */

    pub fn read_lists(&mut self) {
        self.arrs = store::list_arrangements(&self.db, USER).unwrap_or_default();
        self.patterns = store::list(&self.db, USER).unwrap_or_default();
        self.presets = store::list_presets(&self.db, USER).unwrap_or_default();
    }

    fn tell_widgets(&self) {
        lite_core::bus::send(&lite_core::widgets::bus_name(APP), "refresh");
    }

    /// Writes the project; true when it is on the disk.
    pub fn save(&mut self, cx: &mut Cx<Self>) -> bool {
        let title = if self.arr.title.trim().is_empty() { t("plugin.studio.toolbar.titlePlaceholder").to_string() } else { self.arr.title.trim().to_string() };
        self.arr.title = title.clone();
        let id = self.arr_id.clone();
        let done = match &id {
            Some(id) => store::update_arrangement(&self.db, id, USER, &title, &self.arr),
            None => Ok(false),
        };
        let done = match done {
            // New, or deleted behind our back: it gets a place of its own.
            Ok(false) => {
                let id = store::new_id();
                let r = store::insert_arrangement(&self.db, &id, USER, &title, &self.arr);
                self.arr_id = Some(id);
                r.map(|_| true)
            }
            r => r,
        };
        self.save_at = None;
        match done {
            Ok(_) => {
                self.dirty = false;
                self.read_lists();
                self.tell_widgets();
                self.relayout(cx);
                true
            }
            Err(e) => {
                eprintln!("{APP}: save: {e}");
                self.say(cx, t("plugin.studio.toast.saveFailed"), true);
                false
            }
        }
    }

    pub fn autosave(&mut self, cx: &mut Cx<Self>) {
        if self.dirty && self.arr_id.is_some() {
            self.save(cx);
        }
    }

    pub fn close(&mut self, cx: &mut Cx<Self>) {
        self.settle();
        self.autosave(cx);
        // Work with no name yet is not thrown away with the window.
        if self.dirty && !self.arr.clips.is_empty() && self.arr_id.is_none() {
            self.save(cx);
        }
        if let Ok(b) = serde_json::to_vec(&self.lch) {
            let _ = std::fs::create_dir_all(data_dir());
            let _ = lite_core::paths::write_atomic(&data_dir().join("launcher.json"), &b);
        }
        cx.quit();
    }

    fn unsaved(&self) -> bool {
        self.dirty && !self.arr.clips.is_empty() && self.arr_id.is_none()
    }

    pub fn ask(&mut self, cx: &mut Cx<Self>, msg: String, ok: &'static str, danger: bool, what: Ask) {
        self.ask = Some((Confirm::new(msg, ok, t("lite.studio.cancel"), danger), what));
        self.place_ask();
        cx.mark(self.win);
    }

    pub fn open_project(&mut self, cx: &mut Cx<Self>, id: &str, asked: bool) {
        if self.unsaved() && !asked {
            let msg = i18n::tf("plugin.studio.project.discard", &[("name", &self.arr.title)]);
            return self.ask(cx, msg, t("lite.studio.discard"), true, Ask::OpenProject(id.into()));
        }
        self.autosave(cx);
        self.load(cx, id);
    }

    /// Read the open project again after someone else changed it, so their
    /// change can be undone like one's own.
    fn reload(&mut self, cx: &mut Cx<Self>, id: &str) {
        let history = std::mem::take(&mut self.history);
        let points = self.face_points();
        self.load(cx, id);
        self.history = history;
        self.face_kept(points);
        self.remember();
    }

    fn load(&mut self, cx: &mut Cx<Self>, id: &str) {
        let row = store::get_arrangement(&self.db, USER, id).ok().flatten();
        let arr = row.as_ref().map(store::arr_full_json).ok_or_else(|| "arrangement not found".to_string()).and_then(|v| engine::parse_arrangement(&v));
        match arr {
            Ok(a) => {
                let playing = self.player.is_playing();
                self.stop_all();
                self.arr = a;
                self.arr.clips.iter_mut().for_each(|c| edit::fill_pads(&mut c.pattern));
                self.arr_id = Some(id.to_string());
                self.sel = if self.arr.clips.is_empty() { Sel::None } else { Sel::Arr(0) };
                self.begin(cx);
                if playing {
                    self.play(cx, 0.0);
                }
            }
            Err(e) => self.say(cx, e, true),
        }
    }

    /// The window on another project.
    fn begin(&mut self, cx: &mut Cx<Self>) {
        self.voice = 0;
        (self.note, self.in_editor) = (None, false);
        self.picks.clips.clear();
        self.insert = None;
        self.start_beat = 0.0;
        self.measure = None;
        self.shown.head = None;
        self.shown.time.clear();
        self.sketches.borrow_mut().clear();
        self.auto_open.clear();
        self.check_selection();
        self.edited();
        self.history.reset(&self.arr, &self.lch);
        self.face_begun();
        (self.connect, self.cut_at) = (None, None);
        (self.dirty, self.save_at) = (false, None);
        self.layout();
        self.fit();
        if self.is_roll() {
            self.show_notes();
        }
        self.relayout(cx);
    }

    pub fn new_project(&mut self, cx: &mut Cx<Self>, asked: bool) {
        if self.unsaved() && !asked {
            let msg = i18n::tf("plugin.studio.project.discard", &[("name", &self.arr.title)]);
            return self.ask(cx, msg, t("lite.studio.discard"), true, Ask::NewProject);
        }
        self.autosave(cx);
        self.stop_all();
        let bpm = self.arr.bpm;
        self.arr = edit::blank(t("plugin.studio.project.untitled"));
        self.arr.bpm = bpm;
        self.arr_id = None;
        self.sel = Sel::None;
        self.begin(cx);
    }

    fn save_as(&mut self, cx: &mut Cx<Self>) {
        let base = self.arr.title.clone();
        if self.arrs.iter().any(|a| a.1 == base) {
            self.arr.title = (2..).map(|n| format!("{base} ({n})")).find(|t| !self.arrs.iter().any(|a| a.1 == *t)).unwrap_or(base);
        }
        self.arr_id = None;
        if self.save(cx) {
            let msg = i18n::tf("plugin.studio.project.savedAs", &[("name", &self.arr.title)]);
            self.say(cx, msg, false);
        }
    }

    /// "Save" in the question about unsaved work: saved, then gone on.
    pub fn save_first(&mut self, cx: &mut Cx<Self>) {
        if !matches!(self.ask, Some((_, Ask::OpenProject(_) | Ask::NewProject))) {
            return;
        }
        let Some((_, what)) = self.ask.take() else { return };
        cx.mark(self.win);
        if !self.save(cx) {
            return;
        }
        match what {
            Ask::OpenProject(id) => self.open_project(cx, &id, true),
            _ => self.new_project(cx, true),
        }
    }

    pub fn answer(&mut self, cx: &mut Cx<Self>, yes: bool) {
        let Some((_, what)) = self.ask.take() else { return };
        cx.mark(self.win);
        if !yes {
            return;
        }
        match what {
            Ask::OpenProject(id) => self.open_project(cx, &id, true),
            Ask::NewProject => self.new_project(cx, true),
            Ask::Reload(id) => {
                self.dirty = false;
                self.reload(cx, &id);
            }
            Ask::DeleteProject(id) => {
                let _ = store::delete_arrangement(&self.db, &id, USER);
                if self.arr_id.as_deref() == Some(&id) {
                    // Still on screen: it can be saved again.
                    (self.arr_id, self.save_at, self.dirty) = (None, None, true);
                }
                self.read_lists();
                self.tell_widgets();
                self.relayout(cx);
            }
            Ask::Song(j) => self.start_song(cx, *j),
            Ask::DeletePattern(id) => {
                let _ = store::delete(&self.db, &id, USER);
                self.read_lists();
                self.relayout(cx);
            }
        }
    }

    /// The state of the project in a word.
    pub fn status(&self) -> String {
        t(if self.waiting.is_some() || self.worker.running > 0 && self.measure_at.is_none() && self.exporting() {
            "plugin.studio.status.rendering"
        } else if self.rec.on.is_some() {
            "lite.studio.rec.recording"
        } else if self.is_sounding() {
            "plugin.studio.status.playing"
        } else if self.dirty {
            "plugin.studio.status.unsavedShort"
        } else {
            "plugin.studio.status.saved"
        })
        .to_string()
    }

    fn exporting(&self) -> bool {
        self.busy_export
    }

    /* ── messages ── */

    /// A command line, or what another program says.
    pub fn command(&mut self, cx: &mut Cx<Self>, line: &str) {
        let (cmd, rest) = line.trim().split_once(' ').unwrap_or((line.trim(), ""));
        let rest = rest.trim();
        match cmd {
            "open" if !rest.is_empty() => {
                if self.arr_id.as_deref() != Some(rest) {
                    self.open_project(cx, rest, false);
                }
            }
            "play" => self.play(cx, 0.0),
            "stop" => {
                self.stop_all();
                self.relayout(cx);
            }
            // The assistant composed a pattern: on a new track, and heard.
            "track" => {
                self.read_lists();
                let cfg = store::get(&self.db, USER, rest).ok().flatten().and_then(|r| serde_json::from_str::<TrackConfig>(&r.7).ok());
                if let Some(cfg) = cfg {
                    let name = if cfg.title.trim().is_empty() || cfg.title == "Untitled" { cfg.voices.first().map_or("Track", |v| edit::kind_label(&v.kind)).to_string() } else { cfg.title.clone() };
                    let i = edit::add_track(&mut self.arr, &name, cfg.clone());
                    if !self.shows_arranger() {
                        self.body = Body::Arranger;
                    }
                    edit::fit_length(&mut self.arr, &self.lens);
                    self.changed(cx);
                    self.select_clip(cx, Sel::Arr(i));
                    self.start_preview(Preview::Pattern, |p| p.preview(0, &cfg, false));
                }
            }
            "changed" => {
                self.read_lists();
                let open = self.arr_id.as_deref() == Some(rest);
                if self.dirty && !self.arr.clips.is_empty() {
                    let name = if open { self.arr.title.clone() } else { self.arrs.iter().find(|a| a.0 == rest).map_or(String::new(), |a| a.1.clone()) };
                    let msg = i18n::tf("plugin.studio.dialog.agentReload", &[("name", &name)]);
                    // Its own save must not overwrite what the assistant did.
                    self.save_at = None;
                    return self.ask(cx, msg, t("plugin.studio.project.openLabel"), false, Ask::Reload(rest.into()));
                }
                if open {
                    self.reload(cx, rest);
                } else {
                    self.load(cx, rest);
                }
            }
            "song" => self.song_moved(cx, rest),
            "provider" => {
                self.songs.read();
                self.relayout(cx);
            }
            "refresh" => {
                self.read_lists();
                if self.files.is_some() {
                    self.worker.send(Work::Library);
                }
                self.relayout(cx);
            }
            _ => cx.mark(self.win),
        }
    }

    /// What the worker finished.
    pub fn finished(&mut self, cx: &mut Cx<Self>) {
        let done = self.worker.done();
        if done.is_empty() {
            return;
        }
        for d in done {
            match d {
                Done::Info(p, r) => {
                    match &r {
                        Ok(i) => {
                            self.lens.insert(p.clone(), i.duration);
                        }
                        Err(e) => {
                            eprintln!("{APP}: {p}: {e}");
                            self.say(cx, t("plugin.studio.toast.audioFailed"), true);
                        }
                    }
                    self.infos.insert(p.clone(), r);
                    // Its length was not known when it was put there.
                    if self.arr.clips.iter().any(|c| c.length_beats.is_none() && c.audio.as_ref().is_some_and(|a| a.src == p)) {
                        let before = self.arr.length_beats;
                        edit::fit_length(&mut self.arr, &self.lens);
                        if self.arr.length_beats != before {
                            self.edited();
                        }
                    }
                }
                Done::Library(f) => self.files = Some(f),
                // The rows are made again below.
                Done::Plugins => {}
                Done::Measured(v, r) => {
                    if v == self.version {
                        match r {
                            Ok(m) => {
                                self.player.set_trim(m.trim_db);
                                self.measure = Some(m);
                            }
                            Err(e) => eprintln!("{APP}: measure: {e}"),
                        }
                    }
                }
                Done::Exported(r) => {
                    self.busy_export = false;
                    match r {
                        Ok((path, lufs)) => {
                            // Notes have no loudness.
                            let said = t("plugin.studio.toast.exported");
                            let said = if lufs.is_none() { said.split_once(" \u{b7} ").map_or(said, |s| s.0) } else { said };
                            let msg = said.replace("{path}", &path).replace("{lufs}", &format!("{:.1}", lufs.unwrap_or(0.0)));
                            self.say(cx, msg, false);
                            if self.files.is_some() {
                                self.worker.send(Work::Library);
                            }
                            self.tell_widgets();
                        }
                        Err(e) => self.say(cx, e, true),
                    }
                }
                Done::Brought(files, at) => {
                    for f in files {
                        match f {
                            Ok(path) => self.add_file(cx, &path, at),
                            Err(e) => self.say(cx, e, true),
                        }
                    }
                }
                Done::PatternSaved(r) => match r {
                    Ok(name) => {
                        self.read_lists();
                        self.say(cx, i18n::tf("plugin.studio.toast.patternSaved", &[("name", &name)]), false);
                    }
                    Err(e) => self.say(cx, e, true),
                },
            }
        }
        self.relayout(cx);
    }

    /* ── playing ── */

    pub fn is_sounding(&self) -> bool {
        self.player.is_playing() || self.scenes.iter().any(|s| s.is_some())
    }

    pub fn play(&mut self, cx: &mut Cx<Self>, beat: f64) {
        if self.arr.tracks.is_empty() || self.arr.clips.is_empty() {
            return self.say(cx, t("plugin.studio.toast.needTrackAndClip"), true);
        }
        self.settle();
        self.stop_preview();
        self.waiting = Some(Instant::now());
        self.player.play(&self.arr, beat, self.looped);
        self.want_measure();
        self.relayout(cx);
    }

    pub fn stop_all(&mut self) {
        self.face_hears(None);
        self.settle();
        self.player.stop();
        self.player.launch_stop_all();
        self.scenes.iter_mut().for_each(|s| *s = None);
        self.stop_preview();
        self.player.stop_preview(1);
        self.waiting = None;
    }

    pub fn toggle_play(&mut self, cx: &mut Cx<Self>) {
        if self.is_sounding() {
            self.stop_all();
            self.relayout(cx);
        } else if self.body == Body::Launcher {
            self.launch_scene(cx, 0);
        } else {
            self.play(cx, self.start_beat);
        }
    }

    fn start_preview(&mut self, what: Preview, f: impl FnOnce(&mut lite_studio_core::rt::Player)) {
        self.previewing = what;
        self.preview_started = false;
        f(&mut self.player);
    }

    pub fn stop_preview(&mut self) {
        if self.previewing != Preview::None {
            self.player.stop_preview(0);
            self.previewing = Preview::None;
        }
    }

    fn stop_pattern_preview(&mut self) {
        if self.previewing == Preview::Pattern {
            self.stop_preview();
        }
    }

    /// The selected voice at a pitch, or a pad, heard once.
    pub fn hear(&mut self, pitch: Option<i32>, pad: usize) {
        let (Some(p), Some(v)) = (self.pattern(), self.voice()) else { return };
        let (degree, octave) = match pitch {
            Some(d) => (d - self.octave_steps() * v.octave, v.octave),
            None => (v.degree, v.octave),
        };
        let one = edit::audition(p, v, degree, octave, pad);
        if let Some(d) = pitch {
            self.readout = i18n::tf("plugin.studio.readout.noteOnly", &[("note", &edit::degree_label(d, &p.tuning))]);
        }
        self.player.preview(1, &one, false);
    }

    /// The sound of a row of the roll: a pitch, a pad, the drum.
    pub fn hear_row(&mut self, row: i32) {
        match self.voice() {
            Some(v) if v.kind == "drumkit" => self.hear(None, (15 - row).clamp(0, 15) as usize),
            Some(v) if edit::is_one_drum(v) => self.hear(None, 0),
            _ => self.hear(Some(row), 0),
        }
    }

    fn launch(&mut self, cx: &mut Cx<Self>, tracks: Vec<usize>) {
        self.scenes.resize(self.lch.tracks.len(), None);
        self.waiting = Some(Instant::now());
        let set = self.lch.set_for(&self.scenes);
        self.player.launch(&set, &tracks);
        self.relayout(cx);
    }

    fn launch_scene(&mut self, cx: &mut Cx<Self>, scene: usize) {
        self.scenes.resize(self.lch.tracks.len(), None);
        let tracks: Vec<usize> = (0..self.lch.tracks.len()).filter(|t| self.lch.clip(*t, scene).is_some()).collect();
        for t in &tracks {
            self.scenes[*t] = Some(scene as u16);
        }
        if !tracks.is_empty() {
            self.launch(cx, tracks);
        }
    }

    fn stop_track(&mut self, t: usize, now: bool) {
        if let Some(s) = self.scenes.get_mut(t) {
            *s = None;
        }
        self.player.launch_stop(t, now);
    }

    pub fn player_events(&mut self, cx: &mut Cx<Self>) {
        if lite_studio_core::plug::started() {
            cx.mark(self.win);
        }
        for name in lite_studio_core::plug::stopped() {
            self.say(cx, i18n::tf("lite.studio.plugin.stopped", &[("name", name)]), true);
        }
        for e in self.player.events() {
            match e {
                PlayerEvent::Started => self.waiting = None,
                PlayerEvent::Failed(e) => {
                    self.waiting = None;
                    eprintln!("{APP}: {e}");
                    self.say(cx, e, true);
                }
                PlayerEvent::NoSound(e) => {
                    eprintln!("{APP}: sound: {e}");
                    self.stop_all();
                    self.say(cx, i18n::tf("lite.studio.noSound", &[("error", &e)]), true);
                }
            }
            self.relayout(cx);
        }
    }

    /// Looks at playback and repaints what moved: the playhead's strip, the
    /// time, the step, the meters, the load. Nothing else.
    pub fn follow(&mut self, cx: &mut Cx<Self>) {
        if self.player.poll() {
            self.relayout(cx);
        }
        self.follow_record(cx);
        let shared = self.player.shared.clone();
        let now = shared.now();
        let rate = shared.rate() as f64;
        let spb = rate * 60.0 / self.arr.bpm;
        // A preview that ended by itself.
        if self.previewing != Preview::None {
            if now.preview.is_some() {
                self.preview_started = true;
            } else if self.preview_started {
                self.previewing = Preview::None;
                self.relayout(cx);
            }
        }
        // The playhead.
        let head = (now.playing && self.shows_arranger()).then(|| self.scale.x(now.pos / spb).round());
        if head != self.shown.head {
            for x in [self.shown.head, head].into_iter().flatten() {
                if let Some(r) = self.head_strip(x) {
                    cx.mark_area(self.win, r);
                }
            }
            let was = self.recorded_rect();
            self.shown.head = head;
            // What was recorded since: up to the new playhead.
            if let Some(now) = self.recorded_rect() {
                let from = was.map_or(now.0, |w| (w.0 + w.2 - 8.0).max(now.0));
                self.mark(cx, (from, now.1, now.0 + now.2 - from, now.3));
            }
            // Knobs that follow a lane move with it.
            if now.playing && self.page == Page::Devices {
                self.mark_automated(cx);
            }
        }
        // Time and beat.
        let (beat, secs) = if now.playing {
            (Some(now.pos / spb), now.pos / rate)
        } else if now.launching {
            (Some(now.launcher_pos / spb), now.launcher_pos / rate)
        } else {
            (None, self.start_beat * 60.0 / self.arr.bpm)
        };
        let b = beat.unwrap_or(self.start_beat);
        let at = ((b * 4.0) as u64, (secs * 10.0) as u64);
        // The dot is on for the first eighth of a second of a beat.
        let on = beat.filter(|b| b.fract() * 60.0 / self.arr.bpm < 0.13).map(|b| b as u64 % 4 == 0);
        if at != self.shown.at || on != self.shown.beat || self.shown.time.is_empty() {
            if at != self.shown.at || self.shown.time.is_empty() {
                self.shown.time.clear();
                write_time(&mut self.shown.time, at.0, secs);
            }
            (self.shown.at, self.shown.beat) = (at, on);
            if let Some(r) = self.time_rect() {
                self.mark(cx, r);
            }
        }
        // The load, said in whole percents, not at every breath.
        let load = if shared.asleep.load(Ordering::Relaxed) { 0 } else { (shared.load() * 100.0).round() as u32 };
        if load != self.shown.load && (load == 0 || self.load_at.elapsed() > Duration::from_millis(400)) {
            self.shown.load = load;
            self.load_at = Instant::now();
            if let Some(r) = self.load_rect() {
                self.mark(cx, r);
            }
        }
        self.follow_step(cx, &now, spb);
        self.follow_spectrum(cx);
        self.follow_launcher(cx);
        self.follow_meters(cx);
    }

    /// What an equalizer's curve is drawn over; `None`: nothing is heard there.
    pub fn scope_of(&self, s: Slot) -> Option<Spot> {
        Some(match (s, self.sel) {
            (Slot::Track(t, _), _) => Spot::Track(Deck::Arranger, t),
            (Slot::Voice(_), Sel::Lch(t, _)) => Spot::Track(Deck::Launcher, t as u8),
            (Slot::Voice(_), _) => Spot::Track(Deck::Arranger, edit::track_of(&self.arr, self.arr_clip()?)? as u8),
            (Slot::Master(_), _) => Spot::Main,
            (Slot::Pad(_), _) => return None,
        })
    }

    /// The spectrum behind the curve on screen, thirty times a second. With
    /// none in sight the audio thread keeps nothing for it.
    fn follow_spectrum(&mut self, cx: &mut Cx<Self>) {
        let seen = VIEWS.iter().find_map(|v| {
            let v = self.view(*v);
            v.items.iter().find_map(|i| match i.kind {
                Kind::Curve(s) => Some((s, v.on_screen(i)?)),
                _ => None,
            })
        });
        let shared = self.player.shared.clone();
        let maker = self.is_maker() && self.made().is_some();
        let spot = if maker {
            // What is only tried is not on the track.
            if self.player.is_playing() || self.player.shared.now().launching { self.scope_of(Slot::Voice(0)) } else { Some(Spot::Main) }
        } else {
            seen.and_then(|(s, _)| self.scope_of(s))
        };
        shared.scope.look(spot);
        let since = self.spectrum_at.elapsed();
        if spot.is_none() || since < Duration::from_millis(if maker && self.minimal { 90 } else { 32 }) {
            return;
        }
        let quiet = shared.asleep.load(Ordering::Relaxed);
        // Forty decibels a second.
        let fall = 40.0 * since.as_secs_f32().min(1.0);
        if maker {
            self.spectrum_at = Instant::now();
            let moved = self.spectrum.update(&shared.scope, shared.rate() as f64, fall, quiet);
            let last = shared.scope.last(480);
            if self.follow_maker(since, quiet, last) || moved {
                for v in [V::Head, V::Build] {
                    let v = self.view(v);
                    for i in v.items.iter().filter(|i| matches!(i.kind, Kind::Scope | Kind::Graph(crate::maker::G::Filter)) || !self.minimal && matches!(i.kind, Kind::Cables)) {
                        if let Some(r) = v.on_screen(i) {
                            cx.mark_area(self.win, r);
                        }
                    }
                }
            }
            return;
        }
        let Some((_, r)) = seen else { return };
        self.spectrum_at = Instant::now();
        if self.spectrum.update(&shared.scope, shared.rate() as f64, fall, quiet) {
            cx.mark_area(self.win, r);
        }
    }

    /// The step of the edited pattern that sounds.
    fn follow_step(&mut self, cx: &mut Cx<Self>, now: &lite_studio_core::rt::Now, spb: f64) {
        let beat = match (self.sel, &self.previewing) {
            (_, Preview::Pattern) => now.preview.map(|p| p / spb),
            (Sel::Arr(i), _) if now.playing => self.arr.clips.get(i).and_then(|c| {
                let b = now.pos / spb - c.start;
                (b >= 0.0 && b < self.clip_beats(c)).then_some(b + c.offset_beats)
            }),
            (Sel::Lch(t, s), _) if now.launching && shared_scene(&self.shown.launch, t) == Some(s as u16) => Some((now.launcher_pos - self.player.shared.launch_start(t) as f64) / spb),
            _ => None,
        };
        let steps = self.pattern().map_or(16, |p| p.steps as usize);
        let one_pass = self.previewing == Preview::Pattern;
        let step = beat.filter(|b| *b >= 0.0).map(|b| (b * 4.0) as usize).filter(|s| !one_pass || *s < steps).map(|s| s % steps.max(1));
        if step == self.shown.step {
            return;
        }
        let v = self.view(V::Detail);
        if self.page == Page::Editor && self.pattern().is_some() && v.is_shown() {
            let w = self.step_w();
            for s in [self.shown.step, step].into_iter().flatten() {
                for z in [Zone::Main, Zone::Top] {
                    let (o, r) = (v.origin(z), v.zone_rect(z));
                    if let Some(r) = cut((o.0 + s as f32 * w, r.1, w, r.3), r) {
                        cx.mark_area(self.win, r);
                    }
                }
            }
        }
        self.shown.step = step;
    }

    fn follow_launcher(&mut self, cx: &mut Cx<Self>) {
        let n = self.lch.tracks.len().min(engine::MAX_TRACKS);
        let mut changed = self.shown.launch.len() != n;
        self.shown.launch.resize(n, LaunchState::default());
        for (t, was) in self.shown.launch.iter_mut().enumerate() {
            let is = self.player.shared.launch_state(t);
            changed |= *was != is;
            *was = is;
        }
        if changed {
            if let Some(r) = self.widget_area("loops") {
                self.mark(cx, r);
            }
            self.mark(cx, self.view(V::Lch).area);
        }
    }

    /// Feeds the meters on screen; those that moved repaint their bar.
    fn follow_meters(&mut self, cx: &mut Cx<Self>) {
        let now = Instant::now();
        let shared = self.player.shared.clone();
        let main = shared.take_main();
        let quiet = shared.asleep.load(Ordering::Relaxed) && !self.rec.listens();
        let mut moved = std::mem::take(&mut self.moved);
        moved.clear();
        let mut feed = |m: M, p: f32| {
            let meter: &mut Meter = self.meters.entry(m).or_default();
            meter.update(p, now);
            if quiet {
                meter.rest();
            }
            if meter.moved() {
                moved.push(m);
            }
        };
        feed(M::Reverb, main[0]);
        feed(M::Delay, main[1]);
        feed(M::Master, main[2].max(main[3]));
        let armed = self.rec.track.as_ref().and_then(|(id, _)| self.arr.tracks.iter().position(|t| t.id == *id));
        let heard = self.rec.mic_peak();
        for t in 0..self.arr.tracks.len() {
            let mic = if armed == Some(t) { heard } else { 0.0 };
            feed(M::Track(t as u8), shared.take_peak(Deck::Arranger, t).max(mic));
        }
        for t in 0..self.lch.tracks.len() {
            feed(M::Launch(t as u8), shared.take_peak(Deck::Launcher, t));
        }
        self.moved = moved;
        self.face_hears(if quiet { None } else { Some(main[2].max(main[3])) });
        let moved = &self.moved;
        if moved.is_empty() {
            return;
        }
        for v in VIEWS {
            let view = self.view(v);
            for i in &view.items {
                let r = match i.kind {
                    Kind::Meter(m) if moved.contains(&m) => i.r,
                    Kind::Fader { meter, .. } if moved.contains(&meter) => lite_ui::fader::meter_rect(i.r),
                    _ => continue,
                };
                if let Some(r) = view.on_screen(&Item { r, ..i.clone() }) {
                    cx.mark_area(self.win, r);
                }
            }
        }
    }

    /* ── automation seen from a knob ── */

    /// The track and the line a knob would move.
    pub fn lane_path(&self, p: P) -> Option<(usize, String)> {
        let v = self.voice;
        let voice = |path: String| Some((edit::track_of(&self.arr, self.arr_clip()?)?, path));
        match p {
            P::Synth(k) => voice(format!("voice.{v}.{k}")),
            P::VLevel => voice(format!("voice.{v}.level")),
            P::VPan => voice(format!("voice.{v}.pan")),
            P::VFx(i, k) => voice(format!("voice.{v}.fx.{i}.{k}")),
            P::Patch(m, k) => voice(format!("voice.{v}.{}", lite_studio_core::grid::path(&self.patch()?.modules.get(m as usize)?.id, k))),
            P::Level(t) => Some((t as usize, "track.level".into())),
            P::Pan(t) => Some((t as usize, "track.pan".into())),
            P::SendReverb(t) => Some((t as usize, "send.reverb".into())),
            P::SendDelay(t) => Some((t as usize, "send.delay".into())),
            P::To(t, n) => Some((t as usize, format!("to.{}", self.arr.tracks.get(t as usize)?.to.get(n as usize)?.bus))),
            P::TrackFx(t, i, k) => Some((t as usize, format!("fx.{i}.{k}"))),
            P::Bus(k @ ("master_gain" | "master_width")) => voice(format!("master.{k}")),
            _ => None,
        }
    }

    fn lane_of(&self, p: P) -> Option<&engine::AutomationLane> {
        let (t, path) = self.lane_path(p)?;
        self.arr.tracks.get(t)?.automation.lanes.iter().find(|l| l.param == path)
    }

    pub fn is_automated(&self, p: P) -> bool {
        self.lane_of(p).is_some()
    }

    /// What the modulators do to a knob. A follower is only heard.
    fn mods_of(&self, p: P) -> Option<&[mods::LaneMod]> {
        let (t, path) = self.lane_path(p)?;
        self.moving.iter().find(|m| m.0 == t && m.1 == path).map(|m| m.2.as_slice())
    }

    /// Where a line and modulators hold a knob now, while it plays.
    pub fn playing_value(&self, p: P) -> Option<f64> {
        let x = self.shown.head?;
        let beat = self.scale.beat(x);
        let line = self.lane_of(p).filter(|l| !l.points.is_empty()).map(|l| engine::envelope_at(&l.points, beat, 0.0));
        let Some(by) = self.mods_of(p) else { return line };
        let s = self.spec(p);
        let span = mods::Span { min: s.min, max: s.max, log: s.log };
        Some(span.moved(line.unwrap_or_else(|| self.value(p)), mods::push(by, beat, &[0.0; mods::MAX_MODS])))
    }

    fn mark_automated(&self, cx: &mut Cx<Self>) {
        let v = self.view(if self.is_maker() { V::Build } else { V::Detail });
        for i in &v.items {
            if let Kind::Knob { p, .. } | Kind::Slide { p, .. } = i.kind {
                if self.mods_of(p).is_some() || self.lane_of(p).is_some_and(|l| l.points.len() > 1) {
                    if let Some(r) = v.on_screen(i) {
                        cx.mark_area(self.win, r);
                    }
                }
            }
        }
    }

    pub fn lane_range(&self, track: usize, path: &str) -> (f64, f64) {
        edit::automatable(&self.arr, track).iter().find(|a| a.path == path).map_or((0.0, 1.0), |a| (a.min, a.max))
    }

    /// The track "+": its next line waits for a knob.
    pub fn start_connect(&mut self, cx: &mut Cx<Self>, t: usize) {
        let Some(tr) = self.arr.tracks.get(t) else { return };
        let id = tr.id.clone();
        (self.connect, self.link) = (Some(t), None);
        // Its knobs on show: those of the selected clip, or of its first.
        if self.arr_clip().is_none_or(|c| c.track != id) {
            let first = self.arr.clips.iter().position(|c| c.track == id);
            self.select_clip(cx, first.map_or(Sel::None, Sel::Arr));
            self.connect = Some(t);
        }
        self.show_page(cx, Page::Devices);
    }

    /// Gives `path` to what waits: the modulator, or takes it back; else a
    /// line on track `t`, and shows it.
    pub fn connect_to(&mut self, t: usize, path: &str) {
        if let Some(m) = self.link {
            let Some(m) = self.arr.tracks.get_mut(t).and_then(|t| t.mods.get_mut(m as usize)) else { return };
            // It goes on waiting: one modulator moves many knobs.
            if let Some(i) = m.to.iter().position(|x| x.param == path) {
                m.to.remove(i);
            } else if m.to.len() < mods::MAX_TO {
                m.to.push(mods::ModTo { param: path.into(), amount: 0.25 });
            }
            return;
        }
        let Some(tr) = self.arr.tracks.get_mut(t) else { return };
        edit::lane_for(tr, path);
        tr.automation.lanes.iter_mut().filter(|l| l.param == path).for_each(|l| l.hidden = false);
        self.connect = None;
    }

    /// A knob pressed while a line waits for one.
    pub fn connect_knob(&mut self, cx: &mut Cx<Self>, p: P) {
        let Some(t) = self.connect else { return };
        let Some((_, path)) = self.lane_path(p).filter(|(on, path)| *on == t && self.takers(t).iter().any(|a| a.path == *path)) else {
            return self.say(cx, crate::views::t(if self.link.is_some() { "lite.studio.mod.not" } else { "lite.studio.noLine" }), true);
        };
        self.connect_to(t, &path);
        if self.link.is_some() {
            return self.changed(cx);
        }
        let msg = i18n::tf("plugin.studio.toast.automating", &[("label", &self.spec(p).label), ("track", &self.arr.tracks[t].name)]);
        self.changed(cx);
        let y = self.lane_y(t);
        self.views[V::Arr as usize].sy.reveal(y, y + 120.0);
        self.say(cx, msg, false);
    }

    /* ── zoom ── */

    /// The whole song in the arranger's width.
    pub fn fit(&mut self) {
        let w = self.view(V::Arr).zone_rect(Zone::Main).2;
        if w > 50.0 {
            self.scale = Scale::fit((edit::content_end(&self.arr, &self.lens).max(16.0)).max(self.ending_end()), w - 24.0);
            self.views[V::Arr as usize].sx.jump(0.0);
        }
    }

    /// Zooms about a window position (the middle of the lanes by default).
    pub fn zoom(&mut self, cx: &mut Cx<Self>, k: f32, at: Option<f32>) {
        let v = self.view(V::Arr);
        let m = v.zone_rect(Zone::Main);
        let at = at.map_or(m.2 / 2.0, |x| (x - m.0).clamp(0.0, m.2));
        let scroll = self.scale.zoom(self.scale.ppb * k, at, v.sx.offset());
        // The content's new width first, or the jump is cut to the old one.
        self.shown.head = None;
        self.layout();
        self.views[V::Arr as usize].sx.jump(scroll);
        self.relayout(cx);
    }

    /// The selected clip sounds like the others of its track again.
    pub fn rejoin(&mut self, cx: &mut Cx<Self>) {
        let mut from = None;
        self.each_follower(|to| {
            for p in to {
                if from.is_none() && !p.own_sound {
                    from = Some(p.clone());
                }
            }
        });
        if let Some(p) = self.pattern_mut() {
            match from {
                Some(from) => share::rejoin(&from, p),
                None => p.own_sound = false,
            }
        }
        self.changed(cx);
    }

    /* ── browser ── */

    pub fn open_browser(&mut self, cx: &mut Cx<Self>, tab: Tab, browse: Browse) {
        self.tab = tab;
        self.browse = browse;
        self.browser_open = true;
        self.search.set("");
        self.views[V::Browser as usize].sy.jump(0.0);
        self.panes.show(Pane::Browser);
        if tab == Tab::Audio {
            self.worker.send(Work::Library);
        }
        self.relayout(cx);
    }

    pub fn close_browser(&mut self, cx: &mut Cx<Self>) {
        self.browser_open = false;
        self.browse = Browse::Plain;
        self.search.focused = false;
        self.song_focus(cx, None);
        if matches!(self.previewing, Preview::File(_)) {
            self.stop_preview();
        }
        if self.panes.top() == Pane::Browser {
            self.panes.back();
        }
        self.relayout(cx);
    }

    /// A new sound from the browser: on a new track, as a new voice, or on
    /// the selected voice.
    fn take_sound(&mut self, cx: &mut Cx<Self>, name: &str, p: TrackConfig, keep_sound: impl FnOnce(&mut VoiceConfig)) {
        match self.browse {
            Browse::AddTrack => {
                let p = edit::emptied(p);
                if self.body == Body::Launcher {
                    self.lch.add_track(name, p);
                } else {
                    let i = edit::add_track(&mut self.arr, name, p);
                    edit::fit_length(&mut self.arr, &self.lens);
                    self.sel = Sel::Arr(i);
                    self.voice = 0;
                }
                self.close_browser(cx);
                self.changed(cx);
                if self.is_roll() {
                    self.show_notes();
                }
            }
            Browse::AddVoice => {
                let n = self.pattern().map_or(0, |p| p.voices.len());
                if n >= edit::MAX_EDIT_VOICES {
                    return self.say(cx, t("plugin.studio.toast.maxVoices"), true);
                }
                let v = p.voices.into_iter().next();
                self.with_pattern(|p| p.voices.extend(v.map(|v| VoiceConfig { rhythm: String::new(), notes: Vec::new(), ..v })));
                self.voice = n;
                self.close_browser(cx);
                self.changed(cx);
            }
            Browse::Plain | Browse::Sample | Browse::Space(_) | Browse::Insert(_) => {
                if self.voice().is_none() {
                    return self.say(cx, t("plugin.studio.toast.selectClipFirst"), true);
                }
                self.with_voice(keep_sound);
                self.changed(cx);
                self.hear(None, self.pad);
            }
        }
    }

    /// A sampler with no sound yet: the files, to choose one.
    pub fn need_sound(&mut self, cx: &mut Cx<Self>) {
        if self.voice().is_some_and(|v| v.kind == "sample" && v.sample.is_none()) {
            self.show_page(cx, Page::Devices);
            self.open_browser(cx, Tab::Audio, Browse::Sample);
        }
    }

    /// The facts of the selected sampler's file, once they are read.
    pub fn sound_info(&self) -> Option<&AudioInfo> {
        self.infos.get(&self.voice().filter(|v| v.kind == "sample")?.sample.as_ref()?.src)?.as_ref().ok()
    }

    /// Where the selected sampler's slices begin, in seconds; `None`: it has
    /// none.
    pub fn sound_cuts(&self) -> Option<Vec<f64>> {
        let (v, i) = (self.voice()?, self.sound_info()?);
        sample::cuts(|k| edit::knob_value(v, k), &v.sample.as_ref()?.cuts, &i.attacks, i.duration)
    }

    pub fn row(&mut self, cx: &mut Cx<Self>, n: usize, action: Option<u8>) {
        let Some(e) = self.entries.get(n).cloned() else { return };
        match (e, action) {
            (Entry::NewProject, _) => {
                self.close_browser(cx);
                self.new_project(cx, false);
            }
            (Entry::Song, _) => self.open_song(cx),
            (Entry::Project(i), a) => {
                let Some(r) = self.arrs.get(i).cloned() else { return };
                match a {
                    None => {
                        self.close_browser(cx);
                        self.open_project(cx, &r.0, false);
                    }
                    Some(0) => self.edit_field(cx, F::Project(i as u16), &r.1),
                    Some(1) => {
                        if let Ok(a) = engine::parse_arrangement(&store::arr_full_json(&r)) {
                            let title = format!("{} {}", r.1, t("plugin.studio.project.copySuffix"));
                            let _ = store::insert_arrangement(&self.db, &store::new_id(), USER, &title, &engine::Arrangement { title: title.clone(), ..a });
                            self.read_lists();
                            self.relayout(cx);
                        }
                    }
                    _ => {
                        let msg = i18n::tf("plugin.studio.dialog.delete", &[("name", &r.1)]);
                        self.ask(cx, msg, t("plugin.studio.browser.deleteArrangement"), true, Ask::DeleteProject(r.0));
                    }
                }
            }
            (Entry::Audio(i), a) => {
                let Some(f) = self.files.as_ref().and_then(|f| f.get(i)).cloned() else { return };
                match a {
                    // The browser stays: the next one is tried in its place.
                    _ if self.browse == Browse::Sample && self.voice().is_some_and(|v| v.kind == "sample") && a != Some(0) => {
                        self.stop_preview();
                        self.with_voice(|v| v.sample = Some(SampleConfig { src: f.path.clone(), cuts: Vec::new() }));
                        self.changed(cx);
                        self.hear(None, 0);
                    }
                    _ if matches!(self.browse, Browse::Space(s) if self.effect(s).is_some_and(|e| e.kind == "convolution")) && a != Some(0) => {
                        let Browse::Space(s) = self.browse else { return };
                        self.stop_preview();
                        self.with_effect(s, |e| {
                            e.file = Some(f.path.clone());
                            e.params.insert("space".into(), (lite_studio_core::dsp::convolve::SPACES.len() - 1) as f64);
                        });
                        self.changed(cx);
                        if matches!(s, Slot::Voice(_) | Slot::Pad(_)) && !self.is_sounding() {
                            self.hear(None, self.pad);
                        }
                    }
                    _ if f.midi() || a == Some(1) => {
                        let start = if self.player.is_playing() { self.shown.head.map_or(0.0, |x| self.scale.beat(x).floor()) } else { self.start_beat };
                        // The new track is not left under the browser.
                        self.close_browser(cx);
                        self.add_file(cx, &f.path, start);
                    }
                    _ => {
                        let same = self.previewing == Preview::File(f.path.clone());
                        self.stop_preview();
                        if !same {
                            self.start_preview(Preview::File(f.path.clone()), |p| p.preview_file(&f.path));
                        }
                        self.relayout(cx);
                    }
                }
            }
            (Entry::Pattern(i), a) => {
                let Some(r) = self.patterns.get(i).cloned() else { return };
                let Ok(cfg) = serde_json::from_str::<TrackConfig>(&r.7) else {
                    return self.say(cx, t("plugin.studio.toast.patternNotFound"), true);
                };
                match a {
                    None => {
                        self.stop_preview();
                        // Heard, not edited: the editor's own preview is another.
                        self.start_preview(Preview::File(r.0), |p| p.preview(0, &cfg, false));
                        self.relayout(cx);
                    }
                    Some(0) => {
                        if self.body == Body::Launcher {
                            let t = if let Sel::Lch(t, _) = self.sel { t } else { 0 };
                            let s = self.lch.free_scene(t);
                            self.lch.set(t, s, Some(cfg));
                            self.changed(cx);
                        } else {
                            let track = self.arr_clip().and_then(|c| edit::track_of(&self.arr, c)).filter(|t| edit::is_played(&self.arr.tracks[*t]));
                            let i = match track {
                                Some(t) => edit::add_clip(&mut self.arr, t, cfg, &self.lens),
                                None => Some(edit::add_track(&mut self.arr, &r.1, cfg)),
                            };
                            if let Some(i) = i {
                                self.sel = Sel::Arr(i);
                            }
                            self.changed(cx);
                        }
                    }
                    _ => {
                        let msg = i18n::tf("plugin.studio.dialog.delete", &[("name", &r.1)]);
                        self.ask(cx, msg, t("plugin.studio.browser.deletePattern"), true, Ask::DeletePattern(r.0));
                    }
                }
            }
            (Entry::Kind(i), _) => {
                let k = edit::KINDS[i];
                let grid = lite_studio_core::grid::GridPatch::first();
                let mut p = edit::simple_pattern(k);
                if k == "grid" {
                    p.voices[0].grid = Some(grid.clone());
                }
                self.take_sound(cx, edit::kind_label(k), p, |v| {
                    v.kind = k.into();
                    v.synth.clear();
                    if k == "drumkit" && v.pads.is_empty() {
                        v.pads = engine::default_pads();
                    }
                    if k == "grid" && v.grid.is_none() {
                        v.grid = Some(grid);
                    }
                });
                self.need_sound(cx);
            }
            (Entry::Mine(i), Some(_)) | (Entry::Preset(i), Some(_)) => {
                if let Some(p) = self.presets.get(i) {
                    let _ = store::delete_preset(&self.db, &p.0, USER);
                    self.read_lists();
                    self.relayout(cx);
                }
            }
            (Entry::Mine(i), None) => {
                let Some(p) = self.presets.get(i).cloned() else { return };
                let params: serde_json::Value = serde_json::from_str(&p.3).unwrap_or_default();
                let mut pat = edit::simple_pattern(&p.1);
                pat.title = p.2.clone();
                edit::apply_preset(&mut pat.voices[0], &params);
                self.take_sound(cx, &p.2, pat, |v| {
                    v.kind = p.1.clone();
                    v.synth.clear();
                    edit::apply_preset(v, &params);
                });
            }
            (Entry::Plugin(k), _) if lite_studio_core::plug::known(k).is_some_and(|k| k.plays()) => self.take_sound(cx, edit::kind_label(k), edit::simple_pattern(k), |v| {
                v.kind = k.into();
                v.synth.clear();
            }),
            (Entry::Plugin(k), _) => self.add_insert(cx, k),
            (Entry::Effect(i), _) if matches!(self.browse, Browse::Insert(_)) => self.add_insert(cx, lite_studio_core::fx::EFFECT_KINDS[i]),
            (Entry::Effect(i), _) => {
                let k = lite_studio_core::fx::EFFECT_KINDS[i];
                match self.voice().map(|v| v.fx.len()) {
                    None => self.say(cx, t("plugin.studio.toast.selectClipFirst"), true),
                    Some(n) if n >= edit::MAX_FX => self.say(cx, t("plugin.studio.toast.maxFx8"), true),
                    _ => {
                        self.with_voice(|v| v.fx.push(EffectConfig { kind: k.into(), params: lite_studio_core::fx::defaults(k), bypass: false, side: None, file: None, state: None }));
                        self.changed(cx);
                    }
                }
            }
            (Entry::Factory(i), _) | (Entry::Preset(i), None) if self.voice().is_some() => {
                let kind = self.voice().map_or(String::new(), |v| v.kind.clone());
                let params = if matches!(self.entries.get(n), Some(Entry::Factory(_))) { self.factory[&kind][i]["params"].clone() } else { self.presets.get(i).and_then(|p| serde_json::from_str(&p.3).ok()).unwrap_or_default() };
                self.with_voice(|v| edit::apply_preset(v, &params));
                self.changed(cx);
                self.hear(None, self.pad);
            }
            _ => {}
        }
    }

    /// An effect from the browser: where it was asked for, or on the track of
    /// what is selected.
    fn add_insert(&mut self, cx: &mut Cx<Self>, kind: &str) {
        let owner = match (self.browse, self.sel) {
            (Browse::Insert(o), _) => Some(o),
            (_, Sel::Arr(c)) => self.arr.clips.get(c).and_then(|c| self.arr.tracks.iter().position(|t| t.id == c.track)).map(|t| Owner::Track(t as u8)),
            (_, Sel::Bus(t)) => Some(Owner::Track(t as u8)),
            _ => None,
        };
        let list = match owner {
            Some(Owner::Track(t)) => self.arr.tracks.get_mut(t as usize).map(|t| &mut t.fx),
            Some(Owner::Master) => Some(&mut self.arr.master_fx),
            None => None,
        };
        let (Some(owner), Some(list)) = (owner, list) else { return self.say(cx, t("plugin.studio.toast.selectClipFirst"), true) };
        if list.len() >= edit::MAX_FX {
            return self.say(cx, t("plugin.studio.toast.maxFx8"), true);
        }
        list.push(EffectConfig { kind: kind.into(), params: lite_studio_core::fx::defaults(kind), ..EffectConfig::default() });
        self.insert = Some((owner, list.len() as u8 - 1));
        if matches!(self.browse, Browse::Insert(_)) {
            self.close_browser(cx);
        }
        self.changed(cx);
    }

    /* ── fields ── */

    pub fn edit_field(&mut self, cx: &mut Cx<Self>, f: F, value: &str) {
        self.commit_field(cx);
        let mut field = TextField::new(value);
        field.focused = true;
        field.max_len = if f == F::Bpm { 6 } else { 120 };
        if f == F::Bpm {
            field.allow = Some(|c| c.is_ascii_digit() || c == '.');
        }
        self.editing = Some((f, field));
        // A project's name is edited in a dialog where there is no field for it.
        let hidden = f == F::Title && !self.bar_items.iter().any(|i| i.hit == Some(Hit::Field(F::Title)));
        if hidden || matches!(f, F::Project(_)) {
            self.editing = None;
            let mut p = Prompt::new(t("plugin.studio.project.rename").into(), value, t("plugin.studio.project.rename"), t("lite.studio.cancel"));
            p.layout(&self.text.borrow(), self.w, self.h);
            self.prompt = Some(p);
            self.prompt_for = f;
        }
        cx.mark(self.win);
    }

    /// Asks for a name in a dialog.
    pub fn ask_name(&mut self, cx: &mut Cx<Self>, f: F, value: &str) {
        let mut p = Prompt::new(t("plugin.studio.synthme.saveInstrument").into(), value, t("plugin.studio.common.save"), t("lite.studio.cancel"));
        p.layout(&self.text.borrow(), self.w, self.h);
        (self.prompt, self.prompt_for) = (Some(p), f);
        cx.mark(self.win);
    }

    /// Takes in the field being edited.
    pub fn commit_field(&mut self, cx: &mut Cx<Self>) {
        let Some((f, field)) = self.editing.take() else { return };
        self.set_field(cx, f, field.text());
    }

    pub fn set_field(&mut self, cx: &mut Cx<Self>, f: F, value: &str) {
        let s = value.trim().to_string();
        if s.is_empty() && !matches!(f, F::Title | F::SongTitle) {
            return self.relayout(cx);
        }
        match f {
            F::Title => {
                if s == self.arr.title {
                    return self.relayout(cx);
                }
                self.arr.title = if s.is_empty() { t("plugin.studio.toolbar.titlePlaceholder").into() } else { s };
            }
            F::Bpm => match s.parse::<f64>() {
                Ok(b) if (b.clamp(40.0, 240.0) - self.arr.bpm).abs() > 1e-6 => self.set_bpm(b),
                _ => return self.relayout(cx),
            },
            F::Clip => {
                let sel = self.sel;
                if let (Sel::Arr(i), true) = (sel, self.audio_clip().is_some()) {
                    if let Some(a) = &mut self.arr.clips[i].audio {
                        a.name = s;
                    }
                } else {
                    self.with_pattern(|p| p.title = s);
                }
            }
            F::Pad => {
                let pad = self.pad;
                self.with_voice(|v| {
                    if let Some(p) = v.pads.get_mut(pad) {
                        p.name = s;
                    }
                });
            }
            F::Track(i) => {
                if let Some(t) = self.arr.tracks.get_mut(i as usize) {
                    t.name = s;
                }
            }
            F::LaunchTrack(i) => {
                if let Some(t) = self.lch.tracks.get_mut(i as usize) {
                    t.name = s;
                }
                return self.relayout(cx);
            }
            F::Project(i) => {
                if let Some(r) = self.arrs.get(i as usize).cloned() {
                    if let Ok(a) = engine::parse_arrangement(&store::arr_full_json(&r)) {
                        let _ = store::update_arrangement(&self.db, &r.0, USER, &s, &engine::Arrangement { title: s.clone(), ..a });
                    }
                    if self.arr_id.as_deref() == Some(r.0.as_str()) {
                        self.arr.title = s;
                    }
                    self.read_lists();
                    self.tell_widgets();
                }
                return self.relayout(cx);
            }
            F::Sound => return self.save_maker(cx, &s),
            F::SongTitle => {
                self.songs.title = s;
                return self.relayout(cx);
            }
            F::Search => return self.relayout(cx),
        }
        self.changed(cx);
    }

    pub fn set_bpm(&mut self, bpm: f64) {
        self.arr.bpm = bpm.clamp(40.0, 240.0);
    }

    fn insert_mut(&mut self, o: Owner) -> Option<&mut Vec<EffectConfig>> {
        match o {
            Owner::Track(t) => self.arr.tracks.get_mut(t as usize).map(|t| &mut t.fx),
            Owner::Master => Some(&mut self.arr.master_fx),
        }
    }

    pub fn launcher_changed(&mut self, cx: &mut Cx<Self>) {
        self.check_selection();
        self.remember();
        self.player.sync_launcher(&self.lch.set_for(&self.scenes));
        self.relayout(cx);
    }

    pub fn split_at(&mut self, cx: &mut Cx<Self>, i: usize, beat: f64) {
        if edit::split(&mut self.arr, i, beat, &self.lens) {
            self.sel = Sel::Arr(i + 1);
            self.changed(cx);
        } else {
            self.say(cx, t("plugin.studio.toast.splitOutside"), true);
        }
    }

    /// A clip with the track's own instrument where the double click was.
    pub fn add_clip_at(&mut self, cx: &mut Cx<Self>, t: usize, beat: f64) {
        if let Some(i) = edit::add_clip_at(&mut self.arr, t, beat, &self.lens) {
            self.sel = Sel::Arr(i);
            self.voice = 0;
            self.changed(cx);
            if self.is_roll() {
                self.show_notes();
            }
        }
    }

    pub fn playhead_beat(&self) -> f64 {
        self.shown.head.map_or(self.start_beat, |x| self.scale.beat(x))
    }

    pub fn duplicate(&mut self, cx: &mut Cx<Self>) {
        if self.editor_has_keys() && self.note.is_some() {
            return self.duplicate_notes(cx);
        }
        if self.picked_clips().len() > 1 {
            return self.duplicate_group(cx);
        }
        if let Sel::Arr(i) = self.sel {
            if let Some(n) = edit::duplicate(&mut self.arr, i, &self.lens) {
                self.sel = Sel::Arr(n);
                self.changed(cx);
            }
        }
    }

    /// Whether Del is about the editor's notes: it was pressed in last and
    /// is still on show.
    pub fn editor_has_keys(&self) -> bool {
        self.in_editor && self.page == Page::Editor && self.pattern().is_some() && if self.panes.is_stacked() { self.panes.top() == Pane::Detail } else { self.detail_open }
    }

    pub fn delete_selected(&mut self, cx: &mut Cx<Self>) {
        if self.picked_clips().len() > 1 {
            return self.delete_group(cx);
        }
        match self.sel {
            Sel::Arr(i) if i < self.arr.clips.len() => {
                self.arr.clips.remove(i);
                self.sel = Sel::None;
                self.changed(cx);
            }
            Sel::Lch(t, s) => {
                if self.scenes.get(t).copied().flatten() == Some(s as u16) {
                    self.stop_track(t, true);
                }
                self.lch.set(t, s, None);
                self.sel = Sel::None;
                self.launcher_changed(cx);
            }
            _ => {}
        }
    }

    pub fn mute(&mut self, cx: &mut Cx<Self>, t: usize) {
        if let Some(t) = self.arr.tracks.get_mut(t) {
            t.mute = !t.mute;
        }
        self.changed(cx);
    }

    pub fn solo(&mut self, cx: &mut Cx<Self>, t: usize) {
        if let Some(t) = self.arr.tracks.get_mut(t) {
            t.solo = !t.solo;
        }
        self.changed(cx);
    }

    pub fn show_page(&mut self, cx: &mut Cx<Self>, p: Page) {
        self.page = p;
        self.detail_open = true;
        for v in [V::Strip, V::Detail] {
            self.views[v as usize].sx.jump(0.0);
            self.views[v as usize].sy.jump(0.0);
        }
        self.panes.show(Pane::Detail);
        if p == Page::Editor && self.is_roll() {
            self.show_notes();
        }
        self.want_measure();
        self.relayout(cx);
    }

    /// The clip a double click, or a tap on a phone, opens.
    pub fn open_clip(&mut self, cx: &mut Cx<Self>) {
        self.show_page(cx, Page::Editor);
    }

    /* ── presses ── */

    /// A press on something that acts at once.
    pub fn press(&mut self, cx: &mut Cx<Self>, h: Hit, x: f32, _y: f32) {
        match h {
            Hit::Browser => {
                if self.browser_open {
                    self.close_browser(cx);
                } else {
                    self.open_browser(cx, self.tab, Browse::Plain);
                }
            }
            Hit::BrowserClose => self.close_browser(cx),
            Hit::ClearSearch => {
                self.search.set("");
                self.relayout(cx);
            }
            Hit::View(i) => {
                let b = BODIES[i as usize % BODIES.len()];
                let was = self.is_maker();
                if was && self.body != b {
                    self.search.set("");
                    self.leave_maker(cx);
                }
                self.body = b;
                if self.on_board {
                    // What is over it goes: a page is one widget that has grown.
                    self.browser_open = false;
                    self.detail_open &= self.is_maker() || self.page == Page::Dj;
                }
                if self.is_maker() {
                    self.enter_maker(cx);
                }
                // Lines belong to the arranger's tracks, the live effects to
                // the launcher.
                if !self.shows_arranger() {
                    self.connect = None;
                }
                // The live effects go with the launcher.
                if self.page == Page::Dj && !self.shows_launcher() {
                    self.page = Page::Editor;
                }
                self.panes.reset();
                self.relayout(cx);
            }
            Hit::Play => self.toggle_play(cx),
            Hit::Stop => {
                self.stop_all();
                self.relayout(cx);
            }
            Hit::Loop => {
                self.looped = !self.looped;
                self.player.set_loop(&self.arr, self.looped);
                self.relayout(cx);
            }
            Hit::Metronome => {
                self.metronome = !self.metronome;
                self.player.set_metronome(self.metronome);
                self.relayout(cx);
            }
            Hit::Record => self.toggle_record(cx),
            Hit::CountIn => {
                self.rec.no_count = !self.rec.no_count;
                self.relayout(cx);
            }
            Hit::Snap => self.snap(cx),
            Hit::Arm(t) => self.open_arm(cx, t as usize),
            Hit::Detail => self.show_page(cx, self.page),
            Hit::Mixer => self.show_page(cx, Page::Mixer),
            Hit::PianoOpen => self.toggle_piano(cx),
            Hit::Piano => {}
            Hit::KeysOctave(by) => self.move_octave(cx, by as i32),
            Hit::Sustain => self.toggle_sustain(cx),
            Hit::Export => self.export(cx),
            Hit::New => self.new_project(cx, false),
            Hit::Open => {
                self.read_lists();
                self.open_browser(cx, Tab::Projects, Browse::Plain);
            }
            Hit::Save => {
                if self.save(cx) {
                    self.say(cx, t("plugin.studio.toast.projectSaved"), false);
                }
            }
            Hit::SaveAs => self.save_as(cx),
            Hit::Rename => {
                let title = self.arr.title.clone();
                self.edit_field(cx, F::Title, &title);
            }
            Hit::Tempo => {
                let mut p = Prompt::new(t("plugin.studio.hint.tempo").into(), &crate::params::number(self.arr.bpm), t("plugin.studio.common.save"), t("lite.studio.cancel"));
                p.layout(&self.text.borrow(), self.w, self.h);
                self.prompt = Some(p);
                self.prompt_for = F::Bpm;
                cx.mark(self.win);
            }
            Hit::ZoomOut => self.zoom(cx, 1.0 / 1.5, None),
            Hit::ZoomIn => self.zoom(cx, 1.5, None),
            Hit::ZoomFit => {
                self.fit();
                self.relayout(cx);
            }
            Hit::Ruler => {
                let v = self.view(V::Arr);
                let q = self.scale.snap();
                self.start_beat = (self.scale.beat(v.local(Zone::Top, x, 0.0).0) / q).floor().max(0.0) * q;
                if self.player.is_playing() {
                    self.play(cx, self.start_beat);
                } else {
                    self.shown.time.clear();
                    self.follow(cx);
                    self.mark(cx, self.view(V::Arr).area);
                }
            }
            Hit::Lane(n) | Hit::Head(n) if self.arr.tracks.get(n as usize).is_some_and(|t| t.kind == BUS) => {
                self.select_clip(cx, Sel::Bus(n as usize));
                if self.page == Page::Editor {
                    self.show_page(cx, Page::Devices);
                }
            }
            Hit::Lane(_) | Hit::Head(_) => {
                if self.sel != Sel::None && matches!(h, Hit::Lane(_)) {
                    self.select_clip(cx, Sel::None);
                }
            }
            Hit::Mute(t) => self.mute(cx, t as usize),
            Hit::Solo(t) => self.solo(cx, t as usize),
            Hit::AutoOpen(t) => {
                let any = self.auto_lanes(t as usize) > 0;
                let Some(tr) = self.arr.tracks.get_mut(t as usize) else { return };
                if !tr.automation.lanes.is_empty() {
                    tr.automation.lanes.iter_mut().for_each(|l| l.hidden = any);
                    return self.changed(cx);
                }
                let id = tr.id.clone();
                if !self.auto_open.remove(&id) {
                    self.auto_open.insert(id);
                }
                self.relayout(cx);
            }
            Hit::Connect(t) => self.start_connect(cx, t as usize),
            Hit::ConnectStop => {
                self.connect = None;
                self.relayout(cx);
            }
            Hit::Cut => {
                self.cutting = !self.cutting;
                self.cut_at = None;
                self.relayout(cx);
            }
            Hit::Undo => self.undo(cx, true),
            Hit::Redo => self.undo(cx, false),
            Hit::DjSwitch(t, k, v) => {
                let v = v as f32 / 1000.0;
                self.set_dj(t, k, v);
                self.relayout(cx);
            }
            Hit::DjTarget(t) => {
                self.dj_track = t;
                self.relayout(cx);
            }
            Hit::DjDrop => {
                self.dj.rest();
                self.player.dj_drop();
                self.relayout(cx);
            }
            Hit::RemoveTrack(t) => {
                edit::remove_track(&mut self.arr, t as usize);
                self.sel = Sel::None;
                self.insert = None;
                self.changed(cx);
            }
            Hit::AddTrack => self.open_browser(cx, Tab::Instruments, Browse::AddTrack),
            Hit::AutoAdd(t) => self.start_connect(cx, t as usize),
            Hit::Rejoin => self.rejoin(cx),
            Hit::AutoHide(t, l) => {
                if let Some(l) = self.arr.tracks[t as usize].automation.lanes.get_mut(l as usize) {
                    l.hidden = true;
                }
                self.changed(cx);
            }
            Hit::AutoClear(t, l) => {
                if let Some(l) = self.arr.tracks[t as usize].automation.lanes.get_mut(l as usize) {
                    l.points.clear();
                }
                self.changed(cx);
            }
            Hit::AutoRemove(t, l) => {
                let lanes = &mut self.arr.tracks[t as usize].automation.lanes;
                if (l as usize) < lanes.len() {
                    lanes.remove(l as usize);
                }
                self.changed(cx);
            }
            Hit::Scene(s) => self.launch_scene(cx, s as usize),
            Hit::AddScene => {
                self.lch.scenes += 1;
                self.relayout(cx);
            }
            Hit::LaunchHead(_) => {}
            Hit::LaunchMute(t) | Hit::LaunchSolo(t) => {
                if let Some(tr) = self.lch.tracks.get_mut(t as usize) {
                    if matches!(h, Hit::LaunchMute(_)) {
                        tr.mute = !tr.mute;
                    } else {
                        tr.solo = !tr.solo;
                    }
                }
                self.launcher_changed(cx);
            }
            Hit::LaunchStop(t) => {
                self.stop_track(t as usize, false);
                self.relayout(cx);
            }
            Hit::LaunchRemove(t) => {
                // The other loops go on: the deck is built again without it.
                self.stop_track(t as usize, true);
                if (t as usize) < self.scenes.len() {
                    self.scenes.remove(t as usize);
                }
                self.lch.remove_track(t as usize);
                // The tracks move up: the live effects start over.
                self.dj.rest();
                self.player.dj_drop();
                self.sel = Sel::None;
                self.launcher_changed(cx);
            }
            Hit::Cell(t, s) => {
                if self.lch.clip(t as usize, s as usize).is_none() {
                    // Empty, with the instrument the track already plays.
                    let has = self.lch.tracks.get(t as usize).and_then(|tr| self.lch.clips.get(&tr.id)?.values().next().cloned());
                    let p = edit::emptied(has.unwrap_or_else(|| edit::default_pattern(t as usize, true)));
                    self.lch.set(t as usize, s as usize, Some(p));
                    self.remember();
                }
                self.select_clip(cx, Sel::Lch(t as usize, s as usize));
            }
            Hit::CellPlay(t, s) => {
                let t = t as usize;
                self.scenes.resize(self.lch.tracks.len(), None);
                if self.scenes[t] == Some(s) {
                    self.stop_track(t, false);
                    self.relayout(cx);
                } else {
                    self.scenes[t] = Some(s);
                    self.launch(cx, vec![t]);
                }
            }
            Hit::Page(i) => self.show_page(cx, PAGES[i as usize % PAGES.len()]),
            Hit::Collapse => {
                self.detail_open = !self.detail_open;
                self.want_measure();
                self.relayout(cx);
            }
            Hit::Back => {
                if self.panes.top() == Pane::Browser {
                    self.browser_open = false;
                    self.browse = Browse::Plain;
                }
                self.panes.back();
                self.relayout(cx);
            }
            Hit::Voice(i) => {
                self.voice = i as usize;
                self.note = None;
                if self.page == Page::Editor && self.is_roll() {
                    self.show_notes();
                }
                self.relayout(cx);
            }
            Hit::RemoveVoice(i) => {
                // Its lines go with it, unless other clips still have it.
                let track = self.arr_clip().filter(|c| c.pattern.voices.len() > 1).and_then(|c| edit::track_of(&self.arr, c));
                if let Some(t) = track.filter(|t| self.arr.clips.iter().filter(|c| c.track == self.arr.tracks[*t].id).count() == 1) {
                    edit::unhook(&mut self.arr.tracks[t], "voice.", i as usize);
                }
                self.with_pattern(|p| {
                    if p.voices.len() > 1 && (i as usize) < p.voices.len() {
                        p.voices.remove(i as usize);
                    }
                });
                self.changed(cx);
            }
            Hit::AddVoice => {
                if self.pattern().is_some_and(|p| p.voices.len() >= edit::MAX_EDIT_VOICES) {
                    return self.say(cx, t("plugin.studio.toast.maxVoices"), true);
                }
                self.open_browser(cx, Tab::Instruments, Browse::AddVoice);
            }
            Hit::PadHead(i) | Hit::Pad(i) => {
                self.pad = i as usize;
                self.hear(None, self.pad);
                self.relayout(cx);
            }
            Hit::ClipLoop => {
                if let Sel::Arr(i) = self.sel {
                    self.arr.clips[i].looped = !self.arr.clips[i].looped;
                    self.changed(cx);
                }
            }
            Hit::Fill => {
                self.note = None;
                let (steps, (hits, rot)) = (self.pattern().map_or(16, |p| p.steps), self.fill);
                self.with_voice(|v| edit::fill(v, hits, rot, steps));
                self.changed(cx);
            }
            Hit::Clear => {
                self.note = None;
                let steps = self.pattern().map_or(16, |p| p.steps);
                self.with_voice(|v| edit::clear(v, steps));
                self.changed(cx);
            }
            Hit::Preview => {
                if self.previewing == Preview::Pattern {
                    self.stop_preview();
                } else if let Some(p) = self.pattern().cloned() {
                    self.stop_preview();
                    self.start_preview(Preview::Pattern, |pl| pl.preview(0, &p, false));
                }
                self.relayout(cx);
            }
            Hit::SavePattern => {
                if let Some(p) = self.pattern().cloned() {
                    self.worker.send(Work::SavePattern(p));
                }
            }
            Hit::MatchTempo => {
                let bpm = self.audio_clip().and_then(|c| c.audio.as_ref()).and_then(|a| self.infos.get(&a.src)).and_then(|i| i.as_ref().ok()).and_then(|i| i.bpm);
                if let Some(b) = bpm {
                    self.set_bpm(b);
                    self.changed(cx);
                }
            }
            Hit::Follow => {
                let Sel::Arr(i) = self.sel else { return };
                let Some(a) = self.audio_clip().and_then(|c| c.audio.as_ref()) else { return };
                let own = (!a.follow).then(|| a.bpm.or(self.file_bpm()).unwrap_or(self.arr.bpm));
                edit::follow_tempo(&mut self.arr, i, own);
                self.refit(cx);
            }
            Hit::WholeFile => {
                if let Sel::Arr(i) = self.sel {
                    let c = &mut self.arr.clips[i];
                    c.length_beats = None;
                    if let Some(a) = &mut c.audio {
                        a.offset = 0.0;
                    }
                    self.refit(cx);
                }
            }
            Hit::Presets => self.open_browser(cx, Tab::Presets, Browse::Plain),
            Hit::PickSound => self.open_browser(cx, Tab::Audio, Browse::Sample),
            Hit::PickSpace(s) => self.open_browser(cx, Tab::Audio, Browse::Space(s)),
            Hit::MoreKnobs(s, on) => {
                let kind = if s == INSTRUMENT { self.voice().map(|v| &v.kind) } else { self.effect(s).map(|e| &e.kind) };
                let all = kind.map_or(1, |k| crate::views::pages(k));
                let p = self.plug_page.entry(s).or_default();
                *p = (*p + if on { 1 } else { all - 1 }) % all;
                self.relayout(cx);
            }
            Hit::SavePreset => {
                let Some(v) = self.voice() else { return };
                let n = self.presets.iter().filter(|p| p.1 == v.kind).count() + 1;
                let name = format!("{} {n}", edit::kind_label(&v.kind));
                match store::insert_preset(&self.db, &store::new_id(), USER, &v.kind, &name, &edit::preset_params(v).to_string()) {
                    Ok(()) => {
                        self.read_lists();
                        self.say(cx, i18n::tf("plugin.studio.toast.presetSaved", &[("name", &name)]), false);
                        self.relayout(cx);
                    }
                    Err(e) => self.say(cx, e.to_string(), true),
                }
            }
            Hit::FxPower(i) => {
                self.with_voice(|v| {
                    if let Some(e) = v.fx.get_mut(i as usize) {
                        e.bypass = !e.bypass;
                    }
                });
                self.changed(cx);
            }
            Hit::FxRemove(i) => {
                if let Some(t) = self.arr_clip().filter(|c| !c.pattern.own_sound).and_then(|c| edit::track_of(&self.arr, c)) {
                    let list = format!("voice.{}.fx.", self.voice);
                    edit::unhook(&mut self.arr.tracks[t], &list, i as usize);
                }
                self.with_voice(|v| {
                    if (i as usize) < v.fx.len() {
                        v.fx.remove(i as usize);
                    }
                });
                self.changed(cx);
            }
            Hit::PadFxPower(i) => {
                self.with_effect(Slot::Pad(i), |e| e.bypass = !e.bypass);
                self.changed(cx);
            }
            Hit::PadFxRemove(i) => {
                self.with_pad(|p| {
                    if (i as usize) < p.fx.len() {
                        p.fx.remove(i as usize);
                    }
                });
                self.changed(cx);
            }
            Hit::MidiRemove(i) => {
                self.with_voice(|v| {
                    if (i as usize) < v.midi.len() {
                        v.midi.remove(i as usize);
                    }
                });
                self.changed(cx);
            }
            Hit::RowLane(i) => {
                self.row_lane = i;
                self.relayout(cx);
            }
            Hit::MacroAdd(m) => {
                self.with_voice(|v| {
                    while v.macros.len() <= m as usize {
                        v.macros.push(MacroConfig::default());
                    }
                    // The next knob the macro does not drive yet.
                    let knobs = edit::voice_knobs(v);
                    let entries = &v.macros[m as usize].entries;
                    if entries.len() < 6 {
                        if let Some(k) = knobs.iter().find(|k| k.path != "accent" && !entries.iter().any(|e| e.path == k.path)) {
                            let base = edit::knob_value(v, &k.path);
                            v.macros[m as usize].entries.push(MacroAssignment { path: k.path.clone(), amount: 1.0, base: Some(base) });
                        }
                    }
                });
                self.changed(cx);
            }
            Hit::MacroRemove(m, e) => {
                self.with_voice(|v| {
                    if let Some(m) = v.macros.get_mut(m as usize).filter(|m| (e as usize) < m.entries.len()) {
                        m.entries.remove(e as usize);
                    }
                });
                self.changed(cx);
            }
            Hit::Insert(o, i) => {
                self.insert = if self.insert == Some((o, i)) { None } else { Some((o, i)) };
                self.relayout(cx);
            }
            Hit::InsertClose => {
                self.insert = None;
                self.relayout(cx);
            }
            Hit::InsertPower(o, i) => {
                if let Some(e) = self.insert_mut(o).and_then(|l| l.get_mut(i as usize)) {
                    e.bypass = !e.bypass;
                }
                self.changed(cx);
            }
            Hit::InsertRemove(o, i) => {
                if let Some(l) = self.insert_mut(o).filter(|l| (i as usize) < l.len()) {
                    l.remove(i as usize);
                    if let Owner::Track(t) = o {
                        edit::unhook(&mut self.arr.tracks[t as usize], "fx.", i as usize);
                    }
                }
                self.insert = None;
                self.changed(cx);
            }
            Hit::ModPower(t, m) => {
                if let Some(m) = self.arr.tracks.get_mut(t as usize).and_then(|t| t.mods.get_mut(m as usize)) {
                    m.bypass = !m.bypass;
                }
                self.changed(cx);
            }
            Hit::ModRemove(t, m) => {
                if let Some(t) = self.arr.tracks.get_mut(t as usize).filter(|t| (m as usize) < t.mods.len()) {
                    t.mods.remove(m as usize);
                }
                if self.link.take().is_some() {
                    self.connect = None;
                }
                self.changed(cx);
            }
            Hit::ModLink(t, m) => {
                let on = self.connect == Some(t as usize) && self.link == Some(m);
                (self.connect, self.link) = if on { (None, None) } else { (Some(t as usize), Some(m)) };
                self.relayout(cx);
            }
            Hit::ClipLight(m) => {
                if let Some(m) = self.meters.get_mut(&m) {
                    m.clip = false;
                }
                self.relayout(cx);
            }
            Hit::NewMaker => {
                self.new_maker(cx);
                self.enter_maker(cx);
            }
            Hit::StepSound(on) => self.step_sound(cx, if on { 1 } else { -1 }),
            Hit::SaveSound => self.save_sound(cx),
            Hit::Vary => self.vary(cx),
            Hit::Compare(second) => self.compare(cx, second),
            Hit::Shelf(i) => {
                self.maker.shelf = i;
                self.views[V::Sounds as usize].sy.jump(0.0);
                self.relayout(cx);
            }
            Hit::Sounds(n, 0) => self.take_maker_sound(cx, n as usize),
            Hit::Sounds(n, 1) => self.try_maker_sound(n as usize),
            Hit::Sounds(n, 2) => self.star_sound(cx, n as usize),
            Hit::Sounds(n, _) => {
                if let Some(id) = self.sounds().get(n as usize).and_then(|s| s.saved).and_then(|i| self.presets.get(i)).map(|p| p.0.clone()) {
                    let _ = store::delete_preset(&self.db, &id, USER);
                    self.read_lists();
                    self.relayout(cx);
                }
            }
            Hit::OscPower(i) => self.osc_power(cx, i as usize),
            Hit::Turn(p, on) => {
                let n = self.spec(p).choices.len().max(1) as i32;
                let to = (self.value(p).round() as i32 + if on { 1 } else { -1 }).rem_euclid(n);
                self.set_value(p, to as f64);
                self.changed(cx);
            }
            Hit::Pick(p, i) => {
                self.set_value(p, i as f64);
                self.changed(cx);
            }
            Hit::EnvOf(filter) => {
                self.maker.of_filter = filter;
                self.relayout(cx);
            }
            Hit::LfoOf(i) => {
                self.maker.lfo = i;
                self.relayout(cx);
            }
            Hit::AddLfo => self.add_lfo(cx),
            Hit::RouteOff(k) => {
                self.set_value(P::Synth(k), 0.0);
                self.changed(cx);
            }
            Hit::ModOff(t, m, k) => {
                if let Some(m) = self.arr.tracks.get_mut(t as usize).and_then(|t| t.mods.get_mut(m as usize)).filter(|m| (k as usize) < m.to.len()) {
                    m.to.remove(k as usize);
                }
                self.changed(cx);
            }
            Hit::MakerDevices => {
                self.leave_maker(cx);
                self.body = if matches!(self.sel, Sel::Lch(..)) { Body::Launcher } else { Body::Arranger };
                self.show_page(cx, Page::Devices);
            }
            Hit::ModulePower(i) => {
                self.with_voice(|v| {
                    if let Some(m) = v.grid.as_mut().and_then(|g| g.modules.get_mut(i as usize)) {
                        m.off = !m.off;
                    }
                });
                self.changed(cx);
            }
            Hit::ModuleRemove(i) => self.remove_module(cx, i as usize),
            Hit::PatchZoom(by) => self.zoom_patch(cx, by),
            Hit::Tidy => self.tidy(cx),
            Hit::Tab(i) => {
                self.search.set("");
                let (b, tab) = (self.browse, TABS[i as usize % TABS.len()]);
                if tab == Tab::Song {
                    self.open_song(cx);
                } else {
                    self.open_browser(cx, tab, b);
                }
            }
            Hit::Song(h) => self.song_press(cx, h),
            Hit::Row(n) => self.row(cx, n as usize, None),
            Hit::RowAction(n, a) => self.row(cx, n as usize, Some(a)),
            Hit::Yes => self.answer(cx, true),
            Hit::SaveFirst => self.save_first(cx),
            Hit::No => {
                self.prompt = None;
                self.answer(cx, false);
                cx.mark(self.win);
            }
            _ => {}
        }
    }

    /// A sound on a new track, or a MIDI file's notes on one each. `path` is
    /// under the home folder.
    pub fn add_file(&mut self, cx: &mut Cx<Self>, path: &str, start: f64) {
        let file = path.rsplit('/').next().unwrap_or(path);
        let name = sound::stem(file).to_string();
        let first = if midi::is_midi(file) {
            let first = self.arr.clips.len();
            let put = std::fs::read(crate::home().join(path)).map_err(|e| e.to_string()).and_then(|b| midi::put_in(&mut self.arr, &b, start));
            if let Err(e) = put {
                return self.say(cx, format!("{file}: {e}"), true);
            }
            first
        } else {
            edit::add_audio(&mut self.arr, path, &name, start, None)
        };
        self.sel = Sel::Arr(first);
        self.voice = 0;
        self.views[V::Detail as usize].sy.jump(0.0);
        if !self.shows_arranger() {
            self.body = Body::Arranger;
        }
        self.changed(cx);
        self.say(cx, i18n::tf("plugin.studio.toast.audioAdded", &[("name", &name)]), false);
    }

    /// Files let go over the window, at a place of the arranger or the start.
    pub fn take_files(&mut self, files: Vec<std::path::PathBuf>, at: (f32, f32)) {
        let files: Vec<_> = files.into_iter().filter(|f| f.is_file() && f.file_name().is_some_and(|n| sound::reads(&n.to_string_lossy()) || midi::is_midi(&n.to_string_lossy()))).collect();
        if files.is_empty() {
            return;
        }
        let a = self.view(V::Arr).area;
        let over = self.shows_arranger() && at.0 >= a.0 && at.0 < a.0 + a.2 && at.1 >= a.1 && at.1 < a.1 + a.3;
        let beat = if over { self.arranger_at(at.0, at.1).0.floor() } else { self.start_beat };
        self.worker.send(Work::BringIn(files, beat));
    }

    pub fn export(&mut self, cx: &mut Cx<Self>) {
        if self.busy_export {
            return;
        }
        if self.body == Body::Launcher {
            if let Some(p) = self.pattern().cloned() {
                self.busy_export = true;
                self.worker.send(Work::ExportPattern(p, self.format));
                return self.relayout(cx);
            }
        }
        if self.arr.clips.is_empty() {
            return self.say(cx, t("plugin.studio.toast.needTrackAndClip"), true);
        }
        self.busy_export = true;
        self.worker.send(Work::Export(std::sync::Arc::new(self.arr.clone()), self.format));
        self.say(cx, t("plugin.studio.status.rendering"), false);
        self.relayout(cx);
    }

    /// Where the arranger's timeline is under a window point: beat, track.
    pub fn arranger_at(&self, x: f32, y: f32) -> (f64, Option<usize>) {
        let (lx, ly) = self.view(V::Arr).local(Zone::Main, x, y);
        (self.scale.beat(lx).max(0.0), self.track_at(ly))
    }

    /// The part of the window a hit covers, to repaint its hover.
    pub fn hit_rect(&self, h: Hit) -> Option<R> {
        if let Some(r) = self.top.rect_of(h) {
            return Some(r);
        }
        if let Some(i) = self.bar_items.iter().find(|i| i.hit == Some(h)) {
            return Some(i.r);
        }
        VIEWS.iter().find_map(|v| {
            let v = self.view(*v);
            v.find(h).and_then(|i| v.on_screen(i))
        })
        // On the board: where it was asked for.
        .or(self.on_board.then_some(self.anchor))
    }

    pub fn ruler_h() -> f32 {
        timeline::RULER_H
    }
}

fn shared_scene(l: &[LaunchState], t: usize) -> Option<u16> {
    l.get(t).and_then(|s| s.playing)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_and_sizes() {
        assert_eq!([clock(0.0), clock(75.26), clock(-1.0)], ["0:00.0", "1:15.2", "0:00.0"]);
        assert_eq!([size(10), size(3 << 20)], ["1 KB", "3.0 MB"]);
    }
}
