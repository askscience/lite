//! Against fake servers only: no service is ever called, no engine started.

use serde_json::Value;
use super::*;
use crate::testing::Server;
use super::custom::Descriptor;
use serde_json::json;

const KEY: &str = "sk-very-secret-key";

fn wav() -> Vec<u8> {
    let mut w = b"RIFF\0\0\0\0WAVEfmt ".to_vec();
    w.resize(200, 1);
    w
}

fn profile(kind: Kind, s: &Server) -> MusicProfile {
    MusicProfile { id: "x".into(), name: "X".into(), kind, url: s.url(), api_key: KEY.into(), ..Default::default() }
}

fn song() -> Request {
    Request { title: "T".into(), style: "slow blues, guitar".into(), lyrics: "[Verse]\nOne line\nAnother\n[Chorus]\nSing \"it\"".into(), seconds: 150, ..Default::default() }
}

/// The song, and the steps on the way.
fn write_with(p: &MusicProfile, r: &Request) -> (Result<Audio, Fail>, Vec<Step>) {
    struct Fast(Box<dyn Service>);
    impl Service for Fast {
        fn test(&mut self) -> Result<Tested, Fail> {
            self.0.test()
        }
        fn submit(&mut self, r: &Request) -> Result<Submitted, Fail> {
            self.0.submit(r)
        }
        fn progress(&mut self, t: &Ticket) -> Result<Progress, Fail> {
            self.0.progress(t)
        }
        fn fetch(&mut self, t: &Ticket) -> Result<Audio, Fail> {
            self.0.fetch(t)
        }
        fn cancel(&mut self, t: &Ticket) -> Result<(), Fail> {
            self.0.cancel(t)
        }
        fn pace(&self) -> Duration {
            Duration::from_millis(5)
        }
    }
    let mut steps = Vec::new();
    let mut s = match open(p) {
        Ok(s) => Fast(s),
        Err(e) => return (Err(e), steps),
    };
    let a = write(&mut s, &r.fitted(&p.caps()), None, &AtomicBool::new(false), &mut |x| steps.push(x));
    (a, steps)
}

fn body(s: &Server, route: &str) -> Value {
    serde_json::from_str(&s.requests().iter().find(|r| r.0 == route).unwrap_or_else(|| panic!("no {route}: {:?}", s.requests())).1).unwrap()
}

#[test]
fn nobody_writes_songs_until_somebody_is_chosen() {
    let c: crate::Config = serde_json::from_str("{}").unwrap();
    assert!(c.music.current().is_none() && c.music.profiles.is_empty());
    let mut m = Music::default();
    let a = m.choose(Kind::Google);
    m.current_mut().unwrap().api_key = KEY.into();
    let b = m.choose(Kind::Server);
    assert_ne!(a, b);
    // Back to the first: its key is still there.
    assert_eq!(m.choose(Kind::Google), a);
    assert_eq!(m.current().unwrap().api_key, KEY);
    let c = m.save_as("At work").unwrap();
    assert_eq!((m.active.as_str(), m.profiles.len()), (c.as_str(), 3));
    m.delete(&c);
    assert!(m.current().is_none(), "deleting the one in use chooses nobody");
    assert!(!format!("{m:?}").contains(KEY));
}

#[test]
fn what_a_newer_version_wrote_is_kept() {
    let c: crate::Config = serde_json::from_str(r#"{"model":"m","later":{"a":1}}"#).unwrap();
    assert_eq!(serde_json::to_value(&c).unwrap()["later"]["a"], 1);
}

#[test]
fn yue2_server_from_request_to_sound() {
    let s = Server::start(vec![("GET /health", 200, b"{}".to_vec()), ("POST /yue2/synth", 200, b"{\"id\":\"7\"}".to_vec())]);
    let p = profile(Kind::Server, &s);
    assert!(open(&p).unwrap().test().is_ok());
    let mut y = open(&p).unwrap();
    let r = Request { seed: Some(5), ..song() };
    let Ok(Submitted::Waiting(t)) = y.submit(&r) else { panic!() };
    assert_eq!(t.id, "7");
    let b = body(&s, "POST /yue2/synth");
    assert_eq!((b["preview_max_frames"].as_u64(), b["seed"].as_u64(), b["lm_type"].as_str()), (Some(3750), Some(5), Some("Q4_K_M-imat")));
    s.set("GET /job", 200, "{\"status\":\"running\",\"phase\":\"nar\",\"phase_step\":2,\"phase_total\":8}");
    assert_eq!(y.progress(&t), Ok(Progress::Running(None)));
    s.set("GET /job", 200, "{\"status\":\"done\"}");
    assert_eq!(y.progress(&t), Ok(Progress::Ready));
    s.set("GET /job", 200, wav());
    assert_eq!(y.fetch(&t).unwrap().ext, "wav");
    s.set("POST /job", 200, "{}");
    assert!(y.cancel(&t).is_ok());
    assert!(s.headers().iter().all(|h| h.contains(&format!("Authorization: Bearer {KEY}"))));
    s.set("GET /job", 200, "{\"status\":\"failed\",\"error\":\"out of memory\"}");
    assert_eq!(y.progress(&t), Err(Fail::Other("out of memory".into())));
}

#[test]
fn stopping_tells_the_service() {
    let s = Server::start(vec![("POST /job", 200, b"{}".to_vec()), ("GET /job", 200, b"{\"status\":\"running\"}".to_vec())]);
    let mut y = open(&profile(Kind::Server, &s)).unwrap();
    let stop = AtomicBool::new(true);
    let e = write(&mut *y, &song(), Some(Ticket { id: "3".into(), queue: String::new() }), &stop, &mut |_| ()).unwrap_err();
    assert_eq!(e, Fail::Cancelled);
    assert_eq!(s.requests().iter().map(|r| r.0.as_str()).collect::<Vec<_>>(), ["POST /job"], "a job taken up again is not submitted again");
}

#[test]
fn this_computer_says_what_is_missing_and_runs_a_stub_engine() {
    let d = tempfile::tempdir().unwrap();
    let mut p = MusicProfile { kind: Kind::Local, path: "/nowhere/ace-server".into(), models: d.path().to_string_lossy().into(), ..Default::default() };
    assert_eq!(p.missing(), Some("lite.music.need.engine"));
    let h = yue2::Here::of(&p);
    assert!(h.missing_bytes() > 3_000_000_000 && h.missing_bytes() < 4_000_000_000);
    // An engine that dies at once: an error, not an hour of waiting.
    p.path = "/bin/false".into();
    assert_eq!(p.missing(), Some("lite.music.need.models"));
    let store = d.path().join("yue2");
    std::fs::create_dir_all(store.join("tokenizer")).unwrap();
    for (f, _) in yue2::SHARED {
        std::fs::write(store.join(f), "x").unwrap();
    }
    std::fs::write(store.join("yue2-lm-Q4_K_M-imat.gguf"), "x").unwrap();
    if std::path::Path::new("/bin/false").is_file() {
        assert_eq!(p.missing(), None);
        assert!(matches!(open(&p).unwrap().submit(&song()), Err(Fail::Other(e)) if e.contains("stopped")));
    }
    p.model = "q8_0".into();
    assert_eq!(p.missing(), Some("lite.music.need.models"));
}

#[test]
fn a_download_takes_what_is_missing_and_nothing_else() {
    use crate::downloads::jobs::After;
    let d = tempfile::tempdir().unwrap();
    let p = MusicProfile { kind: Kind::Local, path: "/nowhere/ace-server".into(), models: d.path().to_string_lossy().into(), ..Default::default() };
    if yue2::portable() {
        let j = yue2::job(&p, "q8_0").unwrap();
        assert_eq!((j.id.as_str(), j.items.len()), ("yue2/q8_0", 9));
        assert!(j.items.iter().all(|i| i.want.url.starts_with("https://") && i.want.sha256.len() == 64 && i.copies.is_empty()));
        assert_eq!(j.items.iter().filter(|i| i.after == After::VaeTile).count(), 1);
        assert!(matches!(&j.items[0].after, After::Unpack(p) if p.exe == "ace-server"));
    }
    // An engine and the shared files are there: they are linked, one is fetched.
    let engine = d.path().join("ace-server");
    std::fs::write(&engine, "x").unwrap();
    let p = MusicProfile { path: engine.to_string_lossy().into(), ..p };
    let store = d.path().join("yue2");
    std::fs::create_dir_all(store.join("tokenizer")).unwrap();
    for (f, _) in yue2::SHARED {
        std::fs::write(store.join(f), "x").unwrap();
    }
    let j = yue2::job(&p, "").unwrap();
    assert_eq!(j.items.iter().map(|i| i.copies.len()).collect::<Vec<_>>(), [1, 1, 1, 1, 1, 1, 1, 0]);
    std::fs::write(store.join("yue2-lm-Q4_K_M-imat.gguf"), "x").unwrap();
    assert!(yue2::job(&p, "").is_none());
}

#[test]
fn elevenlabs() {
    let s = Server::start(vec![("GET /v1/user/subscription", 200, b"{\"character_count\":10,\"character_limit\":100}".to_vec()), ("POST /v1/music", 200, b"ID3 mp3".to_vec())]);
    let p = profile(Kind::ElevenLabs, &s);
    assert_eq!(open(&p).unwrap().test().unwrap().credit.as_deref(), Some("90 / 100"));
    let (a, steps) = write_with(&p, &song());
    assert_eq!((a.unwrap().ext, steps.len()), ("mp3", 0));
    let b = body(&s, "POST /v1/music");
    let c = b["composition_plan"]["chunks"].as_array().unwrap();
    assert_eq!(c.len(), 2);
    assert_eq!(c[0]["text"], "[Verse]\nOne line\nAnother");
    assert_eq!(c.iter().map(|c| c["duration_ms"].as_u64().unwrap()).sum::<u64>(), 150_000);
    assert!(b.get("prompt").is_none() && b.get("seed").is_none());
    assert!(s.headers().iter().all(|h| h.contains(&format!("xi-api-key: {KEY}"))));
    // Without words: a prompt and a length.
    let s = Server::start(vec![("POST /v1/music", 200, b"ID3 mp3".to_vec())]);
    write_with(&profile(Kind::ElevenLabs, &s), &Request { instrumental: true, ..song() }).0.unwrap();
    let b = body(&s, "POST /v1/music");
    assert_eq!((b["music_length_ms"].as_u64(), b["force_instrumental"].as_bool()), (Some(150_000), Some(true)));
    assert!(b.get("composition_plan").is_none());
}

#[test]
fn google_lyria() {
    let song64 = "UklGRgAAAABXQVZFZm10IAEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEB";
    let answer = json!({"steps":[{"type":"thought"},{"type":"model_output","content":[{"type":"text","text":"[Verse] la"},{"type":"audio","data":song64}]}]});
    let s = Server::start(vec![("GET /v1beta/models/lyria-4", 200, b"{}".to_vec()), ("POST /v1beta/interactions", 200, answer.to_string().into_bytes())]);
    let p = profile(Kind::Google, &s);
    open(&p).unwrap().test().unwrap();
    let a = write_with(&p, &song()).0.unwrap();
    assert_eq!((a.ext, a.lyrics.as_str()), ("wav", "[Verse] la"));
    let b = body(&s, "POST /v1beta/interactions");
    let t = b["input"].as_str().unwrap();
    assert!(t.contains("150 seconds") && t.contains("Sing \"it\"") && !t.contains("Instrumental"));
    assert!(s.headers().iter().all(|h| h.contains(&format!("x-goog-api-key: {KEY}"))));
    s.set("POST /v1beta/interactions", 200, json!({"steps":[{"type":"model_output","content":[{"type":"text","text":"I cannot do that"}]}]}).to_string());
    assert_eq!(write_with(&p, &song()).0.unwrap_err(), Fail::Refused("I cannot do that".into()));
}

#[test]
fn stability() {
    let s = Server::start(vec![
        ("GET /v1/user/balance", 200, b"{\"credits\":42.0}".to_vec()),
        ("POST /v2beta/audio/stable-audio/text-to-audio", 202, b"{\"id\":\"abc\"}".to_vec()),
        ("GET /v2beta/audio/results/abc", 202, b"{\"status\":\"in-progress\"}".to_vec()),
    ]);
    let p = profile(Kind::Stability, &s);
    let mut a = open(&p).unwrap();
    assert_eq!(a.test().unwrap().credit.as_deref(), Some("42"));
    let Ok(Submitted::Waiting(t)) = a.submit(&Request { seed: Some(9), ..song() }.fitted(&p.caps())) else { panic!() };
    assert_eq!(a.progress(&t), Ok(Progress::Running(None)));
    s.set("GET /v2beta/audio/results/abc", 200, wav());
    assert_eq!(a.progress(&t), Ok(Progress::Ready));
    assert_eq!(a.fetch(&t).unwrap().ext, "wav");
    let sent = s.requests().into_iter().find(|r| r.0.starts_with("POST")).unwrap().1;
    assert!(sent.contains("name=\"duration\"\r\n\r\n150\r\n") && sent.contains("name=\"seed\"\r\n\r\n9\r\n") && !sent.contains("One line"));
}

#[test]
fn mureka() {
    let s = Server::start(vec![
        ("GET /v1/account/billing", 200, b"{\"balance\":1234}".to_vec()),
        ("POST /v1/song/generate", 200, b"{\"id\":\"11\",\"status\":\"preparing\"}".to_vec()),
        ("POST /v1/instrumental/generate", 200, b"{\"id\":\"12\"}".to_vec()),
        ("GET /song.flac", 200, b"fLaC.....".to_vec()),
    ]);
    let url = format!("{}/song.flac", s.url());
    s.set("GET /v1/song/query/11", 200, json!({"status":"succeeded","choices":[{"flac_url":url}]}).to_string());
    s.set("GET /v1/instrumental/query/12", 200, "{\"status\":\"failed\",\"failed_reason\":\"no\"}");
    let p = profile(Kind::Mureka, &s);
    assert_eq!(open(&p).unwrap().test().unwrap().credit.as_deref(), Some("$12.34"));
    let (a, steps) = write_with(&p, &song());
    assert_eq!(a.unwrap().ext, "flac");
    assert_eq!(steps, [Step::Taken(Ticket { id: "11".into(), queue: "song".into() })]);
    // Whoever keeps the files does not get the key.
    let i = s.requests().iter().position(|r| r.0 == "GET /song.flac").unwrap();
    assert!(!s.headers()[i].contains(KEY));
    assert_eq!(write_with(&p, &Request { instrumental: true, ..song() }).0.unwrap_err(), Fail::Refused("no".into()));
}

#[test]
fn minimax() {
    let sound: String = wav().iter().map(|b| format!("{b:02x}")).collect();
    let s = Server::start(vec![("GET /v1/models", 200, b"{}".to_vec()), ("POST /v1/music_generation", 200, json!({"data":{"audio":sound},"base_resp":{"status_code":0}}).to_string().into_bytes())]);
    let p = profile(Kind::MiniMax, &s);
    open(&p).unwrap().test().unwrap();
    assert_eq!(write_with(&p, &song()).0.unwrap().ext, "wav");
    for (code, want) in [(1004, Fail::Key), (1008, Fail::Credit), (1002, Fail::Busy), (1026, Fail::Refused("bad ***".into()))] {
        s.set("POST /v1/music_generation", 200, json!({"base_resp":{"status_code":code,"status_msg":format!("bad {KEY}")}}).to_string());
        assert_eq!(write_with(&p, &song()).0.unwrap_err(), want);
    }
}

#[test]
fn a_service_from_a_file() {
    let s = Server::start(vec![("POST /fal-ai/stable-audio-25/text-to-audio", 200, b"{\"request_id\":\"r 1\"}".to_vec())]);
    let text = include_str!("../../music-services/fal-stable-audio-2.5.json");
    assert!(Descriptor::parse(text).is_ok());
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("fal.json");
    std::fs::write(&f, text.replace("https://queue.fal.run", &s.url())).unwrap();
    let p = MusicProfile { path: f.to_string_lossy().into(), ..profile(Kind::Custom, &s) };
    let c = p.caps();
    assert_eq!((c.lyrics, c.instrumental, c.seconds, c.length, c.seed, c.cancel), (false, true, (1, 190), true, true, true));
    assert!(p.is_paid() && p.missing().is_none());
    s.set("GET /fal-ai/stable-audio-25/requests/r%201/status", 200, "{\"status\":\"COMPLETED\"}");
    s.set("GET /fal-ai/stable-audio-25/requests/r%201", 200, json!({"audio":{"url":format!("{}/a.wav", s.url())}}).to_string());
    s.set("GET /a.wav", 200, wav());
    let (a, _) = write_with(&p, &song());
    assert_eq!(a.unwrap().ext, "wav");
    // The length is a number, a seed nobody gave is left out.
    assert_eq!(body(&s, "POST /fal-ai/stable-audio-25/text-to-audio"), json!({"prompt":"slow blues, guitar","seconds_total":150}));
    assert!(s.headers()[0].contains(&format!("Authorization: Key {KEY}")));
    assert!(!s.headers().last().unwrap().contains(KEY));
}

#[test]
fn a_file_cannot_send_the_key_elsewhere_or_in_clear() {
    let text = include_str!("../../music-services/fal-stable-audio-2.5.json");
    let bad = |from: &str, to: &str| Descriptor::parse(&text.replacen(from, to, 1)).unwrap_err();
    assert!(bad("https://queue.fal.run/fal-ai/stable-audio-25/requests/{id}/status", "https://evil.example/{id}").contains("same site"));
    assert!(Descriptor::parse(&text.replace("https://queue.fal.run", "http://queue.fal.run")).unwrap_err().contains("https"));
    assert!(bad("\"lite_music_service\": 1", "\"lite_music_service\": 2").contains("must be 1"));
    assert!(bad("\"encoding\": \"url\"", "\"encoding\": \"zip\"").contains("encoding"));
    assert!(bad("\"website\"", "\"wensite\"").contains("wensite"), "a wrong name is told, not ignored");
}

#[test]
fn errors_say_why_and_never_the_key() {
    let s = Server::start(vec![]);
    for kind in [Kind::ElevenLabs, Kind::Google, Kind::Stability, Kind::Mureka, Kind::MiniMax] {
        let p = profile(kind, &s);
        for (status, text, want) in [(401, "{}", Fail::Key), (402, "{}", Fail::Credit), (429, "{}", Fail::Busy)] {
            for r in ["GET /v1/user/subscription", "GET /v1beta/models/lyria-4", "GET /v1/user/balance", "GET /v1/account/billing", "GET /v1/models"] {
                s.set(r, status, text);
            }
            assert_eq!(open(&p).unwrap().test().unwrap_err(), want, "{kind:?}");
        }
        for r in ["GET /v1/user/subscription", "GET /v1beta/models/lyria-4", "GET /v1/user/balance", "GET /v1/account/billing", "GET /v1/models"] {
            s.set(r, 422, json!({"detail":[{"msg":format!("no {KEY} here")}]}).to_string());
        }
        assert_eq!(open(&p).unwrap().test().unwrap_err(), Fail::Refused("no *** here (HTTP 422)".into()));
        let none = MusicProfile { api_key: " ".into(), ..p };
        assert!(matches!(open(&none), Err(Fail::Key)));
    }
    assert_eq!(MusicProfile { kind: Kind::ElevenLabs, ..Default::default() }.cost(120), Some(0.3));
}

#[test]
fn a_song_under_way_outlives_a_network_that_went_away() {
    struct Flaky(u32);
    impl Service for Flaky {
        fn test(&mut self) -> Result<Tested, Fail> {
            unreachable!()
        }
        fn submit(&mut self, _: &Request) -> Result<Submitted, Fail> {
            Ok(Submitted::Waiting(Ticket::default()))
        }
        fn progress(&mut self, _: &Ticket) -> Result<Progress, Fail> {
            self.0 += 1;
            match self.0 {
                1 | 2 => Err(Fail::Unreachable("gone".into())),
                3 => Ok(Progress::Running(Some(0.5))),
                _ => Ok(Progress::Ready),
            }
        }
        fn fetch(&mut self, _: &Ticket) -> Result<Audio, Fail> {
            self.0 += 1;
            if self.0 < 6 {
                return Err(Fail::Unreachable("gone".into()));
            }
            Audio::new(wav(), String::new())
        }
        fn cancel(&mut self, _: &Ticket) -> Result<(), Fail> {
            Ok(())
        }
        fn pace(&self) -> Duration {
            Duration::from_millis(1)
        }
    }
    let mut steps = Vec::new();
    assert!(write(&mut Flaky(0), &song(), None, &AtomicBool::new(false), &mut |s| steps.push(s)).is_ok());
    assert_eq!(steps.last(), Some(&Step::At(Progress::Running(Some(0.5)))));
}

#[test]
fn small_parts() {
    assert_eq!(base64("aGVsbG8=").unwrap(), b"hello");
    assert_eq!(base64("aGVs\nbG8").unwrap(), b"hello");
    assert!(base64("a*").is_none());
    assert_eq!(hex("00ff1A").unwrap(), [0, 255, 26]);
    assert!(hex("0").is_none() && hex("zz").is_none());
    assert!(Audio::new(b"<html>".to_vec(), String::new()).is_err());
    let r = Request { seconds: 5, seed: Some(1), ..song() }.fitted(&MusicProfile { kind: Kind::Google, ..Default::default() }.caps());
    assert_eq!((r.seconds, r.seed), (45, None));
}
