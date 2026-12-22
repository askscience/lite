//! Stand-in for LiteAura's desktop-search hooks: Lite's launcher reads the
//! bookmarks itself (`lite-browser --mcp`), so a change has nothing to send.

use crate::bookmarks::Bookmark;

pub fn changed(_uid: &str, _bookmarks: &[Bookmark]) {}

pub fn gone(_uid: &str, _id: &str) {}
