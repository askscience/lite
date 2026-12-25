//! The notifications and their history, without any UI.
//!
//! Two ways in, one [`Entry`]:
//!
//! - Lite's apps send one datagram `notify <json>` on the daemon's socket
//!   ([`from_json`]): `app` (the sender's bus name, `lite-mail`), `title`,
//!   `body`, `icon` (a library name, `ui/mail`), `urgency`
//!   (`low|normal|critical`), `open` (the command sent back to `app` on a
//!   click), `actions` (`[{"label": ..., "cmd": ...}]`, each `cmd` sent back
//!   to `app`), `key` (a later notification with the same key replaces this
//!   one: "3 updates" becomes "4 updates"), `timeout` (ms, 0 stays) and
//!   `history` (false: not kept);
//! - any other program calls `org.freedesktop.Notifications.Notify` on the
//!   session bus ([`from_bus`]); clicks and actions go back as the
//!   specification's signals.
//!
//! The history keeps the newest [`MAX_ENTRIES`] (LiteAura's
//! `notificationCenterModel.js`), newest first, in
//! `~/.local/share/lite/lite-notifications/history.json`; Do not disturb is
//! kept there too.

use serde::{Deserialize, Serialize};
use serde_json::Value as Json;

pub const MAX_ENTRIES: usize = 100;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Urgency {
    Low,
    #[default]
    Normal,
    Critical,
}

impl Urgency {
    pub fn parse(s: &str) -> Urgency {
        match s {
            "low" => Urgency::Low,
            "critical" => Urgency::Critical,
            _ => Urgency::Normal,
        }
    }

    /// How long a banner shows (LiteAura: low 4 s, normal 7 s, critical stays).
    pub fn timeout_ms(self) -> u32 {
        match self {
            Urgency::Low => 4000,
            Urgency::Normal => 7000,
            Urgency::Critical => 0,
        }
    }
}

/// An action button.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Action {
    /// The D-Bus action key, or empty for Lite's apps.
    #[serde(default)]
    pub key: String,
    pub label: String,
    /// The command sent to the app (Lite's apps).
    #[serde(default)]
    pub cmd: String,
}

/// Who posted a notification: answered through the datagram socket or the bus.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Source {
    #[default]
    Lite,
    /// A D-Bus client (its unique name); clicks become signals.
    Bus(String),
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub id: u32,
    /// Seconds since the epoch.
    pub at: i64,
    /// The app: Lite's bus name or the desktop entry id (finds its icon and name).
    pub app_id: String,
    /// The app's name as shown.
    pub app: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub urgency: Urgency,
    /// Sent to `app_id` on a click (Lite's apps).
    #[serde(default)]
    pub open: String,
    #[serde(default)]
    pub actions: Vec<Action>,
    /// Replaces an earlier notification with the same key.
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub read: bool,
    /// Not persisted: a bus client is gone once the daemon restarts.
    #[serde(skip)]
    pub source: Source,
    /// The banner's time in ms: `None` the urgency's, `Some(0)` until dismissed.
    #[serde(skip)]
    pub timeout: Option<u32>,
    /// Kept in the history.
    #[serde(skip)]
    pub history: bool,
}

impl Entry {
    /// What a click on the banner or the row does: something to open.
    pub fn openable(&self) -> bool {
        match &self.source {
            Source::Lite => !self.open.is_empty() && !self.app_id.is_empty(),
            Source::Bus(_) => self.actions.iter().any(|a| a.key == "default"),
        }
    }

    /// The banner's time, in ms (0: stays).
    pub fn banner_ms(&self) -> u32 {
        self.timeout.unwrap_or_else(|| self.urgency.timeout_ms())
    }

    /// The buttons shown (the D-Bus "default" action is the click itself).
    pub fn buttons(&self) -> impl Iterator<Item = &Action> {
        self.actions.iter().filter(|a| a.key != "default")
    }
}

fn s(v: &Json, k: &str) -> String {
    match &v[k] {
        Json::String(x) => x.trim().to_string(),
        Json::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

/// A Lite app's notification (`notify <json>`). `None` when it has nothing to
/// show. `app_name` names the app (found from its desktop entry by the caller
/// when empty).
pub fn from_json(text: &str, now: i64) -> Option<Entry> {
    let v: Json = serde_json::from_str(text).ok()?;
    let title = s(&v, "title");
    let body = s(&v, "body");
    if title.is_empty() && body.is_empty() {
        return None;
    }
    let actions = v["actions"]
        .as_array()
        .map(|a| a.iter().map(|x| Action { key: String::new(), label: s(x, "label"), cmd: s(x, "cmd") }).filter(|a| !a.label.is_empty()).collect())
        .unwrap_or_default();
    let app_id = s(&v, "app");
    Some(Entry {
        id: 0,
        at: now,
        app: s(&v, "app_name"),
        app_id,
        icon: s(&v, "icon"),
        title,
        body,
        urgency: Urgency::parse(&s(&v, "urgency")),
        open: s(&v, "open"),
        actions,
        key: s(&v, "key"),
        read: false,
        source: Source::Lite,
        timeout: v["timeout"].as_u64().map(|t| t.min(u32::MAX as u64) as u32),
        history: v["history"].as_bool().unwrap_or(true),
    })
}

/// What `Notify` carries, read off the bus.
#[derive(Clone, Debug, Default)]
pub struct BusNotify {
    pub sender: String,
    pub app_name: String,
    pub replaces_id: u32,
    pub app_icon: String,
    pub summary: String,
    pub body: String,
    /// key, label, key, label, ...
    pub actions: Vec<String>,
    pub urgency: Option<u8>,
    pub desktop_entry: String,
    pub transient: bool,
    pub expire_timeout: i32,
}

/// A D-Bus client's notification.
pub fn from_bus(n: &BusNotify, now: i64) -> Entry {
    let actions = n.actions.chunks(2).filter(|c| c.len() == 2 && !c[0].is_empty()).map(|c| Action { key: c[0].clone(), label: if c[1].is_empty() { c[0].clone() } else { c[1].clone() }, cmd: String::new() }).collect();
    let urgency = match n.urgency {
        Some(0) => Urgency::Low,
        Some(2) => Urgency::Critical,
        _ => Urgency::Normal,
    };
    let timeout = match n.expire_timeout {
        t if t < 0 => None,
        t => Some(t as u32),
    };
    let app_id = if n.desktop_entry.is_empty() { n.app_name.to_lowercase().replace(' ', "-") } else { n.desktop_entry.clone() };
    Entry {
        id: n.replaces_id,
        at: now,
        app_id,
        app: n.app_name.clone(),
        icon: n.app_icon.clone(),
        title: strip_markup(&n.summary),
        body: strip_markup(&n.body),
        urgency,
        open: String::new(),
        actions,
        key: String::new(),
        read: false,
        source: Source::Bus(n.sender.clone()),
        timeout,
        history: !n.transient,
    }
}

/// The body markup the specification allows (`<b>`, `<i>`, `<u>`, `<a>`,
/// `<img>`) dropped, its entities read; Lite draws plain text.
pub fn strip_markup(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut tag = false;
    for c in s.chars() {
        match c {
            '<' => tag = true,
            '>' if tag => tag = false,
            c if !tag => out.push(c),
            _ => {}
        }
    }
    if !out.contains('&') {
        return out;
    }
    out.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&#39;", "'").replace("&amp;", "&")
}

/// The history and the Do not disturb switch, as saved.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct History {
    #[serde(default)]
    pub dnd: bool,
    #[serde(default)]
    pub entries: Vec<Entry>,
    /// The last id given (ids keep growing across restarts).
    #[serde(default)]
    pub last_id: u32,
}

impl History {
    pub fn parse(text: &str) -> History {
        let mut h: History = serde_json::from_str(text).unwrap_or_default();
        h.entries.truncate(MAX_ENTRIES);
        for e in &mut h.entries {
            e.history = true;
        }
        h.last_id = h.last_id.max(h.entries.iter().map(|e| e.id).max().unwrap_or(0));
        h
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// A new id (never 0, the specification's "no id").
    pub fn next_id(&mut self) -> u32 {
        self.last_id = self.last_id.wrapping_add(1).max(1);
        self.last_id
    }

    /// Records `e`: it takes the id of the entry it replaces (same id, or
    /// same app and key), else a new one; newest first, one per id, at most
    /// [`MAX_ENTRIES`]. Returns the id and the id it replaced, if any.
    pub fn add(&mut self, mut e: Entry) -> (u32, Option<u32>) {
        let old = self.entries.iter().find(|x| (e.id != 0 && x.id == e.id) || (!e.key.is_empty() && x.key == e.key && x.app_id == e.app_id)).map(|x| x.id);
        e.id = match old.or((e.id != 0).then_some(e.id)) {
            Some(id) => id,
            None => self.next_id(),
        };
        let id = e.id;
        // Ids given on the bus side count too: the next one is past them.
        self.last_id = self.last_id.max(id);
        self.entries.retain(|x| x.id != id);
        if e.history {
            self.entries.insert(0, e);
            self.entries.truncate(MAX_ENTRIES);
        }
        (id, old)
    }

    /// Puts `e`'s words in the place of the entry with its app and key, which keeps its
    /// id, time and whether it was read. None when there is none: the user dismissed it.
    pub fn correct(&mut self, mut e: Entry) -> Option<Entry> {
        let old = self.entries.iter_mut().find(|x| !e.key.is_empty() && x.key == e.key && x.app_id == e.app_id)?;
        (e.id, e.at, e.read, e.app) = (old.id, old.at, old.read, old.app.clone());
        *old = e.clone();
        Some(e)
    }

    pub fn get(&self, id: u32) -> Option<&Entry> {
        self.entries.iter().find(|e| e.id == id)
    }

    pub fn remove(&mut self, id: u32) -> bool {
        let n = self.entries.len();
        self.entries.retain(|e| e.id != id);
        n != self.entries.len()
    }

    pub fn unread(&self) -> usize {
        self.entries.iter().filter(|e| !e.read).count()
    }

    /// Marks everything read; true when something changed.
    pub fn mark_all_read(&mut self) -> bool {
        let mut any = false;
        for e in self.entries.iter_mut().filter(|e| !e.read) {
            e.read = true;
            any = true;
        }
        any
    }

    pub fn mark_read(&mut self, id: u32) -> bool {
        match self.entries.iter_mut().find(|e| e.id == id && !e.read) {
            Some(e) => {
                e.read = true;
                true
            }
            None => false,
        }
    }

    /// Where "earlier" starts: the index of the first entry before `day_start`.
    pub fn split_today(&self, day_start: i64) -> usize {
        self.entries.iter().position(|e| e.at < day_start).unwrap_or(self.entries.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_lite_notifications() {
        let e = from_json(r#"{"app":"lite-mail","icon":"ui/mail","title":"Ann","body":"Lunch?","open":"open a INBOX 7","urgency":"normal"}"#, 100).unwrap();
        assert_eq!((e.app_id.as_str(), e.open.as_str(), e.urgency), ("lite-mail", "open a INBOX 7", Urgency::Normal));
        assert!(e.openable() && e.history);
        assert_eq!(e.banner_ms(), 7000);
        let u = from_json(r#"{"app":"lite-store","title":"3 updates","key":"updates","actions":[{"label":"Update","cmd":"updates"}],"timeout":0}"#, 1).unwrap();
        assert_eq!(u.actions.len(), 1);
        assert_eq!(u.banner_ms(), 0);
        assert!(from_json(r#"{"app":"x"}"#, 1).is_none());
        assert!(from_json("not json", 1).is_none());
    }

    #[test]
    fn reads_bus_notifications() {
        let n = BusNotify {
            sender: ":1.5".into(),
            app_name: "Firefox".into(),
            summary: "<b>Done</b>".into(),
            body: "a &amp; b <i>c</i>".into(),
            actions: vec!["default".into(), "".into(), "show".into(), "Show".into()],
            urgency: Some(2),
            expire_timeout: -1,
            ..Default::default()
        };
        let e = from_bus(&n, 5);
        assert_eq!(e.title, "Done");
        assert_eq!(e.body, "a & b c");
        assert_eq!(e.urgency, Urgency::Critical);
        assert!(e.openable());
        assert_eq!(e.buttons().count(), 1);
        assert_eq!(e.app_id, "firefox");
        assert_eq!(e.banner_ms(), 0);
    }

    #[test]
    fn keeps_the_history() {
        let mut h = History::default();
        let mk = |title: &str, key: &str, at: i64| Entry { title: title.into(), key: key.into(), app_id: "lite-store".into(), at, history: true, ..Default::default() };
        let (a, _) = h.add(mk("1 update", "updates", 10));
        let (b, _) = h.add(mk("other", "", 20));
        let (c, old) = h.add(mk("2 updates", "updates", 30));
        assert_eq!((c, old), (a, Some(a)));
        assert_ne!(a, b);
        assert_eq!(h.entries.len(), 2);
        assert_eq!(h.entries[0].title, "2 updates");
        assert_eq!(h.unread(), 2);
        assert!(h.mark_all_read());
        assert!(!h.mark_all_read());
        for i in 0..150 {
            h.add(mk(&format!("n{i}"), "", 40 + i));
        }
        assert_eq!(h.entries.len(), MAX_ENTRIES);
        assert_eq!(h.split_today(100), h.entries.iter().position(|e| e.at < 100).unwrap());
        let mut t = Entry { title: "transient".into(), history: false, ..Default::default() };
        t.id = 0;
        let (tid, _) = h.add(t);
        // An id handed out by the bus is never given again.
        let (bus_id, _) = h.add(Entry { id: tid + 50, title: "bus".into(), history: true, ..Default::default() });
        assert!(h.next_id() > bus_id);
        assert!(h.get(tid).is_none());
        h.dnd = true;
        let back = History::parse(&h.to_json());
        assert!(back.dnd);
        assert_eq!(back.entries.len(), MAX_ENTRIES);
        assert!(back.last_id >= tid);
    }
}
