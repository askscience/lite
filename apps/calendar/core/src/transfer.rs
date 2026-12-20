//! ICS import and export, as LiteAura's `routes.rs` (`import_text`,
//! `export_text`) does them for its HTTP routes, without the routes.

use lite_compat::db::{Db, Value};
use lite_compat::errors::AppError;

use crate::ics;
use crate::store::{self, Event};

/// What an import did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Imported {
    pub calendar_id: String,
    pub created: usize,
    pub updated: usize,
    pub skipped: usize,
}

/// Imports ICS text into a calendar (the default one when `calendar` is empty).
pub fn import_text(db: &Db, uid: &str, text: &str, calendar: Option<&str>) -> Result<Imported, AppError> {
    let parsed = ics::parse(text);
    if parsed.events.is_empty() {
        return Err(AppError::BadRequest(if parsed.skipped > 0 {
            "no readable events in this file".into()
        } else {
            "this is not an iCalendar (.ics) file with events".into()
        }));
    }
    let default = store::ensure_default(db, uid)?;
    let cal = store::resolve_calendar(db, uid, calendar.filter(|c| !c.trim().is_empty()).unwrap_or(&default))?;
    if cal.read_only {
        return Err(AppError::BadRequest(format!("the calendar \"{}\" is read-only", cal.name)));
    }
    let rows = ics::to_rows(uid, &cal.id, &parsed.events);
    let (created, updated) = store::write_resources(db, uid, &cal.id, rows, &store::Origin::Import)?;
    Ok(Imported { calendar_id: cal.id, created, updated, skipped: parsed.skipped })
}

/// One event (its whole series) or one calendar as ICS text: (file name, text,
/// number of events).
pub fn export_text(db: &Db, uid: &str, event_id: Option<&str>, calendar: Option<&str>) -> Result<(String, String, usize), AppError> {
    if let Some(eid) = event_id.filter(|e| !e.trim().is_empty()) {
        let ev = store::resolve_event(db, uid, eid)?;
        let master = if ev.is_override() { store::get_event(db, uid, &ev.parent_id)?.unwrap_or(ev) } else { ev };
        let mut rows = vec![master.clone()];
        rows.extend(store::overrides_of(db, &master.id)?);
        let n = rows.len();
        return Ok((ics::file_name(&master.title), ics::serialize(None, &rows), n));
    }
    let default = store::ensure_default(db, uid)?;
    let cal = store::resolve_calendar(db, uid, calendar.filter(|c| !c.trim().is_empty()).unwrap_or(&default))?;
    let rows: Vec<Event> = db
        .query(
            &format!("SELECT {} FROM calendar_events WHERE calendar_id = ?1 AND user_id = ?2 ORDER BY date", store::EVENT_COLS),
            &[Value::text(&cal.id), Value::text(uid)],
        )?
        .iter()
        .map(|r| store::event_from_row(r))
        .collect();
    let n = rows.len();
    Ok((ics::file_name(&cal.name), ics::serialize(Some(&cal.name), &rows), n))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{tests::test_db, Patch};

    #[test]
    fn export_then_import_round_trips() {
        let db = test_db();
        let p = Patch { title: Some("Dentist".into()), date: Some("2026-12-21".into()), start_time: Some("10:00".into()), end_time: Some("11:00".into()), ..Default::default() };
        let ev = store::create_event(&db, "u", &p).unwrap();
        let (name, text, n) = export_text(&db, "u", Some(&ev.id), None).unwrap();
        assert_eq!(n, 1);
        assert!(name.ends_with(".ics"));
        assert!(text.contains("SUMMARY:Dentist"));
        let other = store::create_calendar(&db, "u", "Work", None).unwrap();
        let done = import_text(&db, "u", &text, Some(&other.id)).unwrap();
        assert_eq!((done.created, done.updated), (1, 0));
        assert!(import_text(&db, "u", "hello", None).is_err());
    }
}
