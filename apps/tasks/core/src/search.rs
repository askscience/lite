//! Stand-in for LiteAura's host module of the same name: the core calls it for
//! side effects the Lite app does not have yet (scripts/port-plugin.py).
#![allow(unused_imports, unused_variables, dead_code)]

use std::sync::Arc;
use serde_json::json;
use lite_compat::db::{Db, Value};
use lite_compat::util::as_text;
use lite_compat::AppError;
use crate::store::{self, Task};
    use crate::input::TaskInput;

pub fn changed(uid: &str, tasks: &[&Task]) {}
pub fn gone(uid: &str, ids: Vec<String>) {}
pub fn refresh(db: &Db, uid: &str, ids: &[String]) {}
