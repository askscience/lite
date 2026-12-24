//! What the service tells a settings page: `$XDG_RUNTIME_DIR/lite/sync.json` (0600),
//! written anew when something changes, with a `sync status` to lite-settings. What the
//! page asks of the service are the messages of docs/messages.md.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::config::Net;

pub const APP: &str = "lite-sync";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// Not reached since the service started.
    #[default]
    Away,
    /// Talking to it now.
    Busy,
    /// Had everything the last time.
    Synced,
    /// Both are there, but it refuses this computer (it has not heard of it yet).
    Refused,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Computer {
    pub id: String,
    pub name: String,
    pub state: State,
    /// The last time everything was exchanged (epoch, ms); 0: never.
    pub last: u64,
    /// It went through a relay.
    pub relayed: bool,
    /// What it shares.
    pub items: Vec<String>,
}

/// A server that keeps the group's sealed documents.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Server {
    pub id: String,
    pub name: String,
    /// [`State::Refused`]: it does not work for this group any more.
    pub state: State,
    pub last: u64,
    /// What it keeps and may keep (bytes), and how long replaced copies stay (days).
    pub used: u64,
    pub limit: u64,
    pub days: u32,
    /// It keeps nothing new.
    pub full: bool,
    /// The addresses its owner wrote down for reaching it from outside.
    pub public: Vec<String>,
}

/// The recovery code.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Paper {
    /// When the one that is good was made (epoch, ms); 0: there is none.
    pub made: u64,
    /// The code itself, once, until `paper-seen` or for ten minutes.
    pub code: String,
}

/// Why sign-ins were not handed over.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HandTrouble {
    /// The other computer is not on.
    Away,
    /// Only a relay connects the two.
    Relayed,
    /// Somebody said no, or nothing for ten minutes.
    Refused,
    /// This computer's browser has no sign-ins.
    Empty,
    Failed,
}

/// Sign-ins on their way to another computer, once.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "lowercase")]
pub enum Hand {
    #[default]
    None,
    /// What there is to choose from.
    Sites { sites: Vec<String> },
    /// The other person is asked.
    Waiting { to: String },
    Sent { to: String, count: u32 },
    /// Another computer offers its own. After the yes: `open`, the browser here has to be
    /// closed first; `never`, it has to be opened once.
    Ask { from: String, sites: Vec<String>, count: u32, said: bool, open: bool, never: bool },
    Taken { from: String, count: u32 },
    Failed { why: HandTrouble },
}

/// An old state brought back from a server.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Restore {
    #[default]
    None,
    Busy,
    Done,
    /// The server has nothing of that day.
    Nothing,
    /// No server was reached.
    Away,
}

/// Why a pairing ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Trouble {
    /// Nobody answers to that code: mistyped, expired, or no way to the computer.
    Unfound,
    /// Not a code at all.
    Code,
    /// The other computer said no.
    Refused,
    /// The code has run out.
    Expired,
    /// Both computers already have others: one must leave them first.
    Groups,
    /// It had been removed: it has a new identity now, and can be paired again.
    Removed,
    /// The connection was lost half way.
    Lost,
}

/// Where a pairing stands.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "lowercase")]
pub enum Pairing {
    #[default]
    None,
    /// The code is shown until `until` (epoch, ms); `link` is for the QR code and to
    /// copy.
    Code { code: String, link: String, until: u64 },
    /// Looking for the computer with the code.
    Joining,
    /// Both show the number; the user says whether it is the same.
    Compare {
        name: String,
        number: String,
        said: bool,
        /// It is a server: it will keep sealed documents, and read none.
        #[serde(default)]
        server: bool,
    },
    Done { name: String },
    /// The group is back, by its recovery code.
    Recovered,
    Failed { why: Trouble },
}

/// Values replaced or deleted by another computer, to bring back.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Past {
    pub n: u64,
    /// Epoch, ms.
    pub at: u64,
    /// The computer whose change it was.
    pub from: String,
    pub item: String,
    /// The theme's id; empty for the settings and the theme in use.
    pub name: String,
    pub keys: Vec<String>,
    /// The whole theme was deleted.
    pub gone: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Status {
    pub name: String,
    pub items: Vec<String>,
    pub net: Net,
    pub relay: String,
    /// The relay does not answer (with [`Net::Public`] and [`Net::Own`], when needed).
    pub relay_down: bool,
    pub computers: Vec<Computer>,
    pub servers: Vec<Server>,
    pub paper: Paper,
    pub hand: Hand,
    pub restore: Restore,
    pub pairing: Pairing,
    /// The latest first.
    pub past: Vec<Past>,
}

pub fn path() -> PathBuf {
    PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").unwrap_or_else(|| "/tmp".into())).join("lite/sync.json")
}

impl Status {
    /// As the service left it; `None` when it does not run.
    pub fn load() -> Option<Status> {
        serde_json::from_str(&std::fs::read_to_string(path()).ok()?).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_of_another_version_still_reads_it() {
        let s: Status = serde_json::from_str(r#"{"name":"A","new":1,"pairing":{"step":"compare","name":"B","number":"012345","said":false}}"#).unwrap();
        assert_eq!(s.pairing, Pairing::Compare { name: "B".into(), number: "012345".into(), said: false, server: false });
        assert!(s.computers.is_empty() && !s.relay_down);
    }
}
