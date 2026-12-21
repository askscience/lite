//! Stand-in for LiteAura's host module of the same name: the core calls it for
//! side effects the Lite app does not have yet (scripts/port-plugin.py).
#![allow(unused_imports, unused_variables, dead_code)]

use std::sync::Arc;
use serde_json::json;
use lite_compat::db::{Db, Value};
use lite_compat::errors::AppError;
use lite_compat::util::{as_int, as_text};

pub fn playlist_changed(db: &Db, uid: &str, id: &str) {}
pub fn playlist_gone(uid: &str, id: &str) {}
pub fn station_changed(db: &Db, uid: &str, uuid: &str, saved_changed: bool) {}
