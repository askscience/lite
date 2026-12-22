//! Stand-in for LiteAura's host module of the same name: the core calls it for
//! side effects the Lite app does not have yet (scripts/port-plugin.py).
#![allow(unused_imports, unused_variables, dead_code)]

use std::sync::Arc;
use chrono::{DateTime, Local};
use serde_json::json;
use lite_compat::db::Db;
use lite_compat::errors::AppError;
use crate::store::Recording;

pub fn changed(db: &Db, uid: &str, id: &str) {}
pub fn gone(uid: &str, id: &str) {}
