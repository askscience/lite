//! Reads the moments out of the apps' own files, always read only. An app that was
//! never used, or whose file is of another version, simply gives nothing.

use crate::moment::{bounds, day_of, local, seconds, stamp};
use crate::words::{matches, plain};
use crate::{talk, Moment, Open, When};
use chrono::{Datelike, Duration, NaiveDate};
use lite_calendar_core::rrule::Rule;
use lite_compat::db::{Db, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// The most rows one app gives at once.
const MOST: i64 = 20_000;
/// The most a search takes from each app.
const FOUND: i64 = 60;

/// Where the apps keep their things ("~/.local/share/lite").
#[derive(Clone, Debug)]
pub struct Sources {
    pub data: PathBuf,
}

/// A film that was not seen to its end.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Film {
    pub id: String,
    pub title: String,
    pub at: i64,
    /// Seconds.
    pub seen: i64,
    pub long: i64,
}

/// Something of the mail that waits for the user: a question nobody answered, or an answer
/// that was written and not sent.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Waiting {
    pub id: String,
    pub who: String,
    pub subject: String,
    /// The question, or how what was written begins.
    pub says: String,
    pub at: i64,
    pub draft: bool,
    pub open: Open,
}

/// Who only ever writes by machine.
const MACHINES: [&str; 14] = ["noreply", "no-reply", "donotreply", "do-not-reply", "notification", "newsletter", "news", "mailer", "marketing", "billing", "alerts", "updates", "support", "info"];

/// The last question of a message in its writer's own words.
fn question(body: &str) -> Option<String> {
    let own: Vec<&str> = body.lines().map(str::trim).take_while(|l| *l != "--").filter(|l| !l.starts_with('>')).collect();
    let own = own.join(" ");
    let end = own.rfind('?')?;
    let from = own[..end].rfind(['.', '!', '?', ':', ';']).map_or(0, |i| i + 1);
    let q = own[from..=end].split_whitespace().collect::<Vec<_>>().join(" ");
    (8..=160).contains(&q.chars().count()).then_some(q).filter(|q| !q.contains("://"))
}

/// Which moments are wanted.
#[derive(Clone, Copy)]
enum Ask<'a> {
    /// Between two times, the second one out.
    Span(i64, i64),
    /// Whose words start with these.
    Words(&'a [String]),
}

fn text(v: &Value) -> String {
    if let Value::Text(s) = v { s.clone() } else { String::new() }
}

fn int(v: &Value) -> i64 {
    if let Value::Int(n) = v { *n } else { 0 }
}

/// A number written as a number or as text.
fn time(v: &Value) -> i64 {
    match v {
        Value::Int(n) => seconds(*n),
        Value::Text(s) => stamp(s).unwrap_or(0),
        _ => 0,
    }
}

/// UTC as SQLite's own functions write it, to compare with their columns.
fn utc(at: i64) -> String {
    chrono::DateTime::from_timestamp(at, 0).map_or(String::new(), |t| t.format("%Y-%m-%d %H:%M:%S").to_string())
}

fn lite(app: &str, id: impl std::fmt::Display) -> Open {
    Open::App { app: format!("lite-{app}"), message: format!("open {id}") }
}

/// The first line with something in it, without marks of Markdown.
fn line(s: &str) -> String {
    s.lines().map(|l| l.trim().trim_start_matches(['#', '-', '*', '>', ' ']).trim_start_matches("[ ]").trim_start_matches("[x]").trim()).find(|l| !l.is_empty()).unwrap_or("").chars().take(120).collect()
}

impl Ask<'_> {
    /// The condition on a column and its values. `cols` are searched with the first
    /// word; every word is then checked in Rust, accents included.
    fn sql(&self, at: &str, cols: &str, utc_text: bool) -> (String, Vec<Value>) {
        match self {
            Ask::Span(a, b) if utc_text => (format!("replace(substr({at},1,19),'T',' ') >= ?1 AND replace(substr({at},1,19),'T',' ') < ?2"), vec![Value::text(utc(*a)), Value::text(utc(*b))]),
            Ask::Span(a, b) => (format!("{at} >= ?1 AND {at} < ?2"), vec![Value::Int(*a), Value::Int(*b)]),
            Ask::Words(w) => {
                // SQLite's LIKE knows only plain letters: a word is looked for by its
                // longest piece without letters that may carry an accent.
                let piece = w.iter().flat_map(|w| w.split(|c: char| !c.is_ascii() || "aceilnorsuyz".contains(c))).max_by_key(|p| p.len()).unwrap_or("");
                (format!("{cols} LIKE ?1 AND ?2 = ?2"), vec![Value::text(format!("%{piece}%")), Value::Int(0)])
            }
        }
    }

    fn limit(&self) -> i64 {
        if matches!(self, Ask::Span(..)) { MOST } else { 4000 }
    }

    fn keeps(&self, m: &Moment) -> bool {
        match self {
            Ask::Span(a, b) => m.at < *b && m.at.max(m.end) >= *a,
            Ask::Words(w) => matches(w, &format!("{} {} {} {}", m.title, m.sub, m.place, m.words)),
        }
    }
}

impl Sources {
    fn db(&self, app: &str) -> Option<Db> {
        Db::open_read_only(&self.data.join(app).join(format!("{app}.db"))).ok()
    }

    fn json(&self, path: &str) -> serde_json::Value {
        std::fs::read(self.data.join(path)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    /// Everything between two times, oldest first. `own`: the thread's own store (its
    /// files and windows).
    pub fn between(&self, own: Option<&Db>, from: i64, to: i64, now: i64) -> Vec<Moment> {
        self.all(own, Ask::Span(from, to), now)
    }

    /// What `query` (see [`crate::words::split`]) finds, of any age.
    pub fn search(&self, own: Option<&Db>, query: &[String], now: i64) -> Vec<Moment> {
        if query.is_empty() { Vec::new() } else { self.all(own, Ask::Words(query), now) }
    }

    fn all(&self, own: Option<&Db>, ask: Ask, now: i64) -> Vec<Moment> {
        let mut v = Vec::new();
        let parts = [self.notes(ask), self.tasks(ask, now), self.calendar(ask, now), self.birthdays(ask, now), self.photos(ask), self.mail(ask), self.chats(ask)];
        for p in parts {
            let mut p: Vec<Moment> = p.unwrap_or_default().into_iter().filter(|m| ask.keeps(m)).collect();
            if matches!(ask, Ask::Words(_)) && p.len() > FOUND as usize {
                p.sort_by_key(|m| std::cmp::Reverse(m.at));
                p.truncate(FOUND as usize);
            }
            v.extend(p);
        }
        if let Some(own) = own {
            // A picture that Photos already knows is not a file too.
            let known: std::collections::HashSet<String> = v.iter().filter_map(|m| m.picture.clone()).collect();
            v.extend(files(own, ask).unwrap_or_default().into_iter().filter(|m| ask.keeps(m) && !matches!(&m.open, Open::File(p) if known.contains(p))));
            v.extend(windows(own, ask).unwrap_or_default().into_iter().filter(|m| ask.keeps(m)));
        }
        for m in &mut v {
            m.when = if m.at > now { When::Next } else if m.end > now { When::Now } else { m.when };
        }
        v.sort_by(|a, b| a.at.cmp(&b.at).then_with(|| a.id.cmp(&b.id)));
        v
    }

    // What only the first screen asks for.

    /// What of the mail waits for the user, the newest first: answers not sent, then questions.
    pub fn waiting(&self, now: i64) -> Vec<Waiting> {
        let Some(db) = self.db("mail") else { return Vec::new() };
        let name = |json: &str, addr: String| {
            let v: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
            let v = v.get(0).unwrap_or(&v);
            let found = [&v["name"], &v["address"]].into_iter().filter_map(|n| n.as_str()).find(|n| !n.is_empty()).map(str::to_string);
            found.unwrap_or(addr)
        };
        let since = |days: i64| Value::text(utc(now - days * 86_400));
        let drafts = db.query("SELECT id, account_id, to_json, subject, body_text, reply_folder, reply_uid, updated_at FROM mail_drafts WHERE updated_at >= ?1 ORDER BY updated_at DESC LIMIT 5", &[since(14)]).unwrap_or_default();
        let mut v: Vec<Waiting> = drafts.iter().filter_map(|r| {
            let (account, folder, uid) = (text(&r[1]), text(&r[5]), text(&r[6]));
            // Without the words that are only quoted.
            let says = text(&r[4]).lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('>')).unwrap_or("").chars().take(160).collect::<String>();
            let open = if uid.is_empty() { Open::App { app: "lite-mail".into(), message: "show".into() } } else { lite("mail", format!("{account} {folder} {uid}")) };
            (!says.is_empty()).then(|| Waiting { id: format!("draft:{}", text(&r[0])), who: name(&text(&r[2]), String::new()), subject: text(&r[3]), says, at: time(&r[7]), draft: true, open })
        }).collect();
        let asks = "SELECT account_id, uid, from_addr, from_json, subject, substr(body_text, 1, 3000), sent_at FROM mail_messages m WHERE folder = 'INBOX' AND answered = 0 AND length(body_text) < 3000 AND body_text LIKE '%?%' \
            AND replace(substr(sent_at,1,19),'T',' ') >= ?1 AND NOT EXISTS (SELECT 1 FROM mail_messages s WHERE s.in_reply_to != '' AND s.in_reply_to = lower(m.message_id)) \
            AND NOT EXISTS (SELECT 1 FROM mail_drafts d WHERE d.account_id = m.account_id AND d.reply_uid = m.uid AND d.reply_folder = m.folder) ORDER BY sent_at DESC LIMIT 40";
        v.extend(db.query(asks, &[since(4)]).unwrap_or_default().iter().filter_map(|r| {
            let (account, uid, addr) = (text(&r[0]), text(&r[1]), text(&r[2]));
            let own = addr.rsplit('<').next().unwrap_or("").split('@').next().unwrap_or("").to_lowercase();
            if MACHINES.iter().any(|m| own.contains(m)) {
                return None;
            }
            Some(Waiting { id: format!("mail:{account}:INBOX:{uid}"), who: name(&text(&r[3]), addr), subject: text(&r[4]), says: question(&text(&r[5]))?, at: time(&r[6]), draft: false, open: lite("mail", format!("{account} INBOX {uid}")) })
        }));
        v
    }

    /// The film left half way last, when that was in these two weeks.
    pub fn film(&self, now: i64) -> Option<Film> {
        let rows = self.db("videos")?.query("SELECT id, title, position_ms, duration_ms, last_played FROM videos_items WHERE watched = 0 AND position_ms > 60000 AND duration_ms > position_ms ORDER BY last_played DESC LIMIT 1", &[]).ok()?;
        let r = rows.first()?;
        let at = time(&r[4]);
        (now - at < 14 * 86_400).then(|| Film { id: text(&r[0]), title: text(&r[1]), at, seen: int(&r[2]) / 1000, long: int(&r[3]) / 1000 })
    }

    /// The next alarm and its name.
    pub fn alarm(&self, now: i64) -> Option<(i64, String)> {
        let rows = self.db("clock")?.query("SELECT COALESCE(snoozed_until, next_at), label FROM clock_alarms WHERE enabled = 1 AND next_at IS NOT NULL ORDER BY 1 LIMIT 4", &[]).ok()?;
        rows.iter().map(|r| (time(&r[0]), text(&r[1]))).find(|a| a.0 > now)
    }

    /// The timer that ends first: when, how long it is, its name.
    pub fn timer(&self, now: i64) -> Option<(i64, i64, String)> {
        let rows = self.db("clock")?.query("SELECT ends_at, duration_ms, label FROM clock_timers WHERE state = 'running' ORDER BY ends_at LIMIT 4", &[]).ok()?;
        rows.iter().map(|r| (time(&r[0]), int(&r[1]) / 1000, text(&r[2]))).find(|t| t.0 > now)
    }

    /// All that a note says.
    pub fn note(&self, id: &str) -> Option<String> {
        let rows = self.db("notes")?.query("SELECT body FROM notes WHERE id = ?1", &[Value::text(id)]).ok()?;
        rows.first().map(|r| text(&r[0]))
    }

    /// The hours that each day of a week has in Calendar, from its Monday.
    pub fn week(&self, monday: NaiveDate, now: i64) -> [f32; 7] {
        let mut v = [0.0; 7];
        for (i, h) in v.iter_mut().enumerate() {
            let (a, b) = bounds(monday + Duration::days(i as i64));
            let all = self.calendar(Ask::Span(a, b), now).unwrap_or_default();
            *h = all.iter().filter(|m| !m.all_day && m.at < b && m.end > a).map(|m| (m.end.min(b) - m.at.max(a)) as f32 / 3600.0).sum();
        }
        v
    }

    fn notes(&self, ask: Ask) -> Option<Vec<Moment>> {
        let (cond, args) = ask.sql("updated_at", "title || ' ' || tags || ' ' || body", true);
        let rows = self.db("notes")?.query(&format!("SELECT id, title, body, tags, updated_at FROM notes WHERE trashed_at IS NULL AND archived = 0 AND {cond} ORDER BY updated_at DESC LIMIT {}", ask.limit()), &args).ok()?;
        Some(rows.iter().map(|r| {
            let (id, title, body, tags) = (text(&r[0]), text(&r[1]), text(&r[2]), text(&r[3]));
            let first = line(&body);
            let (title, sub) = if title.trim().is_empty() { (first, String::new()) } else { (title, first) };
            let words = if matches!(ask, Ask::Words(_)) { format!("{tags} {body}") } else { tags };
            Moment { id: format!("notes:{id}"), app: "notes".into(), title, sub, at: time(&r[4]), open: lite("notes", &id), words, ..Default::default() }
        }).collect())
    }

    /// What was done stands when it was done, what is due when it is due.
    fn tasks(&self, ask: Ask, now: i64) -> Option<Vec<Moment>> {
        let db = self.db("tasks")?;
        let lists: HashMap<String, String> = db.query("SELECT id, name FROM tasks_lists", &[]).unwrap_or_default().iter().map(|r| (text(&r[0]), text(&r[1]))).collect();
        let rows = db.query(&format!("SELECT id, title, notes, due_date, due_time, completed_at, list_id FROM tasks_items WHERE completed_at != '' OR due_date != '' OR ?1 LIMIT {MOST}"), &[Value::Int(i64::from(matches!(ask, Ask::Words(_))))]).ok()?;
        let today = day_of(now);
        Some(rows.iter().filter_map(|r| {
            let (id, done) = (text(&r[0]), text(&r[5]));
            let due = NaiveDate::parse_from_str(&text(&r[3]), "%Y-%m-%d").ok();
            let (hour, open) = (text(&r[4]), done.is_empty());
            let at = match (open, due) {
                (false, _) => stamp(&done)?,
                // What is late is still to be done today.
                (true, Some(d)) if d < today => now,
                (true, Some(d)) => local(d, if hour.is_empty() { "" } else { &hour }).max(if d == today && hour.is_empty() { now } else { 0 }),
                (true, None) => now,
            };
            let place = lists.get(&text(&r[6])).cloned().unwrap_or_default();
            Some(Moment { id: format!("tasks:{id}"), app: "tasks".into(), title: text(&r[1]), sub: line(&text(&r[2])), at, all_day: open && hour.is_empty(), when: if open { When::Now } else { When::Past }, open: lite("tasks", &id), place, ..Default::default() })
        }).collect())
    }

    fn calendar(&self, ask: Ask, now: i64) -> Option<Vec<Moment>> {
        let db = self.db("calendar")?;
        let hidden: Vec<String> = db.query("SELECT id FROM calendar_calendars WHERE hidden = 1", &[]).unwrap_or_default().iter().map(|r| text(&r[0])).collect();
        let (from, to) = match ask {
            Ask::Span(a, b) => (day_of(a), day_of(b - 1)),
            Ask::Words(_) => (day_of(now) - Duration::days(3660), day_of(now) + Duration::days(730)),
        };
        let day = |s: &str| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok();
        let mut moved: HashMap<String, Vec<NaiveDate>> = HashMap::new();
        for r in db.query("SELECT parent_id, recurrence_id FROM calendar_events WHERE parent_id != ''", &[]).ok()? {
            if let Some(d) = day(&text(&r[1])) {
                moved.entry(text(&r[0])).or_default().push(d);
            }
        }
        let sql = "SELECT id, title, location, description, date, start_time, end_time, all_day, end_date, rrule, exdates, calendar_id FROM calendar_events WHERE date <= ?2 AND (rrule != '' OR (CASE WHEN end_date > date THEN end_date ELSE date END) >= ?1)";
        let rows = db.query(sql, &[Value::text(from.to_string()), Value::text(to.to_string())]).ok()?;
        let mut v = Vec::new();
        for r in &rows {
            let Some(start) = day(&text(&r[4])).filter(|_| !hidden.contains(&text(&r[11]))) else { continue };
            let (id, begin, finish, rule) = (text(&r[0]), text(&r[5]), text(&r[6]), text(&r[9]));
            let long = day(&text(&r[8])).map_or(0, |e| (e - start).num_days().max(0));
            let whole = int(&r[7]) != 0 || begin.is_empty();
            let mut days = vec![start];
            if let Ok(rule) = Rule::parse(&rule) {
                let mut out: Vec<NaiveDate> = text(&r[10]).split(',').filter_map(|d| day(d.trim().get(..10)?)).collect();
                out.extend(moved.get(&id).into_iter().flatten());
                days = rule.expand(start, from - Duration::days(long), to, &out, 400);
                // A search wants the next one of a series, not all of them.
                if matches!(ask, Ask::Words(_)) {
                    let next = days.iter().find(|d| **d >= day_of(now)).or(days.last()).copied();
                    days = next.into_iter().collect();
                }
            }
            for d in days {
                let last = d + Duration::days(long);
                let (at, end) = if whole { (bounds(d).0, bounds(last).1) } else { (local(d, &begin), if finish.is_empty() { 0 } else { local(last, &finish) }) };
                v.push(Moment { id: format!("calendar:{id}:{d}"), app: "calendar".into(), title: text(&r[1]), sub: text(&r[2]), at, end, all_day: whole, open: lite("calendar", format!("{id} {d}")), words: text(&r[3]), ..Default::default() });
            }
        }
        Some(v)
    }

    fn birthdays(&self, ask: Ask, now: i64) -> Option<Vec<Moment>> {
        let rows = self.db("contacts")?.query("SELECT id, display_name, given_name, family_name, birthday, company, emails, updated_at FROM contacts_contacts", &[]).ok()?;
        let (from, to) = match ask {
            Ask::Span(a, b) => (day_of(a), day_of(b - 1)),
            Ask::Words(_) => (day_of(now), day_of(now) + Duration::days(366)),
        };
        let mut v = Vec::new();
        for r in &rows {
            let id = text(&r[0]);
            let name = Some(text(&r[1])).filter(|n| !n.is_empty()).unwrap_or_else(|| format!("{} {}", text(&r[2]), text(&r[3])).trim().to_string());
            let person = Moment { id: format!("contacts:{id}"), app: "contacts".into(), title: name, sub: text(&r[5]), open: lite("contacts", &id), words: text(&r[6]), ..Default::default() };
            // "1980-05-12", or "--05-12" without a year.
            let b = text(&r[4]);
            let md = b.trim_start_matches('-').rsplitn(3, '-').take(2).map(|p| p.parse::<u32>().unwrap_or(0)).collect::<Vec<_>>();
            if let [d, m] = md[..] {
                for y in from.year()..=to.year() {
                    let Some(day) = NaiveDate::from_ymd_opt(y, m, d).filter(|x| (from..=to).contains(x)) else { continue };
                    let (at, end) = bounds(day);
                    v.push(Moment { id: format!("contacts:{id}:{y}"), at, end, all_day: true, place: "birthday".into(), ..person.clone() });
                }
            }
            if matches!(ask, Ask::Words(_)) {
                v.push(Moment { at: time(&r[7]), ..person });
            }
        }
        Some(v)
    }

    /// The user's photos that match some words, the newest first.
    pub fn photos_of(&self, query: &[String]) -> Vec<Moment> {
        let ask = Ask::Words(query);
        self.photos(ask).unwrap_or_default().into_iter().filter(|m| ask.keeps(m)).collect()
    }

    fn photos(&self, ask: Ask) -> Option<Vec<Moment>> {
        // Photos writes the moment a picture was taken as local time.
        let (cond, args) = ask.sql("taken_ts", "path || ' ' || place_key", false);
        let rows = self.db("photos")?.query(&format!("SELECT id, path, folder, name, taken_ts, kind FROM photos_items WHERE trashed_at IS NULL AND offline = 0 AND {cond} ORDER BY taken_ts DESC LIMIT {}", ask.limit()), &args).ok()?;
        Some(rows.iter().map(|r| {
            let (id, path) = (int(&r[0]), text(&r[1]));
            let folder = Path::new(&path).parent().and_then(Path::file_name).map_or_else(|| text(&r[2]), |n| n.to_string_lossy().into_owned());
            Moment { id: format!("photos:{id}"), app: "photos".into(), title: text(&r[3]), at: int(&r[4]), open: lite("photos", id), place: folder, words: text(&r[5]), picture: Some(path), ..Default::default() }
        }).collect())
    }

    /// What came in, not what was sent.
    fn mail(&self, ask: Ask) -> Option<Vec<Moment>> {
        let (cond, args) = ask.sql("sent_at", "subject || ' ' || from_addr || ' ' || from_json", true);
        let rows = self.db("mail")?.query(&format!("SELECT account_id, folder, uid, subject, from_addr, from_json, sent_at, substr(body_text, 1, 400), seen FROM mail_messages WHERE folder = 'INBOX' AND {cond} ORDER BY sent_at DESC LIMIT {}", ask.limit()), &args).ok()?;
        Some(rows.iter().map(|r| {
            let (account, folder, uid, addr) = (text(&r[0]), text(&r[1]), text(&r[2]), text(&r[4]));
            let who: serde_json::Value = serde_json::from_str(&text(&r[5])).unwrap_or_default();
            let who = who.get(0).unwrap_or(&who)["name"].as_str().filter(|n| !n.is_empty()).map_or(addr, str::to_string);
            Moment { id: format!("mail:{account}:{folder}:{uid}"), app: "mail".into(), title: text(&r[3]), sub: who.clone(), at: time(&r[6]), open: lite("mail", format!("{account} {folder} {uid}")), place: who, words: line(&text(&r[7])), ..Default::default() }
        }).collect())
    }

    /// Every chat there is, by its title, oldest first.
    pub fn all_chats(&self) -> Vec<Moment> {
        let mut v = self.chats(Ask::Span(0, i64::MAX)).unwrap_or_default();
        v.sort_by_key(|m| m.at);
        v
    }

    /// A chat is one thing; a search finds the questions and answers inside it.
    fn chats(&self, ask: Ask) -> Option<Vec<Moment>> {
        let v = self.json("chat/chats.json");
        let list = v.as_array().or_else(|| v["chats"].as_array())?;
        let folder = self.data.join("chat");
        let mut out = Vec::new();
        for e in list {
            let (Some(id), Some(at)) = (e["id"].as_str(), e["updated"].as_i64().map(seconds)) else { continue };
            let title = e["title"].as_str().unwrap_or("");
            let mut m = Moment { id: format!("chat:{id}"), app: "chat".into(), title: title.into(), sub: line(e["preview"].as_str().unwrap_or("")), at, open: lite("chat", id), ..Default::default() };
            match ask {
                Ask::Span(a, b) => {
                    if (a..b).contains(&at) {
                        let said = talk::read(&folder, id, at);
                        m.parts = said.len() as u32;
                        m.words = talk::last(&said);
                        out.push(m);
                    }
                }
                Ask::Words(q) => {
                    let said = talk::read(&folder, id, at);
                    let was = out.len();
                    for s in said.iter() {
                        let own = format!("{} {}", s.ask, s.answer);
                        // The title helps, but something has to be said there too.
                        if q.iter().any(|w| matches(std::slice::from_ref(w), &own)) && matches(q, &format!("{title} {own}")) {
                            out.push(Moment { id: format!("turn:{id}:{}", s.n), app: "chat".into(), title: s.ask.clone(), sub: talk::sentence(&s.answer, q), at: if s.at > 0 { s.at } else { at }, open: lite("chat", id), place: title.into(), words: s.answer.clone(), ..Default::default() });
                        }
                    }
                    if out.len() == was {
                        out.push(m);
                    }
                }
            }
        }
        Some(out)
    }
}

fn files(own: &Db, ask: Ask) -> Option<Vec<Moment>> {
    let (cond, args) = ask.sql("mtime", "plain", false);
    let rows = own.query(&format!("SELECT path, dir, name, mtime FROM files WHERE {cond} ORDER BY mtime DESC LIMIT {}", ask.limit()), &args).ok()?;
    let v = rows.iter().map(|r| {
        let (path, dir) = (text(&r[0]), text(&r[1]));
        let folder = Path::new(&dir).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let picture = [".jpg", ".jpeg", ".png", ".webp"].iter().any(|e| plain(&path).ends_with(e)).then(|| path.clone());
        Moment { id: format!("files:{path}"), app: "files".into(), title: text(&r[2]), sub: folder.clone(), at: int(&r[3]), open: Open::File(path), place: folder, picture, ..Default::default() }
    });
    Some(v.take(if matches!(ask, Ask::Words(_)) { FOUND as usize * 4 } else { usize::MAX }).collect())
}

/// Programs that are not Lite's, by the time their windows were used: Lite's own apps
/// already stand on the thread with the thing itself. One line a day for each title.
fn windows(own: &Db, ask: Ask) -> Option<Vec<Moment>> {
    let (cond, args) = ask.sql("at", "app || ' ' || title", false);
    let rows = own.query(&format!("SELECT app, title, max(at), sum(secs) FROM journal WHERE {cond} GROUP BY app, title, at / 86400 HAVING sum(secs) >= 120 ORDER BY 3 DESC LIMIT {}", ask.limit()), &args).ok()?;
    Some(rows.iter().map(|r| {
        let (app, title, at) = (text(&r[0]), text(&r[1]), int(&r[2]));
        Moment { id: format!("window:{app}:{title}:{}", at / 86400), title, at, open: Open::Program(app.clone()), place: app.clone(), app, ..Default::default() }
    }).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::words::split;

    struct Home(PathBuf);

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn day(d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, d).unwrap()
    }

    /// The apps' folders, made with the apps' own tables.
    fn home(name: &str) -> (Home, Sources, i64) {
        let dir = std::env::temp_dir().join(format!("lite-thread-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let make = |app: &str, migrations: &[(&str, &str)], sql: &[&str]| {
            let db = Db::open_file(&dir.join(app).join(format!("{app}.db"))).unwrap();
            db.migrate(migrations).unwrap();
            for s in sql {
                db.execute(s, &[]).unwrap_or_else(|e| panic!("{s}: {e:?}"));
            }
        };
        make("notes", &[("1", include_str!("../../../notes/core/migrations/001_init.sql"))], &[
            "INSERT INTO notes(id,user_id,title,body,tags,updated_at) VALUES('n1','u','','# Città da vedere\nLisbona','travel','2026-12-29T07:00:00.000Z')",
            "INSERT INTO notes(id,user_id,title,trashed_at,updated_at) VALUES('n2','u','Gone','2026-12-29','2026-12-29T07:00:00.000Z')",
        ]);
        make("tasks", &[("1", include_str!("../../../tasks/core/migrations/001_init.sql"))], &[
            "INSERT INTO tasks_items(id,user_id,title,due_date,due_time) VALUES('t1','u','Call','2026-12-29','18:00'),('t2','u','Late','2026-12-20',''),('t4','u','Some day','','')",
            "INSERT INTO tasks_items(id,user_id,title,completed_at) VALUES('t3','u','Done','2026-12-29 08:00:00')",
        ]);
        make("calendar", lite_calendar_core::MIGRATIONS, &[
            "INSERT INTO calendar_events(id,user_id,title,date,start_time,end_time) VALUES('e1','u','Dentist','2026-12-30','09:30','10:00')",
            "INSERT INTO calendar_events(id,user_id,title,date,start_time,end_time,rrule) VALUES('e2','u','Swimming','2026-12-01','15:00','16:30','FREQ=WEEKLY')",
        ]);
        make("contacts", &[("1", include_str!("../../../contacts/core/migrations/001_init.sql"))], &["INSERT INTO contacts_contacts(id,user_id,uid,display_name,birthday,updated_at) VALUES('c1','u','c1','Ada','1980-12-31','2026-12-01 10:00:00')"]);
        make("photos", &[("1", include_str!("../../../photos/core/migrations/001_init.sql"))], &["INSERT INTO photos_items(user_id,path,name,taken_ts) VALUES('u','/p/Site/a.jpg','a.jpg',1)"]);
        make("mail", &[("1", include_str!("../../../mail/core/migrations/001_init.sql")), ("2", include_str!("../../../mail/core/migrations/002_cache.sql"))], &[
            "INSERT INTO mail_messages(id,user_id,account_id,folder,uid,subject,from_addr,from_json,sent_at) VALUES('x','u','a1','INBOX','7','Flight','air@example.org','[{\"name\":\"Air\"}]','2026-12-29T06:00:00Z')",
        ]);
        std::fs::create_dir_all(dir.join("chat")).unwrap();
        std::fs::write(dir.join("chat/chats.json"), r#"[{"id":"c9","title":"Where to sleep","preview":"Alfama","updated":1},{"id":"c8","title":"Three days away","preview":"","updated":1798500000}]"#).unwrap();
        std::fs::write(dir.join("chat/c8.json"), r#"{"rows":[{"role":"user","text":"How do I split them?","data":{"at":1798400000}},{"role":"assistant","text":"First the castle."},{"role":"user","text":"Is the funicular paid on board?"},{"role":"assistant","text":"No.\n\nThe **funicular** wants a card."}]}"#).unwrap();
        let s = Sources { data: dir.clone() };
        (Home(dir), s, local(day(29), "15:40"))
    }

    #[test]
    fn a_day_from_every_app() {
        let (_h, s, now) = home("day");
        let (from, _) = bounds(day(29));
        let v = s.between(None, from, bounds(day(31)).1, now);
        let got: Vec<(&str, When)> = v.iter().map(|m| (m.id.as_str(), m.when)).collect();
        let has = |id: &str, w: When| assert!(got.contains(&(id, w)), "{id} {w:?} in {got:?}");
        has("mail:a1:INBOX:7", When::Past);
        has("notes:n1", When::Past);
        has("tasks:t3", When::Past);
        has("tasks:t2", When::Now);
        has("calendar:e2:2026-12-29", When::Now);
        has("tasks:t1", When::Next);
        has("calendar:e1:2026-12-30", When::Next);
        has("contacts:c1:2026", When::Next);
        assert!(!got.iter().any(|g| g.0 == "notes:n2" || g.0 == "chat:c9" || g.0 == "photos:1"));
        assert_eq!(v.iter().find(|m| m.id == "notes:n1").unwrap().title, "Città da vedere");
        assert_eq!(v.iter().find(|m| m.app == "mail").unwrap().open, Open::App { app: "lite-mail".into(), message: "open a1 INBOX 7".into() });
    }

    #[test]
    fn a_search_finds_any_age_and_any_accent() {
        let (_h, s, now) = home("search");
        let find = |q: &str| s.search(None, &split(q), now).into_iter().map(|m| m.id).collect::<Vec<_>>();
        assert_eq!(find("citta"), ["notes:n1"]);
        assert_eq!(find("lisb"), ["notes:n1"]);
        assert_eq!(find("alfama"), ["chat:c9"]);
        assert_eq!(find("site"), ["photos:1"]);
        // Inside a chat: the question, or every question of a chat of that name.
        assert_eq!(find("funic"), ["turn:c8:1"]);
        assert_eq!(find("days castle"), ["turn:c8:0"]);
        let m = s.search(None, &split("funicular"), now).remove(0);
        assert_eq!((m.sub.as_str(), m.place.as_str()), ("The funicular wants a card.", "Three days away"));
        assert_eq!(s.all_chats().iter().map(|m| m.parts).collect::<Vec<_>>(), [0, 2]);
        assert_eq!(find("swim"), ["calendar:e2:2026-12-29"]);
        assert_eq!(find("air"), ["mail:a1:INBOX:7"]);
        assert_eq!(find("some day"), ["tasks:t4"]);
        assert_eq!(find("ada"), ["contacts:c1", "contacts:c1:2026"]);
        assert!(find("nothing here").is_empty());
        assert!(find("").is_empty());
    }

    #[test]
    fn files_and_other_programs() {
        let (_h, s, now) = home("own");
        let own = crate::store::memory();
        for f in ["/p/Site/a.jpg", "/d/House/roof.pdf"] {
            let p = Path::new(f);
            let name = p.file_name().unwrap().to_str().unwrap();
            own.execute("INSERT INTO files VALUES(?1,?2,?3,?3,?4)", &[Value::text(f), Value::text(p.parent().unwrap().to_str().unwrap()), Value::text(name), Value::Int(now - 60)]).unwrap();
        }
        own.execute("INSERT INTO journal(app,title,at,secs) VALUES('firefox','News',?1,100),('firefox','News',?1,90),('firefox','Ad',?1,40)", &[Value::Int(now - 500)]).unwrap();
        let v = s.between(Some(&own), now - 1000, now, now);
        let names: Vec<&str> = v.iter().filter(|m| m.app != "calendar").map(|m| m.title.as_str()).collect();
        assert_eq!(names, ["News", "roof.pdf", "a.jpg"]);
        // With the picture in Photos too, it stands once.
        let v = s.search(Some(&own), &split("a jpg"), now);
        assert_eq!(v.iter().filter(|m| m.title == "a.jpg").count(), 1);
    }

    #[test]
    fn no_apps_no_trouble() {
        let s = Sources { data: PathBuf::from("/nonexistent") };
        assert!(s.between(None, 0, i64::MAX / 8, 10).is_empty());
    }

    #[test]
    fn the_question_of_a_message() {
        assert_eq!(question("Hi!\nIt is ready. Is Saturday at ten\nfine for you?\nAnn\n> Did you call?"), Some("Is Saturday at ten fine for you?".into()));
        assert_eq!(question("All good, see you."), None);
        assert_eq!(question("See https://a.example/?q=1&b?"), None);
    }

    #[test]
    fn what_waits_in_the_mail() {
        let dir = Home(std::env::temp_dir().join(format!("lite-thread-waits-{}", std::process::id())));
        let _ = std::fs::remove_dir_all(&dir.0);
        let db = Db::open_file(&dir.0.join("mail/mail.db")).unwrap();
        db.migrate(&[("1", include_str!("../../../mail/core/migrations/001_init.sql")), ("2", include_str!("../../../mail/core/migrations/002_cache.sql")), ("3", include_str!("../../../mail/core/migrations/003_threads_flags_drafts_fts.sql"))]).unwrap();
        let now = stamp("2026-12-30T12:00:00Z").unwrap();
        let put = |uid: &str, from: &str, body: &str, answered: i64| db.execute("INSERT INTO mail_messages(id,user_id,account_id,folder,uid,message_id,subject,from_addr,body_text,sent_at,answered) VALUES(?1,'u','a','INBOX',?1,'<'||?1||'>','S',?2,?3,'2026-12-30T06:00:00Z',?4)", &[Value::text(uid), Value::text(from), Value::text(body), Value::Int(answered)]).unwrap();
        put("1", "ann@example.org", "Is Saturday at ten fine?", 0);
        put("2", "noreply@example.org", "Did you like your order?", 0);
        put("3", "bob@example.org", "Shall we go there?", 1);
        put("4", "cleo@example.org", "Did you read the plan?", 0);
        db.execute("INSERT INTO mail_drafts(id,user_id,account_id,body_text,reply_folder,reply_uid,updated_at) VALUES('d','u','a','Yes, I did','INBOX','4','2026-12-30 10:00:00')", &[]).unwrap();
        let v = Sources { data: dir.0.clone() }.waiting(now);
        assert_eq!(v.iter().map(|w| w.id.as_str()).collect::<Vec<_>>(), ["draft:d", "mail:a:INBOX:1"]);
        assert_eq!((v[1].who.as_str(), v[1].says.as_str()), ("ann@example.org", "Is Saturday at ten fine?"));
    }
}
