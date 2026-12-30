//! What a pane holds, in the order it came.

use std::collections::VecDeque;

use super::send::Held;

#[derive(Default)]
pub struct HeldQueue {
    held: VecDeque<Held>,
}

#[cfg(test)]
thread_local! {
    /// How many of what is held were looked at, for a test of what a key costs.
    pub static LOOKED_AT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn look() {
    #[cfg(test)]
    LOOKED_AT.with(|n| n.set(n.get() + 1));
}

impl HeldQueue {
    pub(super) fn is_empty(&self) -> bool {
        self.held.is_empty()
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.held.len()
    }

    pub(super) fn front(&self) -> Option<&Held> {
        self.held.front()
    }

    pub(super) fn push_back(&mut self, held: Held) {
        self.held.push_back(held);
    }

    pub(super) fn push_front(&mut self, held: Held) {
        self.held.push_front(held);
    }

    pub(super) fn pop_front(&mut self) -> Option<Held> {
        self.held.pop_front()
    }

    pub(super) fn truncate(&mut self, len: usize) {
        self.held.truncate(len);
    }

    /// Hold `later` behind all this holds.
    pub(super) fn append(&mut self, later: Self) {
        self.held.extend(later.held);
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = &Held> {
        self.held.iter().inspect(|_| look())
    }

    pub(super) fn iter_mut(&mut self) -> impl Iterator<Item = &mut Held> {
        self.held.iter_mut().inspect(|_| look())
    }
}
