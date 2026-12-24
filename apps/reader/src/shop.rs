//! The Store page: free books from the sources the core knows (Project Gutenberg,
//! Standard Ebooks, arXiv and the OPDS catalogues the user adds).
//!
//! It opens on the sources, none of them chosen: nothing goes to the network before one
//! is. A source shows its lists or its catalogue's parts and its books as cards; a press
//! downloads a book into `~/Books`, adds it to the library and opens it. Requests,
//! downloads and covers run on two worker threads.

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::OnceLock;

use lite_compat::Db;
use lite_reader_core::discover::{self, arxiv, gutenberg, opds::NavLink, store as shelf, Item as Offer, Query, Results};
use lite_reader_core::store::BookRow;
use lite_ui::app::Cx;
use lite_ui::button::{Button, ButtonKind, IconButton};
use lite_ui::canvas::Canvas;
use lite_ui::dialog::Form;
use lite_ui::field::TextField;
use lite_ui::media::{self, Card, Shape};
use lite_ui::menu::{ContextMenu, Entry, Item};
use lite_ui::scroll::Scroll;
use lite_ui::text::baseline;
use lite_ui::tiny_skia::Pixmap;
use lite_ui::button::PILL_H;
use lite_ui::{data as ldata, feedback, i18n, icon, overlaps, parts, theme, top, Weight, R};

use crate::data::{self, USER};
use crate::pictures::{self, Lru};
use crate::view::{grid_of, PAGE_TOP, TITLE_H};
use crate::worker::{Reply, Worker};
use crate::{cmd, t, Dialog, Hit, MenuFor, Reader, APP};

const TILE_H: f32 = 72.0;
const NOTE_H: f32 = 26.0;

/// Where books come from.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Source {
    Gutenberg,
    Standard,
    Arxiv,
    Catalog(String),
}

pub enum Job {
    Browse { gen: u64, q: Box<Query> },
    Get { id: String },
    AddCatalog { url: String, name: String, user: String, password: String },
}

pub enum Answer {
    Page { gen: u64, result: Result<Box<Results>, String> },
    Progress { id: String, frac: f32 },
    Got { id: String, result: Result<Box<BookRow>, String> },
    Added(Result<String, String>),
}

/// A cover at its size on screen: address, catalogue, width, height, corner radius.
type CoverKey = (String, Option<String>, u32, u32, u32);

/// The runtime both workers' requests run in, on a thread of its own from the first one
/// on. One for both: the connections kept open are shared, and one opened in a runtime
/// that nobody drives any more never answers.
fn runtime() -> Option<tokio::runtime::Handle> {
    static RT: OnceLock<Option<tokio::runtime::Handle>> = OnceLock::new();
    RT.get_or_init(|| {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().ok()?;
        let handle = rt.handle().clone();
        std::thread::Builder::new().name("reader-net".into()).spawn(move || rt.block_on(std::future::pending::<()>())).ok()?;
        Some(handle)
    })
    .clone()
}

/// A worker's own connection to the library, made with its first request.
#[derive(Default)]
struct Net {
    db: OnceCell<Option<Db>>,
}

impl Net {
    fn run<T>(&self, f: impl AsyncFnOnce(&Db) -> Result<T, String>) -> Result<T, String> {
        let db = self.db.get_or_init(|| data::open_db().ok()).as_ref().ok_or("no store")?;
        runtime().ok_or("no runtime")?.block_on(f(db))
    }
}

fn work(net: &mut Net, job: Job, reply: &Reply<Answer>) {
    match job {
        Job::Browse { gen, q } => {
            let result = net.run(async |db| discover::browse(db, USER, &q).await.map(Box::new).map_err(|e| e.to_string()));
            reply.send(Answer::Page { gen, result });
        }
        Job::Get { id } => {
            let last = AtomicU32::new(u32::MAX);
            let progress = |done: u64, total: Option<u64>| {
                let pct = total.filter(|t| *t > 0).map_or(0, |t| (done * 100 / t).min(100) as u32);
                if last.swap(pct, Ordering::Relaxed) != pct {
                    reply.send(Answer::Progress { id: id.clone(), frac: pct as f32 / 100.0 });
                }
            };
            let home = data::home();
            let result = net.run(async |db| {
                match id.strip_prefix("arxiv:") {
                    Some(paper) => arxiv::save(db, USER, &home, paper, false, &|_| {}, &progress).await,
                    None => {
                        let target = discover::resolve_target(db, USER, Some(&id), None).await.map_err(|e| e.to_string())?;
                        discover::download(db, USER, &home, target, &progress).await
                    }
                }
                .map(|(row, _)| Box::new(row))
                .map_err(|e| e.to_string())
            });
            reply.send(Answer::Got { id, result });
        }
        Job::AddCatalog { url, name, user, password } => {
            let result = net.run(async |db| discover::add_catalog(db, USER, &url, &name, &user, &password).await.map(|c| c.id).map_err(|e| e.to_string()));
            reply.send(Answer::Added(result));
        }
    }
}

fn cover(net: &mut Net, k: CoverKey, reply: &Reply<(CoverKey, Option<Pixmap>)>) {
    let bytes = net.run(async |db| discover::cover(db, USER, &k.0, k.1.as_deref()).await.map_err(|e| e.to_string()));
    let pm = bytes.ok().and_then(|(b, _)| pictures::decode(&b, k.2.max(k.3) * 2)).and_then(|img| pictures::cover_fit(&img, k.2, k.3)).map(|mut p| {
        lite_ui::canvas::round_corners(&mut p, k.4 as f32);
        p
    });
    reply.send((k, pm));
}

pub struct Shop {
    pub jobs: Worker<Job, Answer>,
    pub covers: Worker<CoverKey, (CoverKey, Option<Pixmap>)>,
    pics: Lru<CoverKey>,
    asked: HashSet<CoverKey>,
    pub catalogs: Vec<shelf::Catalog>,
    /// The source that is open; none until the user chooses one.
    pub source: Option<Source>,
    pub query: TextField,
    /// Gutenberg's list or arXiv's category shown.
    list: String,
    /// Books in the user's language first, or in all of them.
    all_languages: bool,
    /// The parts of a catalogue opened on the way here: address and title.
    trail: Vec<(String, String)>,
    gen: u64,
    pub loading: bool,
    failed: bool,
    page: Option<Results>,
    /// What is in the library already, by source and id.
    have: HashMap<(String, String), String>,
    /// Downloads under way and how far they are.
    busy: HashMap<String, f32>,
    pub scroll: Scroll,
    lay: Lay,
}

/// Where the page's parts are, from its top.
#[derive(Default)]
struct Lay {
    title_y: f32,
    view: Option<R>,
    note: Option<(f32, String)>,
    tiles: Vec<R>,
    navs: Vec<R>,
    cards: Vec<R>,
    empty: R,
    more: Option<R>,
}

impl Shop {
    pub fn new() -> Shop {
        Shop {
            jobs: Worker::spawn("reader-store", Net::default, work),
            covers: Worker::spawn("reader-covers", Net::default, cover),
            pics: Lru::new(if lite_ui::machine::is_slow() { 4 << 20 } else { 8 << 20 }),
            asked: HashSet::new(),
            catalogs: Vec::new(),
            source: None,
            query: TextField::new(""),
            list: String::new(),
            all_languages: false,
            trail: Vec::new(),
            gen: 0,
            loading: false,
            failed: false,
            page: None,
            have: HashMap::new(),
            busy: HashMap::new(),
            scroll: Scroll::default(),
            lay: Lay::default(),
        }
    }

    /// Something the user waits for.
    pub fn waiting(&self) -> bool {
        self.loading
    }

    fn sources(&self) -> Vec<Source> {
        let own = self.catalogs.iter().map(|c| Source::Catalog(c.id.clone()));
        [Source::Gutenberg, Source::Standard, Source::Arxiv].into_iter().chain(own).collect()
    }

    fn catalog(&self, s: &Source) -> Option<&shelf::Catalog> {
        let Source::Catalog(id) = s else { return None };
        self.catalogs.iter().find(|c| c.id == *id)
    }

    fn name(&self, s: &Source) -> String {
        match s {
            Source::Gutenberg => t("plugin.reader.discover.source.gutenberg").into(),
            Source::Standard => t("plugin.reader.discover.source.standard").into(),
            Source::Arxiv => "arXiv".into(),
            Source::Catalog(_) => self.catalog(s).map(|c| c.title.clone()).unwrap_or_default(),
        }
    }

    fn about(&self, s: &Source) -> String {
        match s {
            Source::Gutenberg => t("plugin.reader.discover.legal").into(),
            Source::Standard => t("plugin.reader.discover.standardNote").into(),
            Source::Arxiv => t("plugin.reader.arxiv.legal").into(),
            Source::Catalog(_) => self.catalog(s).map(|c| c.url.clone()).unwrap_or_default(),
        }
    }

    /// What the page is called.
    pub fn title(&self) -> String {
        match (&self.source, self.trail.last()) {
            (Some(_), Some((_, title))) => title.clone(),
            (Some(s), None) => {
                let name = self.name(s);
                match self.list_name() {
                    Some(l) if self.query.text().trim().is_empty() => format!("{name} · {l}"),
                    _ => name,
                }
            }
            (None, _) => t("plugin.reader.discover.title").into(),
        }
    }

    fn list_name(&self) -> Option<String> {
        match self.source {
            Some(Source::Gutenberg) => Some(list_label(if self.list.is_empty() { "popular" } else { &self.list })),
            Some(Source::Arxiv) if !self.list.is_empty() => Some(category_label(&self.list)),
            _ => None,
        }
    }

    pub fn searchable(&self) -> bool {
        self.source.is_some()
    }

    fn cover(&mut self, o: &Offer, w: u32, h: u32, r: u32) -> Option<Rc<Pixmap>> {
        let k = (o.cover.clone()?, o.catalog_id.clone(), w, h, r);
        if let Some(p) = self.pics.get(&k) {
            return Some(p);
        }
        if self.asked.insert(k.clone()) {
            self.covers.send(k);
        }
        None
    }

    /// The cover of a book (a paper) that has none, in the hue of its title.
    fn blank(&mut self, o: &Offer, w: u32, h: u32, r: u32) -> Option<Rc<Pixmap>> {
        let k = (o.id.clone(), None, w, h, r);
        if let Some(p) = self.pics.get(&k) {
            return Some(p);
        }
        self.pics.put(k.clone(), crate::widget::placeholder(crate::widget::hue_for(&o.title) as f32, w, h, r as f32)?);
        self.pics.get(&k)
    }

    /// Covers that came: whether there is something new to draw.
    pub fn take_covers(&mut self) -> bool {
        let mut any = false;
        for (k, pm) in self.covers.take() {
            if let Some(p) = pm {
                self.asked.remove(&k);
                self.pics.put(k, p);
                any = true;
            }
        }
        any
    }
}

/// The language's own name for itself, inside a sentence.
fn language_name(code: &'static str) -> &'static str {
    const NAMES: [(&str, &str); 26] = [
        ("bg", "български"), ("cs", "čeština"), ("da", "dansk"), ("de", "Deutsch"), ("el", "ελληνικά"), ("en", "English"), ("es", "español"),
        ("et", "eesti"), ("fi", "suomi"), ("fr", "français"), ("ga", "Gaeilge"), ("hr", "hrvatski"), ("hu", "magyar"), ("it", "italiano"),
        ("lt", "lietuvių"), ("lv", "latviešu"), ("mt", "Malti"), ("nl", "Nederlands"), ("pl", "polski"), ("pt", "português"), ("ro", "română"),
        ("ru", "русский"), ("sk", "slovenčina"), ("sl", "slovenščina"), ("sv", "svenska"), ("uk", "українська"),
    ];
    NAMES.iter().find(|n| n.0 == code).map_or(code, |n| n.1)
}

fn list_label(id: &str) -> String {
    let key = match id {
        "fiction" => "plugin.reader.discover.list.fiction",
        "poetry" => "plugin.reader.discover.list.poetry",
        "children" => "plugin.reader.discover.list.children",
        "adventure" => "plugin.reader.discover.list.adventure",
        "mystery" => "plugin.reader.discover.list.mystery",
        "scifi" => "plugin.reader.discover.list.scifi",
        "drama" => "plugin.reader.discover.list.drama",
        "philosophy" => "plugin.reader.discover.list.philosophy",
        "history" => "plugin.reader.discover.list.history",
        _ => "plugin.reader.discover.list.popular",
    };
    t(key).to_string()
}

fn category_label(code: &str) -> String {
    let key = format!("plugin.reader.arxiv.cat.{}", code.replace(['.', '-'], "_"));
    let shown = i18n::tf(&key, &[]);
    if shown == key { code.to_string() } else { shown }
}

impl Reader {
    /// The Store was opened: its sources, the user's catalogues with them.
    pub fn open_shop(&mut self) {
        self.shop.catalogs = shelf::list(&self.db, USER).unwrap_or_default();
        self.shop.have = shelf::downloaded_map(&self.db, USER).unwrap_or_default();
    }

    pub fn shop_source(&mut self, cx: &mut Cx<Self>, i: usize) {
        let Some(s) = self.shop.sources().into_iter().nth(i) else { return };
        self.shop.source = Some(s);
        self.shop.list.clear();
        self.shop.trail.clear();
        self.shop.query.set("");
        self.shop_browse(cx);
    }

    /// Asks the open source for its first page.
    pub fn shop_browse(&mut self, cx: &mut Cx<Self>) {
        let s = &mut self.shop;
        s.page = None;
        s.scroll.reset();
        s.asked.clear();
        self.shop_ask(1, None);
        self.relayout(cx);
    }

    fn shop_ask(&mut self, page: u32, url: Option<String>) {
        let s = &mut self.shop;
        let Some(source) = &s.source else { return };
        s.gen += 1;
        s.loading = true;
        s.failed = false;
        let lang = if s.all_languages { String::new() } else { discover::lang_code(i18n::language()) };
        let (name, catalog) = match source {
            Source::Gutenberg => ("gutenberg", None),
            Source::Standard => ("standard", None),
            Source::Arxiv => ("arxiv", None),
            Source::Catalog(id) => ("catalog", Some(id.clone())),
        };
        let arxiv = *source == Source::Arxiv;
        let q = Query {
            source: name.into(),
            catalog,
            list: Some(s.list.clone()).filter(|l| !l.is_empty() && !arxiv),
            query: s.query.text().trim().to_string(),
            lang,
            page,
            url: url.or_else(|| s.trail.last().map(|l| l.0.clone())),
            category: Some(s.list.clone()).filter(|l| !l.is_empty() && arxiv),
            ..Query::default()
        };
        // Only the last page asked for is still wanted.
        s.jobs.retain(|j| !matches!(j, Job::Browse { .. }));
        s.jobs.urgent(Job::Browse { gen: s.gen, q: Box::new(q) });
    }

    pub fn shop_more(&mut self, cx: &mut Cx<Self>) {
        let Some(p) = self.shop.page.as_ref().filter(|_| !self.shop.loading) else { return };
        let (page, url) = (p.next_page, p.next_url.clone());
        if page.is_some() || url.is_some() {
            self.shop_ask(page.unwrap_or(1), url);
            self.relayout(cx);
        }
    }

    pub fn shop_nav(&mut self, cx: &mut Cx<Self>, i: usize) {
        let Some(n) = self.shop.page.as_ref().and_then(|p| p.navigation.get(i)) else { return };
        self.shop.trail.push((n.url.clone(), n.title.clone()));
        self.shop.query.set("");
        self.shop_browse(cx);
    }

    /// One step back in the Store. False when it shows its sources already.
    pub fn shop_back(&mut self, cx: &mut Cx<Self>) -> bool {
        if self.shop.source.is_none() {
            return false;
        }
        self.shop.gen += 1;
        self.shop.loading = false;
        if !self.shop.query.is_empty() {
            self.shop.query.set("");
            self.shop.query.focused = false;
            self.shop_browse(cx);
        } else if self.shop.trail.pop().is_some() {
            self.shop_browse(cx);
        } else {
            self.shop.source = None;
            self.shop.page = None;
            self.shop.scroll.reset();
            self.relayout(cx);
        }
        true
    }

    /// Opens a book of the list when the library has it, downloads it otherwise.
    pub fn shop_get(&mut self, cx: &mut Cx<Self>, i: usize) {
        let Some(o) = self.shop.page.as_ref().and_then(|p| p.items.get(i)) else { return };
        if self.shop.busy.contains_key(&o.id) {
            return;
        }
        if let Some(book) = self.shop.have.get(&(o.source_key(), o.source_ref())).cloned() {
            return self.open_id(cx, &book, None);
        }
        if o.download.is_none() && o.subsection.is_none() && o.arxiv.is_none() {
            return self.toast(cx, t("plugin.reader.discover.noDownload").to_string(), true);
        }
        let id = o.id.clone();
        self.shop.busy.insert(id.clone(), 0.0);
        self.shop.jobs.send(Job::Get { id });
        cx.mark(self.id);
    }

    /// Asks for a catalogue of the user's own.
    pub fn shop_ask_catalog(&mut self, cx: &mut Cx<Self>) {
        let mut f = Form::new(t("plugin.reader.discover.catalog.add"), t("plugin.reader.discover.catalog.addShort"), t("plugin.reader.prompt.cancel"))
            .text(t("plugin.reader.discover.catalog.url"), "", "")
            .text(t("plugin.reader.discover.catalog.name"), "", "")
            .text(t("plugin.reader.discover.catalog.user"), "", "")
            .password(t("plugin.reader.discover.catalog.password"), t("plugin.reader.discover.catalog.passwordHint"));
        f.layout(&self.text, self.w, self.h);
        self.dialog = Some(Dialog::Catalog(Box::new(f)));
        cx.mark(self.id);
    }

    /// The form was filled in: the address is asked whether it is a catalogue.
    pub fn shop_add_catalog(&mut self, f: &Form) {
        let v = |i: usize| f.value(i).trim().to_string();
        if !v(0).is_empty() {
            self.shop.loading = true;
            self.shop.jobs.send(Job::AddCatalog { url: v(0), name: v(1), user: v(2), password: f.value(3).to_string() });
        }
    }

    pub fn shop_remove_catalog(&mut self, cx: &mut Cx<Self>, id: &str) {
        if shelf::remove(&self.db, USER, id).is_err() {
            self.toast(cx, t("plugin.reader.toast.failed").to_string(), true);
        }
        self.open_shop();
        self.relayout(cx);
    }

    pub fn shop_answers(&mut self, cx: &mut Cx<Self>) {
        for a in self.shop.jobs.take() {
            match a {
                Answer::Page { gen, result } if gen == self.shop.gen => {
                    self.shop.loading = false;
                    match result {
                        Ok(mut r) => {
                            if let Some(p) = self.shop.page.take() {
                                // The next page goes after what is there.
                                let mut items = p.items;
                                items.append(&mut r.items);
                                r.items = items;
                            }
                            self.shop.page = Some(*r);
                        }
                        Err(e) => {
                            eprintln!("{APP}: store: {e}");
                            self.shop.failed = self.shop.page.is_none();
                            if !self.shop.failed {
                                self.toast(cx, t("plugin.reader.discover.error.title").to_string(), true);
                            }
                        }
                    }
                }
                Answer::Page { .. } => continue,
                Answer::Progress { id, frac } => {
                    if let Some(f) = self.shop.busy.get_mut(&id) {
                        *f = frac;
                    }
                    if self.in_shop() {
                        cx.mark(self.id);
                    }
                    continue;
                }
                Answer::Got { id, result } => {
                    self.shop.busy.remove(&id);
                    match result {
                        Ok(b) => {
                            self.shop.have = shelf::downloaded_map(&self.db, USER).unwrap_or_default();
                            data::notify_widgets();
                            if self.in_shop() {
                                self.open_row(cx, *b, None);
                            } else {
                                self.toast(cx, t("plugin.reader.discover.done").to_string(), false);
                                if self.open.is_none() {
                                    self.load_library(cx);
                                }
                            }
                        }
                        Err(e) => {
                            eprintln!("{APP}: download: {e}");
                            self.toast(cx, t("plugin.reader.discover.error.download").to_string(), true);
                        }
                    }
                }
                Answer::Added(r) => {
                    self.shop.loading = false;
                    self.open_shop();
                    match r {
                        Ok(id) => {
                            let at = self.shop.sources().iter().position(|s| *s == Source::Catalog(id.clone()));
                            if let Some(i) = at.filter(|_| self.in_shop()) {
                                self.shop_source(cx, i);
                            }
                        }
                        Err(e) => {
                            eprintln!("{APP}: catalogue: {e}");
                            self.toast(cx, t("plugin.reader.discover.catalog.failed").to_string(), true);
                        }
                    }
                }
            }
            if self.in_shop() {
                self.relayout(cx);
            }
        }
    }

    /// Whether the Store is on screen.
    pub fn in_shop(&self) -> bool {
        self.open.is_none() && self.page == crate::Page::Store
    }

    // ---------- Menus ----------

    /// The lists of the open source: one menu, under the button beside the title.
    pub fn shop_view_menu(&self, anchor: R) -> Option<(ContextMenu, MenuFor)> {
        let s = &self.shop;
        let mut v: Vec<Entry> = Vec::new();
        match s.source {
            Some(Source::Gutenberg) => {
                v.extend(gutenberg::LISTS.iter().enumerate().map(|(i, (id, _))| Entry::Item(Item::new(cmd::LIST + i as u32, list_label(id), "ui/list").checked(*id == s.list || i == 0 && s.list.is_empty()))));
                v.push(Entry::Separator);
                v.push(Entry::Item(Item::new(cmd::LANGUAGES, t("plugin.reader.discover.allLanguages"), "ui/globe").checked(s.all_languages)));
            }
            Some(Source::Arxiv) => {
                v.push(Entry::Item(Item::new(cmd::LIST, t("plugin.reader.arxiv.anyCategory"), "ui/list").checked(s.list.is_empty())));
                v.extend(arxiv::CATEGORIES.iter().enumerate().map(|(i, (code, _))| Entry::Item(Item::new(cmd::LIST + 1 + i as u32, category_label(code), "ui/list").checked(*code == s.list))));
            }
            _ => return None,
        }
        Some((ContextMenu::open(&self.text, v, anchor, (self.w, self.h)), MenuFor::ShopView))
    }

    pub fn shop_view(&mut self, cx: &mut Cx<Self>, id: u32) {
        let s = &mut self.shop;
        if id == cmd::LANGUAGES {
            s.all_languages = !s.all_languages;
        } else {
            let i = (id - cmd::LIST) as usize;
            s.list = match s.source {
                Some(Source::Arxiv) => i.checked_sub(1).and_then(|i| arxiv::CATEGORIES.get(i)).map(|c| c.0).unwrap_or("").into(),
                _ => gutenberg::LISTS.get(i).map(|l| l.0).unwrap_or("").into(),
            };
            s.query.set("");
        }
        self.shop_browse(cx);
    }

    /// The menu of a book (a right click).
    pub fn shop_item_menu(&self, i: usize, at: (f32, f32)) -> Option<(ContextMenu, MenuFor)> {
        let o = self.shop.page.as_ref()?.items.get(i)?;
        let have = self.shop.have.contains_key(&(o.source_key(), o.source_ref()));
        let mut v = vec![Entry::Item(if have { Item::new(cmd::OPEN, t("plugin.reader.discover.open"), "ui/book") } else { Item::new(cmd::OPEN, t("plugin.reader.discover.download"), "ui/download") })];
        if o.page.is_some() {
            v.push(Entry::Item(Item::new(cmd::SHOW, t("plugin.reader.discover.page"), "ui/globe")));
        }
        if o.arxiv.is_some() {
            v.push(Entry::Item(Item::new(cmd::COPY, t("plugin.reader.arxiv.bibtex"), "ui/copy")));
        }
        Some((ContextMenu::at(&self.text, v, at.0, at.1, (self.w, self.h)), MenuFor::ShopItem(i)))
    }

    pub fn shop_item_do(&mut self, cx: &mut Cx<Self>, i: usize, id: u32) {
        let Some(o) = self.shop.page.as_ref().and_then(|p| p.items.get(i)) else { return };
        match id {
            cmd::SHOW => {
                if let Some(p) = o.page.clone() {
                    lite_core::open::later(p);
                }
            }
            cmd::COPY => {
                if let Some(b) = o.arxiv.as_ref().map(|a| a.bibtex.clone()) {
                    self.copy(cx, b);
                    self.toast(cx, t("plugin.reader.arxiv.bibtexCopied").to_string(), false);
                }
            }
            _ => self.shop_get(cx, i),
        }
    }

    /// The catalogue of source tile `i`, when it is the user's own.
    pub fn shop_catalog_at(&self, i: usize) -> Option<(String, String)> {
        let s = self.shop.sources().into_iter().nth(i)?;
        self.shop.catalog(&s).map(|c| (c.id.clone(), c.title.clone()))
    }

    // ---------- Layout ----------

    pub fn layout_shop(&mut self) {
        let body = self.lay.body;
        let pad = parts::page_pad(body.2);
        let room = body.2 - 2.0 * pad;
        let mut l = Lay { title_y: PAGE_TOP, ..Lay::default() };
        let mut y = PAGE_TOP + TITLE_H;
        let s = &self.shop;
        if s.source.is_none() {
            let cols = if body.2 >= 700.0 { 2 } else { 1 };
            let w = ((room - parts::TILE_GAP * (cols - 1) as f32) / cols as f32).floor();
            for i in 0..s.sources().len() {
                l.tiles.push((pad + (i % cols) as f32 * (w + parts::TILE_GAP), y + (i / cols) as f32 * (TILE_H + parts::TILE_GAP), w, TILE_H));
            }
            y += l.tiles.len().div_ceil(cols) as f32 * (TILE_H + parts::TILE_GAP) + 30.0;
        } else {
            if matches!(s.source, Some(Source::Gutenberg | Source::Arxiv)) {
                l.view = Some((body.2 - pad - 34.0, PAGE_TOP - 4.0, 34.0, 34.0));
            }
            let lang = || language_name(i18n::language());
            let note = match &s.page {
                Some(p) if p.lang_missing && !p.items.is_empty() => Some(i18n::tf("plugin.reader.discover.langMissing", &[("language", lang())])),
                Some(p) if p.english_added => Some(i18n::tf("plugin.reader.discover.englishAdded", &[("language", lang())])),
                _ => None,
            };
            if let Some(n) = note {
                l.note = Some((y - 10.0, n));
                y += NOTE_H - 10.0;
            }
            if let Some(p) = &s.page {
                for _ in &p.navigation {
                    l.navs.push((pad - parts::ROW_PAD, y, room + 2.0 * parts::ROW_PAD, parts::ROW_ONE));
                    y += parts::ROW_ONE + 2.0;
                }
                if !p.navigation.is_empty() {
                    y += 14.0;
                }
                let (cards, end) = grid_of(pad, room, y, p.items.len(), |_| true);
                l.cards = cards;
                y = end;
                if p.next_page.is_some() || p.next_url.is_some() {
                    let w = Button::new(t("plugin.reader.action.more"), ButtonKind::Secondary).width(&self.text);
                    l.more = Some((pad + (room - w) / 2.0, y + 14.0, w, PILL_H));
                    y += PILL_H + 24.0;
                }
            }
            let nothing = self.shop.failed || self.shop.page.as_ref().is_some_and(|p| p.items.is_empty() && p.navigation.is_empty());
            if nothing {
                let bw = body.2.min(460.0);
                let eh = self.empty.layout(&self.text, t(if self.shop.failed { "plugin.reader.discover.error.body" } else { "plugin.reader.discover.empty.body" }), bw);
                l.empty = ((body.2 - bw) / 2.0, (y + 24.0).max((body.3 - eh) / 2.0 - 20.0).round(), bw, eh);
                y = l.empty.1 + eh;
            }
            y += 30.0;
        }
        self.shop.lay = l;
        self.shop.scroll.layout(y, body.3);
    }

    /// What is under (x, y) of the Store.
    pub fn shop_hit(&self, x: f32, y: f32) -> Option<Hit> {
        let (l, y) = (&self.shop.lay, y + self.shop.scroll.offset());
        let on = |r: &R| lite_ui::inside(*r, x, y);
        let at = |v: &[R]| v.iter().position(on);
        if l.view.as_ref().is_some_and(on) {
            return Some(Hit::View);
        }
        if l.more.as_ref().is_some_and(on) {
            return Some(Hit::ShopMore);
        }
        at(&l.tiles).map(|i| Hit::ShopSource(i as u8)).or_else(|| at(&l.navs).map(|i| Hit::ShopNav(i as u16))).or_else(|| at(&l.cards).map(|i| Hit::ShopItem(i as u32)))
    }

    pub fn shop_rect(&self, h: Hit) -> Option<R> {
        let l = &self.shop.lay;
        let r = match h {
            Hit::View => l.view,
            Hit::ShopMore => l.more,
            Hit::ShopSource(i) => l.tiles.get(i as usize).copied(),
            Hit::ShopNav(i) => l.navs.get(i as usize).copied(),
            Hit::ShopItem(i) => l.cards.get(i as usize).copied(),
            _ => None,
        }?;
        Some((r.0, r.1 - self.shop.scroll.offset(), r.2, r.3))
    }

    // ---------- Painting ----------

    pub fn paint_shop(&mut self, cv: &mut Canvas) {
        let body = self.lay.body;
        self.shop.scroll.pane(cv, body);
        if !cv.visible(body.0, body.1, body.2, body.3) {
            return;
        }
        let th = theme::current();
        let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
        let off = self.shop.scroll.offset();
        lite_ui::head::tone_down(cv, (0.0, -off, body.2, 330.0));
        let pad = parts::page_pad(body.2);
        let title = self.shop.title();
        let Reader { shop, text, fx, empty, started, .. } = self;
        let l = std::mem::take(&mut shop.lay);
        let at = |r: R| (r.0, r.1 - off, r.2, r.3);
        let room = l.view.map_or(body.2 - pad, |v| v.0 - 10.0) - pad;
        media::heading(cv, text, pad, baseline(l.title_y - off, 24.0, media::HEADING), &title, room);
        if let Some(r) = l.view {
            IconButton::new("ui/filter").active(!shop.list.is_empty() || shop.all_languages).paint(cv, at(r), fx.get(Hit::View));
        }
        if let Some((y, n)) = &l.note {
            text.draw_fit(cv, n, pad, baseline(y - off, 20.0, parts::SMALL), parts::SMALL, Weight::Regular, muted, body.2 - 2.0 * pad);
        }
        for (i, (r, s)) in l.tiles.iter().zip(shop.sources()).enumerate() {
            let r = at(*r);
            parts::tile(cv, r);
            lite_ui::widgets::highlight(cv, r, th.round(15.0), 0.08, fx.get(Hit::ShopSource(i as u8)));
            icon::draw(cv, "ui/book", r.0 + parts::TILE_X + 11.0, r.1 + r.3 / 2.0, 22.0, fg);
            let x = r.0 + parts::TILE_X + 36.0;
            parts::row_text(cv, text, r, x, r.0 + r.2 - parts::TILE_X - x, &shop.name(&s), &shop.about(&s), false);
        }
        if let Some(p) = shop.page.take() {
            for (i, (r, n)) in l.navs.iter().zip(&p.navigation).enumerate() {
                let r = at(*r);
                if cv.visible(r.0, r.1, r.2, r.3) {
                    nav_row(cv, text, r, n, fx.get(Hit::ShopNav(i as u16)));
                }
            }
            let k = cv.scale();
            for (i, (r, o)) in l.cards.iter().zip(&p.items).enumerate() {
                let r = at(*r);
                // One screen more, so that the covers are there when they are scrolled to.
                if !overlaps(r, (body.0, body.1 - body.3 / 2.0, body.2, body.3 * 2.0)) {
                    continue;
                }
                let [w, h, corner] = [r.2, r.3, Shape::Tall.radius(r.2)].map(|v| (v * k).round() as u32);
                let art = if o.cover.is_none() { shop.blank(o, w, h, corner) } else { shop.cover(o, w, h, corner) };
                if !cv.visible(r.0, r.1 - 4.0, r.2, r.3 + 8.0) {
                    continue;
                }
                let busy = shop.busy.get(&o.id).copied();
                let sub = if busy.is_some() {
                    t("plugin.reader.discover.downloading").to_string()
                } else if shop.have.contains_key(&(o.source_key(), o.source_ref())) {
                    t("plugin.reader.discover.inLibrary").to_string()
                } else {
                    o.authors.join(", ")
                };
                Card { art: art.as_deref(), icon: "ui/book", title: &o.title, sub: &sub, shape: Shape::Tall, progress: busy.map_or(0.0, |f| f.max(0.02)), lifts: true, hover: fx.get(Hit::ShopItem(i as u32)), ..Card::default() }.paint(cv, text, r);
            }
            shop.page = Some(p);
        }
        if let Some(r) = l.more {
            Button::new(t("plugin.reader.action.more"), ButtonKind::Secondary).paint(cv, text, at(r), fx.get(Hit::ShopMore));
        }
        if l.empty.2 > 0.0 {
            let title = t(if shop.failed { "plugin.reader.discover.error.title" } else { "plugin.reader.discover.empty.title" });
            let body = t(if shop.failed { "plugin.reader.discover.error.body" } else { "plugin.reader.discover.empty.body" });
            empty.paint(cv, text, at(l.empty), crate::icons::app, title, body);
        } else if shop.loading && shop.page.is_none() {
            feedback::spinner(cv, body.2 / 2.0, body.3 / 2.0, 26.0, feedback::spinner_angle(started.elapsed()), th.color("palette.accent"));
        }
        shop.lay = l;
        let y0 = if self.was_barred { top::H } else { 0.0 };
        self.shop.scroll.paint_bar(cv, (body.0, y0, body.2, body.3 - y0));
    }
}

fn nav_row(cv: &mut Canvas, text: &mut lite_ui::Text, r: R, n: &NavLink, hover: f32) {
    let muted = theme::current().color("palette.muted");
    ldata::row_hover(cv, r, hover);
    icon::draw(cv, "ui/folder", r.0 + parts::ROW_PAD + 9.0, r.1 + r.3 / 2.0, 18.0, muted);
    let x = r.0 + parts::ROW_PAD + 30.0;
    parts::row_text(cv, text, r, x, r.0 + r.2 - parts::ROW_PAD - 24.0 - x, &n.title, "", false);
    icon::draw(cv, "ui/chevron-right", r.0 + r.2 - parts::ROW_PAD - 8.0, r.1 + r.3 / 2.0, 16.0, muted);
}
