//! The live destinations the user set up. Their stream keys are sealed
//! (`shiny-vault`) with a key of this computer; both files are for the user's
//! eyes only (0600), and a key never leaves this module in anything but an
//! [`Address`], which does not print it.

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::platforms::{self, Platform};
use crate::rtmp::Address;
use crate::Result;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Destination {
    pub id: String,
    pub platform: String,
    pub name: String,
    pub server: String,
    /// Goes along with the next broadcast.
    #[serde(default)]
    pub on: bool,
    /// The sealed stream key; empty: none.
    #[serde(default)]
    key: String,
    /// The key's last characters, to recognize it.
    #[serde(default)]
    pub hint: String,
}

impl Destination {
    pub fn has_key(&self) -> bool {
        !self.key.is_empty()
    }
}

/// What the dialog gives; no key keeps the stored one.
#[derive(Default)]
pub struct Input<'a> {
    pub platform: &'a str,
    pub name: &'a str,
    pub server: &'a str,
    pub key: Option<&'a str>,
}

pub struct Store {
    dir: PathBuf,
    pub list: Vec<Destination>,
}

fn clean(s: &str, most: usize) -> String {
    s.trim().chars().filter(|c| !c.is_control()).take(most).collect()
}

impl Store {
    pub fn open(dir: &Path) -> Store {
        let list = std::fs::read(dir.join("destinations.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Store { dir: dir.to_path_buf(), list }
    }

    fn machine_key(&self) -> Result<shiny_vault::Key> {
        shiny_vault::machine_key(&self.dir.join("live.key")).map_err(|e| e.0.into())
    }

    fn save(&self) -> Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let (path, part) = (self.dir.join("destinations.json"), self.dir.join("destinations.part"));
        let _ = std::fs::remove_file(&part);
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&part)?;
        f.write_all(&serde_json::to_vec_pretty(&self.list)?)?;
        f.sync_all()?;
        Ok(std::fs::rename(part, path)?)
    }

    /// Adds a destination, or changes the one called `id`; its id.
    pub fn put(&mut self, id: Option<&str>, new: &Input) -> Result<String> {
        let at = id.and_then(|id| self.list.iter().position(|d| d.id == id));
        let p = platforms::get(new.platform).ok_or("unknown platform")?;
        let mut server = clean(new.server, 512);
        if server.is_empty() {
            server = p.server.into();
        }
        if server.is_empty() {
            return Err("this platform needs the server address from its dashboard".into());
        }
        let mut name = clean(new.name, 80);
        if name.is_empty() {
            name = p.name.into();
        }
        let old = at.map(|i| self.list[i].clone());
        let id = match &old {
            Some(d) => d.id.clone(),
            None => shiny_vault::random::<8>().map_err(|e| e.0)?.iter().map(|b| format!("{b:02x}")).collect(),
        };
        let typed = new.key.map(str::trim).filter(|k| !k.is_empty());
        let (key, hint) = match (typed, old) {
            (Some(k), _) => {
                if k.len() > 512 || k.chars().any(|c| c.is_whitespace() || c.is_control()) {
                    return Err("the stream key is not valid".into());
                }
                (shiny_vault::seal(&*self.machine_key()?, k.as_bytes(), &id).map_err(|e| e.0)?, platforms::mask_key(k))
            }
            (None, Some(d)) => (d.key, d.hint),
            (None, None) => Default::default(),
        };
        // The whole address must hold: a server alone may carry its key.
        let whole = platforms::ingest_url(&server, if key.is_empty() { "" } else { "key" })?;
        if Address::parse(&whole).is_none() {
            return Err("the server address is not complete".into());
        }
        let on = at.is_none_or(|i| self.list[i].on);
        let d = Destination { id: id.clone(), platform: p.id.into(), name, server, on, key, hint };
        match at {
            Some(i) => self.list[i] = d,
            None => self.list.push(d),
        }
        self.save()?;
        Ok(id)
    }

    pub fn remove(&mut self, id: &str) -> Result<()> {
        self.list.retain(|d| d.id != id);
        self.save()
    }

    pub fn turn(&mut self, id: &str, on: bool) -> Result<()> {
        if let Some(d) = self.list.iter_mut().find(|d| d.id == id) {
            d.on = on;
        }
        self.save()
    }

    /// Where to stream to, for the destinations `ids`, with their names, and the
    /// rate that suits all of them (kbit/s).
    pub fn addresses(&self, ids: &[String]) -> Result<(Vec<(String, Address)>, u32)> {
        let mut to = Vec::new();
        let mut plats: Vec<&Platform> = Vec::new();
        for id in ids {
            let d = self.list.iter().find(|d| &d.id == id).ok_or("no such destination")?;
            let key = if d.key.is_empty() {
                Default::default()
            } else {
                shiny_vault::open(&*self.machine_key()?, &d.key, &d.id).ok_or_else(|| format!("{}: the stream key could not be opened", d.name))?
            };
            if key.is_empty() && d.platform != "custom" {
                return Err(format!("{} has no stream key", d.name).into());
            }
            let url = platforms::ingest_url(&d.server, std::str::from_utf8(&key)?)?;
            to.push((d.name.clone(), Address::parse(&url).ok_or_else(|| format!("{}: the server address is not complete", d.name))?));
            plats.extend(platforms::get(&d.platform));
        }
        let wanted = plats.iter().map(|p| p.kbps_1080).min().unwrap_or(6000);
        Ok((to, platforms::shared_kbps(wanted, &plats)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn keys_are_sealed_and_only_the_user_reads_them() {
        let dir = std::env::temp_dir().join(format!("lite-dest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut s = Store::open(&dir);
        let id = s.put(None, &Input { platform: "twitch", key: Some("live_123456789"), ..Input::default() }).unwrap();
        let mine = s.put(None, &Input { platform: "custom", name: "Mine", server: "rtmp://127.0.0.1:1936/live/open", key: None }).unwrap();
        for f in ["destinations.json", "live.key"] {
            assert_eq!(std::fs::metadata(dir.join(f)).unwrap().permissions().mode() & 0o777, 0o600, "{f}");
        }
        let text = std::fs::read_to_string(dir.join("destinations.json")).unwrap();
        assert!(!text.contains("live_123456789") && text.contains("6789"));
        assert!(!format!("{:?}", s.addresses(&[id.clone()]).unwrap()).contains("123456"));

        let mut s = Store::open(&dir);
        let (to, kbps) = s.addresses(&[id.clone(), mine.clone()]).unwrap();
        assert_eq!((to.len(), kbps), (2, 6000));
        assert_eq!(to[0].1, Address::parse("rtmp://live.twitch.tv/app/live_123456789").unwrap());
        // Another name keeps the key; a bad address changes nothing.
        s.put(Some(&id), &Input { platform: "twitch", name: "Me", ..Input::default() }).unwrap();
        assert_eq!((s.list[0].name.as_str(), s.list[0].has_key()), ("Me", true));
        assert!(s.put(Some(&id), &Input { platform: "kick", ..Input::default() }).is_err());
        assert!(s.put(None, &Input { platform: "custom", server: "rtmp://host", ..Input::default() }).is_err());
        s.remove(&id).unwrap();
        assert_eq!(Store::open(&dir).list.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
