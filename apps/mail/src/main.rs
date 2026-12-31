//! lite-mail: read and send mail from your own IMAP and SMTP accounts.
//!
//! Ported from LiteAura's Mail plugin: the same logic (the crate
//! lite-mail-core, detached from the plugin: accounts and their encrypted
//! passwords, provider presets, the long-lived IMAP session per account with
//! IDLE, the incremental sync with CONDSTORE, the SQLite cache with its
//! full-text index, threads, drafts, replies and forwards, SMTP) and the same
//! translations (`i18n/`, read with `lite_ui::i18n`).
//!
//! The window is lite-ui's: the top with the search, the list filters (unread
//! only, starred only, conversations), Sync, Mail accounts and New message; the
//! side column with the account's menu, its folders with their unread counts
//! and Starred under the Inbox; the message list as the page; and, while a
//! message is open, the message (see `reader`) with the list beside it, or in
//! its place in a window without room for both. At 700 px and under the panes
//! are a stack: the folders are the floor, the list and the message slide over it.
//!
//! Nothing runs while idle on the UI thread: the network work runs on the
//! mail worker (`service`); the account sessions watch INBOX with IMAP IDLE
//! and the window reloads from the cache when the worker says it changed.
//!
//! Keyboard: j and k (or Down and Up) the next or previous message, Enter
//! opens the first, r reply, a reply all, f forward, s star, u mark unread, e
//! archive, Delete delete, c or n new message, / search, Ctrl+R sync, Escape
//! closes what is open.

mod accounts;
mod body;
mod compose;
mod contacts;
mod face;
mod icons;
mod images;
mod list;
mod mcp;
mod model;
mod notify;
mod rail;
mod reader;
mod service;
mod widget;

use std::os::fd::BorrowedFd;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use lite_compat::Db;
use lite_mail_core::cache::{self, Filter, Folder};
use lite_mail_core::compose::Mode;
use lite_mail_core::markup::{self, AddressBook};
use lite_mail_core::{api, crypto, drafts, mail, sync, MIGRATIONS};
use lite_ui::anim::Fades;
use lite_ui::app::{self, App, Cx, Id, Pointer, WindowSpec, BTN_LEFT, BTN_RIGHT};
use lite_ui::button::ButtonKind;
use lite_ui::canvas::fill_rect;
use lite_ui::clipboard::Clipboard;
use lite_ui::compact::Action;
use lite_ui::dialog::{Confirm, DialogEvent, Prompt};
use lite_ui::feedback::{Empty, Toast};
use lite_ui::field::{self, FieldEvent, TextField};
use lite_ui::filechooser::{Event as ChooserEvent, FileChooser, Options};
use lite_ui::geom::inflate;
use lite_ui::keys::code;
use lite_ui::menu::{Click, ContextMenu, Entry, Item as MenuItem};
use lite_ui::panes::{self, Frame, PaneStack};
use lite_ui::parts;
use lite_ui::scroll::Scroll;
use lite_ui::tint::Tint;
use lite_ui::top::{self, Fill, Mini, Top};
use lite_ui::{chrome, i18n, inside, theme, Canvas, Key, Text, Weight, R};
use serde_json::{json, Value as Json};

use accounts::{AccountForm, FEvent, MEvent, Manager, SEvent, Signature};
use compose::{CEvent, Compose, Prefill};
use model::{AccountInfo, Roles, Row};
use service::{Action as SvcAction, Service, Tag};

pub const APP: &str = "lite-mail";
/// The one user of a Lite desktop, where LiteAura's code takes a user id.
pub const USER: &str = "local";

/// The app's own tint.
const OWN: Tint = Tint::new(250.0, 0.06);
/// The list beside an open message, and the least window with both.
const LIST_W: f32 = 330.0;
const LIST_W_LOW: f32 = 290.0;
const THREE: f32 = 960.0;
/// Typing in the search waits this long before the list follows (LiteAura: 300 ms).
const SEARCH_DELAY: Duration = Duration::from_millis(300);
/// Where the setup form starts below the setup page's top.
const SETUP_FORM_Y: f32 = 140.0;

/// The form's top: lower with larger text, for the lines above it.
fn setup_form_y() -> f32 {
    SETUP_FORM_Y + 3.0 * (lite_ui::theme::line(18.0) - 18.0)
}


#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Pane {
    Rail,
    List,
    Reader,
}

/// A command of a bar.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Act {
    New,
    Unread,
    Starred,
    Threads,
    Sync,
    Accounts,
    Reply,
    Forward,
    Archive,
    Delete,
    Star,
    More,
    Close,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Hit {
    Search,
    SearchClear,
    AccountMenu,
    Act(Act),
    More,
    MoreRow(u8),
    /// Row `n` of the rail.
    Folder(u16),
    /// Message `n` of the list.
    Row(u32),
    Back(Pane),
    /// The message's text (a link may be under the press).
    Body,
    ShowRemote,
    TrustSender,
    /// Attachment `n`: open it (true) or save it to Downloads.
    Attachment(u16, bool),
    /// Message `n` of the conversation under the open one.
    ThreadItem(u16),
    /// The onboarding form (inline, while no account is verified).
    Setup,
    Dlg(u8),
}

/// Where the keyboard goes in the window itself (the cards take it first).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Focus {
    None,
    Search,
}

/// What an open context menu is about.
#[derive(Clone, Debug)]
pub enum CtxFor {
    Accounts,
    Message,
    Row(usize),
    Window,
}

/// What a confirmation is for.
#[derive(Clone, Debug)]
pub enum ConfirmFor {
    Delete(String, String),
    Discard,
    RemoveAccount(String),
}

/// What a link prompt is for.
#[derive(Clone, Copy, Debug)]
pub enum PromptFor {
    ComposeLink,
    SignatureLink,
}

/// Context menu commands.
mod cm {
    pub const MANAGE: u32 = 1;
    pub const NEW: u32 = 2;
    pub const SYNC: u32 = 3;
    pub const MARK_ALL: u32 = 4;
    pub const REPLY: u32 = 5;
    pub const REPLY_ALL: u32 = 6;
    pub const STAR: u32 = 8;
    pub const UNREAD: u32 = 9;
    pub const ARCHIVE: u32 = 10;
    pub const DELETE: u32 = 11;
    pub const ACCOUNT: u32 = 100;
    pub const MOVE: u32 = 1000;
}

/// Window geometry, computed in `layout`.
#[derive(Default)]
pub struct Lay {
    pub account: R,
    pub search: R,
    pub rail: R,
    pub list: R,
    pub list_body: R,
    pub reader: R,
    /// The folders and the line under them, in the rail.
    pub folders: R,
    pub status: R,
    /// The onboarding page (no verified account).
    pub setup: R,
    pub stacked: bool,
    /// The reader takes room (a message is open, or the panes are stacked).
    pub with_reader: bool,
}

/// The window's own settings (LiteAura keeps them in the browser).
#[derive(Default)]
pub struct Prefs {
    pub account: String,
    pub threads: bool,
    /// Senders whose pictures load without asking.
    pub trusted: Vec<String>,
}

pub struct Mail {
    pub id: Id,
    pub w: f32,
    pub h: f32,
    pub text: Text,
    /// The window's connection (reads of the cache).
    pub db: Db,
    pub svc: Service,
    pub accounts: Vec<AccountInfo>,
    pub account: Option<String>,
    pub configured: bool,
    pub folders: Vec<Folder>,
    pub roles: Roles,
    pub starred: i64,
    pub folder: String,
    pub rows: Vec<Row>,
    pub total: i64,
    pub filter: Filter,
    pub threads: bool,
    pub query: String,
    pub search: TextField,
    pub search_due: Option<Instant>,
    pub selected: Option<(String, String)>,
    pub open: Option<reader::Open>,
    pub open_gen: u64,
    pub rail: rail::RailLay,
    pub rail_scroll: Scroll,
    pub list: list::ListLay,
    pub list_scroll: Scroll,
    pub reader_scroll: Scroll,
    pub panes: PaneStack<Pane>,
    pub top: Top<Hit>,
    /// The top stands on a bar: the message under it is scrolled.
    pub barred: bool,
    pub lay: Lay,
    pub hits: Vec<(R, Hit)>,
    pub modal_from: usize,
    pub fx: Fades<Hit>,
    pub fx_running: bool,
    pub pointer: (f32, f32),
    pub focus: Focus,
    pub setup: Option<AccountForm>,
    pub setup_scroll: Scroll,
    pub manager: Option<Manager>,
    pub signature: Option<Signature>,
    pub compose: Option<Compose>,
    pub compose_gen: u64,
    pub confirm: Option<(Confirm, ConfirmFor)>,
    pub prompt: Option<(Prompt, PromptFor)>,
    pub chooser: Option<FileChooser>,
    pub ctx: Option<(ContextMenu, CtxFor)>,
    pub toast: Toast,
    pub toast_new: bool,
    pub images: images::Images,
    pub wanted: Vec<images::Key>,
    pub clip: Option<Clipboard>,
    pub prefs: Prefs,
    /// The sync version the window last read.
    pub version: u64,
    pub book: AddressBook,
    pub contacts: contacts::Contacts,
    pub open_later: Option<String>,
    pub empty: Empty,
    /// A sync the user asked for runs: the Sync button spins.
    pub syncing: Option<Instant>,
    /// The other face, of the experimental session; `board` also while it is being painted.
    pub face: Option<Box<face::Face>>,
    pub board: bool,
}

pub fn t(key: &'static str) -> &'static str {
    i18n::t(key)
}

/// Tells the desktop widgets the mail changed (nothing is sent when no
/// widget is placed).
pub fn notify_widgets() {
    lite_core::bus::send(&lite_core::widgets::bus_name(APP), "refresh");
}

/// Opens a web address, a mail address or a file with its app.
pub fn open_external(target: &str) -> bool {
    let ok = target.starts_with("http://") || target.starts_with("https://") || target.starts_with("mailto:") || target.starts_with('/');
    ok && lite_core::open::target(target)
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

fn prefs_path() -> PathBuf {
    lite_core::paths::data_dir("mail").join("settings.json")
}

fn load_prefs() -> Prefs {
    let v = std::fs::read_to_string(prefs_path()).ok().and_then(|s| serde_json::from_str::<Json>(&s).ok()).unwrap_or(Json::Null);
    Prefs { account: v["account"].as_str().unwrap_or("").to_string(), threads: v["threads"].as_bool().unwrap_or(false), trusted: model::strings(&v["trusted"]) }
}

fn file_date(secs: i64) -> String {
    chrono::DateTime::from_timestamp(secs, 0).map(|d| d.with_timezone(&chrono::Local).format("%Y-%m-%d").to_string()).unwrap_or_default()
}

fn after(d: Duration) -> Option<Instant> {
    Some(Instant::now() + d)
}

impl Mail {
    // ---------- Messages ----------

    pub fn info(&mut self, msg: String) {
        self.toast.show(msg, false);
        self.toast_new = true;
    }

    pub fn error(&mut self, msg: String) {
        self.toast.show(msg, true);
        self.toast_new = true;
    }

    /// An error from the core, or the generic text for `key`.
    fn fail(&mut self, key: &'static str, e: &str) {
        let msg = if e.trim().is_empty() { t(key).to_string() } else { e.to_string() };
        self.error(msg);
    }

    fn save_prefs(&self) {
        let body = json!({ "account": self.prefs.account, "threads": self.threads, "trusted": self.prefs.trusted }).to_string();
        let _ = lite_core::paths::write_atomic(&prefs_path(), body.as_bytes());
    }

    // ---------- Data ----------

    pub fn current(&self) -> Option<&AccountInfo> {
        let id = self.account.as_deref()?;
        self.accounts.iter().find(|a| a.id == id)
    }

    /// Reads the accounts again and picks the one shown (LiteAura's
    /// `pickAccount`: the chosen one, else the first verified, else the first).
    pub fn load_accounts(&mut self) {
        let list = mail::list_accounts(&self.db, USER).unwrap_or_default();
        self.accounts = list.iter().map(|a| AccountInfo::from_json(&api::account_json(&self.db, USER, a))).collect();
        self.configured = self.accounts.iter().any(|a| a.verified);
        let keep = self.account.clone().filter(|id| self.accounts.iter().any(|a| &a.id == id));
        let pref = Some(self.prefs.account.clone()).filter(|id| self.accounts.iter().any(|a| &a.id == id));
        let next = keep.or(pref).or_else(|| self.accounts.iter().find(|a| a.verified).map(|a| a.id.clone())).or_else(|| self.accounts.first().map(|a| a.id.clone()));
        if next != self.account {
            self.account = next;
            self.folder = "INBOX".into();
            self.close_message();
            self.rows.clear();
        }
        if self.configured {
            self.setup = None;
        } else if self.setup.is_none() {
            self.setup = Some(AccountForm::new(self.accounts.is_empty()));
        }
    }

    /// Reads the folder list of the account from the cache.
    pub fn load_folders(&mut self) {
        let Some(acct) = self.account.clone() else {
            self.folders.clear();
            return;
        };
        let mut list = cache::folders(&self.db, USER, &acct).unwrap_or_default();
        self.roles = Roles::of(&list);
        model::sort_folders(&mut list, &self.roles);
        self.folders = list;
        self.starred = cache::count_filtered(&self.db, USER, &acct, cache::STARRED, Filter::All).unwrap_or(0);
        if self.folder != cache::STARRED && !self.folders.is_empty() && !self.folders.iter().any(|f| f.name == self.folder) {
            self.folder = self.folders.iter().find(|f| f.name.eq_ignore_ascii_case("inbox")).or(self.folders.first()).map(|f| f.name.clone()).unwrap_or_else(|| "INBOX".into());
        }
    }

    fn page(&self, acct: &str, n: usize, off: usize) -> Vec<Row> {
        let list = if self.threads {
            cache::list_threads(&self.db, USER, acct, &self.folder, self.filter, n, off)
        } else {
            cache::list_filtered(&self.db, USER, acct, &self.folder, self.filter, n, off)
        };
        list.unwrap_or_default().iter().map(Row::from_json).collect()
    }

    /// Reads the open folder's first page (or as many rows as shown, `keep`)
    /// from the cache; a search keeps its results.
    pub fn load_rows(&mut self, keep: bool) {
        if !self.query.is_empty() {
            return;
        }
        let Some(acct) = self.account.clone() else {
            self.rows.clear();
            self.total = 0;
            return;
        };
        let n = if keep { self.rows.len().max(cache::PAGE_SIZE) } else { cache::PAGE_SIZE };
        self.rows = self.page(&acct, n, 0);
        let total = if self.threads {
            cache::count_threads(&self.db, USER, &acct, &self.folder, self.filter)
        } else {
            cache::count_filtered(&self.db, USER, &acct, &self.folder, self.filter)
        };
        self.total = total.unwrap_or(self.rows.len() as i64);
        self.learn_rows(0);
    }

    /// The next page, appended (scrolling near the end).
    pub fn load_more(&mut self) {
        if !self.query.is_empty() || self.rows.len() as i64 >= self.total {
            return;
        }
        let Some(acct) = self.account.clone() else { return };
        let from = self.rows.len();
        let more: Vec<Row> = self.page(&acct, cache::PAGE_SIZE, from).into_iter().filter(|r| !self.rows.iter().any(|x| x.key() == r.key())).collect();
        if more.is_empty() {
            self.total = self.rows.len() as i64;
            return;
        }
        self.rows.extend(more);
        self.learn_rows(from);
        self.layout_list();
    }

    /// The senders of the rows from `from` on join the address book.
    fn learn_rows(&mut self, from: usize) {
        for r in &self.rows[from.min(self.rows.len())..] {
            if !r.from_email.is_empty() {
                self.book.add(&r.from_name, &r.from_email, 1);
            }
        }
    }

    /// Syncs the open folder on the worker when the cache is older than a
    /// minute (the cache answers meanwhile; the change reloads it).
    fn refresh_in_background(&mut self) {
        let Some(acct) = self.account.clone() else { return };
        if !self.current().is_some_and(|a| a.verified) {
            return;
        }
        let folder = if self.folder == cache::STARRED { "INBOX".to_string() } else { self.folder.clone() };
        let no_folders = self.folders.is_empty();
        self.svc.run(Tag::Quiet, async move {
            let db = service::db();
            let a = mail::load_account(db, USER, &acct)?;
            if no_folders {
                sync::folders(db, USER, &a, false).await?;
            }
            sync::ensure_fresh(db, USER, &a, &folder, false).await?;
            Ok(Json::Null)
        });
    }

    /// Everything again (a change elsewhere, an account added).
    pub fn reload_all(&mut self, cx: &mut Cx<Self>, keep: bool) {
        self.load_accounts();
        self.load_folders();
        self.load_rows(keep);
        self.refresh_open();
        self.relayout(cx);
    }

    /// The open message's flags follow the list (starred or read elsewhere).
    fn refresh_open(&mut self) {
        let Some(o) = &mut self.open else { return };
        if let Some(r) = self.rows.iter().find(|r| r.folder == o.folder && r.id == o.id) {
            o.flagged = r.flagged;
            o.seen = r.seen;
        }
    }

    pub fn select_folder(&mut self, cx: &mut Cx<Self>, folder: &str) {
        face::leave(self, cx);
        if self.folder != folder || !self.query.is_empty() {
            self.folder = folder.to_string();
            self.clear_search();
            self.close_message();
            self.list_scroll.reset();
            self.load_rows(false);
            self.refresh_in_background();
        }
        self.panes.show(Pane::List);
        self.relayout(cx);
    }

    pub fn switch_account(&mut self, cx: &mut Cx<Self>, id: &str) {
        if self.account.as_deref() == Some(id) {
            return;
        }
        face::leave(self, cx);
        self.account = Some(id.to_string());
        self.prefs.account = id.to_string();
        self.save_prefs();
        self.folder = "INBOX".into();
        self.clear_search();
        self.close_message();
        self.list_scroll.reset();
        self.rail_scroll.reset();
        self.load_folders();
        self.load_rows(false);
        self.refresh_in_background();
        self.relayout(cx);
    }

    fn clear_search(&mut self) {
        self.query.clear();
        self.search.set("");
        self.search_due = None;
    }

    // ---------- The open message ----------

    pub fn close_message(&mut self) {
        self.selected = None;
        self.open = None;
        self.open_gen += 1;
        self.reader_scroll.reset();
        if self.panes.is_stacked() && self.panes.top() == Pane::Reader {
            self.panes.back();
        }
    }

    /// Opens message (`folder`, `id`): from the cache when its body is
    /// there, else fetched on the worker. A message of Drafts opens in the
    /// compose (LiteAura's `openDraft`).
    pub fn open_message(&mut self, cx: &mut Cx<Self>, folder: &str, id: &str) {
        let Some(acct) = self.account.clone() else { return };
        face::leave(self, cx);
        if self.roles.is_drafts(folder) {
            let (f, i) = (folder.to_string(), id.to_string());
            self.svc.run(Tag::DraftOpen, async move { api::draft_open(service::db(), USER, Some(&acct), Some(&f), &i).await });
            return;
        }
        self.open_gen += 1;
        let gen = self.open_gen;
        self.selected = Some((folder.to_string(), id.to_string()));
        self.reader_scroll.reset();
        let row = self.rows.iter().find(|r| r.folder == folder && r.id == id).cloned();
        let cached = cache::get(&self.db, USER, &acct, folder, id).ok().flatten().filter(cache::has_body);
        match cached {
            Some(m) => self.show_message(m, gen),
            None => {
                self.open = Some(reader::Open::loading(folder, id, row.as_ref()));
                let (f, i, a) = (folder.to_string(), id.to_string(), acct.clone());
                self.svc.run(Tag::Message(gen), async move { api::message(service::db(), USER, Some(&a), Some(&f), &i).await });
            }
        }
        // The rest of its conversation.
        if row.as_ref().is_some_and(|r| r.thread_count > 1) || self.threads {
            let (f, i) = (folder.to_string(), id.to_string());
            self.svc.run(Tag::Thread(gen), async move { api::thread(service::db(), USER, Some(&acct), Some(&f), &i).await });
        }
        self.panes.show(Pane::Reader);
        self.relayout(cx);
        face::opened(self, cx);
    }

    /// A full message arrived (cache or worker): the reader shows it, and it
    /// is marked read.
    fn show_message(&mut self, m: Json, gen: u64) {
        if gen != self.open_gen {
            return;
        }
        let Some((folder, id)) = self.selected.clone() else { return };
        for k in ["from", "to", "cc"] {
            for a in model::strings(&m[k]) {
                self.book.add_any(&a, 1);
            }
        }
        let from = m["from_addresses"][0]["email"].as_str().unwrap_or("").to_ascii_lowercase();
        let trusted = !from.is_empty() && self.prefs.trusted.contains(&from);
        let o = reader::Open::new(&folder, &id, &m, trusted);
        let unseen = !o.seen;
        self.images.forget_own();
        if o.carries() {
            if let Some(acct) = self.account.clone() {
                let (f, i, own) = (folder.clone(), id.clone(), self.images.own.clone());
                self.svc.run(Tag::Inline(gen), async move {
                    let got = api::inline_pictures(service::db(), USER, Some(&acct), Some(&f), &i).await?;
                    if let Ok(mut own) = own.lock() {
                        own.extend(got.into_iter().map(|(cid, b)| (format!("cid:{cid}"), std::sync::Arc::new(b))));
                    }
                    Ok(Json::Null)
                });
            }
        }
        self.open = Some(o);
        if unseen {
            self.set_seen(&folder, &id, true);
        }
    }

    /// Read or unread: the list and the counts follow at once, the server on the worker.
    fn set_seen(&mut self, folder: &str, id: &str, seen: bool) {
        let Some(acct) = self.account.clone() else { return };
        let _ = cache::mark_seen(&self.db, USER, &acct, folder, &[id.to_string()], seen);
        for r in self.rows.iter_mut().filter(|r| r.folder == folder && r.id == id) {
            if r.seen != seen {
                r.seen = seen;
                r.thread_unread = (r.thread_unread + if seen { -1 } else { 1 }).max(0);
            }
        }
        if let Some(f) = self.folders.iter_mut().find(|f| f.name == folder) {
            f.unread = (f.unread + if seen { -1 } else { 1 }).max(0);
        }
        if let Some(o) = self.open.as_mut().filter(|o| o.folder == folder && o.id == id) {
            o.seen = seen;
        }
        let (f, i) = (folder.to_string(), id.to_string());
        let tag = Tag::Action(if seen { SvcAction::Flag } else { SvcAction::Unread });
        self.svc.run(tag, async move { api::flag(service::db(), USER, Some(&acct), Some(&f), vec![i], Some(seen), None).await });
        self.layout_rail();
    }

    fn open_key(&self) -> Option<(String, String)> {
        self.open.as_ref().map(|o| (o.folder.clone(), o.id.clone()))
    }

    pub fn toggle_star(&mut self, cx: &mut Cx<Self>, folder: &str, id: &str) {
        let Some(acct) = self.account.clone() else { return };
        let was = self.rows.iter().find(|r| r.folder == folder && r.id == id).map(|r| r.flagged).or_else(|| self.open.as_ref().filter(|o| o.folder == folder && o.id == id).map(|o| o.flagged)).unwrap_or(false);
        let now = !was;
        for r in self.rows.iter_mut().filter(|r| r.folder == folder && r.id == id) {
            r.flagged = now;
        }
        if let Some(o) = self.open.as_mut().filter(|o| o.folder == folder && o.id == id) {
            o.flagged = now;
        }
        self.starred = (self.starred + if now { 1 } else { -1 }).max(0);
        let (f, i) = (folder.to_string(), id.to_string());
        self.svc.run(Tag::Action(SvcAction::Flag), async move { api::flag(service::db(), USER, Some(&acct), Some(&f), vec![i], None, Some(now)).await });
        if !now && self.folder == cache::STARRED {
            self.drop_from_list(folder, id);
        }
        self.relayout(cx);
    }

    /// A message moved, archived or deleted: out of the list, the reader closed.
    fn drop_from_list(&mut self, folder: &str, id: &str) {
        let before = self.rows.len();
        self.rows.retain(|r| !(r.folder == folder && r.id == id));
        self.total = (self.total - (before - self.rows.len()) as i64).max(0);
        if self.selected.as_ref().is_some_and(|s| s.0 == folder && s.1 == id) {
            self.close_message();
        }
        face::gone(self, folder, id);
    }

    fn mark_unread(&mut self, cx: &mut Cx<Self>, folder: &str, id: &str) {
        self.set_seen(folder, id, false);
        // Unread mail goes back to the list (LiteAura's markUnread).
        if self.open_key().is_some_and(|k| k.0 == folder && k.1 == id) {
            self.close_message();
        }
        self.relayout(cx);
    }

    fn archive(&mut self, cx: &mut Cx<Self>, folder: &str, id: &str) {
        let Some(acct) = self.account.clone() else { return };
        let (f, i) = (folder.to_string(), id.to_string());
        self.svc.run(Tag::Action(SvcAction::Archive), async move { api::archive(service::db(), USER, Some(&acct), Some(&f), vec![i]).await });
        self.drop_from_list(folder, id);
        self.relayout(cx);
    }

    fn move_to(&mut self, cx: &mut Cx<Self>, folder: &str, id: &str, to: &str) {
        let Some(acct) = self.account.clone() else { return };
        let (f, i, d) = (folder.to_string(), id.to_string(), to.to_string());
        self.svc.run(Tag::Action(SvcAction::Move), async move { api::move_to(service::db(), USER, Some(&acct), Some(&f), vec![i], &d).await });
        self.drop_from_list(folder, id);
        self.relayout(cx);
    }

    /// Delete: to Trash; from Trash, or with no Trash, for good after a question.
    pub fn ask_delete(&mut self, cx: &mut Cx<Self>, folder: &str, id: &str) {
        let forever = self.roles.is_trash(folder) || self.roles.trash.is_none();
        if forever {
            let mut c = Confirm::new(t("plugin.mail.dialog.deleteForever").to_string(), t("plugin.mail.reader.delete"), t("plugin.mail.dialog.cancel"), true);
            c.layout(&self.text, self.w, self.h);
            self.confirm = Some((c, ConfirmFor::Delete(folder.to_string(), id.to_string())));
            self.fx.reset();
            cx.mark(self.id);
        } else {
            self.delete(cx, folder, id);
        }
    }

    fn delete(&mut self, cx: &mut Cx<Self>, folder: &str, id: &str) {
        let Some(acct) = self.account.clone() else { return };
        let (f, i) = (folder.to_string(), id.to_string());
        self.svc.run(Tag::Action(SvcAction::Delete), async move { api::delete(service::db(), USER, Some(&acct), Some(&f), vec![i]).await });
        self.drop_from_list(folder, id);
        self.relayout(cx);
    }

    /// Every unread row shown, read (grouped per folder: the starred view mixes them).
    fn mark_all_read(&mut self, cx: &mut Cx<Self>) {
        let Some(acct) = self.account.clone() else { return };
        let mut by: Vec<(String, Vec<String>)> = Vec::new();
        for r in self.rows.iter_mut().filter(|r| r.unread()) {
            match by.iter_mut().find(|(f, _)| *f == r.folder) {
                Some((_, ids)) => ids.push(r.id.clone()),
                None => by.push((r.folder.clone(), vec![r.id.clone()])),
            }
            r.seen = true;
            r.thread_unread = 0;
        }
        for (f, ids) in by {
            let _ = cache::mark_seen(&self.db, USER, &acct, &f, &ids, true);
            let a = acct.clone();
            self.svc.run(Tag::Action(SvcAction::Flag), async move { api::flag(service::db(), USER, Some(&a), Some(&f), ids, Some(true), None).await });
        }
        self.load_folders();
        self.relayout(cx);
    }

    pub fn sync_now(&mut self, cx: &mut Cx<Self>) {
        let Some(acct) = self.account.clone() else { return };
        if self.syncing.is_some() {
            return;
        }
        let folder = self.folder.clone();
        self.syncing = Some(Instant::now());
        self.svc.run(Tag::Synced, async move { api::sync_now(service::db(), USER, Some(&acct), Some(&folder)).await });
        cx.mark_area(self.id, self.lay.status);
    }

    // ---------- Attachments ----------

    fn attachment(&mut self, index: usize, open: bool) {
        let (Some(o), Some(acct)) = (&self.open, self.account.clone()) else { return };
        let Some(att) = o.attachments.get(index) else { return };
        let (f, i, n) = (o.folder.clone(), o.id.clone(), att.index);
        let home = home().to_string_lossy().into_owned();
        self.svc.run(Tag::Attachment { open }, async move { api::attachment_save(service::db(), USER, &home, Some(&acct), Some(&f), &i, n, None).await });
    }

    // ---------- The compose ----------

    pub fn open_compose(&mut self, cx: &mut Cx<Self>, p: Prefill) -> bool {
        let Some(a) = self.current().filter(|a| a.verified).cloned() else {
            self.error(t("plugin.mail.toast.addAccountFirst").to_string());
            return false;
        };
        if self.compose.is_some() {
            self.close_compose(cx, false);
        }
        self.compose_gen += 1;
        let mut c = Compose::new(&self.text, &a.id, &a.email, p, self.compose_gen);
        c.layout(&self.text, self.w, self.h);
        self.compose = Some(c);
        self.close_menus();
        self.fx.reset();
        cx.mark(self.id);
        face::writes(self, cx);
        true
    }

    /// A new message, with the account's signature.
    pub fn new_message(&mut self, cx: &mut Cx<Self>) {
        let sig = self.current().map(|a| markup::signature_block(&a.signature_text, &a.signature_html)).unwrap_or_default();
        let body = markup::initial_body("", &sig, "");
        self.open_compose(cx, Prefill { body, ..Prefill::default() });
    }

    /// A message to what a `mailto:` link names, above the signature.
    fn mail_link(&mut self, cx: &mut Cx<Self>, link: &str) {
        let Some(p) = Prefill::mailto(link) else { return };
        let sig = self.current().map(|a| markup::signature_block(&a.signature_text, &a.signature_html)).unwrap_or_default();
        let body = markup::initial_body(&p.body, &sig, "");
        self.open_compose(cx, Prefill { body, ..p });
    }

    /// Reply, reply all or forward of the open message: the core works out
    /// the recipients, subject and threading.
    pub fn reply(&mut self, mode: Mode) {
        let (Some(o), Some(acct)) = (&self.open, self.account.clone()) else { return };
        if !o.loaded() {
            return;
        }
        let (f, i) = (o.folder.clone(), o.id.clone());
        self.svc.run(Tag::Reply(mode), async move { api::reply(service::db(), USER, Some(&acct), Some(&f), &i, mode).await });
    }

    fn compose_from_reply(&mut self, cx: &mut Cx<Self>, mode: Mode, p: Json) {
        let orig = &p["original"];
        let from = model::joined(&orig["from"]);
        let date = orig["date"].as_str().map(model::format_full_date).unwrap_or_default();
        let original_text = orig["text"].as_str().unwrap_or("").to_string();
        let forward = mode == Mode::Forward;
        let quote = if forward {
            let subject = orig["subject"].as_str().unwrap_or("").to_string();
            let to = model::joined(&orig["to"]);
            let rows = [
                (t("plugin.mail.reader.fromLabel"), from.as_str()),
                (t("plugin.mail.reader.dateLabel"), date.as_str()),
                (t("plugin.mail.compose.subject"), subject.as_str()),
                (t("plugin.mail.reader.toLabel"), to.as_str()),
            ];
            markup::forward_block(t("plugin.mail.compose.forwardedTitle"), &rows, &original_text)
        } else {
            let header = if date.is_empty() {
                i18n::tf("plugin.mail.compose.quoteHeaderNoDate", &[("from", &from)])
            } else {
                i18n::tf("plugin.mail.compose.quoteHeader", &[("date", &date), ("from", &from)])
            };
            markup::quote_block(&header, &original_text)
        };
        let sig = markup::signature_block(p["signature_text"].as_str().unwrap_or(""), p["signature_html"].as_str().unwrap_or(""));
        let folder = p["reply_folder"].as_str().unwrap_or("").to_string();
        let id = match &p["reply_uid"] {
            Json::String(s) => s.clone(),
            Json::Number(n) => n.to_string(),
            _ => self.open_key().map(|k| k.1).unwrap_or_default(),
        };
        let title = t(match mode {
            Mode::Forward => "plugin.mail.compose.forwardTitle",
            Mode::ReplyAll => "plugin.mail.reader.replyAll",
            Mode::Reply => "plugin.mail.reader.reply",
        });
        let origin = compose::Origin {
            draft_id: None,
            reply_ref: (!forward).then(|| (folder.clone(), id.clone())),
            forward_ref: forward.then(|| (folder.clone(), id.clone())),
            in_reply_to: p["in_reply_to"].as_str().unwrap_or("").to_string(),
            references: model::strings(&p["references"]),
        };
        let prefill = Prefill {
            title: title.to_string(),
            to: model::strings(&p["to"]).join(", "),
            cc: model::strings(&p["cc"]).join(", "),
            bcc: String::new(),
            subject: p["subject"].as_str().unwrap_or("").to_string(),
            body: markup::initial_body("", &sig, &quote),
            origin,
        };
        if !self.open_compose(cx, prefill) || !forward {
            return;
        }
        // A forward carries the original attachments along.
        let gen = self.compose_gen;
        let Some(acct) = self.account.clone() else { return };
        for (pos, att) in orig["attachments"].as_array().cloned().unwrap_or_default().iter().enumerate() {
            let index = att["index"].as_u64().map(|i| i as usize).unwrap_or(pos);
            let (f, i, a) = (folder.clone(), id.clone(), acct.clone());
            self.svc.run(Tag::ForwardFile(gen), async move {
                let got = api::attachment(service::db(), USER, Some(&a), Some(&f), &i, index).await?;
                Ok(json!({ "filename": got.filename, "content_type": got.content_type, "bytes": got.bytes }))
            });
        }
    }

    fn compose_from_draft(&mut self, cx: &mut Cx<Self>, d: Json) {
        let list = |v: &Json| model::strings(v).join(", ");
        let html = d["html"].as_str().unwrap_or("");
        let body = if !html.trim().is_empty() { markup::from_html(html) } else { d["body"].as_str().unwrap_or("").to_string() };
        let reply_ref = match (d["reply_folder"].as_str(), d["reply_uid"].as_str()) {
            (Some(f), Some(u)) if !f.is_empty() && !u.is_empty() => Some((f.to_string(), u.to_string())),
            _ => None,
        };
        let origin = compose::Origin {
            draft_id: d["id"].as_str().map(str::to_string),
            reply_ref,
            forward_ref: None,
            in_reply_to: d["in_reply_to"].as_str().unwrap_or("").to_string(),
            references: model::strings(&d["references"]),
        };
        let p = Prefill {
            title: t("plugin.mail.compose.draftTitle").to_string(),
            to: list(&d["to"]),
            cc: list(&d["cc"]),
            bcc: list(&d["bcc"]),
            subject: d["subject"].as_str().unwrap_or("").to_string(),
            body,
            origin,
        };
        self.open_compose(cx, p);
    }

    /// Saves the open compose as a draft on the worker (`flush`: to the
    /// server's Drafts at once).
    fn save_draft(&mut self, flush: bool) {
        let Some(c) = &mut self.compose else { return };
        c.save_due = None;
        if !c.needs_save(flush) {
            return;
        }
        let draft = c.draft(flush);
        let gen = c.gen;
        let acct = c.account_id.clone();
        c.mark_saved();
        self.svc.run(Tag::DraftSaved(gen), async move {
            let db = service::db();
            let a = mail::resolve_account(db, USER, Some(&acct))?;
            drafts::save(db, USER, &a, draft).await
        });
    }

    /// Closes the compose; unless sent or discarded, what was typed stays a draft.
    pub fn close_compose(&mut self, cx: &mut Cx<Self>, discard: bool) {
        let Some(c) = &self.compose else { return };
        let gen = c.gen;
        if discard {
            if let Some(id) = c.origin.draft_id.clone() {
                self.svc.run(Tag::Quiet, async move { api::draft_delete(service::db(), USER, &id).await });
            }
        } else if !c.done && c.needs_save(true) && !(self.board && c.unchanged()) {
            self.save_draft(true);
            self.info(t("plugin.mail.toast.draftSaved").to_string());
        }
        self.compose = None;
        self.fx.reset();
        cx.mark(self.id);
        face::written(self, cx, gen, discard, false);
    }

    fn ask_discard(&mut self, cx: &mut Cx<Self>) {
        let Some(c) = &self.compose else { return };
        if !c.touched() && c.origin.draft_id.is_none() {
            return self.close_compose(cx, true);
        }
        let mut d = Confirm::new(t("plugin.mail.dialog.discard").to_string(), t("plugin.mail.compose.discard"), t("plugin.mail.dialog.cancel"), true);
        d.layout(&self.text, self.w, self.h);
        self.confirm = Some((d, ConfirmFor::Discard));
        cx.mark(self.id);
    }

    fn send(&mut self, cx: &mut Cx<Self>) {
        let Some(c) = &mut self.compose else { return };
        if c.sending || c.done {
            return;
        }
        let input = c.send_input();
        if input.to.is_empty() {
            self.error(t("plugin.mail.toast.recipientRequired").to_string());
            return;
        }
        c.sending = true;
        c.save_due = None;
        let files = c.files.clone();
        for a in input.to.iter().chain(&input.cc).chain(&input.bcc) {
            self.book.add_any(a, 3);
        }
        // The draft it came from is deleted once sent (`SendInput::draft_id`).
        self.svc.run(Tag::Sent, async move { api::send(service::db(), USER, input, files).await });
        cx.mark(self.id);
    }

    fn touch_compose(&mut self) {
        if let Some(c) = &mut self.compose {
            c.save_due = after(compose::SAVE_DELAY);
        }
    }

    fn compose_event(&mut self, cx: &mut Cx<Self>, ev: CEvent) {
        match ev {
            CEvent::None => {}
            CEvent::Repaint(Some(r)) => cx.mark_area(self.id, inflate(r, 4.0)),
            CEvent::Repaint(None) => cx.mark(self.id),
            CEvent::Changed => {
                self.touch_compose();
                if let Some(c) = &mut self.compose {
                    c.layout(&self.text, self.w, self.h);
                }
                cx.mark(self.id);
            }
            CEvent::Complete(q) => {
                let list = if q.trim().is_empty() {
                    Vec::new()
                } else {
                    let exclude: Vec<String> = self.compose.as_ref().map(|c| [c.to.text(), c.cc.text(), c.bcc.text()].iter().flat_map(|v| markup::addresses_in(v)).collect()).unwrap_or_default();
                    let from_contacts = self.contacts.search(&q, 8);
                    markup::merge_suggestions(from_contacts, self.book.search(&q, 8), &exclude, 8)
                };
                self.touch_compose();
                if let Some(c) = &mut self.compose {
                    c.set_suggestions(&self.text, list);
                }
                cx.mark(self.id);
            }
            CEvent::Close => self.close_compose(cx, false),
            CEvent::Discard => self.ask_discard(cx),
            CEvent::Attach => {
                let opts = Options::open(true).title(t("plugin.mail.compose.attach")).start(home()).dates(file_date);
                let mut fc = FileChooser::open(opts);
                fc.layout(&self.text, self.w, self.h);
                self.chooser = Some(fc);
                cx.mark(self.id);
            }
            CEvent::Send => self.send(cx),
            CEvent::Link => self.ask_link(cx, PromptFor::ComposeLink),
            CEvent::Paste => self.request_paste(cx),
            CEvent::Copy(s) => {
                if let Some(c) = &mut self.clip {
                    c.set(s);
                }
                self.touch_compose();
                cx.mark(self.id);
            }
        }
    }

    fn request_paste(&mut self, cx: &mut Cx<Self>) {
        if let Some(s) = self.clip.as_mut().and_then(|c| c.request()) {
            self.paste(cx, &s);
        }
    }

    fn ask_link(&mut self, cx: &mut Cx<Self>, what: PromptFor) {
        let mut p = Prompt::new(t("plugin.mail.compose.linkPrompt").to_string(), "https://", t("plugin.mail.compose.link"), t("plugin.mail.dialog.cancel"));
        p.layout(&self.text, self.w, self.h);
        self.prompt = Some((p, what));
        cx.mark(self.id);
    }

    fn link_chosen(&mut self, cx: &mut Cx<Self>, what: PromptFor, value: &str) {
        let href = value.trim();
        if href.is_empty() || href == "https://" {
            return;
        }
        match what {
            PromptFor::ComposeLink => {
                let changed = self.compose.as_mut().is_some_and(|c| c.link(href, &self.text));
                if changed {
                    self.touch_compose();
                }
            }
            PromptFor::SignatureLink => {
                if let Some(s) = &mut self.signature {
                    s.link(&self.text, href);
                }
            }
        }
        cx.mark(self.id);
    }

    // ---------- Accounts ----------

    pub fn open_manager(&mut self, cx: &mut Cx<Self>) {
        let mut m = Manager::new(self.accounts.clone());
        m.layout(&self.text, self.w, self.h);
        self.manager = Some(m);
        self.close_menus();
        self.fx.reset();
        cx.mark(self.id);
    }

    fn form_mut(&mut self) -> Option<&mut AccountForm> {
        match &mut self.manager {
            Some(m) => Some(&mut m.form),
            None => self.setup.as_mut(),
        }
    }

    fn form_event(&mut self, cx: &mut Cx<Self>, ev: FEvent) {
        match ev {
            FEvent::None => {}
            FEvent::Repaint => cx.mark(self.id),
            FEvent::Open(url) => {
                open_external(&url);
            }
            FEvent::Test => {
                let Some(f) = self.form_mut() else { return };
                f.busy = true;
                f.status = t("plugin.mail.status.testing").to_string();
                let input = f.input();
                self.svc.run(Tag::AccountTested(None), async move { api::account_test(service::db(), USER, None, None, Some(input)).await });
                cx.mark(self.id);
            }
            FEvent::Add => {
                let Some(f) = self.form_mut() else { return };
                let input = f.input();
                if input.email.trim().is_empty() || input.password.is_empty() {
                    self.error(t("plugin.mail.toast.credentialsRequired").to_string());
                    return;
                }
                if let Some(f) = self.form_mut() {
                    f.busy = true;
                    f.status = t("plugin.mail.status.adding").to_string();
                }
                self.svc.run(Tag::AccountAdded, async move { api::account_create(service::db(), USER, input, true).await });
                cx.mark(self.id);
            }
        }
    }

    fn manager_event(&mut self, cx: &mut Cx<Self>, ev: MEvent) {
        match ev {
            MEvent::None => {}
            MEvent::Repaint => cx.mark(self.id),
            MEvent::Close => {
                self.manager = None;
                self.fx.reset();
                cx.mark(self.id);
            }
            MEvent::Test(id) => {
                if let Some(m) = &mut self.manager {
                    m.testing = Some(id.clone());
                }
                let tag = Tag::AccountTested(Some(id.clone()));
                self.svc.run(tag, async move { api::account_test(service::db(), USER, Some(&id), None, None).await });
                cx.mark(self.id);
            }
            MEvent::Signature(id) => {
                if let Some(a) = self.accounts.iter().find(|a| a.id == id) {
                    let mut s = Signature::new(&self.text, a);
                    s.layout(&self.text, self.w, self.h);
                    self.signature = Some(s);
                    cx.mark(self.id);
                }
            }
            MEvent::Remove(id) => {
                let email = self.accounts.iter().find(|a| a.id == id).map(|a| a.email.clone()).unwrap_or_default();
                let mut c = Confirm::new(i18n::tf("plugin.mail.dialog.removeAccount", &[("email", &email)]), t("plugin.mail.settings.removeAccount"), t("plugin.mail.dialog.cancel"), true);
                c.layout(&self.text, self.w, self.h);
                self.confirm = Some((c, ConfirmFor::RemoveAccount(id)));
                cx.mark(self.id);
            }
            MEvent::Form(f) => self.form_event(cx, f),
        }
    }

    fn signature_event(&mut self, cx: &mut Cx<Self>, ev: SEvent) {
        match ev {
            SEvent::None => {}
            SEvent::Repaint => cx.mark(self.id),
            SEvent::Close => {
                self.signature = None;
                cx.mark(self.id);
            }
            SEvent::Link => self.ask_link(cx, PromptFor::SignatureLink),
            SEvent::Paste => self.request_paste(cx),
            SEvent::Copy(s) => {
                if let Some(c) = &mut self.clip {
                    c.set(s);
                }
                cx.mark(self.id);
            }
            SEvent::Save => {
                let Some(s) = &mut self.signature else { return };
                s.saving = true;
                let (text, html) = s.values();
                let id = s.account_id.clone();
                let up = api::AccountUpdate { signature_text: Some(text), signature_html: Some(html), ..Default::default() };
                match api::account_update(&self.db, USER, &id, up) {
                    Ok(_) => {
                        self.signature = None;
                        self.info(t("plugin.mail.toast.signatureSaved").to_string());
                        self.load_accounts();
                        if let Some(m) = &mut self.manager {
                            m.accounts = self.accounts.clone();
                        }
                    }
                    Err(e) => {
                        if let Some(s) = &mut self.signature {
                            s.saving = false;
                        }
                        self.error(e.to_string());
                    }
                }
                cx.mark(self.id);
            }
        }
    }

    fn confirmed(&mut self, cx: &mut Cx<Self>, what: ConfirmFor) {
        match what {
            ConfirmFor::Delete(f, i) => self.delete(cx, &f, &i),
            ConfirmFor::Discard => {
                if let Some(c) = &mut self.compose {
                    c.done = true;
                }
                self.close_compose(cx, true);
            }
            ConfirmFor::RemoveAccount(id) => {
                match api::account_delete(&self.db, USER, &id) {
                    Ok(_) => {
                        if self.account.as_deref() == Some(id.as_str()) {
                            self.account = None;
                        }
                        self.reload_all(cx, false);
                        if let Some(m) = &mut self.manager {
                            m.accounts = self.accounts.clone();
                            m.layout(&self.text, self.w, self.h);
                        }
                        notify_widgets();
                    }
                    Err(e) => self.error(e.to_string()),
                }
                cx.mark(self.id);
            }
        }
    }

    // ---------- Worker answers ----------

    fn worker(&mut self, cx: &mut Cx<Self>) {
        let (done, change) = self.svc.take();
        for (tag, res) in done {
            self.answer(cx, tag, res);
        }
        if let Some((version, fresh)) = change {
            self.changed(cx, version, fresh);
        }
    }

    /// The cache changed (a sync, IDLE, an action): reload what shows, tell
    /// the widgets, notify new mail.
    fn changed(&mut self, cx: &mut Cx<Self>, version: u64, fresh: u64) {
        if fresh > 0 && self.version > 0 {
            if let Ok(c) = sync::changes(&self.db, USER, Some(self.version)) {
                let list: Vec<notify::NewMail> = c["new"].as_array().map(|a| a.iter().map(notify::NewMail::from_json).collect()).unwrap_or_default();
                let where_ = self.current().map(|a| a.email.clone()).unwrap_or_default();
                if let Some(n) = notify::build(&list, &where_) {
                    notify::deliver(&n);
                }
            }
        }
        self.version = version;
        self.load_accounts();
        self.load_folders();
        self.load_rows(true);
        self.refresh_open();
        self.relayout(cx);
        face::ready(self, cx);
        notify_widgets();
    }

    fn answer(&mut self, cx: &mut Cx<Self>, tag: Tag, res: Result<Json, String>) {
        match tag {
            Tag::Quiet => {}
            Tag::Synced => {
                self.syncing = None;
                self.relayout(cx);
                match res {
                    Ok(r) => {
                        let (n, total) = (r["new"].as_i64().unwrap_or(0), r["total"].as_i64().unwrap_or(0));
                        self.info(i18n::tf("plugin.mail.toast.synced", &[("new", &n.to_string()), ("cached", &total.to_string())]));
                        self.reload_all(cx, true);
                    }
                    Err(e) => self.fail("plugin.mail.toast.syncFailed", &e),
                }
            }
            Tag::Search(q) => {
                if q != self.query {
                    return;
                }
                match res {
                    Ok(r) => {
                        self.rows = r["messages"].as_array().map(|a| a.iter().map(Row::from_json).collect()).unwrap_or_default();
                        self.total = self.rows.len() as i64;
                        self.relayout(cx);
                    }
                    Err(e) => self.fail("plugin.mail.toast.searchFailed", &e),
                }
            }
            Tag::Message(gen) => match res {
                Ok(m) => {
                    self.show_message(m, gen);
                    self.relayout(cx);
                    face::ready(self, cx);
                }
                Err(e) => {
                    if gen == self.open_gen {
                        if let Some(o) = &mut self.open {
                            o.failed = Some(e);
                        }
                        self.relayout(cx);
                    }
                }
            },
            Tag::Thread(gen) => {
                if gen != self.open_gen {
                    return;
                }
                if let (Ok(r), Some(o)) = (res, &mut self.open) {
                    o.set_thread(&r);
                    self.relayout(cx);
                }
            }
            Tag::Reply(mode) => match res {
                Ok(p) => self.compose_from_reply(cx, mode, p),
                Err(e) => self.fail("plugin.mail.toast.actionFailed", &e),
            },
            Tag::DraftOpen => match res {
                Ok(d) => self.compose_from_draft(cx, d),
                Err(e) => self.fail("plugin.mail.toast.draftFailed", &e),
            },
            Tag::DraftSaved(gen) => {
                if let Ok(d) = &res {
                    face::saved(self, gen, d["id"].as_str().unwrap_or(""));
                }
                if let (Ok(d), Some(c)) = (res, &mut self.compose) {
                    if c.gen == gen && c.origin.draft_id.is_none() {
                        c.origin.draft_id = d["id"].as_str().map(str::to_string);
                    }
                }
            }
            Tag::Sent => match res {
                Ok(_) => {
                    let gen = self.compose.take().map_or(0, |c| c.gen);
                    self.info(t("plugin.mail.toast.sent").to_string());
                    if let Some(o) = &mut self.open {
                        o.answered = true;
                    }
                    self.fx.reset();
                    cx.mark(self.id);
                    face::written(self, cx, gen, false, true);
                }
                Err(e) => {
                    if let Some(c) = &mut self.compose {
                        c.sending = false;
                    }
                    self.fail("plugin.mail.toast.sendFailed", &e);
                    cx.mark(self.id);
                }
            },
            Tag::Action(what) => match res {
                Ok(r) => {
                    let msg = match what {
                        SvcAction::Archive => Some(t("plugin.mail.toast.archived").to_string()),
                        SvcAction::Move => Some(i18n::tf("plugin.mail.toast.moved", &[("folder", &model::folder_label(r["to"].as_str().unwrap_or("")))])),
                        SvcAction::Delete => Some(t(if r["permanent"].as_bool().unwrap_or(false) { "plugin.mail.toast.deleted" } else { "plugin.mail.toast.movedToTrash" }).to_string()),
                        _ => None,
                    };
                    if let Some(m) = msg {
                        self.info(m);
                    }
                }
                Err(e) => {
                    let key = if what == SvcAction::Delete { "plugin.mail.toast.deleteFailed" } else { "plugin.mail.toast.actionFailed" };
                    self.fail(key, &e);
                    // The cache is the truth: show it again.
                    self.reload_all(cx, true);
                }
            },
            Tag::Inline(gen) => {
                if gen == self.open_gen {
                    if let Some(o) = &mut self.open {
                        o.inline = true;
                    }
                    cx.mark_area(self.id, self.lay.reader);
                }
            }
            Tag::Attachment { open } => match res {
                Ok(r) => {
                    let path = r["path"].as_str().unwrap_or("").to_string();
                    let full = home().join(&path);
                    if !open || !open_external(&full.to_string_lossy()) {
                        self.info(i18n::tf("plugin.mail.toast.attachmentSaved", &[("path", &path)]));
                    }
                }
                Err(e) => self.fail("plugin.mail.toast.attachmentFailed", &e),
            },
            Tag::ForwardFile(gen) => match res {
                Ok(f) => {
                    let Some(c) = self.compose.as_mut().filter(|c| c.gen == gen) else { return };
                    let bytes: Vec<u8> = f["bytes"].as_array().map(|a| a.iter().filter_map(|b| b.as_u64().map(|b| b as u8)).collect()).unwrap_or_default();
                    let att = lite_mail_core::attach::OutAttachment {
                        filename: f["filename"].as_str().unwrap_or("attachment").to_string(),
                        content_type: f["content_type"].as_str().unwrap_or("application/octet-stream").to_string(),
                        bytes,
                    };
                    c.add_files(vec![att]);
                    c.layout(&self.text, self.w, self.h);
                    cx.mark(self.id);
                }
                Err(_) => self.error(t("plugin.mail.toast.attachmentFailed").to_string()),
            },
            Tag::AccountAdded => {
                if let Some(f) = self.form_mut() {
                    f.busy = false;
                    f.status.clear();
                }
                match res {
                    Ok(a) => {
                        let email = a["email"].as_str().unwrap_or("").to_string();
                        if a["verified"].as_bool().unwrap_or(false) {
                            self.info(i18n::tf("plugin.mail.toast.accountConnected", &[("email", &email)]));
                            self.account = a["id"].as_str().map(str::to_string);
                            self.prefs.account = self.account.clone().unwrap_or_default();
                            self.save_prefs();
                            if let Some(m) = &mut self.manager {
                                m.form = AccountForm::new(false);
                            }
                        } else {
                            let err = a["last_error"].as_str().filter(|e| !e.is_empty()).unwrap_or(t("plugin.mail.status.testFailed")).to_string();
                            if let Some(f) = self.form_mut() {
                                f.status = i18n::tf("plugin.mail.status.addedUnverified", &[("error", &err)]);
                            }
                            self.error(t("plugin.mail.toast.accountAddedUnverified").to_string());
                        }
                        self.reload_all(cx, false);
                        self.refresh_in_background();
                        if let Some(m) = &mut self.manager {
                            m.accounts = self.accounts.clone();
                            m.layout(&self.text, self.w, self.h);
                        }
                        notify_widgets();
                    }
                    Err(e) => {
                        if let Some(f) = self.form_mut() {
                            f.status = format!("✗ {e}");
                        }
                        self.error(e);
                    }
                }
                cx.mark(self.id);
            }
            Tag::AccountTested(id) => {
                let (ok, err) = match &res {
                    Ok(r) => (r["ok"].as_bool().unwrap_or(false), r["error"].as_str().unwrap_or("").to_string()),
                    Err(e) => (false, e.clone()),
                };
                match &id {
                    None => {
                        if let Some(f) = self.form_mut() {
                            f.busy = false;
                            f.status = if ok { t("plugin.mail.status.connectedCheck").to_string() } else { format!("✗ {}", if err.is_empty() { t("plugin.mail.status.connectionFailed") } else { &err }) };
                        }
                        if ok {
                            self.info(t("plugin.mail.toast.connectionWorks").to_string());
                        } else {
                            self.fail("plugin.mail.status.connectionFailed", &err);
                        }
                    }
                    Some(id) => {
                        if let Some(m) = &mut self.manager {
                            m.testing = None;
                        }
                        if ok {
                            let email = self.accounts.iter().find(|a| &a.id == id).map(|a| a.email.clone()).unwrap_or_default();
                            self.info(i18n::tf("plugin.mail.toast.emailConnected", &[("email", &email)]));
                        } else {
                            self.fail("plugin.mail.status.connectionFailed", &err);
                        }
                        self.reload_all(cx, true);
                        self.refresh_in_background();
                        if let Some(m) = &mut self.manager {
                            m.accounts = self.accounts.clone();
                        }
                    }
                }
                cx.mark(self.id);
            }
        }
    }

    // ---------- Search ----------

    fn search_changed(&mut self, cx: &mut Cx<Self>, now: bool) {
        cx.mark_area(self.id, inflate(self.lay.search, 2.0));
        if now {
            self.apply_search(cx);
        } else {
            self.search_due = after(SEARCH_DELAY);
        }
    }

    /// Search over the downloaded mail: the cache's full-text index answers
    /// at once; the worker fetches older mail and answers again.
    fn apply_search(&mut self, cx: &mut Cx<Self>) {
        self.search_due = None;
        let q = self.search.text().trim().to_string();
        if q == self.query {
            return;
        }
        self.query = q.clone();
        self.list_scroll.reset();
        let Some(acct) = self.account.clone() else { return };
        if q.is_empty() {
            self.load_rows(false);
            self.relayout(cx);
            return;
        }
        let folder = Some(self.folder.clone()).filter(|f| f != cache::STARRED);
        let local = cache::search(&self.db, USER, Some(&acct), folder.as_deref(), &q, cache::PAGE_SIZE).unwrap_or_default();
        self.rows = local.iter().map(Row::from_json).collect();
        self.total = self.rows.len() as i64;
        self.relayout(cx);
        if self.current().is_some_and(|a| a.verified) {
            let qq = q.clone();
            self.svc.run(Tag::Search(q), async move { api::search(service::db(), USER, Some(&acct), folder.as_deref(), &qq).await });
        }
    }

    // ---------- Layout ----------

    pub fn layout(&mut self) {
        let (w, h) = (self.w, self.h);
        if w < 1.0 {
            return;
        }
        if self.board {
            return face::place(self);
        }
        let fill = self.fill();
        self.top.layout(&self.text, w, &fill);
        let mut l = Lay { stacked: self.panes.is_stacked(), ..Lay::default() };
        l.search = self.top.field.unwrap_or_default();
        let all = (0.0, 0.0, w, h);
        l.setup = (0.0, top::H, w, (h - top::H).max(0.0));
        l.with_reader = l.stacked || self.open.is_some();
        if l.stacked {
            (l.rail, l.list, l.reader) = (all, all, all);
        } else {
            let side = parts::SIDE_W;
            l.rail = (0.0, 0.0, side, h);
            let mut x = side;
            if l.with_reader {
                // With no room for both, the message is in the list's place.
                let lw = if w < THREE { 0.0 } else if w < 1100.0 { LIST_W_LOW } else { LIST_W };
                l.list = (x, 0.0, lw, h);
                x += lw;
                l.reader = (x, 0.0, w - x, h);
            } else {
                l.list = (x, 0.0, w - x, h);
                l.reader = (w, 0.0, 0.0, h);
            }
        }
        self.lay = l;
        self.layout_rail();
        self.layout_list();
        self.layout_reader();
        self.barred = self.is_barred();
        self.layout_setup();
    }

    fn layout_setup(&mut self) {
        if let Some(f) = &mut self.setup {
            let s = self.lay.setup;
            let fw = (s.2 - 48.0).clamp(240.0, 640.0);
            f.layout(&self.text, fw);
            self.setup_scroll.layout(setup_form_y() + f.height + 32.0, s.3);
        }
    }

    /// Whether the message that shows is scrolled under the top.
    fn is_barred(&self) -> bool {
        !self.board && self.setup.is_none() && self.open.is_some() && self.pane_live(Pane::Reader) && top::scrolled(self.reader_scroll.offset())
    }

    /// Paints the message again after a scroll, and the top when its bar comes or goes.
    fn mark_reader(&mut self, cx: &mut Cx<Self>) {
        cx.mark_area(self.id, self.lay.reader);
        let bar = self.is_barred();
        if std::mem::replace(&mut self.barred, bar) != bar {
            cx.mark_area(self.id, (0.0, 0.0, self.w, top::H));
        }
    }

    /// The message scrolled, or is on its way: its pixels move.
    fn mark_scrolled(&mut self, cx: &mut Cx<Self>) {
        if self.is_barred() == self.barred {
            cx.mark_scroll(self.id, self.lay.reader, &self.reader_scroll);
        } else {
            self.mark_reader(cx);
        }
    }

    /// What the top has: the way back, the search, the filters, Sync, the accounts and a
    /// new message.
    fn fill(&self) -> Fill<'static, Hit> {
        let settings = Some((Hit::Act(Act::Accounts), t("plugin.mail.toolbar.accounts")));
        if !self.configured {
            return Fill { settings, ..Fill::default() };
        }
        let back = if self.panes.is_stacked() {
            match self.panes.top() {
                Pane::Rail => None,
                Pane::List => Some((Hit::Back(Pane::List), t("mail.back"))),
                Pane::Reader => Some((Hit::Back(Pane::Reader), t("mail.back"))),
            }
        } else {
            self.open.is_some().then(|| (Hit::Act(Act::Close), t("plugin.mail.reader.close")))
        };
        let act = |a, icon, name| Action::named(Hit::Act(a), icon, t(name));
        let actions = vec![
            act(Act::Unread, "ui/mail", "plugin.mail.list.unreadOnly").active(self.filter == Filter::Unread),
            act(Act::Starred, "ui/star", "plugin.mail.list.starredOnly").active(self.filter == Filter::Flagged),
            act(Act::Threads, "ui/message-circle", "plugin.mail.list.conversations").active(self.threads),
            act(Act::Sync, "ui/refresh", "plugin.mail.toolbar.sync").disabled(self.syncing.is_some()),
        ];
        let searching = self.focus == Focus::Search || !self.search.is_empty();
        let new = Some((Hit::Act(Act::New), "ui/pencil", t("plugin.mail.toolbar.newMessage")));
        Fill { back, search: Some((Hit::Search, t("plugin.mail.search.placeholder"))), searching, actions, settings, new, ..Fill::default() }
    }

    pub fn relayout(&mut self, cx: &mut Cx<Self>) {
        self.layout();
        self.fx.reset();
        cx.mark(self.id);
    }

    pub fn head_actions(&self) -> Vec<Action<'static, Act>> {
        if !self.configured {
            return vec![Action::icon(Act::Accounts, icons::user, t("plugin.mail.toolbar.accounts"))];
        }
        vec![
            Action::button(Act::New, t("plugin.mail.toolbar.newMessage"), ButtonKind::Primary).with_icon(icons::pencil).keep(),
            Action::icon(Act::Unread, icons::mail, t("plugin.mail.list.unreadOnly")).active(self.filter == Filter::Unread),
            Action::icon(Act::Starred, icons::star, t("plugin.mail.list.starredOnly")).active(self.filter == Filter::Flagged),
            Action::icon(Act::Threads, icons::message, t("plugin.mail.list.conversations")).active(self.threads),
            Action::icon(Act::Sync, icons::refresh, t("plugin.mail.toolbar.sync")),
            Action::icon(Act::Accounts, icons::user, t("plugin.mail.toolbar.accounts")),
        ]
    }

    pub fn reader_actions(&self) -> Vec<Action<'static, Act>> {
        let Some(o) = &self.open else { return Vec::new() };
        let on = o.loaded();
        let mut v = vec![
            Action::button(Act::Reply, t("plugin.mail.reader.reply"), ButtonKind::Secondary).with_icon(icons::reply).disabled(!on),
            Action::button(Act::Forward, t("plugin.mail.reader.forward"), ButtonKind::Ghost).with_icon(icons::forward).disabled(!on),
            Action::icon(Act::Archive, icons::archive, t("plugin.mail.reader.archive")).disabled(!on || self.roles.role(&o.folder) == "archive"),
            Action::icon(Act::Delete, icons::trash, t("plugin.mail.reader.delete")).disabled(!on),
            Action::icon(Act::Star, icons::star, t(if o.flagged { "plugin.mail.reader.unstar" } else { "plugin.mail.reader.star" })).active(o.flagged).disabled(!on),
            Action::icon(Act::More, icons::more, t("plugin.mail.reader.more")).disabled(!on).keep(),
        ];
        if !self.lay.stacked {
            v.push(Action::icon(Act::Close, icons::close, t("plugin.mail.reader.close")).keep());
        }
        v
    }

    pub fn pane_live(&self, p: Pane) -> bool {
        !self.panes.is_stacked() || self.panes.top() == p
    }

    fn any_menu(&self) -> bool {
        self.top.bar.menu_open()
    }

    fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        let from = if self.any_menu() { self.modal_from.min(self.hits.len()) } else { 0 };
        self.hits[from..].iter().rev().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h)
    }

    fn rect_of(&self, h: Hit) -> Option<R> {
        self.hits.iter().find(|(_, x)| *x == h).map(|(r, _)| *r)
    }

    fn mark_hit(&self, cx: &mut Cx<Self>, h: Hit) {
        if let Some(r) = self.rect_of(h) {
            let r = match h {
                Hit::Row(_) => (r.0, r.1 - 1.0, r.2, r.3 + 2.0),
                Hit::Act(Act::New | Act::Reply) => inflate(r, lite_ui::button::KEY_REACH),
                _ => inflate(r, 4.0),
            };
            cx.mark_area(self.id, r);
        }
    }

    // ---------- Painting ----------

    fn paint_all(&mut self, cv: &mut Canvas) {
        if self.w < 1.0 {
            return;
        }
        let th = theme::current();
        let bg = th.color("palette.panel");
        lite_ui::glass::fill_window(cv, bg);
        let mut hits = std::mem::take(&mut self.hits);
        hits.clear();
        if self.board {
            face::paint(self, cv, &mut hits);
        } else if self.setup.is_some() {
            self.paint_setup(cv, &mut hits);
        } else if self.lay.stacked {
            let area = (0.0, 0.0, self.w, self.h);
            match self.panes.frame(self.w) {
                Frame::Still(p) => self.paint_pane(cv, &mut hits, p),
                Frame::Slide { under, over, dx } => {
                    self.paint_pane(cv, &mut hits, under);
                    panes::edge(cv, area, dx);
                    let mut top = Vec::new();
                    cv.shifted(dx, 0.0, |cv| {
                        fill_rect(cv, area.0, area.1, area.2, area.3, bg);
                        self.paint_pane(cv, &mut top, over);
                    });
                }
            }
        } else {
            // Beside an open message the list is one ground with the side column.
            let (rail, list) = (self.lay.rail, self.lay.list);
            let side = if self.open.is_some() { (0.0, 0.0, list.0 + list.2, self.h) } else { rail };
            parts::side_ground(cv, side);
            if self.lay.with_reader {
                self.paint_pane(cv, &mut hits, Pane::Reader);
            }
            if list.2 > 0.0 {
                self.paint_pane(cv, &mut hits, Pane::List);
            }
            self.paint_pane(cv, &mut hits, Pane::Rail);
        }
        if !self.board {
            self.paint_top(cv, &mut hits);
        }
        self.modal_from = hits.len();
        self.paint_menus(cv, &mut hits);
        if let Some(c) = &mut self.compose {
            if self.board { c.paint_offers(cv, &mut self.text) } else { c.paint(cv, &mut self.text) }
        }
        if let Some(m) = &self.manager {
            m.paint(cv, &mut self.text);
        }
        if let Some(s) = &self.signature {
            s.paint(cv, &mut self.text);
        }
        let win = (0.0, 0.0, self.w, self.h);
        let dlg = [self.fx.get(Hit::Dlg(0)), self.fx.get(Hit::Dlg(1))];
        if let Some((c, _)) = &self.confirm {
            c.paint(cv, &mut self.text, win, dlg);
        }
        if let Some((p, _)) = &self.prompt {
            p.paint(cv, &mut self.text, win, dlg);
        }
        if let Some((m, _)) = &self.ctx {
            m.paint(cv, &mut self.text);
        }
        if let Some(f) = &self.setup {
            f.paint_select(cv, &mut self.text);
        }
        if let Some(fc) = &mut self.chooser {
            fc.paint(cv, &mut self.text);
        }
        self.toast.paint(cv, &mut self.text);
        self.hits = hits;
        self.want_images();
    }

    fn paint_pane(&mut self, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>, p: Pane) {
        match p {
            Pane::Rail => self.paint_rail(cv, hits),
            Pane::List => self.paint_list(cv, hits),
            Pane::Reader => self.paint_reader(cv, hits),
        }
    }

    fn paint_top(&mut self, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
        let fill = self.fill();
        hits.extend(self.top.hits().map(|(r, h)| (r, h.unwrap_or(Hit::More))));
        let title = self.open.as_ref().filter(|_| self.barred).map(|o| o.subject.clone()).unwrap_or_default();
        let mini = (!title.is_empty()).then_some(Mini { picture: None, title: &title });
        let fx = &self.fx;
        self.top.paint(cv, &mut self.text, &fill, mini, self.barred, |h| fx.get(h), fx.get(Hit::More));
        if let Some(s) = self.top.field {
            self.paint_search(cv, hits, s);
        }
    }

    fn paint_search(&mut self, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>, s: R) {
        hits.push((s, Hit::Search));
        let hint = if s.2 < 90.0 { "" } else { t("plugin.mail.search.placeholder") };
        let parts = field::search_bar(cv, &mut self.text, s, &self.search, hint, self.fx.get(Hit::Search), self.fx.get(Hit::SearchClear));
        if let Some(c) = parts.clear {
            hits.push((c, Hit::SearchClear));
        }
    }

    fn paint_menus(&mut self, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
        if self.top.bar.menu_open() {
            hits.extend(self.top.bar.menu_rows().map(|(r, i)| (r, Hit::MoreRow(i as u8))));
            let fill = self.fill();
            let fx = &self.fx;
            self.top.paint_menu(cv, &mut self.text, &fill, |i| fx.get(Hit::MoreRow(i as u8)));
        }
    }

    /// The setup form's content origin in the window.
    fn setup_origin(&self) -> (f32, f32) {
        let s = self.lay.setup;
        let fw = self.setup.as_ref().map(|f| f.width()).unwrap_or(0.0);
        (s.0 + ((s.2 - fw) / 2.0).round(), s.1 + setup_form_y() - self.setup_scroll.offset())
    }

    /// The onboarding page: no verified account yet (LiteAura's `renderSetup`).
    fn paint_setup(&mut self, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
        let s = self.lay.setup;
        hits.push((s, Hit::Setup));
        if !cv.visible(s.0, s.1, s.2, s.3) {
            return;
        }
        if !self.board {
            lite_ui::head::tone_down(cv, (0.0, 0.0, self.w, 280.0));
        }
        let o = self.setup_origin();
        let verify = !self.accounts.is_empty();
        let th = theme::current();
        let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
        let Mail { setup, text, setup_scroll, .. } = self;
        let Some(f) = setup else { return };
        let fw = f.width();
        let x = o.0;
        clipped_setup(cv, s, |cv| {
            let y = o.1 - setup_form_y() + 24.0;
            parts::tile(cv, (x, y, 44.0, 44.0));
            icons::mail(cv, x + 22.0, y + 22.0, 22.0, th.color("palette.accent"));
            let tx = x + 58.0;
            text.draw_fit(cv, t("plugin.mail.setup.kicker"), tx, (y + 10.0).round(), parts::SMALL, Weight::Bold, th.accent_ink(), fw - 58.0);
            let title = t(if verify { "plugin.mail.setup.verifyTitle" } else { "plugin.mail.setup.connectTitle" });
            text.draw_fit(cv, title, tx, (y + 35.0).round(), 24.0, Weight::Bold, fg, fw - 58.0);
            let body = t(if verify { "plugin.mail.setup.verifyBody" } else { "plugin.mail.setup.connectBody" });
            let mut lines = Vec::new();
            text.wrap(body, 13.0, Weight::Regular, fw - 58.0, &mut lines);
            let mut ly = y + 56.0;
            for (a, b) in lines.iter().take(4) {
                text.draw(cv, &body[*a..*b], tx, ly.round(), 13.0, Weight::Regular, muted);
                ly += lite_ui::theme::line(18.0);
            }
            f.paint(cv, text, o);
        });
        if setup_scroll.scrolls() {
            setup_scroll.paint_bar(cv, s);
        }
    }

    fn want_images(&mut self) {
        let mut reqs = Vec::new();
        self.reader_images(&mut reqs);
        let keys: Vec<images::Key> = reqs.iter().map(|r| (r.url.clone(), r.fit)).collect();
        if keys != self.wanted {
            self.wanted = keys;
            self.images.want(reqs);
        }
    }

    // ---------- Actions ----------

    pub fn set_focus(&mut self, cx: &mut Cx<Self>, f: Focus) {
        if self.focus == f {
            return;
        }
        self.search.focused = f == Focus::Search;
        self.focus = f;
        if self.board {
            return self.relayout(cx);
        }
        // The field takes the button's place, or gives it back.
        let fill = self.fill();
        self.top.layout(&self.text, self.w, &fill);
        self.lay.search = self.top.field.unwrap_or_default();
        cx.mark_area(self.id, (0.0, 0.0, self.w, top::H));
    }

    fn act(&mut self, cx: &mut Cx<Self>, a: Act) {
        let open = self.open_key();
        match a {
            Act::New => self.new_message(cx),
            Act::Unread | Act::Starred => {
                let f = if a == Act::Unread { Filter::Unread } else { Filter::Flagged };
                self.filter = if self.filter == f { Filter::All } else { f };
                self.clear_search();
                self.list_scroll.reset();
                self.load_rows(false);
                self.relayout(cx);
            }
            Act::Threads => {
                self.threads = !self.threads;
                self.save_prefs();
                self.clear_search();
                self.list_scroll.reset();
                self.load_rows(false);
                self.relayout(cx);
            }
            Act::Sync => self.sync_now(cx),
            Act::Accounts => self.open_manager(cx),
            Act::Reply => self.reply(Mode::Reply),
            Act::Forward => self.reply(Mode::Forward),
            Act::Archive | Act::Delete | Act::Star => {
                let Some((f, i)) = open else { return };
                match a {
                    Act::Archive => self.archive(cx, &f, &i),
                    Act::Delete => self.ask_delete(cx, &f, &i),
                    _ => self.toggle_star(cx, &f, &i),
                }
            }
            Act::More => {
                let r = face::anchor(self).or_else(|| self.rect_of(Hit::Act(Act::More))).unwrap_or((self.w - 40.0, top::H, 32.0, 32.0));
                let entries = self.message_menu();
                self.close_menus();
                let m = ContextMenu::open(&self.text, entries, r, (self.w, self.h));
                self.ctx = Some((m, CtxFor::Message));
                self.fx.reset();
                cx.mark(self.id);
            }
            Act::Close => {
                self.close_message();
                self.relayout(cx);
            }
        }
    }

    /// The reader's overflow (LiteAura's More menu): reply all, mark unread,
    /// move to a folder.
    fn message_menu(&self) -> Vec<Entry> {
        let mut v = vec![
            Entry::Item(MenuItem::new(cm::REPLY_ALL, t("plugin.mail.reader.replyAll"), "ui/reply")),
            Entry::Item(MenuItem::new(cm::UNREAD, t("plugin.mail.reader.markUnread"), "ui/mail")),
        ];
        if let Some(o) = &self.open {
            let targets: Vec<Entry> = self
                .folders
                .iter()
                .enumerate()
                .filter(|(_, f)| f.name != o.folder)
                .map(|(i, f)| Entry::Item(MenuItem::new(cm::MOVE + i as u32, model::folder_label(&f.name), icons::folder_icon(self.roles.role(&f.name), &f.name))))
                .collect();
            if !targets.is_empty() {
                v.push(Entry::Separator);
                v.push(Entry::Heading(t("plugin.mail.reader.moveTo").to_string()));
                v.extend(targets);
            }
        }
        v
    }

    fn close_menus(&mut self) -> bool {
        let a = self.top.bar.close_menu().is_some();
        let b = self.ctx.take().is_some();
        a || b
    }

    fn open_ctx(&mut self, cx: &mut Cx<Self>, entries: Vec<Entry>, what: CtxFor, x: f32, y: f32) {
        self.close_menus();
        let m = ContextMenu::at(&self.text, entries, x, y, (self.w, self.h));
        self.ctx = Some((m, what));
        self.fx.reset();
        cx.mark(self.id);
    }

    fn account_menu(&mut self, cx: &mut Cx<Self>) {
        let mut v: Vec<Entry> = Vec::new();
        if self.accounts.is_empty() {
            v.push(Entry::Heading(t("plugin.mail.menu.noAccounts").to_string()));
        }
        for (i, a) in self.accounts.iter().enumerate() {
            let state = if a.verified { t("plugin.mail.status.connected") } else { t("plugin.mail.status.notVerified") };
            let label = format!("{} · {state}", a.name());
            v.push(Entry::Item(MenuItem::new(cm::ACCOUNT + i as u32, label, "ui/mail").checked(self.account.as_deref() == Some(a.id.as_str()))));
        }
        v.push(Entry::Separator);
        v.push(Entry::Item(MenuItem::new(cm::MANAGE, t("plugin.mail.toolbar.accounts"), "ui/user")));
        self.close_menus();
        let m = ContextMenu::open(&self.text, v, self.lay.account, (self.w, self.h));
        self.ctx = Some((m, CtxFor::Accounts));
        self.fx.reset();
        cx.mark(self.id);
    }

    /// The right-click menu (LiteAura's `mailContextMenu`), for row `row`
    /// or the open message.
    fn window_ctx(&mut self, cx: &mut Cx<Self>, row: Option<usize>, x: f32, y: f32) {
        let has = self.current().is_some_and(|a| a.verified);
        let key = row.and_then(|i| self.rows.get(i)).map(|r| r.starred()).or_else(|| self.open.as_ref().map(|o| o.flagged));
        let unread = self.rows.iter().any(|r| r.unread());
        let msg = key.is_some();
        let flagged = key.unwrap_or(false);
        let item = |id, key: &'static str, icon, off: bool| Entry::Item(MenuItem::new(id, t(key), icon).disabled(off));
        let mut del = MenuItem::new(cm::DELETE, t("plugin.mail.ctx.deleteMessage"), "ui/trash").disabled(!msg);
        del.danger = true;
        let v = vec![
            item(cm::NEW, "plugin.mail.toolbar.newMessage", "ui/pencil", !has),
            item(cm::SYNC, "plugin.mail.toolbar.sync", "ui/refresh", !has),
            item(cm::MARK_ALL, "plugin.mail.ctx.markAllRead", "ui/check", !has || !unread),
            Entry::Separator,
            item(cm::REPLY, "plugin.mail.reader.reply", "ui/reply", !msg),
            item(cm::REPLY_ALL, "plugin.mail.reader.replyAll", "ui/reply", !msg),
            item(cm::STAR, if flagged { "plugin.mail.reader.unstar" } else { "plugin.mail.reader.star" }, "ui/star", !msg),
            item(cm::UNREAD, "plugin.mail.reader.markUnread", "ui/mail", !msg),
            item(cm::ARCHIVE, "plugin.mail.reader.archive", "ui/archive", !msg),
            Entry::Item(del),
        ];
        let what = match row {
            Some(i) => CtxFor::Row(i),
            None => CtxFor::Window,
        };
        self.open_ctx(cx, v, what, x, y);
    }

    fn ctx_action(&mut self, cx: &mut Cx<Self>, what: CtxFor, id: u32) {
        if let CtxFor::Accounts = what {
            if id == cm::MANAGE {
                return self.open_manager(cx);
            }
            if let Some(a) = id.checked_sub(cm::ACCOUNT).and_then(|i| self.accounts.get(i as usize)).map(|a| a.id.clone()) {
                self.switch_account(cx, &a);
            }
            return;
        }
        let target = match what {
            CtxFor::Row(i) => self.rows.get(i).map(|r| (r.folder.clone(), r.id.clone())),
            _ => self.open_key(),
        };
        if id >= cm::MOVE {
            if let (Some((f, i)), Some(to)) = (target, self.folders.get((id - cm::MOVE) as usize).map(|f| f.name.clone())) {
                self.move_to(cx, &f, &i, &to);
            }
            return;
        }
        // A reply works on the open message: open the row first.
        if matches!(id, cm::REPLY | cm::REPLY_ALL) {
            if let Some((f, i)) = &target {
                if self.open_key().as_ref() != Some(&(f.clone(), i.clone())) {
                    self.open_message(cx, f, i);
                }
            }
        }
        match (id, target) {
            (cm::NEW, _) => self.new_message(cx),
            (cm::SYNC, _) => self.sync_now(cx),
            (cm::MARK_ALL, _) => self.mark_all_read(cx),
            (cm::REPLY, _) => self.reply(Mode::Reply),
            (cm::REPLY_ALL, _) => self.reply(Mode::ReplyAll),
            (cm::STAR, Some((f, i))) => self.toggle_star(cx, &f, &i),
            (cm::UNREAD, Some((f, i))) => self.mark_unread(cx, &f, &i),
            (cm::ARCHIVE, Some((f, i))) => self.archive(cx, &f, &i),
            (cm::DELETE, Some((f, i))) => self.ask_delete(cx, &f, &i),
            _ => {}
        }
    }

    fn press(&mut self, cx: &mut Cx<Self>, hit: Hit, x: f32, y: f32, button: u32) {
        match hit {
            Hit::Search => {
                self.set_focus(cx, Focus::Search);
                let parts = field::search_parts(self.lay.search, !self.search.is_empty());
                self.search.click(&self.text, parts.field, x, 13.5);
                cx.mark_area(self.id, inflate(self.lay.search, 5.0));
            }
            Hit::SearchClear => {
                self.search.set("");
                self.set_focus(cx, Focus::Search);
                self.search_changed(cx, true);
            }
            Hit::AccountMenu => self.account_menu(cx),
            Hit::Act(a) => {
                self.close_menus();
                self.act(cx, a);
            }
            Hit::More => {
                let fill = self.fill();
                self.top.toggle_menu(&self.text, &fill, (self.w, self.h));
                self.fx.reset();
                cx.mark(self.id);
            }
            Hit::MoreRow(i) => {
                let chosen = self.top.menu_action(&self.fill(), i as usize);
                self.close_menus();
                cx.mark(self.id);
                if let Some(h) = chosen {
                    self.press(cx, h, x, y, button);
                }
            }
            Hit::Folder(i) => {
                if let Some(name) = self.rail.rows.get(i as usize).map(|r| r.folder.clone()) {
                    self.select_folder(cx, &name);
                }
            }
            Hit::Row(i) => {
                if button == BTN_RIGHT {
                    return self.window_ctx(cx, Some(i as usize), x, y);
                }
                if let Some(r) = self.rows.get(i as usize).cloned() {
                    self.open_message(cx, &r.folder, &r.id);
                }
            }
            Hit::Back(_) => {
                if self.panes.top() == Pane::Reader {
                    self.close_message();
                } else {
                    self.panes.back();
                }
                self.relayout(cx);
            }
            Hit::Body => {
                if button == BTN_LEFT {
                    self.press_body(x, y);
                } else {
                    self.window_ctx(cx, None, x, y);
                }
            }
            Hit::ShowRemote | Hit::TrustSender => {
                let trust = hit == Hit::TrustSender;
                let from = self.open.as_ref().map(|o| o.from_email.to_ascii_lowercase()).unwrap_or_default();
                if trust && !from.is_empty() && !self.prefs.trusted.contains(&from) {
                    self.prefs.trusted.push(from);
                    self.save_prefs();
                }
                if let Some(o) = &mut self.open {
                    o.allow_remote();
                }
                self.relayout(cx);
            }
            Hit::Attachment(i, open) => self.attachment(i as usize, open),
            Hit::ThreadItem(i) => {
                if let Some(o) = &mut self.open {
                    o.toggle_thread_item(i as usize);
                }
                self.relayout(cx);
            }
            Hit::Setup => {
                let o = self.setup_origin();
                let win = (self.w, self.h);
                let text = std::mem::take(&mut self.text);
                let ev = self.setup.as_mut().map(|f| f.press(&text, x - o.0, y - o.1, o, win)).unwrap_or(FEvent::None);
                self.text = text;
                self.form_event(cx, ev);
            }
            Hit::Dlg(_) => {}
        }
    }

    fn step_message(&mut self, cx: &mut Cx<Self>, step: i32) {
        let cur = self.selected.as_ref().and_then(|k| self.rows.iter().position(|r| r.folder == k.0 && r.id == k.1));
        let Some(next) = model::step_index(cur, step, self.rows.len()) else { return };
        if Some(next) == cur {
            return;
        }
        let r = self.rows[next].clone();
        self.open_message(cx, &r.folder, &r.id);
        self.reveal_row(next);
        if next + 10 >= self.rows.len() {
            self.load_more();
        }
    }

    fn key_search(&mut self, cx: &mut Cx<Self>, k: Key) {
        match k.code {
            code::ESC => {
                if self.search.is_empty() {
                    self.set_focus(cx, Focus::None);
                } else {
                    self.search.set("");
                    self.search_changed(cx, true);
                }
            }
            code::DOWN => {
                self.set_focus(cx, Focus::None);
                self.apply_search(cx);
                self.step_message(cx, 1);
            }
            _ => match self.search.key(k) {
                FieldEvent::Changed => self.search_changed(cx, false),
                FieldEvent::Submit => self.apply_search(cx),
                FieldEvent::Moved => cx.mark_area(self.id, inflate(self.lay.search, 2.0)),
                FieldEvent::Ignored => {}
            },
        }
    }

    fn key_plain(&mut self, cx: &mut Cx<Self>, k: Key) {
        let open = self.open_key();
        match k.code {
            code::ESC => {
                if self.panes.is_stacked() && self.panes.depth() > 1 {
                    if self.panes.top() == Pane::Reader {
                        self.close_message();
                    } else {
                        self.panes.back();
                    }
                    self.relayout(cx);
                } else if self.open.is_some() {
                    self.close_message();
                    self.relayout(cx);
                }
                return;
            }
            code::DOWN => return self.step_message(cx, 1),
            code::UP => return self.step_message(cx, -1),
            code::DELETE => {
                if let Some((f, i)) = open {
                    self.ask_delete(cx, &f, &i);
                }
                return;
            }
            code::PAGE_DOWN | code::PAGE_UP => {
                let dy = if k.code == code::PAGE_DOWN { 1.0 } else { -1.0 } * (self.lay.reader.3 - 60.0).max(60.0);
                if self.reader_scroll.by(dy) {
                    self.mark_scrolled(cx);
                }
                return;
            }
            code::ENTER => {
                if self.open.is_none() {
                    if let Some(r) = self.rows.first().cloned() {
                        self.open_message(cx, &r.folder, &r.id);
                    }
                }
                return;
            }
            _ => {}
        }
        match k.ch {
            Some('j') => self.step_message(cx, 1),
            Some('k') => self.step_message(cx, -1),
            Some('/') => self.set_focus(cx, Focus::Search),
            Some('c') | Some('n') => self.new_message(cx),
            Some('r') => self.reply(Mode::Reply),
            Some('a') => self.reply(Mode::ReplyAll),
            Some('f') => self.reply(Mode::Forward),
            Some('s') => self.act(cx, Act::Star),
            Some('e') => self.act(cx, Act::Archive),
            Some('u') => {
                if let Some((f, i)) = open {
                    self.mark_unread(cx, &f, &i);
                }
            }
            _ => {}
        }
    }

    fn paste(&mut self, cx: &mut Cx<Self>, s: &str) {
        if let Some(fc) = &mut self.chooser {
            let ev = fc.paste(s);
            return self.chooser_event(cx, ev);
        }
        if let Some((p, _)) = &mut self.prompt {
            p.field.insert(s.trim());
            return cx.mark(self.id);
        }
        if let Some(sig) = &mut self.signature {
            sig.editor.insert(s, &self.text);
            return cx.mark(self.id);
        }
        if let Some(m) = &mut self.manager {
            m.form.paste(s);
            return cx.mark(self.id);
        }
        if let Some(c) = &mut self.compose {
            let ev = c.paste(&self.text, s);
            return self.compose_event(cx, ev);
        }
        if let Some(f) = &mut self.setup {
            f.paste(s);
            return cx.mark(self.id);
        }
        if self.focus == Focus::Search {
            self.search.insert(s.replace(['\n', '\r'], " ").trim());
            self.search_changed(cx, false);
        }
    }

    fn chooser_event(&mut self, cx: &mut Cx<Self>, ev: ChooserEvent) {
        match ev {
            ChooserEvent::None => {}
            ChooserEvent::Repaint(Some(r)) => cx.mark_area(self.id, r),
            ChooserEvent::Repaint(None) => cx.mark(self.id),
            ChooserEvent::Cancel => {
                self.chooser = None;
                cx.mark(self.id);
            }
            ChooserEvent::Chosen(paths) => {
                self.chooser = None;
                let mut files = Vec::new();
                for p in paths {
                    match compose::read_file(&p) {
                        Ok(f) => files.push(f),
                        Err(e) => self.error(e),
                    }
                }
                let fits = self.compose.as_mut().map(|c| c.add_files(files)).unwrap_or(true);
                if !fits {
                    self.error(lite_mail_core::attach::too_large().to_string());
                }
                self.touch_compose();
                face::attached(self);
                if let Some(c) = &mut self.compose {
                    c.layout(&self.text, self.w, self.h);
                }
                cx.mark(self.id);
            }
        }
    }

    /// The list scrolled: the next page loads near the end.
    fn list_scrolled(&mut self, cx: &mut Cx<Self>) {
        cx.mark_scroll(self.id, self.lay.list_body, &self.list_scroll);
        let off = self.list_scroll.offset();
        if (self.rows.len() as i64) < self.total && off + self.lay.list_body.3 > self.list.height - 600.0 {
            self.load_more();
        }
    }

    /// `open <account> <folder> <id>` (the widget, a notification).
    fn open_command(&mut self, cx: &mut Cx<Self>, args: &str) {
        let parts: Vec<&str> = args.split_whitespace().collect();
        if parts.len() < 3 || !self.accounts.iter().any(|a| a.id == parts[0]) {
            return;
        }
        let id = parts[parts.len() - 1];
        let folder = parts[1..parts.len() - 1].join(" ");
        self.switch_account(cx, parts[0]);
        self.select_folder(cx, &folder);
        self.open_message(cx, &folder, id);
    }

    /// `debug <what>`: the screenshot tests drive the window through these.
    fn debug(&mut self, cx: &mut Cx<Self>, d: &str) {
        match d.split_whitespace().collect::<Vec<_>>().as_slice() {
            ["open", n] => {
                if let Some(r) = n.parse::<usize>().ok().and_then(|i| self.rows.get(i)).cloned() {
                    self.open_message(cx, &r.folder, &r.id);
                }
            }
            ["subject", rest @ ..] => {
                let s = rest.join(" ");
                if let Some(r) = self.rows.iter().find(|r| r.subject.contains(&s)).cloned() {
                    self.open_message(cx, &r.folder, &r.id);
                }
            }
            ["compose"] => self.new_message(cx),
            ["reply"] => self.reply(Mode::Reply),
            ["forward"] => self.reply(Mode::Forward),
            ["remote"] => self.press(cx, Hit::ShowRemote, 0.0, 0.0, BTN_LEFT),
            ["back"] => self.press(cx, Hit::Back(Pane::Reader), 0.0, 0.0, BTN_LEFT),
            ["folder", f] => self.select_folder(cx, f),
            ["scroll", dy] => {
                if dy.parse().is_ok_and(|dy| self.reader_scroll.by(dy)) {
                    self.mark_reader(cx);
                }
            }
            ["threads"] => self.act(cx, Act::Threads),
            ["accounts"] => self.open_manager(cx),
            ["search", rest @ ..] => {
                self.search.set(&rest.join(" "));
                self.apply_search(cx);
            }
            ["type", rest @ ..] => {
                let s = rest.join(" ");
                self.paste(cx, &s);
            }
            _ => {}
        }
    }

    fn menu_list(&self) -> Vec<(Act, chrome::MenuEntry)> {
        let mut v = chrome::from_actions(&self.head_actions());
        v.extend(chrome::from_actions(&self.reader_actions()));
        use chrome::{Spot, Title};
        let message = || Spot::own(t("plugin.mail.reader.eyebrow"));
        chrome::arrange(v, |a| match a {
            Act::New => Spot::new(Title::File).keys("Ctrl+N"),
            Act::Sync => Spot::new(Title::File).keys("Ctrl+R"),
            Act::Accounts => Spot::new(Title::App),
            Act::Unread | Act::Starred => Spot::new(Title::View),
            Act::Threads => Spot::new(Title::View).line(),
            Act::Archive => message().line(),
            Act::More | Act::Close => message().line(),
            Act::Reply | Act::Forward | Act::Delete | Act::Star => message(),
        })
    }

    fn pointer_dialog(&mut self, cx: &mut Cx<Self>, ev: Pointer) {
        let (cancel_r, ok_r) = match (&self.confirm, &self.prompt) {
            (Some((c, _)), _) => (c.cancel_r, c.ok_r),
            (_, Some((p, _))) => (p.cancel_r, p.ok_r),
            _ => return,
        };
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                let h = if inside(cancel_r, x, y) {
                    Some(Hit::Dlg(0))
                } else if inside(ok_r, x, y) {
                    Some(Hit::Dlg(1))
                } else {
                    None
                };
                if !self.fx.hover(h).is_empty() {
                    cx.mark(self.id);
                }
            }
            Pointer::Press { button: BTN_LEFT, x, y } => {
                if let Some((p, what)) = &mut self.prompt {
                    let what = *what;
                    match p.press(&self.text, x, y) {
                        DialogEvent::Submit => {
                            let v = p.value().to_string();
                            self.prompt = None;
                            self.link_chosen(cx, what, &v);
                        }
                        DialogEvent::Cancel => self.prompt = None,
                        _ => {}
                    }
                    cx.mark(self.id);
                    return;
                }
                if inside(ok_r, x, y) {
                    if let Some((_, what)) = self.confirm.take() {
                        cx.mark(self.id);
                        self.confirmed(cx, what);
                    }
                } else if inside(cancel_r, x, y) {
                    self.confirm = None;
                    cx.mark(self.id);
                }
            }
            _ => {}
        }
    }

    fn pointer_ctx(&mut self, cx: &mut Cx<Self>, ev: Pointer) {
        let Some((m, _)) = &mut self.ctx else { return };
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                if m.pointer(&self.text, x, y) {
                    cx.mark_area(self.id, inflate(m.area(), 4.0));
                }
            }
            Pointer::Press { x, y, .. } => match m.click(&self.text, x, y) {
                Click::Item(cmd) => {
                    let what = self.ctx.take().map(|(_, w)| w);
                    cx.mark(self.id);
                    if let Some(w) = what {
                        self.ctx_action(cx, w, cmd);
                    }
                }
                Click::Inside => cx.mark(self.id),
                Click::Outside => {
                    self.ctx = None;
                    self.fx.reset();
                    cx.mark(self.id);
                }
            },
            _ => {}
        }
    }
}

/// Clips painting to `r` (the setup page).
fn clipped_setup(cv: &mut Canvas, r: R, f: impl FnOnce(&mut Canvas)) {
    lite_ui::canvas::clipped(cv, r, f);
}

impl Mail {
    /// The window controls sit on the header; a card over the window (the
    /// compose, the accounts, a dialog, the file chooser) hides them, so
    /// they never draw over it (a narrow window's card covers the header).
    fn sync_controls(&mut self, cx: &mut Cx<Self>) {
        let card = self.compose.is_some() || self.manager.is_some() || self.signature.is_some() || self.confirm.is_some() || self.prompt.is_some() || self.chooser.is_some();
        cx.set_window_controls(self.id, if card || self.board { None } else { Some(top::CY) });
    }

    fn pointer_in(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        if let Pointer::Enter { x, y } | Pointer::Motion { x, y } = ev {
            self.pointer = (x, y);
        }
        let mods = cx.modifiers();
        if let Some(fc) = &mut self.chooser {
            let ev = fc.pointer(&self.text, ev, mods);
            return self.chooser_event(cx, ev);
        }
        if self.ctx.is_some() {
            return self.pointer_ctx(cx, ev);
        }
        if self.confirm.is_some() || self.prompt.is_some() {
            return self.pointer_dialog(cx, ev);
        }
        if let Some(s) = &mut self.signature {
            let e = s.pointer(&self.text, ev, mods.1);
            return self.signature_event(cx, e);
        }
        if let Some(m) = &mut self.manager {
            let e = m.pointer(&self.text, ev);
            return self.manager_event(cx, e);
        }
        if face::pointer(self, cx, ev) {
            return;
        }
        if let Some(c) = self.compose.as_mut().filter(|c| c.board.is_none() || c.dragging() || inside(c.card(), self.pointer.0, self.pointer.1) || c.ac.is_open()) {
            let e = c.pointer(&self.text, ev, mods.1);
            return self.compose_event(cx, e);
        }
        if self.setup.as_ref().is_some_and(|f| f.select.is_some()) {
            if let Pointer::Press { x, y, .. } = ev {
                self.press(cx, Hit::Setup, x, y, BTN_LEFT);
            }
            return;
        }
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                let h = self.hit_at(x, y).filter(|h| !matches!(h, Hit::Body | Hit::Setup));
                for c in self.fx.hover(h) {
                    self.mark_hit(cx, c);
                }
                if self.setup.is_some() {
                    let o = self.setup_origin();
                    if self.setup.as_mut().is_some_and(|f| f.hover(x - o.0, y - o.1, x, y)) {
                        cx.mark(id);
                    }
                }
            }
            Pointer::Leave => {
                for c in self.fx.hover(None) {
                    self.mark_hit(cx, c);
                }
            }
            Pointer::Press { button: button @ (BTN_LEFT | BTN_RIGHT), x, y } => {
                if self.panes.running() {
                    self.panes.settle();
                    self.layout();
                    cx.mark(id);
                    return;
                }
                let in_menu = self.top.bar.menu_contains(x, y);
                if self.any_menu() && !in_menu {
                    self.close_menus();
                    self.fx.reset();
                    cx.mark(id);
                    return;
                }
                match self.hit_at(x, y) {
                    Some(h) => {
                        if h != Hit::Search && self.focus == Focus::Search {
                            self.set_focus(cx, Focus::None);
                        }
                        self.press(cx, h, x, y, button)
                    }
                    None if y < top::H => {
                        self.set_focus(cx, Focus::None);
                        if button == BTN_LEFT {
                            cx.begin_move(id);
                        }
                    }
                    None => {
                        self.set_focus(cx, Focus::None);
                        if button == BTN_RIGHT {
                            self.window_ctx(cx, None, x, y);
                        }
                    }
                }
            }
            Pointer::Scroll { dy } => {
                let (x, y) = self.pointer;
                let l = &self.lay;
                if self.setup.is_some() {
                    if self.setup_scroll.by(dy) {
                        cx.mark(id);
                    }
                } else if inside(l.rail, x, y) && self.pane_live(Pane::Rail) && !(l.stacked && self.panes.top() != Pane::Rail) {
                    if self.rail_scroll.by(dy) {
                        cx.mark_scroll(id, self.lay.folders, &self.rail_scroll);
                    }
                } else if inside(l.list_body, x, y) && self.pane_live(Pane::List) && (!l.stacked || self.panes.top() == Pane::List) {
                    if self.list_scroll.by(dy) {
                        self.list_scrolled(cx);
                    }
                } else if inside(l.reader, x, y) && self.pane_live(Pane::Reader) && self.reader_scroll.by(dy) {
                    self.mark_scrolled(cx);
                }
            }
            _ => {}
        }
    }

    fn key_in(&mut self, cx: &mut Cx<Self>, k: Key) {
        if let Some(fc) = &mut self.chooser {
            let ev = fc.key(k);
            return self.chooser_event(cx, ev);
        }
        if self.ctx.is_some() || self.any_menu() {
            if k.code == code::ESC {
                self.close_menus();
                self.fx.reset();
                cx.mark(self.id);
            }
            return;
        }
        if let Some((_, what)) = &self.confirm {
            match k.code {
                code::ESC => {
                    self.confirm = None;
                    cx.mark(self.id);
                }
                code::ENTER => {
                    let what = what.clone();
                    self.confirm = None;
                    cx.mark(self.id);
                    self.confirmed(cx, what);
                }
                _ => {}
            }
            return;
        }
        if k.ctrl && k.letter == Some('v') && (self.prompt.is_some() || self.manager.is_some() || (self.compose.is_none() && self.signature.is_none())) {
            return self.request_paste(cx);
        }
        if let Some((p, what)) = &mut self.prompt {
            let what = *what;
            match p.key(k) {
                DialogEvent::Submit => {
                    let v = p.value().to_string();
                    self.prompt = None;
                    self.link_chosen(cx, what, &v);
                }
                DialogEvent::Cancel => self.prompt = None,
                _ => {}
            }
            return cx.mark(self.id);
        }
        if let Some(s) = &mut self.signature {
            let e = s.key(&self.text, k);
            return self.signature_event(cx, e);
        }
        if let Some(m) = &mut self.manager {
            let e = m.key(&self.text, k);
            return self.manager_event(cx, e);
        }
        if face::key(self, cx, &k) {
            return;
        }
        if let Some(c) = self.compose.as_mut().filter(|c| c.board.is_none() || c.focus.is_some()) {
            let e = c.key(&self.text, k);
            return self.compose_event(cx, e);
        }
        if self.setup.is_some() {
            let text = std::mem::take(&mut self.text);
            let e = self.setup.as_mut().map(|f| f.key(&text, k)).unwrap_or(FEvent::None);
            self.text = text;
            return self.form_event(cx, e);
        }
        if k.ctrl && !k.alt {
            match k.letter {
                Some('f') => self.set_focus(cx, Focus::Search),
                Some('r') => self.sync_now(cx),
                Some('n') => self.new_message(cx),
                _ => {}
            }
            return;
        }
        match self.focus {
            Focus::Search => self.key_search(cx, k),
            Focus::None => self.key_plain(cx, k),
        }
    }
}

impl App for Mail {
    fn window_menu(&self, _id: Id) -> Vec<chrome::MenuEntry> {
        chrome::numbered(self.menu_list())
    }

    fn window_menu_run(&mut self, cx: &mut Cx<Self>, _id: Id, action: u32) {
        if let Some(a) = chrome::pick(self.menu_list(), action) {
            self.act(cx, a);
            cx.mark(self.id);
        }
        self.sync_controls(cx);
    }

    fn targets(&self, _id: Id, out: &mut lite_ui::nav::Targets) {
        out.hits(&self.hits);
    }

    /// Tab takes the address that is offered.
    fn own_key(&self, _id: Id, k: &Key) -> bool {
        k.code == lite_ui::keys::code::TAB && self.compose.as_ref().is_some_and(|c| c.ac.is_open())
    }

    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        self.paint_all(cv);
    }

    fn configured(&mut self, cx: &mut Cx<Self>, _id: Id, w: u32, h: u32) {
        self.w = w as f32;
        self.h = h as f32;
        self.close_menus();
        // On a board the panes are widgets, never one over the other.
        self.panes.resize(if self.board { f32::MAX } else { self.w });
        self.layout();
        let (text, w, h) = (&self.text, self.w, self.h);
        if let Some(c) = &mut self.compose {
            c.layout(text, w, h);
        }
        if let Some(m) = &mut self.manager {
            m.layout(text, w, h);
        }
        if let Some(s) = &mut self.signature {
            s.layout(text, w, h);
        }
        if let Some((c, _)) = &mut self.confirm {
            c.layout(text, w, h);
        }
        if let Some((p, _)) = &mut self.prompt {
            p.layout(text, w, h);
        }
        if let Some(fc) = &mut self.chooser {
            fc.layout(text, w, h);
        }
        if let Some(cmd) = self.open_later.take() {
            self.message(cx, &cmd);
        }
        self.sync_controls(cx);
    }

    /// `show` (a second start), `open <account> <folder> <id>` (a widget or
    /// a notification), `folder <account> <folder>`, `compose` (the widget's
    /// pencil), `refresh` (data changed elsewhere: the MCP server).
    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        if self.w < 1.0 && msg != "show" {
            self.open_later = Some(msg.to_string());
            return;
        }
        if let Some(args) = msg.strip_prefix("open ") {
            self.open_command(cx, args);
        } else if let Some(args) = msg.strip_prefix("folder ") {
            let parts: Vec<&str> = args.split_whitespace().collect();
            if parts.len() >= 2 && self.accounts.iter().any(|a| a.id == parts[0]) {
                let f = parts[1..].join(" ");
                self.switch_account(cx, parts[0]);
                self.select_folder(cx, &f);
            }
        } else if msg == "compose" {
            self.new_message(cx);
        } else if msg.starts_with("mailto:") {
            self.mail_link(cx, msg);
        } else if msg == "refresh" {
            self.reload_all(cx, true);
        } else if let Some(d) = msg.strip_prefix("debug ") {
            self.debug(cx, d);
        }
        self.sync_controls(cx);
    }

    fn close_requested(&mut self, cx: &mut Cx<Self>, id: Id) {
        // What was typed stays a draft: written before the process leaves.
        if let Some(c) = self.compose.as_ref().filter(|c| !c.done && c.needs_save(true)) {
            let d = c.draft(true);
            let acct = c.account_id.clone();
            let _ = self.svc.block_on(async move {
                let db = service::db();
                let a = mail::resolve_account(db, USER, Some(&acct))?;
                drafts::save(db, USER, &a, d).await
            });
        }
        cx.destroy(id);
        cx.quit();
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        self.pointer_in(cx, id, ev);
        self.sync_controls(cx);
    }

    fn key(&mut self, cx: &mut Cx<Self>, k: Key) {
        self.key_in(cx, k);
        self.sync_controls(cx);
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        let now = Instant::now();
        face::tick(self, cx);
        if self.panes.tick() {
            cx.mark(self.id);
        }
        if let Some(r) = self.toast.rect {
            if self.toast.expire(now) {
                cx.mark_area(self.id, inflate(r, 14.0));
            }
        }
        if self.toast_new {
            self.toast_new = false;
            if let Some(old) = self.toast.rect {
                cx.mark_area(self.id, inflate(old, 14.0));
            }
            let r = self.toast.place(&self.text, self.w, self.h);
            cx.mark_area(self.id, inflate(r, 14.0));
        }
        if self.search_due.is_some_and(|d| now >= d) {
            self.apply_search(cx);
        }
        if self.compose.as_ref().and_then(|c| c.save_due).is_some_and(|d| now >= d) {
            self.save_draft(false);
        }
        if self.syncing.is_some() {
            cx.mark_area(self.id, self.lay.status);
        }
        let running = self.fx.running();
        self.fx_running = !running.is_empty();
        for h in running {
            self.mark_hit(cx, h);
        }
        if let Some(c) = &mut self.compose {
            for r in c.tick() {
                cx.mark_area(self.id, r);
            }
        }
        if self.manager.as_mut().is_some_and(|m| m.running()) || self.signature.as_mut().is_some_and(|s| s.running()) {
            cx.mark(self.id);
        }
        if self.pane_live(Pane::Rail) {
            cx.mark_scroll(self.id, self.lay.folders, &self.rail_scroll);
        }
        if self.list_scroll.running() {
            self.list_scrolled(cx);
        } else if self.pane_live(Pane::List) {
            cx.mark_scroll(self.id, self.lay.list_body, &self.list_scroll);
        }
        if self.pane_live(Pane::Reader) {
            self.mark_scrolled(cx);
        }
        if self.setup_scroll.running() {
            cx.mark(self.id);
        }
        if let Some(fc) = &mut self.chooser {
            let ev = fc.tick();
            self.chooser_event(cx, ev);
            self.sync_controls(cx);
        }
    }

    fn animating(&self, _id: Id) -> bool {
        self.panes.running()
            || self.face.as_ref().is_some_and(|f| f.loom.moving())
            || self.fx_running
            || self.syncing.is_some()
            || self.rail_scroll.running()
            || self.list_scroll.running()
            || self.reader_scroll.running()
            || self.setup_scroll.running()
            || self.compose.as_ref().is_some_and(|c| c.animating())
            || self.chooser.as_ref().is_some_and(|fc| fc.animating())
    }

    fn wake_in(&self) -> Option<Duration> {
        let now = Instant::now();
        [self.toast.deadline(), self.search_due, self.compose.as_ref().and_then(|c| c.save_due)]
            .into_iter()
            .flatten()
            .min()
            .map(|t| t.saturating_duration_since(now) + Duration::from_millis(5))
            .into_iter()
            .chain(self.face.as_ref().map(|f| f.loom.wake_in()))
            .min()
    }

    fn fds(&self) -> Vec<BorrowedFd<'_>> {
        let mut v = vec![self.svc.fd(), self.images.fd()];
        if let Some(c) = &self.clip {
            v.push(c.fd());
            v.extend(c.paste_fd());
        }
        v
    }

    fn fd_ready(&mut self, cx: &mut Cx<Self>, index: usize) {
        match index {
            0 => {
                self.worker(cx);
                self.sync_controls(cx);
            }
            1 => {
                if self.images.take() {
                    let sizes = &self.images.sizes;
                    if self.open.as_mut().is_some_and(|o| o.apply_sizes(sizes)) {
                        self.layout_reader();
                    }
                    cx.mark_area(self.id, self.lay.reader);
                }
            }
            2 => {
                if let Some(c) = self.clip.as_mut() {
                    c.dispatch();
                }
            }
            _ => {
                if let Some(s) = self.clip.as_mut().and_then(|c| c.paste_ready()) {
                    self.paste(cx, &s);
                }
            }
        }
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        self.images.clear();
        self.wanted.clear();
        self.relayout(cx);
    }
}

/// Opens the window's database (created on first use) under
/// `~/.local/share/lite/mail`, with the password key beside it.
pub fn open_db() -> (Db, PathBuf) {
    let dir = lite_core::paths::data_dir("mail");
    crypto::set_key_file(dir.join("mail.key"));
    let path = dir.join("mail.db");
    let db = Db::open_file(&path).unwrap_or_else(|e| {
        eprintln!("{APP}: {}: {e}", path.display());
        std::process::exit(1);
    });
    if let Err(e) = db.migrate(MIGRATIONS) {
        eprintln!("{APP}: migrations: {e}");
    }
    small_page_cache(&db);
    (db, path)
}

/// SQLite keeps up to 2 MB of pages per connection by default; the window
/// reads 60 rows at a time and the file is in the kernel's cache anyway, so
/// each connection keeps 512 KB.
fn small_page_cache(db: &Db) {
    let _ = db.execute("PRAGMA cache_size=-512", &[]);
}

/// glibc gives each thread that allocates its own arena, kept after use; the
/// mail worker's threads share two (musl, the packaged build, has no arenas).
fn few_malloc_arenas() {
    #[cfg(target_env = "gnu")]
    // SAFETY: mallopt only sets a tunable of the allocator.
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 2);
    }
}

fn main() {
    // What reads the HTML of a mail, apart from everything else.
    if std::env::args().nth(1).as_deref() == Some(lite_mail_page::FLAG) {
        lite_mail_page::serve();
    }
    // `lite-mail --mcp`: the MCP server on stdin/stdout, no window.
    if std::env::args().nth(1).as_deref() == Some(lite_mcp::FLAG) {
        std::process::exit(mcp::run());
    }
    let t0 = Instant::now();
    lite_core::theme::init();
    i18n::load(APP, include_str!("../i18n/en.json"));
    let args: Vec<String> = std::env::args().skip(1).collect();
    let line = args.join(" ");
    let cmd = match args.first().map(String::as_str) {
        Some("--widgets") => {
            let (db, _) = open_db();
            return widget::run(db);
        }
        None | Some("show") => "show".to_string(),
        Some("refresh") | Some("compose") => line.clone(),
        Some(m) if m.get(..7).is_some_and(|s| s.eq_ignore_ascii_case("mailto:")) => format!("mailto:{}", &line[7..]),
        Some("open") if args.len() >= 4 => line.clone(),
        Some("folder") if args.len() >= 3 => line.clone(),
        Some("debug") => std::process::exit(if app::send(APP, &line) { 0 } else { 1 }),
        _ => {
            eprintln!("usage: {APP} [open <account> <folder> <id> | folder <account> <folder> | compose | <mailto:link> | refresh | --widgets | --mcp]");
            std::process::exit(2);
        }
    };
    if app::send(APP, &cmd) {
        return;
    }
    few_malloc_arenas();
    let (db, db_path) = open_db();
    // The worker's own connection (WAL: the window's reads never wait for a sync).
    let worker_db = Db::open_file(&db_path).unwrap_or_else(|e| {
        eprintln!("{APP}: {}: {e}", db_path.display());
        std::process::exit(1);
    });
    small_page_cache(&worker_db);
    let svc = Service::new(Arc::new(worker_db)).unwrap_or_else(|e| {
        eprintln!("{APP}: {e}");
        std::process::exit(1);
    });
    let images = images::Images::new().unwrap_or_else(|e| {
        eprintln!("{APP}: {e}");
        std::process::exit(1);
    });
    let prefs = load_prefs();
    let timing = std::env::var_os("LITE_MAIL_TIMING").is_some();
    app::run(APP, |cx: &mut Cx<Mail>| {
        let id = cx.open_window(WindowSpec { app_id: APP, title: t("plugin.mail.app").to_string(), size: (1040, 640), min_size: (320, 400) });
        let face = face::Face::wanted().map(Box::new);
        let board = face.is_some();
        cx.set_window_controls(id, if board { None } else { Some(top::CY) });
        if !board {
            cx.set_tint(id, Some(OWN));
        }
        let mut search = TextField::new("");
        search.max_len = 200;
        let threads = prefs.threads;
        let mut me = Mail {
            id,
            w: 0.0,
            h: 0.0,
            text: Text::new(),
            db,
            svc,
            accounts: Vec::new(),
            account: None,
            configured: false,
            folders: Vec::new(),
            roles: Roles::default(),
            starred: 0,
            folder: "INBOX".into(),
            rows: Vec::new(),
            total: 0,
            filter: Filter::All,
            threads,
            query: String::new(),
            search,
            search_due: None,
            selected: None,
            open: None,
            open_gen: 0,
            rail: rail::RailLay::default(),
            rail_scroll: Scroll::default(),
            list: list::ListLay::default(),
            list_scroll: Scroll::default(),
            reader_scroll: Scroll::default(),
            panes: PaneStack::new(&[Pane::Rail, Pane::List, Pane::Reader]),
            top: Top::default(),
            barred: false,
            lay: Lay::default(),
            hits: Vec::new(),
            modal_from: 0,
            fx: Fades::default(),
            fx_running: false,
            pointer: (0.0, 0.0),
            focus: Focus::None,
            setup: None,
            setup_scroll: Scroll::default(),
            manager: None,
            signature: None,
            compose: None,
            compose_gen: 0,
            confirm: None,
            prompt: None,
            chooser: None,
            ctx: None,
            toast: Toast::default(),
            toast_new: false,
            images,
            wanted: Vec::new(),
            clip: Clipboard::connect(),
            prefs,
            version: 0,
            book: AddressBook::new(500),
            contacts: contacts::Contacts::new(),
            open_later: (cmd != "show").then(|| cmd.clone()),
            empty: Empty::default(),
            syncing: None,
            face,
            board,
        };
        me.load_accounts();
        me.load_folders();
        me.load_rows(false);
        me.refresh_in_background();
        // A narrow window opens on the list.
        me.panes.show(Pane::List);
        if timing {
            eprintln!("{APP}: state ready in {:.1} ms", t0.elapsed().as_secs_f64() * 1000.0);
        }
        me
    });
}
