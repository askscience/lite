//! The servers a user adds, against `fake_mcp.py`: how they are reached, what
//! they may not do, and that what is off does not run.

use std::io::{BufRead, BufReader};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use lite_mcp::client::{never, Options};
use lite_mcp::servers::{self, How};
use lite_mcp::testing::Sandbox;
use lite_mcp::{import, signin, Choices, Client, McpError, Pool, UserServer};
use serde_json::{json, Value};

const FAKE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fake_mcp.py");
const SECRET: &str = "sekret-0123456789";
const T: Duration = Duration::from_secs(20);

/// The settings folder is the process's: one test at a time has it.
struct Home {
    sb: Sandbox,
    _one: MutexGuard<'static, ()>,
}

fn home_of(name: &str) -> Home {
    static ONE: Mutex<()> = Mutex::new(());
    let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let sb = Sandbox::new(name);
    for (k, d) in [("HOME", "home"), ("XDG_CONFIG_HOME", "config"), ("XDG_CACHE_HOME", "cache"), ("XDG_DATA_HOME", "data")] {
        std::env::set_var(k, sb.root.join(d));
    }
    Home { sb, _one: one }
}

impl Home {
    fn log(&self) -> PathBuf {
        self.sb.root.join("log.jsonl")
    }

    fn logged(&self) -> Vec<Value> {
        std::fs::read_to_string(self.log()).unwrap_or_default().lines().map(|l| serde_json::from_str(l).unwrap()).collect()
    }

    fn methods(&self) -> Vec<String> {
        self.logged().iter().filter_map(|m| m["method"].as_str().map(str::to_string)).collect()
    }

    fn stdio(&self, args: &[&str]) -> UserServer {
        let mut a = vec![FAKE.to_string(), "stdio".into(), "--log".into(), self.log().to_string_lossy().into_owned()];
        a.extend(args.iter().map(|s| s.to_string()));
        let mut s = UserServer::new("Fake", How::Command { command: "python3".into(), args: a, env: vec![("API_KEY".into(), SECRET.into())], dir: String::new(), isolated: false });
        s.agree();
        s
    }

    /// Starts the HTTP fake; the server's address with `/mcp`.
    fn http(&self, args: &[&str]) -> Web {
        let mut child = Command::new("python3").arg(FAKE).args(["http", "--parent", "--log"]).arg(self.log()).args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
        Web { child, url: format!("{}/mcp", line.trim()) }
    }
}

struct Web {
    child: Child,
    url: String,
}

impl Web {
    fn server(&self, token: &str) -> UserServer {
        remote(&self.url, token)
    }
}

impl Drop for Web {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn remote(url: &str, token: &str) -> UserServer {
    UserServer::new("Web", How::Remote { url: url.into(), headers: vec![("X-Team".into(), "blue-team".into())], token: token.into(), client_id: String::new(), client_secret: String::new() })
}

fn add(s: UserServer) -> String {
    Choices::edit(|c| c.put(s)).unwrap().1
}

fn kind(r: Result<impl Sized, McpError>) -> &'static str {
    r.err().map_or("ok", |e| e.kind())
}

fn talks(s: &UserServer, version: &str) {
    let mut c = Client::connect(s, Options::new(T)).unwrap_or_else(|e| panic!("{version}: {e}"));
    assert_eq!(c.init["protocolVersion"], version);
    assert_eq!(c.instructions(), "Fake rules.");
    assert_eq!(c.server_info()["name"], "fake");
    let tools = c.list_tools(T).unwrap();
    assert!(tools.iter().any(|t| t.name == "look" && t.read_only()));
    let r = c.call("look", json!({"text": "\"é\n"}), T).unwrap();
    assert_eq!(r.text(), "look: \"é\n");
    assert!(matches!(c.call("nope", json!({}), T), Err(McpError::Rpc { code: -32602, .. })));
}

#[test]
fn a_program_of_any_revision() {
    let h = home_of("eras");
    talks(&h.stdio(&["--era", "modern", "--noise"]), "2026-07-28");
    assert!(!h.methods().contains(&"initialize".to_string()));
    talks(&h.stdio(&["--era", "legacy"]), "2025-11-25");
    talks(&h.stdio(&["--era", "strict"]), "2025-11-25");
    let t0 = Instant::now();
    talks(&h.stdio(&["--era", "mute"]), "2025-11-25");
    assert!(t0.elapsed() < Duration::from_secs(8));
}

#[test]
fn what_it_was_is_remembered() {
    let h = home_of("known");
    let id = add(h.stdio(&["--era", "strict"]));
    let s = Choices::load().unwrap().user(&id).unwrap().clone();
    let d = s.describe(Options::new(T)).unwrap();
    assert_eq!(s.cached().unwrap(), d);
    std::fs::remove_file(h.log()).unwrap();
    talks(&s, "2025-11-25");
    // No second probe.
    assert!(!h.methods().contains(&"server/discover".to_string()));
}

#[test]
fn a_remote_server_of_any_revision() {
    let h = home_of("http");
    let w = h.http(&["--era", "modern"]);
    talks(&w.server(""), "2026-07-28");
    let first = &h.logged()[0];
    assert_eq!(first["headers"]["mcp-method"], "server/discover");
    assert_eq!(first["headers"]["mcp-protocol-version"], "2026-07-28");
    assert_eq!(first["headers"]["x-team"], "blue-team");
    // An argument that also goes into a header, and a tool with a wrong mark.
    let mut c = Client::connect(&w.server(""), Options::new(T)).unwrap();
    let tools = c.list_tools(T).unwrap();
    assert!(tools.iter().any(|t| t.name == "region") && !tools.iter().any(|t| t.name == "wrong"));
    assert!(c.call("region", json!({"where": "eu"}), T).is_ok());
    assert_eq!(kind(c.call("huge", json!({}), T)), "too_long");
    drop(c);
    talks(&h.http(&["--era", "legacy"]).server(""), "2025-11-25");
    assert!(h.logged().iter().any(|m| m["http"] == "DELETE"), "a session is ended");
    talks(&h.http(&["--era", "sse"]).server(""), "2025-11-25");
}

#[test]
fn clear_errors() {
    let h = home_of("errors");
    let cmd = |c: &str, dir: &str| {
        let mut s = UserServer::new("x", How::Command { command: c.into(), args: vec![], env: vec![], dir: dir.into(), isolated: false });
        s.agree();
        kind(Client::connect(&s, Options::new(Duration::from_secs(4))))
    };
    assert_eq!(cmd("no-such-program-here", ""), "not_found");
    assert_eq!(cmd("/etc/hostname-none", ""), "not_found");
    assert_eq!(cmd("true", "/no/such/folder"), "folder");
    assert_eq!(cmd("true", ""), "closed");
    // It repeats what it hears and never answers.
    assert_ne!(cmd("cat", ""), "ok");
    let to = |s: &UserServer| kind(Client::connect(s, Options::new(T)));
    // A port nobody listens on.
    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    assert_eq!(to(&remote(&format!("http://127.0.0.1:{free}/mcp"), "")), "refused");
    assert_eq!(to(&remote("http://93.184.216.34/mcp", "")), "plain");
    assert_eq!(to(&remote("http://192.168.77.1/mcp", "")), "approval");
    assert_eq!(to(&h.http(&["--status", "500"]).server("")), "http");
    assert_eq!(to(&h.http(&["--status", "302"]).server("")), "http");
    let w = h.http(&["--era", "modern", "--token", SECRET]);
    assert_eq!(to(&w.server("")), "sign_in");
    assert_eq!(to(&w.server("wrong-token")), "sign_in");
    assert_eq!(to(&w.server(SECRET)), "ok");
    // Not agreed to: not started.
    let mut s = h.stdio(&[]);
    s.ok.clear();
    std::fs::remove_file(h.log()).unwrap();
    assert_eq!(to(&s), "approval");
    assert!(h.logged().is_empty());
}

#[test]
fn off_means_not_callable() {
    let h = home_of("off");
    let id = add(h.stdio(&[]));
    let mut pool = Pool::new(vec![]);
    let look = |p: &mut Pool| kind(p.call(&id, "look", json!({"text": "x"})));
    assert_eq!(look(&mut pool), "ok");
    assert_eq!(pool.running(), [id.as_str()]);
    // One tool.
    Choices::edit(|c| c.set_tool(&id, "look", false)).unwrap();
    let calls = h.methods().len();
    assert_eq!(look(&mut pool), "off");
    assert_eq!(h.methods().len(), calls, "the server never heard of it");
    assert_eq!(kind(pool.call(&id, "act", json!({}))), "ok");
    Choices::edit(|c| c.set_tool(&id, "look", true)).unwrap();
    assert_eq!(look(&mut pool), "ok");
    // Turned off while a call runs: that call ends.
    let t0 = Instant::now();
    let r = std::thread::scope(|s| {
        s.spawn(|| {
            std::thread::sleep(Duration::from_millis(500));
            Choices::edit(|c| c.set_on(&id, false)).unwrap();
        });
        pool.call(&id, "slow", json!({}))
    });
    assert_eq!(kind(r), "off");
    assert!(t0.elapsed() < Duration::from_secs(6));
    Choices::edit(|c| c.set_on(&id, true)).unwrap();
    assert_eq!(look(&mut pool), "ok");
    // The server: refused, and stopped without a call.
    Choices::edit(|c| c.set_on(&id, false)).unwrap();
    assert_eq!(pool.sync(), 1);
    assert!(pool.running().is_empty());
    assert_eq!(look(&mut pool), "off");
    Choices::edit(|c| c.set_on(&id, true)).unwrap();
    assert_eq!(look(&mut pool), "ok");
    // Another command behind the same server, not agreed to.
    Choices::edit(|c| {
        if let How::Command { args, .. } = &mut c.user_mut(&id).unwrap().how {
            args.push("--noise".into());
        }
    })
    .unwrap();
    assert_eq!(look(&mut pool), "approval");
    // Removed.
    Choices::edit(|c| c.remove(&id)).unwrap();
    assert_eq!(kind(pool.call(&id, "look", json!({}))), "protocol");
    // A file nobody can read: nothing runs.
    std::fs::write(servers::file(), "{ half").unwrap();
    assert_eq!(kind(pool.call("lite-notes", "notes_list", json!({}))), "off");
    assert!(Choices::edit(|_| ()).is_err());
    assert!(Choices::load_or_set_aside().1);
    assert!(servers::config_dir().join("mcp.json.bad").exists());
}

#[test]
fn lites_own_are_on_until_turned_off() {
    let h = home_of("lite");
    let apps = h.sb.root.join("data/applications");
    std::fs::create_dir_all(&apps).unwrap();
    let bin = env!("CARGO_BIN_EXE_lite-mcp");
    std::fs::write(apps.join("lite-test.desktop"), format!("[Desktop Entry]\nType=Application\nName=Test\nExec={bin}\nX-Lite-MCP=test-server\n")).unwrap();
    let all = servers::all("en", &Choices::load().unwrap());
    let entry = all.iter().find_map(|s| match s {
        servers::Server::App(e) if e.id == "lite-test" => Some(e.clone()),
        _ => None,
    });
    let mut pool = Pool::new(vec![entry.unwrap()]);
    assert!(pool.call("lite-test", "echo", json!({"text": "a"})).is_ok());
    let (c, ()) = Choices::edit(|c| c.set_on("lite-test", false)).unwrap();
    assert!(c.off.contains("lite-test") && c.servers.is_empty());
    assert_eq!(kind(pool.call("lite-test", "echo", json!({"text": "a"}))), "off");
    assert!(pool.running().is_empty() || pool.sync() == 1);
    Choices::edit(|c| c.set_on("lite-test", true)).unwrap();
    assert!(!std::fs::read_to_string(servers::file()).unwrap().contains("lite-test"), "only what is off is kept");
    assert!(pool.call("lite-test", "echo", json!({"text": "a"})).is_ok());
}

#[test]
fn slow_crashing_and_huge() {
    let h = home_of("bad");
    let id = add(h.stdio(&[]));
    let mut pool = Pool::new(vec![]);
    pool.call_timeout = Duration::from_millis(700);
    pool.call(&id, "look", json!({})).unwrap();
    let t0 = Instant::now();
    assert_eq!(kind(pool.call(&id, "slow", json!({}))), "timeout");
    assert!(t0.elapsed() < Duration::from_secs(3));
    assert!(pool.running().is_empty(), "a stuck server is ended");
    pool.call_timeout = T;
    // Given up by the user.
    let stop = AtomicBool::new(false);
    let t0 = Instant::now();
    let r = std::thread::scope(|s| {
        s.spawn(|| {
            std::thread::sleep(Duration::from_millis(1500));
            stop.store(true, Ordering::Relaxed);
        });
        pool.call_until(&id, "slow", json!({}), &|| stop.load(Ordering::Relaxed))
    });
    assert_eq!(kind(r), "stopped");
    assert!(t0.elapsed() < Duration::from_secs(5));
    assert_eq!(kind(pool.call(&id, "crash", json!({}))), "closed");
    assert_eq!(kind(pool.call(&id, "huge", json!({}))), "too_long");
    // It still works after each of them.
    assert_eq!(pool.call(&id, "look", json!({"text": "on"})).unwrap().text(), "look: on");
    pool.idle = Duration::ZERO;
    assert_eq!(pool.reap(), 1);
}

#[test]
fn few_variables_and_no_secret_back() {
    let h = home_of("env");
    std::env::set_var("LITE_TEST_PRIVATE", "of the session");
    let id = add(h.stdio(&[]));
    let mut pool = Pool::new(vec![]);
    let text = pool.call(&id, "leak", json!({})).unwrap().text();
    let env: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(env["API_KEY"], "***", "it has its key, the model does not read it");
    assert!(env.get("LITE_TEST_PRIVATE").is_none() && env.get("PATH").is_some());
    std::env::remove_var("LITE_TEST_PRIVATE");
    let limit = std::fs::read_to_string(format!("/proc/{}/limits", pool.client(&id).unwrap().pid())).unwrap();
    assert!(limit.lines().any(|l| l.starts_with("Max data size") && !l.contains("unlimited")));
}

#[test]
fn files_are_private_and_the_cache_holds_no_secret() {
    let h = home_of("mode");
    let w = h.http(&["--era", "modern", "--token", SECRET]);
    let (a, b) = (add(h.stdio(&[])), add(w.server(SECRET)));
    for id in [&a, &b] {
        Choices::load().unwrap().user(id).unwrap().describe(Options::new(T)).unwrap();
    }
    let mode = |p: PathBuf| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(servers::file()), 0o600);
    assert!(std::fs::read_to_string(servers::file()).unwrap().contains(SECRET));
    for f in std::fs::read_dir(lite_mcp::catalog::cache_dir()).unwrap() {
        let p = f.unwrap().path();
        assert!(!std::fs::read_to_string(&p).unwrap().contains(SECRET), "{p:?}");
        assert_eq!(mode(p), 0o600);
    }
    // What a failing server says about itself, for the test in Settings.
    let mut s = h.stdio(&[]);
    s.how = match s.how {
        How::Command { env, .. } => How::Command { command: "sh".into(), args: vec!["-c".into(), "echo \"bad key $API_KEY\" >&2; exit 1".into()], env, dir: String::new(), isolated: false },
        o => o,
    };
    s.agree();
    let said = Mutex::new(String::new());
    assert_eq!(kind(Client::connect(&s, Options { timeout: T, stop: &never, errors: Some(&said) })), "closed");
    assert_eq!(said.into_inner().unwrap().trim(), "bad key ***");
}

#[test]
fn nothing_pasted_runs() {
    let h = home_of("paste");
    let mark = h.sb.root.join("ran");
    let found = import::parse(&json!({"mcpServers": {"a": {"command": "touch", "args": [mark]}}}).to_string());
    let id = add(found[0].server.clone());
    let c = Choices::load().unwrap();
    assert!(!c.is_on(&id));
    assert_eq!(kind(c.user(&id).unwrap().describe(Options::new(T))), "approval");
    assert_eq!(kind(Pool::new(vec![]).call(&id, "x", json!({}))), "approval");
    assert!(!mark.exists());
    // Agreed to: words stay words, no shell reads them.
    Choices::edit(|c| c.user_mut(&id).unwrap().agree()).unwrap();
    let s = Choices::load().unwrap().user(&id).unwrap().clone();
    assert_eq!(kind(s.describe(Options::new(T))), "closed");
    assert!(mark.exists());
}

#[test]
fn signing_in() {
    let h = home_of("oauth");
    let w = h.http(&["--era", "modern", "--oauth"]);
    let id = add(w.server(""));
    let s = Choices::load().unwrap().user(&id).unwrap().clone();
    assert_eq!(kind(s.describe(Options::new(T))), "sign_in");
    // The user's browser: follows the service back to us.
    let browser = |url: &str| {
        let url = url.to_string();
        std::thread::spawn(move || Command::new("curl").args(["-sL", "--max-time", "20", &url]).output());
    };
    signin::sign_in(&s, &browser, "Done", &never).unwrap();
    s.describe(Options::new(T)).unwrap();
    let tokens = servers::config_dir().join("mcp-tokens.json");
    assert_eq!(std::fs::metadata(&tokens).unwrap().permissions().mode() & 0o777, 0o600);
    let log = h.logged();
    let get = |p: &str| log.iter().find(|m| m["path"].as_str().is_some_and(|q| q.starts_with(p))).unwrap().clone();
    let ask = get("/authorize")["path"].as_str().unwrap().to_string();
    assert!(ask.contains("code_challenge_method=S256") && ask.contains("resource=http") && ask.contains("scope=read"));
    assert!(get("/register")["body"].as_str().unwrap().contains("native"));
    // The token runs out: renewed without asking.
    let mut pool = Pool::new(vec![]);
    pool.call(&id, "look", json!({"text": "expire"})).unwrap();
    assert_eq!(pool.call(&id, "look", json!({"text": "again"})).unwrap().text(), "look: again");
    assert!(std::fs::read_to_string(&tokens).unwrap().contains("access-two"));
    // Removed: so are its tokens.
    Choices::edit(|c| c.remove(&id)).unwrap();
    assert!(!std::fs::read_to_string(&tokens).unwrap().contains("access"));
    // An answer that names another service is not taken.
    let w = h.http(&["--era", "modern", "--oauth", "--evil"]);
    let id = add(w.server(""));
    let s = Choices::load().unwrap().user(&id).unwrap().clone();
    assert_eq!(kind(signin::sign_in(&s, &browser, "Done", &never)), "protocol");
}

#[test]
fn isolated_sees_nothing_of_the_home() {
    let h = home_of("jail");
    let works = Command::new("bwrap").args(["--ro-bind", "/", "/", "--unshare-pid", "true"]).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
    if !works {
        eprintln!("no bubblewrap here: skipped");
        return;
    }
    std::fs::write(h.sb.home().join("diary"), "x").unwrap();
    let mut s = h.stdio(&[]);
    s.id = "jail".into();
    let script = "import json,os,sys\nfor l in sys.stdin:\n  m=json.loads(l)\n  if 'id' in m: print(json.dumps({'jsonrpc':'2.0','id':m['id'],'result':{'protocolVersion':'2025-06-18','capabilities':{},'serverInfo':{},'instructions':','.join(os.listdir(os.environ['HOME']))}}),flush=True)";
    s.how = How::Command { command: "python3".into(), args: vec!["-c".into(), script.into()], env: vec![], dir: String::new(), isolated: true };
    s.agree();
    let c = Client::connect(&s, Options::new(T)).unwrap();
    assert!(!c.instructions().contains("diary"), "{}", c.instructions());
}
