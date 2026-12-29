//! What belongs to the thread alone. Taking something off the thread writes a line
//! here and never touches the thing.

use crate::board::{Board, Point};
use crate::{Moment, When};
use lite_compat::db::{Db, Value};
use lite_compat::errors::AppError;
use std::collections::HashSet;
use std::path::Path;

const MIGRATIONS: &[(&str, &str)] = &[("001_init", include_str!("../migrations/001_init.sql")), ("002_boards", include_str!("../migrations/002_boards.sql"))];

/// A subject: a search that was kept.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Subject {
    pub id: i64,
    pub name: String,
    pub query: String,
    /// The app whose colour it takes.
    pub color: String,
    /// Added by request, and taken off.
    pub with: Vec<String>,
    pub without: Vec<String>,
}

/// Something put off.
#[derive(Clone, Debug, PartialEq)]
pub struct Later {
    pub moment: Moment,
    pub place: String,
    /// `None` for a place without an hour.
    pub due: Option<i64>,
}

pub struct Store {
    pub db: Db,
}

fn text(v: &Value) -> String {
    if let Value::Text(s) = v { s.clone() } else { String::new() }
}

fn int(v: &Value) -> Option<i64> {
    if let Value::Int(n) = v { Some(*n) } else { None }
}

fn ids(v: &Value) -> Vec<String> {
    serde_json::from_str(&text(v)).unwrap_or_default()
}

fn json<T: serde::Serialize>(v: &T) -> Value {
    Value::text(serde_json::to_string(v).unwrap_or_default())
}

#[cfg(test)]
pub(crate) fn memory() -> Db {
    let db = Db::open(":memory:").unwrap();
    db.migrate(MIGRATIONS).unwrap();
    db
}

impl Store {
    pub fn open(path: &Path) -> Result<Store, AppError> {
        let db = Db::open_file(path)?;
        db.migrate(MIGRATIONS)?;
        Ok(Store { db })
    }

    // Windows, as they were used.

    /// A window came to the front at `at` with this title.
    pub fn used(&self, app: &str, title: &str, at: i64) -> Result<(), AppError> {
        self.db.execute("INSERT INTO journal(app, title, at, secs) VALUES(?1, ?2, ?3, 0)", &[Value::text(app), Value::text(title), Value::Int(at)])?;
        Ok(())
    }

    /// The window last put down was in front for `secs`. One seen in passing (less
    /// than half a minute) leaves nothing.
    pub fn left(&self, secs: i64) -> Result<(), AppError> {
        let sql = if secs < 30 { "DELETE FROM journal WHERE id = (SELECT max(id) FROM journal) AND secs = 0" } else { "UPDATE journal SET secs = ?1 WHERE id = (SELECT max(id) FROM journal)" };
        let args: &[Value] = if secs < 30 { &[] } else { &[Value::Int(secs)] };
        self.db.execute(sql, args)?;
        Ok(())
    }

    // Put off.

    pub fn put_off(&self, m: &Moment, place: &str, due: Option<i64>) -> Result<(), AppError> {
        self.db.execute(
            "INSERT INTO later(id, moment, place, due) VALUES(?1, ?2, ?3, ?4) ON CONFLICT(id) DO UPDATE SET moment = ?2, place = ?3, due = ?4",
            &[Value::text(&m.id), json(m), Value::text(place), due.map_or(Value::Null, Value::Int)],
        )?;
        Ok(())
    }

    pub fn later(&self) -> Result<Vec<Later>, AppError> {
        let rows = self.db.query("SELECT moment, place, due FROM later ORDER BY due IS NULL, due", &[])?;
        Ok(rows.iter().filter_map(|r| Some(Later { moment: serde_json::from_str(&text(&r[0])).ok()?, place: text(&r[1]), due: int(&r[2]) })).collect())
    }

    /// It was opened or is no longer wanted: it goes back to its own time.
    pub fn done_later(&self, id: &str) -> Result<(), AppError> {
        self.db.execute("DELETE FROM later WHERE id = ?1", &[Value::text(id)])?;
        Ok(())
    }

    // The pocket: things left on the thread to be dropped elsewhere.

    pub fn pocket(&self, m: &Moment) -> Result<(), AppError> {
        self.db.execute("INSERT OR REPLACE INTO pocket(id, moment) VALUES(?1, ?2)", &[Value::text(&m.id), json(m)])?;
        Ok(())
    }

    pub fn pocketed(&self) -> Result<Vec<Moment>, AppError> {
        let rows = self.db.query("SELECT moment FROM pocket ORDER BY rowid", &[])?;
        Ok(rows.iter().filter_map(|r| serde_json::from_str(&text(&r[0])).ok()).collect())
    }

    pub fn unpocket(&self, id: &str) -> Result<(), AppError> {
        self.db.execute("DELETE FROM pocket WHERE id = ?1", &[Value::text(id)])?;
        Ok(())
    }

    // Boards.

    /// Keeps a new point of a thread of boards.
    pub fn add_point(&self, p: &Point) -> Result<(), AppError> {
        let v = [
            Value::Int(p.id),
            Value::Int(p.root),
            p.up.map_or(Value::Null, Value::Int),
            Value::Int(p.lane),
            Value::text(&p.chat),
            Value::Int(p.turn),
            Value::text(&p.name),
            Value::text(&p.said),
            Value::Int(p.words as i64),
            json(&p.board.json()),
            json(&p.state),
            Value::Int(p.at),
        ];
        self.db.execute("INSERT INTO boards(id, root, up, lane, chat, turn, name, said, words, json, state, at) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)", &v)?;
        Ok(())
    }

    /// Keeps what changes on a point once it is there.
    pub fn set_point(&self, p: &Point) -> Result<(), AppError> {
        let v = [Value::Int(p.id), Value::text(&p.chat), Value::Int(p.turn), Value::text(&p.name), Value::text(&p.said), json(&p.board.json()), json(&p.state)];
        self.db.execute("UPDATE boards SET chat = ?2, turn = ?3, name = ?4, said = ?5, json = ?6, state = ?7 WHERE id = ?1", &v)?;
        Ok(())
    }

    /// The whole thread a point is on, in the order it was made (0: the newest thread).
    pub fn points(&self, id: i64) -> Result<Vec<Point>, AppError> {
        self.read_points("WHERE root = (SELECT root FROM boards WHERE id = ?1 OR ?1 = 0 ORDER BY id DESC LIMIT 1) ORDER BY id", &[Value::Int(id)])
    }

    /// The last point of each thread of boards, the newest first.
    pub fn threads(&self, from: i64, to: i64) -> Result<Vec<Point>, AppError> {
        self.read_points("WHERE id IN (SELECT max(id) FROM boards GROUP BY root) AND at >= ?1 AND at < ?2 ORDER BY id DESC LIMIT 200", &[Value::Int(from), Value::Int(to)])
    }

    fn read_points(&self, cond: &str, args: &[Value]) -> Result<Vec<Point>, AppError> {
        let rows = self.db.query(&format!("SELECT id, root, up, lane, chat, turn, name, said, words, json, state, at FROM boards {cond}"), args)?;
        Ok(rows
            .iter()
            .filter_map(|r| {
                let n = |i: usize| int(&r[i]).unwrap_or(0);
                Some(Point { id: n(0), root: n(1), up: int(&r[2]), lane: n(3), chat: text(&r[4]), turn: n(5), name: text(&r[6]), said: text(&r[7]), words: n(8) != 0, board: Board::parse(&text(&r[9]))?, state: serde_json::from_str(&text(&r[10])).unwrap_or_default(), at: n(11) })
            })
            .collect())
    }

    /// The chats that built a board.
    pub fn board_chats(&self) -> Result<HashSet<String>, AppError> {
        Ok(self.db.query("SELECT DISTINCT chat FROM boards WHERE chat != ''", &[])?.iter().map(|r| text(&r[0])).collect())
    }

    /// A thread of boards goes for good.
    pub fn drop_points(&self, root: i64) -> Result<(), AppError> {
        self.db.execute("DELETE FROM boards WHERE root = ?1", &[Value::Int(root)])?;
        Ok(())
    }

    // Subjects.

    /// Keeps a subject; gives its number.
    pub fn keep(&self, s: &Subject) -> Result<i64, AppError> {
        let v = [Value::text(&s.name), Value::text(&s.query), Value::text(&s.color), json(&s.with), json(&s.without)];
        if s.id > 0 {
            let mut v = v.to_vec();
            v.push(Value::Int(s.id));
            self.db.execute("UPDATE subjects SET name = ?1, query = ?2, color = ?3, more = ?4, less = ?5 WHERE id = ?6", &v)?;
            return Ok(s.id);
        }
        self.db.execute("INSERT INTO subjects(name, query, color, more, less) VALUES(?1, ?2, ?3, ?4, ?5)", &v)?;
        Ok(self.db.query("SELECT last_insert_rowid()", &[])?.first().and_then(|r| int(&r[0])).unwrap_or(0))
    }

    /// The newest first.
    pub fn subjects(&self) -> Result<Vec<Subject>, AppError> {
        let rows = self.db.query("SELECT id, name, query, color, more, less FROM subjects ORDER BY id DESC", &[])?;
        Ok(rows.iter().map(|r| Subject { id: int(&r[0]).unwrap_or(0), name: text(&r[1]), query: text(&r[2]), color: text(&r[3]), with: ids(&r[4]), without: ids(&r[5]) }).collect())
    }

    pub fn forget(&self, id: i64) -> Result<(), AppError> {
        self.db.execute("DELETE FROM subjects WHERE id = ?1", &[Value::Int(id)])?;
        Ok(())
    }

    // Off the thread.

    pub fn hide(&self, id: &str) -> Result<(), AppError> {
        self.db.execute("INSERT OR IGNORE INTO hidden(id) VALUES(?1)", &[Value::text(id)])?;
        Ok(())
    }

    pub fn show(&self, id: &str) -> Result<(), AppError> {
        self.db.execute("DELETE FROM hidden WHERE id = ?1", &[Value::text(id)])?;
        Ok(())
    }

    /// The things and the apps ("app:mail") kept off the thread.
    pub fn hidden(&self) -> Result<HashSet<String>, AppError> {
        Ok(self.db.query("SELECT id FROM hidden", &[])?.iter().map(|r| text(&r[0])).collect())
    }

    // Small values.

    pub fn get(&self, key: &str) -> Option<String> {
        self.db.query("SELECT value FROM settings WHERE key = ?1", &[Value::text(key)]).ok()?.first().map(|r| text(&r[0]))
    }

    pub fn set(&self, key: &str, value: &str) -> Result<(), AppError> {
        self.db.execute("INSERT OR REPLACE INTO settings(key, value) VALUES(?1, ?2)", &[Value::text(key), Value::text(value)])?;
        Ok(())
    }
}

/// `things` as the thread shows them: without what was taken off, with what was put
/// off at the time it comes back (on "now" once that has come), `home`: this is home.
pub fn apply(things: Vec<Moment>, hidden: &HashSet<String>, later: &[Later], now: i64, home: bool) -> Vec<Moment> {
    let put: HashSet<&str> = later.iter().map(|l| l.moment.id.as_str()).collect();
    let mut v: Vec<Moment> = things.into_iter().filter(|m| !hidden.contains(&m.id) && !hidden.contains(&format!("app:{}", m.app)) && !put.contains(m.id.as_str())).collect();
    for l in later.iter().filter(|l| !hidden.contains(&l.moment.id)) {
        let mut m = l.moment.clone();
        let back = l.due.map_or(home, |d| d <= now);
        m.when = if back { When::Now } else { When::Next };
        // Without an hour it stands after everything that has one.
        m.at = if back { now } else { l.due.unwrap_or(i64::MAX / 4) };
        m.end = 0;
        v.push(m);
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> Store {
        Store { db: memory() }
    }

    fn m(id: &str) -> Moment {
        Moment { id: id.into(), app: id.split(':').next().unwrap().into(), at: 10, ..Default::default() }
    }

    #[test]
    fn boards_are_kept_with_their_strands() {
        let s = Store { db: memory() };
        let board = Board::parse(r#"{"title": "T", "show": [{"note": "a"}]}"#).unwrap();
        let a = Point { id: 1, root: 1, board, name: "First".into(), at: 10, ..Default::default() };
        s.add_point(&a).unwrap();
        let mut b = Point { id: 2, up: Some(1), at: 20, ..a.clone() };
        s.add_point(&b).unwrap();
        b.state.insert("tick".into(), true.into());
        s.set_point(&b).unwrap();
        s.add_point(&Point { id: 3, root: 3, at: 30, ..a.clone() }).unwrap();
        assert_eq!(s.points(1).unwrap(), vec![a, b.clone()]);
        assert_eq!((s.points(2).unwrap().len(), s.points(0).unwrap().len()), (2, 1));
        assert_eq!(s.threads(0, 25).unwrap(), vec![b]);
        s.drop_points(1).unwrap();
        assert_eq!(s.threads(0, 99).unwrap().len(), 1);
    }

    #[test]
    fn put_off_and_back() {
        let s = store();
        s.put_off(&m("notes:a"), "tomorrow", Some(100)).unwrap();
        s.put_off(&m("notes:b"), "home", None).unwrap();
        let l = s.later().unwrap();
        let at = |now, home| {
            let mut v: Vec<_> = apply(vec![m("notes:a"), m("notes:c")], &HashSet::new(), &l, now, home).into_iter().map(|m| (m.id, m.when)).collect();
            v.sort();
            v
        };
        let (a, b, c) = ("notes:a".to_string(), "notes:b".to_string(), "notes:c".to_string());
        assert_eq!(at(50, false), [(a.clone(), When::Next), (b.clone(), When::Next), (c.clone(), When::Past)]);
        assert_eq!(at(100, true), [(a, When::Now), (b, When::Now), (c, When::Past)]);
        s.done_later("notes:a").unwrap();
        assert_eq!(s.later().unwrap().len(), 1);
    }

    #[test]
    fn hiding_is_undone() {
        let s = store();
        s.hide("notes:a").unwrap();
        s.hide("app:mail").unwrap();
        let v = apply(vec![m("notes:a"), m("notes:b"), m("mail:x")], &s.hidden().unwrap(), &[], 0, false);
        assert_eq!(v.len(), 1);
        s.show("notes:a").unwrap();
        s.show("app:mail").unwrap();
        assert!(s.hidden().unwrap().is_empty());
    }

    #[test]
    fn subjects_and_windows() {
        let s = store();
        let mut t = Subject { name: "Lisbon".into(), query: "lisbon".into(), color: "photos".into(), ..Default::default() };
        t.id = s.keep(&t).unwrap();
        t.without.push("chat:1".into());
        assert_eq!(s.keep(&t).unwrap(), t.id);
        assert_eq!(s.subjects().unwrap(), [t.clone()]);
        s.forget(t.id).unwrap();
        assert!(s.subjects().unwrap().is_empty());
        for secs in [5, 300] {
            s.used("firefox", "News", 100).unwrap();
            s.left(secs).unwrap();
        }
        assert_eq!(s.db.query("SELECT secs FROM journal", &[]).unwrap(), [[Value::Int(300)]]);
        s.set("home", "wifi").unwrap();
        assert_eq!(s.get("home").as_deref(), Some("wifi"));
        assert_eq!(s.get("no"), None);
    }
}
