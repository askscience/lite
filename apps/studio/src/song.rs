//! The browser's AI song page: what the song should be, who writes it, the
//! songs on their way. The user chooses who writes in Settings > Assistant >
//! Music; without a choice the page is one line and a button to make it.
//! Writing itself is [`crate::jobs`]'s.

use std::time::{Duration, Instant};

use lite_ai::music::custom::Descriptor;
use lite_ai::music::{yue2, Caps, Kind as Who, MusicProfile, Request};
use lite_studio_core::edit;
use lite_ui::app::Cx;
use lite_ui::button::ButtonKind;
use lite_ui::clipboard::Clipboard;
use lite_ui::keys::{code, Key};
use lite_ui::textarea::{TaEvent, TaStyle, TextArea};
use lite_ui::{i18n, Weight};

use crate::jobs::{self, Job, State};
use crate::ui::*;
use crate::{Body, Browse, Sel, Studio, Tab, APP, V};

/// Lengths on offer, seconds; those the service can do.
const LENGTHS: [u32; 12] = [15, 30, 45, 60, 90, 120, 150, 180, 240, 300, 380, 600];
const AREA_SIZE: f32 = 13.5;

fn t(k: &'static str) -> &'static str {
    i18n::t(k)
}

/// "3:05".
fn minutes(secs: u64) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// Who writes the songs, as chosen in Settings.
#[derive(Clone, Debug)]
pub struct Writer {
    pub profile: MusicProfile,
    pub name: String,
    pub caps: Caps,
    /// A message key: what is not set up yet.
    pub missing: Option<&'static str>,
    /// The price in the words of a service from a file.
    said_price: String,
}

impl Writer {
    fn of(p: &MusicProfile) -> Writer {
        let d = (p.kind == Who::Custom).then(|| Descriptor::load(&p.path).ok()).flatten();
        Writer { name: p.who(), caps: p.caps(), missing: p.missing(), said_price: d.map(|d| d.price).unwrap_or_default(), profile: p.clone() }
    }

    /// About what a song of this length costs; empty for one that is free.
    pub fn price(&self, seconds: u32) -> String {
        if !self.profile.is_paid() {
            String::new()
        } else if let Some(usd) = self.profile.cost(seconds) {
            i18n::tf("lite.music.price.song", &[("price", &format!("{usd:.2}"))])
        } else if !self.said_price.is_empty() {
            self.said_price.clone()
        } else {
            i18n::tf("lite.music.price.site", &[("site", &lite_ai::url::host_of(self.profile.kind.facts().price_url))])
        }
    }
}

pub struct Songs {
    /// The user wants AI at all (Settings > Assistant).
    pub on: bool,
    pub writer: Option<Writer>,
    pub title: String,
    pub seconds: u32,
    pub instrumental: bool,
    /// The project takes the song's tempo.
    pub tempo: bool,
    pub style: TextArea,
    pub lyrics: TextArea,
    pub focus: Option<Area>,
    pub jobs: Vec<Job>,
    clip: Option<Clipboard>,
    pasting: bool,
    /// When the running song's clock is painted again.
    pub next: Option<Instant>,
}

impl Songs {
    /// The page as it is now: who writes, and the songs under way.
    pub fn new() -> Songs {
        let mut s = Songs { jobs: jobs::list(), ..Songs::empty() };
        s.read();
        s
    }

    fn empty() -> Songs {
        let area = |max| {
            let mut a = TextArea::new(TaStyle::field(AREA_SIZE));
            a.max_len = max;
            a
        };
        Songs {
            on: false,
            writer: None,
            title: String::new(),
            seconds: 120,
            instrumental: false,
            tempo: false,
            style: area(4000),
            lyrics: area(5000),
            focus: None,
            jobs: Vec::new(),
            clip: None,
            pasting: false,
            next: None,
        }
    }

    /// Reads who writes songs.
    pub fn read(&mut self) {
        let c = lite_ai::Config::load();
        self.on = c.enabled;
        self.writer = c.music.current().map(Writer::of);
        if let Some(w) = &self.writer {
            self.seconds = self.seconds.clamp(w.caps.seconds.0, w.caps.seconds.1);
        }
    }

    pub fn area(&mut self, a: Area) -> &mut TextArea {
        match a {
            Area::Style => &mut self.style,
            Area::Lyrics => &mut self.lyrics,
        }
    }

    pub fn running(&self) -> Option<usize> {
        self.jobs.iter().position(Job::running)
    }

    pub fn lengths(&self) -> Vec<u32> {
        let (lo, hi) = self.writer.as_ref().map_or((30, 300), |w| w.caps.seconds);
        LENGTHS.into_iter().filter(|s| (lo..=hi).contains(s)).collect()
    }

    fn request(&self) -> Request {
        Request { title: self.title.trim().into(), style: self.style.text(), lyrics: self.lyrics.text(), instrumental: self.instrumental, seconds: self.seconds, seed: None }
    }

    /// The descriptor a paste comes through.
    pub fn fd(&self) -> Option<std::os::fd::BorrowedFd<'_>> {
        self.clip.as_ref().map(|c| c.paste_fd().unwrap_or(c.fd()))
    }
}

pub fn length_label(s: u32) -> String {
    minutes(s as u64)
}

impl Studio {
    pub fn song_shown(&self) -> bool {
        self.tab == Tab::Song && self.search.is_empty() && self.view(V::Browser).is_shown()
    }

    /// The page's items, in the browser `w` wide. Where they end.
    pub fn build_song(&mut self, b: &mut Build, w: f32) -> f32 {
        const X: f32 = 14.0;
        let iw = w - 2.0 * X;
        let text = self.text.borrow();
        let mut y = 4.0;
        let note = |b: &mut Build, y: &mut f32, s: &str, tone: Tone| {
            if s.is_empty() {
                return;
            }
            let mut lines = Vec::new();
            text.wrap(s, 12.5, Weight::Regular, iw, &mut lines);
            let h = lines.len() as f32 * lite_ui::theme::line(17.0);
            b.add((X, *y, iw, h), None, Kind::Note { s: s.to_string(), tone });
            *y += h + 8.0;
        };
        let jobs = self.songs.jobs.clone();
        for (i, j) in jobs.iter().enumerate() {
            let n = i as u8;
            b.add((X - 8.0, y, iw + 16.0, 58.0), None, Kind::Card { dot: None, faded: true });
            let tools: &[(SongHit, &'static str)] = match j.state {
                State::Queued | State::Running => &[(SongHit::Stop(n), "ui/stop")],
                State::Done => &[(SongHit::Put(n), "ui/plus"), (SongHit::Dismiss(n), "ui/close")],
                _ => &[(SongHit::Dismiss(n), "ui/close")],
            };
            for (k, (h, icon)) in tools.iter().rev().enumerate() {
                b.icon((w - X - 26.0 - k as f32 * 30.0, y + 4.0, 28.0, 28.0), Hit::Song(*h), icon, false);
            }
            let tw = iw - tools.len() as f32 * 30.0;
            b.text((X, y + 6.0, tw, 20.0), j.title(), 13.5, Tone::Fg, At::Left);
            if j.running() {
                b.add((X, y + 27.0, iw, 26.0), None, Kind::Song(n));
                y += 66.0;
                note(b, &mut y, t("lite.studio.song.close"), Tone::Muted);
                if j.paid {
                    note(b, &mut y, &i18n::tf("lite.studio.song.stopPaid", &[("name", &j.who)]), Tone::Muted);
                }
                continue;
            }
            // Why there is none can be long: under the card.
            let (s, tone) = match j.state {
                State::Done => (t("plugin.studio.ai.done").to_string(), Tone::Accent),
                State::Lost => (t("plugin.studio.ai.lost").to_string(), Tone::Danger),
                _ => (j.fail.as_ref().map(jobs::why).unwrap_or_else(|| t("plugin.studio.ai.failed").into()), Tone::Danger),
            };
            y += 30.0;
            note(b, &mut y, &s, tone);
            if let Some(c) = b.items.iter_mut().rev().find(|i| matches!(i.kind, Kind::Card { .. })) {
                c.r.3 = y - c.r.1;
            }
            y += 8.0;
        }
        let Some(who) = self.songs.writer.clone() else {
            note(b, &mut y, t("lite.studio.song.nobody"), Tone::Fg);
            b.button((X, y, iw.min(200.0), 32.0), Hit::Song(SongHit::Choose), t("lite.studio.song.choose"), Some("ui/settings"), ButtonKind::Secondary);
            return y + 40.0;
        };
        note(b, &mut y, &i18n::tf("lite.studio.song.by", &[("name", &who.name)]), Tone::Muted);
        if let Some(m) = who.missing {
            note(b, &mut y, t(m), Tone::Danger);
            b.button((X, y, iw.min(200.0), 32.0), Hit::Song(SongHit::Choose), t("lite.studio.song.choose"), Some("ui/settings"), ButtonKind::Secondary);
            return y + 40.0;
        }
        let label = |b: &mut Build, y: &mut f32, s: &str| {
            b.text((X, *y, iw, 18.0), s, 12.5, Tone::Muted, At::Left);
            *y += 21.0;
        };
        label(b, &mut y, t("plugin.studio.ai.style"));
        self.songs.style.set_rect((X, y, iw, 74.0), &*text);
        b.add((X, y, iw, 74.0), Some(Hit::Write(Area::Style)), Kind::Area(Area::Style));
        y += 84.0;
        let chip = |b: &mut Build, y: &mut f32, h: SongHit, s: &'static str, on: bool| {
            let cw = (text.width(s, 12.5, Weight::Medium) + 24.0).min(iw);
            b.add((X, *y, cw, 28.0), Some(Hit::Song(h)), Kind::Chip { label: s.into(), on, dot: None });
            *y += 36.0;
        };
        if !who.caps.lyrics {
            note(b, &mut y, t("lite.studio.song.noVoice"), Tone::Muted);
        } else {
            if who.caps.instrumental {
                chip(b, &mut y, SongHit::Instrumental, t("lite.studio.song.instrumental"), self.songs.instrumental);
            }
            if !self.songs.instrumental || !who.caps.instrumental {
                label(b, &mut y, t("plugin.studio.ai.lyrics"));
                self.songs.lyrics.set_rect((X, y, iw, 132.0), &*text);
                b.add((X, y, iw, 132.0), Some(Hit::Write(Area::Lyrics)), Kind::Area(Area::Lyrics));
                y += 138.0;
                note(b, &mut y, t("plugin.studio.ai.lyricsHint"), Tone::Muted);
            }
        }
        label(b, &mut y, t("plugin.studio.ai.songTitle"));
        b.field((X, y, iw, 32.0), F::SongTitle, self.songs.title.clone(), t("plugin.studio.ai.titlePlaceholder"), 13.5);
        y += 42.0;
        if who.caps.length {
            label(b, &mut y, t("plugin.studio.clip.duration"));
            b.select((X, y, iw.min(140.0), 32.0), S::SongLength, length_label(self.songs.seconds));
            y += 42.0;
        } else {
            note(b, &mut y, t("lite.studio.song.ownLength"), Tone::Muted);
        }
        chip(b, &mut y, SongHit::Tempo, t("plugin.studio.ai.matchTempo"), self.songs.tempo);
        if who.profile.kind == Who::Local {
            let n = (self.songs.seconds as f64 / 60.0 * yue2::MINUTES_PER_MINUTE).ceil().max(1.0);
            note(b, &mut y, &i18n::tf("lite.studio.song.time", &[("n", &format!("{n:.0}"))]), Tone::Muted);
        }
        note(b, &mut y, &who.price(self.songs.seconds), Tone::Muted);
        if self.songs.running().is_none() {
            b.button((X, y, iw.min(200.0), 34.0), Hit::Song(SongHit::Generate), t("plugin.studio.ai.generate"), None, ButtonKind::Primary);
            y += 42.0;
        }
        y
    }

    /// What the page's icon buttons do.
    pub fn song_name(&self, h: SongHit) -> &'static str {
        match h {
            SongHit::Open => t("plugin.studio.ai.title"),
            SongHit::Stop(_) => t("lite.studio.cancel"),
            SongHit::Put(_) => t("lite.studio.song.put"),
            SongHit::Dismiss(_) => t("lite.studio.discard"),
            _ => "",
        }
    }

    /// What a running song says of itself.
    pub fn song_line(&self, i: u8) -> (String, Option<f32>) {
        let Some(j) = self.songs.jobs.get(i as usize) else { return (String::new(), None) };
        (i18n::tf("plugin.studio.ai.running", &[("time", &minutes(jobs::now().saturating_sub(j.started)))]), j.progress)
    }

    pub fn open_song(&mut self, cx: &mut Cx<Self>) {
        self.songs.read();
        self.songs.jobs = jobs::list();
        self.open_browser(cx, Tab::Song, Browse::Plain);
    }

    pub fn song_press(&mut self, cx: &mut Cx<Self>, h: SongHit) {
        match h {
            SongHit::Open => {
                if self.song_shown() && !self.panes.is_stacked() {
                    self.close_browser(cx);
                } else {
                    self.open_song(cx);
                }
                return;
            }
            SongHit::Choose => return lite_core::bus::send_or_start("lite-settings", "music"),
            SongHit::Instrumental => self.songs.instrumental ^= true,
            SongHit::Tempo => self.songs.tempo ^= true,
            SongHit::Generate => return self.generate(cx),
            SongHit::Stop(i) => {
                if let Some(j) = self.songs.jobs.get(i as usize) {
                    j.stop();
                }
                return;
            }
            SongHit::Put(i) => {
                if let Some(j) = self.songs.jobs.get(i as usize).cloned() {
                    self.put_song(cx, &j);
                }
            }
            SongHit::Dismiss(i) => {
                if (i as usize) < self.songs.jobs.len() {
                    self.songs.jobs.remove(i as usize).forget();
                }
            }
        }
        self.relayout(cx);
    }

    /// Asks for the song; one that costs money is confirmed first.
    fn generate(&mut self, cx: &mut Cx<Self>) {
        if self.songs.running().is_some() {
            return;
        }
        // As it is set up now, not when the page was opened.
        self.songs.read();
        let Some(w) = self.songs.writer.clone() else { return self.relayout(cx) };
        match jobs::new_job(&w.profile, &self.songs.request(), "") {
            Err(k) => {
                self.say(cx, t(k), true);
                self.relayout(cx);
            }
            Ok(mut j) => {
                j.tempo = self.songs.tempo;
                if !j.paid {
                    return self.start_song(cx, j);
                }
                let msg = format!("{}\n{}", i18n::tf("lite.studio.song.ask", &[("name", &w.name)]), w.price(self.songs.seconds));
                self.ask(cx, msg, t("plugin.studio.ai.generate"), false, crate::Ask::Song(Box::new(j)));
            }
        }
    }

    pub fn start_song(&mut self, cx: &mut Cx<Self>, mut j: Job) {
        // It needs a project to come back to.
        if self.arr_id.is_none() && !self.save(cx) {
            return;
        }
        j.arrangement = self.arr_id.clone().unwrap_or_default();
        j.started = jobs::now();
        // What failed before has been read by now.
        self.songs.jobs.retain(|j| {
            let keep = j.running() || j.state == State::Done;
            if !keep {
                j.forget();
            }
            keep
        });
        if let Err(e) = j.start() {
            eprintln!("{APP}: song: {e}");
            j.forget();
            return self.say(cx, t("plugin.studio.ai.failed"), true);
        }
        self.songs.jobs.insert(0, j);
        self.views[V::Browser as usize].sy.jump(0.0);
        self.relayout(cx);
    }

    /// The writing process says that a song moved on.
    pub fn song_moved(&mut self, cx: &mut Cx<Self>, id: &str) {
        let at = self.songs.jobs.iter().position(|j| j.id == id);
        match (Job::load(id), at) {
            // Stopped: the process put its file away.
            (None, Some(i)) => {
                self.songs.jobs.remove(i);
            }
            (None, None) => return,
            (Some(j), _) => {
                if j.state == State::Done && self.put_song(cx, &j) {
                    return self.relayout(cx);
                }
                match at {
                    Some(i) => self.songs.jobs[i] = j,
                    None => self.songs.jobs.insert(0, j),
                }
            }
        }
        if self.song_shown() {
            self.relayout(cx);
        }
    }

    /// Puts a finished song on a new track of its project, open or saved; of
    /// the open one when its own is gone and the user asked. True when done.
    fn put_song(&mut self, cx: &mut Cx<Self>, j: &Job) -> bool {
        let known = self.songs.jobs.iter().any(|o| o.id == j.id && o.state == State::Done);
        let saved = self.arr_id.as_deref() != Some(&j.arrangement) && j.put_in_saved().is_ok_and(|ok| ok);
        if !saved && !known && self.arr_id.as_deref() != Some(&j.arrangement) {
            return false;
        }
        if saved {
            self.read_lists();
            self.say(cx, i18n::tf("plugin.studio.ai.ready", &[("name", j.title())]), false);
        } else {
            let i = j.put_in(&mut self.arr, 0.0);
            self.lens.insert(j.path.clone(), j.seconds);
            edit::fit_length(&mut self.arr, &self.lens);
            self.sel = Sel::Arr(i);
            if !self.shows_arranger() {
                self.body = Body::Arranger;
            }
            self.changed(cx);
            self.fit();
            self.say(cx, t("plugin.studio.ai.added"), false);
        }
        if self.files.is_some() {
            self.worker.send(crate::work::Work::Library);
        }
        j.forget();
        self.songs.jobs.retain(|o| o.id != j.id);
        true
    }

    /* ── writing ── */

    pub fn song_focus(&mut self, cx: &mut Cx<Self>, a: Option<Area>) {
        if self.songs.focus == a {
            return;
        }
        for (x, f) in [(self.songs.focus, false), (a, true)] {
            if let Some(x) = x {
                self.songs.area(x).focused = f;
            }
        }
        self.songs.focus = a;
        self.mark(cx, self.view(V::Browser).area);
    }

    /// Repaints what changed in the text being written.
    pub fn mark_area_text(&mut self, cx: &mut Cx<Self>, a: Area) {
        if let Some(r) = self.songs.area(a).take_damage() {
            let v = self.view(V::Browser);
            let o = v.origin(Zone::Main);
            if let Some(r) = cut((r.0 + o.0, r.1 + o.1, r.2, r.3), v.zone_rect(Zone::Main)) {
                self.mark(cx, r);
            }
        }
    }

    /// The pointer in the content of the page.
    pub fn song_at(&self, x: f32, y: f32) -> (f32, f32) {
        self.view(V::Browser).local(Zone::Main, x, y)
    }

    pub fn song_key(&mut self, cx: &mut Cx<Self>, a: Area, k: Key) {
        let e = {
            let text = self.text.borrow();
            match a {
                Area::Style => self.songs.style.key(k, &*text),
                Area::Lyrics => self.songs.lyrics.key(k, &*text),
            }
        };
        match e {
            TaEvent::Copy(s) | TaEvent::Cut(s) => {
                if let Some(c) = self.clipboard() {
                    c.set(s);
                }
            }
            TaEvent::Paste => match self.clipboard().map(|c| c.request()) {
                Some(Some(s)) => self.song_insert(a, &s),
                Some(None) => self.songs.pasting = true,
                None => {}
            },
            TaEvent::Ignored => match k.code {
                code::ESC => return self.song_focus(cx, None),
                code::TAB => {
                    let other = if a == Area::Style { Area::Lyrics } else { Area::Style };
                    let there = self.view(V::Browser).find(Hit::Write(other)).is_some();
                    return self.song_focus(cx, there.then_some(other));
                }
                _ => {}
            },
            _ => {}
        }
        self.mark_area_text(cx, a);
    }

    pub fn clipboard(&mut self) -> Option<&mut Clipboard> {
        if self.songs.clip.is_none() {
            self.songs.clip = Clipboard::connect();
        }
        self.songs.clip.as_mut()
    }

    fn song_insert(&mut self, a: Area, s: &str) {
        let text = self.text.borrow();
        match a {
            Area::Style => self.songs.style.insert(s, &*text),
            Area::Lyrics => self.songs.lyrics.insert(s, &*text),
        };
    }

    /// The clipboard has something to say.
    pub fn song_paste(&mut self, cx: &mut Cx<Self>) {
        let Some(c) = &mut self.songs.clip else { return };
        if c.paste_fd().is_none() {
            return c.dispatch();
        }
        let Some(s) = c.paste_ready() else { return };
        if let (true, Some(a)) = (std::mem::take(&mut self.songs.pasting), self.songs.focus) {
            self.song_insert(a, &s);
            self.mark_area_text(cx, a);
            return;
        }
        self.pasted(cx, &s);
    }

    /// Once a second while a song is being written and the page shows it.
    pub fn song_tick(&mut self, cx: &mut Cx<Self>, now: Instant) {
        let on = self.song_shown() && self.songs.running().is_some();
        if !on {
            self.songs.next = None;
            return;
        }
        if self.songs.next.is_some_and(|t| now < t) {
            return;
        }
        self.songs.next = Some(now + Duration::from_secs(1));
        let v = self.view(V::Browser);
        if let Some(r) = v.items.iter().find(|i| matches!(i.kind, Kind::Song(_))).and_then(|i| v.on_screen(i)) {
            self.mark(cx, r);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_price_is_of_this_song() {
        i18n::load(APP, include_str!("../i18n/en.json"));
        let w = |kind| Writer::of(&MusicProfile { kind, ..Default::default() });
        assert!(w(Who::ElevenLabs).price(120).contains("0.30"));
        assert!(w(Who::Google).price(120).contains("0.10"));
        assert!(w(Who::Mureka).price(120).contains("platform.mureka.ai"));
        assert!(w(Who::Local).price(120).is_empty() && w(Who::Server).price(120).is_empty());
    }

    #[test]
    fn lengths_are_those_the_service_can_do() {
        let mut s = Songs { writer: Some(Writer::of(&MusicProfile { kind: Who::Google, ..Default::default() })), ..Songs::empty() };
        assert_eq!((s.lengths()[0], *s.lengths().last().unwrap()), (45, 300));
        s.writer = Some(Writer::of(&MusicProfile { kind: Who::Mureka, ..Default::default() }));
        assert_eq!(s.lengths(), [120, 150, 180, 240, 300]);
    }
}
