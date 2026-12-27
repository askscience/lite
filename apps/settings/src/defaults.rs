//! Default apps: which program opens each kind of file and link, from
//! `lite_core::open` (docs/default-apps.md). One row per kind some installed app
//! opens, each a list of those apps; "Automatic" gives the choice back to Lite.
//! A choice is written to `~/.config/mimeapps.list`, where other programs look too.

use lite_core::open::{self, Apps, DesktopApp as Opener, KINDS};
use lite_core::theme::app_icon;
use lite_ui::field::CONTROL_H;
use lite_ui::layout::{Pos, GROUP_GAP};
use lite_ui::menu::{Menu, Select, ICON_LEAD};
use lite_ui::{i18n, Canvas, Text};

use crate::cols::Cols;
use crate::{Hit, MenuKind, View};

const ICON: f32 = 18.0;

/// The page's groups: a heading, and the kinds under it (ids of [`KINDS`]).
const GROUPS: [(&str, &[(&str, &str)]); 4] = [
    ("lite.settings.apps.internet", &[("web", "lite.settings.apps.web"), ("mail", "lite.settings.apps.mail")]),
    ("lite.settings.apps.media", &[("photos", "lite.settings.apps.photos"), ("video", "lite.settings.apps.video"), ("music", "lite.settings.apps.music")]),
    (
        "lite.settings.apps.office",
        &[
            ("documents", "lite.settings.apps.documents"),
            ("spreadsheets", "lite.settings.apps.spreadsheets"),
            ("presentations", "lite.settings.apps.presentations"),
            ("pdf", "lite.settings.apps.pdf"),
            ("text", "lite.settings.apps.text"),
        ],
    ),
    ("lite.settings.apps.files", &[("folders", "lite.settings.apps.folders"), ("archives", "lite.settings.apps.archives")]),
];

#[derive(Default)]
struct Row {
    /// Nothing chosen: what opens it then.
    auto: Option<Opener>,
    chosen: Option<Opener>,
    openers: Vec<Opener>,
}

#[derive(Default)]
pub struct Page {
    apps: Apps,
    /// One for each of [`KINDS`].
    rows: Vec<Row>,
    pub toast: lite_ui::feedback::Toast,
}

impl Page {
    /// Reads the installed apps and the choices (again only what changed).
    pub fn show(&mut self) {
        self.rows = KINDS
            .iter()
            .map(|k| Row { auto: self.apps.automatic(k.mimes[0]), chosen: self.apps.chosen(k.mimes[0]), openers: self.apps.openers(&k.mimes[..1]) })
            .collect();
    }

    /// The rows of kind `k`'s menu: values (entry ids, "" for automatic), labels
    /// and the chosen one.
    pub fn choices(&self, k: usize) -> (Vec<String>, Vec<String>, Option<usize>) {
        let Some(r) = self.rows.get(k) else { return Default::default() };
        let mut ids = vec![String::new()];
        let mut names = vec![automatic(r)];
        for a in &r.openers {
            ids.push(a.id.clone());
            names.push(a.name.clone());
        }
        let on = r.chosen.as_ref().map_or(Some(0), |c| ids.iter().position(|i| *i == c.id));
        (ids, names, on)
    }

    pub fn choose(&mut self, k: usize, id: &str) {
        let Some(r) = self.rows.get(k) else { return };
        let app = r.openers.iter().find(|a| a.id == id);
        if let Err(e) = open::choose_kind(&KINDS[k], app) {
            self.toast.show(e.to_string(), true);
        }
        self.show();
    }
}

/// "Automatic (Videos)": what it stands for now.
fn automatic(r: &Row) -> String {
    match &r.auto {
        Some(a) => i18n::tf("lite.settings.apps.auto", &[("app", &a.name)]),
        None => i18n::t("lite.settings.apps.automatic").to_string(),
    }
}

impl View {
    pub fn paint_defaults(&mut self, cv: &mut Canvas, cols: &mut Cols) {
        let (x, w, mut y) = cols.at(1);
        for (heading, kinds) in GROUPS {
            // A kind nothing here opens has no row.
            let shown: Vec<(usize, &'static str)> =
                kinds.iter().filter_map(|(id, key)| KINDS.iter().position(|k| k.id == *id).map(|k| (k, *key))).filter(|(k, _)| self.defaults.rows.get(*k).is_some_and(|r| !r.openers.is_empty())).collect();
            if shown.is_empty() {
                continue;
            }
            y = self.heading(cv, x, y, w, heading);
            for (n, (k, key)) in shown.iter().enumerate() {
                y = self.default_row(cv, x, y, w, *k, key, Pos::of(n, shown.len()));
            }
            y += GROUP_GAP;
        }
        cols.next(1, y);
    }

    #[allow(clippy::too_many_arguments)]
    fn default_row(&mut self, cv: &mut Canvas, x: f32, y: f32, w: f32, k: usize, key: &'static str, pos: Pos) -> f32 {
        let r = &self.defaults.rows[k];
        let (label, id) = match &r.chosen {
            Some(a) => (a.name.clone(), a.id.clone()),
            None => (automatic(r), r.auto.as_ref().map(|a| a.id.clone()).unwrap_or_default()),
        };
        let cw = 260.0f32.min(w * 0.56);
        let hit = Hit::DefaultApp(k);
        let p = self.row(cv, x, y, w, key, i18n::t(key), "", (cw, CONTROL_H), pos, None);
        let open = self.menu.as_ref().is_some_and(|m| m.1 == MenuKind::DefaultApp(k));
        let c = p.control;
        Select::new(&label).open(open).lead(ICON_LEAD).paint(cv, &mut self.text, c, self.fx.get(hit));
        icon(cv, &mut self.text, &self.apps, &id, &label, c.0 + 22.0, c.1 + c.3 / 2.0);
        self.body_hits.push((c, hit));
        y + p.r.3
    }

    /// The open menu of kind `k`, with the apps' icons.
    pub fn paint_default_menu(&mut self, cv: &mut Canvas, m: &Menu, ids: &[String], k: usize) {
        let (fx, apps) = (&self.fx, &self.apps);
        let auto = self.defaults.rows.get(k).and_then(|r| r.auto.as_ref()).map(|a| a.id.as_str()).unwrap_or("");
        m.paint_choices(cv, &mut self.text, |i| fx.get(Hit::Item(i)), |cv, text, i, cx, cy| {
            let id = ids.get(i).map(String::as_str).filter(|i| !i.is_empty()).unwrap_or(auto);
            icon(cv, text, apps, id, &m.items[i], cx, cy);
        });
    }
}

/// The icon of the entry `id` (`lite-pdf.desktop`), centred at (cx, cy).
fn icon(cv: &mut Canvas, text: &mut Text, apps: &[lite_core::apps::App], id: &str, name: &str, cx: f32, cy: f32) {
    let app = apps.iter().find(|a| id.strip_suffix(".desktop") == Some(a.id.as_str()));
    let name = app.map_or(name, |a| a.name.as_str()).to_string();
    app_icon(cv, text, app, &name, cx - ICON / 2.0, cy - ICON / 2.0, ICON);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_has_one_row_with_a_title() {
        let en: serde_json::Value = serde_json::from_str(include_str!("../i18n/en.json")).unwrap();
        let listed: Vec<&str> = GROUPS.iter().flat_map(|g| g.1.iter().map(|k| k.0)).collect();
        assert_eq!(listed.len(), KINDS.len());
        assert!(KINDS.iter().all(|k| listed.contains(&k.id)));
        for (h, kinds) in GROUPS {
            assert!(en.get(h).is_some(), "{h}");
            assert!(kinds.iter().all(|(_, key)| en.get(*key).is_some()));
        }
        assert!(en.get("lite.settings.apps.auto").is_some() && en.get("lite.settings.apps.automatic").is_some());
    }
}
