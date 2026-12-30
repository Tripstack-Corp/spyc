//! The one change of the tabs' order: whatever moves a tab does it through
//! [`PaneTabs::move_tab`].

use super::PaneTabs;

/// A tab moved from one index to another, the ones between shifting along.
/// Whatever keeps a tab's index follows it with [`Self::follow`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TabMove {
    from: usize,
    to: usize,
}

impl TabMove {
    /// Where the tab that was at `index` is now.
    pub const fn follow(self, index: usize) -> usize {
        if index == self.from {
            self.to
        } else if self.from < index && index <= self.to {
            index - 1
        } else if self.to <= index && index < self.from {
            index + 1
        } else {
            index
        }
    }
}

impl PaneTabs {
    /// Move the tab at `from` to `to`, the same tab in view and the same one to
    /// go back to. `None`, moving nothing, when it is there or either is past
    /// the last tab.
    pub fn move_tab(&mut self, from: usize, to: usize) -> Option<TabMove> {
        if from == to || from.max(to) >= self.tabs.len() {
            return None;
        }
        if from < to {
            self.tabs[from..=to].rotate_left(1);
        } else {
            self.tabs[to..=from].rotate_right(1);
        }
        let moved = TabMove { from, to };
        self.active = moved.follow(self.active);
        self.last_active = self.last_active.map(|index| moved.follow(index));
        Some(moved)
    }
}

#[cfg(test)]
mod tests {
    use super::TabMove;

    /// `follow` says where a list moved the same way has each item.
    #[test]
    fn every_index_follows_the_move() {
        for len in 1..6 {
            for from in 0..len {
                for to in 0..len {
                    let mut now: Vec<usize> = (0..len).collect();
                    let item = now.remove(from);
                    now.insert(to, item);
                    for index in 0..len {
                        let at = TabMove { from, to }.follow(index);
                        assert_eq!(now[at], index, "{from} to {to} of {len}: {now:?}");
                    }
                }
            }
        }
    }
}
