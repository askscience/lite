//! Stand-in for LiteAura's host module of the same name: the core calls it for
//! side effects the Lite app does not have yet (scripts/port-plugin.py).
#![allow(unused_imports, unused_variables, dead_code)]

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use serde_json::json;
use lite_compat::db::{Db, Value};
use lite_compat::errors::AppError;
use lite_compat::util::as_text;
use crate::store::BookRow;

pub fn changed(db: &Db, uid: &str, book_id: &str) {}
pub fn gone(uid: &str, book_id: &str) {}
