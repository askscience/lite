//! lite-settings: Lite's Settings window.
//!
//! The categories with their icons at the side ([`nav`]), the page of the chosen
//! one beside them: its title, then cards of rows, each a title, a description and
//! a control (`lite_ui::layout`). The search in the window's top finds any setting
//! and jumps to it. In a narrow window (`chrome::NARROW`) the list and the page are
//! a pane stack: the list, then the page with Back.
//!
//! Every change is saved at once: the shell settings to
//! `~/.config/lite/settings.conf`, announced to the dock and the background
//! (`reload`); the look's keys (`icons.*`, `orb.*`, `style.blur`,
//! `style.window_opacity`, the theme) to the user's theme, which every running
//! app follows; the language to `~/.config/lite/language`.
//!
//! The pages ([`pages`]) draw the shell's own settings; Network holds the
//! Tailscale assistant ([`tailscale`]), Assistant is LiteAura's Settings ›
//! Assistant on `lite_ai` ([`assistant`]), Voice is LiteAura's Settings ›
//! Voice for `lite_voice` ([`voice`]). Wi-Fi, Bluetooth and the sound devices
//! stay in the top bar's menus (lite-quick); their rows here open them.
//!
//! `lite-settings [open|close|toggle] [CATEGORY]` controls the window;
//! `lite-settings tailscale [PORT[:HTTPS_PORT][/PATH]]`, `assistant`,
//! `music` (who writes AI songs), `voice` open those pages. `lite-settings --tailscale-daemon` and
//! `--ollama-daemon` are supervisors, not windows. With no argument (the
//! session starts it so) it waits for a message with no window.

mod assistant;
mod defaults;
mod display;
mod download;
mod input;
mod lock;
mod nav;
mod pages;
mod sync;
mod tailscale;
mod tools;
mod voice;

use std::time::{Duration, Instant};

use lite_core::apps::{self, App as DesktopApp};
use lite_core::settings::WindowMenu;
use lite_core::theme::{c, dim, fg};
use lite_core::{bus, Settings};
use lite_ui::anim::{self, Anim, Ease, Fades};
use lite_ui::app::{self, App, Cx, Id, Pointer, WindowSpec, BTN_LEFT};
use lite_ui::canvas::{clipped, fill_rect};
use lite_ui::chrome::{self, MenuEntry, Spot, Title};
use lite_ui::data;
use lite_ui::dialog::{DialogEvent, Prompt};
use lite_ui::dots::now_ms;
use lite_ui::feedback::Empty;
use lite_ui::field::{self, FieldEvent, TextField};
use lite_ui::filechooser::{Event as ChooserEvent, FileChooser, Filter, Options};
use lite_ui::menu::Menu;
use lite_ui::orb::Orb;
use lite_ui::panes::{self, Frame, PaneStack};
use lite_ui::parts::{self, PageTitle};
use lite_ui::scroll::Scroll;
use lite_ui::sidecolumn::SideColumn;
use lite_ui::tiny_skia::Pixmap;
use lite_ui::top::{self, Fill, Mini, Top};
use lite_ui::{i18n, icon, icons, inside, keys, theme, Canvas, Key, Text, Weight, R};
use serde_json::Value;

use assistant::AiHit;
use display::ScreenHit;
use lock::Number;
use nav::{Cat, Found, CATS, INDEX};
use sync::SyncHit;
use tools::ToolHit;
use tailscale::{Effect as TsEffect, TsHit};
use voice::VHit;

const APP: &str = bus::SETTINGS;
/// The categories' width beside a page.
const SIDE_W: f32 = 220.0;
/// The widest a page's cards grow.
const COLUMN: f32 = 572.0;
/// A page's title: from the top of its scrolled part, its size, the space under it.
const TITLE_TOP: f32 = 16.0;
const TITLE: f32 = 30.0;
const TITLE_GAP: f32 = 17.6;
const PAGE_FOOT: f32 = 30.0;
/// How long a found setting stays marked.
const FOUND_FOR: Duration = Duration::from_millis(1800);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Switch {
    Dock,
    Intellihide,
    /// Accent-tinted icons (the theme key `icons.tint`).
    Tint,
    /// Things glide instead of moving at once (against the theme key `style.reduced_motion`).
    Animations,
    /// The frost of bars and menus, where the graphics card does it (`style.blur`).
    Blur,
    Mute,
    LockOnSuspend,
    Clipboard,
    ClipboardKeep,
    LockMusic,
    LockNotifications,
    // The touchpad and the mouse.
    Tap,
    PadNatural,
    Typing,
    MouseNatural,
    LeftHanded,
    // Sync, and what it takes.
    Sync,
    SyncSettings,
    SyncThemes,
    SyncAi,
    SyncKeys,
    SyncBookmarks,
    SyncHistory,
    SyncPasswords,
    /// The wallpaper that can move does.
    WallpaperMoves,
}

pub const SWITCHES: [Switch; 25] = [
    Switch::Tap, Switch::PadNatural, Switch::Typing, Switch::MouseNatural, Switch::LeftHanded,
    Switch::Dock, Switch::Intellihide, Switch::Tint, Switch::Animations, Switch::Blur, Switch::Mute, Switch::LockOnSuspend, Switch::LockMusic, Switch::LockNotifications, Switch::Clipboard, Switch::ClipboardKeep,
    Switch::Sync, Switch::SyncSettings, Switch::SyncThemes, Switch::SyncAi, Switch::SyncKeys, Switch::SyncBookmarks, Switch::SyncHistory, Switch::SyncPasswords, Switch::WallpaperMoves,
];

/// A slider of the pages.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Slider {
    OrbRadius,
    Opacity,
    Volume,
    Brightness,
    /// The space between tiled windows.
    Gap,
    /// `style.text_scale`.
    TextSize,
    PadSpeed,
    MouseSpeed,
    /// How long before a held key repeats, and how fast.
    Delay,
    Rate,
}

/// What a select's open menu chooses.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MenuKind {
    Theme,
    Language,
    WindowMenu,
    /// A screen's scale, resolution or rate.
    Screen(ScreenHit),
    /// When the session locks, when the screens go off.
    Number(Number),
    /// The keyboard's layout, or the second one.
    KeyLayout(bool),
    /// The app of a kind of file (`lite_core::open::KINDS`).
    DefaultApp(usize),
}

/// What a point of the window does when clicked.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Hit {
    Nav(Cat),
    Result(usize),
    Search,
    SearchClear,
    /// Back from the page to the list (narrow window).
    Back,
    Ts(TsHit),
    Ai(AiHit),
    Vc(VHit),
    Sync(SyncHit),
    Screen(ScreenHit),
    Number(Number),
    KeyLayout(bool),
    DefaultApp(usize),
    /// A picture of the user's as the wallpaper.
    Picture,
    /// Where the weather is asked for.
    Place,
    /// A dialog's cancel and OK buttons.
    DialogCancel,
    DialogOk,
    /// A row of an open select's menu.
    Item(usize),
    ThemeSelect,
    ThemeEditor,
    ContentColor(usize),
    Slider(Slider),
    Toggle(Switch),
    Size(usize),
    Wallpaper(usize),
    /// An icon set (`icon::SETS`).
    IconSet(usize),
    Pin(usize),
    /// The AI button's plate (`orb::STYLES`), effect, what it reacts to.
    OrbStyle(usize),
    OrbEffect(usize),
    OrbReact(usize),
    WidgetsEdit,
    WidgetsAdd,
    SoundDevices,
    Wifi,
    Bluetooth,
    LanguageSelect,
    /// Windows or tiling.
    Layout(usize),
    WindowMenuSelect,
    UpdatesCheck,
    Store,
    /// The Assistant page's link to the Voice page.
    OpenVoice,
    /// ... and to the MCP servers.
    OpenTools,
    Tools(ToolHit),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Pane {
    List,
    Page,
}

/// The languages Lite's catalogs come in, with their own names.
pub const LANGUAGES: [(&str, &str); 26] = [
    ("bg", "Български"),
    ("cs", "Čeština"),
    ("da", "Dansk"),
    ("de", "Deutsch"),
    ("el", "Ελληνικά"),
    ("en", "English"),
    ("es", "Español"),
    ("et", "Eesti"),
    ("fi", "Suomi"),
    ("fr", "Français"),
    ("ga", "Gaeilge"),
    ("hr", "Hrvatski"),
    ("hu", "Magyar"),
    ("it", "Italiano"),
    ("lt", "Lietuvių"),
    ("lv", "Latviešu"),
    ("mt", "Malti"),
    ("nl", "Nederlands"),
    ("pl", "Polski"),
    ("pt", "Português"),
    ("ro", "Română"),
    ("ru", "Русский"),
    ("sk", "Slovenčina"),
    ("sl", "Slovenščina"),
    ("sv", "Svenska"),
    ("uk", "Українська"),
];

/// The machine's readings a page shows, taken when it comes on screen.
#[derive(Default)]
pub struct Readings {
    pub backlight: Option<lite_core::system::Backlight>,
    pub brightness: f32,
    pub volume: Option<(f32, bool)>,
    /// The Wi-Fi network in use.
    pub wifi: Option<String>,
    /// About: label and value rows, read once.
    pub about: Vec<(&'static str, String)>,
    pub themes: Vec<theme::ThemeInfo>,
    /// The weather's place, as the user wrote it.
    pub place: String,
}

pub struct View {
    pub text: Text,
    pub cat: Cat,
    nav: PaneStack<Pane>,
    pub search: TextField,
    results: Vec<Found>,
    /// The fixed parts' hits (headers, search, overlays).
    hits: Vec<(R, Hit)>,
    top: Top<Hit>,
    /// The categories beside a page.
    side: SideColumn,
    /// The categories or the search's results, filling a narrow window or the page: their
    /// hits, their area and how far they are scrolled.
    list_hits: Vec<(R, Hit)>,
    list_area: R,
    list_scroll: Scroll,
    /// What the search says when it finds nothing.
    nothing: Empty,
    title: PageTitle,
    /// The next row is under its card's title.
    pub titled: bool,
    /// The page's hits (kept when a repaint does not reach the page).
    pub body_hits: Vec<(R, Hit)>,
    pub body: R,
    pub scroll: Scroll,
    /// Where each setting's title was drawn: key, content y, height.
    pub marks: Vec<(&'static str, f32, f32)>,
    /// A setting to bring into view after the next paint.
    reveal: Option<&'static str>,
    /// The setting found last and when, marked for a moment.
    pub found: Option<(&'static str, Instant)>,
    /// Paint again once more (after a reveal scrolled).
    again: bool,
    pub lines: Vec<(usize, usize)>,
    pub fx: Fades<Hit>,
    /// Switch positions, sliding between off (0) and on (1).
    pub switches: [Anim; SWITCHES.len()],
    pub settings: Settings,
    pub apps: Vec<DesktopApp>,
    /// Wallpaper thumbnails, painted once.
    pub thumbs: Vec<Pixmap>,
    /// Each icon set's preview glyphs, and the theme generation they were drawn for.
    pub previews: Vec<Vec<Option<Pixmap>>>,
    pub previews_gen: u64,
    /// The AI button's preview: LiteAura's demo exchange, looped while it shows.
    pub orb: Orb,
    pub orb_at: Option<R>,
    /// The sliders' tracks (x0, x1) and the one being dragged with its value.
    pub tracks: [(f32, f32); 10],
    pub drag: Option<(Slider, f32)>,
    /// An open select: its menu, what it chooses, the values of its rows.
    pub menu: Option<(Menu, MenuKind, Vec<String>)>,
    pub select_rects: [Option<R>; 3],
    pub rd: Readings,
    /// The window's size (dialogs center on it).
    pub win: (f32, f32),
    pub compact: bool,
    pub ts: tailscale::Page,
    pub ai: assistant::Page,
    pub ai_summary: String,
    pub vc: voice::Page,
    pub vc_summary: String,
    pub disp: display::Page,
    pub input: input::Page,
    pub sync: sync::Page,
    pub defaults: defaults::Page,
    pub tools: tools::Page,
    /// Choosing a picture for the wallpaper.
    pub chooser: Option<FileChooser>,
    /// The chosen picture's thumbnail, and which picture it is of.
    pub picture: Option<(usize, Pixmap)>,
    /// The picture kept from before, and whether the wallpaper in use can move.
    pub kept: Option<usize>,
    pub film: bool,
    /// Asking for the weather's place.
    pub place: Option<Prompt>,
}

/// Writes one key into the user's theme; every running app follows.
pub fn set_theme_key(key: &str, v: Value) {
    let t = theme::current();
    let mut values = t.user_values().clone();
    values.insert(key.to_string(), v);
    if let Err(e) = theme::write_user(&t.base, &values) {
        eprintln!("lite-settings: {}: {e}", theme::user_file().display());
    }
}

/// Makes theme `id` the base of the user's theme, keeping the user's own keys
/// (icons, the AI button, glass), as lite-theme's list does.
fn set_theme_base(id: &str) {
    let t = theme::current();
    if let Err(e) = theme::write_user(id, t.user_values()) {
        eprintln!("lite-settings: {}: {e}", theme::user_file().display());
    }
}

impl View {
    /// The search is open: a field in the top.
    fn searching(&self) -> bool {
        self.search.focused || !self.search.is_empty()
    }

    /// The list of a narrow window is what shows.
    fn at_list(&self) -> bool {
        self.compact && self.nav.top() == Pane::List
    }

    /// The page shows, not the search's results nor a narrow window's list.
    fn page_on(&self) -> bool {
        self.search.is_empty() && !self.at_list()
    }

    /// The page's name: a tool server's own on its page.
    fn page_title(&self) -> String {
        self.tools.title().filter(|_| self.cat == Cat::Tools).unwrap_or(self.cat.title()).to_string()
    }

    /// What the window puts in its top.
    fn fill(&self) -> Fill<'static, Hit> {
        // The tools lie under the Assistant's page: there is a way back in any window.
        let back = !self.at_list() && (self.compact || self.cat == Cat::Tools);
        Fill {
            back: back.then(|| (Hit::Back, i18n::t("common.back"))),
            search: Some((Hit::Search, i18n::t("common.search"))),
            searching: self.searching(),
            ..Fill::default()
        }
    }

    fn paint(&mut self, cv: &mut Canvas) {
        self.hits.clear();
        let (w, h) = (cv.width() as f32, cv.height() as f32);
        self.win = (w, h);
        self.compact = self.nav.is_stacked();
        let bg = c("palette.panel");
        lite_ui::glass::fill_window(cv, bg);
        let side = if self.compact { 0.0 } else { SIDE_W };
        if !self.compact {
            self.paint_side(cv, h);
        }
        let area = (side, 0.0, w - side, h);
        if !self.search.is_empty() {
            self.paint_results(cv, area);
        } else if !self.compact {
            self.paint_page(cv, area);
        } else {
            match self.nav.frame(w) {
                Frame::Still(p) => self.paint_pane(cv, p, area),
                Frame::Slide { under, over, dx } => {
                    self.paint_pane(cv, under, area);
                    panes::edge(cv, area, dx);
                    cv.shifted(dx, 0.0, |cv| {
                        fill_rect(cv, 0.0, 0.0, w, h, bg);
                        self.paint_pane(cv, over, area);
                    });
                }
            }
        }
        self.paint_top(cv, w);
        self.paint_overlays(cv, w, h);
        if let Some(fc) = self.chooser.as_mut() {
            fc.paint(cv, &mut self.text);
        }
    }

    fn paint_pane(&mut self, cv: &mut Canvas, p: Pane, area: R) {
        match p {
            Pane::List => self.paint_list(cv, area),
            Pane::Page => self.paint_page(cv, area),
        }
    }

    fn paint_top(&mut self, cv: &mut Canvas, w: f32) {
        let fill = self.fill();
        self.top.layout(&self.text, w, &fill);
        self.hits.extend(self.top.hits().filter_map(|(r, h)| Some((r, h?))));
        let barred = self.page_on() && top::scrolled(self.scroll.offset());
        let title = if barred { self.page_title() } else { String::new() };
        let fx = &self.fx;
        self.top.paint(cv, &mut self.text, &fill, Some(Mini { picture: None, title: &title }), barred, |h| fx.get(h), 0.0);
        if let Some(r) = self.top.field {
            let parts = field::search_bar(cv, &mut self.text, r, &self.search, i18n::t("common.search"), fx.get(Hit::Search), fx.get(Hit::SearchClear));
            self.hits.extend(parts.clear.map(|c| (c, Hit::SearchClear)));
            self.hits.push((r, Hit::Search));
        }
    }

    /// The categories at the side of a page.
    fn paint_side(&mut self, cv: &mut Canvas, h: f32) {
        parts::side_ground(cv, (0.0, 0.0, SIDE_W, h));
        let step = parts::ROW_ONE;
        let at = CATS.iter().position(|k| *k == self.cat.shown_as()).unwrap_or(0) as f32 * step;
        let all = CATS.len() as f32 * step + parts::SIDE_PAD;
        self.side.place((0.0, parts::SIDE_TOP, SIDE_W, h - parts::SIDE_TOP), all, Some((at, at + step)));
        let rows: [(R, Cat); CATS.len()] = std::array::from_fn(|i| (self.side.row(i as f32 * step, step, parts::SIDE_PAD), CATS[i]));
        self.hits.extend(rows.iter().filter_map(|(r, cat)| Some((self.side.seen(*r)?, Hit::Nav(*cat)))));
        let (text, fx, chosen) = (&mut self.text, &self.fx, self.cat.shown_as());
        self.side.paint(cv, |cv| {
            for (r, cat) in rows {
                let label = text.fit(cat.title(), data::NAV_TEXT, Weight::Medium, r.2 - data::NAV_LABEL_X - 8.0);
                let ink = data::nav_row(cv, text, r, &label, "", lite_ui::feedback::Tone::Neutral, cat == chosen, fx.get(Hit::Nav(cat)));
                icon::draw(cv, cat.icon(), r.0 + data::NAV_ICON_X, r.1 + r.3 / 2.0, data::NAV_ICON, ink);
            }
        });
    }

    /// The categories filling a narrow window, each with what it holds or is set to.
    fn paint_list(&mut self, cv: &mut Canvas, r: R) {
        self.paint_rows(cv, r, i18n::t("lite.settings.settings"), CATS.len(), |v, i| {
            let cat = CATS[i];
            let small = match cat {
                Cat::Assistant if !v.ai_summary.is_empty() => v.ai_summary.clone(),
                Cat::Voice if !v.vc_summary.is_empty() => v.vc_summary.clone(),
                _ => cat.desc().to_string(),
            };
            (Hit::Nav(cat), cat, cat.title(), small)
        });
    }

    /// What the search found, in the place of the page.
    fn paint_results(&mut self, cv: &mut Canvas, r: R) {
        if self.results.is_empty() {
            self.list_hits.clear();
            self.list_area = r;
            return self.nothing.paint_in(cv, &mut self.text, r, "ui/search", i18n::t("chat.toolCard.noResults"), "");
        }
        self.paint_rows(cv, r, i18n::t("plugins.searchResults"), self.results.len(), |v, i| {
            let (cat, title, small) = match v.results[i] {
                Found::Cat(cat) => (cat, cat.title(), cat.desc()),
                Found::Setting(k) => (INDEX[k].cat, i18n::t(INDEX[k].key), INDEX[k].cat.title()),
            };
            (Hit::Result(i), cat, title, small.to_string())
        });
    }

    /// A page of `n` rows that lead somewhere, under a title: a category's icon, a name and
    /// a line under it.
    fn paint_rows(&mut self, cv: &mut Canvas, r: R, title: &str, n: usize, row: impl Fn(&View, usize) -> (Hit, Cat, &'static str, String)) {
        let pad = parts::page_pad(self.win.0);
        let area = (r.0, r.1 + top::H, r.2, r.3 - top::H);
        self.list_area = area;
        let (x, w) = (r.0 + pad - parts::ROW_PAD, (r.2 - 2.0 * pad).min(COLUMN) + 2.0 * parts::ROW_PAD);
        self.title.layout(&self.text, (r.0 + pad, TITLE_TOP, w - 2.0 * parts::ROW_PAD), TITLE, title, "", 0);
        let head = (TITLE_TOP + self.title.h + TITLE_GAP - 8.0).round();
        self.list_scroll.layout(head + n as f32 * parts::ROW_TWO + PAGE_FOOT, area.3);
        let top = area.1 - self.list_scroll.offset();
        clipped(cv, area, |cv| {
            self.list_hits.clear();
            self.title.paint(cv, &mut self.text, top);
            for i in 0..n {
                let rr = (x, top + head + i as f32 * parts::ROW_TWO, w, parts::ROW_TWO);
                let (hit, cat, name, small) = row(self, i);
                self.list_hits.push((rr, hit));
                if !cv.visible(rr.0, rr.1, rr.2, rr.3) {
                    continue;
                }
                data::row_hover(cv, rr, self.fx.get(hit));
                icon::draw(cv, cat.icon(), rr.0 + data::NAV_ICON_X, rr.1 + rr.3 / 2.0, data::NAV_ICON, fg());
                parts::row_text(cv, &mut self.text, rr, rr.0 + data::NAV_LABEL_X, rr.2 - data::NAV_LABEL_X - 34.0, name, &small, false);
                icons::chevron_right(cv, rr.0 + rr.2 - 20.0, rr.1 + rr.3 / 2.0, 16.0, dim());
            }
        });
        self.list_scroll.paint_bar(cv, area);
    }

    /// The page of the chosen category: its title, then its cards.
    fn paint_page(&mut self, cv: &mut Canvas, r: R) {
        let pad = parts::page_pad(self.win.0);
        let cw = (r.2 - 2.0 * pad).clamp(120.0, COLUMN);
        let cx = r.0 + pad;
        let body = (r.0, top::H, r.2, r.3 - top::H);
        self.body = body;
        self.title.layout(&self.text, (cx, TITLE_TOP, cw), TITLE, &self.page_title(), "", 0);
        let start = body.1 - self.scroll.offset();
        let first = (start + TITLE_TOP + self.title.h + TITLE_GAP).round();
        let mut height = None;
        clipped(cv, body, |cv| {
            self.body_hits.clear();
            self.marks.clear();
            self.titled = false;
            self.title.paint(cv, &mut self.text, start);
            let end = self.paint_cat(cv, cx, cw, first);
            height = Some(end - start);
        });
        if let Some(hgt) = height {
            let was = self.scroll.offset();
            self.scroll.layout(hgt + PAGE_FOOT, body.3);
            if self.scroll.offset() != was {
                // The window grew or the page shrank: painted too far down.
                self.again = true;
            }
            if let Some(key) = self.reveal.take() {
                match self.marks.iter().find(|m| m.0 == key) {
                    Some(&(_, y, h)) => {
                        self.scroll.jump(y - (body.3 - h) / 3.0);
                        self.found = Some((key, Instant::now()));
                    }
                    // Its settings are still being read.
                    None if (self.cat == Cat::Assistant && self.ai.snap.is_none()) || (self.cat == Cat::Tools && self.tools.loading()) => {
                        self.reveal = Some(key);
                        return self.scroll.paint_bar(cv, (body.0, body.1, body.2 - 4.0, body.3));
                    }
                    None => self.scroll.jump(0.0),
                }
                self.again = true;
            }
        }
        self.scroll.paint_bar(cv, (body.0, body.1, body.2 - 4.0, body.3));
    }

    /// The column of the category, from `y`; returns where it ends.
    fn paint_cat(&mut self, cv: &mut Canvas, x: f32, w: f32, top: f32) -> f32 {
        match self.cat {
            Cat::Appearance => self.paint_appearance(cv, x, w, top),
            Cat::Desktop => self.paint_desktop(cv, x, w, top),
            Cat::Input => self.paint_input(cv, x, w, top),
            Cat::Keyboard => self.paint_keyboard(cv, x, w, top),
            Cat::Display => self.paint_display(cv, x, w, top),
            Cat::Sound => self.paint_sound(cv, x, w, top),
            Cat::Network => self.paint_network(cv, x, w, top),
            Cat::Sync => self.paint_sync(cv, x, w, top),
            Cat::Apps => self.paint_defaults(cv, x, w, top),
            Cat::Tools => self.paint_tools(cv, x, w, top),
            Cat::Language => self.paint_language(cv, x, w, top),
            Cat::Updates => self.paint_updates(cv, x, w, top),
            Cat::About => self.paint_about(cv, x, w, top),
            Cat::Assistant => {
                let fx = &self.fx;
                let mut hits = Vec::new();
                let mut marks = Vec::new();
                let end = self.ai.paint(cv, &mut self.text, x, w, top, self.compact, &|h| fx.get(Hit::Ai(h)), &mut hits, &mut marks);
                self.again |= self.ai.tiles.end();
                self.body_hits.extend(hits.into_iter().map(|(r, h)| (r, Hit::Ai(h))));
                let base = self.body.1 - self.scroll.offset();
                self.marks.extend(marks.into_iter().map(|(k, y, h)| (k, y - base, h)));
                self.paint_assistant_links(cv, x, w, end)
            }
            Cat::Voice => {
                let fx = &self.fx;
                let mut hits = Vec::new();
                let end = self.vc.paint(cv, &mut self.text, x, w, top, &|h| fx.get(Hit::Vc(h)), &mut hits);
                self.again |= self.vc.tiles.end();
                self.body_hits.extend(hits.into_iter().map(|(r, h)| (r, Hit::Vc(h))));
                end
            }
        }
    }

    /// Toasts, open menus and dialogs, over everything.
    fn paint_overlays(&mut self, cv: &mut Canvas, w: f32, h: f32) {
        let panel = self.body;
        let toast_of = |t: &mut lite_ui::feedback::Toast, text: &mut Text, cv: &mut Canvas| {
            if t.shown() {
                let r = t.place(text, panel.2, panel.3);
                t.rect = Some((r.0 + panel.0, r.1 + panel.1, r.2, r.3));
                t.paint(cv, text);
            }
        };
        match self.cat {
            Cat::Network => toast_of(&mut self.ts.toast, &mut self.text, cv),
            Cat::Assistant => toast_of(&mut self.ai.toast, &mut self.text, cv),
            Cat::Voice => toast_of(&mut self.vc.toast, &mut self.text, cv),
            Cat::Display => toast_of(&mut self.disp.toast, &mut self.text, cv),
            Cat::Sync => toast_of(&mut self.sync.toast, &mut self.text, cv),
            Cat::Apps => toast_of(&mut self.defaults.toast, &mut self.text, cv),
            Cat::Tools => toast_of(&mut self.tools.toast, &mut self.text, cv),
            _ => {}
        }
        if let Some((m, kind, ids)) = self.menu.take() {
            match kind {
                MenuKind::DefaultApp(k) => self.paint_default_menu(cv, &m, &ids, k),
                _ => m.paint(cv, &mut self.text, |i| self.fx.get(Hit::Item(i))),
            }
            self.menu = Some((m, kind, ids));
        }
        let fx = &self.fx;
        if let Some((m, _, _)) = &self.menu {
            let rows: Vec<(R, Hit)> = (0..m.items.len()).filter_map(|i| m.row_rect(i).map(|r| (r, Hit::Item(i)))).collect();
            self.hits.splice(0..0, rows);
        }
        if self.cat == Cat::Assistant {
            self.ai.paint_menu(cv, &mut self.text, &|h| fx.get(Hit::Ai(h)));
            if let Some(rows) = self.ai.menu_rows() {
                self.hits.splice(0..0, rows.into_iter().map(|(r, i)| (r, Hit::Ai(AiHit::Item(i)))));
            }
        }
        if self.cat == Cat::Voice {
            self.vc.paint_menu(cv, &mut self.text, &|h| fx.get(Hit::Vc(h)));
            if let Some(rows) = self.vc.menu_rows() {
                self.hits.splice(0..0, rows.into_iter().map(|(r, i)| (r, Hit::Vc(VHit::Item(i)))));
            }
        }
        let hover = [self.fx.get(Hit::DialogCancel), self.fx.get(Hit::DialogOk)];
        let buttons = if let Some(b) = self.ts.dialog_buttons() {
            self.ts.paint_dialog(cv, &mut self.text, w, h, hover);
            Some(b)
        } else if let Some(b) = self.ai.dialog_buttons() {
            self.ai.paint_dialog(cv, &mut self.text, w, h, hover);
            Some(b)
        } else if let Some(b) = self.vc.dialog_buttons() {
            self.vc.paint_dialog(cv, &mut self.text, w, h, hover);
            Some(b)
        } else if let Some(b) = self.sync.dialog_buttons() {
            self.sync.paint_dialog(cv, &mut self.text, w, h, hover);
            Some(b)
        } else if self.tools.dialog.is_some() {
            self.tools.paint_dialog(cv, &mut self.text, w, h, hover);
            self.tools.dialog_buttons()
        } else if let Some(p) = self.place.as_mut() {
            p.layout(&self.text, w, h);
            p.paint(cv, &mut self.text, (0.0, 0.0, w, h), hover);
            Some([p.cancel_r, p.ok_r])
        } else if self.disp.asking() {
            self.disp.paint_dialog(cv, &mut self.text, w, h, hover);
            self.disp.dialog_buttons()
        } else {
            None
        };
        if let Some([cancel, ok]) = buttons {
            self.hits.push((cancel, Hit::DialogCancel));
            self.hits.push((ok, Hit::DialogOk));
        }
    }

    fn dialog_open(&self) -> bool {
        self.ts.dialog.is_some() || self.ai.dialog.is_some() || self.vc.dialog.is_some() || self.sync.dialog.is_some() || self.tools.dialog.is_some() || self.disp.asking() || self.place.is_some()
    }

    fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        if self.dialog_open() {
            // Only the dialog's buttons take the pointer while it is open.
            return self.hits.iter().find(|(r, h)| matches!(h, Hit::DialogCancel | Hit::DialogOk) && inside(*r, x, y)).map(|(_, h)| *h);
        }
        if let Some((_, h)) = self.hits.iter().find(|(r, _)| inside(*r, x, y)) {
            return Some(*h);
        }
        if !self.page_on() {
            return self.list_hits.iter().find(|(r, _)| inside(self.list_area, x, y) && inside(*r, x, y)).map(|(_, h)| *h);
        }
        if !inside(self.body, x, y) {
            return None;
        }
        self.body_hits.iter().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h)
    }

    pub fn switch_on(&self, s: Switch) -> bool {
        match s {
            Switch::Dock => self.settings.dock,
            Switch::WallpaperMoves => self.settings.wallpaper_moves,
            Switch::Intellihide => self.settings.intellihide,
            Switch::Tint => theme::current().flag("icons.tint"),
            Switch::Animations => !theme::current().flag("style.reduced_motion"),
            Switch::Blur => theme::current().choice("style.blur") != "off",
            Switch::Mute => self.rd.volume.is_some_and(|v| v.1),
            Switch::LockOnSuspend => self.settings.lock_on_suspend,
            Switch::LockMusic => self.settings.lock_music,
            Switch::LockNotifications => self.settings.lock_notifications,
            Switch::Clipboard => self.settings.clipboard,
            Switch::ClipboardKeep => self.settings.clipboard_keep,
            Switch::Sync => self.sync.on,
            s if sync::item_of(s).is_some() => self.sync.is_on(s),
            _ => self.input.is_on(s),
        }
    }

    fn sync_switches(&mut self, animate: bool) {
        for (i, s) in SWITCHES.into_iter().enumerate() {
            let v = if self.switch_on(s) { 1.0 } else { 0.0 };
            if animate {
                self.switches[i].to(v, anim::NORMAL, Ease::OutCubic);
            } else {
                self.switches[i].set(v);
            }
        }
    }

    /// How strongly the row of `key` is marked as found now (0..1).
    pub fn found_value(&self, key: &str) -> f32 {
        match self.found {
            Some((k, at)) if k == key => {
                let t = at.elapsed().as_secs_f32() / FOUND_FOR.as_secs_f32();
                (1.0 - t).clamp(0.0, 1.0)
            }
            _ => 0.0,
        }
    }

    /// The slider value under the pointer at `x` (0..1).
    fn slider_at(&self, s: Slider, x: f32) -> f32 {
        let (a, b) = self.tracks[s as usize];
        ((x - a) / (b - a).max(1.0)).clamp(0.0, 1.0)
    }

    fn refresh_search(&mut self) {
        nav::search(self.search.text(), &mut self.results);
        self.list_scroll.jump(0.0);
    }
}

struct SettingsApp {
    id: Option<Id>,
    v: View,
    fx_running: bool,
}

impl SettingsApp {
    /// Opens the window, or brings it forward.
    fn open(&mut self, cx: &mut Cx<Self>) {
        if self.id.is_some() {
            lite_core::sway::run_once(&format!("[app_id=\"^{APP}$\"] focus"));
            return;
        }
        let (w, h) = window_size();
        let id = cx.open_window(WindowSpec { app_id: APP, title: i18n::t("lite.settings.settings").to_string(), size: (w, h), min_size: (340, 400) });
        cx.set_window_controls(id, Some(top::CY));
        self.id = Some(id);
        self.v.settings = Settings::load();
        self.v.apps = apps::load(i18n::language());
        self.v.fx.reset();
        self.v.ai_summary = assistant::summary_of(&lite_ai::Config::load());
        self.v.vc_summary = voice::summary_of(&lite_voice::Config::load());
        self.v.nav.resize(w as f32);
        self.shown(self.v.cat);
        self.v.sync_switches(false);
    }

    fn close(&mut self, cx: &mut Cx<Self>) {
        if let Some(id) = self.id.take() {
            cx.destroy(id);
        }
        self.hide_pages();
        self.v.menu = None;
        self.v.drag = None;
    }

    fn hide_pages(&mut self) {
        self.v.ts.hidden();
        self.v.ai.hidden();
        self.v.vc.hidden();
        self.v.disp.hidden();
        if self.v.cat == Cat::Sync {
            self.v.sync.hidden();
        }
        self.v.tools.hidden();
    }

    /// The page of `cat` came on screen: what it shows is read now.
    fn shown(&mut self, cat: Cat) {
        let v = &mut self.v;
        match cat {
            Cat::Network => {
                v.ts.show(None);
                v.rd.wifi = lite_core::system::wifi_quality().and_then(|(iface, _)| lite_core::system::wifi_ssid(&iface));
            }
            Cat::Assistant => v.ai.show(),
            Cat::Voice => v.vc.show(),
            Cat::Sync => v.sync.show(),
            Cat::Apps => v.defaults.show(),
            Cat::Tools => v.tools.show(),
            Cat::Sound => v.rd.volume = lite_core::system::volume(),
            Cat::Display => {
                v.rd.backlight = lite_core::system::Backlight::find();
                v.rd.brightness = v.rd.backlight.as_ref().map_or(0.0, |b| b.get());
                v.disp.show();
            }
            Cat::Appearance => {
                v.rd.themes = theme::list();
                v.read_wallpaper();
            }
            Cat::Input | Cat::Keyboard => v.input.show(),
            Cat::Language => v.rd.place = weather_place(),
            Cat::About if v.rd.about.is_empty() => v.rd.about = pages::about_rows(),
            _ => {}
        }
        v.sync_switches(false);
    }

    /// Shows `cat` (in a narrow window, slides its page in).
    fn select(&mut self, cx: &mut Cx<Self>, cat: Cat) {
        if cat != self.v.cat {
            match self.v.cat {
                Cat::Network => {
                    self.v.ts.hidden();
                    self.v.ts.dialog = None;
                }
                Cat::Assistant => {
                    self.v.ai.hidden();
                    self.v.ai.dialog = None;
                    if let Some(s) = &self.v.ai.snap {
                        self.v.ai_summary = assistant::summary_of(&s.cfg);
                    }
                }
                Cat::Voice => {
                    self.v.vc.hidden();
                    self.v.vc.dialog = None;
                    self.v.vc_summary = voice::summary_of(&self.v.vc.cfg);
                }
                Cat::Display => self.v.disp.hidden(),
                Cat::Sync => self.v.sync.hidden(),
                Cat::Tools => self.v.tools.hidden(),
                _ => {}
            }
            self.v.cat = cat;
            self.v.scroll.jump(0.0);
            self.v.fx.reset();
            self.v.menu = None;
        }
        self.shown(cat);
        self.v.search.set("");
        self.v.search.focused = false;
        self.v.nav.show(Pane::Page);
        self.mark(cx);
    }

    /// Goes to a setting found by the search.
    fn reveal(&mut self, cx: &mut Cx<Self>, f: Found) {
        match f {
            Found::Cat(cat) => self.select(cx, cat),
            Found::Setting(i) => {
                let e = INDEX[i];
                self.select(cx, e.cat);
                self.v.reveal = Some(e.key);
            }
        }
    }

    /// `debug …` messages drive the window for the screenshot tests (the
    /// headless compositor has no pointer): `click X Y`, `scroll DY`,
    /// `type TEXT`, `key enter|esc|backspace|tab`, `cat NAME`, `search TEXT`.
    fn debug(&mut self, cx: &mut Cx<Self>, d: &str) {
        let Some(id) = self.id else { return };
        let mut w = d.split(' ');
        let verb = w.next().unwrap_or("");
        let num = |s: Option<&str>| s.and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
        match verb {
            "click" => {
                let (x, y) = (num(w.next()), num(w.next()));
                App::pointer(self, cx, id, Pointer::Motion { x, y });
                App::pointer(self, cx, id, Pointer::Press { button: BTN_LEFT, x, y });
                App::pointer(self, cx, id, Pointer::Release { button: BTN_LEFT, x, y });
            }
            "scroll" => {
                let dy = num(w.next());
                if self.v.scroll.by(dy) {
                    cx.mark(id);
                }
            }
            "type" => {
                for ch in d["type".len()..].trim_start().chars() {
                    App::key(self, cx, Key { code: 0, ch: Some(ch), letter: None, ctrl: false, shift: false, alt: false });
                }
            }
            "key" => {
                let code = match w.next() {
                    Some("enter") => keys::code::ENTER,
                    Some("esc") => keys::code::ESC,
                    Some("backspace") => keys::code::BACKSPACE,
                    Some("tab") => keys::code::TAB,
                    _ => return,
                };
                App::key(self, cx, Key { code, ch: None, letter: None, ctrl: false, shift: false, alt: false });
            }
            "cat" => {
                if let Some(c) = w.next().and_then(Cat::from_id) {
                    self.select(cx, c);
                }
            }
            "search" => {
                self.v.search.set(d["search".len()..].trim_start());
                self.v.search.focused = true;
                self.v.refresh_search();
                self.mark(cx);
            }
            _ => {}
        }
    }

    fn page_shown(&self, cat: Cat) -> bool {
        self.id.is_some() && self.v.cat == cat && self.v.page_on()
    }

    fn mark(&self, cx: &mut Cx<Self>) {
        if let Some(id) = self.id {
            cx.mark(id);
        }
    }

    /// Saves the shell settings and tells the dock and the background.
    fn save(&mut self, cx: &mut Cx<Self>) {
        self.v.settings.save();
        bus::settings_changed();
        self.mark(cx);
    }

    fn chooser_event(&mut self, cx: &mut Cx<Self>, ev: ChooserEvent) {
        let Some(id) = self.id else { return };
        match ev {
            ChooserEvent::None => return,
            ChooserEvent::Repaint(Some(r)) => return cx.mark_area(id, r),
            ChooserEvent::Repaint(None) => {}
            ChooserEvent::Cancel => self.v.chooser = None,
            ChooserEvent::Chosen(files) => {
                self.v.chooser = None;
                if let Some(f) = files.first() {
                    lite_core::wallpaper::choose(f);
                }
            }
        }
        self.v.fx.reset();
        cx.mark(id);
    }

    /// The weather's place: written where lite-sys reads it, then asked for at once.
    fn place_event(&mut self, cx: &mut Cx<Self>, ev: DialogEvent) {
        match ev {
            DialogEvent::Submit => {
                let Some(p) = self.v.place.take() else { return };
                let name = p.value().trim().to_string();
                let path = lite_core::settings::config_dir().join("weather.conf");
                let r = if name.is_empty() {
                    match std::fs::remove_file(&path) {
                        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                        _ => Ok(()),
                    }
                } else {
                    path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::write(&path, format!("place = {name}\n")))
                };
                if let Err(e) = r {
                    eprintln!("lite-settings: {}: {e}", path.display());
                }
                self.v.rd.place = name;
                // The readings kept are the other place's.
                let cache = std::env::var_os("XDG_CACHE_HOME").map(std::path::PathBuf::from).or_else(|| Some(std::path::PathBuf::from(std::env::var_os("HOME")?).join(".cache")));
                if let Some(c) = cache {
                    let _ = std::fs::remove_file(c.join("lite/weather.json"));
                }
                bus::send(bus::BAR, "weather");
            }
            DialogEvent::Cancel => self.v.place = None,
            _ => {}
        }
        self.v.fx.reset();
        self.mark(cx);
    }

    fn open_menu(&mut self, kind: MenuKind) {
        let anchor = match kind {
            MenuKind::Theme => self.v.select_rects[0],
            MenuKind::Language => self.v.select_rects[1],
            MenuKind::WindowMenu => self.v.body_hits.iter().find(|b| b.1 == Hit::WindowMenuSelect).map(|b| b.0),
            MenuKind::Screen(h) => self.v.body_hits.iter().find(|b| b.1 == Hit::Screen(h)).map(|b| b.0),
            MenuKind::KeyLayout(i) => self.v.body_hits.iter().find(|b| b.1 == Hit::KeyLayout(i)).map(|b| b.0),
            MenuKind::DefaultApp(k) => self.v.body_hits.iter().find(|b| b.1 == Hit::DefaultApp(k)).map(|b| b.0),
            MenuKind::Number(i) => self.v.body_hits.iter().find(|b| b.1 == Hit::Number(i)).map(|b| b.0),
        };
        let Some(anchor) = anchor else { return };
        let (values, labels, chosen): (Vec<String>, Vec<String>, Option<usize>) = match kind {
            MenuKind::Theme => {
                let base = theme::current().base.clone();
                let v: Vec<String> = self.v.rd.themes.iter().map(|t| t.id.clone()).collect();
                let l = self.v.rd.themes.iter().map(|t| t.name.clone()).collect();
                let ch = v.iter().position(|i| *i == base);
                (v, l, ch)
            }
            MenuKind::Language => {
                let mut v = vec![String::new()];
                let mut l = vec![i18n::t("settings.system.interfaceLanguage.auto").to_string()];
                for (code, name) in LANGUAGES {
                    v.push(code.to_string());
                    l.push(name.to_string());
                }
                let cur = i18n::chosen_language().unwrap_or_default();
                let ch = v.iter().position(|c| *c == cur);
                (v, l, ch)
            }
            MenuKind::WindowMenu => {
                let v = WindowMenu::ALL.map(|m| m.id().to_string()).to_vec();
                let l = WindowMenu::ALL.map(|m| i18n::t(pages::window_menu_key(m)).to_string()).to_vec();
                (v, l, WindowMenu::ALL.iter().position(|m| *m == self.v.settings.window_menu))
            }
            MenuKind::Screen(h) => {
                let (l, ch) = self.v.disp.choices(h);
                (l.clone(), l, ch)
            }
            MenuKind::KeyLayout(second) => self.v.input.choices(second),
            MenuKind::Number(i) => i.choices(&self.v.settings),
            MenuKind::DefaultApp(k) => self.v.defaults.choices(k),
        };
        if values.is_empty() {
            return;
        }
        let menu = match kind {
            MenuKind::DefaultApp(_) => Menu::open_choices(&self.v.text, &labels, chosen, anchor, self.v.win),
            _ => Menu::open(&self.v.text, &labels, chosen, anchor, self.v.win),
        };
        self.v.menu = Some((menu, kind, values));
    }

    fn pick(&mut self, cx: &mut Cx<Self>, i: usize) {
        let Some((_, kind, values)) = self.v.menu.take() else { return };
        let Some(v) = values.get(i) else { return };
        match kind {
            MenuKind::Theme => set_theme_base(v),
            MenuKind::WindowMenu => {
                self.v.settings.window_menu = WindowMenu::ALL.get(i).copied().unwrap_or_default();
                self.v.settings.save();
                bus::settings_changed();
            }
            MenuKind::Screen(h) => self.v.disp.choose(h, i),
            MenuKind::DefaultApp(k) => self.v.defaults.choose(k, v),
            MenuKind::KeyLayout(second) => self.v.input.choose(second, v),
            MenuKind::Number(i) => {
                if let Ok(m) = v.parse() {
                    *i.of(&mut self.v.settings) = m;
                    self.save(cx);
                }
            }
            MenuKind::Language => {
                let path = i18n::language_file();
                let r = if v.is_empty() {
                    match std::fs::remove_file(&path) {
                        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                        _ => Ok(()),
                    }
                } else {
                    path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::write(&path, format!("{v}\n")))
                };
                if let Err(e) = r {
                    eprintln!("lite-settings: {}: {e}", path.display());
                }
            }
        }
    }

    fn press(&mut self, cx: &mut Cx<Self>, id: Id, x: f32, y: f32) {
        if self.v.nav.running() {
            // A press during a slide acts on the panes at rest.
            self.v.nav.settle();
            return self.mark(cx);
        }
        if self.v.ts.dialog.is_some() {
            self.v.ts.dialog_press(&self.v.text, x, y);
            self.v.fx.reset();
            return self.mark(cx);
        }
        if self.v.ai.dialog.is_some() {
            self.v.ai.dialog_press(&self.v.text, x, y);
            self.v.fx.reset();
            return self.mark(cx);
        }
        if self.v.vc.dialog.is_some() {
            self.v.vc.dialog_press(x, y);
            self.v.fx.reset();
            return self.mark(cx);
        }
        if self.v.sync.dialog.is_some() {
            self.v.sync.dialog_press(&self.v.text, x, y);
            self.v.fx.reset();
            return self.mark(cx);
        }
        if self.v.tools.dialog.is_some() {
            self.v.tools.dialog_press(&self.v.text, x, y, self.v.win);
            self.v.fx.reset();
            return self.mark(cx);
        }
        if let Some(p) = self.v.place.as_mut() {
            let e = p.press(&self.v.text, x, y);
            return self.place_event(cx, e);
        }
        if let Some([cancel, ok]) = self.v.disp.dialog_buttons() {
            if inside(ok, x, y) {
                self.v.disp.keep();
            } else if inside(cancel, x, y) {
                self.v.disp.revert();
            }
            self.v.fx.reset();
            return self.mark(cx);
        }
        let hit = self.v.hit_at(x, y);
        // A press beside an open menu closes it, and only that.
        if self.v.menu.is_some() && !matches!(hit, Some(Hit::Item(_))) {
            self.v.menu = None;
            self.v.fx.reset();
            return self.mark(cx);
        }
        if self.v.ai.menu_open() && !matches!(hit, Some(Hit::Ai(AiHit::Item(_)))) {
            self.v.ai.close_menu();
            self.v.fx.reset();
            return self.mark(cx);
        }
        if self.v.vc.menu_open() && !matches!(hit, Some(Hit::Vc(VHit::Item(_)))) {
            self.v.vc.close_menu();
            self.v.fx.reset();
            return self.mark(cx);
        }
        if !matches!(hit, Some(Hit::Ai(_))) && self.v.ai.click_elsewhere() {
            self.mark(cx);
        }
        if !matches!(hit, Some(Hit::Vc(_))) && self.v.vc.click_elsewhere() {
            self.mark(cx);
        }
        if !matches!(hit, Some(Hit::Search | Hit::SearchClear)) && self.v.search.focused {
            self.v.search.focused = false;
            self.mark(cx);
        }
        let s = &mut self.v.settings;
        match hit {
            None => {
                // The top stands for a title bar: dragging it moves the window.
                if y < top::H {
                    cx.begin_move(id);
                }
                return;
            }
            Some(Hit::Search) => {
                self.v.search.focused = true;
                return self.mark(cx);
            }
            Some(Hit::SearchClear) => {
                self.v.search.set("");
                self.v.search.focused = true;
                self.v.refresh_search();
                return self.mark(cx);
            }
            Some(Hit::Nav(cat)) => return self.select(cx, cat),
            Some(Hit::Result(i)) => {
                if let Some(f) = self.v.results.get(i).copied() {
                    self.reveal(cx, f);
                }
                return;
            }
            Some(Hit::Back) if !self.v.search.is_empty() => {
                self.v.search.set("");
                self.v.refresh_search();
                return self.mark(cx);
            }
            Some(Hit::Back) if self.v.cat == Cat::Tools => {
                if !self.v.tools.back() {
                    return self.select(cx, Cat::Assistant);
                }
                self.v.scroll.jump(0.0);
                self.v.fx.reset();
                return self.mark(cx);
            }
            Some(Hit::Back) => {
                self.v.nav.back();
                return self.mark(cx);
            }
            Some(Hit::Item(i)) => {
                self.pick(cx, i);
                return self.mark(cx);
            }
            Some(Hit::Vc(h)) => {
                if self.v.vc.click(h, &self.v.text, x, self.v.win) {
                    self.v.fx.reset();
                    self.mark(cx);
                }
                return;
            }
            Some(Hit::Ai(h)) => {
                if self.v.ai.click(h, &self.v.text, x, self.v.win) {
                    self.v.fx.reset();
                    self.mark(cx);
                }
                return;
            }
            Some(Hit::Ts(h)) => {
                match self.v.ts.click(h, &self.v.text, self.v.win) {
                    TsEffect::Close => self.close(cx),
                    TsEffect::Repaint => self.mark(cx),
                    TsEffect::None => {}
                }
                return;
            }
            Some(Hit::Screen(h)) => {
                match h {
                    ScreenHit::Map => {
                        self.v.disp.map.press(x, y);
                    }
                    ScreenHit::On(i) => self.v.disp.toggle(i),
                    h => self.open_menu(MenuKind::Screen(h)),
                }
                return self.mark(cx);
            }
            Some(Hit::KeyLayout(second)) => {
                self.open_menu(MenuKind::KeyLayout(second));
                return self.mark(cx);
            }
            Some(Hit::Picture) => {
                let mut fc = FileChooser::open(Options::open(false).title(i18n::t("settings.appearance.background.chooseImage")).filter(Filter::images()));
                fc.layout(&self.v.text, self.v.win.0, self.v.win.1);
                self.v.chooser = Some(fc);
                return self.mark(cx);
            }
            Some(Hit::Place) => {
                let msg = format!("{}\n{}", i18n::t("lite.settings.weather_place"), i18n::t("lite.settings.weather_place.desc"));
                self.v.place = Some(Prompt::new(msg, &self.v.rd.place, i18n::t("common.ok"), i18n::t("common.cancel")));
                return self.mark(cx);
            }
            Some(Hit::DefaultApp(k)) => {
                self.open_menu(MenuKind::DefaultApp(k));
                return self.mark(cx);
            }
            Some(Hit::Number(i)) => {
                self.open_menu(MenuKind::Number(i));
                return self.mark(cx);
            }
            Some(Hit::DialogCancel | Hit::DialogOk) => return,
            Some(Hit::OpenVoice) => return self.select(cx, Cat::Voice),
            Some(Hit::OpenTools) => return self.select(cx, Cat::Tools),
            Some(Hit::Tools(h)) => {
                self.v.tools.click(h, &self.v.text, self.v.win);
                if matches!(h, ToolHit::Open(_)) {
                    self.v.scroll.jump(0.0);
                }
                self.v.fx.reset();
                return self.mark(cx);
            }
            Some(Hit::ThemeSelect) => {
                self.open_menu(MenuKind::Theme);
                return self.mark(cx);
            }
            Some(Hit::LanguageSelect) => {
                self.open_menu(MenuKind::Language);
                return self.mark(cx);
            }
            Some(Hit::WindowMenuSelect) => {
                self.open_menu(MenuKind::WindowMenu);
                return self.mark(cx);
            }
            Some(Hit::ThemeEditor) => return bus::send_or_start(bus::THEME, "open"),
            Some(Hit::WidgetsEdit) => return bus::send_or_start(bus::WIDGETS, "edit"),
            Some(Hit::WidgetsAdd) => return bus::send_or_start(bus::WIDGETS, "add"),
            Some(Hit::SoundDevices) => return bus::send_or_start(bus::QUICK, "open sound"),
            Some(Hit::Wifi) => return bus::send_or_start(bus::QUICK, "open network"),
            Some(Hit::Bluetooth) => return bus::send_or_start(bus::QUICK, "open bluetooth"),
            Some(Hit::UpdatesCheck) => return bus::send_or_start("lite-store", "updates"),
            Some(Hit::Store) => return bus::send_or_start("lite-store", "open"),
            Some(Hit::ContentColor(i)) => return set_theme_key("style.content_color", Value::String(lite_ui::tint::STRENGTHS[lite_ui::tint::STRENGTHS.len() - 1 - i].into())),
            Some(Hit::IconSet(i)) => return set_theme_key("icons.set", Value::String(icon::SETS[i].to_string())),
            Some(Hit::OrbStyle(i)) => return set_theme_key("orb.style", Value::String(lite_ui::orb::STYLES[i].into())),
            Some(Hit::OrbEffect(i)) => return set_theme_key("orb.effect", Value::String(lite_ui::dots::Effect::NAMES[i].into())),
            Some(Hit::OrbReact(i)) => return set_theme_key("orb.react", Value::String(lite_ui::dots::React::NAMES[i].into())),
            Some(Hit::Slider(sl)) => {
                let v = self.v.slider_at(sl, x);
                self.slide(cx, sl, v);
                return;
            }
            Some(Hit::Toggle(Switch::Tint)) => return set_theme_key("icons.tint", Value::Bool(!theme::current().flag("icons.tint"))),
            Some(Hit::Toggle(Switch::Blur)) => {
                let on = self.v.switch_on(Switch::Blur);
                return set_theme_key("style.blur", Value::String(if on { "off" } else { "auto" }.into()));
            }
            Some(Hit::Toggle(Switch::Animations)) => return set_theme_key("style.reduced_motion", Value::Bool(!theme::current().flag("style.reduced_motion"))),
            Some(Hit::Toggle(Switch::Mute)) => {
                lite_core::system::toggle_mute();
                self.v.rd.volume = lite_core::system::volume();
                bus::status_changed();
                self.v.sync_switches(true);
                return self.mark(cx);
            }
            Some(Hit::Toggle(sw @ (Switch::Tap | Switch::PadNatural | Switch::Typing | Switch::MouseNatural | Switch::LeftHanded))) => {
                self.v.input.toggle(sw);
                self.v.sync_switches(true);
                return self.mark(cx);
            }
            Some(Hit::Toggle(sw @ (Switch::Sync | Switch::SyncSettings | Switch::SyncThemes | Switch::SyncAi | Switch::SyncKeys | Switch::SyncBookmarks | Switch::SyncHistory | Switch::SyncPasswords))) => {
                self.v.sync.toggle(sw);
                self.v.sync_switches(true);
                return self.mark(cx);
            }
            Some(Hit::Sync(h)) => {
                self.v.sync.click(h, &self.v.text, self.v.win);
                return self.mark(cx);
            }
            Some(Hit::Toggle(Switch::Dock)) => s.dock = !s.dock,
            Some(Hit::Toggle(Switch::WallpaperMoves)) => s.wallpaper_moves = !s.wallpaper_moves,
            Some(Hit::Toggle(Switch::Intellihide)) => s.intellihide = !s.intellihide,
            Some(Hit::Toggle(Switch::LockOnSuspend)) => s.lock_on_suspend = !s.lock_on_suspend,
            Some(Hit::Toggle(Switch::LockMusic)) => s.lock_music = !s.lock_music,
            Some(Hit::Toggle(Switch::LockNotifications)) => s.lock_notifications = !s.lock_notifications,
            Some(Hit::Toggle(Switch::Clipboard)) => s.clipboard = !s.clipboard,
            Some(Hit::Toggle(Switch::ClipboardKeep)) => s.clipboard_keep = !s.clipboard_keep,
            Some(Hit::Size(i)) => s.dock_size = i,
            Some(Hit::Layout(i)) => s.tiling = i == 1,
            Some(Hit::Wallpaper(i)) => s.wallpaper = i,
            Some(Hit::Pin(i)) => {
                let id = self.v.apps[i].id.clone();
                s.toggle_pin(&id);
            }
        }
        self.v.read_wallpaper();
        self.v.sync_switches(true);
        self.save(cx);
    }

    /// A slider pressed or dragged to `v`.
    fn slide(&mut self, cx: &mut Cx<Self>, s: Slider, v: f32) {
        self.v.drag = Some((s, v));
        match s {
            Slider::OrbRadius => {
                let mut look = *self.v.orb.look();
                look.roundness = (v * 50.0).round() / 100.0;
                self.v.orb.set_look(look);
            }
            // Brightness follows the pointer (a sysfs write).
            Slider::Brightness => {
                if let Some(b) = &self.v.rd.backlight {
                    b.set(v.max(0.02));
                    self.v.rd.brightness = v.max(0.02);
                }
            }
            _ => {}
        }
        self.mark(cx);
    }

    /// The slider let go: written once (not once per move).
    fn slide_end(&mut self, cx: &mut Cx<Self>) {
        let Some((s, v)) = self.v.drag.take() else { return };
        match s {
            Slider::OrbRadius => set_theme_key("orb.radius", Value::from((v * 50.0).round())),
            Slider::Opacity => set_theme_key("style.window_opacity", Value::from(((0.5 + v * 0.5) * 20.0).round() / 20.0)),
            Slider::Volume => {
                lite_core::system::set_volume(v);
                self.v.rd.volume = Some((v, self.v.rd.volume.is_some_and(|x| x.1)));
                bus::status_changed();
            }
            Slider::Gap => {
                self.v.settings.gap = Some(pages::gap_at(v));
                self.save(cx);
            }
            Slider::TextSize => set_theme_key("style.text_scale", Value::from((pages::text_size_at(v) as f64 * 100.0).round() / 100.0)),
            Slider::Brightness => {}
            Slider::PadSpeed | Slider::MouseSpeed | Slider::Delay | Slider::Rate => self.v.input.slide(s, v),
        }
        self.mark(cx);
    }
}

/// The place in `weather.conf` (lite-sys `weather` reads the file).
fn weather_place() -> String {
    let text = std::fs::read_to_string(lite_core::settings::config_dir().join("weather.conf")).unwrap_or_default();
    text.lines().filter_map(|l| l.split_once('=')).find(|(k, _)| k.trim() == "place").map(|(_, v)| v.trim().to_string()).unwrap_or_default()
}

/// The window's first size: most of the focused screen, at most 1000 x 680.
fn window_size() -> (u32, u32) {
    let out = lite_core::sway::outputs_now();
    let o = out.iter().find(|o| o.focused).or(out.first());
    let (sw, sh) = o.map_or((1024.0, 600.0), |o| (o.width as f32 / o.scale.max(1.0), o.height as f32 / o.scale.max(1.0)));
    (((sw - 80.0).clamp(340.0, 1000.0)) as u32, ((sh - 110.0).clamp(400.0, 680.0)) as u32)
}

impl App for SettingsApp {
    fn targets(&self, _id: Id, out: &mut lite_ui::nav::Targets) {
        out.hits(&self.v.hits);
        if !self.v.dialog_open() {
            let (area, hits) = if self.v.page_on() { (self.v.body, &self.v.body_hits) } else { (self.v.list_area, &self.v.list_hits) };
            out.hits_in(area, lite_ui::access::Role::Item, hits);
        }
    }

    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        self.v.paint(cv);
    }

    fn configured(&mut self, cx: &mut Cx<Self>, id: Id, w: u32, h: u32) {
        if self.v.nav.resize(w as f32) {
            self.v.menu = None;
            self.v.ai.close_menu();
            self.v.vc.close_menu();
        }
        if let Some(fc) = self.v.chooser.as_mut() {
            fc.layout(&self.v.text, w as f32, h as f32);
        }
        cx.mark(id);
    }

    fn close_requested(&mut self, cx: &mut Cx<Self>, _id: Id) {
        // The process stays (the session started it): the next open is instant.
        self.close(cx);
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        if self.id != Some(id) {
            return;
        }
        if let Some(fc) = self.v.chooser.as_mut() {
            let e = fc.pointer(&self.v.text, ev, cx.modifiers());
            return self.chooser_event(cx, e);
        }
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                if let Some((s, _)) = self.v.drag {
                    let v = self.v.slider_at(s, x);
                    self.slide(cx, s, v);
                    return;
                }
                if self.v.disp.map.holding() {
                    if self.v.disp.map.drag(x, y) {
                        cx.mark(id);
                    }
                    return;
                }
                let h = self.v.hit_at(x, y);
                if !self.v.fx.hover(h).is_empty() {
                    cx.mark(id);
                }
            }
            Pointer::Release { button: BTN_LEFT, .. } => {
                if self.v.disp.map.holding() {
                    if let Some(desks) = self.v.disp.map.release() {
                        self.v.disp.arranged(&desks);
                    }
                    return cx.mark(id);
                }
                self.slide_end(cx)
            }
            Pointer::Leave => {
                if !self.v.fx.hover(None).is_empty() {
                    cx.mark(id);
                }
            }
            Pointer::Press { button: BTN_LEFT, x, y } => self.press(cx, id, x, y),
            Pointer::Scroll { dy } => {
                if self.v.tools.dialog_scroll(dy) {
                    return cx.mark(id);
                }
                if let Some((m, _, _)) = self.v.menu.as_mut() {
                    if m.scroll(dy) {
                        cx.mark(id);
                    }
                    return;
                }
                if self.v.ai.menu_open() {
                    if self.v.ai.scroll_menu(dy) {
                        cx.mark(id);
                    }
                    return;
                }
                if self.v.vc.menu_open() {
                    if self.v.vc.scroll_menu(dy) {
                        cx.mark(id);
                    }
                    return;
                }
                let (px, py) = cx.pointer().map_or((0.0, 0.0), |p| (p.1, p.2));
                let moved = if !self.v.compact && self.v.side.contains(px, py) {
                    self.v.side.wheel(px, py, dy)
                } else if self.v.page_on() {
                    self.v.scroll.by(dy)
                } else {
                    self.v.list_scroll.by(dy)
                };
                if moved {
                    cx.mark(id);
                }
            }
            _ => {}
        }
    }

    fn key(&mut self, cx: &mut Cx<Self>, k: Key) {
        if let Some(fc) = self.v.chooser.as_mut() {
            let e = fc.key(k);
            return self.chooser_event(cx, e);
        }
        if let Some(p) = self.v.place.as_mut() {
            let e = p.key(k);
            return self.place_event(cx, e);
        }
        if self.v.menu.is_some() && k.code == keys::code::ESC {
            self.v.menu = None;
            return self.mark(cx);
        }
        if self.v.disp.asking() {
            match k.code {
                keys::code::ENTER => self.v.disp.keep(),
                keys::code::ESC => self.v.disp.revert(),
                _ => return,
            }
            return self.mark(cx);
        }
        if self.v.cat == Cat::Network && self.v.ts.key(k) {
            return self.mark(cx);
        }
        if self.v.cat == Cat::Assistant && self.v.ai.key(k) {
            return self.mark(cx);
        }
        if self.v.cat == Cat::Voice && self.v.vc.key(k) {
            return self.mark(cx);
        }
        if self.v.cat == Cat::Sync && self.v.sync.key(k) {
            return self.mark(cx);
        }
        if self.v.cat == Cat::Tools {
            if self.v.tools.key(k, &self.v.text, self.v.win) {
                return self.mark(cx);
            }
            if k.code == keys::code::ESC && !self.v.search.focused {
                return self.select(cx, Cat::Assistant);
            }
        }
        if k.ctrl && k.letter == Some('f') {
            self.v.search.focused = true;
            return self.mark(cx);
        }
        if self.v.search.focused {
            match k.code {
                keys::code::ESC => {
                    if self.v.search.is_empty() {
                        self.v.search.focused = false;
                    } else {
                        self.v.search.set("");
                        self.v.refresh_search();
                    }
                }
                keys::code::ENTER => {
                    if let Some(f) = self.v.results.first().copied() {
                        self.reveal(cx, f);
                    }
                }
                _ => {
                    if self.v.search.key(k) == FieldEvent::Changed {
                        self.v.refresh_search();
                    }
                }
            }
            return self.mark(cx);
        }
        // Typing anywhere else searches.
        if let Some(ch) = k.text().filter(|c| !c.is_control() && !c.is_whitespace() && !k.ctrl && !k.alt) {
            self.v.search.focused = true;
            self.v.search.set(&ch.to_string());
            self.v.refresh_search();
            return self.mark(cx);
        }
        if k.code == keys::code::ESC {
            if self.v.compact && self.v.nav.back() {
                return self.mark(cx);
            }
            if !self.v.search.is_empty() {
                self.v.search.set("");
                self.v.refresh_search();
                return self.mark(cx);
            }
        }
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        if let Some(d) = msg.strip_prefix("debug ") {
            return self.debug(cx, d);
        }
        // The voice daemon's answers to the Voice page.
        if msg.starts_with("voice ") {
            let visible = self.page_shown(Cat::Voice);
            if self.v.vc.message(msg, visible) && self.id.is_some() {
                self.mark(cx);
            }
            return;
        }
        // A download of the Voice page moved (the Assistant page asks by itself).
        if msg == lite_ai::downloads::jobs::CHANGED {
            if self.page_shown(Cat::Voice) {
                self.v.vc.downloads();
                self.mark(cx);
            }
            return;
        }
        // lite-sync's state changed.
        if msg == "sync status" {
            if self.page_shown(Cat::Sync) {
                self.v.sync.read();
                self.v.sync_switches(true);
                self.mark(cx);
            }
            return;
        }
        if let Some(rest) = msg.strip_prefix("tailscale") {
            // `tailscale [PORT[:HTTPS_PORT][/PATH]]`: the page, for that app's port.
            let target = Some(rest.trim()).filter(|t| !t.is_empty()).map(lite_tailscale::Target::parse);
            self.open(cx);
            self.select(cx, Cat::Network);
            self.v.ts.show(target);
            return;
        }
        let mut words = msg.split_whitespace();
        let verb = words.next().unwrap_or("");
        let cat = words.next().and_then(Cat::from_id);
        match verb {
            "assistant" | "voice" | "tools" => {
                self.open(cx);
                self.select(cx, Cat::from_id(verb).unwrap_or(Cat::Assistant));
            }
            // Who writes songs, on the Assistant page (Studio asks for it).
            "music" => {
                self.open(cx);
                self.select(cx, Cat::Assistant);
                self.v.reveal = Some("lite.settings.music.title");
                self.mark(cx);
            }
            // The desktop's menu: which wallpaper.
            "background" => {
                self.open(cx);
                self.select(cx, Cat::Appearance);
                self.v.reveal = Some("settings.appearance.background.heading");
                self.mark(cx);
            }
            "open" => {
                self.open(cx);
                if let Some(c) = cat {
                    self.select(cx, c);
                }
                // One setting of it, by its key: what the launcher found.
                if let Some(e) = words.next().and_then(|k| INDEX.iter().find(|e| e.key == k)) {
                    self.v.reveal = Some(e.key);
                    self.mark(cx);
                }
            }
            "close" => self.close(cx),
            "toggle" if self.id.is_some() => self.close(cx),
            "toggle" => {
                self.open(cx);
                if let Some(c) = cat {
                    self.select(cx, c);
                }
            }
            "reload" if self.id.is_some() => {
                // Pins changed from the dock or the launcher while open.
                let s = Settings::load();
                let same = s == self.v.settings;
                self.v.settings = s;
                // A picture's film comes a while after it.
                if self.v.read_wallpaper() || !same {
                    self.v.sync_switches(true);
                    self.mark(cx);
                }
            }
            _ => {}
        }
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        // A key written here (or by lite-theme) slides its switch.
        self.v.sync_switches(true);
        self.v.orb.sync_theme();
        if self.v.cat == Cat::Appearance {
            self.v.rd.themes = theme::list();
        }
        cx.mark_all();
    }

    fn window_menu(&self, _id: Id) -> Vec<MenuEntry> {
        CATS.iter().enumerate().map(|(i, c)| MenuEntry::section(i as u32, c.title(), Some(c.icon()), *c == self.v.cat.shown_as()).at(Spot::new(Title::View))).collect()
    }

    fn window_menu_run(&mut self, cx: &mut Cx<Self>, _id: Id, n: u32) {
        if let Some(c) = CATS.get(n as usize) {
            self.select(cx, *c);
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        let now = Instant::now();
        if self.page_shown(Cat::Network) {
            self.v.ts.tick(now);
        }
        if self.page_shown(Cat::Assistant) {
            self.v.ai.tick(now);
        }
        let Some(id) = self.id else {
            // Without a window nothing moves and nobody reads a toast.
            self.fx_running = false;
            self.v.orb.set_paused(true);
            for toast in [&mut self.v.ts.toast, &mut self.v.ai.toast, &mut self.v.vc.toast, &mut self.v.disp.toast, &mut self.v.sync.toast, &mut self.v.defaults.toast, &mut self.v.tools.toast] {
                toast.expire(now);
            }
            return;
        };
        if let Some(fc) = self.v.chooser.as_mut() {
            let e = fc.tick();
            self.chooser_event(cx, e);
        }
        if self.v.disp.tick(now) {
            cx.mark(id);
        }
        for toast in [&mut self.v.ts.toast, &mut self.v.ai.toast, &mut self.v.vc.toast, &mut self.v.disp.toast, &mut self.v.sync.toast, &mut self.v.defaults.toast, &mut self.v.tools.toast] {
            if toast.expire(now) {
                if let Some(r) = toast.rect {
                    // With its shadow.
                    cx.mark_area(id, lite_ui::geom::inflate(r, lite_ui::widgets::CARD_MARGIN));
                }
            }
        }
        if std::mem::take(&mut self.v.again) {
            cx.mark(id);
        }
        let running = self.v.fx.running();
        let switching = self.v.switches.iter().any(Anim::running) || self.v.ai.animating() || self.v.tools.animating();
        let scrolling = self.v.scroll.running() || self.v.side.running() || self.v.list_scroll.running() || self.v.tools.scrolls();
        let sliding = self.v.nav.tick();
        let found = self.v.found.is_some_and(|(_, at)| at.elapsed() < FOUND_FOR);
        if !found {
            self.v.found = None;
        }
        self.fx_running = !running.is_empty() || switching || scrolling || sliding || found;
        // The AI button's preview plays only while it shows.
        let shows = self.v.cat == Cat::Appearance && self.v.orb_at.is_some_and(|r| lite_ui::overlaps(r, self.v.body));
        self.v.orb.set_paused(!shows);
        if self.v.orb.tick(now_ms()) && shows {
            if let Some(r) = self.v.orb_at {
                let a = self.v.orb.area(r);
                let b = self.v.body;
                let (x0, y0) = (a.0.max(b.0), a.1.max(b.1));
                let (x1, y1) = ((a.0 + a.2).min(b.0 + b.2), (a.1 + a.3).min(b.1 + b.3));
                if x1 > x0 && y1 > y0 {
                    cx.mark_area(id, (x0, y0, x1 - x0, y1 - y0));
                }
            }
        }
        if scrolling || sliding {
            cx.mark(id);
            return;
        }
        if found {
            if let Some((key, _)) = self.v.found {
                let base = self.v.body.1 - self.v.scroll.offset();
                if let Some(&(_, y, h)) = self.v.marks.iter().find(|m| m.0 == key) {
                    let r = (self.v.body.0, y + base, self.v.body.2, h);
                    if lite_ui::overlaps(r, self.v.body) {
                        cx.mark_area(id, r);
                    }
                }
            }
        }
        let moving = |h: Hit| {
            running.contains(&h) || SWITCHES.iter().enumerate().any(|(i, s)| h == Hit::Toggle(*s) && self.v.switches[i].running()) || (h == Hit::Ai(AiHit::Enabled) && self.v.ai.animating()) || matches!(h, Hit::Tools(t) if self.v.tools.moves(t))
        };
        for (r, h) in self.v.hits.iter().chain(self.v.list_hits.iter()) {
            if moving(*h) {
                cx.mark_area(id, lite_ui::geom::inflate(*r, 2.0));
            }
        }
        for (r, h) in &self.v.body_hits {
            // Marks of the scrolled page stay inside it.
            let r = lite_ui::geom::inflate(*r, 2.0);
            if moving(*h) && lite_ui::overlaps(r, self.v.body) {
                cx.mark_area(id, r);
            }
        }
    }

    fn animating(&self, id: Id) -> bool {
        self.id == Some(id) && (self.fx_running || self.v.again || self.v.orb.animating() || self.v.chooser.as_ref().is_some_and(FileChooser::animating))
    }

    fn wake_in(&self) -> Option<Duration> {
        let now = now_ms();
        let orb = self.v.orb.deadline(now).filter(|_| self.v.orb.animating()).map(|t| Duration::from_micros(((t - now).max(0.0) * 1000.0) as u64 + 500));
        let at = Instant::now();
        let poll = self.v.ts.deadline().filter(|_| self.page_shown(Cat::Network));
        let ai_poll = self.v.ai.deadline().filter(|_| self.page_shown(Cat::Assistant));
        let toasts = [self.v.ts.toast.deadline(), self.v.ai.toast.deadline(), self.v.vc.toast.deadline(), self.v.sync.toast.deadline(), self.v.defaults.toast.deadline(), self.v.tools.toast.deadline(), self.v.disp.toast.deadline(), self.v.disp.deadline().filter(|_| self.id.is_some())];
        let ts = [poll, ai_poll].into_iter().chain(toasts).flatten().min().map(|t| t.saturating_duration_since(at) + Duration::from_millis(5));
        [orb, ts].into_iter().flatten().min()
    }

    fn fds(&self) -> Vec<std::os::fd::BorrowedFd<'_>> {
        let mut v = self.v.ts.fds();
        v.extend(self.v.ai.fds());
        v.extend(self.v.disp.fds());
        v.extend(self.v.sync.fds());
        v.extend(self.v.tools.fds());
        v
    }

    fn fd_ready(&mut self, cx: &mut Cx<Self>, index: usize) {
        // The Tailscale page's descriptors first, then the Assistant page's, then the screens',
        // the Sync page's, the tools' last.
        let ts = self.v.ts.fds().len();
        let ai = self.v.ai.fds().len();
        let changed = if index < ts {
            let visible = self.page_shown(Cat::Network);
            self.v.ts.fd_ready(index, visible)
        } else if index >= ts + ai + self.v.disp.fds().len() {
            let at = index - ts - ai - self.v.disp.fds().len();
            match at.checked_sub(self.v.sync.fds().len()) {
                Some(at) => self.v.tools.fd_ready(at, &self.v.text, self.v.win),
                None => self.v.sync.fd_ready(at),
            }
        } else if index >= ts + ai {
            self.v.disp.fd_ready()
        } else {
            let visible = self.page_shown(Cat::Assistant);
            self.v.ai.fd_ready(index - ts, visible)
        };
        if changed {
            self.mark(cx);
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // A program that starts this one passes the whole message as one word.
    let arg = args.first().and_then(|a| a.split(' ').next());
    if arg == Some(lite_tailscale::daemon::FLAG) {
        std::process::exit(lite_tailscale::daemon::run());
    }
    if arg == Some(lite_ai::ollama::daemon::FLAG) {
        std::process::exit(lite_ai::ollama::daemon::run());
    }
    if arg == Some(lite_ai::downloads::jobs::FLAG) {
        std::process::exit(lite_ai::downloads::jobs::run());
    }
    // The settings by name, for the launcher's search.
    if arg == Some("index") {
        i18n::load(APP, include_str!("../i18n/en.json"));
        print!("{}", nav::index());
        return;
    }
    // The command for a running copy: `open [CAT]`, `assistant`, `tailscale [TARGET]`...
    let msg = args.join(" ").trim().to_string();
    let known = matches!(arg, None | Some("open" | "close" | "toggle" | "assistant" | "music" | "voice" | "tools" | "background" | "tailscale" | "debug"));
    if !known {
        eprintln!("usage: {APP} [open|close|toggle] [{}] | assistant | tools | music | voice | background | index | tailscale [PORT[:HTTPS_PORT][/PATH]]", CATS.map(|c| c.id()).join("|"));
        std::process::exit(2);
    }
    if !msg.is_empty() && bus::send(APP, &msg) {
        return;
    }
    if arg == Some("close") {
        return;
    }
    // Model lists of HTTPS endpoints (the chat does without: it uses curl).
    lite_ai::http::enable_https();
    // The shell theme keys and built-in themes, before anything draws.
    lite_core::theme::init();
    i18n::load(APP, include_str!("../i18n/en.json"));
    app::run(APP, |cx: &mut Cx<SettingsApp>| {
        let mut p = SettingsApp {
            id: None,
            v: View {
                text: Text::new(),
                cat: Cat::Appearance,
                nav: PaneStack::new(&[Pane::List, Pane::Page]).max_width(chrome::NARROW),
                search: TextField::default(),
                results: Vec::new(),
                hits: Vec::new(),
                top: Top::default(),
                side: SideColumn::default(),
                list_hits: Vec::new(),
                list_area: (0.0, 0.0, 0.0, 0.0),
                list_scroll: Scroll::default(),
                nothing: Empty::default(),
                title: PageTitle::default(),
                titled: false,
                body_hits: Vec::new(),
                body: (0.0, 0.0, 0.0, 0.0),
                scroll: Scroll::default(),
                marks: Vec::new(),
                reveal: None,
                found: None,
                again: false,
                lines: Vec::new(),
                fx: Fades::default(),
                switches: std::array::from_fn(|_| Anim::new(0.0)),
                settings: Settings::load(),
                apps: Vec::new(),
                thumbs: Vec::new(),
                previews: Vec::new(),
                previews_gen: 0,
                orb: Orb::demo(),
                orb_at: None,
                tracks: [(0.0, 1.0); 10],
                drag: None,
                menu: None,
                select_rects: [None; 3],
                rd: Readings::default(),
                win: (0.0, 0.0),
                compact: false,
                ts: tailscale::Page::default(),
                ai: assistant::Page::default(),
                ai_summary: String::new(),
                vc: voice::Page::default(),
                vc_summary: String::new(),
                disp: display::Page::default(),
                input: input::Page::default(),
                sync: sync::Page::default(),
                defaults: defaults::Page::default(),
                tools: tools::Page::default(),
                chooser: None,
                picture: None,
                kept: None,
                film: false,
                place: None,
            },
            fx_running: false,
        };
        if !msg.is_empty() {
            p.message(cx, &msg);
        }
        p
    });
}
