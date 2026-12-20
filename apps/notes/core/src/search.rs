//! Stand-in for LiteAura's host module of the same name: the core calls it for
//! side effects the Lite app does not have yet (scripts/port-plugin.py).
#![allow(unused_imports, unused_variables, dead_code)]

use std::sync::Arc;
use serde_json::json;
use lite_compat::{AppError, DbValue as Value};
use crate::store::Note;

pub fn changed(uid: &str, note: &Note) {}
pub fn gone(uid: &str, ids: Vec<String>) {}
