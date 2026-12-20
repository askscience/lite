//! One answer to "go back". LiteAura: `backStack.js`.
//!
//! Whatever is open on top of a window (a menu, a popup, a dialog, a pushed
//! pane) registers itself while it is up and leaves when it closes. Escape (or
//! the window's Back) asks the newest one first: [`BackStack::pop`] returns it,
//! and the app closes it. With nothing registered the app does its own thing
//! (closes the window, clears a search).
//!
//! ```ignore
//! enum Layer { Menu, Dialog, Pane }
//! back.push(Layer::Menu);                 // the menu opened
//! back.remove(Layer::Menu);               // it closed by itself
//! // on Escape:
//! match back.pop() {
//!     Some(Layer::Menu) => close_menu(),
//!     Some(Layer::Pane) => { panes.back(); }
//!     _ => quit(),
//! }
//! ```

/// The open layers of a window, oldest first.
#[derive(Clone, Debug, Default)]
pub struct BackStack<K> {
    layers: Vec<K>,
}

impl<K: Copy + PartialEq> BackStack<K> {
    pub fn new() -> BackStack<K> {
        BackStack { layers: Vec::new() }
    }

    /// Registers `k` as the newest layer (once: a layer already there moves up).
    pub fn push(&mut self, k: K) {
        self.remove(k);
        self.layers.push(k);
    }

    /// Forgets `k`, wherever it is.
    pub fn remove(&mut self, k: K) {
        self.layers.retain(|&l| l != k);
    }

    /// Takes the newest layer: the one Escape closes.
    pub fn pop(&mut self) -> Option<K> {
        self.layers.pop()
    }

    pub fn top(&self) -> Option<K> {
        self.layers.last().copied()
    }

    pub fn contains(&self, k: K) -> bool {
        self.layers.contains(&k)
    }

    pub fn len(&self) -> usize {
        self.layers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.layers.is_empty()
    }

    pub fn clear(&mut self) {
        self.layers.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newest_first() {
        let mut b = BackStack::new();
        assert_eq!(b.pop(), None);
        b.push(1);
        b.push(2);
        b.push(3);
        b.remove(2);
        assert_eq!(b.len(), 2);
        // Pushed again: it moves up instead of standing twice.
        b.push(1);
        assert_eq!(b.top(), Some(1));
        assert_eq!(b.pop(), Some(1));
        assert_eq!(b.pop(), Some(3));
        assert!(b.is_empty());
    }
}
