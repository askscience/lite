//! The jobs sent straight to printers. CUPS keeps its own queue; without it
//! this file is the memory: which job on which printer, and how it ended.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use shiny_print::{Error, Job, JobState};

use crate::direct;

/// Jobs remembered.
const KEPT: usize = 50;
/// A job its printer says nothing about for this long is taken as done
/// (many forget a job as soon as it is printed).
const LOST: i64 = 12 * 3600;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Mine {
    pub printer: String,
    pub uri: String,
    pub id: i32,
    pub title: String,
    /// IPP's number for the state.
    state: i32,
    #[serde(default)]
    pub reasons: Vec<String>,
    pub created: i64,
    #[serde(default)]
    pub completed: Option<i64>,
    #[serde(default)]
    pub pages: Option<i32>,
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

fn number(s: JobState) -> i32 {
    match s {
        JobState::Pending => 3,
        JobState::Held => 4,
        JobState::Printing => 5,
        JobState::Stopped => 6,
        JobState::Canceled => 7,
        JobState::Aborted => 8,
        JobState::Completed => 9,
    }
}

impl Mine {
    pub fn new(printer: &str, uri: &str, id: i32, title: &str) -> Mine {
        Mine { printer: printer.into(), uri: uri.into(), id, title: title.into(), state: 3, reasons: Vec::new(), created: now(), completed: None, pages: None }
    }

    pub fn state(&self) -> JobState {
        match self.state {
            3 => JobState::Pending,
            4 => JobState::Held,
            5 => JobState::Printing,
            6 => JobState::Stopped,
            7 => JobState::Canceled,
            8 => JobState::Aborted,
            _ => JobState::Completed,
        }
    }

    pub fn job(&self) -> Job {
        Job {
            id: self.id,
            printer: self.printer.clone(),
            title: self.title.clone(),
            state: self.state(),
            reasons: self.reasons.clone(),
            user: String::new(),
            created: Some(self.created),
            completed: self.completed,
            pages: self.pages,
        }
    }
}

#[derive(Debug, Default)]
pub struct Jobs {
    list: Vec<Mine>,
    path: PathBuf,
}

impl Jobs {
    pub fn load(path: &Path) -> Jobs {
        let list = std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Jobs { list, path: path.to_path_buf() }
    }

    fn save(&self) {
        if let Some(d) = self.path.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let tmp = self.path.with_extension(format!("{}.tmp", std::process::id()));
        if std::fs::write(&tmp, serde_json::to_vec(&self.list).unwrap_or_default()).is_ok() {
            let _ = std::fs::rename(tmp, &self.path);
        }
    }

    pub fn add(&mut self, j: Mine) {
        // Another process may have printed since.
        self.list = Jobs::load(&self.path).list;
        self.list.insert(0, j);
        self.list.truncate(KEPT);
        self.save();
    }

    pub fn list(&self) -> &[Mine] {
        &self.list
    }

    /// Takes a printer's new address for its unfinished jobs.
    pub fn readdress(&mut self, printer: &str, uri: &str) {
        let mut moved = false;
        for j in self.list.iter_mut().filter(|j| j.printer == printer && j.uri != uri && !j.state().is_final()) {
            j.uri = uri.into();
            moved = true;
        }
        if moved {
            self.save();
        }
    }

    /// Whether a job is still under way.
    pub fn active(&self) -> bool {
        self.list.iter().any(|j| !j.state().is_final())
    }

    /// Asks the printers how the unfinished jobs are doing. Returns the ones
    /// that just ended.
    pub fn refresh(&mut self) -> Vec<Mine> {
        self.list = Jobs::load(&self.path).list;
        let mut ended = Vec::new();
        let mut changed = false;
        for j in self.list.iter_mut().filter(|j| !j.state().is_final()) {
            let old = j.clone();
            match direct::job(&j.uri, j.id) {
                Ok(n) => {
                    j.state = number(n.state);
                    j.reasons = n.reasons;
                    j.pages = n.pages.or(j.pages);
                }
                // The printer forgot it: printed.
                Err(Error::NotFound) => j.state = 9,
                Err(_) if now() - j.created > LOST => j.state = 8,
                Err(_) => j.reasons = vec!["offline".into()],
            }
            if j.state().is_final() {
                j.completed = Some(now());
                ended.push(j.clone());
            }
            changed |= *j != old;
        }
        if changed {
            self.save();
        }
        ended
    }

    pub fn cancel(&mut self, printer: &str, id: i32) -> Result<(), Error> {
        let j = self.list.iter_mut().find(|j| j.printer == printer && j.id == id).ok_or(Error::NotFound)?;
        match direct::cancel(&j.uri, id) {
            Ok(()) | Err(Error::NotFound) => {}
            Err(e) => return Err(e),
        }
        j.state = 7;
        j.completed = Some(now());
        self.save();
        Ok(())
    }
}
