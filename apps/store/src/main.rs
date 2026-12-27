//! lite-store: Lite's app store.
//!
//! Every app the system's packages offer (GIMP as much as Lite's Notes),
//! described by the distribution's AppStream catalogue, and installed,
//! updated and removed through the system's package service, found at run
//! time on the system bus: PackageKit (Debian, Fedora, openSUSE, Arch...) or
//! apk-polkit-rs (Alpine). With neither, Lite's own apps still install in the
//! user's home. The logic is lite-store-core's; this is the window: three
//! tabs (Explore, Installed, Updates), search, an app page with screenshots,
//! progress with Cancel, and the Lite repository's setup when it is missing.
//!
//! Nothing slow runs on the UI thread: the worker (`worker.rs`) opens the
//! catalogue index (built once in the background, then loaded from disk in a
//! few milliseconds) and talks to the package service; icons and screenshots
//! come from a second thread (`images.rs`). Idle, the window sleeps.
//!
//! `lite-store [search <words> | app <package> | updates | installed]` opens
//! the window there (or tells the running one); `lite-store --mcp` serves the
//! MCP tools.

mod check;
mod images;
mod mcp;
mod resample;
mod view;
mod worker;

use std::collections::{HashMap, HashSet};
use std::os::fd::BorrowedFd;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long the password errors stay: a sentence to read and act on.
const AUTH_TOAST: Duration = Duration::from_secs(8);

use lite_store_core::backend::{Kind, Package, Progress, Update};
use lite_store_core::index::{Index, CATEGORIES};
use lite_store_core::tiers::Machine;
use lite_ui::anim::Fades;
use lite_ui::app::{self, App, Cx, Id, Pointer, WindowSpec, BTN_LEFT};
use lite_ui::backdrop::Backdrops;
use lite_ui::chrome::{self, MenuEntry};
use lite_ui::dialog::Confirm;
use lite_ui::field::{FieldEvent, TextField};
use lite_ui::geom::inflate;
use lite_ui::head::Head;
use lite_ui::parts::PageTitle;
use lite_ui::pinned::{TagGroup, Pinned, Tag, TagEvent, Took};
use lite_ui::scroll::Scroll;
use lite_ui::tint::Tint;
use lite_ui::top::{self, Top};
use lite_ui::{feedback, i18n, inside, keys, Canvas, Key, Text, R};

use worker::{Cmd, Event, OpKind, Worker};

pub const APP: &str = "lite-store";

pub const EXPLORE: usize = 0;
pub const INSTALLED: usize = 1;
pub const UPDATES: usize = 2;

/// What a page shows.
#[derive(Clone, Debug, PartialEq)]
pub enum Page {
    Home,
    InstalledList,
    UpdatesList,
    Category(u8),
    Lite,
    Search,
    App(Target),
}

/// An app: an entry of the catalogue, or a bare package (no AppStream data).
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Entry(usize),
    Pkg(String),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Hit {
    Tab(u8),
    Search,
    SearchClear,
    /// The categories' menu.
    Tags,
    /// The top's More.
    More,
    Back,
    Entry(u32),
    Pkg(u32),
    RowAction(u32),
    PkgAction(u32),
    SeeLite,
    HeroOpen,
    HeroAction,
    Install,
    Open,
    Remove,
    Update,
    Cancel,
    Pin,
    Shot(u8),
    UpdateAll,
    CheckUpdates,
    UpdateOne(u32),
    AddRepo,
    ViewerClose,
    ViewerPrev,
    ViewerNext,
    ConfirmCancel,
    ConfirmOk,
    Website,
}

/// What the head of a page shows: the app, its first screenshot (the large one and its
/// small copy), its icon. Kept for the page it was looked up for.
#[derive(Clone, Debug, Default)]
pub struct About {
    pub page: Option<Page>,
    pub entry: Option<usize>,
    pub shot: Option<(String, String)>,
    /// The tint of the app's icon, once the icon is there.
    pub icon: Option<Tint>,
}

/// The operation running (one at a time).
pub struct Op {
    pub kind: OpKind,
    pub names: Vec<String>,
    pub progress: Progress,
    pub cancelling: bool,
}

/// How often the updates page looks whether packages changed.
const PACKAGES_EVERY: Duration = Duration::from_secs(5);

pub struct Store {
    pub id: Id,
    pub w: f32,
    pub h: f32,
    pub text: Text,
    pub worker: Worker,
    pub images: Option<images::Images>,
    pub index: Option<Arc<Index>>,
    /// The home page's "picked for you" for a day and a number of columns; `None` when the
    /// catalogue or the machine changed.
    pub picks: Option<(u64, usize, Vec<usize>)>,
    pub backend: Option<(Kind, String, bool)>,
    pub machine: Option<Machine>,
    pub installed: HashMap<String, String>,
    pub updates: Vec<Update>,
    /// The package databases' stamp and when it was looked at.
    packages_seen: (u64, Instant),
    pub repo: Option<bool>,
    pub found: (String, Vec<Package>),
    pub details: HashMap<String, Option<Package>>,
    pub tab: usize,
    /// Each tab's pages above its first one, with their scroll offsets.
    pub stacks: [Vec<(Page, f32)>; 3],
    pub search: TextField,
    pub top: Top<Hit>,
    pub barred: bool,
    pub head: Head,
    pub page_title: PageTitle,
    pub backs: Option<Backdrops>,
    /// What the head of the page is about, and the tint the window has.
    pub about: About,
    pub tint: Option<Tint>,
    pub results: Vec<usize>,
    pub op: Option<Op>,
    pub toast: feedback::Toast,
    pub confirm: Option<(Confirm, String)>,
    /// [`Store::launch_id`]'s answers by package.
    pub launch_ids: std::cell::RefCell<HashMap<String, Option<String>>>,
    /// The screenshot shown large: (entry, screenshot).
    pub viewer: Option<(usize, usize)>,
    pub hits: Vec<(R, Hit)>,
    pub fx: Fades<Hit>,
    pub fx_running: bool,
    pub scroll: Scroll,
    pub compact: bool,
    pub pinned: HashSet<String>,
    /// The catalogue's categories, behind the button beside the search.
    pub tags: Pinned,
    pub empty: feedback::Empty,
    pub desc_lines: Vec<(usize, usize)>,
    pub spin_from: Instant,
    pub started: Instant,
    pub first_frame: bool,
    pub pointer: (f32, f32),
}

fn window_spec() -> WindowSpec {
    WindowSpec { app_id: APP, title: i18n::t("store.app").to_string(), size: (960, 640), min_size: (340, 420) }
}

/// "21.4 MB".
pub fn human_size(b: u64) -> String {
    let (v, unit) = match b {
        0..=999 => return format!("{b} B"),
        1_000..=999_999 => (b as f64 / 1e3, "kB"),
        1_000_000..=999_999_999 => (b as f64 / 1e6, "MB"),
        _ => (b as f64 / 1e9, "GB"),
    };
    if v >= 100.0 {
        format!("{v:.0} {unit}")
    } else {
        format!("{v:.1} {unit}")
    }
}

fn category_tag(c: usize) -> Tag {
    let id = CATEGORIES[c % CATEGORIES.len()].0;
    Tag::new(format!("cat:{id}"), i18n::tn("store.cat", id), view::CAT_ICONS[c % CATEGORIES.len()])
}

/// The menu of the tags button: the categories with something in them.
pub fn tag_groups(ix: Option<&Index>) -> Vec<TagGroup> {
    let counts = ix.map(|ix| ix.category_counts());
    let some = |c: usize| counts.as_ref().is_none_or(|n| n[c] > 0);
    vec![TagGroup::new(i18n::t("store.categories"), (0..CATEGORIES.len()).filter(|&c| some(c)).map(category_tag).collect())]
}

impl Store {
    pub fn page(&self) -> Page {
        self.stacks[self.tab].last().map(|(p, _)| p.clone()).unwrap_or(match self.tab {
            EXPLORE => Page::Home,
            INSTALLED => Page::InstalledList,
            _ => Page::UpdatesList,
        })
    }

    /// The page: all of the window, under the floating top.
    pub fn body(&self) -> R {
        (0.0, 0.0, self.w, self.h)
    }

    pub fn searching(&self) -> bool {
        self.search.focused || !self.search.is_empty()
    }

    /// Looks up what the head of the page is about, when the page is another one.
    pub fn look_up(&mut self) {
        let page = self.page();
        if self.about.page.as_ref() == Some(&page) {
            return;
        }
        let entry = match &page {
            Page::Home => self.hero_entry(),
            Page::App(Target::Entry(i)) => Some(*i),
            _ => None,
        };
        let shot = entry.and_then(|i| self.index.as_ref().and_then(|ix| ix.detail(i))).and_then(|d| d.shots.into_iter().next()).map(|s| if s.thumb.is_empty() { (s.url.clone(), s.url) } else { (s.url, s.thumb) });
        self.about = About { page: Some(page), entry, shot, icon: None };
        if let Some(b) = &mut self.backs {
            // Another page: its picture, not the last one while that is on its way.
            b.forget(0);
        }
    }

    /// The tint of what the window shows: the screenshot's, else the app's icon's, else
    /// the Store's own.
    fn wanted_tint(&mut self) -> Tint {
        self.look_up();
        if self.shot().is_some() {
            if let Some(t) = self.backs.as_ref().and_then(|b| b.tint(0)) {
                return t;
            }
        }
        if self.about.icon.is_none() {
            if let (Some(i), Some(ix), Some(im)) = (self.about.entry, &self.index, &mut self.images) {
                let e = &ix.entries[i];
                if e.lite_icon.is_empty() {
                    // The size the head draws it at.
                    let side = (view::HEAD_ICON as f32 * lite_ui::canvas::paint_scale()).round() as u32;
                    self.about.icon = im.get((e.icon.clone(), side, side, 0)).map(|pm| Tint::of_picture(&pm));
                }
            }
        }
        self.about.icon.unwrap_or(view::OWN)
    }

    /// The screenshot in the head, unless it could not be had.
    pub fn shot(&self) -> Option<&(String, String)> {
        self.about.shot.as_ref().filter(|s| !self.backs.as_ref().is_none_or(|b| b.missing(&s.0)))
    }

    /// Repaints the page after a scroll; all of the window when its head became a bar.
    fn mark_page(&mut self, cx: &mut Cx<Self>) {
        let bar = top::scrolled(self.scroll.offset());
        if std::mem::replace(&mut self.barred, bar) == bar {
            cx.mark_area(self.id, self.body());
        } else {
            cx.mark(self.id);
        }
    }

    /// The page scrolled, or is on its way: its pixels move.
    fn mark_scrolled(&mut self, cx: &mut Cx<Self>) {
        if top::scrolled(self.scroll.offset()) == self.barred {
            cx.mark_scroll(self.id, self.body(), &self.scroll);
        } else {
            self.mark_page(cx);
        }
    }

    fn push(&mut self, cx: &mut Cx<Self>, p: Page) {
        if let Some(top) = self.stacks[self.tab].last_mut() {
            top.1 = self.scroll.offset();
        }
        let (pkg, _) = match &p {
            Page::App(t) => self.target_pkg(t),
            _ => (String::new(), String::new()),
        };
        self.want_details(&pkg);
        self.stacks[self.tab].push((p, 0.0));
        self.scroll.reset();
        self.fx.reset();
        cx.mark(self.id);
    }

    /// Whether the page shown has the line of tags over it.
    pub fn takes_tags(&self) -> bool {
        self.tab == EXPLORE && matches!(self.page(), Page::Home | Page::Category(_) | Page::Search)
    }

    /// The category in use, or a search kept as a tag.
    pub fn active_tags(&self) -> Vec<Tag> {
        match self.page() {
            Page::Category(c) => vec![category_tag(c as usize)],
            Page::Search => Some(Tag::saved(self.search.text())).filter(|t| self.tags.pins.has(&t.id)).into_iter().collect(),
            _ => Vec::new(),
        }
    }

    fn tags_did(&mut self, cx: &mut Cx<Self>, took: Took) -> bool {
        if let Some(r) = took.mark {
            cx.mark_area(self.id, r);
        }
        match took.event {
            Some(TagEvent::Open) => {
                self.search.focused = false;
                let q = if self.page() == Page::Search { self.search.text().to_string() } else { String::new() };
                let at = self.top.rect_of(Hit::Tags).or_else(|| self.top.bar.hits().find(|(_, k)| k.is_none()).map(|(r, _)| r)).unwrap_or((self.w - 60.0, 10.0, 34.0, 34.0));
                self.tags.open(&self.text, (self.w, self.h), Some(at), tag_groups(self.index.as_deref()), &q);
                cx.mark(self.id);
            }
            Some(TagEvent::Apply(t)) => self.use_tag(cx, &t),
            Some(TagEvent::Clear(_)) => self.back(cx),
            Some(TagEvent::Changed) => cx.mark(self.id),
            Some(TagEvent::Extra(..)) | None => {}
        }
        took.used
    }

    fn use_tag(&mut self, cx: &mut Cx<Self>, t: &Tag) {
        if let Some(q) = t.text() {
            self.tab = EXPLORE;
            self.search.set(q);
            self.run_search(cx);
            cx.mark(self.id);
        } else if let Some(c) = t.id.strip_prefix("cat:").and_then(|id| CATEGORIES.iter().position(|c| c.0 == id)) {
            if self.tab != EXPLORE {
                self.show_tab(cx, EXPLORE);
            }
            // One category instead of another, not over it.
            while matches!(self.page(), Page::Category(_) | Page::Search) {
                self.back(cx);
            }
            self.push(cx, Page::Category(c as u8));
        }
    }

    fn back(&mut self, cx: &mut Cx<Self>) {
        if let Some((p, _)) = self.stacks[self.tab].pop() {
            if p == Page::Search {
                self.search.set("");
                self.search.focused = false;
            }
            let off = self.stacks[self.tab].last().map(|(_, o)| *o).unwrap_or(0.0);
            self.scroll.reset();
            self.scroll.jump(off);
            self.fx.reset();
            cx.mark(self.id);
        }
    }

    fn show_tab(&mut self, cx: &mut Cx<Self>, t: usize) {
        if t == self.tab {
            // Again on the shown tab: back to its first page.
            if !self.stacks[t].is_empty() {
                self.stacks[t].clear();
                self.scroll.reset();
            }
        } else {
            if let Some(top) = self.stacks[self.tab].last_mut() {
                top.1 = self.scroll.offset();
            }
            self.tab = t;
            self.scroll.reset();
            let off = self.stacks[t].last().map(|(_, o)| *o).unwrap_or(0.0);
            self.scroll.jump(off);
        }
        if t == UPDATES {
            self.worker.send(Cmd::Reload);
        }
        self.fx.reset();
        cx.mark(self.id);
    }

    pub fn want_details(&mut self, name: &str) {
        if !self.details.contains_key(name) && !name.is_empty() {
            self.details.insert(name.to_string(), None);
            self.worker.send(Cmd::Details(name.to_string()));
        }
    }

    /// The query changed: results from the index now, and the package
    /// service's search when this system has no catalogue.
    fn run_search(&mut self, cx: &mut Cx<Self>) {
        let q = self.search.text().trim().to_string();
        if q.is_empty() {
            if self.stacks[EXPLORE].last().is_some_and(|(p, _)| *p == Page::Search) {
                self.stacks[EXPLORE].pop();
            }
            self.results.clear();
            cx.mark(self.id);
            return;
        }
        self.results = self.index.as_ref().map(|ix| ix.search(&q, 200)).unwrap_or_default();
        let catalog = self.index.as_ref().is_some_and(|ix| ix.has_catalog);
        if !catalog && q.chars().count() >= 2 && self.found.0 != q {
            self.worker.send(Cmd::Search(q.clone()));
        }
        self.tab = EXPLORE;
        if !self.stacks[EXPLORE].last().is_some_and(|(p, _)| *p == Page::Search) {
            self.stacks[EXPLORE].push((Page::Search, 0.0));
        }
        self.scroll.reset();
        self.fx.reset();
        cx.mark(self.id);
    }

    pub fn busy(&self) -> bool {
        self.op.is_some()
    }

    fn start_op(&mut self, cx: &mut Cx<Self>, kind: OpKind, names: Vec<String>) {
        if self.busy() {
            return;
        }
        self.op = Some(Op { kind, names: names.clone(), progress: Progress::default(), cancelling: false });
        self.spin_from = Instant::now();
        self.worker.send(Cmd::Op(kind, names));
        cx.mark(self.id);
    }

    /// The package of an app, and its desktop id.
    pub fn target_pkg(&self, t: &Target) -> (String, String) {
        match t {
            Target::Entry(i) => self.index.as_ref().map(|ix| (ix.entries[*i].pkgname.clone(), ix.entries[*i].launchable.clone())).unwrap_or_default(),
            Target::Pkg(n) => (n.clone(), String::new()),
        }
    }

    /// The desktop entry an installed app opens with.
    /// The desktop entry that opens an installed package, when it has one
    /// (looked up once per package until the installed set changes).
    pub fn launch_id(&self, pkg: &str, launchable: &str) -> Option<String> {
        if let Some(v) = self.launch_ids.borrow().get(pkg) {
            return v.clone();
        }
        let id = launchable.trim_end_matches(".desktop");
        let lang = i18n::language();
        let found = if !id.is_empty() && lite_core::apps::find(id, lang).is_some() {
            Some(id.to_string())
        } else {
            lite_core::apps::find(pkg, lang).map(|_| pkg.to_string())
        };
        self.launch_ids.borrow_mut().insert(pkg.to_string(), found.clone());
        found
    }

    fn confirm_remove(&mut self, cx: &mut Cx<Self>, name: &str, pkg: String) {
        let mut c = Confirm::new(i18n::tf("store.removeConfirm", &[("name", name)]), i18n::t("store.remove"), i18n::t("store.cancel"), true);
        c.layout(&self.text, self.w, self.h);
        self.confirm = Some((c, pkg));
        cx.mark(self.id);
    }

    fn open_app(&mut self, pkg: &str, launchable: &str) {
        if let Some(a) = self.launch_id(pkg, launchable).and_then(|id| lite_core::apps::find(&id, i18n::language())) {
            lite_core::apps::launch(&a);
        }
    }

    fn toggle_pin(&mut self, cx: &mut Cx<Self>, id: &str) {
        let mut s = lite_core::settings::Settings::load();
        s.toggle_pin(id);
        s.save();
        // The dock (and the others showing pins) read the settings again.
        lite_core::bus::settings_changed();
        self.pinned = s.pinned.iter().cloned().collect();
        cx.mark(self.id);
    }

    fn press(&mut self, cx: &mut Cx<Self>, hit: Hit) {
        let page = self.page();
        match hit {
            Hit::Tab(t) => self.show_tab(cx, t as usize),
            Hit::Search => {
                self.search.focused = true;
                cx.mark(self.id);
            }
            Hit::SearchClear => {
                self.search.set("");
                self.run_search(cx);
            }
            Hit::Tags => {
                self.tags_did(cx, Took { used: true, mark: None, event: Some(TagEvent::Open) });
            }
            Hit::More => {
                let names = self.page_names();
                let pages = view::pages(&names);
                let fill = self.fill(&pages);
                if let Some(r) = self.top.toggle_menu(&self.text, &fill, (self.w, self.h)) {
                    cx.mark_area(self.id, inflate(r, 16.0));
                }
            }
            Hit::Back => self.back(cx),
            Hit::Entry(i) => self.push(cx, Page::App(Target::Entry(i as usize))),
            Hit::Pkg(i) => {
                if let Some(n) = self.found.1.get(i as usize).map(|p| p.name.clone()) {
                    self.push(cx, Page::App(Target::Pkg(n)));
                }
            }
            Hit::SeeLite => self.push(cx, Page::Lite),
            Hit::HeroOpen => {
                if let Some(i) = self.hero_entry() {
                    self.push(cx, Page::App(Target::Entry(i)));
                }
            }
            Hit::HeroAction => {
                if let Some(i) = self.hero_entry() {
                    self.row_action(cx, i);
                }
            }
            Hit::RowAction(i) => self.row_action(cx, i as usize),
            Hit::PkgAction(i) => {
                if let Some(p) = self.found.1.get(i as usize).cloned() {
                    if !(p.installed || self.installed.contains_key(&p.name)) {
                        self.start_op(cx, OpKind::Install, vec![p.name.clone()]);
                    } else if self.launch_id(&p.name, "").is_some() {
                        self.open_app(&p.name, "");
                    } else {
                        self.confirm_remove(cx, &p.name, p.name.clone());
                    }
                }
            }
            Hit::Install | Hit::Update | Hit::Remove | Hit::Open | Hit::Pin | Hit::Website => {
                let Page::App(t) = page else { return };
                let (pkg, launchable) = self.target_pkg(&t);
                match hit {
                    Hit::Install => self.start_op(cx, OpKind::Install, vec![pkg]),
                    Hit::Update => self.start_op(cx, OpKind::Update, vec![pkg]),
                    Hit::Open => self.open_app(&pkg, &launchable),
                    Hit::Pin => {
                        if let Some(id) = self.launch_id(&pkg, &launchable) {
                            self.toggle_pin(cx, &id);
                        }
                    }
                    Hit::Website => {
                        let url = self.homepage(&t);
                        if url.starts_with("https://") || url.starts_with("http://") {
                            lite_core::open::later(url);
                        }
                    }
                    _ => {
                        let name = self.display_name(&t);
                        self.confirm_remove(cx, &name, pkg);
                    }
                }
            }
            Hit::ConfirmOk => {
                if let Some((_, pkg)) = self.confirm.take() {
                    self.start_op(cx, OpKind::Remove, vec![pkg]);
                }
                cx.mark(self.id);
            }
            Hit::ConfirmCancel => {
                self.confirm = None;
                cx.mark(self.id);
            }
            Hit::Cancel => {
                if let Some(op) = self.op.as_mut() {
                    op.cancelling = true;
                    self.worker.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                    cx.mark(self.id);
                }
            }
            Hit::Shot(k) => {
                if let Page::App(Target::Entry(i)) = page {
                    self.viewer = Some((i, k as usize));
                    cx.mark(self.id);
                }
            }
            Hit::ViewerClose => {
                self.viewer = None;
                cx.mark(self.id);
            }
            Hit::ViewerPrev | Hit::ViewerNext => {
                if let Some((i, k)) = self.viewer {
                    let n = self.index.as_ref().map(|ix| ix.entries[i].shots as usize).unwrap_or(0).max(1);
                    let k = if hit == Hit::ViewerNext { (k + 1) % n } else { (k + n - 1) % n };
                    self.viewer = Some((i, k));
                    cx.mark(self.id);
                }
            }
            Hit::UpdateAll => self.start_op(cx, OpKind::Update, Vec::new()),
            Hit::UpdateOne(k) => {
                if let Some(n) = self.updates.get(k as usize).map(|u| u.name.clone()) {
                    self.start_op(cx, OpKind::Update, vec![n]);
                }
            }
            Hit::CheckUpdates => self.start_op(cx, OpKind::Refresh, Vec::new()),
            Hit::AddRepo => {
                if !self.busy() {
                    self.op = Some(Op { kind: OpKind::Refresh, names: vec!["lite-repository".into()], progress: Progress::default(), cancelling: false });
                    self.worker.send(Cmd::AddRepo);
                    cx.mark(self.id);
                }
            }
        }
    }

    /// Install, open or update an app from a list row.
    fn row_action(&mut self, cx: &mut Cx<Self>, i: usize) {
        let Some(ix) = self.index.clone() else { return };
        let e = &ix.entries[i];
        if self.updates.iter().any(|u| u.name == e.pkgname) {
            self.start_op(cx, OpKind::Update, vec![e.pkgname.clone()]);
        } else if self.installed.contains_key(&e.pkgname) {
            if self.launch_id(&e.pkgname, &e.launchable).is_some() {
                self.open_app(&e.pkgname, &e.launchable);
            } else {
                let (name, pkg) = (e.name.clone(), e.pkgname.clone());
                self.confirm_remove(cx, &name, pkg);
            }
        } else {
            self.start_op(cx, OpKind::Install, vec![e.pkgname.clone()]);
        }
    }

    pub fn display_name(&self, t: &Target) -> String {
        match t {
            Target::Entry(i) => self.index.as_ref().map(|ix| ix.entries[*i].name.clone()).unwrap_or_default(),
            Target::Pkg(n) => n.clone(),
        }
    }

    fn homepage(&self, t: &Target) -> String {
        match t {
            Target::Entry(i) => self.index.as_ref().and_then(|ix| ix.detail(*i)).map(|d| d.homepage).unwrap_or_default(),
            Target::Pkg(n) => self.details.get(n).cloned().flatten().map(|p| p.url).unwrap_or_default(),
        }
    }

    /// Today's featured app: one of Lite's that is not installed, else one with
    /// screenshots that this machine runs and does not have yet, the known ones first.
    /// Never one whose icon could not be had: with no network it is an app of Lite.
    pub fn hero_entry(&self) -> Option<usize> {
        let ix = self.index.as_ref()?;
        let day = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() / 86400).unwrap_or(0);
        let m = self.machine;
        let fits = |e: &lite_store_core::index::Entry| m.is_none_or(|m| m.fit(e) != lite_store_core::tiers::Fit::TooWeak);
        let new = |e: &lite_store_core::index::Entry| !self.installed.contains_key(&e.pkgname);
        let own: Vec<usize> = ix.lite().iter().copied().filter(|&i| ix.entries[i].kind == lite_store_core::appstream::Kind::Desktop && !ix.entries[i].lite_icon.is_empty() && fits(&ix.entries[i])).collect();
        let turn = |v: &[usize]| v.get(day as usize % v.len().max(1)).copied();
        turn(&own.iter().copied().filter(|&i| new(&ix.entries[i])).collect::<Vec<_>>())
            .or_else(|| ix.featured(day, 5, |e| e.is_lite() || !fits(e) || !new(e)).into_iter().find(|&i| !self.images.as_ref().is_some_and(|im| im.failed(&ix.entries[i].icon))))
            .or_else(|| turn(&own))
    }

    fn event(&mut self, cx: &mut Cx<Self>, e: Event) {
        match e {
            Event::Backend { kind, describe, system_wide } => self.backend = Some((kind, describe, system_wide)),
            Event::Machine(m) => {
                self.machine = Some(m);
                self.picks = None;
                self.about = About::default();
            }
            Event::Index(ix, _) => {
                let q = self.search.text().trim().to_string();
                if !q.is_empty() {
                    self.results = ix.search(&q, 200);
                }
                // The pages open now: an app is its package, its place in the list
                // is another one (or it had none yet: opened by name at the start).
                let pkgs: Vec<Vec<Option<String>>> = self.stacks.iter().map(|s| s.iter().map(|(p, _)| if let Page::App(t) = p { Some(self.target_pkg(t).0) } else { None }).collect()).collect();
                for (stack, pkgs) in self.stacks.iter_mut().zip(pkgs) {
                    for ((page, _), pkg) in stack.iter_mut().zip(pkgs) {
                        if let Some(pkg) = pkg {
                            *page = Page::App(ix.by_pkg(&pkg).map(Target::Entry).unwrap_or(Target::Pkg(pkg)));
                        }
                    }
                }
                self.index = Some(ix);
                self.picks = None;
                self.about = About::default();
            }
            Event::Installed(m) => {
                if self.installed.is_empty() {
                    // Only now it is known what to feature.
                    self.about = About::default();
                }
                self.installed = m;
                self.launch_ids.borrow_mut().clear();
            }
            Event::Updates(u) => self.updates = u,
            Event::Found(q, v) => self.found = (q, v),
            Event::Details(n, p) => {
                self.details.insert(n, p);
            }
            Event::RepoState(r) => self.repo = r,
            Event::Progress(p) => {
                if let Some(op) = self.op.as_mut() {
                    op.progress = p;
                }
            }
            Event::Done(kind, names, r) => {
                let name = names.first().map(|n| self.index.as_ref().and_then(|ix| ix.by_pkg(n).map(|i| ix.entries[i].name.clone())).unwrap_or_else(|| n.clone())).unwrap_or_default();
                self.op = None;
                match r {
                    Ok(()) => {
                        let msg = match kind {
                            OpKind::Install => i18n::tf("store.installedToast", &[("name", &name)]),
                            OpKind::Remove => i18n::tf("store.removedToast", &[("name", &name)]),
                            OpKind::Update if names.is_empty() => i18n::t("store.updatedAll").to_string(),
                            OpKind::Update => i18n::tf("store.updatedToast", &[("name", &name)]),
                            OpKind::Refresh => i18n::t("store.checked").to_string(),
                        };
                        self.toast.show(msg, false);
                    }
                    Err(e) if e.code == lite_store_core::backend::NO_AGENT => {
                        eprintln!("{APP}: {e}");
                        self.toast.show_for(i18n::t("store.auth.noAgent").to_string(), true, AUTH_TOAST);
                    }
                    Err(e) if e.code == lite_store_core::backend::AUTH_TIMEOUT => self.toast.show_for(i18n::t("store.auth.timeout").to_string(), true, AUTH_TOAST),
                    Err(e) if e.cancelled => self.toast.show(i18n::t("store.cancelled").to_string(), false),
                    Err(e) => {
                        eprintln!("{APP}: {e}");
                        self.toast.show(i18n::t(if kind == OpKind::Install { "store.installFailed" } else { "store.actionFailed" }).to_string(), true);
                    }
                }
                for n in &names {
                    self.details.remove(n);
                }
                if let Page::App(t) = self.page() {
                    let (pkg, _) = self.target_pkg(&t);
                    self.want_details(&pkg);
                }
            }
            Event::Repo(r) => {
                self.op = None;
                match r {
                    Ok(true) => self.toast.show(i18n::t("store.repo.added").to_string(), false),
                    Ok(false) => self.toast.show(i18n::t("store.cancelled").to_string(), false),
                    Err(e) => {
                        eprintln!("{APP}: Lite's repository: {e}");
                        self.toast.show(i18n::t("store.repo.failed").to_string(), true);
                    }
                }
            }
        }
        cx.mark(self.id);
    }

    fn menu_list(&self) -> Vec<(Hit, MenuEntry)> {
        let tabs = ["store.tabExplore", "store.tabInstalled", "store.tabUpdates"];
        let mut v: Vec<(Hit, MenuEntry)> = tabs.iter().enumerate().map(|(i, k)| (Hit::Tab(i as u8), MenuEntry::section(i as u32, i18n::t(k), None, self.tab == i))).collect();
        v.push((Hit::CheckUpdates, MenuEntry::action(10, i18n::t("store.checkUpdates"), Some("ui/refresh")).disabled(self.busy())));
        if !self.updates.is_empty() {
            v.push((Hit::UpdateAll, MenuEntry::action(11, i18n::t("store.updateAll"), Some("ui/download")).disabled(self.busy())));
        }
        use chrome::{Spot, Title};
        chrome::arrange(v, |h| Spot::new(if matches!(h, Hit::Tab(_)) { Title::View } else { Title::File }))
    }

    fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        if let Some((c, _)) = &self.confirm {
            return if inside(c.ok_r, x, y) {
                Some(Hit::ConfirmOk)
            } else if inside(c.cancel_r, x, y) {
                Some(Hit::ConfirmCancel)
            } else {
                None
            };
        }
        self.hits.iter().rev().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h)
    }

    fn rect_of(&self, h: Hit) -> Option<R> {
        self.hits.iter().find(|(_, x)| *x == h).map(|(r, _)| *r)
    }
}

impl App for Store {
    fn targets(&self, _id: Id, out: &mut lite_ui::nav::Targets) {
        out.hits(&self.hits);
    }

    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        self.paint_all(cv);
        if let Some(im) = self.images.as_mut() {
            if self.viewer.is_none() {
                im.close_large();
            }
            im.flush();
        }
        if !self.first_frame {
            self.first_frame = true;
            if std::env::var_os("LITE_STORE_TIMING").is_some() {
                eprintln!("{APP}: first frame after {} ms", self.started.elapsed().as_millis());
            }
        }
    }

    fn configured(&mut self, _cx: &mut Cx<Self>, _id: Id, w: u32, h: u32) {
        self.w = w as f32;
        self.h = h as f32;
        self.compact = self.w <= chrome::NARROW;
        self.tags.resize((self.w, self.h));
        if let Some((c, _)) = self.confirm.as_mut() {
            c.layout(&self.text, self.w, self.h);
        }
    }

    fn window_menu(&self, _id: Id) -> Vec<MenuEntry> {
        chrome::numbered(self.menu_list())
    }

    fn window_menu_run(&mut self, cx: &mut Cx<Self>, _id: Id, action: u32) {
        if let Some(hit) = chrome::pick(self.menu_list(), action) {
            self.press(cx, hit);
        }
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        let (verb, rest) = msg.split_once(' ').unwrap_or((msg, ""));
        let rest = rest.trim();
        match verb {
            "reload" => self.worker.send(Cmd::Reload),
            "search" => {
                self.search.set(rest);
                self.run_search(cx);
            }
            "app" if !rest.is_empty() => {
                let i = self.index.as_ref().and_then(|ix| ix.by_pkg(rest).or_else(|| ix.by_id(rest)));
                self.tab = EXPLORE;
                let t = match i {
                    Some(i) => Target::Entry(i),
                    None => Target::Pkg(rest.to_string()),
                };
                self.push(cx, Page::App(t));
            }
            "pins" => self.tags.reload(),
            // Asked for again, maybe long after: read what is installed now.
            "show" => self.worker.send(Cmd::Reload),
            "updates" => {
                if self.tab == UPDATES {
                    self.worker.send(Cmd::Reload);
                }
                self.show_tab(cx, UPDATES)
            }
            "installed" => self.show_tab(cx, INSTALLED),
            _ => {}
        }
        cx.mark(self.id);
    }

    fn key_repeat(&self) -> bool {
        true
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        if let Pointer::Enter { x, y } | Pointer::Motion { x, y } = ev {
            self.pointer = (x, y);
        }
        if self.tags.is_open() || self.confirm.is_none() && self.viewer.is_none() && !self.top.bar.menu_open() {
            let took = self.tags.pointer(&self.text, ev, Some(self.pointer), (self.w, self.h));
            if self.tags_did(cx, took) {
                return;
            }
        }
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                self.pointer = (x, y);
                let h = self.hit_at(x, y);
                self.fx.hover(h);
            }
            Pointer::Leave => {
                self.fx.hover(None);
            }
            Pointer::Press { button: BTN_LEFT, x, y } => {
                self.pointer = (x, y);
                if self.confirm.is_some() {
                    match self.hit_at(x, y) {
                        Some(h) => self.press(cx, h),
                        None => {
                            self.confirm = None;
                            cx.mark(id);
                        }
                    }
                    return;
                }
                if self.top.bar.menu_open() {
                    let names = self.page_names();
                    let pages = view::pages(&names);
                    let fill = self.fill(&pages);
                    let chosen = self.top.bar.menu_rows().find(|(r, _)| inside(*r, x, y)).and_then(|(_, i)| self.top.menu_action(&fill, i));
                    if let Some(r) = self.top.bar.close_menu() {
                        cx.mark_area(id, inflate(r, 16.0));
                    }
                    if let Some(h) = chosen {
                        self.press(cx, h);
                    }
                    return;
                }
                let hit = self.hit_at(x, y);
                if self.viewer.is_some() && hit.is_none() {
                    self.viewer = None;
                    cx.mark(id);
                    return;
                }
                if hit != Some(Hit::Search) && self.search.focused {
                    self.search.focused = false;
                    cx.mark(id);
                }
                match hit {
                    Some(Hit::Search) => {
                        if let Some(r) = self.rect_of(Hit::Search) {
                            let p = lite_ui::field::search_parts(r, !self.search.is_empty());
                            self.search.click(&self.text, p.field, x, 13.5);
                        }
                        self.press(cx, Hit::Search);
                    }
                    Some(h) => self.press(cx, h),
                    None if y < top::H => cx.begin_move(id),
                    None => {}
                }
            }
            Pointer::Scroll { dy } => {
                if self.viewer.is_some() || self.confirm.is_some() {
                    return;
                }
                let (x, y) = self.pointer;
                if inside(self.body(), x, y) && self.scroll.by(dy) {
                    self.mark_scrolled(cx);
                }
            }
            _ => {}
        }
    }

    fn key(&mut self, cx: &mut Cx<Self>, k: Key) {
        if let Some(took) = self.tags.key(k) {
            self.tags_did(cx, took);
            return;
        }
        if self.confirm.is_some() {
            match k.code {
                keys::code::ESC => self.press(cx, Hit::ConfirmCancel),
                keys::code::ENTER => self.press(cx, Hit::ConfirmOk),
                _ => {}
            }
            return;
        }
        if self.viewer.is_some() {
            match k.code {
                keys::code::ESC => self.press(cx, Hit::ViewerClose),
                keys::code::LEFT => self.press(cx, Hit::ViewerPrev),
                keys::code::RIGHT => self.press(cx, Hit::ViewerNext),
                _ => {}
            }
            return;
        }
        if k.ctrl && matches!(k.letter, Some('f' | 'F')) {
            self.search.focused = true;
            cx.mark(self.id);
            return;
        }
        if self.search.focused {
            if k.code == keys::code::ESC {
                self.search.focused = false;
                if !self.search.is_empty() {
                    self.search.set("");
                    self.run_search(cx);
                }
                cx.mark(self.id);
                return;
            }
            match self.search.key(k) {
                FieldEvent::Changed => self.run_search(cx),
                FieldEvent::Moved => cx.mark_area(self.id, self.top.area()),
                FieldEvent::Submit => {
                    self.search.focused = false;
                    cx.mark(self.id);
                }
                FieldEvent::Ignored => {}
            }
            return;
        }
        let body = self.body();
        match k.code {
            keys::code::ESC | keys::code::BACKSPACE => self.back(cx),
            keys::code::PAGE_DOWN => {
                if self.scroll.by(body.3 * 0.8) {
                    self.mark_scrolled(cx);
                }
            }
            keys::code::PAGE_UP => {
                if self.scroll.by(-body.3 * 0.8) {
                    self.mark_scrolled(cx);
                }
            }
            keys::code::DOWN => {
                if self.scroll.by(48.0) {
                    self.mark_scrolled(cx);
                }
            }
            keys::code::UP => {
                if self.scroll.by(-48.0) {
                    self.mark_scrolled(cx);
                }
            }
            _ => {
                // Typing anywhere starts a search.
                if let Some(c) = k.ch.filter(|c| !c.is_control() && !k.ctrl && !k.alt) {
                    self.search.focused = true;
                    self.search.insert(&c.to_string());
                    self.run_search(cx);
                }
            }
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        if self.images.as_mut().is_some_and(images::Images::due) {
            cx.mark(self.id);
        }
        let now = Instant::now();
        let tint = self.wanted_tint();
        if self.tint != Some(tint) {
            self.tint = Some(tint);
            cx.set_tint(self.id, Some(tint));
        }
        if self.tab == UPDATES && now.duration_since(self.packages_seen.1) >= PACKAGES_EVERY {
            let stamp = lite_sys::packages::changed();
            if stamp != self.packages_seen.0 && self.packages_seen.0 != 0 {
                self.worker.send(Cmd::Reload);
            }
            self.packages_seen = (stamp, now);
        }
        if let Some(r) = self.tags.tick(&self.text, (self.w, self.h)) {
            cx.mark_area(self.id, r);
        }
        let running = self.fx.running();
        self.fx_running = !running.is_empty();
        for h in running {
            if let Some(r) = self.rect_of(h) {
                cx.mark_area(self.id, inflate(r, 5.0));
            }
        }
        if self.toast.expire(now) {
            if let Some(r) = self.toast.rect {
                cx.mark_area(self.id, inflate(r, 14.0));
            }
        }
        self.mark_scrolled(cx);
        // The spinner of an operation whose progress is unknown.
        if self.op.as_ref().is_some_and(|o| o.progress.percent.is_none()) {
            if let Some(r) = self.rect_of(Hit::Cancel) {
                cx.mark_area(self.id, (0.0, r.1 - 40.0, self.w, r.3 + 80.0));
            }
        }
    }

    fn animating(&self, _id: Id) -> bool {
        self.fx_running || self.tags.animating() || self.scroll.running() || self.op.as_ref().is_some_and(|o| o.progress.percent.is_none())
    }

    fn wake_in(&self) -> Option<Duration> {
        let toast = self.toast.deadline().map(|t| t.saturating_duration_since(Instant::now()));
        // On the updates page, a terminal may be updating beside it.
        let packages = (self.tab == UPDATES).then_some(PACKAGES_EVERY);
        toast.into_iter().chain(self.tags.wake_in()).chain(packages).chain(self.images.as_ref().and_then(images::Images::retry_in)).min()
    }

    fn fds(&self) -> Vec<BorrowedFd<'_>> {
        let mut v = vec![self.worker.fd()];
        if let Some(im) = &self.images {
            v.push(im.fd());
        }
        if let Some(b) = &self.backs {
            v.push(b.fd());
        }
        v
    }

    fn fd_ready(&mut self, cx: &mut Cx<Self>, index: usize) {
        if index == 0 {
            for e in self.worker.events() {
                self.event(cx, e);
            }
        } else if index == 1 && self.images.is_some() {
            let before = self.images.as_ref().map_or(0, images::Images::recovered);
            if self.images.as_mut().is_some_and(|im| im.take()) {
                // The network is back: the heads that failed without it too.
                if self.images.as_ref().map_or(0, images::Images::recovered) != before {
                    if let Some(b) = &mut self.backs {
                        b.retry();
                    }
                }
                let gone = |i: usize| self.index.as_ref().zip(self.images.as_ref()).is_some_and(|(ix, im)| im.failed(&ix.entries[i].icon));
                if self.page() == Page::Home && self.about.entry.is_some_and(gone) {
                    self.about = About::default();
                }
                cx.mark(self.id);
            }
        } else if self.backs.as_mut().is_some_and(Backdrops::take) {
            cx.mark(self.id);
        }
    }
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some(lite_mcp::FLAG) {
        std::process::exit(mcp::run());
    }
    let started = Instant::now();
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Run by lite-notifications: is there anything to update? (no window)
    if args.first().map(String::as_str) == Some("--check-updates") {
        i18n::load(APP, include_str!("../i18n/en.json"));
        std::process::exit(check::run());
    }
    let msg = match args.first().map(String::as_str) {
        Some("search") => format!("search {}", args[1..].join(" ")),
        Some("app") => format!("app {}", args.get(1).cloned().unwrap_or_default()),
        Some("updates") => "updates".into(),
        Some("installed") => "installed".into(),
        _ => String::new(),
    };
    if app::send(APP, if msg.is_empty() { "show" } else { &msg }) {
        return;
    }
    lite_core::theme::init();
    i18n::load(APP, include_str!("../i18n/en.json"));
    let Some(worker) = Worker::start() else {
        eprintln!("{APP}: cannot start the worker thread");
        std::process::exit(1);
    };
    let pinned = lite_core::settings::Settings::load().pinned.into_iter().collect();
    app::run(APP, |cx: &mut Cx<Store>| {
        let id = cx.open_window(window_spec());
        cx.set_window_controls(id, Some(top::CY));
        cx.set_tint(id, Some(view::OWN));
        let mut s = Store {
            id,
            w: 960.0,
            h: 640.0,
            text: Text::new(),
            worker,
            images: images::Images::new(),
            index: None,
            picks: None,
            backend: None,
            machine: None,
            installed: HashMap::new(),
            updates: Vec::new(),
            packages_seen: (lite_sys::packages::changed(), Instant::now()),
            repo: None,
            found: (String::new(), Vec::new()),
            details: HashMap::new(),
            launch_ids: Default::default(),
            tab: EXPLORE,
            stacks: Default::default(),
            search: TextField::new(""),
            top: Top::default(),
            barred: false,
            head: Head::default(),
            page_title: PageTitle::default(),
            backs: Backdrops::new().ok(),
            about: About::default(),
            tint: None,
            results: Vec::new(),
            op: None,
            toast: feedback::Toast::default(),
            confirm: None,
            viewer: None,
            hits: Vec::new(),
            fx: Fades::default(),
            fx_running: false,
            scroll: Scroll::default(),
            compact: false,
            pinned,
            tags: Pinned::new(APP, true),
            empty: feedback::Empty::default(),
            desc_lines: Vec::new(),
            spin_from: Instant::now(),
            started,
            first_frame: false,
            pointer: (0.0, 0.0),
        };
        if !msg.is_empty() {
            s.message(cx, &msg);
        }
        s
    });
}
