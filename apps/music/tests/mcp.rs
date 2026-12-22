//! `lite-music --mcp` through its real stdio server, in a private home with
//! a few tiny tagged WAV files in ~/Music: the library, playlist and
//! favourite tools on the store the window reads, the commands the player
//! gets (a stand-in socket takes them, so no player starts and nothing
//! sounds), and the network tools' argument checks (no network here).

use std::path::Path;

use lite_mcp::testing::{Listener, Sandbox, TIMEOUT};
use lite_mcp::Client;
use serde_json::{json, Value};

const BIN: &str = env!("CARGO_BIN_EXE_lite-music");

/// Half a second of 8 kHz mono silence with RIFF INFO tags.
fn wav(path: &Path, title: &str, artist: &str, album: &str, genre: &str) {
    let mut info = b"INFO".to_vec();
    for (id, text) in [(b"INAM", title), (b"IART", artist), (b"IPRD", album), (b"IGNR", genre)] {
        let mut v = text.as_bytes().to_vec();
        v.push(0);
        info.extend_from_slice(id);
        info.extend_from_slice(&(v.len() as u32).to_le_bytes());
        if v.len() % 2 == 1 {
            v.push(0);
        }
        info.extend_from_slice(&v);
    }
    let data = vec![0u8; 8000];
    let mut body = b"WAVE".to_vec();
    body.extend_from_slice(b"fmt ");
    body.extend_from_slice(&16u32.to_le_bytes());
    body.extend_from_slice(&1u16.to_le_bytes()); // PCM
    body.extend_from_slice(&1u16.to_le_bytes()); // mono
    body.extend_from_slice(&8000u32.to_le_bytes());
    body.extend_from_slice(&16000u32.to_le_bytes());
    body.extend_from_slice(&2u16.to_le_bytes());
    body.extend_from_slice(&16u16.to_le_bytes());
    body.extend_from_slice(b"data");
    body.extend_from_slice(&(data.len() as u32).to_le_bytes());
    body.extend_from_slice(&data);
    body.extend_from_slice(b"LIST");
    body.extend_from_slice(&(info.len() as u32).to_le_bytes());
    body.extend_from_slice(&info);
    let mut out = b"RIFF".to_vec();
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&body);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, out).unwrap();
}

/// The server with a null audio sink, whatever a test makes it start.
fn start(sb: &Sandbox) -> Client {
    let mut cmd = sb.command(BIN);
    cmd.env("LITE_AUDIO", "null").arg(lite_mcp::FLAG);
    Client::start(cmd, TIMEOUT).expect("the MCP server starts")
}

/// Three tracks in ~/Music (two albums), one file in ~/Downloads, scanned.
fn library() -> (Sandbox, Client) {
    let sb = Sandbox::new("music");
    let music = sb.home().join("Music");
    wav(&music.join("Miles Davis/Kind of Blue/01 So What.wav"), "So What", "Miles Davis", "Kind of Blue", "Jazz");
    wav(&music.join("Miles Davis/Kind of Blue/03 Blue in Green.wav"), "Blue in Green", "Miles Davis", "Kind of Blue", "Jazz");
    wav(&music.join("Massive Attack/Mezzanine/03 Teardrop.wav"), "Teardrop", "Massive Attack", "Mezzanine", "Trip-Hop");
    wav(&sb.home().join("Downloads/Nina Simone - Sinnerman.wav"), "Sinnerman", "Nina Simone", "Pastel Blues", "Jazz");
    let mut c = start(&sb);
    let st = sb.ok(&mut c, "music_library", json!({ "scan": true }));
    assert_eq!(st["scanned"]["added"], 3, "{st}");
    assert_eq!(st["summary"]["tracks"], 3);
    assert_eq!(st["scan_started"], false);
    (sb, c)
}

fn track_ids(v: &Value, key: &str) -> Vec<String> {
    v[key].as_array().unwrap().iter().map(|t| t["id"].as_str().unwrap().to_string()).collect()
}

/// The JSON of `verb <json>` messages, in order.
fn sent(l: &Listener, verb: &str) -> Vec<Value> {
    l.messages().iter().filter_map(|m| m.strip_prefix(verb).and_then(|r| r.strip_prefix(' ')).map(|r| serde_json::from_str(r).unwrap())).collect()
}

#[test]
fn lists_liteauras_tools() {
    let sb = Sandbox::new("music");
    let mut c = start(&sb);
    assert_eq!(c.server_info()["name"], "lite-music");
    let tools = c.list_tools(TIMEOUT).unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["music_browse", "music_control", "music_discover", "music_download", "music_favorite", "music_library", "music_lookup", "music_now_playing", "music_pins", "music_play", "music_playlist_create", "music_playlist_edit", "music_playlists", "music_queue", "music_radio_favorite", "music_radio_play", "music_radio_search", "music_radio_stations", "music_search", "music_stop", "music_write_tags"]);
    let get = |n: &str| tools.iter().find(|t| t.name == n).unwrap();
    assert!(get("music_search").read_only());
    assert!(get("music_now_playing").read_only());
    assert!(get("music_write_tags").destructive());
    assert!(!get("music_play").destructive());
    assert!(get("music_radio_search").open_world());
    assert!(!get("music_browse").open_world());
    assert!(c.instructions().split_whitespace().count() < 120);
    // Aliases answer too.
    assert_eq!(sb.ok(&mut c, "stop_music", json!({}))["stopped"], true);
}

#[test]
fn search_and_browse() {
    let (sb, mut c) = library();
    let r = sb.ok(&mut c, "music_search", json!({ "query": "green" }));
    assert_eq!(r["tracks"].as_array().unwrap().len(), 1);
    assert_eq!(r["tracks"][0]["title"], "Blue in Green");
    let r = sb.ok(&mut c, "music_search", json!({ "query": "kind of" }));
    assert_eq!(r["albums"][0]["name"], "Kind of Blue");
    assert_eq!(r["albums"][0]["tracks"], 2);
    assert!(sb.err(&mut c, "music_search", json!({})).contains("query required"));

    let sum = sb.ok(&mut c, "music_browse", json!({}));
    assert_eq!(sum["view"], "summary");
    assert_eq!(sum["count"], 3);
    assert_eq!(sum["folders"][0]["display"], "~/Music");
    let albums = sb.ok(&mut c, "music_browse", json!({ "view": "albums", "artist": "Miles Davis" }));
    assert_eq!(albums["count"], 1);
    assert_eq!(albums["items"][0]["tracks"], 2);
    assert_eq!(sb.ok(&mut c, "music_browse", json!({ "view": "artists" }))["count"], 2);
    assert_eq!(sb.ok(&mut c, "music_browse", json!({ "view": "genres" }))["count"], 2);
    let songs = sb.ok(&mut c, "music_browse", json!({ "view": "songs", "genre": "Trip-Hop" }));
    assert_eq!(songs["items"][0]["title"], "Teardrop");
    let top = sb.ok(&mut c, "music_browse", json!({ "view": "folders" }));
    assert_eq!(top["items"][0]["name"], "~/Music");
    let sub = sb.ok(&mut c, "music_browse", json!({ "view": "folders", "folder": "~/Music/Miles Davis/Kind of Blue" }));
    assert_eq!(sub["count"], 2, "{sub}");
    assert!(sb.err(&mut c, "music_browse", json!({ "view": "folders", "folder": "/etc" })).contains("outside"));
    assert!(sb.err(&mut c, "music_browse", json!({ "view": "planets" })).contains("view must be one of"));
}

#[test]
fn favourites_and_playlists() {
    let (sb, mut c) = library();
    let window = sb.listen("lite-music");
    let jazz = sb.ok(&mut c, "music_search", json!({ "query": "Miles" }));
    let ids = track_ids(&jazz, "tracks");
    assert_eq!(ids.len(), 2);

    // Favourites.
    assert!(sb.err(&mut c, "music_favorite", json!({})).contains("No track is playing"));
    let f = sb.ok(&mut c, "music_favorite", json!({ "track_ids": ids[0] }));
    assert_eq!((f["changed"].as_u64(), f["favorite"].as_bool()), (Some(1), Some(true)));
    assert_eq!(window.messages(), ["refresh"]);
    let favs = sb.ok(&mut c, "music_browse", json!({ "view": "favorites" }));
    assert_eq!(track_ids(&favs, "items"), [ids[0].clone()]);
    sb.ok(&mut c, "music_favorite", json!({ "track_ids": [ids[0]], "on": false }));
    assert_eq!(sb.ok(&mut c, "music_browse", json!({ "view": "favorites" }))["count"], 0);

    // Playlists.
    let p = sb.ok(&mut c, "music_playlist_create", json!({ "name": "Late night", "artist": "miles" }));
    assert_eq!(p["count"], 2);
    let empty = sb.ok(&mut c, "music_playlist_create", json!({ "name": "Empty" }));
    assert_eq!(empty["count"], 0);
    let add = sb.ok(&mut c, "music_playlist_edit", json!({ "playlist": "late night", "op": "add", "query": "Teardrop", "position": 0 }));
    assert_eq!((add["added"].as_u64(), add["count"].as_u64()), (Some(1), Some(3)));
    let one = sb.ok(&mut c, "music_playlists", json!({ "playlist": "Late night" }));
    assert_eq!(one["tracks"][0]["title"], "Teardrop");
    sb.ok(&mut c, "music_playlist_edit", json!({ "playlist": "Late night", "op": "move", "from": 0, "to": 2 }));
    let one = sb.ok(&mut c, "music_playlists", json!({ "playlist": "Late night" }));
    assert_eq!(one["tracks"][2]["title"], "Teardrop");
    let rm = sb.ok(&mut c, "music_playlist_edit", json!({ "playlist": "Late night", "op": "remove", "positions": [2] }));
    assert_eq!((rm["removed"].as_u64(), rm["count"].as_u64()), (Some(1), Some(2)));
    let rn = sb.ok(&mut c, "music_playlist_edit", json!({ "playlist": "Late night", "op": "rename", "name": "Kind of night" }));
    assert_eq!(rn["name"], "Kind of night");
    let all = sb.ok(&mut c, "music_playlists", json!({}));
    assert_eq!(all["count"], 2);
    assert!(sb.err(&mut c, "music_playlist_edit", json!({ "playlist": "Kind of night", "op": "move", "from": 1 })).contains("from and to required"));
    assert!(sb.err(&mut c, "music_playlist_edit", json!({ "playlist": "Nope", "op": "delete" })).contains("No playlist called"));
    sb.ok(&mut c, "music_playlist_edit", json!({ "playlist": "Empty", "op": "delete" }));
    assert_eq!(sb.ok(&mut c, "music_playlists", json!({}))["count"], 1);
    assert!(sb.err(&mut c, "music_playlist_create", json!({ "name": "x", "album": "Nope" })).contains("No album matching"));
}

#[test]
fn playback_goes_to_the_player() {
    let (sb, mut c) = library();
    // Nothing runs: nothing plays, and pausing starts nothing.
    let now = sb.ok(&mut c, "music_now_playing", json!({}));
    assert_eq!(now["kind"], "none");
    let r = sb.ok(&mut c, "music_control", json!({ "command": "pause" }));
    assert_eq!(r["note"], "Nothing is playing.");

    let player = sb.listen("lite-music-player");
    let r = sb.ok(&mut c, "play_music", json!({ "album": "kind of blue" }));
    assert_eq!(r["label"], "Kind of Blue by Miles Davis");
    assert_eq!(r["count"], 2);
    let titles: Vec<&str> = r["tracks"].as_array().unwrap().iter().map(|t| t["title"].as_str().unwrap()).collect();
    // No track numbers in the tags: album order falls back to the titles.
    assert_eq!(titles, ["Blue in Green", "So What"]);
    let load = sent(&player, "load");
    assert_eq!(load.len(), 1);
    assert_eq!(load[0]["tracks"], r["track_ids"]);
    assert_eq!((load[0]["start"].as_u64(), load[0]["play"].as_bool()), (Some(0), Some(true)));

    sb.ok(&mut c, "music_play", json!({ "genre": "jazz", "shuffle": true }));
    let load = sent(&player, "load");
    assert_eq!(load[0]["shuffle"], true);
    assert!(load[0].get("start").is_none(), "the player picks where a shuffle starts");

    let q = sb.ok(&mut c, "music_queue", json!({ "query": "Teardrop", "position": "next" }));
    assert_eq!(q["count"], 1);
    let enq = sent(&player, "enqueue");
    assert_eq!(enq[0]["position"], "next");
    assert_eq!(enq[0]["tracks"].as_array().unwrap().len(), 1);
    assert!(sb.err(&mut c, "music_queue", json!({})).contains("Say what to add"));

    // A file outside the library, by a home-relative path.
    let r = sb.ok(&mut c, "music_play", json!({ "path": "Downloads/Nina Simone - Sinnerman.wav" }));
    assert_eq!(r["label"], "Nina Simone - Sinnerman.wav");
    assert_eq!(r["tracks"][0]["title"], "Sinnerman");
    assert_eq!(sent(&player, "load")[0]["tracks"].as_array().unwrap().len(), 1);
    assert!(sb.err(&mut c, "music_play", json!({ "paths": ["/etc/passwd"] })).len() > 3);
    // ... and it stays out of the library.
    assert_eq!(sb.ok(&mut c, "music_browse", json!({}))["count"], 3);

    sb.ok(&mut c, "music_control", json!({ "command": "volume", "value": 30 }));
    sb.ok(&mut c, "music_control", json!({ "command": "seek", "value": "+30" }));
    sb.ok(&mut c, "music_control", json!({ "command": "shuffle", "value": false }));
    sb.ok(&mut c, "music_control", json!({ "command": "repeat", "value": "one" }));
    sb.ok(&mut c, "music_control", json!({ "command": "next" }));
    sb.ok(&mut c, "music_stop", json!({}));
    let cmds: Vec<String> = player.messages().into_iter().filter(|m| m != "state").collect();
    assert_eq!(cmds, ["volume 30", "seek +30", "shuffle off", "repeat one", "next", "stop"]);
    assert!(sb.err(&mut c, "music_control", json!({ "command": "volume", "value": "loud" })).contains("needs a number"));
    assert!(sb.err(&mut c, "music_control", json!({ "command": "repeat", "value": "twice" })).contains("repeat takes"));
    assert!(sb.err(&mut c, "music_control", json!({ "command": "dance" })).contains("command must be one of"));
    assert!(sb.err(&mut c, "music_play", json!({ "playlist": "Nope" })).contains("No playlist called"));
}

#[test]
fn tags_are_written_into_the_file() {
    let (sb, mut c) = library();
    let r = sb.ok(&mut c, "music_search", json!({ "query": "So What" }));
    let id = r["tracks"][0]["id"].as_str().unwrap().to_string();
    assert!(sb.err(&mut c, "music_write_tags", json!({ "track_id": id })).contains("nothing to write"));
    assert!(sb.err(&mut c, "music_write_tags", json!({})).contains("track_id required"));
    let t = sb.ok(&mut c, "music_write_tags", json!({ "track_id": id, "title": "So What (take 2)", "year": 1959 }));
    assert_eq!(t["title"], "So What (take 2)");
    assert_eq!(t["year"], 1959);
    // The file says so: a full scan reads it again.
    sb.ok(&mut c, "music_library", json!({ "full": true }));
    let r = sb.ok(&mut c, "music_search", json!({ "query": "take 2" }));
    assert_eq!(r["tracks"][0]["id"], id.as_str());
}

#[test]
fn library_folders() {
    let (sb, mut c) = library();
    let extra = sb.home().join("Downloads");
    let r = sb.ok(&mut c, "music_library", json!({ "add_folders": ["~/Downloads"], "online_lookup": false }));
    assert_eq!(r["scanned"]["added"], 1, "{r}");
    assert_eq!(r["summary"]["tracks"], 4);
    assert_eq!(r["online_lookup"], false);
    assert!(r["folders"].as_array().unwrap().iter().any(|f| f["path"] == extra.to_string_lossy().as_ref()));
    let r = sb.ok(&mut c, "music_library", json!({ "remove_folders": "Downloads" }));
    assert_eq!(r["summary"]["tracks"], 3);
    assert!(sb.err(&mut c, "music_library", json!({ "add_folders": ["/etc"] })).contains("outside"));
}

#[test]
fn network_tools_check_their_arguments() {
    let sb = Sandbox::new("music");
    let mut c = start(&sb);
    assert!(sb.err(&mut c, "music_radio_play", json!({})).contains("Give a station name"));
    assert!(sb.err(&mut c, "tune_radio", json!({ "favorite": "Nope FM" })).contains("No favourite station"));
    assert!(sb.err(&mut c, "music_radio_favorite", json!({})).contains("No station is playing"));
    let st = sb.ok(&mut c, "music_radio_stations", json!({ "list": "recent" }));
    assert_eq!((st["list"].as_str(), st["count"].as_u64()), (Some("recent"), Some(0)));
    assert!(sb.err(&mut c, "music_discover", json!({ "source": "spotify" })).contains("source must be one of"));
    assert!(sb.err(&mut c, "music_discover", json!({ "source": "jamendo" })).contains("Jamendo is not set up"));
    assert!(sb.err(&mut c, "music_discover", json!({ "id": "bogus" })).contains("not a discover id"));
    assert!(sb.err(&mut c, "music_play", json!({ "discover_ids": ["bogus"] })).contains("not a discover id"));
    assert!(sb.err(&mut c, "music_download", json!({})).contains("Say which track"));
    assert!(sb.err(&mut c, "music_lookup", json!({})).contains("Say which tracks"));
    assert!(sb.err(&mut c, "music_lookup", json!({ "album": "Nope" })).contains("No album matching"));
    assert!(sb.err(&mut c, "music_play", json!({})).contains("library may be empty"));
}
