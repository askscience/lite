//! `lite-feeds --mcp` through its real stdio server, in a private home, with
//! the feeds served by a tiny HTTP server on 127.0.0.1 (no outside sites):
//! every tool, the database the window reads, the refresh messages, the
//! conditional requests.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use lite_compat::Db;
use lite_feeds_core::{store, MIGRATIONS};
use lite_mcp::testing::{Sandbox, TIMEOUT};
use serde_json::{json, Value};

const BIN: &str = env!("CARGO_BIN_EXE_lite-feeds");
const USER: &str = "local";

/// What the fixture server saw: (path, If-None-Match) per request.
type Log = Arc<Mutex<Vec<(String, String)>>>;

fn rss(base: &str) -> String {
    let mut items = String::new();
    for n in 1..=3 {
        items.push_str(&format!(
            "<item><title>River story {n}</title><link>{base}/story{n}.html</link><guid>{base}/story{n}</guid>\
             <pubDate>Mon, 0{n} Dec 2026 10:00:00 GMT</pubDate>\
             <description><![CDATA[<p>The river rose by {n} metres. <a href=\"{base}/more\">More</a></p>]]></description></item>"
        ));
    }
    format!("<?xml version=\"1.0\"?><rss version=\"2.0\"><channel><title>River News</title><link>{base}/</link>{items}</channel></rss>")
}

fn atom(base: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?><feed xmlns=\"http://www.w3.org/2005/Atom\"><title>Hill Notes</title>\
         <link href=\"{base}/hill/\"/><id>{base}/hill</id><updated>2026-12-10T10:00:00Z</updated>\
         <entry><title>Snow on the hill</title><id>{base}/hill/1</id><link href=\"{base}/hill/1.html\"/>\
         <updated>2026-12-10T10:00:00Z</updated><content type=\"html\">&lt;h2&gt;Snow&lt;/h2&gt;&lt;p&gt;A long white winter starts early this year on the hill above the town.&lt;/p&gt;</content></entry></feed>"
    )
}

fn podcast(base: &str) -> String {
    format!(
        "<?xml version=\"1.0\"?><rss version=\"2.0\" xmlns:itunes=\"http://www.itunes.com/dtds/podcast-1.0.dtd\"><channel><title>Night Radio</title>\
         <link>{base}/radio</link>\
         <item><title>Episode one</title><guid>{base}/ep1</guid><pubDate>Tue, 01 Dec 2026 10:00:00 GMT</pubDate>\
         <enclosure url=\"{base}/ep1.mp3\" type=\"audio/mpeg\" length=\"2048\"/><itunes:duration>12:30</itunes:duration></item>\
         <item><title>Episode two</title><guid>{base}/ep2</guid><pubDate>Wed, 02 Dec 2026 10:00:00 GMT</pubDate>\
         <enclosure url=\"{base}/ep2.mp3\" type=\"audio/mpeg\" length=\"2048\"/></item></channel></rss>"
    )
}

/// Serves the fixtures; `/rss.xml` carries an ETag and answers 304 to it.
fn serve() -> (String, Log) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let log: Log = Arc::default();
    let (b, l) = (base.clone(), log.clone());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut s) = stream else { continue };
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut line = String::new();
            if r.read_line(&mut line).is_err() {
                continue;
            }
            let path = line.split_whitespace().nth(1).unwrap_or("/").to_string();
            let mut inm = String::new();
            loop {
                let mut h = String::new();
                if r.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                    break;
                }
                if let Some(v) = h.to_ascii_lowercase().strip_prefix("if-none-match:") {
                    inm = v.trim().to_string();
                }
            }
            l.lock().unwrap().push((path.clone(), inm.clone()));
            let (status, ctype, body, etag): (&str, &str, Vec<u8>, &str) = match path.as_str() {
                "/rss.xml" if inm == "\"v1\"" => ("304 Not Modified", "application/rss+xml", Vec::new(), "\"v1\""),
                "/rss.xml" => ("200 OK", "application/rss+xml", rss(&b).into_bytes(), "\"v1\""),
                "/atom.xml" => ("200 OK", "application/atom+xml", atom(&b).into_bytes(), ""),
                "/pod.xml" => ("200 OK", "application/rss+xml", podcast(&b).into_bytes(), ""),
                "/ep1.mp3" | "/ep2.mp3" => ("200 OK", "audio/mpeg", vec![7u8; 2048], ""),
                "/site.html" => (
                    "200 OK",
                    "text/html",
                    format!(
                        "<html><head><title>Two feeds</title><link rel=\"alternate\" type=\"application/rss+xml\" title=\"River\" href=\"{b}/rss.xml\">\
                         <link rel=\"alternate\" type=\"application/atom+xml\" title=\"Hill\" href=\"{b}/atom.xml\"></head><body></body></html>"
                    )
                    .into_bytes(),
                    "",
                ),
                "/hill.html" => (
                    "200 OK",
                    "text/html",
                    format!("<html><head><link rel=\"alternate\" type=\"application/atom+xml\" href=\"{b}/atom.xml\"></head><body>hill</body></html>").into_bytes(),
                    "",
                ),
                p if p.starts_with("/story") => (
                    "200 OK",
                    "text/html",
                    "<html><head><title>Story</title></head><body><article><h1>River story</h1>\
                     <p>The whole article, much longer than the teaser in the feed, with every detail of the flood and the people who watched the water rise along the old stone bridge.</p>\
                     <p>A second paragraph about the town council meeting that evening, the sandbags, the volunteers and the long night that followed for everybody living by the river.</p>\
                     <p>A third paragraph closes the story with the forecast for the coming days and the advice of the regional authority to stay away from the banks until the water goes down again.</p>\
                     </article></body></html>"
                        .as_bytes()
                        .to_vec(),
                    "",
                ),
                _ => ("404 Not Found", "text/plain", b"missing".to_vec(), ""),
            };
            let etag = if etag.is_empty() { String::new() } else { format!("ETag: {etag}\r\n") };
            let head = format!("HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\n{etag}Connection: close\r\n\r\n", body.len());
            let _ = s.write_all(head.as_bytes());
            let _ = s.write_all(&body);
        }
    });
    (base, log)
}

fn db(sb: &Sandbox) -> Db {
    let db = Db::open_file(&sb.data_dir("feeds").join("feeds.db")).unwrap();
    db.migrate(MIGRATIONS).unwrap();
    db
}

fn names(v: &Value, key: &str) -> Vec<String> {
    v.as_array().unwrap().iter().map(|x| x[key].as_str().unwrap_or("").to_string()).collect()
}

#[test]
fn tools_are_listed_with_schemas() {
    let sb = Sandbox::new("feeds-list");
    let mut c = sb.start(BIN);
    assert_eq!(c.server_info()["name"], "lite-feeds");
    assert!(c.instructions().contains("feeds_items"));
    assert!(c.instructions().split_whitespace().count() < 120);
    let tools = c.list_tools(TIMEOUT).unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "feeds_list", "feeds_subscribe", "feeds_unsubscribe", "feeds_update", "feeds_folders", "feeds_items", "feeds_read", "feeds_mark",
            "feeds_refresh", "feeds_suggest", "feeds_opml", "feeds_pins", "feeds_settings", "podcasts_play", "podcasts_control", "podcasts_queue", "podcasts_download",
        ]
    );
    let t = |n: &str| tools.iter().find(|t| t.name == n).unwrap();
    for n in ["feeds_list", "feeds_items", "feeds_suggest"] {
        assert!(t(n).read_only(), "{n}");
    }
    assert!(t("feeds_unsubscribe").destructive());
    assert!(t("feeds_subscribe").open_world() && t("feeds_refresh").open_world());
    for tool in &tools {
        assert_eq!(tool.input_schema["type"], "object", "{}", tool.name);
        assert!(!tool.description.is_empty() && tool.title.is_some(), "{}", tool.name);
    }
    let s = sb.ok(&mut c, "feeds_suggest", json!({"lang": "it"}));
    assert!(!s["suggestions"].as_array().unwrap().is_empty());
}

#[test]
fn subscribe_read_mark_refresh_unsubscribe() {
    let (base, log) = serve();
    let sb = Sandbox::new("feeds-flow");
    let window = sb.listen("lite-feeds");
    let widgets = sb.listen("lite-feeds-widgets");
    let mut c = sb.start(BIN);

    // A feed address subscribes at once, into a new folder.
    let river = sb.ok(&mut c, "feeds_subscribe", json!({"url": format!("{base}/rss.xml"), "folder": "News"}));
    assert_eq!(river["title"], "River News");
    assert_eq!(river["unread"], 3);
    assert_eq!(river["already_subscribed"], false);
    assert_eq!(window.messages(), ["refresh"]);
    assert_eq!(widgets.messages(), ["refresh"]);
    assert_eq!(sb.ok(&mut c, "add_feed", json!({"url": format!("{base}/rss.xml")}))["already_subscribed"], true);

    // A site with two feeds offers them; one with one feed subscribes to it.
    let choices = sb.ok(&mut c, "feeds_subscribe", json!({"url": format!("{base}/site.html")}));
    assert_eq!(names(&choices["choices"], "title"), ["River", "Hill"]);
    let hill = sb.ok(&mut c, "feeds_subscribe", json!({"url": format!("{base}/hill.html")}));
    assert_eq!(hill["title"], "Hill Notes");
    assert!(sb.err(&mut c, "feeds_subscribe", json!({})).contains("url required"));

    // The window reads what the tools wrote.
    let d = db(&sb);
    assert_eq!(store::feeds(&d, USER).unwrap().len(), 2);
    let list = sb.ok(&mut c, "feeds_list", json!({}));
    assert_eq!(list["unread"], 4);
    assert_eq!(list["folders"], json!(["News"]));
    let river_row = list["feeds"].as_array().unwrap().iter().find(|f| f["title"] == "River News").unwrap();
    assert_eq!(river_row["folder"], "News");

    // Items, newest first; by feed, folder and full-text search.
    let items = sb.ok(&mut c, "feeds_items", json!({}));
    assert_eq!(items["count"], 4);
    assert_eq!(items["items"][0]["title"], "Snow on the hill");
    assert_eq!(sb.ok(&mut c, "feeds_items", json!({"feed": "River News"}))["count"], 3);
    assert_eq!(sb.ok(&mut c, "feeds_items", json!({"folder": "news", "limit": 2}))["count"], 2);
    let found = sb.ok(&mut c, "feeds_search", json!({"query": "snow"}));
    assert_eq!(names(&found["items"], "title"), ["Snow on the hill"]);
    let id = items["items"][1]["item_id"].as_str().unwrap().to_string();

    // Reading a teaser fetches the full article from its page and marks it read.
    let r = sb.ok(&mut c, "feeds_read", json!({"item_id": id}));
    assert_eq!(r["read"], true);
    assert_eq!(r["full_text"], true, "{r}");
    assert!(r["text"].as_str().unwrap().contains("town council"));
    assert!(store::item(&d, USER, &id).unwrap().read);
    // "This article": the one the window opened last.
    std::fs::write(sb.data_dir("feeds").join("opened"), &id).unwrap();
    assert_eq!(sb.ok(&mut c, "feeds_read", json!({"mark_read": false}))["item_id"], id);

    // Marks: star, unread, all read in one feed.
    window.messages();
    assert!(sb.ok(&mut c, "feeds_mark", json!({"item_ids": [id], "starred": true, "read": false}))["changed"].as_u64().unwrap() >= 1);
    assert_eq!(window.messages(), ["refresh"]);
    assert_eq!(sb.ok(&mut c, "feeds_items", json!({"filter": "starred"}))["count"], 1);
    assert!(sb.err(&mut c, "feeds_mark", json!({"item_ids": [id]})).contains("say what to mark"));
    let all = sb.ok(&mut c, "feeds_mark", json!({"all": true, "feed": "River News"}));
    assert_eq!(all["unread"], 1);

    // The first refresh stores the ETag; the next sends it back and gets 304.
    sb.ok(&mut c, "feeds_refresh", json!({"feed": "River News"}));
    log.lock().unwrap().clear();
    let r = sb.ok(&mut c, "feeds_refresh", json!({"feed": "River News"}));
    assert_eq!(r["new_items"], 0, "{r}");
    let seen = log.lock().unwrap().clone();
    assert!(seen.iter().any(|(p, inm)| p == "/rss.xml" && inm == "\"v1\""), "{seen:?}");

    // Feed changes, folders.
    let up = sb.ok(&mut c, "feeds_update", json!({"feed": "Hill Notes", "title": "The Hill", "folder": "Weather", "full_text": true}));
    assert_eq!((up["title"].as_str(), up["full_text"].as_bool()), (Some("The Hill"), Some(true)));
    let f = sb.ok(&mut c, "feeds_folders", json!({"op": "rename", "name": "weather", "new_name": "Sky"}));
    assert_eq!(f["folders"], json!(["News", "Sky"]));
    sb.ok(&mut c, "feeds_folders", json!({"op": "delete", "name": "Sky"}));
    let hill_feed = store::feeds(&d, USER).unwrap().into_iter().find(|f| f.url.ends_with("/atom.xml")).unwrap();
    assert!(hill_feed.folder_id.is_none());
    assert!(sb.err(&mut c, "feeds_folders", json!({"op": "rename", "name": "Nope", "new_name": "x"})).contains("no folder"));

    // Settings.
    let s = sb.ok(&mut c, "feeds_settings", json!({"refresh_minutes": 60, "mark_on_scroll": false}));
    assert_eq!((s["refresh_minutes"].as_i64(), s["mark_on_scroll"].as_bool()), (Some(60), Some(false)));
    assert_eq!(store::settings(&d, USER).refresh_minutes, 60);

    // OPML out and back in, inside the home only.
    let ex = sb.ok(&mut c, "feeds_opml", json!({"op": "export", "path": "Documents/feeds.opml"}));
    let text = std::fs::read_to_string(ex["path"].as_str().unwrap()).unwrap();
    assert!(text.contains("rss.xml") && text.contains("atom.xml"));
    assert!(sb.err(&mut c, "feeds_opml", json!({"op": "export", "path": "../x.opml"})).contains("inside the home"));

    // Unsubscribe removes the feed and its items.
    let gone = sb.ok(&mut c, "feeds_unsubscribe", json!({"feed": "River News"}));
    assert_eq!(gone["title"], "River News");
    assert_eq!(store::feeds(&d, USER).unwrap().len(), 1);
    let im = sb.ok(&mut c, "feeds_opml", json!({"op": "import", "path": "Documents/feeds.opml"}));
    assert_eq!((im["added"].as_u64(), im["skipped"].as_u64()), (Some(1), Some(1)));
}

#[test]
fn podcasts_queue_and_download() {
    let (base, _log) = serve();
    let sb = Sandbox::new("feeds-pod");
    let mut c = sb.start(BIN);
    let pod = sb.ok(&mut c, "podcasts_subscribe", json!({"url": format!("{base}/pod.xml")}));
    assert_eq!(pod["title"], "Night Radio");
    let eps = sb.ok(&mut c, "podcasts_episodes", json!({"filter": "podcasts"}));
    assert_eq!(eps["count"], 2);
    assert_eq!(eps["items"][1]["episode"]["duration_s"], 750);
    let (e1, e2) = (eps["items"][1]["item_id"].as_str().unwrap().to_string(), eps["items"][0]["item_id"].as_str().unwrap().to_string());

    // The queue: add, next puts first, remove, clear.
    sb.ok(&mut c, "podcasts_queue", json!({"op": "add", "item_id": e1}));
    let q = sb.ok(&mut c, "podcasts_queue", json!({"op": "next", "item_id": e2}));
    assert_eq!(names(&q["queue"], "item_id"), [e2.clone(), e1.clone()]);
    let q = sb.ok(&mut c, "podcasts_queue", json!({"op": "remove", "item_id": e2}));
    assert_eq!(names(&q["queue"], "item_id"), [e1.as_str()]);
    assert_eq!(sb.ok(&mut c, "podcasts_queue", json!({"op": "clear"}))["queue"], json!([]));

    // Played state; the player controls belong to the system player.
    sb.ok(&mut c, "feeds_mark", json!({"item_ids": [e1], "played": true}));
    assert_eq!(sb.ok(&mut c, "feeds_items", json!({"filter": "podcasts"}))["items"][1]["episode"]["played"], true);
    assert!(sb.err(&mut c, "podcasts_control", json!({"op": "pause"})).contains("media player"));
    assert_eq!(sb.ok(&mut c, "podcasts_control", json!({"op": "speed", "value": 1.5}))["value"], 1.5);
    assert!(sb.err(&mut c, "podcasts_play", json!({})).contains("queue is empty"));

    // A download in the background (no window running), into ~/Podcasts.
    let d = sb.ok(&mut c, "podcasts_download", json!({"item_id": e2}));
    let path = d["path"].as_str().unwrap().to_string();
    assert!(path.starts_with(sb.home().join("Podcasts").to_str().unwrap()), "{path}");
    let db = db(&sb);
    let mut state = String::new();
    for _ in 0..100 {
        state = store::item(&db, USER, &e2).unwrap().download_state;
        if state == "done" || state == "error" {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(state, "done");
    assert_eq!(std::fs::metadata(&path).unwrap().len(), 2048);
    let del = sb.ok(&mut c, "podcasts_download", json!({"item_id": e2, "delete": true}));
    assert_eq!(del["deleted"], true);
    assert!(!std::path::Path::new(&path).exists());
}
