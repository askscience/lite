//! Public share links in the window: the work behind the three share dialogs
//! (`share_ui`), on worker threads.
//!
//! LiteAura's routes (`/api/files/share*`) became [`Op`]s. Each runs on its
//! own short-lived thread (an upload can take minutes and must not hold up a
//! revoke) and answers with [`Msg`]s through a channel and a byte on a socket
//! the window polls. The worker is made on the first share dialog: a window
//! that never shares has no thread and no socket for it.
//!
//! Gokapi itself belongs to the share daemon (`share_daemon`): an operation
//! that needs its API wakes it and waits until it answers.

use std::io::{Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

use lite_compat::Db;
use lite_files_core::share::cli::{self, UploadRequest};
use lite_files_core::share::server::{self, Instance};
use crate::tailscale::{self, Tailscale};
use lite_files_core::share::store::{self, Share};
use lite_files_core::share::{e2e, install, rest, theme, GOKAPI_VERSION};

use crate::share_daemon;
use crate::USER;

/// How long an operation waits for Gokapi to answer after a wake.
const READY_TIMEOUT: Duration = Duration::from_secs(40);

/// What the window asks for.
#[derive(Debug)]
pub enum Op {
    /// The setup state; `tailscale`: ask Tailscale too (the settings).
    Status { tailscale: bool },
    Install,
    Setup { mode: String, url: String },
    Disable,
    Create(Box<UploadRequest>),
    List,
    Revoke(String),
}

/// LiteAura's `/api/files/share/status`.
#[derive(Clone, Debug, Default)]
pub struct Status {
    pub installed: bool,
    pub version: &'static str,
    pub configured: bool,
    pub enabled: bool,
    /// The share daemon runs (the links are served).
    pub running: bool,
    pub mode: Option<String>,
    pub public_url: Option<String>,
    /// What Funnel or a reverse proxy must forward to.
    pub forward_port: Option<u16>,
    pub e2e: bool,
    pub tailscale: Option<Tailscale>,
    pub error: Option<String>,
}

/// A row of "Shared links".
#[derive(Clone, Debug)]
pub struct Row {
    pub share: Share,
    pub download_count: Option<i64>,
    pub downloads_remaining: Option<i64>,
}

/// Why a share could not be made.
#[derive(Clone, Debug, PartialEq)]
pub enum Fail {
    /// Sharing is off: the dialog offers the settings.
    NotEnabled,
    Error(String),
}

#[derive(Debug)]
pub enum Msg {
    Status(Box<Status>),
    /// Install progress, 0..=1.
    Installing(f32),
    Installed(Result<(), String>),
    SetUp(Result<(), String>),
    Disabled(Result<(), String>),
    /// Upload progress for the job `id`: bytes written of `total` (0: unknown).
    Uploading { id: u64, done: u64, total: u64 },
    Created { id: u64, result: Result<Share, Fail> },
    Listed(Result<(Vec<Row>, bool), String>),
    Revoked { id: String, result: Result<(), String> },
}

pub struct Worker {
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    wake: UnixStream,
    wake_tx: UnixStream,
    db_path: PathBuf,
    next_job: u64,
}

impl Worker {
    pub fn start(db_path: PathBuf) -> Option<Worker> {
        let (wake, wake_tx) = UnixStream::pair().ok()?;
        wake.set_nonblocking(true).ok()?;
        wake_tx.set_nonblocking(true).ok()?;
        let (tx, rx) = channel();
        Some(Worker { tx, rx, wake, wake_tx, db_path, next_job: 0 })
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.wake.as_fd()
    }

    /// Run `op` on a thread of its own. Returns the job id (for uploads).
    pub fn send(&mut self, op: Op) -> u64 {
        self.next_job += 1;
        let id = self.next_job;
        let tx = self.tx.clone();
        let Ok(mut wake) = self.wake_tx.try_clone() else { return id };
        let db_path = self.db_path.clone();
        let _ = std::thread::Builder::new().name("files-share".into()).spawn(move || {
            let mut out = |m: Msg| {
                if tx.send(m).is_ok() {
                    let _ = wake.write(&[1]);
                }
            };
            run(op, id, &db_path, &mut out);
        });
        id
    }

    /// What came back since the last call.
    pub fn take(&mut self) -> Vec<Msg> {
        let mut buf = [0u8; 64];
        while matches!(self.wake.read(&mut buf), Ok(n) if n > 0) {}
        self.rx.try_iter().collect()
    }
}

/// Runs one operation to its end, reporting through `out`.
pub fn run(op: Op, id: u64, db_path: &std::path::Path, out: &mut dyn FnMut(Msg)) {
    match op {
        Op::Status { tailscale } => out(Msg::Status(Box::new(status(tailscale)))),
        Op::Install => {
            let mut last = -1.0f32;
            let r = install::install(&mut |p| {
                let f = p.fraction();
                // A message per percent at most.
                if f - last >= 0.01 || f >= 1.0 {
                    last = f;
                    out(Msg::Installing(f));
                }
            });
            out(Msg::Installed(r));
            out(Msg::Status(Box::new(status(true))));
        }
        Op::Setup { mode, url } => {
            let r = setup(&mode, &url);
            out(Msg::SetUp(r));
            out(Msg::Status(Box::new(status(true))));
        }
        Op::Disable => {
            out(Msg::Disabled(disable()));
            out(Msg::Status(Box::new(status(true))));
        }
        Op::Create(req) => {
            let result = create(*req, db_path, &mut |done, total| out(Msg::Uploading { id, done, total }));
            out(Msg::Created { id, result });
        }
        Op::List => out(Msg::Listed(list(db_path))),
        Op::Revoke(sid) => {
            let result = revoke(&sid, db_path);
            out(Msg::Revoked { id: sid, result });
        }
    }
}

/// The daemon's last error, from its state file.
fn daemon_error() -> Option<String> {
    let raw = std::fs::read_to_string(share_daemon::status_path()).ok()?;
    let v: serde_json::Value = serde_json::from_str(&raw).ok()?;
    v["error"].as_str().map(str::to_string)
}

pub fn status(ask_tailscale: bool) -> Status {
    let inst = server::load_instance();
    let running = share_daemon::running();
    Status {
        installed: install::installed(),
        version: GOKAPI_VERSION,
        configured: inst.is_some(),
        enabled: inst.as_ref().is_some_and(|i| i.enabled),
        running,
        mode: inst.as_ref().map(|i| i.mode.clone()),
        public_url: inst.as_ref().map(|i| i.public_url.clone()),
        forward_port: inst.as_ref().map(|i| i.gate_port).filter(|p| *p != 0),
        e2e: inst.as_ref().is_some_and(|i| i.e2e),
        tailscale: ask_tailscale.then(tailscale::status),
        error: if running { daemon_error() } else { None },
    }
}

/// Wake the daemon (starting it if needed) and wait until Gokapi's API
/// answers.
pub fn ensure_server(inst: &Instance) -> Result<(), String> {
    if rest::healthy(inst) {
        return Ok(());
    }
    if !share_daemon::send_or_start("wake") {
        return Err("could not start the sharing server".into());
    }
    let until = Instant::now() + READY_TIMEOUT;
    while Instant::now() < until {
        std::thread::sleep(Duration::from_millis(250));
        if rest::healthy(inst) {
            return Ok(());
        }
    }
    Err(daemon_error().unwrap_or_else(|| "the sharing server did not start".into()))
}

/// LiteAura's `files_share_setup`: bootstrap once, choose how links are
/// reached, enable, start.
pub fn setup(mode: &str, url: &str) -> Result<(), String> {
    if !install::installed() {
        return Err("Gokapi is not installed yet".into());
    }
    let url = match mode {
        "funnel" => match tailscale::status() {
            Tailscale::Ready(host) => tailscale::funnel_url(&host),
            Tailscale::Missing => return Err("Tailscale is not installed".into()),
            Tailscale::NotRunning => return Err("Tailscale is not running".into()),
            Tailscale::Down => return Err("Tailscale is not connected".into()),
        },
        "custom" => server::normalize_url(url)?,
        _ => return Err("mode must be funnel or custom".into()),
    };
    let previous = server::load_instance();
    // Gokapi reads its config at start, and the bootstrap needs it stopped.
    share_daemon::quit_and_wait();
    let mut inst = server::bootstrap(&url, mode)?;
    if inst.public_url != url {
        server::set_server_url(&url)?;
        inst.public_url = url;
    }
    if inst.gate_port == 0 {
        inst.gate_port = server::free_port()?;
    }
    if mode == "funnel" {
        tailscale::funnel(inst.gate_port, true)?;
    } else if previous.is_some_and(|p| p.mode == "funnel") {
        let _ = tailscale::funnel(inst.gate_port, false);
    }
    inst.mode = mode.to_string();
    inst.enabled = true;
    server::save_instance(&inst)?;
    ensure_server(&inst)
}

/// LiteAura's `files_share_disable`: stop the daemon and its Funnel.
pub fn disable() -> Result<(), String> {
    share_daemon::quit_and_wait();
    if let Some(mut inst) = server::load_instance() {
        if inst.mode == "funnel" && matches!(tailscale::status(), Tailscale::Ready(_)) {
            let _ = tailscale::funnel(inst.gate_port, false);
        }
        inst.enabled = false;
        server::save_instance(&inst)?;
    }
    Ok(())
}

fn open_db(path: &std::path::Path) -> Result<Db, String> {
    let db = Db::open_file(path).map_err(|e| e.to_string())?;
    store::ensure_schema(&db);
    Ok(db)
}

/// LiteAura's `files_share_create` and its upload job, in one.
pub fn create(req: UploadRequest, db_path: &std::path::Path, progress: &mut dyn FnMut(u64, u64)) -> Result<Share, Fail> {
    let err = Fail::Error;
    req.validate().map_err(err)?;
    let meta = std::fs::metadata(&req.abs_path).map_err(|_| Fail::Error("file not found".into()))?;
    let mut inst = server::load_instance().filter(|i| i.enabled).ok_or(Fail::NotEnabled)?;
    let bin = install::cli_bin().ok_or_else(|| Fail::Error("gokapi-cli is not installed".into()))?;
    ensure_server(&inst).map_err(err)?;
    if req.e2e && !inst.e2e {
        // The first end-to-end link turns E2E on; Gokapi reads it at start.
        e2e::enable(&mut inst).map_err(err)?;
        share_daemon::send_or_start("restart");
        ensure_server(&inst).map_err(err)?;
    }
    let total = if meta.is_dir() { 0 } else { meta.len() };
    let tmp = lite_files_core::share::tmp_dir();
    let file = cli::upload(&bin, &lite_files_core::share::cli_config_path(), &tmp, &req, &mut |n| progress(n, total)).map_err(err)?;
    let share = cli::share_of(&file, &req);
    if let Err(e) = theme::write_share_meta(&share.id, &req.from, &req.message) {
        eprintln!("{}: could not write the share card: {e}", crate::APP);
    }
    let db = open_db(db_path).map_err(err)?;
    store::insert(&db, USER, &share).map_err(|e| Fail::Error(format!("uploaded, but could not record the share: {e}")))?;
    Ok(share)
}

/// LiteAura's `files_share_list`: the shares, with download counts when the
/// server answers; links Gokapi dropped (expired, used up) are forgotten.
pub fn list(db_path: &std::path::Path) -> Result<(Vec<Row>, bool), String> {
    let db = open_db(db_path)?;
    let shares = store::list_for(&db, USER).map_err(|e| e.to_string())?;
    let inst = server::load_instance().filter(|i| i.enabled);
    let live = match &inst {
        Some(i) if !shares.is_empty() => ensure_server(i).is_ok().then_some(i),
        Some(i) => share_daemon::running().then_some(i),
        None => None,
    };
    let mut out = Vec::with_capacity(shares.len());
    for s in shares {
        let mut row = Row { share: s, download_count: None, downloads_remaining: None };
        if let Some(inst) = live {
            match rest::file_info(inst, &row.share.id) {
                Ok(None) => {
                    let _ = store::delete(&db, USER, &row.share.id);
                    theme::delete_share_meta(&row.share.id);
                    continue;
                }
                Ok(Some(f)) => {
                    row.download_count = Some(f.download_count);
                    row.downloads_remaining = (!f.unlimited_downloads).then_some(f.downloads_remaining);
                }
                Err(_) => {}
            }
        }
        out.push(row);
    }
    Ok((out, live.is_some()))
}

/// LiteAura's `files_share_revoke`.
pub fn revoke(id: &str, db_path: &std::path::Path) -> Result<(), String> {
    let db = open_db(db_path)?;
    if !store::owns(&db, USER, id).map_err(|e| e.to_string())? {
        return Err("share not found".into());
    }
    let inst = server::load_instance().filter(|i| i.enabled).ok_or("link sharing is not set up")?;
    ensure_server(&inst)?;
    rest::delete(&inst, id)?;
    store::delete(&db, USER, id).map_err(|e| e.to_string())?;
    theme::delete_share_meta(id);
    Ok(())
}

/// The name shown as the sender on the download page: the account's full
/// name (the GECOS field), else the login name.
pub fn sender_name() -> String {
    let user = std::env::var("USER").unwrap_or_default();
    let uid = unsafe { libc::getuid() };
    let gecos = std::fs::read_to_string("/etc/passwd").ok().and_then(|p| {
        p.lines().find_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            (f.len() > 4 && f[2].parse::<u32>().ok() == Some(uid)).then(|| f[4].split(',').next().unwrap_or("").trim().to_string())
        })
    });
    let name = gecos.filter(|g| !g.is_empty()).unwrap_or(user);
    name.chars().take(64).collect()
}
