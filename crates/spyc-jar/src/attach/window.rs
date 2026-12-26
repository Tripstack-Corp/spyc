//! The attached window's size, as the client tells its jar.
//!
//! A terminal drops or reflows what it shows when its window changes size. One
//! that goes to another size and back between two looks has lost cells, though
//! it reads as it did (#1885). Its `SIGWINCH` says that it changed, and the
//! program is then told of a change too, once the window rests.

use std::io;

use crate::proto::Msg;

/// What one connection has told its jar of the window.
#[derive(Clone, Copy)]
pub(super) struct Window {
    /// The size last sent, as the terminal read it: 0 on a side it was never
    /// given.
    read: (u16, u16),
    /// The same, as it was sent.
    sent: (u16, u16),
    /// It changed and reads as `read` again, and the program isn't told yet.
    came_back: bool,
}

impl Window {
    /// The window as a connection starts, reading as `read`.
    pub(super) const fn starting(read: (u16, u16)) -> Self {
        Self {
            read,
            sent: usable(read),
            came_back: false,
        }
    }

    /// What tells the jar of the window's size, `px_w` pixels wide.
    const fn resize(self, px_w: u16) -> Msg {
        Msg::Resize {
            rows: self.sent.0,
            cols: self.sent.1,
            px_w,
            px_h: 0,
        }
    }

    /// What tells the jar of the window as a connection starts.
    pub(super) const fn first(self) -> Msg {
        self.resize(0)
    }

    /// Look at the window, which reads `now` and `changed` since the last
    /// look or didn't, and `send` what the jar is to be told, in one go. What
    /// can't go is told of by the next look.
    pub(super) fn look(
        &mut self,
        now: (u16, u16),
        changed: bool,
        send: impl FnOnce(&[Msg]) -> io::Result<()>,
    ) {
        let (next, tell) = self.looked_at(now, changed);
        if tell.is_empty() || send(&tell).is_ok() {
            *self = next;
        } else {
            self.came_back |= changed;
        }
    }

    /// The window after a look, and what the jar is to be told: a new size at
    /// once; one it left and came back to at the first look with no change
    /// since the last, so a window held moving is drawn whole once, as it
    /// rests. A window squeezed to nothing is sent as it reads: its program
    /// draws for it.
    ///
    /// SPYC-TRAP(attach-window-back): the kernel signals the program only when
    /// the size it is given differs in something. A width of 1 pixel does, and
    /// the 0 after it leaves nothing behind: ranger and ueberzug take 1 by 0
    /// for a size, and draw no image. A row more or less would have every
    /// program in spyc's panes told two sizes.
    fn looked_at(mut self, now: (u16, u16), changed: bool) -> (Self, Vec<Msg>) {
        let resized = now != self.read;
        let rested = self.came_back && !changed;
        self.came_back = !resized && changed;
        let tell = if resized {
            (self.read, self.sent) = (now, now);
            vec![self.resize(0)]
        } else if rested {
            vec![self.resize(1), self.resize(0)]
        } else {
            Vec::new()
        };
        (self, tell)
    }
}

/// The size an attach starts with: 24 rows or 80 columns for a side that
/// reads as 0, as a serial console's does (#1866).
const fn usable((rows, cols): (u16, u16)) -> (u16, u16) {
    (
        if rows == 0 { 24 } else { rows },
        if cols == 0 { 80 } else { cols },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: (u16, u16) = (24, 80);
    const B: (u16, u16) = (24, 40);

    /// What the jar is told at each of `looks`, each the size read and whether
    /// the window changed since the last: rows, columns and the width in
    /// pixels of each message.
    fn told(start: (u16, u16), looks: &[((u16, u16), bool)]) -> Vec<Vec<(u16, u16, u16)>> {
        let mut window = Window::starting(start);
        looks
            .iter()
            .map(|&(now, changed)| {
                let mut told = Vec::new();
                window.look(now, changed, |msgs| {
                    told.extend(msgs.iter().map(sizes));
                    Ok(())
                });
                told
            })
            .collect()
    }

    fn sizes(msg: &Msg) -> (u16, u16, u16) {
        let Msg::Resize {
            rows,
            cols,
            px_w,
            px_h,
        } = *msg
        else {
            panic!("a resize");
        };
        assert_eq!(px_h, 0, "no program takes a size in pixels from it");
        (rows, cols, px_w)
    }

    /// Two sizes the kernel takes for changes, the last with no pixels.
    const A_BACK: [(u16, u16, u16); 2] = [(24, 80, 1), (24, 80, 0)];

    #[test]
    fn a_window_that_never_changes_is_never_told_of() {
        assert_eq!(told(A, &[(A, false); 3]), [vec![], vec![], vec![]]);
    }

    /// Told once, at its true size, each time it comes back, and each time as
    /// something the kernel takes for a change that leaves no pixels behind.
    #[test]
    fn a_window_back_at_its_size_is_told_of_once_it_rests() {
        assert_eq!(
            told(
                A,
                &[(A, true), (A, false), (A, false), (A, true), (A, false)]
            ),
            [vec![], A_BACK.into(), vec![], vec![], A_BACK.into()]
        );
    }

    /// A window held moving, back at one size at each look, is told of once.
    #[test]
    fn a_window_held_moving_is_told_of_once_as_it_rests() {
        let mut looks = vec![(A, true); 20];
        looks.extend([(A, false); 5]);
        let told = told(A, &looks);
        assert_eq!(told.concat(), A_BACK, "{told:?}");
        assert_eq!(told[20], A_BACK);
    }

    /// A new size is told of at once, and once: the program draws whole for it.
    #[test]
    fn a_new_size_is_told_of_at_once() {
        let (a, b) = (vec![(24, 80, 0)], vec![(24, 40, 0)]);
        assert_eq!(
            told(A, &[(B, true), (B, false), (A, true), (A, false)]),
            [b.clone(), vec![], a.clone(), vec![]]
        );
        // Without its signal too, and after one that waited for its rest.
        assert_eq!(
            told(A, &[(B, false), (B, true), (A, true), (A, false)]),
            [b, vec![], a, vec![]]
        );
    }

    /// A side the terminal was never given stays as it was first sent.
    #[test]
    fn a_window_with_no_size_comes_back_to_the_one_it_was_sent_as() {
        assert_eq!(
            told((0, 0), &[((0, 0), true), ((0, 0), false)]),
            [vec![], A_BACK.into()]
        );
    }

    /// One that couldn't go is told of at the next look, a new size or one it
    /// came back to.
    #[test]
    fn a_change_that_couldnt_go_is_told_of_later() {
        let refused = |_: &[Msg]| Err(io::ErrorKind::BrokenPipe.into());
        for (now, before, want) in [
            (A, vec![(A, true)], A_BACK.to_vec()),
            (B, vec![], vec![(24, 40, 0)]),
        ] {
            let mut window = Window::starting(A);
            for (size, changed) in before {
                window.look(size, changed, |_| panic!("nothing to tell yet"));
            }
            window.look(now, false, refused);
            let mut told = Vec::new();
            window.look(now, false, |msgs| {
                told.extend(msgs.iter().map(sizes));
                Ok(())
            });
            assert_eq!(told, want);
            window.look(now, false, |_| panic!("told of again"));
        }
    }
}
