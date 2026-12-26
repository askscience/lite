//! A bounded queue between two threads without locks: one side pushes, the
//! other pops, neither ever waits. How the audio thread gets its orders and
//! gives back what it no longer needs.

use std::cell::UnsafeCell;
use std::mem::MaybeUninit;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

struct Ring<T> {
    slots: Box<[UnsafeCell<MaybeUninit<T>>]>,
    /// Next slot to pop, next slot to push; both only grow.
    head: AtomicUsize,
    tail: AtomicUsize,
}

// SAFETY: a slot is written by the producer before `tail` moves past it
// (Release) and read by the consumer only after it saw that (Acquire), and
// the other way round for `head`; so no slot is ever touched by both.
unsafe impl<T: Send> Send for Ring<T> {}
unsafe impl<T: Send> Sync for Ring<T> {}

impl<T> Drop for Ring<T> {
    fn drop(&mut self) {
        let (mut h, t) = (*self.head.get_mut(), *self.tail.get_mut());
        while h != t {
            let i = h % self.slots.len();
            // SAFETY: slots between head and tail hold values nobody took.
            unsafe { self.slots[i].get_mut().assume_init_drop() };
            h = h.wrapping_add(1);
        }
    }
}

pub struct Producer<T>(Arc<Ring<T>>);
pub struct Consumer<T>(Arc<Ring<T>>);

/// A queue of at most `cap` (a power of two) values.
pub fn ring<T>(cap: usize) -> (Producer<T>, Consumer<T>) {
    assert!(cap.is_power_of_two());
    let slots = (0..cap).map(|_| UnsafeCell::new(MaybeUninit::uninit())).collect();
    let r = Arc::new(Ring { slots, head: AtomicUsize::new(0), tail: AtomicUsize::new(0) });
    (Producer(r.clone()), Consumer(r))
}

impl<T> Producer<T> {
    /// Gives the value back when the queue is full.
    pub fn push(&mut self, v: T) -> Result<(), T> {
        let r = &*self.0;
        let t = r.tail.load(Ordering::Relaxed);
        if t.wrapping_sub(r.head.load(Ordering::Acquire)) == r.slots.len() {
            return Err(v);
        }
        // SAFETY: the slot is free (checked above) and only we push.
        unsafe { (*r.slots[t % r.slots.len()].get()).write(v) };
        r.tail.store(t.wrapping_add(1), Ordering::Release);
        Ok(())
    }
}

impl<T> Consumer<T> {
    pub fn pop(&mut self) -> Option<T> {
        let r = &*self.0;
        let h = r.head.load(Ordering::Relaxed);
        if h == r.tail.load(Ordering::Acquire) {
            return None;
        }
        // SAFETY: the slot was filled (checked above) and only we pop.
        let v = unsafe { (*r.slots[h % r.slots.len()].get()).assume_init_read() };
        r.head.store(h.wrapping_add(1), Ordering::Release);
        Some(v)
    }

    pub fn len(&self) -> usize {
        self.0.tail.load(Ordering::Acquire).wrapping_sub(self.0.head.load(Ordering::Relaxed))
    }

    pub fn is_empty(&self) -> bool {
        self.0.head.load(Ordering::Relaxed) == self.0.tail.load(Ordering::Acquire)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_cross_threads_in_order_and_none_is_lost() {
        let (mut p, mut c) = ring::<Box<usize>>(64);
        let n = 20_000;
        let t = std::thread::spawn(move || {
            for i in 0..n {
                let mut v = Box::new(i);
                while let Err(back) = p.push(v) {
                    v = back;
                    std::thread::yield_now();
                }
            }
        });
        let mut want = 0;
        while want < n {
            match c.pop() {
                Some(v) => {
                    assert_eq!(*v, want);
                    want += 1;
                }
                None => std::thread::yield_now(),
            }
        }
        t.join().unwrap();
        assert!(c.pop().is_none() && c.is_empty());
    }

    #[test]
    fn a_full_queue_gives_the_value_back_and_frees_the_rest() {
        let v = Arc::new(());
        let (mut p, c) = ring(2);
        assert!(p.push(v.clone()).is_ok() && p.push(v.clone()).is_ok());
        assert!(p.push(v.clone()).is_err());
        assert_eq!(Arc::strong_count(&v), 3);
        drop((p, c));
        assert_eq!(Arc::strong_count(&v), 1);
    }
}
