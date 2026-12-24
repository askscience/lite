//! Work that must not block the window: the news shelf, link previews, the ad
//! lists, Widevine, history writes and imports. One small tokio runtime runs
//! it; results come back over a channel and a pipe the Qt loop watches, so the
//! window sleeps until something arrives.

use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

use lite_browser_core::host::PluginCtx;
use lite_browser_core::news::HomeNews;
use lite_browser_core::preview::Preview;

/// A finished job.
pub enum Done {
    News(Result<HomeNews, String>),
    Preview { url: String, preview: Option<Preview> },
    FilterReady { rules: usize },
    Imported(Result<(usize, usize), String>),
    Vault(VaultDone),
    /// Logins came from another computer.
    Logins,
}

pub enum VaultDone {
    Unlock(Result<lite_browser_core::vault::Unlock, String>),
}

pub struct Worker {
    pub rt: tokio::runtime::Runtime,
    tx: Sender<Done>,
    rx: Receiver<Done>,
    wake_w: Arc<UnixStream>,
    wake_r: UnixStream,
}

impl Worker {
    pub fn new(threads: usize) -> Worker {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(threads.max(1))
            .max_blocking_threads(2)
            .thread_name("lite-browser-worker")
            .enable_all()
            .build()
            .expect("tokio runtime");
        let (tx, rx) = channel();
        let (r, w) = UnixStream::pair().expect("wake pipe");
        r.set_nonblocking(true).ok();
        w.set_nonblocking(true).ok();
        Worker { rt, tx, rx, wake_w: Arc::new(w), wake_r: r }
    }

    /// The descriptor the shell watches.
    pub fn fd(&self) -> i32 {
        self.wake_r.as_raw_fd()
    }

    /// A sender for one job's result: sending wakes the window.
    pub fn sender(&self) -> impl Fn(Done) + Send + Sync + 'static {
        let tx = self.tx.clone();
        let w = self.wake_w.clone();
        move |d| {
            if tx.send(d).is_ok() {
                let _ = (&*w).write(&[1]);
            }
        }
    }

    /// The results ready now.
    pub fn drain(&mut self) -> Vec<Done> {
        let mut buf = [0u8; 64];
        while matches!(self.wake_r.read(&mut buf), Ok(n) if n > 0) {}
        self.rx.try_iter().collect()
    }

    pub fn news(&self, ctx: Arc<PluginCtx>, refresh: bool) {
        let send = self.sender();
        self.rt.spawn(async move {
            let r = lite_browser_core::news::home_news(&ctx, lite_browser_core::USER, 12, refresh).await.map_err(|e| e.to_string());
            send(Done::News(r));
        });
    }

    pub fn preview(&self, url: String) {
        let send = self.sender();
        self.rt.spawn(async move {
            let preview = lite_browser_core::preview::fetch(&url).await.ok();
            send(Done::Preview { url, preview });
        });
    }

    /// Loads the ad filter (cache, or the lists from the network) and installs it.
    pub fn filter(&self, dir: std::path::PathBuf, refresh: bool) {
        let send = self.sender();
        self.rt.spawn_blocking(move || {
            let f = lite_browser_core::filter::load(lite_browser_core::filter::config_for(&dir), refresh);
            let rules = f.rule_count();
            lite_browser_core::filter::install(f);
            send(Done::FilterReady { rules });
        });
    }

    /// Records a navigation in the history (best effort).
    pub fn record(&self, ctx: Arc<PluginCtx>, url: String, query: Option<String>, mode: &'static str) {
        self.rt.spawn(async move {
            let _ = lite_browser_core::history::record(&ctx, lite_browser_core::USER, &url, Some(mode), query.as_deref()).await;
            crate::bus_changed("history");
        });
    }

    pub fn import(&self, ctx: Arc<PluginCtx>, source: lite_browser_core::import::Source) {
        let send = self.sender();
        self.rt.spawn_blocking(move || {
            let r = lite_browser_core::import::read_profile(&source).and_then(|(visits, marks)| {
                let h = lite_browser_core::import::add_history(&ctx, lite_browser_core::USER, &visits)?;
                let b = lite_browser_core::import::add_bookmarks(&ctx, lite_browser_core::USER, &marks);
                Ok((b, h))
            });
            crate::bus_changed("bookmarks");
            crate::bus_changed("history");
            send(Done::Imported(r.map_err(|e| e.to_string())));
        });
    }

    /// Opens (or creates) the vault with `password`.
    pub fn unlock(&self, ctx: Arc<PluginCtx>, password: String) {
        let send = self.sender();
        self.rt.spawn(async move {
            let r = lite_browser_core::vault::unlock(&ctx, lite_browser_core::USER, &password, None, |p: String| async move {
                crate::login::confirm(&p)
            })
            .await
            .map_err(|e| e.to_string());
            // What other computers changed while it was locked is there when it opens.
            fold(&ctx);
            send(Done::Vault(VaultDone::Unlock(r)));
        });
    }

    /// Brings the vault and the logins of the other computers together, while it is open.
    pub fn share_logins(&self, ctx: Arc<PluginCtx>) {
        let send = self.sender();
        self.rt.spawn_blocking(move || {
            if fold(&ctx) {
                send(Done::Logins);
            }
        });
    }

    pub fn widevine(&self) {
        let _g = self.rt.enter();
        lite_browser_core::widevine::start(lite_browser_core::widevine::base_dir());
    }
}

/// True when logins here changed.
fn fold(ctx: &PluginCtx) -> bool {
    match lite_browser_core::share::fold(ctx, lite_browser_core::USER) {
        Ok(f) => {
            if f.there {
                crate::bus_changed("passwords");
            }
            f.here
        }
        Err(e) => {
            eprintln!("{}: the shared logins: {e}", crate::APP);
            false
        }
    }
}
