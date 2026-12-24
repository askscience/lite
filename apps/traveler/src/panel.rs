//! What the side panel holds: each section and page described top to bottom
//! into the [`lite_ui::column::Column`].

use lite_traveler_core::osm::{DirectionsRoute, DirectionsStep};
use lite_ui::button::{Button, ButtonKind};
use lite_ui::column::{Column, Ink, FIELD_H};
use lite_ui::i18n;

use crate::state::{Place, Source};
use crate::{fmt, icons, t, GpsState, Hit, Page, Traveler};

/// Saved places Explore lists before the recent ones (the rest are in Saved).
const SAVED_SHOWN: usize = 5;

/// The icon for a maneuver.
pub fn maneuver_icon(s: &DirectionsStep) -> &'static str {
    let m = s.modifier.as_deref().unwrap_or("");
    let side = |l: &'static str, r: &'static str| if m.contains("left") { l } else if m.contains("right") { r } else { "ui/arrow-up" };
    match s.kind.as_str() {
        "depart" => "ui/location-arrow",
        "arrive" => "ui/flag",
        "roundabout" => "ui/roundabout",
        "ferry" => "ui/ferry",
        "uturn" => "ui/u-turn",
        "merge" => "ui/merge",
        "turn" => side("ui/turn-left", "ui/turn-right"),
        "slight" | "stay" => side("ui/turn-slight-left", "ui/turn-slight-right"),
        "sharp" => side("ui/turn-sharp-left", "ui/turn-sharp-right"),
        "ramp" => side("ui/ramp-left", "ui/ramp-right"),
        _ => "ui/arrow-up",
    }
}

/// What a step says: Valhalla's sentence, else the street, else the maneuver.
pub fn step_text(s: &DirectionsStep) -> String {
    if !s.instruction.is_empty() {
        return s.instruction.clone();
    }
    match &s.street {
        Some(n) if !n.is_empty() => n.clone(),
        _ => i18n::tn("plugin.traveler.maneuver", &s.kind).to_string(),
    }
}

fn join(parts: &[&str]) -> String {
    parts.iter().filter(|p| !p.is_empty()).copied().collect::<Vec<_>>().join(" \u{b7} ")
}

pub fn trip_status(s: &str) -> &'static str {
    match s {
        "active" => t("trip.status.active"),
        "completed" => t("trip.status.completed"),
        _ => t("trip.status.planned"),
    }
}

fn card_icon(kind: &str) -> &'static str {
    match kind {
        "travel_plan" => "artifacts/plan",
        "poi_list" => "artifacts/poi-list",
        "route_preview" => "artifacts/route",
        "monument_info" => "artifacts/monument",
        "tour_plan" => "artifacts/tour",
        _ => "artifacts/site",
    }
}

impl Traveler {
    pub fn gps_text(&self) -> &'static str {
        match self.gps {
            GpsState::Off => t("gps.off"),
            GpsState::Searching => t("gps.searching"),
            GpsState::Live => t("gps.live"),
            GpsState::Manual => t("gps.manual"),
            GpsState::Unavailable => t("gps.unavailable"),
        }
    }

    /// The panel's title, for a page.
    pub fn page_title(&self) -> &str {
        match &self.page {
            _ if self.nav.is_some() => "",
            Page::None => "",
            Page::Settings => t("settings.title"),
            Page::Trip(t) => &t.name,
            Page::Card(c) => &c.title,
        }
    }

    /// Describes the panel again.
    pub fn build_panel(&mut self) {
        let mut c = std::mem::take(&mut self.col);
        c.begin(self.panel_body());
        if let Some(n) = &self.nav {
            let route = n.session.route();
            let sub = join(&[&fmt::duration(route.duration_s), &fmt::distance(route.distance_m, self.set.miles())]);
            c.para(&self.text, &n.session.destination.name, Ink::Title);
            c.para(&self.text, &sub, Ink::Muted);
            c.heading(t("dir.steps"));
            let at = n.session.progress.as_ref().map_or(0, |p| p.step_index);
            for (i, s) in route.steps.iter().enumerate().skip(at.saturating_sub(1)) {
                self.step_row(&mut c, s, i == at);
            }
        } else {
            match self.page.clone() {
                Page::Settings => self.settings(&mut c),
                Page::Trip(trip) => self.trip_page(&mut c, &trip),
                Page::Card(a) => self.card_page(&mut c, &a),
                Page::None => match self.set.section {
                    0 => self.explore(&mut c),
                    1 => self.directions(&mut c),
                    2 => self.trip_list(&mut c),
                    _ => self.saved(&mut c),
                },
            }
        }
        c.end();
        self.col = c;
    }

    fn place_row(&self, c: &mut Column<Hit>, p: &Place, trail: Option<Hit>, key: Hit) {
        c.row_full("ui/pin", &p.name, &join(&[&p.address, &self.away(p)]), false, false, trail.map(|k| ("ui/trash", k)), Some(key));
    }

    fn explore(&mut self, c: &mut Column<Hit>) {
        if let Some(p) = &self.place {
            c.tool_at(c.width() + 8.0, 26.0, "ui/close", false, Hit::ClosePlace);
            // The name keeps clear of the button beside it.
            let name = self.text.fit(&p.name, 18.0, lite_ui::Weight::Medium, c.width() - 36.0);
            c.para(&self.text, &name, Ink::Title);
            c.para(&self.text, &p.address, Ink::Text);
            let at = fmt::coords(p.lat, p.lon);
            c.para(&self.text, &join(&[&self.away(p), if p.name == at { "" } else { &at }]), Ink::Muted);
            c.gap(4.0);
            c.buttons(
                &self.text,
                &[
                    (Button::new(t("action.directions"), ButtonKind::Primary).icon(icons::route), Hit::Directions),
                    (Button::new(t("action.start"), ButtonKind::Secondary).icon(icons::start), Hit::Go),
                ],
                &[("ui/star", self.set.is_saved(p), Hit::Star), ("ui/copy", false, Hit::Copy)],
            );
            c.row("ui/compass", t("explore.nearby"), "", false, Some(Hit::Nearby));
            return;
        }
        if let Some(r) = &self.results {
            if r.loading {
                c.spinner();
            } else if r.items.is_empty() {
                c.empty(&self.text, icons::search, if r.failed { t("search.failed") } else { t("search.none") }, if r.failed { "" } else { t("search.noneHint") });
            } else {
                // The tag in use says what these are.
                if self.tags.active().is_empty() {
                    c.heading(&r.title);
                }
                for (i, p) in r.items.iter().enumerate() {
                    self.place_row(c, p, None, Hit::Result(i as u16));
                }
            }
            return;
        }
        // Where you are; with no position, the way to the settings that give one.
        let (title, sub) = match self.puck {
            Some(_) => {
                c.heading(t("explore.here"));
                let source = if self.gps == GpsState::Manual { t("gps.source.manual") } else { t("gps.source.host") };
                let error = self.accuracy.map(|a| format!("\u{b1} {}", fmt::distance(a, self.set.miles()))).unwrap_or_default();
                (self.here_name().unwrap_or_else(|| t("gps.live").to_string()), join(&[source, &error]))
            }
            None => (self.gps_text().to_string(), t("settings.title").to_string()),
        };
        c.row("ui/locate", &title, &sub, false, Some(Hit::Here));
        let recent: Vec<_> = self.set.recent.iter().enumerate().filter(|(_, p)| !self.set.is_saved(p)).collect();
        if self.set.places.is_empty() && recent.is_empty() {
            return c.empty(&self.text, icons::compass, t("explore.emptyTitle"), "");
        }
        if !self.set.places.is_empty() {
            c.heading(t("section.saved"));
            for (i, p) in self.set.places.iter().enumerate().take(SAVED_SHOWN) {
                self.place_row(c, p, None, Hit::Saved(i as u16));
            }
        }
        if !recent.is_empty() {
            c.heading(t("explore.recent"));
            for (i, p) in recent {
                self.place_row(c, p, None, Hit::Recent(i as u16));
            }
        }
    }

    /// What the routes avoid with this way to travel, as shown.
    fn avoided(&self) -> Vec<&'static str> {
        let s = &self.set;
        let car = s.profile == 0;
        [(car && s.avoid_tolls, "dir.avoid.tolls"), (car && s.avoid_highways, "dir.avoid.highways"), (s.avoid_ferries, "dir.avoid.ferries")].into_iter().filter(|x| x.0).map(|x| t(x.1)).collect()
    }

    fn directions(&self, c: &mut Column<Hit>) {
        // What to avoid is behind the button beside the way to travel.
        let y = c.top();
        c.keep(40.0);
        c.segment(
            &self.text,
            &[(t("dir.car"), Some(icons::car as _), Hit::Profile(0)), (t("dir.bike"), Some(icons::bike as _), Hit::Profile(1)), (t("dir.foot"), Some(icons::walk as _), Hit::Profile(2))],
            self.set.profile,
        );
        c.keep(0.0);
        let avoid = self.avoided();
        c.tool_at(lite_ui::column::PAD + c.width() - 17.0, y + 16.0, "ui/filter", !avoid.is_empty(), Hit::Avoid);
        let a = c.field(FIELD_H, 40.0, Hit::From);
        let b = c.field(FIELD_H, 40.0, Hit::To);
        c.tool_at(a.0 + a.2 + 22.0, (a.1 + b.1 + b.3) / 2.0, "ui/swap-vertical", false, Hit::Swap);
        c.para(&self.text, &avoid.join(" \u{b7} "), Ink::Muted);
        if self.plan.loading {
            return c.spinner();
        }
        if let Some(e) = self.plan.error {
            return c.empty(&self.text, icons::warning, "", t(e));
        }
        if self.plan.to.is_none() {
            return c.empty(&self.text, icons::route, t("dir.emptyTitle"), t("dir.emptyBody"));
        }
        for (i, r) in self.plan.routes.iter().enumerate() {
            let via = if r.summary.is_empty() { String::new() } else { i18n::tf("plugin.traveler.dir.via", &[("road", &r.summary)]) };
            let badge = if i == 0 && self.plan.routes.len() > 1 { t("dir.fastest") } else { "" };
            c.card(&fmt::duration(r.duration_s), &fmt::distance(r.distance_m, self.set.miles()), badge, &via, i == self.plan.selected, Hit::Route(i as u8));
        }
        if let Some(r) = self.plan.routes.get(self.plan.selected) {
            c.gap(2.0);
            c.wide_button(Button::new(t("action.start"), ButtonKind::Primary).icon(icons::start), Hit::GoRoute);
            self.steps(c, r);
        }
    }

    fn steps(&self, c: &mut Column<Hit>, r: &DirectionsRoute) {
        c.heading(t("dir.steps"));
        for s in &r.steps {
            self.step_row(c, s, false);
        }
    }

    fn step_row(&self, c: &mut Column<Hit>, s: &DirectionsStep, current: bool) {
        let far = if s.distance_m > 0.0 { fmt::distance(s.distance_m, self.set.miles()) } else { String::new() };
        c.row_full(maneuver_icon(s), &step_text(s), &far, current, current, None, None);
    }

    fn trip_list(&self, c: &mut Column<Hit>) {
        c.wide_button(Button::new(t("trip.new"), ButtonKind::Secondary).icon(icons::plus), Hit::NewTrip);
        if self.trips.is_empty() {
            return c.empty(&self.text, icons::flag, t("trip.emptyTitle"), t("trip.emptyBody"));
        }
        for (i, trip) in self.trips.iter().enumerate() {
            let on = trip.status == "active";
            let day = fmt::stored_day(trip.start_time.as_deref().or(trip.created_at.as_deref()));
            c.row_full(if on { "ui/record" } else { "ui/flag" }, &trip.name, &join(&[trip_status(&trip.status), &day]), false, on, None, Some(Hit::Trip(i as u16)));
        }
    }

    fn trip_page(&self, c: &mut Column<Hit>, trip: &lite_traveler_core::store::Trip) {
        let day = fmt::stored_day(trip.start_time.as_deref().or(trip.created_at.as_deref()));
        c.para(&self.text, &join(&[trip_status(&trip.status), &day]), Ink::Muted);
        c.para(&self.text, trip.description.as_deref().unwrap_or(""), Ink::Text);
        c.gap(4.0);
        let s = &self.stats;
        let time = s["total_duration_hours"].as_f64().filter(|h| *h > 0.0).map_or("-".into(), |h| fmt::duration(h * 3600.0));
        c.stats(&[
            (fmt::distance(s["total_distance_km"].as_f64().unwrap_or(0.0) * 1000.0, self.set.miles()), t("trip.distance")),
            (time, t("trip.duration")),
            (s["point_count"].as_i64().unwrap_or(0).to_string(), t("trip.points")),
        ]);
        match trip.status.as_str() {
            "active" => c.buttons(&self.text, &[(Button::new(t("trip.end"), ButtonKind::Danger).icon(icons::stop), Hit::EndTrip)], &[]),
            "planned" => c.buttons(&self.text, &[(Button::new(t("trip.start"), ButtonKind::Primary).icon(icons::record), Hit::StartTrip)], &[]),
            _ => {}
        }
        if s["point_count"].as_i64().unwrap_or(0) < 2 {
            c.empty(&self.text, icons::pin, t("trip.noTrack"), "");
        }
    }

    fn saved(&self, c: &mut Column<Hit>) {
        if self.set.places.is_empty() && self.cards.is_empty() {
            return c.empty(&self.text, icons::star, t("saved.emptyTitle"), t("saved.emptyBody"));
        }
        if !self.set.places.is_empty() {
            c.heading(t("saved.places"));
            for (i, p) in self.set.places.iter().enumerate() {
                self.place_row(c, p, Some(Hit::Unsave(i as u16)), Hit::Saved(i as u16));
            }
        }
        if !self.cards.is_empty() {
            c.heading(t("saved.cards"));
            for (i, a) in self.cards.iter().enumerate() {
                let dest = a.destination.as_deref().filter(|d| *d != a.title).unwrap_or("");
                c.row(card_icon(&a.artifact_type), &a.title, dest, false, Some(Hit::Card(i as u16)));
            }
        }
    }

    /// A plan or a guide the assistant made (LiteAura's artifact card).
    fn card_page(&self, c: &mut Column<Hit>, a: &lite_traveler_core::cards::Artifact) {
        let route = a.route.as_ref().map(|r| join(&[&fmt::distance(r.distance_km * 1000.0, self.set.miles()), &fmt::duration(r.duration_min * 60.0)])).unwrap_or_default();
        c.para(&self.text, &join(&[a.subtitle.as_deref().unwrap_or(""), &route]), Ink::Muted);
        let mut tools = vec![("ui/trash", false, Hit::DropCard)];
        if a.coordinates.is_some() {
            c.buttons(&self.text, &[(Button::new(t("action.directions"), ButtonKind::Primary).icon(icons::route), Hit::Directions)], &tools);
        } else {
            c.buttons(&self.text, &[], &std::mem::take(&mut tools));
        }
        c.para(&self.text, a.narrative.as_deref().unwrap_or(""), Ink::Text);
        for d in &a.days {
            c.heading(&if d.title.is_empty() { d.day.to_string() } else { format!("{}. {}", d.day, d.title) });
            for i in &d.items {
                c.para(&self.text, &format!("\u{2022} {i}"), Ink::Text);
            }
        }
        for s in &a.sections {
            c.heading(&s.label);
            c.para(&self.text, &s.value, Ink::Text);
        }
    }

    fn settings(&self, c: &mut Column<Hit>) {
        let src = match self.set.source {
            Source::Auto => 0,
            Source::Host => 1,
            Source::Manual => 2,
        };
        c.heading(t("settings.source"));
        // Rows: these names are too long to stand beside each other.
        for (i, (icon, name)) in [("ui/locate", "gps.source.auto"), ("ui/monitor", "gps.source.host"), ("ui/pin", "gps.source.manual")].into_iter().enumerate() {
            c.row(icon, t(name), "", i == src, Some(Hit::Origin(i as u8)));
        }
        c.gap(6.0);
        c.para(&self.text, self.gps_text(), Ink::Text);
        match &self.set.manual {
            Some(p) => c.para(&self.text, &i18n::tf("plugin.traveler.settings.manualAt", &[("place", &p.name)]), Ink::Muted),
            None => c.para(&self.text, t("settings.manualHint"), Ink::Muted),
        }
        let forget = [("ui/trash", false, Hit::ClearManual)];
        c.buttons(
            &self.text,
            &[(Button::new(t("settings.useCenter"), ButtonKind::Secondary).icon(icons::pin), Hit::UseCenter)],
            if self.set.manual.is_some() { &forget } else { &[] },
        );
        c.heading(t("action.mapStyle"));
        c.segment(
            &self.text,
            &[(t("style.autoShort"), None, Hit::MapStyle(0)), (t("style.light"), None, Hit::MapStyle(1)), (t("style.dark"), None, Hit::MapStyle(2)), (t("style.color"), None, Hit::MapStyle(3))],
            self.set.style,
        );
        c.heading(t("settings.units"));
        c.segment(&self.text, &[(t("style.autoShort"), None, Hit::Unit(0)), (t("settings.km"), None, Hit::Unit(1)), (t("settings.mi"), None, Hit::Unit(2))], self.set.units);
        if lite_voice::client::installed() {
            c.heading(t("settings.navigation"));
            c.toggle(&self.text, t("nav.voice"), t("settings.voiceHint"), self.set.voice, Hit::VoiceRow);
        }
    }
}
