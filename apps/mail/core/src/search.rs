//! Stand-in for LiteAura's host module of the same name: the core calls it for
//! side effects the Lite app does not have yet (scripts/port-plugin.py).
#![allow(unused_imports, unused_variables, dead_code)]

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use serde_json::{json, Value as Json};
use lite_compat::db::{Db, Value};
use lite_compat::errors::AppError;
use lite_compat::util::as_text;
use crate::cache;

pub fn gone(user_id: &str, keys: Vec<String>) {}
pub fn key(account_id: &str, folder: &str, uid: &str) -> String { Default::default() }
pub fn refresh(db: &Db, user_id: &str, account_id: &str, folder: &str, uids: &[String]) {}
