//! Low-level IMAP operations on one long-lived connection.
//!
//! `io-email`'s shared API opens a mailbox (SELECT) before every call and
//! knows nothing of UIDVALIDITY, HIGHESTMODSEQ, SPECIAL-USE or IDLE. The sync
//! engine needs all of those, so this module drives the io-imap client that
//! `io-email` wraps directly. Everything here is blocking: it runs on the
//! account's session thread (see `session.rs`), never on the plugin runtime.

use std::collections::{BTreeMap, HashSet};
use std::num::{NonZeroU32, NonZeroU64};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use io_email::client::EmailClientStd;
use io_email::flag::types::{Flag, FlagOp};
use io_email::imap::client::ImapClientStd;
use io_imap::coroutine::{ImapCoroutine, ImapCoroutineState};
use io_imap::rfc2177::idle::{ImapIdle, ImapIdleOptions, ImapIdleYield};
use io_imap::types::command::{FetchModifier, SelectParameter};
use io_imap::types::core::Vec1;
use io_imap::types::fetch::{MacroOrMessageDataItemNames, MessageDataItem, MessageDataItemName};
use io_imap::types::flag::{Flag as ImapFlag, FlagFetch, FlagNameAttribute};
use io_imap::types::mailbox::{ListMailbox, Mailbox as ImapMailbox};
use io_imap::types::response::Data;
use io_imap::types::search::SearchKey;
use io_imap::types::sequence::SequenceSet;
use io_imap::types::status::{StatusDataItem, StatusDataItemName};
use pimalaya_stream::std::stream::StreamStd;

use lite_compat::errors::AppError;

use crate::mail::{self, Account};

/// Socket read timeout for ordinary commands. io-imap's 5 s default is too
/// short for a slow provider answering a large FETCH.
const COMMAND_READ_TIMEOUT: Duration = Duration::from_secs(45);
/// Read timeout while idling: how often the wake flag is looked at. Each tick
/// wakes the thread of every idling account; a second keeps an action on the
/// idle connection snappy enough without four wakeups a second per account.
const IDLE_TICK: Duration = Duration::from_millis(1000);
/// A DONE that gets no answer within this long means the link is dead.
const IDLE_DONE_GRACE: Duration = Duration::from_secs(30);

/// One authenticated IMAP connection plus what the session knows about it.
pub struct Conn {
    client: EmailClientStd,
    /// Upper-cased capability atoms (`IDLE`, `MOVE`, `CONDSTORE`, ...).
    pub caps: HashSet<String>,
    /// The mailbox currently SELECTed on this connection, if any.
    selected: Option<String>,
    pub last_used: Instant,
}

/// What a SELECT (or STATUS) says about a mailbox.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MailboxState {
    pub uidvalidity: u32,
    pub uidnext: u32,
    pub exists: u32,
    pub unseen: u32,
    pub highest_modseq: u64,
}

/// One LIST row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderInfo {
    pub name: String,
    /// RFC 6154 attribute (`\Archive`, `\Drafts`, ...) or "".
    pub special_use: String,
    pub total: u32,
    pub unread: u32,
}

/// One message from a FETCH: flags, size and (when asked) the raw bytes.
#[derive(Debug, Clone, Default)]
pub struct Fetched {
    pub uid: u32,
    pub flags: Vec<String>,
    pub size: u32,
    pub modseq: u64,
    pub raw: Option<Vec<u8>>,
}

impl Fetched {
    pub fn has_flag(&self, flag: &str) -> bool {
        self.flags.iter().any(|f| f.eq_ignore_ascii_case(flag))
    }
}

/// How an IDLE ended.
#[derive(Debug, PartialEq, Eq)]
pub enum IdleEnd {
    /// The server reported a change (new mail, expunge, flags).
    Changed,
    /// Someone queued a job: the wake flag was raised.
    Woken,
    /// The refresh interval passed with nothing to report.
    Timeout,
}

fn err(what: &str, e: impl std::fmt::Display) -> AppError {
    AppError::BadRequest(format!("{what}: {e}"))
}

fn mailbox(name: &str) -> Result<ImapMailbox<'static>, AppError> {
    io_email::imap::convert::parse_mailbox(name).map_err(|_| AppError::BadRequest(format!("invalid mailbox name {name}")))
}

fn seq(spec: &str) -> Result<SequenceSet, AppError> {
    SequenceSet::try_from(spec).map_err(|_| AppError::BadRequest(format!("invalid UID set {spec}")))
}

/// `1,4,9:12` style UID set (sorted, ranges collapsed).
pub fn uid_set(uids: &[u32]) -> String {
    let mut v: Vec<u32> = uids.iter().copied().filter(|u| *u > 0).collect();
    v.sort_unstable();
    v.dedup();
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < v.len() {
        let start = v[i];
        let mut end = start;
        while i + 1 < v.len() && v[i + 1] == end + 1 {
            i += 1;
            end = v[i];
        }
        out.push(if start == end { start.to_string() } else { format!("{start}:{end}") });
        i += 1;
    }
    out.join(",")
}

fn flag_names(flags: &[FlagFetch<'_>]) -> Vec<String> {
    flags
        .iter()
        .filter_map(|f| match f {
            FlagFetch::Flag(flag) => Some(flag.to_string()),
            _ => None,
        })
        .collect()
}

fn mailbox_name(m: &ImapMailbox<'_>) -> String {
    match m {
        ImapMailbox::Inbox => "INBOX".to_string(),
        ImapMailbox::Other(other) => String::from_utf8_lossy(other.inner().as_ref()).into_owned(),
    }
}

/// RFC 6154 special-use attribute among a LIST row's attributes.
pub fn special_use_of(attrs: &[String]) -> String {
    const KNOWN: [&str; 7] = ["\\All", "\\Archive", "\\Drafts", "\\Flagged", "\\Junk", "\\Sent", "\\Trash"];
    for a in attrs {
        if let Some(k) = KNOWN.iter().find(|k| k.eq_ignore_ascii_case(a)) {
            return (*k).to_string();
        }
    }
    String::new()
}

impl Conn {
    /// Connect and log in (fresh TLS + LOGIN), then raise the read timeout.
    pub fn connect(a: &Account) -> Result<Self, AppError> {
        let client = mail::connect_imap(a)?;
        let mut conn = Conn { client, caps: HashSet::new(), selected: None, last_used: Instant::now() };
        let caps: HashSet<String> = conn
            .imap()?
            .capabilities
            .iter()
            .map(|c| c.to_string().to_ascii_uppercase())
            .collect();
        conn.caps = caps;
        // The shared-API calls must not SELECT on their own: this connection
        // tracks the selected mailbox itself.
        conn.imap()?.auto_select = false;
        conn.set_read_timeout(COMMAND_READ_TIMEOUT);
        Ok(conn)
    }

    fn imap(&mut self) -> Result<&mut ImapClientStd, AppError> {
        self.client
            .imap
            .as_mut()
            .ok_or_else(|| AppError::Internal("IMAP client missing".into()))
    }

    pub fn has(&self, cap: &str) -> bool {
        self.caps.contains(cap)
    }

    fn set_read_timeout(&mut self, timeout: Duration) {
        if let Ok(imap) = self.imap() {
            if let Some(s) = imap.inner.stream.as_any_mut().downcast_mut::<StreamStd>() {
                let _ = s.set_read_timeout(Some(timeout));
            }
        }
    }

    pub fn noop(&mut self) -> Result<(), AppError> {
        self.last_used = Instant::now();
        self.imap()?.inner.noop().map_err(|e| err("IMAP NOOP failed", e))
    }

    /// LIST every mailbox, with STATUS counts for the selectable ones.
    pub fn list_folders(&mut self) -> Result<Vec<FolderInfo>, AppError> {
        self.last_used = Instant::now();
        let reference: ImapMailbox<'static> = "".try_into().map_err(|_| AppError::Internal("mailbox".into()))?;
        let pattern: ListMailbox<'static> = "*".try_into().map_err(|_| AppError::Internal("pattern".into()))?;
        let rows = self
            .imap()?
            .inner
            .list(reference, pattern)
            .map_err(|e| err("list mailboxes failed", e))?;
        let mut out = Vec::new();
        for (mbox, _delim, attrs) in rows {
            if attrs.contains(&FlagNameAttribute::Noselect) {
                continue;
            }
            let attrs: Vec<String> = attrs.iter().map(|a| a.to_string()).collect();
            if attrs.iter().any(|a| a.eq_ignore_ascii_case("\\NonExistent")) {
                continue;
            }
            let name = mailbox_name(&mbox);
            let mut info = FolderInfo { name: name.clone(), special_use: special_use_of(&attrs), total: 0, unread: 0 };
            if let Ok(st) = self.status(&name) {
                info.total = st.exists;
                info.unread = st.unseen;
            }
            out.push(info);
        }
        Ok(out)
    }

    /// STATUS: counts and the UID/modseq checkpoint without selecting.
    pub fn status(&mut self, folder: &str) -> Result<MailboxState, AppError> {
        self.last_used = Instant::now();
        let mut names = vec![
            StatusDataItemName::Messages,
            StatusDataItemName::Unseen,
            StatusDataItemName::UidNext,
            StatusDataItemName::UidValidity,
        ];
        if self.has("CONDSTORE") {
            names.push(StatusDataItemName::HighestModSeq);
        }
        let mbox = mailbox(folder)?;
        let items = self
            .imap()?
            .inner
            .status(mbox, names)
            .map_err(|e| err("mailbox status failed", e))?;
        let mut st = MailboxState::default();
        for item in items {
            match item {
                StatusDataItem::Messages(n) => st.exists = n,
                StatusDataItem::Unseen(n) => st.unseen = n,
                StatusDataItem::UidNext(n) => st.uidnext = n.get(),
                StatusDataItem::UidValidity(n) => st.uidvalidity = n.get(),
                StatusDataItem::HighestModSeq(n) => st.highest_modseq = n,
                _ => {}
            }
        }
        Ok(st)
    }

    /// SELECT `folder` (with CONDSTORE when the server has it).
    pub fn select(&mut self, folder: &str) -> Result<MailboxState, AppError> {
        self.last_used = Instant::now();
        let condstore = self.has("CONDSTORE");
        let mbox = mailbox(folder)?;
        let imap = self.imap()?;
        let data = if condstore {
            imap.inner.run(io_imap::rfc3501::select::ImapMailboxSelect::new(
                mbox,
                io_imap::rfc3501::select::ImapMailboxSelectOptions { parameters: vec![SelectParameter::CondStore] },
            ))
        } else {
            imap.inner.select(mbox)
        };
        let data = match data {
            Ok(d) => d,
            Err(e) => {
                self.selected = None;
                return Err(err(&format!("open folder {folder} failed"), e));
            }
        };
        self.selected = Some(folder.to_string());
        Ok(MailboxState {
            uidvalidity: data.uid_validity.map(NonZeroU32::get).unwrap_or(0),
            uidnext: data.uid_next.map(NonZeroU32::get).unwrap_or(0),
            exists: data.exists.unwrap_or(0),
            unseen: 0,
            highest_modseq: data.highest_mod_seq.unwrap_or(0),
        })
    }

    /// SELECT only when another mailbox (or none) is selected.
    pub fn ensure_selected(&mut self, folder: &str) -> Result<(), AppError> {
        if self.selected.as_deref() != Some(folder) {
            self.select(folder)?;
        }
        Ok(())
    }

    /// `UID SEARCH` → matching UIDs (ascending).
    pub fn uid_search(&mut self, key: SearchKey<'static>) -> Result<Vec<u32>, AppError> {
        self.last_used = Instant::now();
        let mut uids: Vec<u32> = self
            .imap()?
            .inner
            .search(Vec1::from(key), true)
            .map_err(|e| err("search failed", e))?
            .into_iter()
            .map(NonZeroU32::get)
            .collect();
        uids.sort_unstable();
        Ok(uids)
    }

    /// UIDs of the selected mailbox inside `range` (e.g. `120:*`).
    pub fn uids_in(&mut self, range: &str) -> Result<Vec<u32>, AppError> {
        let set = seq(range)?;
        self.uid_search(SearchKey::Uid(set))
    }

    pub fn all_uids(&mut self) -> Result<Vec<u32>, AppError> {
        self.uid_search(SearchKey::All)
    }

    fn fetch_items(
        &mut self,
        set: &str,
        items: Vec<MessageDataItemName<'static>>,
        changed_since: Option<u64>,
    ) -> Result<Vec<Fetched>, AppError> {
        self.last_used = Instant::now();
        let set = seq(set)?;
        let modifiers = match changed_since.and_then(NonZeroU64::new) {
            Some(m) => vec![FetchModifier::ChangedSince(m)],
            None => Vec::new(),
        };
        let data: BTreeMap<NonZeroU32, Vec1<MessageDataItem<'static>>> = self
            .imap()?
            .inner
            .run(io_imap::rfc3501::fetch::ImapMessageFetch::new(
                set,
                MacroOrMessageDataItemNames::MessageDataItemNames(items),
                io_imap::rfc3501::fetch::ImapMessageFetchOptions { uid: true, modifiers },
            ))
            .map_err(|e| err("fetch failed", e))?;
        let mut out = Vec::with_capacity(data.len());
        for (_, items) in data {
            let mut f = Fetched::default();
            for item in items.into_inner() {
                match item {
                    MessageDataItem::Uid(u) => f.uid = u.get(),
                    MessageDataItem::Flags(fl) => f.flags = flag_names(&fl),
                    MessageDataItem::Rfc822Size(s) => f.size = s,
                    MessageDataItem::ModSeq(m) => f.modseq = m.get(),
                    MessageDataItem::BodyExt { data, .. } => f.raw = data.0.map(|d| d.as_ref().to_vec()),
                    _ => {}
                }
            }
            if f.uid > 0 {
                out.push(f);
            }
        }
        out.sort_by_key(|f| f.uid);
        Ok(out)
    }

    /// Flags + size of the given UIDs (no bodies).
    pub fn fetch_meta(&mut self, set: &str) -> Result<Vec<Fetched>, AppError> {
        self.fetch_items(set, vec![MessageDataItemName::Uid, MessageDataItemName::Flags, MessageDataItemName::Rfc822Size], None)
    }

    /// Flags of `set`, only those changed since `modseq` when given (CONDSTORE).
    pub fn fetch_flags(&mut self, set: &str, changed_since: Option<u64>) -> Result<Vec<Fetched>, AppError> {
        let mut items = vec![MessageDataItemName::Uid, MessageDataItemName::Flags];
        if changed_since.is_some() {
            items.push(MessageDataItemName::ModSeq);
        }
        self.fetch_items(set, items, changed_since)
    }

    /// Full raw messages (BODY.PEEK[], never sets \Seen) with flags and size.
    pub fn fetch_full(&mut self, set: &str) -> Result<Vec<Fetched>, AppError> {
        self.fetch_items(
            set,
            vec![
                MessageDataItemName::Uid,
                MessageDataItemName::Flags,
                MessageDataItemName::Rfc822Size,
                MessageDataItemName::BodyExt { section: None, partial: None, peek: true },
            ],
            None,
        )
    }

    /// Only the header block (for messages too large to download whole).
    pub fn fetch_headers(&mut self, set: &str) -> Result<Vec<Fetched>, AppError> {
        use io_imap::types::fetch::Section;
        self.fetch_items(
            set,
            vec![
                MessageDataItemName::Uid,
                MessageDataItemName::Flags,
                MessageDataItemName::Rfc822Size,
                MessageDataItemName::BodyExt { section: Some(Section::Header(None)), partial: None, peek: true },
            ],
            None,
        )
    }

    /// Add/remove a flag on UIDs of `folder`.
    pub fn store(&mut self, folder: &str, uids: &[u32], flag: &str, add: bool) -> Result<(), AppError> {
        if uids.is_empty() {
            return Ok(());
        }
        self.ensure_selected(folder)?;
        self.last_used = Instant::now();
        let ids: Vec<String> = uids.iter().map(|u| u.to_string()).collect();
        let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
        let op = if add { FlagOp::Add } else { FlagOp::Remove };
        self.client
            .store_flags(folder, &refs, &[Flag::from_raw(flag)], op)
            .map_err(|e| err("flag update failed", e))
    }

    /// Move UIDs from `from` to `to`: RFC 6851 MOVE, else COPY + \Deleted +
    /// EXPUNGE.
    pub fn move_uids(&mut self, from: &str, to: &str, uids: &[u32]) -> Result<(), AppError> {
        if uids.is_empty() {
            return Ok(());
        }
        self.ensure_selected(from)?;
        self.last_used = Instant::now();
        let ids: Vec<String> = uids.iter().map(|u| u.to_string()).collect();
        let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
        if self.has("MOVE") {
            return self.client.move_messages(from, to, &refs).map_err(|e| err("move failed", e));
        }
        self.client.copy_messages(from, to, &refs).map_err(|e| err("copy failed", e))?;
        self.expunge_uids(from, uids)
    }

    /// Mark UIDs \Deleted and expunge them (permanent).
    pub fn expunge_uids(&mut self, folder: &str, uids: &[u32]) -> Result<(), AppError> {
        self.store(folder, uids, "\\Deleted", true)?;
        self.imap()?.inner.expunge().map_err(|e| err("expunge failed", e))?;
        Ok(())
    }

    /// APPEND a raw message; returns its UID when the server says (UIDPLUS
    /// or a Message-ID search fallback).
    pub fn append(&mut self, folder: &str, flags: &[&str], raw: Vec<u8>) -> Result<Option<u32>, AppError> {
        self.last_used = Instant::now();
        let flags: Vec<Flag> = flags.iter().map(|f| Flag::from_raw(*f)).collect();
        let uid = self
            .client
            .add_message(folder, &flags, raw)
            .map_err(|e| err("saving to the server failed", e))?;
        // The fallback search runs with the target mailbox selected.
        if self.selected.as_deref() != Some(folder) {
            self.selected = None;
        }
        Ok(uid.parse::<u32>().ok())
    }

    pub fn create_folder(&mut self, name: &str) -> Result<(), AppError> {
        self.last_used = Instant::now();
        self.client.create_mailbox(name).map_err(|e| err("create folder failed", e))
    }

    /// IDLE on the selected mailbox until a change, a wake-up or `max`.
    /// Callers SELECT first. The connection is unusable after an error.
    pub fn idle(&mut self, wake: &Arc<AtomicBool>, max: Duration) -> Result<IdleEnd, AppError> {
        self.set_read_timeout(IDLE_TICK);
        let result = self.idle_inner(wake, max);
        self.set_read_timeout(COMMAND_READ_TIMEOUT);
        self.last_used = Instant::now();
        result
    }

    fn idle_inner(&mut self, wake: &Arc<AtomicBool>, max: Duration) -> Result<IdleEnd, AppError> {
        let done = Arc::new(AtomicBool::new(false));
        // The coroutine's own refresh never fires: `max` ends every IDLE.
        let mut co = ImapIdle::new(done.clone(), ImapIdleOptions { timeout: Some(max + Duration::from_secs(3600)) });
        let started = Instant::now();
        let mut done_at: Option<Instant> = None;
        let mut end = IdleEnd::Timeout;
        let mut buf = vec![0u8; 16 * 1024];
        let mut arg: Option<usize> = None;
        let imap = self.imap()?;
        loop {
            if done_at.is_none() {
                if wake.load(Ordering::SeqCst) {
                    end = IdleEnd::Woken;
                    done.store(true, Ordering::SeqCst);
                    done_at = Some(Instant::now());
                } else if started.elapsed() >= max {
                    done.store(true, Ordering::SeqCst);
                    done_at = Some(Instant::now());
                }
            } else if done_at.map(|t| t.elapsed() > IDLE_DONE_GRACE).unwrap_or(false) {
                return Err(AppError::BadRequest("IMAP IDLE: no answer to DONE".into()));
            }
            let bytes = arg.take().map(|n| &buf[..n]);
            let state = co.resume(&mut imap.inner.fragmentizer, bytes);
            match state {
                ImapCoroutineState::Complete(Ok(())) => return Ok(end),
                ImapCoroutineState::Complete(Err(e)) => return Err(err("IMAP IDLE failed", e)),
                ImapCoroutineState::Yielded(ImapIdleYield::WantsWrite(out)) => {
                    use std::io::Write;
                    imap.inner.stream.write_all(&out).map_err(|e| err("IMAP IDLE write failed", e))?;
                }
                ImapCoroutineState::Yielded(ImapIdleYield::WantsRead) => {
                    use std::io::{ErrorKind, Read};
                    match imap.inner.stream.read(&mut buf) {
                        Ok(n) => arg = Some(n),
                        Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                        Err(e) => return Err(err("IMAP IDLE read failed", e)),
                    }
                }
                ImapCoroutineState::Yielded(ImapIdleYield::Event(ev)) => {
                    let changed = ev.data.iter().any(|d| {
                        matches!(d, Data::Exists(_) | Data::Expunge(_) | Data::Fetch { .. } | Data::Recent(_) | Data::Vanished { .. })
                    });
                    if changed && done_at.is_none() {
                        end = IdleEnd::Changed;
                        done.store(true, Ordering::SeqCst);
                        done_at = Some(Instant::now());
                    }
                }
            }
        }
    }

    pub fn logout(mut self) {
        if let Ok(imap) = self.imap() {
            let _ = imap.inner.logout();
        }
    }
}

/// IMAP flag spelling for the window's flag names.
pub fn flag_atom(name: &str) -> Option<&'static str> {
    match name {
        "seen" => Some("\\Seen"),
        "flagged" => Some("\\Flagged"),
        "answered" => Some("\\Answered"),
        _ => None,
    }
}

/// `ImapFlag` is re-exported for callers building flag lists.
pub type WireFlag = ImapFlag<'static>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uid_sets_collapse_ranges() {
        assert_eq!(uid_set(&[5, 1, 2, 3, 9, 10, 0, 3]), "1:3,5,9:10");
        assert_eq!(uid_set(&[42]), "42");
        assert_eq!(uid_set(&[]), "");
    }

    #[test]
    fn special_use_is_recognised_case_insensitively() {
        assert_eq!(special_use_of(&["\\HasNoChildren".into(), "\\archive".into()]), "\\Archive");
        assert_eq!(special_use_of(&["\\Marked".into()]), "");
        assert_eq!(special_use_of(&["\\Sent".into()]), "\\Sent");
    }
}
