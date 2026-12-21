//! The window's commands on files, free of the window: rename, new folder,
//! the paste plan, what a delete means where, the Properties rows and the
//! dates as the window words them. The slow halves run in `jobs`.

use std::path::{Path, PathBuf};

use chrono::{Datelike, Local, TimeZone, Timelike};
use lite_files_core::{actions, bookmarks, fs_util};
use lite_ui::i18n;

use crate::model::{self, Clip, ClipOp, Entry};

#[derive(Debug, PartialEq, Eq)]
pub enum OpError {
    /// The name is in use.
    Exists(String),
    Invalid,
    Io(String),
}

/// "a (copy)", "a (copy 2)".
pub fn copy_name(stem: &str, n: u32) -> String {
    if n <= 1 {
        i18n::tf("plugin.files.copyName", &[("name", stem)])
    } else {
        i18n::tf("plugin.files.copyNameN", &[("name", stem), ("n", &n.to_string())])
    }
}

/// Renames `rel` to `name` in its folder; the new path. Bookmarks follow.
pub fn rename(home: &Path, db: Option<&lite_compat::Db>, rel: &str, name: &str) -> Result<String, OpError> {
    let name = actions::clean_name(name).map_err(|_| OpError::Invalid)?;
    let from = model::abs(home, rel).ok_or(OpError::Invalid)?;
    let dir = model::parent_of(rel);
    let to_rel = model::join(&dir, &name);
    let to = model::abs(home, &to_rel).ok_or(OpError::Invalid)?;
    if to == from {
        return Ok(to_rel);
    }
    // A change of case only is a rename on a case-sensitive disk.
    if to.symlink_metadata().is_ok() && !name.eq_ignore_ascii_case(model::base_name(rel)) {
        return Err(OpError::Exists(name));
    }
    std::fs::rename(&from, &to).map_err(|e| OpError::Io(e.to_string()))?;
    if let Some(db) = db {
        bookmarks::moved(db, crate::USER, rel, &to_rel);
    }
    Ok(to_rel)
}

/// Makes folder `name` in `dir`; its path.
pub fn mkdir(home: &Path, dir: &str, name: &str) -> Result<String, OpError> {
    let name = actions::clean_name(name).map_err(|_| OpError::Invalid)?;
    let rel = model::join(dir, &name);
    let path = model::abs(home, &rel).ok_or(OpError::Invalid)?;
    match std::fs::create_dir(&path) {
        Ok(()) => Ok(rel),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(OpError::Exists(name)),
        Err(e) => Err(OpError::Io(e.to_string())),
    }
}

/// Where a paste into `dest` puts each item of the clipboard.
pub fn paste_plan(home: &Path, clip: &Clip, dest: &str) -> Vec<(PathBuf, PathBuf)> {
    let Some(dir) = model::abs(home, dest) else { return Vec::new() };
    model::paste_plan(clip, &dir, |p| p.symlink_metadata().is_ok(), copy_name)
}

/// The clipboard for `rels`.
pub fn clip_of(home: &Path, rels: &[String], op: ClipOp) -> Clip {
    Clip { op, items: rels.iter().filter_map(|r| model::abs(home, r)).collect() }
}

/// A delete here is for good: in the Trash, and on a drive (no Trash there).
pub fn permanent(rels: &[String]) -> bool {
    rels.iter().any(|r| model::is_trash(r) || model::is_volume(r))
}

/// The names inside the Trash of trashed paths.
pub fn trash_names(rels: &[String]) -> Vec<String> {
    rels.iter().filter_map(|r| fs_util::trash_entry_rel(r).ok()).collect()
}

fn nth(key: &'static str, i: usize) -> &'static str {
    i18n::t(key).split(',').nth(i).unwrap_or("")
}

/// "Mon 14 Dec" (the language's order), with the year when not this one.
pub fn date_label(d: chrono::NaiveDate, today: chrono::NaiveDate) -> String {
    let s = i18n::tf(
        "plugin.files.date.date",
        &[("weekday", nth("plugin.files.date.weekdays", d.weekday().num_days_from_monday() as usize)), ("month", nth("plugin.files.date.months", d.month0() as usize)), ("day", &d.day().to_string())],
    );
    if d.year() == today.year() {
        s
    } else {
        format!("{s} {}", d.year())
    }
}

/// "Dec 2026".
pub fn month_label(d: chrono::NaiveDate) -> String {
    format!("{} {}", nth("plugin.files.date.months", d.month0() as usize), d.year())
}

/// The list's Modified column (LiteAura's `formatWhen`): "Today 14:05",
/// "Yesterday 09:12", the weekday this week, else the date.
pub fn when_label(secs: i64, today: chrono::NaiveDate) -> String {
    if secs <= 0 {
        return String::new();
    }
    let Some(dt) = Local.timestamp_opt(secs, 0).single() else { return String::new() };
    let time = format!("{:02}:{:02}", dt.hour(), dt.minute());
    let d = dt.date_naive();
    match (today - d).num_days() {
        i64::MIN..=0 => i18n::tf("plugin.files.when.today", &[("time", &time)]),
        1 => i18n::tf("plugin.files.when.yesterday", &[("time", &time)]),
        2..=6 => nth("plugin.files.date.weekdays", d.weekday().num_days_from_monday() as usize).to_string(),
        _ => date_label(d, today),
    }
}

/// The date and time in full, for Properties.
pub fn full_when(secs: i64, today: chrono::NaiveDate) -> String {
    let Some(dt) = Local.timestamp_opt(secs, 0).single() else { return String::new() };
    let d = dt.date_naive();
    let date = date_label(d, today);
    let date = if d.year() == today.year() { format!("{date} {}", d.year()) } else { date };
    format!("{date}, {:02}:{:02}", dt.hour(), dt.minute())
}

/// "~/Documents" for the folder an entry is in.
pub fn location(home: &Path, rel: &str) -> String {
    let dir = model::parent_of(rel);
    if model::is_volume(rel) {
        return model::abs(home, &dir).map(|p| p.display().to_string()).unwrap_or(dir);
    }
    if dir.is_empty() {
        "~".into()
    } else {
        format!("~/{dir}")
    }
}

/// The rows of Properties (key, value) and the row of the size, which a
/// folder fills in once counted.
pub fn props_rows(home: &Path, e: &Entry, default_app: Option<&str>) -> (Vec<(String, String)>, Option<usize>) {
    use std::os::unix::fs::MetadataExt;
    let today = chrono::Local::now().date_naive();
    let t = |k: &'static str| i18n::t(k).to_string();
    let mut rows = vec![(t("plugin.files.prop.name"), e.name.clone())];
    let path = model::abs(home, &e.rel);
    let kind = if e.dir { t("plugin.files.status.folder") } else { crate::open::mime_of(Path::new(&e.name)) };
    rows.push((t("plugin.files.prop.type"), kind));
    let size_row;
    if e.dir {
        size_row = Some(rows.len());
        rows.push((t("plugin.files.prop.size"), t("plugin.files.prop.calculating")));
        if let Some(n) = e.count {
            rows.push((t("plugin.files.prop.contents"), i18n::tp("plugin.files.status.items", n as i64, &[])));
        }
    } else {
        size_row = None;
        rows.push((t("plugin.files.prop.size"), format!("{} ({} B)", model::format_size(e.size), group_digits(e.size))));
    }
    rows.push((t("plugin.files.prop.location"), location(home, &e.rel)));
    if e.link {
        if let Some(target) = path.as_ref().and_then(|p| std::fs::read_link(p).ok()) {
            rows.push((t("plugin.files.prop.link"), target.display().to_string()));
        }
    }
    rows.push((t("plugin.files.prop.modified"), full_when(e.modified, today)));
    if let Some(m) = path.as_ref().and_then(|p| std::fs::symlink_metadata(p).ok()) {
        rows.push((t("plugin.files.prop.permissions"), model::mode_string(m.mode())));
    }
    if let Some(app) = default_app {
        rows.push((t("plugin.files.prop.openWith"), app.to_string()));
    }
    if e.dir {
        if let Some((total, free)) = path.as_ref().and_then(|p| fs_util::disk_space(p)) {
            rows.push((t("plugin.files.prop.free"), i18n::tf("plugin.files.widget.diskTitle", &[("free", &model::format_size(free)), ("total", &model::format_size(total))])));
        }
    }
    (rows, size_row)
}

/// "12 345 678".
pub fn group_digits(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push('\u{2009}');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::{self, Job, Kind, Out};

    fn home(tag: &str) -> PathBuf {
        lite_ui::i18n::load("lite-files", include_str!("../i18n/en.json"));
        let home = std::env::temp_dir().join(format!("lite-files-ops-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join("Documents")).unwrap();
        std::fs::create_dir_all(home.join("Pictures")).unwrap();
        std::fs::write(home.join("Documents/report.txt"), b"hello").unwrap();
        home
    }

    #[test]
    fn rename_and_new_folder() {
        let h = home("rn");
        assert_eq!(mkdir(&h, "Documents", "Work").unwrap(), "Documents/Work");
        assert_eq!(mkdir(&h, "Documents", "Work"), Err(OpError::Exists("Work".into())));
        assert_eq!(mkdir(&h, "Documents", "a/b"), Err(OpError::Invalid));
        assert_eq!(rename(&h, None, "Documents/report.txt", "notes.txt").unwrap(), "Documents/notes.txt");
        assert!(h.join("Documents/notes.txt").exists());
        assert_eq!(rename(&h, None, "Documents/notes.txt", "Work"), Err(OpError::Exists("Work".into())));
        assert_eq!(rename(&h, None, "Documents/notes.txt", ".."), Err(OpError::Invalid));
        // A bookmark follows its folder.
        let db = lite_compat::Db::open("sqlite::memory:").unwrap();
        bookmarks::ensure_schema(&db);
        bookmarks::add(&db, crate::USER, "Documents/Work", "").unwrap();
        rename(&h, Some(&db), "Documents/Work", "Job").unwrap();
        assert_eq!(bookmarks::list(&db, crate::USER).unwrap()[0].path, "Documents/Job");
        let _ = std::fs::remove_dir_all(&h);
    }

    #[test]
    fn copy_cut_paste_through_the_plan() {
        let h = home("cp");
        // Copy into the same folder: a copy beside it.
        let clip = clip_of(&h, &["Documents/report.txt".into()], ClipOp::Copy);
        let plan = paste_plan(&h, &clip, "Documents");
        assert_eq!(plan[0].1, h.join("Documents/report (copy).txt"));
        let Out::Done { ok: 1, reveal, .. } = jobs::run(&h, Job::Paste { plan, moving: false }) else { panic!() };
        assert_eq!(reveal, ["Documents/report (copy).txt"]);
        let plan = paste_plan(&h, &clip, "Documents");
        assert_eq!(plan[0].1, h.join("Documents/report (copy 2).txt"));
        // Cut into Pictures moves it.
        let cut = clip_of(&h, &["Documents/report (copy).txt".into()], ClipOp::Cut);
        let plan = paste_plan(&h, &cut, "Pictures");
        let Out::Done { kind: Kind::Move, ok: 1, .. } = jobs::run(&h, Job::Paste { plan, moving: true }) else { panic!() };
        assert!(h.join("Pictures/report (copy).txt").exists());
        assert!(!h.join("Documents/report (copy).txt").exists());
        // A folder never goes into itself.
        let me = clip_of(&h, &["Documents".into()], ClipOp::Copy);
        assert!(paste_plan(&h, &me, "Documents").is_empty());
        let _ = std::fs::remove_dir_all(&h);
    }

    #[test]
    fn deletes_are_for_good_in_the_trash_and_on_drives() {
        assert!(!permanent(&["Documents/a".into()]));
        assert!(permanent(&[".Trash/a".into()]));
        assert!(permanent(&["@volumes/sdb1/a".into()]));
        assert_eq!(trash_names(&[".Trash/a b".into()]), ["a b"]);
    }

    #[test]
    fn words_and_properties() {
        let h = home("pr");
        let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 20).unwrap();
        assert_eq!(date_label(chrono::NaiveDate::from_ymd_opt(2026, 12, 14).unwrap(), today), "Mon Dec 14");
        assert_eq!(date_label(chrono::NaiveDate::from_ymd_opt(2025, 1, 2).unwrap(), today), "Thu Jan 2 2025");
        assert_eq!(month_label(today), "Dec 2026");
        let now = chrono::Local::now();
        assert!(when_label(now.timestamp(), now.date_naive()).starts_with("Today "));
        assert_eq!(group_digits(1234567), "1\u{2009}234\u{2009}567");
        let e = model::Entry::read(&h.join("Documents/report.txt"), "Documents/report.txt".into()).unwrap();
        let (rows, size_row) = props_rows(&h, &e, Some("Text Editor"));
        assert!(size_row.is_none());
        let get = |k: &str| rows.iter().find(|(a, _)| a == k).map(|(_, v)| v.clone()).unwrap();
        assert_eq!(get("Size"), "5 B (5 B)");
        assert_eq!(get("Location"), "~/Documents");
        assert_eq!(get("Type"), "text/plain");
        assert_eq!(get("Open with"), "Text Editor");
        assert_eq!(get("Permissions").len(), 9);
        let d = model::Entry::read(&h.join("Documents"), "Documents".into()).unwrap();
        let (rows, size_row) = props_rows(&h, &d, None);
        assert_eq!(rows[size_row.unwrap()].1, "Calculating…");
        assert!(rows.iter().any(|(k, _)| k == "Free space"));
        let _ = std::fs::remove_dir_all(&h);
    }
}
