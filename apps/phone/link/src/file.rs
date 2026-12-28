//! What is kept: this device's own key and the paired ones, readable by nobody else.

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use lite_sync_core::crypto::random;
use lite_sync_core::id::Id;
use serde::{Deserialize, Serialize};

use crate::Device;

#[derive(Serialize, Deserialize)]
pub struct Paired {
    #[serde(flatten)]
    pub device: Device,
    /// What the calls on the local network are sealed with: only the two have it.
    pub call: Id,
}

#[derive(Serialize, Deserialize)]
pub struct Kept {
    pub seed: Id,
    #[serde(default)]
    pub port: u16,
    #[serde(default)]
    pub paired: Vec<Paired>,
}

impl Kept {
    /// A missing file is a new device; one that cannot be read is an error, never a new
    /// key over the old one.
    pub fn load(path: &Path) -> std::io::Result<Kept> {
        match std::fs::read(path) {
            Ok(b) => serde_json::from_slice(&b).map_err(std::io::Error::other),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let k = Kept { seed: Id(random()), port: 0, paired: Vec::new() };
                k.save(path)?;
                Ok(k)
            }
            Err(e) => Err(e),
        }
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let new = path.with_extension("new");
        let _ = std::fs::remove_file(&new);
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&new)?;
        f.write_all(&serde_json::to_vec(self).map_err(std::io::Error::other)?)?;
        f.sync_all()?;
        std::fs::rename(&new, path)
    }
}
