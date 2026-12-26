//! Against fake servers only: no service is ever called, no model is run.

use serde_json::{json, Value};

use super::*;
use crate::service::to_base64;
use crate::testing::Server;

const KEY: &str = "sk-very-secret-key";

fn png() -> Vec<u8> {
    [&b"\x89PNG\r\n\x1a\n"[..], &[7; 60]].concat()
}

fn setup(kind: Kind, s: &Server) -> Setup {
    Setup { kind, url: s.url(), api_key: KEY.into(), ..Setup::default() }
}

fn fox() -> Request {
    Request { prompt: "a red fox".into(), width: 1344, height: 768, seed: Some(5), image: None }
}

fn go(s: &Setup, r: &Request) -> Result<Picture, Fail> {
    draw(s, r, &AtomicBool::new(false), &mut |_| {})
}

fn sent(s: &Server, route: &str) -> Value {
    serde_json::from_str(&s.requests().iter().find(|r| r.0 == route).unwrap_or_else(|| panic!("no {route}: {:?}", s.requests())).1).unwrap()
}

#[test]
fn nobody_draws_until_somebody_is_chosen() {
    let mut c: crate::Config = serde_json::from_str("{}").unwrap();
    assert!(c.images.current().is_none());
    c.images.choose(Some(Kind::Flux));
    c.images.current_mut().unwrap().api_key = KEY.into();
    c.images.choose(Some(Kind::Local));
    c.images.choose(None);
    assert!(c.images.current().is_none());
    c.images.choose(Some(Kind::Flux));
    assert_eq!((c.images.current().unwrap().api_key.as_str(), c.images.setups.len()), (KEY, 2));
    assert!(!format!("{c:?}").contains(KEY));
    let back: crate::Config = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
    assert_eq!(back.images, c.images);
    for k in KINDS {
        assert_eq!(Kind::by_id(k.id()), Some(k));
        assert!(!k.is_service() || (!models(k).is_empty() && k.facts().key_url.starts_with("https://")));
    }
}

#[test]
fn shapes_fit_what_each_takes() {
    let r = fox();
    assert_eq!((r.ratio(&["1:1", "16:9", "9:16"]), r.sized(64, 2048)), ("16:9", (1344, 768)));
    assert_eq!(Request { width: 10, height: 9000, ..fox() }.sized(16, 1536), (256, 1536));
}

#[test]
fn servers_shaped_as_openais() {
    let ok = json!({ "data": [{ "b64_json": to_base64(&png()) }] }).to_string();
    let s = Server::start(vec![("POST /v1/images/generations", 200, ok.clone().into()), ("POST /v1/images/edits", 200, ok.clone().into())]);
    assert_eq!(go(&setup(Kind::Server, &s), &fox()).unwrap(), Picture { bytes: png(), ext: "png" });
    let b = sent(&s, "POST /v1/images/generations");
    assert_eq!((b["size"].as_str(), b.get("model")), (Some("1344x768"), None));
    go(&setup(Kind::Server, &s), &Request { image: Some(png()), ..fox() }).unwrap();
    let form = s.requests().iter().find(|r| r.0 == "POST /v1/images/edits").unwrap().1.clone();
    assert!(form.contains("name=\"image\"; filename=\"image.png\"") && form.contains("a red fox"));

    let s = Server::start(vec![("POST /images/edits", 200, ok.clone().into()), ("POST /images/generations", 200, ok.into())]);
    go(&setup(Kind::OpenAi, &s), &Request { image: Some(png()), width: 512, height: 512, ..fox() }).unwrap();
    let b = sent(&s, "POST /images/edits");
    assert!(b["images"][0]["image_url"].as_str().unwrap().starts_with("data:image/png;base64,") && b["size"] == "816x816");
    go(&setup(Kind::MiniMax, &s), &fox()).unwrap();
    let b = sent(&s, "POST /images/generations");
    assert_eq!((b["aspect_ratio"].as_str(), b["area"].as_str(), b["response_format"].as_str()), (Some("16:9"), Some("1K"), Some("b64_json")));
}

#[test]
fn recraft_and_no_credit() {
    let s = Server::start(vec![("POST /images/generations", 400, json!({"code": "not_enough_credits", "message": "Not enough credits"}).to_string().into()), ("GET /users/me", 200, r#"{"credits": 2500}"#.into())]);
    let p = setup(Kind::Recraft, &s);
    assert_eq!(go(&p, &fox()), Err(Fail::Credit));
    assert_eq!(test(&p), Ok(Some("$2.50".into())));
}

#[test]
fn google_keeps_the_last_picture_and_says_why_not() {
    let part = |b: &[u8]| json!({ "inlineData": { "mimeType": "image/png", "data": to_base64(b) } });
    let mut draft = part(b"\xff\xd8\xff draft");
    draft["thought"] = json!(true);
    let route = "POST /models/gemini-nano-banana-3:generateContent";
    let s = Server::start(vec![(route, 200, json!({ "candidates": [{ "content": { "parts": [draft, { "text": "Here" }, part(&png())] } }] }).to_string().into())]);
    let p = setup(Kind::Google, &s);
    assert_eq!(go(&p, &fox()).unwrap().ext, "png");
    assert_eq!(sent(&s, route)["generationConfig"]["imageConfig"]["aspectRatio"], "16:9");
    s.set(route, 200, json!({ "candidates": [{ "finishReason": "IMAGE_SAFETY" }] }).to_string());
    assert_eq!(go(&p, &fox()), Err(Fail::Refused("IMAGE_SAFETY".into())));
}

#[test]
fn flux_is_asked_until_it_is_ready() {
    let s = Server::start(vec![("GET /credits", 200, r#"{"credits": 150}"#.into()), ("GET /pic", 200, png())]);
    let at = |x: &str| format!("{}{x}", s.url());
    s.set("POST /flux-3.1-image", 200, json!({ "id": "1", "polling_url": at("/job") }).to_string());
    s.set("GET /job", 200, json!({ "status": "Ready", "result": { "sample": at("/pic") } }).to_string());
    let p = setup(Kind::Flux, &s);
    assert_eq!(go(&p, &fox()).unwrap().bytes, png());
    assert_eq!(test(&p), Ok(Some("$1.50".into())));
    s.set("GET /job", 200, json!({ "status": "Content Moderated", "details": { "Moderation Reasons": ["Violence"] } }).to_string());
    assert_eq!(go(&p, &fox()), Err(Fail::Refused("Content Moderated: Violence".into())));
    // The key is not taken to another host.
    s.set("POST /flux-3.1-image", 200, json!({ "polling_url": "https://evil.example/job" }).to_string());
    assert!(matches!(go(&p, &fox()), Err(Fail::Other(_))));
}

#[test]
fn a_webui_of_ones_own() {
    let s = Server::start(vec![("POST /sdapi/v1/img2img", 200, json!({ "images": [to_base64(&png())] }).to_string().into())]);
    let p = Setup { api_key: String::new(), ..setup(Kind::WebUi, &s) };
    go(&p, &Request { image: Some(png()), ..fox() }).unwrap();
    assert_eq!(sent(&s, "POST /sdapi/v1/img2img")["seed"], 5);
}

#[test]
fn errors_never_hold_the_key() {
    let s = Server::start(vec![("POST /images/generations", 422, json!({ "error": { "message": format!("bad key {KEY}") } }).to_string().into())]);
    let e = go(&setup(Kind::OpenAi, &s), &fox()).unwrap_err();
    assert!(!e.to_string().contains(KEY) && matches!(e, Fail::Refused(_)));
    assert_eq!(go(&Setup { kind: Kind::OpenAi, ..Setup::default() }, &fox()), Err(Fail::Key));
}
