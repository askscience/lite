use super::*;

struct Two {
    pc: Db,
    phone: Db,
    near: Near,
    far: Far,
    _dir: tempfile::TempDir,
}

fn made(kind: &Kind, f: std::path::PathBuf) -> Db {
    let db = Db::open_file(&f).unwrap();
    db.migrate(kind.migrations).unwrap();
    db
}

impl Two {
    fn new(app: &str) -> Two {
        let (kind, dir) = (kind(app).unwrap(), tempfile::tempdir().unwrap());
        Two { pc: made(kind, dir.path().join("pc.db")), phone: made(kind, dir.path().join("ph.db")), near: Near::new(kind, Base::default()), far: Far(kind), _dir: dir }
    }

    /// Until nothing is left to say; breaks off after `most` messages.
    fn meet(&mut self, most: usize) -> usize {
        self.near = Near::new(self.near.kind, Base::load(&serde_json::from_str(&self.near.base.save().to_string()).unwrap()));
        let mut m = self.near.start();
        for n in 0..most {
            let Some(v) = m else { return n };
            let (Some(a), _) = self.far.hear(&self.phone, &v).unwrap() else { panic!("{v}") };
            m = self.near.hear(&self.pc, &a).unwrap().say;
        }
        most
    }

    /// Meets, and both have the same.
    fn same(&mut self) -> usize {
        assert!(self.meet(60) < 60, "it never ends");
        let of = |db| read(db, self.near.kind, None, false).unwrap().into_iter().map(|(k, r)| (k, r.v)).collect::<Vec<_>>();
        let pc = of(&self.pc);
        assert_eq!(pc, of(&self.phone));
        assert_eq!(self.meet(60), 1, "nothing changed since");
        pc.len()
    }
}

fn run(db: &Db, sql: &str) {
    db.execute(sql, &[]).unwrap();
}

fn ask(db: &Db, sql: &str) -> String {
    db.query(sql, &[]).unwrap().iter().map(|r| r.iter().map(as_text).collect::<Vec<_>>().join("|")).collect::<Vec<_>>().join(";")
}

fn task(db: &Db, id: &str, title: &str) {
    db.execute("INSERT INTO tasks_items (id, user_id, title) VALUES (?1, 'local', ?2)", &[Value::text(id), Value::text(title)]).unwrap();
}

#[test]
fn tasks_written_apart_are_on_both() {
    let mut w = Two::new("tasks");
    task(&w.pc, "a", "milk");
    task(&w.phone, "b", "bread");
    run(&w.phone, "INSERT INTO tasks_subtasks (id, task_id, user_id, title) VALUES ('s', 'b', 'local', 'rye')");
    run(&w.phone, "INSERT INTO tasks_lists (id, user_id, name) VALUES ('l', 'local', 'Shop')");
    assert_eq!(w.same(), 4);
    // Two columns of one task, changed on two sides.
    run(&w.pc, "UPDATE tasks_items SET title = 'whole milk' WHERE id = 'a'");
    run(&w.phone, "UPDATE tasks_items SET completed_at = '2026-12-28 10:00:00' WHERE id = 'a'");
    w.same();
    assert_eq!(ask(&w.phone, "SELECT title, completed_at FROM tasks_items WHERE id = 'a'"), "whole milk|2026-12-28 10:00:00");
}

#[test]
fn the_newer_wins_and_no_long_text_is_lost() {
    let mut w = Two::new("tasks");
    task(&w.pc, "a", "x");
    w.same();
    run(&w.pc, "UPDATE tasks_items SET title = 'pc', notes = 'from the pc', updated_at = '2026-12-28 10:00:00'");
    run(&w.phone, "UPDATE tasks_items SET title = 'phone', notes = 'from the phone', updated_at = '2026-12-28 11:00:00'");
    w.same();
    assert_eq!(ask(&w.pc, "SELECT title, notes FROM tasks_items"), "phone|from the phone\n\nfrom the pc");
}

#[test]
fn deleted_is_deleted_unless_the_other_changed_it() {
    let mut w = Two::new("tasks");
    for i in ["a", "b", "c", "d"] {
        task(&w.pc, i, i);
    }
    w.same();
    run(&w.pc, "DELETE FROM tasks_items WHERE id IN ('a', 'c')");
    run(&w.phone, "DELETE FROM tasks_items WHERE id IN ('b', 'd')");
    run(&w.phone, "UPDATE tasks_items SET title = 'kept' WHERE id = 'c'");
    run(&w.pc, "UPDATE tasks_items SET title = 'kept too' WHERE id = 'd'");
    w.same();
    assert_eq!(ask(&w.pc, "SELECT id, title FROM tasks_items ORDER BY id"), "c|kept;d|kept too");
}

#[test]
fn an_app_installed_again_deletes_nothing() {
    let mut w = Two::new("contacts");
    run(&w.pc, "INSERT INTO contacts_contacts (id, user_id, uid, given_name, photo) VALUES ('a', 'local', 'a', 'Ann', x'0102')");
    w.same();
    assert_eq!(ask(&w.phone, "SELECT given_name, hex(photo) FROM contacts_contacts"), "Ann|0102");
    w.phone = made(w.near.kind, w._dir.path().join("new.db"));
    assert_eq!(w.same(), 1);
}

#[test]
fn a_task_of_a_list_that_is_gone_goes_to_the_inbox() {
    let mut w = Two::new("tasks");
    run(&w.pc, "INSERT INTO tasks_lists (id, user_id, name) VALUES ('l', 'local', 'Shop')");
    w.same();
    run(&w.pc, "DELETE FROM tasks_lists");
    task(&w.phone, "a", "late");
    run(&w.phone, "UPDATE tasks_items SET list_id = 'l'");
    w.same();
    assert_eq!(ask(&w.phone, "SELECT list_id FROM tasks_items"), "inbox");
}

#[test]
fn broken_off_anywhere_it_ends_the_same() {
    for stop in 1..12 {
        let mut w = Two::new("tasks");
        task(&w.pc, "a", "1");
        task(&w.phone, "b", "2");
        w.same();
        run(&w.pc, "UPDATE tasks_items SET title = 'pc' WHERE id = 'a'");
        run(&w.pc, "DELETE FROM tasks_items WHERE id = 'b'");
        run(&w.phone, "UPDATE tasks_items SET priority = 3 WHERE id = 'a'");
        task(&w.phone, "c", "3");
        w.meet(stop);
        w.same();
        assert_eq!(ask(&w.pc, "SELECT id, title, priority FROM tasks_items ORDER BY id"), "a|pc|3;c|3|0");
    }
}

fn calendars(w: &Two) {
    run(&w.pc, "INSERT INTO calendar_calendars (id, user_id, name, is_default) VALUES ('home', 'local', 'Personal', 1)");
    run(&w.pc, "INSERT INTO calendar_calendars (id, user_id, name, account_id, remote_url) VALUES ('work', 'local', 'Work', 'acc', 'https://x')");
    run(&w.pc, "INSERT INTO calendar_accounts (id, user_id, url, password) VALUES ('acc', 'local', 'https://x', 'secret')");
    run(&w.pc, "INSERT INTO calendar_events (id, user_id, title, date, calendar_id, uid, href, etag) VALUES ('e', 'local', 'Meeting', '2026-12-29', 'work', 'e', '/e.ics', '1')");
}

#[test]
fn the_default_calendars_become_one() {
    let mut w = Two::new("calendar");
    calendars(&w);
    run(&w.phone, "INSERT INTO calendar_calendars (id, user_id, name, is_default) VALUES ('a-phone', 'local', 'Personal', 1)");
    run(&w.phone, "INSERT INTO calendar_events (id, user_id, title, date, calendar_id, uid) VALUES ('p', 'local', 'Dentist', '2026-12-30', 'a-phone', 'p')");
    w.same();
    assert_eq!(ask(&w.pc, "SELECT id FROM calendar_calendars ORDER BY id"), "home;work");
    assert_eq!(ask(&w.phone, "SELECT id, calendar_id FROM calendar_events ORDER BY id"), "e|work;p|home");
    // Later the user makes another the default: no event moves.
    run(&w.pc, "UPDATE calendar_calendars SET is_default = 0");
    run(&w.pc, "INSERT INTO calendar_calendars (id, user_id, name, is_default) VALUES ('a-new', 'local', 'New', 1)");
    w.same();
    assert_eq!(ask(&w.phone, "SELECT id, calendar_id FROM calendar_events ORDER BY id"), "e|work;p|home");
}

#[test]
fn a_server_hears_of_changes_made_on_the_phone_and_its_password_stays() {
    let mut w = Two::new("calendar");
    calendars(&w);
    w.same();
    assert_eq!(ask(&w.phone, "SELECT COUNT(*) FROM calendar_accounts"), "0");
    assert_eq!(ask(&w.phone, "SELECT id, account_id, remote_url FROM calendar_calendars WHERE id = 'work'"), "work||");
    run(&w.phone, "UPDATE calendar_events SET title = 'Moved' WHERE id = 'e'");
    w.same();
    assert_eq!(ask(&w.pc, "SELECT title, dirty, href, etag FROM calendar_events"), "Moved|1|/e.ics|1");
    run(&w.phone, "DELETE FROM calendar_events");
    w.same();
    assert_eq!(ask(&w.pc, "SELECT calendar_id, href FROM calendar_tombstones"), "work|/e.ics");
}

#[test]
fn a_calendar_of_a_server_taken_away_on_the_phone_comes_back_whole() {
    let mut w = Two::new("calendar");
    calendars(&w);
    w.same();
    run(&w.phone, "DELETE FROM calendar_events WHERE calendar_id = 'work'");
    run(&w.phone, "DELETE FROM calendar_calendars WHERE id = 'work'");
    w.same();
    assert_eq!(ask(&w.pc, "SELECT COUNT(*) FROM calendar_tombstones"), "0");
    assert_eq!(ask(&w.phone, "SELECT title FROM calendar_events"), "Meeting");
}

#[test]
fn what_may_only_be_read_stays_as_it_is() {
    let mut w = Two::new("calendar");
    calendars(&w);
    run(&w.pc, "UPDATE calendar_calendars SET read_only = 1 WHERE id = 'work'");
    w.same();
    run(&w.phone, "UPDATE calendar_events SET title = 'no'");
    w.same();
    assert_eq!(ask(&w.phone, "SELECT title FROM calendar_events"), "Meeting");
}

#[test]
fn a_contact_of_a_server_is_deleted_there_too() {
    let mut w = Two::new("contacts");
    run(&w.pc, "INSERT INTO contacts_contacts (id, user_id, uid, given_name, account_id, remote_href) VALUES ('a', 'local', 'a', 'Ann', 'acc', '/a.vcf')");
    w.same();
    run(&w.phone, "UPDATE contacts_contacts SET phones = '[1]'");
    w.same();
    assert_eq!(ask(&w.pc, "SELECT phones, dirty FROM contacts_contacts"), "[1]|1");
    run(&w.phone, "DELETE FROM contacts_contacts");
    w.same();
    assert_eq!(ask(&w.pc, "SELECT href FROM contacts_tombstones"), "/a.vcf");
}

#[test]
fn what_is_not_a_row_is_refused() {
    let w = Two::new("tasks");
    let put = |r: Json| w.far.hear(&w.phone, &json!({"do": "put", "rows": [r]})).unwrap();
    for r in [json!({"t": 9, "id": "a", "v": null, "was": null}), json!({"t": 0, "id": "a", "v": [1], "q": []}), json!({"t": 0, "id": "a b", "v": ["n", "", "", {}], "q": ["", ""]}), json!(3)] {
        assert!(!put(r).1);
    }
}

#[test]
fn many_rows_go_in_several_messages() {
    let mut w = Two::new("tasks");
    for i in 0..1200 {
        task(&w.pc, &format!("p{i}"), &"x".repeat(2000));
        task(&w.phone, &format!("q{i}"), "y");
    }
    assert_eq!(w.same(), 2400);
}
