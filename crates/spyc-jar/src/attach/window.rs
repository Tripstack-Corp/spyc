//! The attached window's size, as the client tells its jar.
//!
//! A terminal drops or reflows what it shows when its window changes size. One
//! that goes to another size and back between two looks has lost cells, though
//! it reads as it did (#1885). Its `SIGWINCH` says that it changed, and the
//! program is then told of a change too, once the window rests.

use crate::proto::Msg;

/// What one connection has told its jar of the window.
#[derive(Clone, Copy)]
pub(super) struct Window {
    /// The size last sent, as the terminal read it: 0 on a side it was never
    /// given.
    read: (u16, u16),
    /// The same, as it was sent.
    sent: (u16, u16),
    /// The width in pixels last sent, 0 or 1.
    px_w: u16,
    /// It changed and reads as `read` again, and the program isn't told yet.
    came_back: bool,
}

impl Window {
    /// The window as a connection starts, reading as `read`.
    pub(super) const fn starting(read: (u16, u16)) -> Self {
        Self {
            read,
            sent: usable(read),
            px_w: 0,
            came_back: false,
        }
    }

    /// What tells the jar of the window as it was last sent.
    pub(super) const fn resize(self) -> Msg {
        Msg::Resize {
            rows: self.sent.0,
            cols: self.sent.1,
            px_w: self.px_w,
            px_h: 0,
        }
    }

    /// The window after a look that reads `now`, and whether the jar is to be
    /// told: of a new size at once; of one it left and came back to at the
    /// first look with no change since the last (`changed`), so a window held
    /// moving is drawn whole once, as it rests. A window squeezed to nothing is
    /// sent as it reads: its program draws for it.
    ///
    /// SPYC-TRAP(attach-window-back): the kernel signals the program only when
    /// the size it is given differs in something. The width in pixels does,
    /// which no program draws by while the height is 0; a row more or less
    /// would have every program in spyc's panes told two sizes.
    pub(super) fn looked_at(mut self, now: (u16, u16), changed: bool) -> (Self, bool) {
        let resized = now != self.read;
        let rested = self.came_back && !changed;
        if resized {
            (self.read, self.sent) = (now, now);
        } else if rested {
            self.px_w ^= 1;
        }
        self.came_back = !resized && changed;
        (self, resized || rested)
    }

    /// The window after a look whose message couldn't go: the next look tells
    /// what this one would have.
    pub(super) const fn untold(mut self, changed: bool) -> Self {
        self.came_back |= changed;
        self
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

    /// What the jar is told over `looks`, each the size read and whether the
    /// window changed since the last: rows, columns and the width in pixels.
    fn told(start: (u16, u16), looks: &[((u16, u16), bool)]) -> Vec<Option<(u16, u16, u16)>> {
        let mut window = Window::starting(start);
        looks
            .iter()
            .map(|&(now, changed)| {
                let tell;
                (window, tell) = window.looked_at(now, changed);
                let Msg::Resize {
                    rows,
                    cols,
                    px_w,
                    px_h,
                } = window.resize()
                else {
                    panic!("a resize");
                };
                assert_eq!(px_h, 0, "no program takes a size in pixels from it");
                tell.then_some((rows, cols, px_w))
            })
            .collect()
    }

    #[test]
    fn a_window_that_never_changes_is_never_told_of() {
        assert_eq!(told(A, &[(A, false); 4]), [None; 4]);
    }

    /// Told once, at its true size, each time it comes back, and each time as
    /// something the kernel takes for a change.
    #[test]
    fn a_window_back_at_its_size_is_told_of_once_it_rests() {
        assert_eq!(
            told(
                A,
                &[(A, true), (A, false), (A, false), (A, true), (A, false)]
            ),
            [None, Some((24, 80, 1)), None, None, Some((24, 80, 0))]
        );
    }

    /// A window held moving, back at one size at each look, is told of once.
    #[test]
    fn a_window_held_moving_is_told_of_once_as_it_rests() {
        let mut looks = vec![(A, true); 20];
        looks.extend([(A, false); 5]);
        let told = told(A, &looks);
        assert_eq!(told.iter().flatten().count(), 1, "{told:?}");
        assert_eq!(told[20], Some((24, 80, 1)));
    }

    /// A new size is told of at once, and once: the program draws whole for it.
    #[test]
    fn a_new_size_is_told_of_at_once() {
        assert_eq!(
            told(A, &[(B, true), (B, false), (A, true), (A, false)]),
            [Some((24, 40, 0)), None, Some((24, 80, 0)), None]
        );
        // Without its signal too, and after one that waited for its rest.
        assert_eq!(
            told(A, &[(B, false), (B, true), (A, true), (A, false)]),
            [Some((24, 40, 0)), None, Some((24, 80, 0)), None]
        );
    }

    /// A side the terminal was never given stays as it was first sent.
    #[test]
    fn a_window_with_no_size_comes_back_to_the_one_it_was_sent_as() {
        assert_eq!(
            told((0, 0), &[((0, 0), true), ((0, 0), false)]),
            [None, Some((24, 80, 1))]
        );
    }

    /// One that couldn't go is told of at the next look.
    #[test]
    fn a_change_that_couldnt_go_is_told_of_later() {
        let window = Window::starting(A).untold(true);
        assert!(window.looked_at(A, false).1);
        assert!(!Window::starting(A).untold(false).looked_at(A, false).1);
    }
}
