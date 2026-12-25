//! Whether the model in use is given pictures: what its service documents,
//! else what its server says, else yes (a service that cannot take them
//! answers with an error, and the request goes again with the paths only).
//! What was found is kept while the chat runs.

use std::collections::HashMap;
use std::sync::Mutex;

use lite_ai::vision;
use serde_json::{json, Value};

use crate::net::{self, Cancel, Endpoint};

static FOUND: Mutex<Option<HashMap<(String, String), bool>>> = Mutex::new(None);

fn key(ep: &Endpoint) -> (String, String) {
    (ep.base.clone(), ep.model.trim().to_string())
}

pub fn remember(ep: &Endpoint, sees: bool) {
    if let Ok(mut f) = FOUND.lock() {
        f.get_or_insert_with(HashMap::new).insert(key(ep), sees);
    }
}

pub fn of(ep: &Endpoint, cancel: &Cancel) -> bool {
    if let Some(s) = FOUND.lock().ok().and_then(|f| f.as_ref()?.get(&key(ep)).copied()) {
        return s;
    }
    let sees = vision::known(&ep.base, ep.model.trim()).or_else(|| ask(ep, cancel));
    // A guess is not kept: the server may be able to say the next time.
    if let Some(s) = sees {
        remember(ep, s);
    }
    sees.unwrap_or(true)
}

/// Asks the server: its list of models, then, for one nearby, the ways of
/// llama.cpp, Ollama and LM Studio.
fn ask(ep: &Endpoint, cancel: &Cancel) -> Option<bool> {
    let model = ep.model.trim();
    let json_of = |ep: &Endpoint, path: &str, body: Option<String>| -> Option<Value> {
        let a = net::request(ep, path, body, cancel, |_| {}).ok()?;
        (a.status < 400).then(|| serde_json::from_str(a.raw.trim()).ok()).flatten()
    };
    if let Some(s) = json_of(ep, "models", None).and_then(|v| vision::from_models(&v, model)) {
        return Some(s);
    }
    if !vision::is_nearby(&ep.base) {
        return None;
    }
    let base = ep.base.trim_end_matches('/');
    let root = Endpoint { base: base.strip_suffix("/v1").unwrap_or(base).to_string(), ..ep.clone() };
    json_of(&root, "props", None)
        .and_then(|v| vision::from_props(&v))
        .or_else(|| json_of(&root, "api/show", Some(json!({ "model": model }).to_string())).and_then(|v| vision::from_show(&v)))
        .or_else(|| json_of(&root, "api/v0/models", None).and_then(|v| vision::from_lmstudio(&v, model)))
}
