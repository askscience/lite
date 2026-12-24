//! What a computer and lite-sync-server say to each other: the messages of the
//! `lite/store/1` protocol and their bounds. Everything in here is seen by the server;
//! the documents themselves are [`crate::crypto::Blob`]s, which it can check (who wrote
//! it, for which group) and not open.
//!
//! The computer calls, the server only answers:
//!
//! 1. both send the group's statements ([`Greeting`]);
//! 2. the computer says as of when ([`Ask`]), the server lists what it has ([`List`]);
//! 3. the computer names what it wants ([`Want`]) and is sent it;
//! 4. it gives what the server lacks ([`Put`], then the documents) and is told how much
//!    of it was kept ([`Done`]).
//!
//! A document is kept under its author, its slot (a random name) and the number of the
//! copy. That is also how larger things will be kept: pieces with names of their own,
//! listed in the same way, never as one large document.

use serde::{Deserialize, Serialize};

use crate::group::{Envelope, Op};
use crate::id::{Id, Short};

pub const V: u8 = 1;

/// The most bytes of each message, checked before they are read.
pub const LIST_MAX: usize = 1024 * 1024;
pub const WANT_MAX: usize = 32 * 1024;
pub const PUT_MAX: usize = 512 * 1024;
/// The most documents of one computer, and of all of them.
pub const SLOTS_MAX: usize = 2048;
pub const ITEMS_MAX: usize = 12_000;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Greeting {
    pub v: u8,
    pub ops: Vec<Op>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Ask {
    /// The documents as they were then (ms since 1970), or as they are.
    pub at: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub author: Id,
    pub slot: Short,
    pub copy: u64,
    pub size: u32,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct List {
    pub name: String,
    /// Where it is: found by itself, and written in its settings by who keeps it.
    pub addrs: Vec<String>,
    pub public: Vec<String>,
    pub relay: String,
    pub used: u64,
    pub limit: u64,
    /// How long a replaced copy stays.
    pub days: u32,
    /// The group's keys for the computer that asks, and which ones it has for whom.
    pub envelopes: Vec<Envelope>,
    pub has: Vec<(Id, Short)>,
    pub items: Vec<Item>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Want {
    pub items: Vec<(Id, Short, u64)>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Put {
    /// Statements made since the greeting (a computer let in with a recovery code).
    pub ops: Vec<Op>,
    pub envelopes: Vec<Envelope>,
    /// Documents of the computer that nobody needs any more.
    pub drop: Vec<Short>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Done {
    /// How many of the documents, from the first on, are kept now.
    pub stored: u32,
    /// The rest did not fit.
    pub full: bool,
}

/// With what a computer calls for its server on the local network, and is answered. The
/// one that holds only a recovery code calls with its own name. It keeps the calls apart
/// and hides nothing from who knows the name: an answer only says where to connect, and
/// the connection proves who is there.
pub fn call_secret(id: &Id) -> [u8; 32] {
    crate::crypto::hash("calls for a server", &[&id.0])
}
