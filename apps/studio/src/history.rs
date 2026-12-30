//! Undo and redo: the project and the launcher as they were after each edit.
//! A state is the bytes they are saved as, so an edit that changes nothing
//! takes no step.

use std::collections::VecDeque;

use lite_studio_core::edit::Launcher;
use lite_studio_core::engine::Arrangement;

/// Steps that can be taken back.
pub const DEEP: usize = 100;

#[derive(Default)]
pub struct History {
    now: Vec<u8>,
    undo: VecDeque<Vec<u8>>,
    redo: Vec<Vec<u8>>,
}

fn state(a: &Arrangement, l: &Launcher) -> Option<Vec<u8>> {
    serde_json::to_vec(&(a, l)).ok()
}

impl History {
    /// Another project: nothing to go back to.
    pub fn reset(&mut self, a: &Arrangement, l: &Launcher) {
        *self = History { now: state(a, l).unwrap_or_default(), ..History::default() };
    }

    /// The project as it now is; whether that is a step more.
    pub fn commit(&mut self, a: &Arrangement, l: &Launcher) -> bool {
        let Some(s) = state(a, l).filter(|s| *s != self.now) else { return false };
        if self.undo.len() == DEEP {
            self.undo.pop_front();
        }
        self.undo.push_back(std::mem::replace(&mut self.now, s));
        self.redo.clear();
        true
    }

    /// How many steps can be taken back from here.
    pub fn at(&self) -> usize {
        self.undo.len()
    }

    pub fn can(&self, back: bool) -> bool {
        if back {
            !self.undo.is_empty()
        } else {
            !self.redo.is_empty()
        }
    }

    /// One step back (or forth): the project to show.
    pub fn step(&mut self, back: bool) -> Option<(Arrangement, Launcher)> {
        let next = if back { self.undo.pop_back()? } else { self.redo.pop()? };
        let was = std::mem::replace(&mut self.now, next);
        if back {
            self.redo.push(was);
        } else {
            self.undo.push_back(was);
        }
        serde_json::from_slice(&self.now).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lite_studio_core::edit;

    #[test]
    fn steps_go_back_and_forth() {
        let (mut a, l) = (edit::blank("t"), Launcher::default());
        let mut h = History::default();
        h.reset(&a, &l);
        edit::add_track(&mut a, "Lead", edit::lead_pattern());
        h.commit(&a, &l);
        h.commit(&a, &l);
        let with = a.clone();
        assert_eq!(h.step(true).map(|s| s.0.tracks.len()), Some(0));
        assert!(!h.can(true));
        assert_eq!(h.step(false), Some((with, l)));
    }
}
