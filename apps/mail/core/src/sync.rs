//! Incremental sync between the account's IMAP folders and the local cache,
//! and the server-side actions (flags, move, archive, delete).
//!
//! A folder sync costs one STATUS when nothing changed. Otherwise it uses
//! the RFC 3501 checkpoint (UIDVALIDITY + UIDNEXT) to fetch only new UIDs,
//! CONDSTORE (`CHANGEDSINCE <HIGHESTMODSEQ>`) for flag changes when the
//! server has it, and one `UID SEARCH` over the cached range to notice
//! expunged mail. New messages come down whole in a few batched
//! `UID FETCH ... BODY.PEEK[]` commands, and every row of a sync is written
//! in one transaction.
//!
//! The window learns about changes from a per-user version counter
//! (`changes`): every bump calls the listener the app installed
//! ([`set_listener`]), so the window reads the database again when told,
//! with no poll. Background work (a session thread saw INBOX change, a stale
//! folder refreshed while it is shown) runs on the runtime the app installed
//! ([`install`]), with the app's own database connection.
//!
//! Ported by hand from LiteAura's host module: its plugin context became
//! [`install`], its plugin runtime the app's tokio runtime.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::{json, Value as Json};
use lite_compat::db::Db;
use lite_compat::errors::AppError;

use crate::cache::{self, Folder, SyncState};
use crate::imap::{self, Conn, Fetched, FolderInfo, MailboxState};
use crate::mail::{self, Account};
use crate::session;

/// Bytes of raw mail per FETCH command (and at most this many messages).
const FETCH_CHUNK_BYTES: usize = 8 * 1024 * 1024;
const FETCH_CHUNK_COUNT: usize = 25;
/// Re-list the account's folders when the stored list is older than this.
pub const FOLDERS_MAX_AGE_SECS: i64 = 15 * 60;
/// A folder synced less than this long ago is served from the cache as is.
pub const FRESH_SECS: i64 = 60;

/// What background work runs with: the database connection and the runtime.
struct Ctx {
    db: Arc<Db>,
    rt: tokio::runtime::Handle,
}

static CTX: OnceLock<Ctx> = OnceLock::new();

/// What a change bump tells the app: the new version and the mail that just
/// arrived in an INBOX with it (empty for any other change).
pub type Listener = Box<dyn Fn(u64, usize) + Send + Sync>;

static LISTENER: OnceLock<Listener> = OnceLock::new();

/// Keep the database and the runtime for work started by the session
/// threads and for background refreshes. Call once, before any session runs.
pub fn install(db: Arc<Db>, rt: tokio::runtime::Handle) {
    let _ = CTX.set(Ctx { db, rt });
}

/// Called after every change bump with the version and how much new mail
/// came with it (the window reads [`changes`] then).
pub fn set_listener(f: Listener) {
    let _ = LISTENER.set(f);
}

/// The installed database connection, once [`install`] ran.
pub fn shared_db() -> Option<&'static Db> {
    CTX.get().map(|c| &*c.db)
}

// ── change notifications for the window ──────────────────────

/// A message that just arrived in an INBOX (what the window notifies).
#[derive(Debug, Clone)]
struct NewMail {
    version: u64,
    account_id: String,
    folder: String,
    uid: String,
    from: String,
    subject: String,
}

#[derive(Default)]
struct Changes {
    version: u64,
    recent: Vec<NewMail>,
}

fn changes_map() -> &'static Mutex<HashMap<String, Changes>> {
    static M: OnceLock<Mutex<HashMap<String, Changes>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Something in the user's cache changed: bump their version.
pub fn bump(user_id: &str) {
    bump_with(user_id, Vec::new());
}

fn bump_with(user_id: &str, new_mail: Vec<NewMail>) {
    let fresh = new_mail.len();
    let v = {
        let mut map = changes_map().lock().unwrap_or_else(|e| e.into_inner());
        let entry = map.entry(user_id.to_string()).or_default();
        entry.version += 1;
        let v = entry.version;
        for mut m in new_mail {
            m.version = v;
            entry.recent.push(m);
        }
        let len = entry.recent.len();
        if len > 50 {
            entry.recent.drain(..len - 50);
        }
        v
    };
    if let Some(f) = LISTENER.get() {
        f(v, fresh);
    }
}

/// The user's change version, the mail that arrived after `since`, and the
/// unread count of every account's INBOX (from the local folder list).
pub fn changes(db: &Db, user_id: &str, since: Option<u64>) -> Result<Json, AppError> {
    let (version, recent) = {
        let map = changes_map().lock().unwrap_or_else(|e| e.into_inner());
        match map.get(user_id) {
            Some(c) => (
                c.version,
                c.recent
                    .iter()
                    .filter(|m| since.map(|s| m.version > s).unwrap_or(false))
                    .map(|m| json!({ "account_id": m.account_id, "folder": m.folder, "id": m.uid, "from": m.from, "subject": m.subject }))
                    .collect::<Vec<_>>(),
            ),
            None => (0, Vec::new()),
        }
    };
    let mut inbox = serde_json::Map::new();
    for a in mail::list_accounts(db, user_id)? {
        let unread = cache::folders(db, user_id, &a.id)?
            .into_iter()
            .find(|f| f.name == "INBOX")
            .map(|f| f.unread)
            .unwrap_or(0);
        inbox.insert(a.id.clone(), json!({ "unread": unread, "watching": session::is_running(&a.id) }));
    }
    Ok(json!({ "version": version, "new": recent, "accounts": inbox }))
}

// ── folders ──────────────────────────────────────────────────

/// List the account's folders on the server and store them.
pub async fn refresh_folders(db: &Db, user_id: &str, a: &Account) -> Result<Vec<Folder>, AppError> {
    let listed: Vec<FolderInfo> = session::with_conn(user_id, a, |c| c.list_folders()).await?;
    cache::replace_folders(db, user_id, &a.id, &listed)?;
    bump(user_id);
    cache::folders(db, user_id, &a.id)
}

/// The account's folders from the local list. Lists them on the server
/// when there is no list yet (or `force`); refreshes a stale list in the
/// background and answers with the stored one meanwhile.
pub async fn folders(db: &Db, user_id: &str, a: &Account, force: bool) -> Result<Vec<Folder>, AppError> {
    let age = cache::folders_age_secs(db, user_id, &a.id)?;
    match age {
        None => refresh_folders(db, user_id, a).await,
        Some(_) if force => refresh_folders(db, user_id, a).await,
        Some(age) => {
            if age > FOLDERS_MAX_AGE_SECS {
                let (user, acct) = (user_id.to_string(), a.clone());
                spawn(async move {
                    if let Some(db) = shared_db() {
                        if let Err(e) = refresh_folders(db, &user, &acct).await {
                            tracing::warn!("mail: background folder refresh failed: {e}");
                        }
                    }
                });
            }
            cache::folders(db, user_id, &a.id)
        }
    }
}

/// Folder for a role (`\Archive`, `\Trash`, `\Drafts`, `\Sent`).
pub async fn role_folder(db: &Db, user_id: &str, a: &Account, role: &str) -> Result<Option<String>, AppError> {
    let list = folders(db, user_id, a, false).await?;
    Ok(cache::folder_for_role(&list, role))
}

// ── folder sync ──────────────────────────────────────────────

/// What one sync job brought back from the server.
#[derive(Default)]
struct Delta {
    unchanged: bool,
    purge: bool,
    fetched: Vec<Fetched>,
    gone: Vec<u32>,
    flags: Vec<Fetched>,
    state: SyncState,
}

fn state_of(st: &MailboxState, unseen: u32) -> SyncState {
    SyncState {
        uidvalidity: st.uidvalidity,
        uidnext: st.uidnext,
        highest_modseq: st.highest_modseq,
        server_total: st.exists,
        server_unread: unseen,
    }
}

/// The IMAP half of a sync (runs on the session thread).
fn sync_job(c: &mut Conn, folder: &str, prior: Option<SyncState>, cached: Vec<u32>, missing: Vec<u32>, cap: usize) -> Result<Delta, AppError> {
    let status = c.status(folder)?;
    let condstore = c.has("CONDSTORE") && status.highest_modseq > 0;
    let fresh = prior.map(|p| p.uidvalidity != 0 && p.uidvalidity == status.uidvalidity).unwrap_or(false);
    if let Some(p) = prior.filter(|_| fresh) {
        let same_shape = p.uidnext == status.uidnext && p.server_total == status.exists;
        // Without CONDSTORE, flag changes are invisible to STATUS: fetch them.
        if same_shape && condstore && p.highest_modseq == status.highest_modseq && missing.is_empty() {
            let mut state = p;
            state.server_unread = status.unseen;
            return Ok(Delta { unchanged: true, state, ..Default::default() });
        }
    }

    let sel = c.select(folder)?;
    let mut d = Delta { state: state_of(&sel, status.unseen), ..Default::default() };
    let mut to_fetch: Vec<u32>;
    if !fresh {
        // First sync, or UIDVALIDITY changed: every cached UID is void.
        d.purge = !cached.is_empty();
        let all = c.all_uids()?;
        to_fetch = all.iter().rev().take(cap).copied().collect();
    } else {
        let p = prior.unwrap_or_default();
        to_fetch = Vec::new();
        if sel.uidnext > p.uidnext || p.uidnext == 0 {
            let start = p.uidnext.max(1);
            // `N:*` always includes the highest UID, even below N.
            let mut new: Vec<u32> = c.uids_in(&format!("{start}:*"))?.into_iter().filter(|u| *u >= start).collect();
            new.reverse();
            new.truncate(cap);
            to_fetch.extend(new);
        }
        if let Some(min) = cached.first().copied() {
            let range = format!("{min}:*");
            let present: HashSet<u32> = c.uids_in(&range)?.into_iter().collect();
            d.gone = cached.iter().copied().filter(|u| !present.contains(u)).collect();
            let since = if condstore && p.highest_modseq > 0 { Some(p.highest_modseq) } else { None };
            if since.is_none() || p.highest_modseq != sel.highest_modseq {
                let cached_set: HashSet<u32> = cached.iter().copied().collect();
                d.flags = c
                    .fetch_flags(&range, since)?
                    .into_iter()
                    .filter(|f| cached_set.contains(&f.uid))
                    .collect();
            }
            for m in missing {
                if present.contains(&m) && !to_fetch.contains(&m) {
                    to_fetch.push(m);
                }
            }
        }
    }
    if to_fetch.is_empty() {
        return Ok(d);
    }

    // Sizes first: whole messages in bounded batches, oversized ones by header.
    let meta = c.fetch_meta(&imap::uid_set(&to_fetch))?;
    let mut big: Vec<u32> = Vec::new();
    let mut batch: Vec<u32> = Vec::new();
    let mut batch_bytes = 0usize;
    let mut batches: Vec<Vec<u32>> = Vec::new();
    for m in &meta {
        let size = m.size as usize;
        if size > mail::MAX_MESSAGE_BYTES {
            big.push(m.uid);
            continue;
        }
        if !batch.is_empty() && (batch_bytes + size > FETCH_CHUNK_BYTES || batch.len() >= FETCH_CHUNK_COUNT) {
            batches.push(std::mem::take(&mut batch));
            batch_bytes = 0;
        }
        batch.push(m.uid);
        batch_bytes += size;
    }
    if !batch.is_empty() {
        batches.push(batch);
    }
    for b in batches {
        match c.fetch_full(&imap::uid_set(&b)) {
            Ok(mut got) => d.fetched.append(&mut got),
            // One bad batch (a message expunged mid-sync, a parse error on
            // the server side) must not lose the rest of the folder.
            Err(e) => tracing::warn!("mail sync: skipping {} message(s) in {folder}: {e}", b.len()),
        }
    }
    if !big.is_empty() {
        match c.fetch_headers(&imap::uid_set(&big)) {
            Ok(mut got) => d.fetched.append(&mut got),
            Err(e) => tracing::warn!("mail sync: skipping large messages in {folder}: {e}"),
        }
    }
    Ok(d)
}

fn sync_locks() -> &'static Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>> {
    static L: OnceLock<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>> = OnceLock::new();
    L.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Sync one folder into the local cache. Concurrent syncs of the same
/// folder queue behind each other (the second is then a cheap no-op).
pub async fn sync_folder(db: &Db, user_id: &str, a: Account, folder: String) -> Result<Json, AppError> {
    let folder = cache::canon_folder(&folder);
    let lock = {
        let mut map = sync_locks().lock().unwrap_or_else(|e| e.into_inner());
        map.entry(format!("{}\u{0}{}", a.id, folder)).or_default().clone()
    };
    let _guard = lock.lock().await;

    let prior = cache::sync_state(db, user_id, &a.id, &folder)?.filter(|s| s.uidvalidity != 0);
    let cached = cache::cached_uid_nums(db, user_id, &a.id, &folder)?;
    let missing: Vec<u32> = cache::uids_missing_body(db, user_id, &a.id, &folder)?
        .into_iter()
        .filter_map(|u| u.parse().ok())
        .collect();
    let f = folder.clone();
    let delta = session::with_conn(user_id, &a, move |c| sync_job(c, &f, prior, cached, missing, cache::MAX_SYNC)).await?;

    if delta.unchanged {
        cache::save_sync_state(db, user_id, &a.id, &folder, &delta.state)?;
        cache::set_folder_counts(db, user_id, &a.id, &folder, delta.state.server_total as i64, delta.state.server_unread as i64)?;
        let total = cache::total(db, user_id, &a.id, &folder)?;
        return Ok(json!({ "account": a.email, "folder": folder, "synced": 0, "new": 0, "repaired": 0, "removed": 0, "flags": 0, "total": total, "unchanged": true }));
    }

    // Parse off the runtime thread: a few hundred messages is real CPU.
    let fetched = delta.fetched;
    let parsed: Vec<(Fetched, Option<Json>)> = mail::blocking(move || {
        Ok(fetched
            .into_iter()
            .map(|mut f| {
                let msg = f.raw.take().and_then(|raw| mail::parse_message(&f.uid.to_string(), &raw).ok());
                (f, msg)
            })
            .collect())
    })
    .await?;

    // A purge drops every cached UID: what is not fetched again leaves the
    // search index after the batch (see below).
    let purged: HashSet<String> = if delta.purge { cache::cached_uids(db, user_id, &a.id, &folder)? } else { HashSet::new() };
    let known: HashSet<String> = if delta.purge { HashSet::new() } else { cache::cached_uids(db, user_id, &a.id, &folder)? };
    let first_sync = prior.is_none();
    let mut new_mail: Vec<NewMail> = Vec::new();
    let mut new_count = 0usize;
    let mut repaired = 0usize;
    let mut flag_changes = 0usize;
    let gone: Vec<String> = delta.gone.iter().map(|u| u.to_string()).collect();
    cache::batch(db, || {
        if delta.purge {
            cache::purge_folder(db, user_id, &a.id, &folder)?;
        }
        for (f, msg) in &parsed {
            let Some(msg) = msg else { continue };
            let uid = f.uid.to_string();
            let row = cache::row_from_parsed(&uid, msg, f.has_flag("\\Seen"), f.has_flag("\\Flagged"), f.has_flag("\\Answered"), f.size as i64);
            cache::upsert(db, user_id, &a.id, &folder, &row)?;
            if known.contains(&uid) {
                repaired += 1;
            } else {
                new_count += 1;
                if !first_sync && folder == "INBOX" && !f.has_flag("\\Seen") {
                    new_mail.push(NewMail {
                        version: 0,
                        account_id: a.id.clone(),
                        folder: folder.clone(),
                        uid: uid.clone(),
                        from: msg["from"].get(0).and_then(Json::as_str).unwrap_or("").to_string(),
                        subject: msg["subject"].as_str().unwrap_or("").to_string(),
                    });
                }
            }
        }
        cache::delete_uids(db, user_id, &a.id, &folder, &gone)?;
        for f in &delta.flags {
            flag_changes += cache::update_flags(db, user_id, &a.id, &folder, &f.uid.to_string(), f.has_flag("\\Seen"), f.has_flag("\\Flagged"), f.has_flag("\\Answered"))?;
        }
        cache::save_sync_state(db, user_id, &a.id, &folder, &delta.state)?;
        cache::set_folder_counts(db, user_id, &a.id, &folder, delta.state.server_total as i64, delta.state.server_unread as i64)?;
        Ok(())
    })?;

    if new_count + repaired + gone.len() + flag_changes > 0 || delta.purge {
        bump_with(user_id, new_mail);
    }
    // The desktop search: what was written, in batches; what a purge dropped
    // for good. `delete_uids` already sent the expunged ones.
    let written: Vec<String> = parsed.iter().filter(|(_, m)| m.is_some()).map(|(f, _)| f.uid.to_string()).collect();
    let written_set: HashSet<&String> = written.iter().collect();
    let dropped: Vec<String> = purged
        .iter()
        .filter(|u| !written_set.contains(u))
        .map(|u| crate::search::key(&a.id, &folder, u))
        .collect();
    crate::search::gone(user_id, dropped);
    crate::search::refresh(db, user_id, &a.id, &folder, &written);
    let total = cache::total(db, user_id, &a.id, &folder)?;
    Ok(json!({
        "account": a.email,
        "folder": folder,
        "synced": parsed.len(),
        "new": new_count,
        "repaired": repaired,
        "removed": gone.len(),
        "flags": flag_changes,
        "total": total,
    }))
}

/// Make sure a folder is in the cache before reading it: sync now when it
/// was never synced, in the background when the last sync is older than
/// `FRESH_SECS` (the caller answers from the cache meanwhile).
pub async fn ensure_fresh(db: &Db, user_id: &str, a: &Account, folder: &str, wait: bool) -> Result<(), AppError> {
    if folder == cache::STARRED {
        return Ok(());
    }
    let never = cache::sync_state(db, user_id, &a.id, folder)?.map(|s| s.uidvalidity == 0).unwrap_or(true)
        && cache::total(db, user_id, &a.id, folder)? == 0;
    if never || wait && !cache::synced_recently(db, user_id, &a.id, folder, FRESH_SECS)? {
        sync_folder(db, user_id, a.clone(), folder.to_string()).await?;
        return Ok(());
    }
    if !cache::synced_recently(db, user_id, &a.id, folder, FRESH_SECS)? {
        let (user, acct, f) = (user_id.to_string(), a.clone(), folder.to_string());
        spawn(async move {
            if let Some(db) = shared_db() {
                if let Err(e) = sync_folder(db, &user, acct, f).await {
                    tracing::warn!("mail: background sync failed: {e}");
                }
            }
        });
    }
    Ok(())
}

/// Most never-cached folders one folder-less search backfills (each is capped
/// by `cache::MAX_SYNC` messages). Later searches pick up the rest.
const SEARCH_BACKFILL_FOLDERS: usize = 8;

/// Fill the local cache before a search. With `folder`, that folder; without
/// one, INBOX and up to `SEARCH_BACKFILL_FOLDERS` never-synced folders that
/// have mail on the server (from the stored folder list: no LIST per search).
pub async fn backfill_for_search(db: &Db, user_id: &str, a: &Account, folder: Option<&str>) -> Result<(), AppError> {
    ensure_fresh(db, user_id, a, folder.unwrap_or("INBOX"), false).await?;
    if folder.is_some() {
        return Ok(());
    }
    let list = folders(db, user_id, a, false).await?;
    let mut synced = 0usize;
    for name in search_backfill_candidates(&list) {
        if synced >= SEARCH_BACKFILL_FOLDERS {
            break;
        }
        if cache::sync_state(db, user_id, &a.id, &name)?.is_some() {
            continue;
        }
        synced += 1;
        if let Err(e) = sync_folder(db, user_id, a.clone(), name.clone()).await {
            tracing::warn!("mail search: skipping folder {name}: {e}");
        }
    }
    Ok(())
}

/// Folders worth backfilling for a search: every named folder except INBOX
/// (already handled) and folders the server reports empty.
fn search_backfill_candidates(folders: &[Folder]) -> Vec<String> {
    folders
        .iter()
        .filter(|f| f.total != 0)
        .map(|f| f.name.clone())
        .filter(|n| !n.trim().is_empty() && cache::canon_folder(n) != "INBOX")
        .collect()
}

/// A session thread saw INBOX change: sync it on the plugin runtime.
pub fn on_inbox_change(user_id: String, account_id: String) {
    spawn(async move {
        let Some(db) = shared_db() else { return };
        let a = match mail::load_account(db, &user_id, &account_id) {
            Ok(a) => a,
            Err(_) => {
                session::stop(&account_id);
                return;
            }
        };
        if let Err(e) = sync_folder(db, &user_id, a, "INBOX".into()).await {
            tracing::warn!("mail: INBOX sync after a change failed: {e}");
        }
    });
}

/// Start the watch for every verified account (plugin load).
pub fn start_all(db: &Db) {
    match mail::all_verified_accounts(db) {
        Ok(list) => {
            for (user, a) in list {
                session::ensure(&user, &a);
            }
        }
        Err(e) => tracing::warn!("mail: could not start the mail sessions: {e}"),
    }
}

/// Queue a future on the installed runtime from any thread (dropped when
/// nothing is installed: a test without a runtime).
pub fn spawn<F>(fut: F)
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    if let Some(c) = CTX.get() {
        c.rt.spawn(fut);
    }
}

// ── actions ──────────────────────────────────────────────────

fn parse_uids(ids: &[String]) -> Result<Vec<u32>, AppError> {
    ids.iter()
        .map(|s| s.trim().parse::<u32>().map_err(|_| AppError::BadRequest(format!("invalid message id {s}"))))
        .collect()
}

/// Set or clear a flag (`seen`, `flagged`, `answered`) on messages: the
/// cache first (the window updates at once), then the server. A server
/// failure puts the cache back.
pub async fn set_flag(db: &Db, user_id: &str, a: &Account, folder: &str, ids: Vec<String>, flag: &str, on: bool) -> Result<usize, AppError> {
    let atom = imap::flag_atom(flag).ok_or_else(|| AppError::BadRequest(format!("unknown flag {flag}")))?;
    let folder = cache::canon_folder(folder);
    let uids = parse_uids(&ids)?;
    // Only rows that actually change move the unread count.
    let mut changing: Vec<String> = Vec::new();
    for id in &ids {
        if let Some((seen, flagged, answered)) = cache::flags_of(db, user_id, &a.id, &folder, id)? {
            let cur = match flag {
                "seen" => seen,
                "flagged" => flagged,
                _ => answered,
            };
            if cur != on {
                changing.push(id.clone());
            }
        }
    }
    cache::set_flag(db, user_id, &a.id, &folder, &ids, flag, on)?;
    if flag == "seen" && !changing.is_empty() {
        let delta = changing.len() as i64 * if on { -1 } else { 1 };
        cache::adjust_folder_unread(db, user_id, &a.id, &folder, delta)?;
    }
    bump(user_id);
    let f = folder.clone();
    let result = session::with_conn(user_id, a, move |c| c.store(&f, &uids, atom, on)).await;
    if let Err(e) = result {
        cache::set_flag(db, user_id, &a.id, &folder, &changing, flag, !on)?;
        if flag == "seen" && !changing.is_empty() {
            let delta = changing.len() as i64 * if on { 1 } else { -1 };
            cache::adjust_folder_unread(db, user_id, &a.id, &folder, delta)?;
        }
        bump(user_id);
        return Err(e);
    }
    Ok(ids.len())
}

/// Server counts of two folders after a move.
fn counts_after(c: &mut Conn, folders: &[&str]) -> Vec<(String, MailboxState)> {
    folders.iter().filter_map(|f| c.status(f).ok().map(|s| (f.to_string(), s))).collect()
}

fn apply_counts(db: &Db, user_id: &str, a: &Account, counts: &[(String, MailboxState)]) -> Result<(), AppError> {
    for (f, s) in counts {
        cache::set_folder_counts(db, user_id, &a.id, f, s.exists as i64, s.unseen as i64)?;
    }
    Ok(())
}

/// Move messages to another folder (MOVE, or COPY + expunge).
pub async fn move_messages(db: &Db, user_id: &str, a: &Account, folder: &str, ids: Vec<String>, to: &str) -> Result<Json, AppError> {
    let folder = cache::canon_folder(folder);
    let to = cache::canon_folder(to);
    if folder == to {
        return Err(AppError::BadRequest("the messages are already in that folder".into()));
    }
    let known = folders(db, user_id, a, false).await?;
    if !known.iter().any(|f| f.name == to) {
        return Err(AppError::BadRequest(format!("no folder named {to}")));
    }
    let uids = parse_uids(&ids)?;
    let (from_c, to_c) = (folder.clone(), to.clone());
    let counts = session::with_conn(user_id, a, move |c| {
        c.move_uids(&from_c, &to_c, &uids)?;
        Ok(counts_after(c, &[&from_c, &to_c]))
    })
    .await?;
    cache::delete_uids(db, user_id, &a.id, &folder, &ids)?;
    apply_counts(db, user_id, a, &counts)?;
    bump(user_id);
    // The destination shows the moved mail without waiting for a manual sync.
    if cache::sync_state(db, user_id, &a.id, &to)?.is_some() {
        let (user, acct, dest) = (user_id.to_string(), a.clone(), to.clone());
        spawn(async move {
            if let Some(db) = shared_db() {
                let _ = sync_folder(db, &user, acct, dest).await;
            }
        });
    }
    Ok(json!({ "moved": ids.len(), "from": folder, "to": to }))
}

/// Archive: move to the account's Archive folder (SPECIAL-USE `\Archive`,
/// Gmail's `\All`, or a folder called Archive, created when missing).
pub async fn archive(db: &Db, user_id: &str, a: &Account, folder: &str, ids: Vec<String>) -> Result<Json, AppError> {
    let target = match role_folder(db, user_id, a, "\\Archive").await? {
        Some(t) => t,
        None => {
            session::with_conn(user_id, a, |c| c.create_folder("Archive")).await?;
            refresh_folders(db, user_id, a).await?;
            "Archive".to_string()
        }
    };
    if cache::canon_folder(folder) == target {
        return Err(AppError::BadRequest("these messages are already archived".into()));
    }
    move_messages(db, user_id, a, folder, ids, &target).await
}

/// Delete: move to Trash; from Trash itself (or with no Trash folder),
/// remove for good.
pub async fn delete(db: &Db, user_id: &str, a: &Account, folder: &str, ids: Vec<String>) -> Result<Json, AppError> {
    let folder = cache::canon_folder(folder);
    let trash = role_folder(db, user_id, a, "\\Trash").await?;
    if let Some(t) = trash.filter(|t| *t != folder) {
        let mut r = move_messages(db, user_id, a, &folder, ids, &t).await?;
        r["deleted"] = json!(true);
        r["trash"] = json!(t);
        return Ok(r);
    }
    let uids = parse_uids(&ids)?;
    let f = folder.clone();
    let counts = session::with_conn(user_id, a, move |c| {
        c.expunge_uids(&f, &uids)?;
        Ok(counts_after(c, &[&f]))
    })
    .await?;
    cache::delete_uids(db, user_id, &a.id, &folder, &ids)?;
    apply_counts(db, user_id, a, &counts)?;
    bump(user_id);
    Ok(json!({ "deleted": true, "permanent": true, "count": ids.len(), "from": folder }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_backfills_named_non_inbox_folders_with_mail() {
        let f = |name: &str, total: i64| Folder { name: name.into(), special_use: String::new(), total, unread: 0 };
        let list = vec![f("INBOX", 10), f("inbox", 3), f("Archive", 40), f("Empty", 0), f("", 5)];
        assert_eq!(search_backfill_candidates(&list), vec!["Archive".to_string()]);
    }

    #[test]
    fn change_versions_report_new_mail_after_a_version() {
        let db = crate::cache::tests::test_db();
        let user = "changes-test-user";
        let before = changes(&db, user, None).unwrap()["version"].as_u64().unwrap();
        bump_with(user, vec![NewMail { version: 0, account_id: "a".into(), folder: "INBOX".into(), uid: "5".into(), from: "Ann".into(), subject: "Hi".into() }]);
        let after = changes(&db, user, Some(before)).unwrap();
        assert_eq!(after["version"].as_u64().unwrap(), before + 1);
        assert_eq!(after["new"][0]["subject"], "Hi");
        let again = changes(&db, user, Some(before + 1)).unwrap();
        assert!(again["new"].as_array().unwrap().is_empty());
    }
}
