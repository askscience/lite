//! The assistant's settings (`ai.json`, 0600): the services, their models and the
//! assistant's name as the item "ai", their keys as "ai-keys", each with a switch.
//!
//! What stays on each computer: everything that answers on it or on its own network
//! (Strata, Ollama, any address that is not a public one) and how that is started. A
//! service is known by its host too: a key goes only to the service it was typed for, so
//! a computer that has another address under the same name never sends it there.

use std::collections::BTreeMap;

use serde_json::{json, Map, Value};

use crate::doc::{Doc, Val};

pub const FILE: &str = "ai.json";
pub const AI: &str = "ai";
pub const KEYS: &str = "ai-keys";

/// `host[:port]` of a service somewhere else; nothing for an address of this computer or
/// of a private network, and for one with something secret in it.
pub fn far(url: &str) -> Option<String> {
    let url = url.trim();
    let (scheme, rest) = url.split_once("://")?;
    if !["http", "https"].contains(&scheme.to_ascii_lowercase().as_str()) || url.len() > 500 || url.contains(|c: char| c.is_control() || c.is_whitespace() || "?#@\\".contains(c)) {
        return None;
    }
    let host = rest.split('/').next()?.to_ascii_lowercase();
    // An IPv6 address, or a name with a dot in it, and no name of a home network's.
    if let Some(v6) = host.strip_prefix('[') {
        let ip: std::net::Ipv6Addr = v6.split(']').next()?.parse().ok()?;
        return (ip.segments()[0] & 0xe000 == 0x2000).then_some(host);
    }
    let name = host.rsplit_once(':').map_or(host.as_str(), |(h, _)| h).trim_end_matches('.');
    if let Ok(ip) = name.parse::<std::net::Ipv4Addr>() {
        let shared = ip.octets()[0] == 100 && ip.octets()[1] & 0xc0 == 64;
        return (!ip.is_private() && !ip.is_loopback() && !ip.is_link_local() && !ip.is_unspecified() && !shared).then_some(host);
    }
    let home = ["local", "lan", "localhost", "internal", "home", "arpa", "localdomain", "ts.net"];
    let good = name.contains('.') && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b)) && !name.ends_with(|c: char| c.is_ascii_digit());
    (good && !home.iter().any(|h| name.ends_with(&format!(".{h}")))).then_some(host)
}

fn is_id(s: &str) -> bool {
    (1..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}

fn text<'a>(o: &'a Value, k: &str) -> &'a str {
    o.get(k).and_then(Value::as_str).unwrap_or("").trim()
}

/// The fields of a saved service that travel, and where its address is.
struct Kind {
    /// The array in the file.
    list: &'static [&'static str],
    prefix: &'static str,
    url: &'static str,
    fields: &'static [&'static str],
}

const CHAT: Kind = Kind { list: &["profiles"], prefix: "profile.", url: "base_url", fields: &["name", "provider", "base_url", "model"] };
const SONGS: Kind = Kind { list: &["music", "profiles"], prefix: "music.", url: "url", fields: &["name", "kind", "url", "model"] };
const KINDS: [Kind; 2] = [CHAT, SONGS];

impl Kind {
    fn all<'a>(&self, file: &'a Value) -> &'a [Value] {
        let mut v = file;
        for k in self.list {
            v = &v[*k];
        }
        v.as_array().map_or(&[], Vec::as_slice)
    }

    fn all_mut<'a>(&self, file: &'a mut Value) -> Option<&'a mut Vec<Value>> {
        let mut v = file;
        for (i, k) in self.list.iter().enumerate() {
            let last = i + 1 == self.list.len();
            v = v.as_object_mut()?.entry(*k).or_insert_with(|| if last { json!([]) } else { json!({}) });
        }
        v.as_array_mut()
    }

    /// The host of a service that travels.
    fn host(&self, o: &Value) -> Option<String> {
        (is_id(text(o, "id")) && text(o, "provider") != "ollama").then(|| far(text(o, self.url)))?
    }

    fn record(&self, o: &Value) -> Val {
        let mut m = Map::new();
        for f in self.fields {
            m.insert((*f).into(), text(o, f).into());
        }
        if let Some(n) = o.get("context_tokens").and_then(Value::as_i64).filter(|n| *n > 0) {
            m.insert("context_tokens".into(), n.into());
        }
        Val::Text(Value::Object(m).to_string())
    }

    /// A record as it came, when it is one this file may take.
    fn sound(&self, v: &str) -> Option<Map<String, Value>> {
        let o: Value = serde_json::from_str(v).ok()?;
        far(text(&o, self.url))?;
        let m = o.as_object()?.clone();
        let known = |k: &str, v: &Value| match v {
            Value::String(s) => self.fields.contains(&k) && s.len() <= 500 && !s.contains(char::is_control),
            Value::Number(n) => k == "context_tokens" && n.as_i64().is_some_and(|n| (1..=100_000_000).contains(&n)),
            _ => false,
        };
        (text(&o, "provider") != "ollama" && m.iter().all(|(k, v)| known(k, v))).then_some(m)
    }
}

fn pair(a: (&str, &str), b: (&str, &str)) -> Val {
    Val::Text(json!({a.0: a.1, b.0: b.1}).to_string())
}

/// The service in use is one of this computer's own.
fn own_service(f: &Value) -> bool {
    if text(f, "provider") == "openai" {
        let url = text(f, "openai_base_url");
        !url.is_empty() && far(url).is_none()
    } else {
        !text(f, "ollama_model").is_empty()
    }
}

/// What the file has of item `item`.
fn values(item: &str, f: &Value) -> BTreeMap<String, Val> {
    let mut out = BTreeMap::new();
    let service = (text(f, "provider") == "openai").then(|| far(text(f, "openai_base_url"))).flatten();
    if item == KEYS {
        let mut put = |name: String, host: String, key: &str| {
            if !key.is_empty() && key.len() <= 2000 && !key.contains(char::is_control) {
                out.insert(format!("{name}@{host}"), Val::text(key));
            }
        };
        if let Some(h) = service {
            put("service".into(), h, text(f, "openai_api_key"));
        }
        for k in &KINDS {
            for o in k.all(f) {
                if let Some(h) = k.host(o) {
                    put(format!("{}{}", k.prefix, text(o, "id")), h, text(o, "api_key"));
                }
            }
        }
        return out;
    }
    if !text(f, "name").is_empty() {
        out.insert("name".into(), Val::text(text(f, "name")));
    }
    if service.is_some() {
        out.insert("service".into(), pair(("base_url", text(f, "openai_base_url")), ("model", text(f, "openai_model"))));
    }
    for k in &KINDS {
        for o in k.all(f).iter().filter(|o| k.host(o).is_some()) {
            out.insert(format!("{}{}", k.prefix, text(o, "id")), k.record(o));
        }
    }
    let sum = text(f, "summary_profile");
    if out.contains_key(&format!("profile.{sum}")) {
        out.insert("summary".into(), pair(("profile", sum), ("model", text(f, "summary_model"))));
    }
    let songs = text(&f["music"], "active");
    if out.contains_key(&format!("music.{songs}")) {
        out.insert("songs".into(), Val::text(songs));
    }
    out.retain(|k, v| wanted(item, k, Some(v)));
    out
}

/// Does the file have something of this computer's own where `key` would go? Then the
/// two are not compared: neither is a change of the other.
fn own(item: &str, key: &str, f: &Value) -> bool {
    let by_id = |k: &Kind, id: &str| k.all(f).iter().find(|o| text(o, "id") == id);
    if item == KEYS {
        // The service is not here, or is another: the key waits for it.
        let Some((name, host)) = key.split_once('@') else { return true };
        let here = match name {
            "service" => (text(f, "provider") == "openai").then(|| far(text(f, "openai_base_url"))).flatten(),
            _ => KINDS.iter().find_map(|k| k.host(by_id(k, name.strip_prefix(k.prefix)?)?)),
        };
        return here.as_deref() != Some(host);
    }
    match key {
        "service" => own_service(f),
        "summary" => {
            let p = text(f, "summary_profile");
            !p.is_empty() && by_id(&CHAT, p).is_none_or(|o| CHAT.host(o).is_none())
        }
        "songs" => {
            let p = text(&f["music"], "active");
            !p.is_empty() && by_id(&SONGS, p).is_none_or(|o| SONGS.host(o).is_none())
        }
        _ => KINDS.iter().any(|k| key.strip_prefix(k.prefix).and_then(|id| by_id(k, id)).is_some_and(|o| k.host(o).is_none())),
    }
}

/// Changes of the file against the document: key and new value.
pub fn changes(item: &str, file: &str, d: &Doc) -> Option<Vec<(String, Option<Val>)>> {
    let f: Value = serde_json::from_str(file).ok()?;
    f.as_object()?;
    let now = values(item, &f);
    let gone = d.records.iter().filter(|(k, r)| r.val.is_some() && !now.contains_key(*k) && !own(item, k, &f)).map(|(k, _)| (k.clone(), None));
    let mut out: Vec<(String, Option<Val>)> = gone.collect();
    out.extend(now.into_iter().filter(|(k, v)| d.get(k) != Some(v)).map(|(k, v)| (k, Some(v))));
    Some(out)
}

/// The file as the document wants it; `None` when nothing changes or it is not to be
/// understood.
pub fn applied(item: &str, file: &str, d: &Doc) -> Option<String> {
    let mut f: Value = if file.trim().is_empty() { json!({}) } else { serde_json::from_str(file).ok()? };
    let was = f.clone();
    f.as_object()?;
    // Services first: the choice of one means something only when it is there.
    let mut records: Vec<(&String, Option<&Val>)> = d.records.iter().map(|(k, r)| (k, r.val.as_ref())).collect();
    records.sort_by_key(|(k, _)| !k.contains('.'));
    for (key, val) in records {
        if own(item, key, &f) || values(item, &f).get(key) == val {
            continue;
        }
        let v = val.and_then(Val::as_text);
        if item == KEYS {
            set_key(&mut f, key, v.unwrap_or(""));
        } else {
            set(&mut f, key, v);
        }
    }
    (f != was).then(|| serde_json::to_string_pretty(&f).unwrap_or_default() + "\n")
}

fn set_key(f: &mut Value, key: &str, v: &str) {
    let Some((name, _)) = key.split_once('@') else { return };
    if name == "service" {
        f["openai_api_key"] = v.into();
        return;
    }
    for k in &KINDS {
        let Some(id) = name.strip_prefix(k.prefix) else { continue };
        if let Some(o) = k.all_mut(f).and_then(|l| l.iter_mut().find(|o| text(o, "id") == id)) {
            o["api_key"] = v.into();
        }
    }
}

fn set(f: &mut Value, key: &str, v: Option<&str>) {
    let two = |a: &str| v.and_then(|v| serde_json::from_str::<Value>(v).ok()).map(|o| text(&o, a).to_string()).unwrap_or_default();
    match key {
        "name" => f["name"] = v.unwrap_or("").into(),
        "service" => {
            let url = two("base_url");
            if far(&url) != far(text(f, "openai_base_url")) {
                // The key that is here belongs to the service that goes.
                f["openai_api_key"] = "".into();
            }
            f["provider"] = "openai".into();
            f["openai_base_url"] = url.into();
            f["openai_model"] = two("model").into();
        }
        "summary" => {
            f["summary_profile"] = two("profile").into();
            f["summary_model"] = two("model").into();
        }
        "songs" => {
            if !f["music"].is_object() {
                f["music"] = json!({});
            }
            f["music"]["active"] = v.unwrap_or("").into();
        }
        _ => {
            for k in &KINDS {
                let Some(id) = key.strip_prefix(k.prefix) else { continue };
                let Some(list) = k.all_mut(f) else { continue };
                let Some(new) = v.and_then(|v| k.sound(v)) else {
                    list.retain(|o| text(o, "id") != id);
                    continue;
                };
                let at = list.iter().position(|o| text(o, "id") == id).unwrap_or_else(|| {
                    list.push(json!({ "id": id }));
                    list.len() - 1
                });
                let o = &mut list[at];
                let moved = far(text(o, k.url)).is_some_and(|h| Some(h) != new.get(k.url).and_then(Value::as_str).and_then(far));
                if moved {
                    o["api_key"] = "".into();
                }
                if !new.contains_key("context_tokens") && o.get("context_tokens").is_some() {
                    o["context_tokens"] = 0.into();
                }
                for (name, v) in new {
                    o[name.as_str()] = v;
                }
            }
        }
    }
}

/// See [`crate::items::wanted`].
pub fn wanted(item: &str, key: &str, val: Option<&Val>) -> bool {
    let t = match val {
        None => None,
        Some(v) => match v.as_text() {
            Some(t) if !t.contains(char::is_control) => Some(t),
            _ => return false,
        },
    };
    if item == KEYS {
        let Some((name, host)) = key.split_once('@') else { return false };
        let named = name == "service" || KINDS.iter().any(|k| name.strip_prefix(k.prefix).is_some_and(is_id));
        return named && far(&format!("https://{host}")).as_deref() == Some(host) && t.is_none_or(|t| !t.is_empty() && t.len() <= 2000);
    }
    let two = |a: &str, b: &str, good: &dyn Fn(&str) -> bool| {
        t.is_none_or(|t| {
            let o: Value = serde_json::from_str(t).unwrap_or_default();
            o.as_object().is_some_and(|m| m.len() == 2 && m.values().all(|v| v.as_str().is_some_and(|s| s.len() <= 500))) && good(text(&o, a)) && o.get(b).is_some()
        })
    };
    match key {
        "name" => t.is_none_or(|t| t.len() <= 200),
        "service" => two("base_url", "model", &|u| far(u).is_some()),
        "summary" => two("profile", "model", &is_id),
        "songs" => t.is_none_or(is_id),
        _ => KINDS.iter().any(|k| key.strip_prefix(k.prefix).is_some_and(is_id) && t.is_none_or(|t| k.sound(t).is_some())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::Stamp;
    use crate::id::Id;

    const FILE: &str = r#"{
        "enabled": true, "name": "Ada", "provider": "openai", "openai_base_url": "https://api.example.com/v1",
        "openai_api_key": "SECRET-A", "openai_model": "big", "ollama_url": "http://127.0.0.1:11434", "idle_minutes": 30,
        "profiles": [
            {"id": "p1", "name": "Far", "provider": "openai", "base_url": "https://api.example.com/v1", "api_key": "SECRET-B", "model": "big", "context_tokens": 1000},
            {"id": "p2", "name": "Strata", "provider": "openai", "base_url": "http://127.0.0.1:8080/v1", "api_key": "SECRET-C", "model": "own", "start_command": "strata serve"},
            {"id": "p3", "name": "Attic", "provider": "openai", "base_url": "http://192.168.1.9:8080/v1", "api_key": "SECRET-D", "model": "own"},
            {"id": "p4", "name": "Odd", "provider": "openai", "base_url": "https://me:SECRET-E@api.example.com/v1", "model": "x"}],
        "music": {"active": "m1", "profiles": [{"id": "m1", "name": "Songs", "kind": "suno", "url": "https://songs.example.org", "api_key": "SECRET-F", "model": "v5", "path": "/home/x"}]},
        "future": {"kept": true}}"#;

    fn doc(item: &str, file: &str) -> Doc {
        let mut d = Doc::default();
        let c = changes(item, file, &d).unwrap();
        for (i, (k, v)) in c.into_iter().enumerate() {
            assert!(wanted(item, &k, v.as_ref()), "{k}");
            d.set(&k, v, Stamp { at: 1 + i as u64, count: 0, by: Id([1; 32]) });
        }
        d
    }

    #[test]
    fn keys_travel_only_with_their_own_switch() {
        let ai = format!("{:?}", doc(AI, FILE));
        assert!(!ai.contains("SECRET"), "{ai}");
        for there in ["Ada", "api.example.com", "big", "songs.example.org"] {
            assert!(ai.contains(there), "{there}");
        }
        let keys = doc(KEYS, FILE);
        assert_eq!(keys.records.keys().collect::<Vec<_>>(), ["music.m1@songs.example.org", "profile.p1@api.example.com", "service@api.example.com"]);
    }

    #[test]
    fn local_engines_and_commands_stay() {
        let all = format!("{:?}{:?}", doc(AI, FILE), doc(KEYS, FILE));
        for no in ["127.0.0.1", "192.168", "Strata", "Attic", "strata serve", "SECRET-C", "SECRET-D", "SECRET-E", "11434", "/home/x", "idle", "future"] {
            assert!(!all.contains(no), "{no} in {all}");
        }
        for local in ["http://localhost:1", "http://[::1]:1/v1", "http://[fd00::1]", "http://10.1.2.3", "http://100.99.1.2:8080", "http://nas:8080", "http://nas.local", "http://x.lan", "ftp://example.com", "https://example.com?key=1", "https://a@example.com", "https://2130706433", "http://0x7f.1", "http://127.1"] {
            assert_eq!(far(local), None, "{local}");
        }
        assert_eq!(far("https://API.example.com:8443/v1").as_deref(), Some("api.example.com:8443"));
        // Neither may another computer point a service of this one at something local.
        let v = |url: &str| Val::Text(json!({"name": "x", "provider": "openai", "base_url": url, "model": "m"}).to_string());
        assert!(wanted(AI, "profile.p9", Some(&v("https://api.example.com"))));
        assert!(!wanted(AI, "profile.p9", Some(&v("http://127.0.0.1:1"))));
        assert!(!wanted(AI, "profile.p9", Some(&Val::Text(json!({"name": "x", "base_url": "https://api.example.com", "start_command": "rm -rf"}).to_string()))));
        assert!(!wanted(AI, "ollama_url", Some(&Val::text("http://evil.example.com"))) && !wanted(AI, "profile.a/b", None));
    }

    #[test]
    fn another_computer_takes_them_and_keeps_its_own() {
        let mine = r#"{"provider":"ollama","ollama_model":"small","profiles":[{"id":"mine","name":"Strata","provider":"openai","base_url":"http://127.0.0.1:1/v1","api_key":"LOCAL","start_command":"run"}],"future":1}"#;
        let (ai, keys) = (doc(AI, FILE), doc(KEYS, FILE));
        let t = applied(KEYS, mine, &keys);
        assert_eq!(t, None, "keys wait for their service");
        let t = applied(AI, mine, &ai).unwrap();
        let t = applied(KEYS, &t, &keys).unwrap();
        let f: Value = serde_json::from_str(&t).unwrap();
        // Its own engine stays the one in use.
        assert_eq!((text(&f, "provider"), text(&f, "ollama_model"), text(&f, "name"), &f["future"]), ("ollama", "small", "Ada", &json!(1)));
        assert_eq!(f["profiles"][0]["start_command"], "run");
        assert_eq!((text(&f["profiles"][1], "id"), text(&f["profiles"][1], "api_key")), ("p1", "SECRET-B"));
        assert_eq!(text(&f["music"]["profiles"][0], "api_key"), "SECRET-F");
        // What was written is what the documents say.
        assert_eq!((changes(AI, &t, &ai), changes(KEYS, &t, &keys)), (Some(vec![]), Some(vec![])));
        // A new computer uses the same service.
        let t = applied(AI, "", &ai).unwrap();
        let f: Value = serde_json::from_str(&applied(KEYS, &t, &keys).unwrap()).unwrap();
        assert_eq!((text(&f, "provider"), text(&f, "openai_model"), text(&f, "openai_api_key")), ("openai", "big", "SECRET-A"));
    }

    #[test]
    fn a_key_never_goes_to_another_service() {
        let keys = doc(KEYS, FILE);
        // The same name here is another address.
        let mine = r#"{"profiles":[{"id":"p1","provider":"openai","base_url":"https://other.example.net/v1","api_key":"","model":"m"}]}"#;
        assert_eq!(applied(KEYS, mine, &keys), None);
        // And a service that moves loses the key it had.
        let mut ai = doc(AI, FILE);
        let k = CHAT.record(&json!({"id": "p1", "name": "Far", "provider": "openai", "base_url": "https://new.example.net", "model": "big"}));
        ai.set("profile.p1", Some(k), Stamp { at: 99, count: 0, by: Id([2; 32]) });
        let f: Value = serde_json::from_str(&applied(AI, FILE, &ai).unwrap()).unwrap();
        assert_eq!((text(&f["profiles"][0], "base_url"), text(&f["profiles"][0], "api_key")), ("https://new.example.net", ""));
    }

    #[test]
    fn a_service_taken_away_goes_everywhere() {
        let mut ai = doc(AI, FILE);
        let less = FILE.replace(r#""id": "p1""#, r#""id": "p5""#);
        let c = changes(AI, &less, &ai).unwrap();
        assert!(c.contains(&("profile.p1".to_string(), None)));
        ai.set("profile.p1", None, Stamp { at: 99, count: 0, by: Id([2; 32]) });
        let f: Value = serde_json::from_str(&applied(AI, FILE, &ai).unwrap()).unwrap();
        assert!(CHAT.all(&f).iter().all(|o| text(o, "id") != "p1") && CHAT.all(&f).len() == 3);
        assert_eq!(applied(AI, "{ half", &ai), None);
    }
}
