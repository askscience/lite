//! The link between a phone and a computer.
//!
//! Both sides run the same [`Engine`]: a thread of its own that is told things
//! ([`Ask`]) and tells things ([`News`]). The two pair as two computers do for Sync
//! (docs/sync.md): a code that is good once, then six digits both persons compare. What
//! comes out is a [`Device`] in the file `phone.json` and nothing else: a phone is not in
//! Sync's group and gets none of its documents or keys.
//!
//! Two paired devices send each other files, a connection each, and hold a *talk*: JSON
//! messages both ways for as long as the app is on the screen.
//!
//! Only paired devices get past the handshake. The two go straight to each other where they
//! can, else through a relay that cannot read what passes ([`way`]).

mod engine;
mod file;

pub use engine::{clean_file, Engine};
pub use lite_sync_net::net::Way;

/// The ways of a phone and its computer: straight to each other where they can, else
/// through a public relay, which sees who talks and never what is said.
pub fn way() -> Way {
    Way { net: lite_sync_core::config::Net::Public, ..Way::default() }
}

use lite_sync_core::id::Id;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// What the QR code starts with, so that a phone knows what it reads.
pub const SCHEME: &str = "lite-phone:";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    pub id: Id,
    pub name: String,
    /// Where it was seen last.
    #[serde(default)]
    pub at: Vec<std::net::SocketAddr>,
}

/// Where the bytes of a file to send are.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Path(PathBuf),
    /// An open descriptor, handed over: the engine closes it (Android has no paths for
    /// what another app shares).
    Fd(i32),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "lowercase")]
pub enum Ask {
    /// Show a code.
    Show,
    /// Go to the one that shows `link`.
    Join { link: String },
    /// Is the number the same there?
    Answer { yes: bool },
    /// Give up pairing.
    Cancel,
    /// `tag` is 0 for a file somebody sends, else what the two agreed it is for.
    Send { to: Id, name: String, source: Source, #[serde(default)] tag: u64 },
    /// Keep a talk open with `to`, opened again whenever it breaks, until [`Ask::Hush`].
    Talk { to: Id },
    Hush,
    /// Say `what` in the talk with `to`; nothing when there is none.
    Say { to: Id, what: serde_json::Value },
    Forget { id: Id },
    /// The phone is on another network now.
    Moved,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "is", rename_all = "lowercase")]
pub enum News {
    /// Who is paired; first when the engine is up, then at every change.
    Devices { name: String, devices: Vec<Device> },
    Code { code: String, link: String, seconds: u64 },
    Question { name: String, number: String },
    Paired { id: Id, name: String },
    /// Pairing ended without a pair: `why` is a [`lite_sync_core::status::Trouble`].
    Unpaired { why: lite_sync_core::status::Trouble },
    /// `out`: from here to there.
    Progress { out: bool, name: String, done: u64, size: u64 },
    Sent { name: String },
    Unsent { name: String, why: Failure },
    /// A file arrived whole, at `path`.
    Got { from: Id, name: String, path: PathBuf, size: u64, tag: u64 },
    /// A talk is open, whoever opened it.
    Talking { with: Id },
    Said { from: Id, what: serde_json::Value },
    /// It ended, or could not be opened.
    Silent { with: Id, why: Failure },
    /// The engine could not start.
    Down { why: String },
}

/// Why a file did not get there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Failure {
    /// Not on this network, or its app is closed.
    Away,
    /// The other one does not know this device any more.
    Forgotten,
    /// The file cannot be read here.
    Unread,
    /// The other one could not keep it (a full disk).
    Unkept,
    Lost,
}
