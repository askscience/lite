//! The window's pure helpers (LiteAura's `web/model.js`): the light list rows,
//! filtering with accent-free matching, groups and their counts, the
//! alphabetical sections, labels, birthdays and the photo crop geometry.

use chrono::{Datelike, NaiveDate};
use lite_contacts_core::birthdays;
use lite_contacts_core::model::Contact;
use lite_contacts_core::text::{fold, index_letter, matches_all, tokens};
use lite_ui::i18n;
use lite_ui::pinned::{TagGroup, Tag};

/// One contact as the list shows it (LiteAura's `to_summary`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    pub id: String,
    /// The display name ("" when the contact has nothing that names it).
    pub name: String,
    pub given: String,
    pub company: String,
    /// The second line: the company, else the first email or phone.
    pub sub: String,
    /// The index letter, `A` to `Z` or `#`.
    pub letter: char,
    /// The folded haystack the search matches.
    pub search: String,
    pub favorite: bool,
    pub groups: Vec<String>,
    pub has_photo: bool,
    pub photo_rev: i64,
    pub initials: String,
    pub account_id: Option<String>,
}

impl Row {
    pub fn of(c: &Contact, sort_order: &str) -> Row {
        let name = c.display_name();
        let (fam, giv) = c.sort_keys();
        let key = if sort_order == "given" { giv } else { fam };
        let first = |v: &[lite_contacts_core::model::Labeled]| v.first().map(|x| x.value.clone()).unwrap_or_default();
        let sub = [c.company.clone(), first(&c.emails), first(&c.phones)].into_iter().find(|s| !s.is_empty()).unwrap_or_default();
        let sub = if sub == name { String::new() } else { sub };
        Row {
            id: c.id.clone(),
            initials: lite_ui::data::initials(&name),
            given: c.given_name.clone(),
            company: c.company.clone(),
            sub,
            letter: index_letter(&key).chars().next().unwrap_or('#'),
            search: c.search_text(),
            favorite: c.favorite,
            groups: c.groups.clone(),
            has_photo: c.has_photo,
            photo_rev: c.photo_rev,
            account_id: c.account_id.clone(),
            name,
        }
    }
}

/// The list rows of `contacts` (stored in family-name order), sorted as the
/// settings say.
pub fn rows(mut contacts: Vec<Contact>, sort_order: &str) -> Vec<Row> {
    if sort_order == "given" {
        contacts.sort_by_cached_key(|c| c.sort_keys().1);
    }
    contacts.iter().map(|c| Row::of(c, sort_order)).collect()
}

/// What the list shows.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum Filter {
    #[default]
    All,
    Favorites,
    Group(String),
}

/// Indices of the rows shown for `query` and `filter`, in the rows' order.
pub fn filter(rows: &[Row], query: &str, f: &Filter, out: &mut Vec<usize>) {
    out.clear();
    let toks = tokens(query);
    let group = match f {
        Filter::Group(g) => Some(fold(g)),
        _ => None,
    };
    for (i, r) in rows.iter().enumerate() {
        if *f == Filter::Favorites && !r.favorite {
            continue;
        }
        if let Some(g) = &group {
            if !r.groups.iter().any(|x| fold(x) == *g) {
                continue;
            }
        }
        if toks.is_empty() || matches_all(&r.search, &toks) {
            out.push(i);
        }
    }
}

pub fn favorites_tag() -> Tag {
    Tag::new("favorites", i18n::t("plugin.contacts.filter.favorites"), "ui/star")
}

pub fn group_tag(name: &str) -> Tag {
    Tag::new(format!("group:{}", fold(name)), name, "ui/users")
}

/// Favourites (when there are any) and the groups, for the tags button.
pub fn tag_groups(rows: &[Row]) -> Vec<TagGroup> {
    let mut out = Vec::new();
    if rows.iter().any(|r| r.favorite) {
        out.push(TagGroup::new("", vec![favorites_tag()]));
    }
    let groups: Vec<Tag> = group_counts(rows).into_iter().map(|(name, _)| group_tag(&name)).collect();
    if !groups.is_empty() {
        out.push(TagGroup::new(i18n::t("plugin.contacts.field.groups"), groups));
    }
    out
}

/// Groups in use with their counts, alphabetically (case and accents folded).
pub fn group_counts(rows: &[Row]) -> Vec<(String, usize)> {
    let mut out: Vec<(String, String, usize)> = Vec::new();
    for r in rows {
        for g in &r.groups {
            let key = fold(g);
            match out.iter_mut().find(|(k, _, _)| *k == key) {
                Some(e) => e.2 += 1,
                None => out.push((key, g.clone(), 1)),
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out.into_iter().map(|(_, name, n)| (name, n)).collect()
}

/// One section of the list: favourites (letter `★`) or one index letter.
#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub letter: char,
    pub favorites: bool,
    /// Indices into the rows.
    pub items: Vec<usize>,
}

/// Splits the shown rows into sections: favourites first (when
/// `with_favorites`), then one per letter, `#` last.
pub fn sections(rows: &[Row], shown: &[usize], with_favorites: bool) -> Vec<Section> {
    let mut out: Vec<Section> = Vec::new();
    if with_favorites {
        let favs: Vec<usize> = shown.iter().copied().filter(|&i| rows[i].favorite).collect();
        if !favs.is_empty() {
            out.push(Section { letter: '★', favorites: true, items: favs });
        }
    }
    let first = out.len();
    for &i in shown {
        let l = rows[i].letter;
        let n = out.len();
        match out.last_mut() {
            Some(s) if n > first && s.letter == l => s.items.push(i),
            _ => out.push(Section { letter: l, favorites: false, items: vec![i] }),
        }
    }
    if let Some(k) = out.iter().position(|s| s.letter == '#' && !s.favorites) {
        if k + 1 < out.len() {
            let s = out.remove(k);
            out.push(s);
        }
    }
    out
}

/// The letters of the A to Z rail.
pub const INDEX_LETTERS: [char; 27] = [
    'A', 'B', 'C', 'D', 'E', 'F', 'G', 'H', 'I', 'J', 'K', 'L', 'M', 'N', 'O', 'P', 'Q', 'R', 'S', 'T', 'U', 'V', 'W', 'X', 'Y', 'Z', '#',
];

/// The section a tap on `letter` of the rail jumps to: the first whose letter
/// comes at or after it, else the last one (LiteAura's `jumpTo`).
pub fn jump_target(secs: &[Section], letter: char) -> Option<usize> {
    let order = |c: char| INDEX_LETTERS.iter().position(|&x| x == c).unwrap_or(26);
    let want = order(letter);
    let letters: Vec<usize> = (0..secs.len()).filter(|&k| !secs[k].favorites).collect();
    letters.iter().copied().find(|&k| order(secs[k].letter) >= want).or(letters.last().copied())
}

/// The standard labels the editor offers for each kind of item.
pub const PHONE_LABELS: &[&str] = &["mobile", "home", "work", "main", "fax", "other"];
pub const OTHER_LABELS: &[&str] = &["home", "work", "other"];

/// A label as shown: a known one in the user's language, else as written.
pub fn label_text(label: &str) -> String {
    let l = label.trim();
    let key = match l.to_lowercase().as_str() {
        "home" => "plugin.contacts.label.home",
        "work" => "plugin.contacts.label.work",
        "mobile" => "plugin.contacts.label.mobile",
        "main" => "plugin.contacts.label.main",
        "fax" => "plugin.contacts.label.fax",
        "pager" => "plugin.contacts.label.pager",
        "other" => "plugin.contacts.label.misc",
        "school" => "plugin.contacts.label.school",
        _ => return l.to_string(),
    };
    i18n::t(key).to_string()
}

/// The stored form of a label chosen in the editor: a standard one lowercase.
pub fn label_value(label: &str, std: &[&str]) -> String {
    let lower = label.trim().to_lowercase();
    if std.contains(&lower.as_str()) {
        lower
    } else {
        label.trim().to_string()
    }
}

/// (month, day, year) of a stored birthday ("1985-03-07", "--03-07").
pub fn birthday_parts(b: &str) -> Option<(u32, u32, Option<i32>)> {
    birthdays::parts(b)
}

/// Fills `{day}`, `{month}`, `{year}` in a date pattern.
fn fill(pattern: &str, day: u32, month: &str, year: Option<i32>) -> String {
    let y = year.map(|y| y.to_string()).unwrap_or_default();
    pattern.replace("{day}", &day.to_string()).replace("{month}", month).replace("{year}", &y).trim().to_string()
}

fn month_name(list_key: &str, month: u32) -> String {
    i18n::t(list_key).split(',').nth(month.saturating_sub(1) as usize).unwrap_or("").trim().to_string()
}

/// A birthday in the user's language: "7 marzo 1985", "7 marzo" with no year.
pub fn format_birthday(b: &str) -> String {
    let Some((m, d, y)) = birthday_parts(b) else { return b.to_string() };
    let month = month_name("plugin.contacts.date.monthsLong", m);
    match y {
        Some(_) => fill(i18n::t("plugin.contacts.date.full"), d, &month, y),
        None => fill(i18n::t("plugin.contacts.date.dayMonth"), d, &month, None),
    }
}

/// A short day of the year: "7 mar".
pub fn format_day(date: NaiveDate) -> String {
    let month = month_name("plugin.contacts.date.months", date.month());
    fill(i18n::t("plugin.contacts.date.dayMonth"), date.day(), &month, None)
}

/// The age on `today` of someone born on birthday `b` (None without a year).
pub fn age(b: &str, today: NaiveDate) -> Option<i32> {
    let (m, d, y) = birthday_parts(b)?;
    let y = y?;
    let mut age = today.year() - y;
    if (today.month(), today.day()) < (m, d) {
        age -= 1;
    }
    Some(age)
}

/// The stored birthday for a picked date and "year unknown".
pub fn birthday_value(year: i32, month: u32, day: u32, no_year: bool) -> String {
    if no_year {
        format!("--{month:02}-{day:02}")
    } else {
        format!("{year:04}-{month:02}-{day:02}")
    }
}

/// The short name under a widget tile: the given name, else the first word of
/// the name or the company.
pub fn short_name(given: &str, name: &str, company: &str) -> String {
    let g = given.trim();
    if !g.is_empty() {
        return g.to_string();
    }
    let n = if name.trim().is_empty() { company } else { name };
    n.split_whitespace().next().unwrap_or("").to_string()
}

/// The photo crop: the square of an image `w`×`h` shown in a round viewport
/// of `view` px for a `zoom` (1: the short side fills it) and a pan offset in
/// viewport px, clamped so the square never shows past the image's edges.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Crop {
    /// Top left of the square, in image pixels.
    pub sx: f32,
    pub sy: f32,
    /// Side of the square, in image pixels.
    pub side: f32,
    /// The pan in force after clamping, in viewport px.
    pub pan_x: f32,
    pub pan_y: f32,
    /// Image px to viewport px.
    pub scale: f32,
}

pub fn crop_rect(w: f32, h: f32, view: f32, zoom: f32, pan_x: f32, pan_y: f32) -> Crop {
    let scale = view / w.min(h) * zoom.max(1.0);
    let side = view / scale;
    let max_x = ((w - side) / 2.0).max(0.0);
    let max_y = ((h - side) / 2.0).max(0.0);
    let dx = (-pan_x / scale).clamp(-max_x, max_x);
    let dy = (-pan_y / scale).clamp(-max_y, max_y);
    Crop { sx: (w - side) / 2.0 + dx, sy: (h - side) / 2.0 + dy, side, pan_x: -dx * scale, pan_y: -dy * scale, scale }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str, letter: char, fav: bool, groups: &[&str]) -> Row {
        Row {
            id: name.to_lowercase(),
            name: name.into(),
            letter,
            search: fold(name),
            favorite: fav,
            groups: groups.iter().map(|g| g.to_string()).collect(),
            ..Row::default()
        }
    }

    #[test]
    fn filters_by_query_favourites_and_group() {
        let rows = vec![row("Émile Zola", 'Z', true, &["Amici"]), row("Ada Byron", 'B', false, &["amici", "Lavoro"]), row("Bob", 'B', false, &[])];
        let mut out = Vec::new();
        filter(&rows, "emi", &Filter::All, &mut out);
        assert_eq!(out, [0]);
        filter(&rows, "", &Filter::Favorites, &mut out);
        assert_eq!(out, [0]);
        filter(&rows, "", &Filter::Group("AMICI".into()), &mut out);
        assert_eq!(out, [0, 1]);
        assert_eq!(group_counts(&rows), vec![("Amici".to_string(), 2), ("Lavoro".to_string(), 1)]);
    }

    #[test]
    fn sections_put_favourites_first_and_hash_last() {
        let rows = vec![row("1 Taxi", '#', false, &[]), row("Ada", 'A', true, &[]), row("Al", 'A', false, &[]), row("Zed", 'Z', false, &[])];
        let shown = [0, 1, 2, 3];
        let secs = sections(&rows, &shown, true);
        let letters: Vec<char> = secs.iter().map(|s| s.letter).collect();
        assert_eq!(letters, ['★', 'A', 'Z', '#']);
        assert_eq!(secs[0].items, [1]);
        assert_eq!(secs[1].items, [1, 2]);
        assert_eq!(jump_target(&secs, 'B'), Some(2));
        assert_eq!(jump_target(&secs, '#'), Some(3));
        assert_eq!(jump_target(&secs, 'A'), Some(1));
    }

    #[test]
    fn ages_and_birthday_values() {
        let today = NaiveDate::from_ymd_opt(2026, 3, 6).unwrap();
        assert_eq!(age("1985-03-07", today), Some(40));
        assert_eq!(age("1985-03-06", today), Some(41));
        assert_eq!(age("--03-07", today), None);
        assert_eq!(birthday_value(2000, 3, 7, true), "--03-07");
        assert_eq!(birthday_value(1985, 3, 7, false), "1985-03-07");
    }

    #[test]
    fn crop_clamps_the_pan() {
        let c = crop_rect(400.0, 200.0, 100.0, 1.0, 0.0, 0.0);
        assert_eq!((c.sx, c.sy, c.side), (100.0, 0.0, 200.0));
        // Pan far right: the square stops at the left edge of the image.
        let c = crop_rect(400.0, 200.0, 100.0, 1.0, 500.0, 0.0);
        assert_eq!(c.sx, 0.0);
        assert_eq!(c.pan_x, 50.0);
        // Zoom 2: half the side.
        assert_eq!(crop_rect(400.0, 200.0, 100.0, 2.0, 0.0, 0.0).side, 100.0);
    }

    #[test]
    fn short_names_and_labels() {
        assert_eq!(short_name("Ada", "Ada Byron", ""), "Ada");
        assert_eq!(short_name("", "", "Acme Corp"), "Acme");
        assert_eq!(label_value("Mobile", PHONE_LABELS), "mobile");
        assert_eq!(label_value(" Boat ", PHONE_LABELS), "Boat");
    }
}
