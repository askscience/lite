//! CardDAV work off the window's thread. A sync, or connecting a new account,
//! runs in a thread with its own database connection and a small async
//! runtime for the HTTP client; the window waits on a socket that becomes
//! readable when the thread is done, so it never blocks nor polls.

use std::io::Write;
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::thread::JoinHandle;

use lite_compat::errors::AppError;
use lite_compat::Db;
use lite_contacts_core::{carddav, store};

use crate::USER;

/// What to do.
pub enum Job {
    /// Two-way sync of one account.
    Sync { account: String },
    /// Find the address book, save the account and sync it (LiteAura's
    /// `POST /api/contacts/accounts`).
    Add { url: String, username: String, password: String, label: String, upload_local: bool },
}

/// How it went: the account's label and the sync's counts (received, sent),
/// or the error to show.
pub struct Outcome {
    pub added: bool,
    pub result: Result<(String, usize, usize), String>,
}

pub struct Worker {
    done: UnixStream,
    handle: Option<JoinHandle<Outcome>>,
}

fn run(db: &Db, job: Job) -> Result<(String, usize, usize), AppError> {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| AppError::Internal(e.to_string()))?;
    rt.block_on(async {
        let acc = match job {
            Job::Sync { account } => carddav::account(db, USER, &account)?,
            Job::Add { url, username, password, label, upload_local } => {
                if !(url.starts_with("https://") || url.starts_with("http://")) {
                    return Err(AppError::BadRequest("the server URL must start with https://".into()));
                }
                // Discover the address book first: a wrong URL or password fails here.
                let book = carddav::Client::new(&username, &password)?.discover(&url).await?;
                let label = Some(label).filter(|l| !l.trim().is_empty()).unwrap_or_else(|| {
                    reqwest::Url::parse(&url).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_else(|| "CardDAV".into())
                });
                let acc = carddav::Account {
                    id: uuid::Uuid::new_v4().to_string(),
                    label,
                    url,
                    username,
                    password,
                    addressbook_url: book,
                    last_sync: String::new(),
                    last_error: String::new(),
                };
                carddav::save_account(db, USER, &acc)?;
                if upload_local {
                    for c in store::list(db, USER)?.into_iter().filter(|c| c.account_id.is_none()) {
                        store::set_account(db, USER, &c.id, Some(&acc.id))?;
                    }
                }
                acc
            }
        };
        let report = carddav::sync(db, USER, &acc).await?;
        Ok((acc.label, report.downloaded, report.uploaded))
    })
}

impl Worker {
    /// Starts `job` on the database at `path`.
    pub fn start(path: PathBuf, job: Job) -> std::io::Result<Worker> {
        let (done, mut tell) = UnixStream::pair()?;
        let added = matches!(job, Job::Add { .. });
        let handle = std::thread::Builder::new().name("carddav".into()).spawn(move || {
            let result = Db::open_file(&path).and_then(|db| run(&db, job)).map_err(|e| e.to_string());
            let _ = tell.write_all(b"1");
            Outcome { added, result }
        })?;
        Ok(Worker { done, handle: Some(handle) })
    }

    /// Readable when the job is over.
    pub fn fd(&self) -> BorrowedFd<'_> {
        self.done.as_fd()
    }

    /// The outcome (after `fd` became readable; waits for the thread otherwise).
    pub fn finish(mut self) -> Outcome {
        match self.handle.take().map(|h| h.join()) {
            Some(Ok(o)) => o,
            _ => Outcome { added: false, result: Err("sync stopped".into()) },
        }
    }
}
