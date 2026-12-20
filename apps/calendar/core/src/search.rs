//! Stand-in for LiteAura's host module of the same name: the core calls it for
//! side effects the Lite app does not have yet (scripts/port-plugin.py).
#![allow(unused_imports, unused_variables, dead_code)]

use std::collections::BTreeSet;
use std::sync::Arc;
use serde_json::json;
use lite_compat::db::{Db, Value};
use lite_compat::util::{as_int, as_text};
use lite_compat::AppError;
use crate::store::{event_from_row, Event, EVENT_COLS};

pub fn gone(uid: &str, ids: Vec<String>) {}
pub fn ids_where(db: &Db, cond: &str, params: &[Value]) -> Vec<String> { Default::default() }
pub fn refresh<I, S>(db: &Db, uid: &str, ids: I) where I: IntoIterator<Item = S>, S: AsRef<str>, {}
pub fn refresh_calendar(db: &Db, uid: &str, calendar_id: &str) {}
