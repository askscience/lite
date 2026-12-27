//! Recording in the window: one track is armed, for the keyboard or for the
//! microphone, and the record button writes on it.

use std::time::{Duration, Instant};

use lite_audio::capture::SourceSpec;
use lite_studio_core::edit;
use lite_studio_core::engine::TrackConfig;
use lite_studio_core::pick;
use lite_studio_core::rec::{self, Keys, Mic};
use lite_ui::app::Cx;
use lite_ui::i18n::{self, t};

use crate::ui::Zone;
use crate::{home, Body, Sel, Studio, V};

/// Beats of the count-in.
const COUNT_IN: u32 = 4;

/// What a track is armed for, as its list shows them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Input {
    Keyboard,
    Microphone,
    /// Heard through the track's effects too: for headphones.
    MicrophoneHeard,
}

#[derive(Default)]
pub struct Recorder {
    /// The armed track's id.
    pub track: Option<(String, Input)>,
    keys: Option<Keys>,
    mic: Option<Mic>,
    /// Being recorded, from this beat.
    pub on: Option<f64>,
    pub no_count: bool,
    /// When to say that no keyboard was found.
    look: Option<Instant>,
}

impl Recorder {
    pub fn keys(&self) -> Option<&Keys> {
        self.keys.as_ref()
    }

    /// The keyboards play `p` from now on.
    pub fn play_on(&mut self, player: &lite_studio_core::rt::Player, p: TrackConfig) {
        match &self.keys {
            Some(k) => k.set(&p),
            None => self.keys = Some(Keys::new(player.line(), p)),
        }
    }

    pub fn listens(&self) -> bool {
        self.mic.is_some()
    }

    pub fn mic_peak(&self) -> f32 {
        self.mic.as_ref().map_or(0.0, |m| m.take_peak())
    }
}

impl Studio {
    pub fn armed(&self) -> Option<(usize, Input)> {
        let (id, input) = self.rec.track.as_ref()?;
        Some((self.arr.tracks.iter().position(|t| t.id == *id)?, *input))
    }

    /// What track `t` can be recorded from: a track of audio has no instrument.
    pub fn inputs(&self, t: usize) -> &'static [Input] {
        const ALL: [Input; 3] = [Input::Keyboard, Input::Microphone, Input::MicrophoneHeard];
        if self.arr.tracks.get(t).is_some_and(|t| t.kind == "audio") { &ALL[1..] } else { &ALL }
    }

    pub fn input_name(i: Input) -> &'static str {
        t(match i {
            Input::Keyboard => "lite.studio.rec.keyboard",
            Input::Microphone => "lite.studio.rec.microphone",
            Input::MicrophoneHeard => "lite.studio.rec.heard",
        })
    }

    /// Arms a track, or none.
    pub fn arm(&mut self, t: usize, input: Option<Input>) {
        self.settle();
        self.piano.follows = self.piano.open && input.is_none();
        // One is played at a time: the microphone closes the piano.
        self.piano.open &= !matches!(input, Some(Input::Microphone | Input::MicrophoneHeard));
        if !self.piano.open {
            self.wake_touchpad(false);
        }
        let id = self.arr.tracks.get(t).map(|t| t.id.clone());
        (self.rec.keys, self.rec.mic) = (None, None);
        self.player.arm(&self.arr, None, None);
        self.rec.track = id.zip(input);
        match input {
            Some(Input::Keyboard) if self.piano.open => {}
            Some(Input::Keyboard) => self.rec.look = Some(Instant::now() + Duration::from_millis(500)),
            Some(_) => {
                self.rec.mic = Some(Mic::open(self.player.line(), SourceSpec::from_env(), self.player.shared.rate()));
            }
            None => {}
        }
        self.follow_arm();
    }

    /// The instrument played by hand on track `t`: the selected voice of its
    /// selected clip, else the first of what a new clip would have.
    pub fn hand(&self, t: usize) -> Option<TrackConfig> {
        let mine = self.arr_clip().filter(|c| c.audio.is_none() && edit::track_of(&self.arr, c) == Some(t));
        let (mut p, v) = match mine {
            Some(c) => (edit::emptied(c.pattern.clone()), self.voice),
            None => (edit::track_pattern(&self.arr, t)?, 0),
        };
        let v = p.voices.get(v).or(p.voices.first())?.clone();
        p.voices = vec![v];
        Some(p)
    }

    /// The armed track follows the project: its instrument, effects, faders.
    pub fn follow_arm(&mut self) {
        self.follow_piano();
        if self.rec.track.is_none() {
            return;
        }
        let Some((t, input)) = self.armed() else {
            // The track is gone.
            self.rec = Recorder { no_count: self.rec.no_count, ..Recorder::default() };
            self.player.arm(&self.arr, None, None);
            return;
        };
        match input {
            Input::Keyboard => {
                let Some(p) = self.hand(t) else { return };
                self.player.arm(&self.arr, Some((t, Some(&p))), None);
                self.rec.play_on(&self.player, p);
            }
            Input::MicrophoneHeard => {
                let line = self.rec.mic.as_ref().filter(|_| self.player.wants_mic(&self.arr, t)).map(|m| m.monitor());
                self.player.arm(&self.arr, Some((t, None)), line);
            }
            Input::Microphone => {}
        }
    }

    /// The record button: writes from where playback is or, stopped, after a
    /// bar of the metronome. Again: done.
    pub fn toggle_record(&mut self, cx: &mut Cx<Self>) {
        if self.rec.on.is_some() {
            return self.toggle_play(cx);
        }
        let Some((t, input)) = self.armed() else {
            if self.arr.tracks.is_empty() {
                return self.say(cx, t("lite.studio.rec.noTrack"), true);
            }
            // Which one, and from what: the same list as the track's R.
            let t = self.arr_clip().and_then(|c| edit::track_of(&self.arr, c)).unwrap_or(0);
            if !self.shows_arranger() {
                self.body = Body::Arranger;
                self.layout();
            }
            return self.open_arm(cx, t);
        };
        if self.scenes.iter().any(|s| s.is_some()) {
            self.stop_all();
        }
        let playing = self.player.is_playing().then(|| self.player.line().beat()).flatten();
        let from = playing.unwrap_or(self.start_beat).max(0.0);
        // The microphone writes one long file: it does not go round.
        let looped = self.looped && input == Input::Keyboard;
        if let Some(m) = &self.rec.mic {
            let name = format!("{} {}", self.arr.title, self.arr.tracks[t].name);
            if let Err(e) = m.record(&home(), &name) {
                return self.say(cx, e, true);
            }
        }
        self.stop_preview();
        match playing {
            Some(_) => {
                self.player.set_loop(&self.arr, looped);
                self.player.open_end();
            }
            None => {
                self.waiting = Some(Instant::now());
                let after = self.rec.mic.as_ref().map(|m| m.ready());
                self.player.play_to_record(&self.arr, from, looped, if self.rec.no_count { 0 } else { COUNT_IN }, after);
            }
        }
        if let Some(k) = &self.rec.keys {
            k.record(looped.then_some(self.arr.length_beats));
        }
        self.rec.on = Some(from);
        self.relayout(cx);
    }

    /// Ends a recording under way and puts it on its track: one step to undo.
    /// Playback goes on.
    pub fn settle(&mut self) {
        let Some(from) = self.rec.on.take() else { return };
        let notes = self.rec.keys.as_ref().map(|k| k.finish()).unwrap_or_default();
        let take = self.rec.mic.as_ref().and_then(|m| m.finish());
        self.player.close();
        self.player.set_loop(&self.arr, self.looped);
        let Some((track, _)) = self.armed() else { return };
        let placed = match take {
            Some(take) => rec::put_take(&mut self.arr, track, &take, from, &mut self.lens),
            None => self.hand(track).filter(|_| !notes.is_empty()).and_then(|p| rec::put_notes(&mut self.arr, track, &notes, &p, &self.lens)),
        };
        match placed {
            Some(i) => {
                self.sel = Sel::Arr(i);
                self.check_selection();
                self.files = None;
                self.edited();
            }
            None => self.toast.show(t("lite.studio.rec.nothing").into(), false),
        }
        self.stale = true;
    }

    /// Whether the open clip has notes as they were played.
    pub fn off_grid(&self) -> bool {
        let unit = self.unit();
        self.pattern().is_some_and(|p| p.voices.iter().flat_map(|v| &v.notes).any(|n| pick::is_off(n, unit)))
    }

    /// Puts the notes of the open clip on the grid.
    pub fn snap(&mut self, cx: &mut Cx<Self>) {
        if !self.off_grid() {
            return;
        }
        let unit = self.unit();
        self.with_pattern(|p| {
            let steps = p.steps;
            for n in p.voices.iter_mut().flat_map(|v| &mut v.notes) {
                *n = pick::snap_note(n, unit, steps);
            }
        });
        self.changed(cx);
    }

    /// Called at every look at playback.
    pub fn follow_record(&mut self, cx: &mut Cx<Self>) {
        if self.rec.look.is_some_and(|at| Instant::now() >= at) {
            self.rec.look = None;
            if self.rec.keys.as_ref().is_some_and(|k| k.names().is_empty()) {
                self.say(cx, t("lite.studio.rec.noKeyboard"), false);
            }
        }
        if let Some(e) = self.rec.mic.as_ref().and_then(|m| m.failed()) {
            // What was written until then stays.
            if self.rec.on.is_some() {
                self.stop_all();
            }
            self.arm(0, None);
            self.say(cx, i18n::tf("lite.studio.rec.noMicrophone", &[("error", &e)]), true);
            self.relayout(cx);
        }
    }

    /// The lane being recorded, from its start to the playhead, on screen.
    pub fn recorded_rect(&self) -> Option<lite_ui::R> {
        let (from, (t, _), head) = (self.rec.on?, self.armed()?, self.shown.head?);
        let v = self.view(V::Arr);
        let (o, m) = (v.origin(Zone::Main), v.zone_rect(Zone::Main));
        let x = o.0 + self.scale.x(from);
        let (x0, x1) = (x.max(m.0), (o.0 + head).min(m.0 + m.2));
        let y = o.1 + self.lane_y(t) + 2.0;
        (x1 > x0).then_some((x0, y, x1 - x0, crate::views::LANE_H - 5.0))
    }

    /// Whether playback has to be watched for the recording's sake.
    pub fn watches_record(&self) -> bool {
        self.rec.look.is_some() || self.rec.listens() || self.player.shared.now().count > 0.0
    }
}
