//! The network of sync, for the computers (`lite-sync`) and the server
//! (`lite-sync-server`). What is said and to whom is in lite-sync-core; nothing here
//! depends on a desktop.
//!
//! - [`net`]: the iroh endpoint, one exchange between two computers, pairing.
//! - [`shop`]: a visit to a server, and the server's side of one.
//! - [`hand`]: sign-ins handed from one computer to another, once.
//! - [`lan`]: how they find each other on the local network.

pub mod hand;
pub mod lan;
pub mod net;
pub mod shop;

/// Now, in ms since 1970.
pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}
