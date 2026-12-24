//! The window's pure helpers (LiteAura's `web/model.js`): the smart views,
//! the sidebar's tree, ages and dates, durations, initials. No drawing, no
//! database: tested without a display.

use lite_ui::pinned::{TagGroup, Tag};
use chrono::{DateTime, Datelike, Local, Utc};
use lite_ui::i18n;

/// A smart view above the subscriptions: its id (`ItemQuery::view`), icon and
/// the count it shows (a key of `store::view_counts`).
pub struct View {
    pub id: &'static str,
    pub icon: &'static str,
    pub count: Option<&'static str>,
}

/// LiteAura's views, in order. Podcasts, Up next and Downloads show only when
/// they have something.
pub const VIEWS: &[View] = &[
    View { id: "unread", icon: "ui/eye", count: Some("unread") },
    View { id: "all", icon: "ui/list", count: None },
    View { id: "starred", icon: "ui/pin", count: Some("starred") },
    View { id: "podcasts", icon: "ui/broadcast", count: Some("podcasts") },
    View { id: "queue", icon: "ui/list-ordered", count: Some("queue") },
    View { id: "downloads", icon: "ui/download", count: Some("downloads") },
];

pub const REFRESH_CHOICES: &[i64] = &[15, 30, 60, 120, 360, 720, 1440];
pub const KEEP_DAY_CHOICES: &[i64] = &[3, 7, 14, 30, 60, 90, 180, 365];
pub const KEEP_ITEM_CHOICES: &[i64] = &[50, 100, 200, 300, 500, 1000];

/// What the item list shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scope {
    View(&'static str),
    Feed(String),
    Folder(String),
}

/// The menu of the tags button: the folders, then the feeds (id, title,
/// whether it is a podcast).
pub fn tag_groups<'a>(folders: &[(String, String)], feeds: impl Iterator<Item = (&'a str, &'a str, bool)>) -> Vec<TagGroup> {
    let folders = folders.iter().map(|(id, name)| Tag::new(Scope::Folder(id.clone()).key(), &**name, "ui/folder"));
    let feeds = feeds.map(|(id, title, podcast)| Tag::new(Scope::Feed(id.into()).key(), title, if podcast { "ui/mic" } else { "ui/broadcast" }));
    vec![TagGroup::new("", folders.chain(feeds).collect())]
}

impl Scope {
    /// Saved between runs: `view:unread`, `feed:<id>`, `folder:<id>`.
    pub fn key(&self) -> String {
        match self {
            Scope::View(v) => format!("view:{v}"),
            Scope::Feed(id) => format!("feed:{id}"),
            Scope::Folder(id) => format!("folder:{id}"),
        }
    }

    pub fn parse(s: &str) -> Scope {
        match s.split_once(':') {
            Some(("feed", id)) if !id.is_empty() => Scope::Feed(id.to_string()),
            Some(("folder", id)) if !id.is_empty() => Scope::Folder(id.to_string()),
            Some(("view", v)) => VIEWS.iter().find(|x| x.id == v).map(|x| Scope::View(x.id)).unwrap_or(Scope::View("unread")),
            _ => Scope::View("unread"),
        }
    }
}

pub fn view_label(id: &str) -> &'static str {
    match id {
        "unread" => i18n::t("plugin.feeds.view.unread"),
        "all" => i18n::t("plugin.feeds.view.all"),
        "starred" => i18n::t("plugin.feeds.view.starred"),
        "podcasts" => i18n::t("plugin.feeds.view.podcasts"),
        "queue" => i18n::t("plugin.feeds.view.queue"),
        "downloads" => i18n::t("plugin.feeds.view.downloads"),
        _ => "",
    }
}

/// A feed in the sidebar.
#[derive(Clone, Debug, PartialEq)]
pub struct SideFeed {
    pub id: String,
    pub title: String,
    pub folder: Option<String>,
    pub unread: i64,
    pub icon_url: String,
    pub site_url: String,
    pub url: String,
    pub kind: String,
    /// Failing for a while (a warning mark).
    pub failing: bool,
}

/// A folder with its feeds (indices into the feed list) and their unread sum.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub id: String,
    pub name: String,
    pub feeds: Vec<usize>,
    pub unread: i64,
}

/// LiteAura's `groupFeeds`: folders in their order with their feeds, then the
/// feeds without a (known) folder.
pub fn group_feeds(feeds: &[SideFeed], folders: &[(String, String)]) -> (Vec<Group>, Vec<usize>) {
    let mut groups: Vec<Group> = folders.iter().map(|(id, name)| Group { id: id.clone(), name: name.clone(), feeds: Vec::new(), unread: 0 }).collect();
    let mut loose = Vec::new();
    for (i, f) in feeds.iter().enumerate() {
        match f.folder.as_ref().and_then(|fid| groups.iter_mut().find(|g| &g.id == fid)) {
            Some(g) => {
                g.feeds.push(i);
                g.unread += f.unread;
            }
            None => loose.push(i),
        }
    }
    (groups, loose)
}

/// The first letter or digit of a title, upper case, for a feed without an icon.
pub fn initial(title: &str) -> String {
    title.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().collect()).unwrap_or_else(|| "#".into())
}

fn parse_time(iso: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(iso).ok().map(|d| d.with_timezone(&Utc))
}

/// The age of a row (LiteAura's `ageParts`): minutes, hours or days, or None
/// when it is a week old or more (then a date shows).
pub fn age_parts(iso: &str, now: DateTime<Utc>) -> Option<(&'static str, i64)> {
    let t = parse_time(iso)?;
    let s = (now - t).num_seconds().max(0);
    match s {
        _ if s < 60 => Some(("now", 0)),
        _ if s < 3600 => Some(("minutes", s / 60)),
        _ if s < 86_400 => Some(("hours", s / 3600)),
        _ if s < 7 * 86_400 => Some(("days", s / 86_400)),
        _ => None,
    }
}

fn month(m: u32) -> String {
    i18n::t("plugin.feeds.date.months").split(',').nth(m as usize - 1).unwrap_or("").trim().to_string()
}

/// A short age or date for a row: "now", "28m ago", "Dec 1", "Dec 1, 2025".
pub fn format_when(iso: &str, now: DateTime<Utc>) -> String {
    if let Some((unit, n)) = age_parts(iso, now) {
        return match unit {
            "now" => i18n::t("plugin.feeds.age.now").to_string(),
            _ => i18n::tf(match unit {
                "minutes" => "plugin.feeds.age.minutes",
                "hours" => "plugin.feeds.age.hours",
                _ => "plugin.feeds.age.days",
            }, &[("n", &n.to_string())]),
        };
    }
    let Some(t) = parse_time(iso) else { return iso.get(..10).unwrap_or("").to_string() };
    let d = t.with_timezone(&Local);
    let (day, mon) = (d.day().to_string(), month(d.month()));
    if d.year() == now.with_timezone(&Local).year() {
        i18n::tf("plugin.feeds.date.short", &[("day", &day), ("month", &mon)])
    } else {
        i18n::tf("plugin.feeds.date.year", &[("day", &day), ("month", &mon), ("year", &d.year().to_string())])
    }
}

/// The age as the list says it, without "ago": "28 min", "5 h", "yesterday", "3 d".
pub fn format_when_short(iso: &str, now: DateTime<Utc>) -> String {
    let key = match age_parts(iso, now) {
        Some(("minutes", n)) => ("lite.feeds.age.minutes", n),
        Some(("hours", n)) => ("lite.feeds.age.hours", n),
        Some(("days", 1)) => ("lite.feeds.age.yesterday", 1),
        Some(("days", n)) => ("lite.feeds.age.days", n),
        _ => return format_when(iso, now),
    };
    i18n::tf(key.0, &[("n", &key.1.to_string())])
}

/// The article header's date and time, local.
pub fn format_full_date(iso: &str) -> String {
    let Some(t) = parse_time(iso) else { return String::new() };
    let d = t.with_timezone(&Local);
    i18n::tf(
        "plugin.feeds.date.full",
        &[("day", &d.day().to_string()), ("month", &month(d.month())), ("year", &d.year().to_string()), ("time", &d.format("%H:%M").to_string())],
    )
}

/// "45 min", "1 h 05" (LiteAura's `durationLabel`); empty for no length.
pub fn duration_label(seconds: i64) -> String {
    let m = ((seconds.max(0) as f64) / 60.0).round() as i64;
    if m == 0 {
        return String::new();
    }
    if m < 60 {
        return i18n::tf("plugin.feeds.duration.min", &[("m", &m.max(1).to_string())]);
    }
    i18n::tf("plugin.feeds.duration.hm", &[("h", &(m / 60).to_string()), ("m", &format!("{:02}", m % 60))])
}

/// What is left of an episode: "12 min left".
pub fn remaining_label(duration: i64, position: f64) -> String {
    let left = (duration as f64 - position).max(0.0) as i64;
    let span = duration_label(left);
    if span.is_empty() {
        return span;
    }
    i18n::tf("plugin.feeds.episode.left", &[("time", &span)])
}

/// A refresh interval in words: "30 minutes", "2 hours".
pub fn minutes_label(n: i64) -> String {
    if n < 60 {
        i18n::tp("plugin.feeds.settings.minutes", n, &[])
    } else {
        i18n::tp("plugin.feeds.settings.hours", n / 60, &[])
    }
}

/// The index `step` away from `current` in a list of `len`, clamped (`j`/`k`).
pub fn step_index(current: Option<usize>, step: i32, len: usize) -> Option<usize> {
    if len == 0 {
        return None;
    }
    Some(match current {
        None if step > 0 => 0,
        None => len - 1,
        Some(c) => (c as i64 + step as i64).clamp(0, len as i64 - 1) as usize,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> DateTime<Utc> {
        parse_time(s).unwrap()
    }

    #[test]
    fn ages_follow_liteaura() {
        let now = at("2026-12-20T12:00:00Z");
        assert_eq!(age_parts("2026-12-20T11:59:30Z", now), Some(("now", 0)));
        assert_eq!(age_parts("2026-12-20T11:32:00Z", now), Some(("minutes", 28)));
        assert_eq!(age_parts("2026-12-20T07:00:00Z", now), Some(("hours", 5)));
        assert_eq!(age_parts("2026-12-17T12:00:00Z", now), Some(("days", 3)));
        assert_eq!(age_parts("2026-12-01T12:00:00Z", now), None);
        assert_eq!(age_parts("not a date", now), None);
        // A date in the future (a feed's clock ahead) is "now".
        assert_eq!(age_parts("2026-12-20T13:00:00Z", now), Some(("now", 0)));
    }

    #[test]
    fn formats_in_english() {
        lite_ui::i18n::load("lite-feeds-test", include_str!("../i18n/en.json"));
        let now = at("2026-12-20T12:00:00Z");
        assert_eq!(format_when("2026-12-20T11:32:00Z", now), "28m ago");
        assert_eq!(format_when("2026-12-20T11:59:50Z", now), "now");
        assert!(format_when("2026-12-01T12:00:00Z", now).starts_with("Dec "));
        assert!(format_when("2025-06-01T12:00:00Z", now).contains("2025"));
        assert_eq!(duration_label(45 * 60), "45 min");
        assert_eq!(duration_label(65 * 60), "1 h 05");
        assert_eq!(duration_label(0), "");
        assert_eq!(remaining_label(3600, 3000.0), "10 min left");
        assert_eq!(minutes_label(30), "30 minutes");
        assert_eq!(minutes_label(120), "2 hours");
        assert!(format_full_date("2026-12-09T07:00:00Z").contains("2026"));
    }

    #[test]
    fn feeds_group_by_folder() {
        let f = |id: &str, folder: Option<&str>, unread: i64| SideFeed {
            id: id.into(),
            title: id.into(),
            folder: folder.map(str::to_string),
            unread,
            icon_url: String::new(),
            site_url: String::new(),
            url: String::new(),
            kind: "news".into(),
            failing: false,
        };
        let feeds = vec![f("a", Some("f1"), 3), f("b", None, 1), f("c", Some("f1"), 2), f("d", Some("gone"), 5)];
        let (groups, loose) = group_feeds(&feeds, &[("f1".into(), "Tech".into()), ("f2".into(), "Empty".into())]);
        assert_eq!(groups[0].feeds, vec![0, 2]);
        assert_eq!(groups[0].unread, 5);
        assert!(groups[1].feeds.is_empty());
        assert_eq!(loose, vec![1, 3]);
    }

    #[test]
    fn scopes_round_trip() {
        for s in [Scope::View("starred"), Scope::Feed("abc".into()), Scope::Folder("f".into())] {
            assert_eq!(Scope::parse(&s.key()), s);
        }
        assert_eq!(Scope::parse("view:nope"), Scope::View("unread"));
        assert_eq!(Scope::parse(""), Scope::View("unread"));
    }

    #[test]
    fn initials_and_steps() {
        assert_eq!(initial("  «Il Post»"), "I");
        assert_eq!(initial("ßeta"), "SS");
        assert_eq!(initial("—"), "#");
        assert_eq!(step_index(None, 1, 5), Some(0));
        assert_eq!(step_index(None, -1, 5), Some(4));
        assert_eq!(step_index(Some(4), 1, 5), Some(4));
        assert_eq!(step_index(Some(2), -1, 5), Some(1));
        assert_eq!(step_index(Some(0), 1, 0), None);
    }
}
