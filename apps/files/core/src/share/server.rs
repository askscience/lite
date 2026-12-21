//! Headless bootstrap and public exposure of the Gokapi server.
//!
//! Gokapi normally starts a web setup wizard when `config.json` is missing
//! (`setup.RunIfFirstStart`). Lite skips it entirely; checked (by LiteAura)
//! against the v2.2.4 sources:
//!
//! 1. write `config.json` ourselves ([`config_json`], `ConfigVersion` 22,
//!    internal auth, SQLite, loopback port, encryption level 0);
//! 2. run `gokapi --deployment-password <random>`: on an empty database
//!    `EditSuperAdmin` creates the super-admin, the schema is created on
//!    connect, and the process exits 0;
//! 3. insert an API key into `ApiKeys` ([`insert_api_key`]). Gokapi stores the
//!    key in clear as the row id (`isValidApiKey` → `database.GetApiKey`).
//!
//! The server then runs as a child of the share daemon (`lite-files
//! --share-daemon`), bound to `127.0.0.1`. Links are made public either
//! through `tailscale funnel` on :8443 or behind a reverse proxy the user
//! already has ("custom" URL). Both point at the share gate
//! ([`super::gate`]), never at Gokapi itself, so only the download pages are
//! public. Everything Tailscale lives in the app (`lite-files` `src/tailscale.rs`, on lite-tailscale).

use std::io::Read;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use lite_compat::db::{Db, Value};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value as Json};

use super::install::server_bin;
use super::{cli_config_path, config_dir, data_dir, gokapi_config_path, gokapi_db_path, lite_state_path, random_alnum, state_dir, write_private};

/// Gokapi's `configupgrade.CurrentConfigVersion` for v2.2.4.
const CONFIG_VERSION: i64 = 22;
/// `ApiPermView | ApiPermUpload | ApiPermDelete | ApiPermEdit`
/// (`models.ApiPermDefault`; bits 1, 2, 4 and 16).
const API_PERMISSIONS: i64 = 1 | 2 | 4 | 16;
/// Lengths Gokapi itself uses (`api.LengthApiKey`, `api.LengthPublicId`).
const API_KEY_LEN: usize = 30;
const PUBLIC_ID_LEN: usize = 35;
/// Name Gokapi shows in page titles and link previews (`og:title`).
pub const PUBLIC_NAME: &str = "Lite";

/// Lite's record of the managed instance (`lite.json`).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Instance {
    /// Loopback port Gokapi listens on.
    pub port: u16,
    pub api_key: String,
    /// Base URL recipients open, with a trailing slash.
    pub public_url: String,
    /// `"funnel"` or `"custom"`.
    pub mode: String,
    /// The share daemon runs (at session start too). Cleared by "disable".
    pub enabled: bool,
    /// Loopback port of the public gate in front of Gokapi; what Funnel or the
    /// user's reverse proxy forwards to.
    pub gate_port: u16,
    /// End-to-end encryption has been turned on (`e2e::enable`).
    #[serde(default)]
    pub e2e: bool,
}

impl Instance {
    pub fn local_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
}

pub fn load_instance() -> Option<Instance> {
    let raw = std::fs::read(lite_state_path()).ok()?;
    serde_json::from_slice(&raw).ok()
}

pub fn save_instance(inst: &Instance) -> Result<(), String> {
    let raw = serde_json::to_vec_pretty(inst).map_err(|e| e.to_string())?;
    write_private(&lite_state_path(), &raw).map_err(|e| format!("save state: {e}"))
}

/// Normalise a public base URL: http(s) only, trailing slash.
pub fn normalize_url(url: &str) -> Result<String, String> {
    let url = url.trim();
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("the public URL must start with https:// or http://".into());
    }
    if url.contains(char::is_whitespace) {
        return Err("the public URL may not contain spaces".into());
    }
    if url.trim_start_matches("https://").trim_start_matches("http://").trim_matches('/').is_empty() {
        return Err("the public URL has no host".into());
    }
    Ok(if url.ends_with('/') { url.to_string() } else { format!("{url}/") })
}

/// Gokapi's `config.json` for a fresh headless instance.
pub fn config_json(port: u16, server_url: &str, salt_admin: &str, salt_files: &str) -> Json {
    let data = data_dir();
    json!({
        "Authentication": {
            "Method": 0,
            "SaltAdmin": salt_admin,
            "SaltFiles": salt_files,
            "Username": "lite",
            "HeaderKey": "",
            "OauthProvider": "",
            "OAuthClientId": "",
            "OAuthClientSecret": "",
            "OauthGroupScope": "",
            "OAuthRecheckInterval": 12,
            "OAuthGroups": [],
            "OnlyRegisteredUsers": false
        },
        "Port": format!("127.0.0.1:{port}"),
        "ServerUrl": server_url,
        "RedirectUrl": "",
        "PublicName": PUBLIC_NAME,
        "DataDir": data.to_string_lossy(),
        "DatabaseUrl": format!("sqlite://{}", gokapi_db_path().to_string_lossy()),
        "ConfigVersion": CONFIG_VERSION,
        "MaxFileSizeMB": 102400,
        "MaxMemory": 50,
        "ChunkSize": 45,
        "MaxParallelUploads": 4,
        "Encryption": { "Level": 0, "Cipher": null, "Salt": "", "Checksum": "", "ChecksumSalt": "" },
        "UseSsl": false,
        "PicturesAlwaysLocal": false,
        "SaveIp": false,
        "IncludeFilename": false
    })
}

/// `gokapi-cli`'s login file, written directly instead of the interactive
/// `gokapi-cli login`. The CLI talks to the loopback port, never the tunnel.
pub fn cli_config_json(port: u16, api_key: &str) -> Json {
    json!({ "Url": format!("http://127.0.0.1:{port}"), "Apikey": api_key, "E2Ekey": null })
}

/// A free loopback port, picked by the kernel.
pub fn free_port() -> Result<u16, String> {
    let l = TcpListener::bind("127.0.0.1:0").map_err(|e| format!("pick port: {e}"))?;
    l.local_addr().map(|a| a.port()).map_err(|e| e.to_string())
}

/// True when something accepts connections on `127.0.0.1:port`.
pub fn is_listening(port: u16) -> bool {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    TcpStream::connect_timeout(&addr, Duration::from_millis(300)).is_ok()
}

/// Environment every `gokapi` invocation runs with.
pub fn gokapi_command(bin: &Path) -> Command {
    let mut cmd = Command::new(bin);
    cmd.current_dir(state_dir())
        .env("GOKAPI_CONFIG_DIR", config_dir())
        .env("GOKAPI_CONFIG_FILE", "config.json")
        .env("GOKAPI_DATA_DIR", data_dir())
        .stdin(Stdio::null());
    cmd
}

/// Runs `cmd` to its end within `timeout` (killed after it); returns
/// (success, stdout, stderr).
pub fn run_with_timeout(mut cmd: Command, timeout: Duration) -> Result<(bool, String, String), String> {
    let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| e.to_string())?;
    let mut out = child.stdout.take();
    let mut err = child.stderr.take();
    let t_out = std::thread::spawn(move || {
        let mut s = Vec::new();
        if let Some(o) = out.as_mut() {
            let _ = o.take(1 << 20).read_to_end(&mut s);
        }
        s
    });
    let t_err = std::thread::spawn(move || {
        let mut s = Vec::new();
        if let Some(e) = err.as_mut() {
            let _ = e.take(1 << 20).read_to_end(&mut s);
        }
        s
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(30)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            Err(e) => return Err(e.to_string()),
        }
    };
    let stdout = String::from_utf8_lossy(&t_out.join().unwrap_or_default()).into_owned();
    let stderr = String::from_utf8_lossy(&t_err.join().unwrap_or_default()).into_owned();
    match status {
        Some(st) => Ok((st.success(), stdout, stderr)),
        None => Err("timed out".into()),
    }
}

/// Create the instance once; a no-op when `lite.json` and `config.json`
/// already exist. `public_url` must already be normalised. Gokapi must not be
/// running.
pub fn bootstrap(public_url: &str, mode: &str) -> Result<Instance, String> {
    if let Some(inst) = load_instance() {
        if gokapi_config_path().is_file() {
            return Ok(inst);
        }
    }
    let bin = server_bin().ok_or("Gokapi is not installed")?;
    for dir in [state_dir(), config_dir(), data_dir()] {
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    // A half-finished earlier attempt would make `--deployment-password` see
    // an existing user without a super-admin and abort: start clean.
    let _ = std::fs::remove_file(gokapi_db_path());

    let port = free_port()?;
    let config = config_json(port, public_url, &random_alnum(30), &random_alnum(30));
    write_private(&gokapi_config_path(), &serde_json::to_vec_pretty(&config).unwrap_or_default()).map_err(|e| format!("write config.json: {e}"))?;

    // The admin password is never needed by Lite (it uses the API key); it is
    // kept only so an operator can recover the instance by hand.
    let password = random_alnum(32);
    write_private(&state_dir().join("admin.pass"), password.as_bytes()).map_err(|e| format!("write admin.pass: {e}"))?;
    let mut cmd = gokapi_command(&bin);
    cmd.arg("--deployment-password").arg(&password);
    let (ok, stdout, stderr) = run_with_timeout(cmd, Duration::from_secs(90)).map_err(|e| format!("gokapi --deployment-password: {e}"))?;
    if !ok {
        let text = stdout + &stderr;
        let tail: String = text.lines().rev().take(5).collect::<Vec<_>>().join(" | ");
        return Err(format!("gokapi bootstrap failed: {tail}"));
    }

    let api_key = insert_api_key(&gokapi_db_path())?;
    write_private(&cli_config_path(), &serde_json::to_vec(&cli_config_json(port, &api_key)).unwrap_or_default()).map_err(|e| format!("write gokapi-cli.json: {e}"))?;

    let inst = Instance { port, api_key, public_url: public_url.to_string(), mode: mode.to_string(), enabled: false, gate_port: free_port()?, e2e: false };
    save_instance(&inst)?;
    Ok(inst)
}

/// Insert a full-permission API key for the super-admin into Gokapi's
/// database and return it. The server must not be running.
pub fn insert_api_key(db_path: &Path) -> Result<String, String> {
    let db = Db::open(&format!("sqlite://{}", db_path.to_string_lossy())).map_err(|e| format!("open gokapi db: {e}"))?;
    let rows = db.query("SELECT Id FROM Users WHERE Userlevel = 0 LIMIT 1", &[]).map_err(|e| format!("read gokapi users: {e}"))?;
    let admin_id = match rows.first().and_then(|r| r.first()) {
        Some(Value::Int(id)) => *id,
        _ => return Err("Gokapi super-admin was not created".into()),
    };
    let key = random_alnum(API_KEY_LEN);
    db.execute(
        "INSERT INTO ApiKeys (Id, FriendlyName, LastUsed, Permissions, Expiry, IsSystemKey, \
         UserId, PublicId, UploadRequestId) VALUES (?, 'Lite', 0, ?, 0, 0, ?, ?, '')",
        &[Value::text(key.clone()), Value::Int(API_PERMISSIONS), Value::Int(admin_id), Value::text(random_alnum(PUBLIC_ID_LEN))],
    )
    .map_err(|e| format!("insert gokapi api key: {e}"))?;
    Ok(key)
}

/// Point generated links at a new public base URL (Gokapi builds
/// `UrlDownload` from `ServerUrl`). Takes effect on the next server start.
pub fn set_server_url(url: &str) -> Result<(), String> {
    super::edit_json(&gokapi_config_path(), |cfg| cfg["ServerUrl"] = Json::String(url.to_string()))
}

/// Set Gokapi's `PublicName` when it differs (read at start).
pub fn set_public_name(name: &str) -> Result<(), String> {
    let raw = std::fs::read(gokapi_config_path()).map_err(|e| e.to_string())?;
    let cfg: Json = serde_json::from_slice(&raw).map_err(|e| e.to_string())?;
    if cfg["PublicName"] == name {
        return Ok(());
    }
    super::edit_json(&gokapi_config_path(), |cfg| cfg["PublicName"] = Json::String(name.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_url_adds_slash_and_rejects_other_schemes() {
        assert_eq!(normalize_url("https://x.example").unwrap(), "https://x.example/");
        assert_eq!(normalize_url(" https://x.example/s/ ").unwrap(), "https://x.example/s/");
        assert_eq!(normalize_url("http://127.0.0.1:4242").unwrap(), "http://127.0.0.1:4242/");
        assert!(normalize_url("ftp://x").is_err());
        assert!(normalize_url("https://a b").is_err());
        assert!(normalize_url("https://").is_err());
    }

    #[test]
    fn config_json_matches_gokapi_v22_shape() {
        let c = config_json(4242, "https://h.ts.net:8443/", "sa", "sf");
        assert_eq!(c["ConfigVersion"], 22);
        assert_eq!(c["Port"], "127.0.0.1:4242");
        assert_eq!(c["ServerUrl"], "https://h.ts.net:8443/");
        assert_eq!(c["PublicName"], "Lite");
        assert_eq!(c["Authentication"]["Method"], 0);
        assert_eq!(c["Authentication"]["SaltFiles"], "sf");
        assert_eq!(c["Encryption"]["Level"], 0);
        assert!(c["DatabaseUrl"].as_str().unwrap().starts_with("sqlite://"));
    }

    #[test]
    fn cli_config_uses_loopback() {
        let c = cli_config_json(4242, "k");
        assert_eq!(c["Url"], "http://127.0.0.1:4242");
        assert_eq!(c["Apikey"], "k");
        assert!(c["E2Ekey"].is_null());
    }

    #[test]
    fn runs_with_a_timeout() {
        let mut c = Command::new("sh");
        c.args(["-c", "echo out; echo err >&2"]);
        let (ok, out, err) = run_with_timeout(c, Duration::from_secs(5)).unwrap();
        assert!(ok);
        assert_eq!((out.trim(), err.trim()), ("out", "err"));
        let mut c = Command::new("sleep");
        c.arg("5");
        let t = Instant::now();
        assert!(run_with_timeout(c, Duration::from_millis(200)).is_err());
        assert!(t.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn inserts_api_key_for_super_admin() {
        let dir = std::env::temp_dir().join(format!("lite-gokapi-db-{}", random_alnum(8)));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("g.sqlite");
        let db = Db::open(&format!("sqlite://{}", path.display())).unwrap();
        // Subset of Gokapi v2.2.4's schema that insert_api_key touches.
        db.execute(
            "CREATE TABLE Users (Id INTEGER PRIMARY KEY AUTOINCREMENT, Name TEXT NOT NULL UNIQUE, \
             Password TEXT, Permissions INTEGER NOT NULL, Userlevel INTEGER NOT NULL, \
             LastOnline INTEGER NOT NULL DEFAULT 0, ResetPassword INTEGER NOT NULL DEFAULT 0)",
            &[],
        )
        .unwrap();
        db.execute(
            "CREATE TABLE ApiKeys (Id TEXT NOT NULL UNIQUE, FriendlyName TEXT NOT NULL, \
             LastUsed INTEGER NOT NULL, Permissions INTEGER NOT NULL DEFAULT 0, Expiry INTEGER, \
             IsSystemKey INTEGER, UserId INTEGER NOT NULL, PublicId TEXT NOT NULL UNIQUE, \
             UploadRequestId TEXT NOT NULL, PRIMARY KEY(Id)) WITHOUT ROWID",
            &[],
        )
        .unwrap();
        db.execute("INSERT INTO Users (Name, Password, Permissions, Userlevel) VALUES ('lite', 'x', 255, 0)", &[]).unwrap();
        drop(db);

        let key = insert_api_key(&path).unwrap();
        assert_eq!(key.len(), API_KEY_LEN);
        let db = Db::open(&format!("sqlite://{}", path.display())).unwrap();
        let rows = db.query("SELECT Id, Permissions, UserId, length(PublicId) FROM ApiKeys", &[]).unwrap();
        assert_eq!(rows, vec![vec![Value::Text(key), Value::Int(API_PERMISSIONS), Value::Int(1), Value::Int(PUBLIC_ID_LEN as i64)]]);
        let _ = std::fs::remove_dir_all(dir);
    }
}
