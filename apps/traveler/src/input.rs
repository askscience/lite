//! Traveler's pointer, keys and what each control does.

use std::time::{Duration, Instant};

use lite_ui::app::{Cx, Pointer, BTN_LEFT, BTN_RIGHT};
use lite_ui::autocomplete::{AcKey, Suggestion};
use lite_ui::dialog::{DialogEvent, Prompt};
use lite_ui::field::FieldEvent;
use lite_ui::keys::{code, Key};
use lite_ui::menu::{Click, ContextMenu, Entry, Item};
use lite_ui::pinned::{TagEvent, Took};
use lite_ui::{i18n, inside};

use crate::net::{For, Job};
use crate::state::{Place, Source};
use crate::view::BAR;
use crate::{fmt, t, Ask2, Hit, Hold, Page, Pane, Traveler, SETTLE};

pub const LONG_PRESS: Duration = Duration::from_millis(550);
/// A press that moved less than this is a click.
const SLOP: f32 = 5.0;

const M_TO: u32 = 1;
const M_FROM: u32 = 2;
const M_WHAT: u32 = 3;
const M_HERE: u32 = 4;
const M_CENTRE: u32 = 5;
const M_END: u32 = 6;
const M_STYLE: u32 = 10;
const M_AVOID: u32 = 20;

impl Traveler {
    /// Takes the keyboard from the fields.
    pub fn blur(&mut self) {
        self.focus = None;
        self.ac.close();
        for f in [&mut self.search, &mut self.from, &mut self.to] {
            f.focused = false;
        }
    }

    fn focus_on(&mut self, cx: &mut Cx<Self>, k: Hit) {
        self.blur();
        self.focus = Some(k);
        match k {
            Hit::From => self.from.focused = true,
            Hit::To => self.to.focused = true,
            _ => self.search.focused = true,
        }
        self.suggest(cx);
        self.mark_all(cx);
    }

    fn style_entries(&self) -> Vec<Entry> {
        [("style.auto", "ui/contrast"), ("style.light", "ui/brightness"), ("style.dark", "ui/contrast"), ("style.color", "ui/palette")]
            .iter()
            .enumerate()
            .map(|(i, (k, icon))| Entry::Item(Item::new(M_STYLE + i as u32, t(k), icon).checked(self.set.style == i)))
            .collect()
    }

    fn set_style(&mut self, cx: &mut Cx<Self>, i: usize) {
        self.set.style = i;
        self.set.save();
        self.restyle(cx);
        self.relayout(cx);
    }

    pub fn whats_at(&mut self, x: f32, y: f32) {
        if self.nav.is_none() {
            let (lon, lat) = self.view.to_geo(x, y);
            self.reverse(For::Show, lat, lon);
        }
    }

    fn reverse(&mut self, f: For, lat: f64, lon: f64) {
        self.net.send(Job::Reverse(f, lat, lon));
    }

    // ---------- suggestions ----------

    /// What a field offers while typing: places already known (saved, recent)
    /// and, first, the search itself. Nominatim's rules allow no search at
    /// every key, so the network is asked only on Enter or that row.
    fn suggest(&mut self, cx: &mut Cx<Self>) {
        let Some(k) = self.focus else { return };
        let q = match k {
            Hit::From => self.from.text(),
            Hit::To => self.to.text(),
            _ => self.search.text(),
        }
        .trim()
        .to_string();
        let low = q.to_lowercase();
        let mut known: Vec<Place> = Vec::new();
        for p in self.set.places.iter().chain(&self.set.recent) {
            let fits = low.is_empty() || p.name.to_lowercase().contains(&low) || p.address.to_lowercase().contains(&low);
            if fits && known.len() < 5 && !known.iter().any(|x| x.same(p)) {
                known.push(p.clone());
            }
        }
        let ask = (q.chars().count() >= 2).then_some(q);
        self.offer(cx, k, known, ask);
    }

    /// Opens the list under field `k`: the search row when there are words to
    /// search, then the places.
    pub fn offer(&mut self, cx: &mut Cx<Self>, k: Hit, places: Vec<Place>, ask: Option<String>) {
        if self.focus != Some(k) {
            return;
        }
        let old = self.ac.area();
        let rows: Vec<Suggestion> = ask.iter().map(|q| (q.as_str(), t("search.placeholder"))).chain(places.iter().map(|p| (p.name.as_str(), p.address.as_str()))).map(|(title, sub)| Suggestion { avatar: String::new(), ..Suggestion::new(title, sub) }).collect();
        self.ac_search = ask.is_some();
        self.ac_items = places;
        self.ac.set(rows);
        self.place_ac();
        self.mark(cx, old);
        self.mark(cx, self.ac.area());
        if let Some(r) = self.ac_anchor() {
            self.mark(cx, Self::around(r));
        }
    }

    fn pick(&mut self, cx: &mut Cx<Self>, i: usize) {
        let i = match (self.ac_search, i) {
            (true, 0) => return self.submit(cx),
            (true, i) => i - 1,
            (false, i) => i,
        };
        let Some(p) = self.ac_items.get(i).cloned() else { return };
        match self.focus {
            Some(Hit::From) => {
                self.plan.from = Some(p);
                self.blur();
                self.compute_routes(cx);
            }
            Some(Hit::To) => {
                self.set.remember(&p);
                self.plan.to = Some(p);
                self.blur();
                self.compute_routes(cx);
            }
            _ => {
                self.search.set(&p.name);
                self.close_search();
                self.show_place(cx, p, true);
                self.panes.show(Pane::Panel);
                self.relayout(cx);
            }
        }
    }

    /// Enter in a field.
    fn submit(&mut self, cx: &mut Cx<Self>) {
        match self.focus {
            Some(k @ (Hit::From | Hit::To)) => {
                let text = if k == Hit::From { self.from.text() } else { self.to.text() }.trim().to_string();
                let f = if k == Hit::From { For::From } else { For::To };
                if text.is_empty() {
                    // Empty: your position, or no destination.
                    if k == Hit::From {
                        self.plan.from = None;
                    } else {
                        self.plan.to = None;
                    }
                    self.blur();
                    return self.compute_routes(cx);
                }
                self.ac.close();
                self.fill_ticket = self.net.send(Job::Fill(f, text));
                self.mark_all(cx);
            }
            _ => {
                let q = self.search.text().to_string();
                self.close_search();
                self.run_search(cx, &q);
            }
        }
    }

    fn clear_results(&mut self, cx: &mut Cx<Self>) {
        self.search.set("");
        self.results = None;
        self.category = None;
        self.close_search();
        self.relayout(cx);
        self.mark_all(cx);
    }

    // ---------- tags ----------

    pub fn open_tags(&mut self, cx: &mut Cx<Self>, from: Option<lite_ui::R>) {
        // The search written, or the one shown, can be kept as a tag.
        let q = if self.search.text().trim().is_empty() { self.results.as_ref().filter(|_| self.category.is_none()).map(|r| r.title.clone()).unwrap_or_default() } else { self.search.text().to_string() };
        self.close_search();
        self.layout();
        self.tags.open(&self.text, (self.w, self.h), from, crate::tag_groups(), &q);
        self.mark_all(cx);
    }

    fn tags_did(&mut self, cx: &mut Cx<Self>, took: Took) -> bool {
        if let Some(r) = took.mark {
            self.mark(cx, r);
        }
        match took.event {
            Some(TagEvent::Open) => {
                let at = self.rect_of(Hit::Tags).or_else(|| self.strip.bar.area());
                self.open_tags(cx, at);
            }
            Some(TagEvent::Apply(t)) => self.use_tag(cx, &t),
            Some(TagEvent::Clear(_)) => self.clear_results(cx),
            Some(TagEvent::Changed) => self.relayout(cx),
            Some(TagEvent::Extra(..)) | None => {}
        }
        took.used
    }

    fn close_search(&mut self) {
        self.blur();
        self.search_open = false;
    }

    pub fn paste(&mut self, cx: &mut Cx<Self>, s: &str) {
        let line = s.lines().next().unwrap_or("");
        let changed = match self.focus {
            Some(Hit::From) => self.from.insert(line),
            Some(Hit::To) => self.to.insert(line),
            Some(_) => self.search.insert(line),
            None => false,
        };
        if changed {
            self.suggest(cx);
        }
    }

    // ---------- controls ----------

    pub fn press(&mut self, cx: &mut Cx<Self>, h: Hit, x: f32, y: f32) {
        match h {
            Hit::Section(i) => {
                self.section(cx, i as usize);
                self.panes.show(Pane::Panel);
                self.relayout(cx);
            }
            Hit::Search | Hit::From | Hit::To => {
                if self.focus != Some(h) {
                    self.focus_on(cx, h);
                }
                let r = self.ac_anchor().unwrap_or((x, y, 0.0, 0.0));
                match h {
                    Hit::From => self.from.click(&self.text, r, x, 13.5),
                    Hit::To => self.to.click(&self.text, r, x, 13.5),
                    _ => {
                        let parts = lite_ui::field::search_parts(r, !self.search.is_empty());
                        self.search.click(&self.text, parts.field, x, 13.5);
                    }
                }
            }
            Hit::SearchOpen => {
                self.search_open = true;
                self.layout();
                self.focus_on(cx, Hit::Search);
            }
            Hit::SearchClear => self.clear_results(cx),
            Hit::Tags => {
                let r = self.rect_of(Hit::Tags).or_else(|| self.strip.bar.area());
                self.open_tags(cx, r);
            }
            Hit::Style => {
                let r = self.rect_of(Hit::Style).unwrap_or((x, y, 1.0, 1.0));
                self.menu = Some(ContextMenu::open(&self.text, self.style_entries(), r, (self.w, self.h)));
                self.mark_all(cx);
            }
            Hit::Settings => {
                let on = self.page != Page::Settings;
                self.track = None;
                self.page = if on { Page::Settings } else { Page::None };
                self.col.scroll.reset();
                self.panes.show(Pane::Panel);
                self.redraw_map(cx);
                self.relayout(cx);
            }
            Hit::Voice | Hit::VoiceRow => {
                self.set.voice = !self.set.voice;
                self.set.save();
                if !self.set.voice {
                    lite_voice::client::stop();
                }
                self.relayout(cx);
            }
            Hit::Overview => {
                self.set_follow(cx, false);
                let b = self.nav.as_ref().map(|n| n.session.route().bbox);
                self.fit(cx, b);
                self.relayout(cx);
            }
            Hit::End => self.end_navigation(cx),
            Hit::More => {
                let pages = self.pages();
                let fill = self.fill(&pages);
                self.strip.toggle_menu(&self.text, &fill, (self.w, self.h));
                self.mark_all(cx);
            }
            Hit::MoreRow(_) | Hit::Map | Hit::Edge => {}
            Hit::Back => self.back(cx),
            Hit::Nearby => {
                let r = self.rect_of(Hit::Nearby);
                self.open_tags(cx, r);
            }
            Hit::Result(i) => {
                if let Some(p) = self.results.as_ref().and_then(|r| r.items.get(i as usize)).cloned() {
                    self.show_place(cx, p, true);
                }
            }
            Hit::Recent(i) => {
                if let Some(p) = self.set.recent.get(i as usize).cloned() {
                    self.show_place(cx, p, true);
                }
            }
            Hit::Saved(i) => {
                if let Some(p) = self.set.places.get(i as usize).cloned() {
                    self.show_place(cx, p, true);
                }
            }
            Hit::Unsave(i) => {
                if let Some(p) = self.set.places.get(i as usize).cloned() {
                    self.star(cx, &p);
                }
            }
            Hit::Here => match self.puck {
                Some(p) => self.reverse(For::Show, p.lat, p.lon),
                None => self.press(cx, Hit::Settings, x, y),
            },
            Hit::Directions | Hit::PeekGo => {
                let to = match (&self.place, &self.page) {
                    (Some(p), _) => Some(p.clone()),
                    (None, Page::Card(a)) => a.coordinates.as_ref().map(|c| Place { lat: c.lat, lon: c.lon, name: a.destination.clone().unwrap_or_else(|| a.title.clone()), address: String::new() }),
                    _ => None,
                };
                if let Some(to) = to {
                    self.open_directions(cx, to, None);
                }
            }
            Hit::Go => {
                if let Some(p) = self.place.clone() {
                    self.start_navigation(cx, p);
                }
            }
            Hit::GoRoute => {
                if let Some(p) = self.plan.to.clone() {
                    self.start_navigation(cx, p);
                }
            }
            Hit::Star => {
                if let Some(p) = self.place.clone() {
                    self.star(cx, &p);
                }
            }
            Hit::Copy => {
                if let (Some(p), Some(c)) = (&self.place, &mut self.clip) {
                    c.set(fmt::coords(p.lat, p.lon));
                    self.say_toast(cx, t("toast.copied"), false);
                }
            }
            Hit::ClosePlace => {
                self.place = None;
                self.relayout(cx);
            }
            Hit::Profile(i) => {
                self.set.profile = i as usize;
                self.set.save();
                self.compute_routes(cx);
            }
            Hit::Swap => {
                let from = self.plan.from.take();
                self.plan.from = self.plan.to.take();
                // "Your position" swapped to the end becomes a place.
                self.plan.to = from.or_else(|| self.my_position());
                self.compute_routes(cx);
            }
            Hit::Avoid => {
                let s = &self.set;
                let list = [("dir.avoid.tolls", s.avoid_tolls, s.profile == 0), ("dir.avoid.highways", s.avoid_highways, s.profile == 0), ("dir.avoid.ferries", s.avoid_ferries, true)];
                let icons = ["ui/lock", "ui/car", "ui/ferry"];
                let v = list.iter().enumerate().filter(|(_, x)| x.2).map(|(i, x)| Entry::Item(Item::new(M_AVOID + i as u32, t(x.0), icons[i]).checked(x.1))).collect();
                let r = self.rect_of(Hit::Avoid).unwrap_or((x, y, 1.0, 1.0));
                self.menu = Some(ContextMenu::open(&self.text, v, r, (self.w, self.h)));
                self.mark_all(cx);
            }
            Hit::Route(i) => {
                self.plan.selected = i as usize;
                self.redraw_map(cx);
                self.relayout(cx);
            }
            Hit::NewTrip => {
                let mut p = Prompt::new(t("trip.namePrompt").into(), "", t("trip.new"), t("action.close"));
                p.layout(&self.text, self.w, self.h);
                self.prompt = Some(p);
                self.mark_all(cx);
            }
            Hit::Trip(i) => {
                if let Some(trip) = self.trips.get(i as usize).cloned() {
                    self.open_trip(cx, trip);
                }
            }
            Hit::EndTrip => {
                if let Page::Trip(trip) = self.page.clone() {
                    self.ask_confirm(i18n::tf("plugin.traveler.trip.endConfirm", &[("name", &trip.name)]), t("trip.end"), Ask2::EndTrip(trip));
                    self.mark_all(cx);
                }
            }
            Hit::StartTrip => {
                if let Page::Trip(trip) = self.page.clone() {
                    self.change_trip(cx, &trip.id, true);
                }
            }
            Hit::Card(i) => {
                if let Some(a) = self.cards.get(i as usize).cloned() {
                    self.open_card(cx, a);
                }
            }
            Hit::DropCard => {
                if let Page::Card(a) = self.page.clone() {
                    self.ask_confirm(a.title.clone(), t("action.unsave"), Ask2::DropCard(a.id));
                    self.mark_all(cx);
                }
            }
            Hit::Origin(i) => {
                self.set.source = [Source::Auto, Source::Host, Source::Manual][i.min(2) as usize];
                self.set.save();
                self.here = None;
                self.start_gps(cx);
                self.relayout(cx);
            }
            Hit::UseCenter => {
                let (lon, lat) = self.view.camera().center();
                self.reverse(For::Manual, lat, lon);
            }
            Hit::ClearManual => {
                self.set.manual = None;
                self.set.save();
                self.here = None;
                self.start_gps(cx);
                self.relayout(cx);
            }
            Hit::MapStyle(i) => self.set_style(cx, i as usize),
            Hit::Unit(i) => {
                self.set.units = i as usize;
                self.set.save();
                self.relayout(cx);
            }
            Hit::North => {
                let c = lite_ui::mapview::Camera { bearing: 0.0, ..self.view.camera() };
                self.view.go(c, true);
                self.relayout(cx);
            }
            Hit::Locate => match self.puck {
                Some(p) => {
                    let z = self.view.camera().zoom.max(15.0);
                    self.fly(cx, p.lon, p.lat, z);
                }
                None => self.say_toast(cx, self.gps_text(), true),
            },
            Hit::ZoomIn | Hit::ZoomOut => {
                let mut c = self.view.camera();
                c.zoom = (c.zoom + if h == Hit::ZoomIn { 1.0 } else { -1.0 }).round();
                self.view.go(c, true);
                self.mark(cx, self.map_r);
            }
            Hit::Recenter => {
                self.set_follow(cx, true);
                self.relayout(cx);
            }
            Hit::Peek => {
                self.panes.show(Pane::Panel);
                self.relayout(cx);
            }
            Hit::DlgOk => {
                if let Some(p) = self.prompt.take() {
                    let name = p.value().trim().to_string();
                    if !name.is_empty() {
                        self.new_trip(cx, &name);
                    }
                } else if let Some((_, what)) = self.confirm.take() {
                    match what {
                        Ask2::EndTrip(trip) => self.change_trip(cx, &trip.id, false),
                        Ask2::DropCard(id) => {
                            let _ = lite_traveler_core::store::delete_card(&self.db, crate::USER, &id);
                            self.section(cx, 3);
                        }
                    }
                }
                self.mark_all(cx);
            }
            Hit::DlgCancel => {
                self.prompt = None;
                self.confirm = None;
                self.mark_all(cx);
            }
        }
    }

    fn star(&mut self, cx: &mut Cx<Self>, p: &Place) {
        let on = self.set.toggle_place(p);
        self.set.save();
        self.say_toast(cx, t(if on { "toast.saved" } else { "toast.unsaved" }), false);
        self.relayout(cx);
    }

    /// The header's Back and Escape: a page first, then the panel.
    fn back(&mut self, cx: &mut Cx<Self>) {
        if self.page != Page::None && self.nav.is_none() {
            self.page = Page::None;
            self.track = None;
            self.col.scroll.reset();
            self.redraw_map(cx);
        } else {
            self.panes.back();
        }
        self.relayout(cx);
    }

    fn menu_click(&mut self, cx: &mut Cx<Self>, id: u32) {
        let (lon, lat) = self.menu_at;
        match id {
            M_TO => self.reverse(For::To, lat, lon),
            M_FROM => self.reverse(For::From, lat, lon),
            M_WHAT => self.reverse(For::Show, lat, lon),
            M_HERE => self.reverse(For::Manual, lat, lon),
            M_CENTRE => self.press(cx, Hit::Locate, 0.0, 0.0),
            M_END => self.end_navigation(cx),
            M_AVOID.. => {
                let v = match id - M_AVOID {
                    0 => &mut self.set.avoid_tolls,
                    1 => &mut self.set.avoid_highways,
                    _ => &mut self.set.avoid_ferries,
                };
                *v = !*v;
                self.set.save();
                self.compute_routes(cx);
            }
            _ => self.set_style(cx, (id - M_STYLE).min(3) as usize),
        }
    }

    /// A click on the map itself.
    fn map_click(&mut self, cx: &mut Cx<Self>, x: f32, y: f32) {
        if self.nav.is_some() {
            return;
        }
        let near = |p: (f32, f32)| (p.0 - x).hypot(p.1 - y);
        if self.set.section == 0 {
            let hit = self.results.as_ref().and_then(|r| {
                r.items.iter().map(|p| (near(self.view.to_screen(p.lon, p.lat)), p)).filter(|(d, _)| *d < 14.0).min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, p)| p.clone())
            });
            if let Some(p) = hit {
                self.show_place(cx, p, false);
                return;
            }
        }
        if self.set.section == 1 {
            // Another route's line picks it.
            let (lon, lat) = self.view.to_geo(x, y);
            let other = self.plan.routes.iter().enumerate().find(|(i, r)| {
                *i != self.plan.selected
                    && r.bbox[0] - 0.02 < lon
                    && lon < r.bbox[2] + 0.02
                    && r.bbox[1] - 0.02 < lat
                    && lat < r.bbox[3] + 0.02
                    && r.geometry.windows(2).any(|w| {
                        let (a, b) = (self.view.to_screen(w[0][0], w[0][1]), self.view.to_screen(w[1][0], w[1][1]));
                        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
                        let t = (((x - a.0) * dx + (y - a.1) * dy) / (dx * dx + dy * dy).max(1e-6)).clamp(0.0, 1.0);
                        near((a.0 + t * dx, a.1 + t * dy)) < 8.0
                    })
            });
            if let Some((i, _)) = other {
                return self.press(cx, Hit::Route(i as u8), x, y);
            }
            if self.plan.to.is_none() {
                return self.reverse(For::To, lat, lon);
            }
        }
        if self.place.take().is_some() {
            self.relayout(cx);
        }
    }

    // ---------- pointer ----------

    pub fn on_pointer(&mut self, cx: &mut Cx<Self>, ev: Pointer) {
        let at = cx.pointer().map(|p| (p.1, p.2));
        let free = self.menu.is_none() && self.prompt.is_none() && self.confirm.is_none() && !self.strip.bar.menu_open() && self.hold == Hold::None && !at.is_some_and(|(x, y)| self.ac.contains(x, y));
        if self.tags.is_open() || free {
            let took = self.tags.pointer(&self.text, ev, at, (self.w, self.h));
            if self.tags_did(cx, took) {
                return;
            }
        }
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => self.moved(cx, x, y),
            Pointer::Leave => self.hover(cx, None),
            Pointer::Scroll { dy } => {
                let Some((_, x, y)) = cx.pointer() else { return };
                if self.menu.is_some() || self.prompt.is_some() || self.confirm.is_some() {
                    return;
                }
                if self.ac.contains(x, y) {
                    if self.ac.scroll(dy) {
                        self.mark(cx, self.ac.area());
                    }
                } else if self.shows(Pane::Panel) && inside(self.panel_r, x, y) {
                    if self.col.scroll.by(dy) {
                        if self.ac.is_open() {
                            self.ac.close();
                            self.mark(cx, self.panel_r);
                        }
                        self.mark_panel(cx);
                    }
                } else if inside(self.map_r, x, y) {
                    let on = self.nav.as_ref().is_some_and(|n| n.follow);
                    if on {
                        self.set_follow(cx, false);
                        self.relayout(cx);
                    }
                    if self.view.zoom_at(-(dy as f64) / 40.0, x, y) {
                        self.settle = Instant::now() + SETTLE;
                        self.mark(cx, self.map_r);
                    }
                }
            }
            Pointer::Press { button: BTN_LEFT, x, y } => self.pressed(cx, x, y),
            Pointer::Release { button: BTN_LEFT, x, y } => match std::mem::replace(&mut self.hold, Hold::None) {
                Hold::Map { moved: false, .. } => {
                    // A second click soon after zooms in there.
                    let twice = self.last_click.is_some_and(|(at, px, py)| at.elapsed() < Duration::from_millis(350) && (px - x).hypot(py - y) < 8.0);
                    if twice {
                        self.last_click = None;
                        self.view.zoom_at(1.0, x, y);
                        self.mark(cx, self.map_r);
                    } else {
                        self.last_click = Some((Instant::now(), x, y));
                        self.map_click(cx, x, y);
                    }
                }
                Hold::Edge => self.set.save(),
                _ => {}
            },
            Pointer::Release { button: BTN_RIGHT, x, y } if self.prompt.is_none() && self.confirm.is_none() => {
                if self.hit_at(x, y) == Some(Hit::Map) {
                    self.map_menu(cx, x, y);
                }
            }
            _ => {}
        }
    }

    fn map_menu(&mut self, cx: &mut Cx<Self>, x: f32, y: f32) {
        self.menu_at = self.view.to_geo(x, y);
        let item = |id, key, icon| Entry::Item(Item::new(id, t(key), icon));
        let mut v = Vec::new();
        if self.nav.is_none() {
            v.extend([
                item(M_TO, "menu.directionsTo", "ui/route"),
                item(M_FROM, "menu.directionsFrom", "ui/location-arrow"),
                item(M_WHAT, "menu.whatsHere", "ui/info"),
                item(M_HERE, "menu.setHere", "ui/pin"),
                Entry::Separator,
            ]);
        }
        v.push(item(M_CENTRE, "menu.centre", "ui/locate"));
        if self.nav.is_some() {
            v.push(item(M_END, "nav.end", "ui/close"));
        } else {
            v.push(Entry::Submenu(Item::new(0, t("action.mapStyle"), "ui/layers"), self.style_entries()));
        }
        self.menu = Some(ContextMenu::at(&self.text, v, x, y, (self.w, self.h)));
        self.mark_all(cx);
    }

    fn hover(&mut self, cx: &mut Cx<Self>, h: Option<Hit>) {
        for k in self.fx.hover(h) {
            if let Some(r) = self.rect_of(k) {
                self.mark(cx, Self::around(r));
            }
        }
        self.fx_running = true;
    }

    fn moved(&mut self, cx: &mut Cx<Self>, x: f32, y: f32) {
        match self.hold {
            Hold::Map { from, last, at, moved } => {
                let moved = moved || (x - from.0).hypot(y - from.1) > SLOP;
                if moved {
                    if self.nav.as_ref().is_some_and(|n| n.follow) {
                        self.set_follow(cx, false);
                        self.relayout(cx);
                    }
                    self.view.pan(x - last.0, y - last.1);
                    self.mark(cx, self.map_r);
                    self.hold = Hold::Map { from, last: (x, y), at, moved };
                }
                return;
            }
            Hold::Edge => {
                self.set.panel = x.clamp(280.0, 560.0);
                return self.relayout(cx);
            }
            Hold::None => {}
        }
        if let Some(m) = &mut self.menu {
            if m.pointer(&self.text, x, y) {
                let a = m.area();
                self.mark(cx, a);
            }
            return;
        }
        if self.ac.contains(x, y) {
            if self.ac.pointer(x, y) {
                self.mark(cx, self.ac.area());
            }
            return;
        }
        let h = if self.strip.bar.menu_open() { self.strip.bar.menu_rows().find(|(r, _)| inside(*r, x, y)).map(|(_, i)| Hit::MoreRow(i as u8)) } else { self.hit_at(x, y) };
        if self.fx.current() != h {
            self.hover(cx, h);
        }
    }

    fn pressed(&mut self, cx: &mut Cx<Self>, x: f32, y: f32) {
        if self.panes.running() {
            self.panes.settle();
        }
        if let Some(m) = &mut self.menu {
            match m.click(&self.text, x, y) {
                Click::Item(i) => {
                    self.menu = None;
                    self.menu_click(cx, i);
                }
                Click::Inside => return,
                Click::Outside => self.menu = None,
            }
            return self.mark_all(cx);
        }
        if self.strip.bar.menu_open() {
            let pages = self.pages();
            let fill = self.fill(&pages);
            let pick = self.strip.bar.menu_rows().find(|(r, _)| inside(*r, x, y)).and_then(|(_, i)| self.strip.menu_action(&fill, i));
            self.strip.bar.close_menu();
            self.mark_all(cx);
            if let Some(k) = pick {
                self.press(cx, k, x, y);
            }
            return;
        }
        if let Some(p) = &mut self.prompt {
            match p.press(&self.text, x, y) {
                DialogEvent::Submit => self.press(cx, Hit::DlgOk, x, y),
                DialogEvent::Cancel => self.prompt = None,
                _ => {}
            }
            return self.mark_all(cx);
        }
        if self.ac.is_open() {
            if self.ac.contains(x, y) {
                if let Some(i) = self.ac.press(x, y) {
                    self.pick(cx, i);
                }
                return;
            }
            self.ac.close();
            self.mark_all(cx);
        }
        let h = self.hit_at(x, y);
        if self.focus.is_some() && h != self.focus && h != Some(Hit::SearchClear) {
            // An emptied field is an answer too.
            let emptied = match self.focus {
                Some(Hit::From) => self.from.is_empty() && self.plan.from.is_some(),
                Some(Hit::To) => self.to.is_empty() && self.plan.to.is_some(),
                _ => false,
            };
            if emptied {
                self.submit(cx);
            }
            self.close_search();
            self.relayout(cx);
        }
        match h {
            Some(Hit::Map) => self.hold = Hold::Map { from: (x, y), last: (x, y), at: Instant::now(), moved: false },
            Some(Hit::Edge) => self.hold = Hold::Edge,
            Some(h) => {
                lite_ui::app::trace_input(format_args!("acted {h:?}"));
                self.press(cx, h, x, y)
            }
            None if y < BAR && self.confirm.is_none() => {
                if let Some(w) = self.win {
                    cx.begin_move(w);
                }
            }
            None => {}
        }
    }

    // ---------- keys ----------

    pub fn on_key(&mut self, cx: &mut Cx<Self>, key: Key) {
        if let Some(took) = self.tags.key(key) {
            self.tags_did(cx, took);
            return;
        }
        if let Some(p) = &mut self.prompt {
            match p.key(key) {
                DialogEvent::Submit => self.press(cx, Hit::DlgOk, 0.0, 0.0),
                DialogEvent::Cancel => self.prompt = None,
                _ => {}
            }
            return self.mark_all(cx);
        }
        if self.confirm.is_some() {
            return match key.code {
                code::ESC => self.press(cx, Hit::DlgCancel, 0.0, 0.0),
                code::ENTER => self.press(cx, Hit::DlgOk, 0.0, 0.0),
                _ => {}
            };
        }
        if let Some(k) = self.focus {
            match self.ac.key(&key) {
                AcKey::Pick(i) => return self.pick(cx, i),
                AcKey::Moved | AcKey::Closed => return self.mark_all(cx),
                AcKey::Ignored => {}
            }
            if key.code == code::ESC {
                self.close_search();
                return self.relayout(cx);
            }
            if key.ctrl && key.letter == Some('v') {
                if let Some(s) = self.clip.as_mut().and_then(|c| c.request()) {
                    self.paste(cx, &s);
                }
                return;
            }
            let field = match k {
                Hit::From => &mut self.from,
                Hit::To => &mut self.to,
                _ => &mut self.search,
            };
            match field.key(key) {
                FieldEvent::Changed => self.suggest(cx),
                FieldEvent::Submit => self.submit(cx),
                FieldEvent::Moved => {
                    if let Some(r) = self.ac_anchor() {
                        self.mark(cx, Self::around(r));
                    }
                }
                FieldEvent::Ignored if key.code == code::TAB && k == Hit::From => self.focus_on(cx, Hit::To),
                FieldEvent::Ignored if key.code == code::TAB && k == Hit::To => self.focus_on(cx, Hit::From),
                FieldEvent::Ignored => {}
            }
            return;
        }
        if key.ctrl && key.letter == Some('f') && self.nav.is_none() {
            return self.press(cx, if self.search_r.is_none() { Hit::SearchOpen } else { Hit::Search }, 0.0, 0.0);
        }
        let step = 80.0;
        let mut pan = |me: &mut Self, dx: f32, dy: f32| {
            me.set_follow(cx, false);
            me.view.pan(dx, dy);
            me.mark(cx, me.map_r);
        };
        match key.code {
            code::LEFT => pan(self, step, 0.0),
            code::RIGHT => pan(self, -step, 0.0),
            code::UP => pan(self, 0.0, step),
            code::DOWN => pan(self, 0.0, -step),
            code::ESC => {
                if self.menu.take().is_some() || self.strip.bar.close_menu().is_some() {
                    self.mark_all(cx);
                } else if self.nav.is_some() {
                    self.end_navigation(cx);
                } else if self.place.is_some() && self.shows(Pane::Panel) {
                    self.press(cx, Hit::ClosePlace, 0.0, 0.0);
                } else if self.page != Page::None || self.panes.top() == Pane::Panel {
                    self.back(cx);
                } else if self.results.take().is_some() {
                    self.category = None;
                    self.search.set("");
                    self.relayout(cx);
                }
            }
            _ => match key.ch {
                Some('+') | Some('=') => self.press(cx, Hit::ZoomIn, 0.0, 0.0),
                Some('-') => self.press(cx, Hit::ZoomOut, 0.0, 0.0),
                _ => {}
            },
        }
    }
}
