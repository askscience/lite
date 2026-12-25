//! When the distribution's list of installed packages last changed: a cheap way
//! to know that something was installed or updated, by anyone (a terminal too).

use std::time::UNIX_EPOCH;

/// dpkg, rpm (its write-ahead log too) and apk, in the places the distributions keep them.
const DATABASES: &[&str] = &[
    "/var/lib/dpkg/status",
    "/usr/lib/sysimage/rpm/rpmdb.sqlite",
    "/usr/lib/sysimage/rpm/rpmdb.sqlite-wal",
    "/var/lib/rpm/rpmdb.sqlite",
    "/var/lib/rpm/rpmdb.sqlite-wal",
    "/lib/apk/db/installed",
    "/usr/lib/apk/db/installed",
];

/// Changes whenever one of the databases does; 0 where there is none.
pub fn changed() -> u64 {
    DATABASES.iter().filter_map(|p| std::fs::metadata(p).ok()?.modified().ok()?.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_nanos() as u64).max().unwrap_or(0)
}
