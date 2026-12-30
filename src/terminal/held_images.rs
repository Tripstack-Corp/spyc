//! The images the terminal holds for spyc. Kitty's protocol (Ghostty's too) has
//! the terminal keep an image by its id, so that its data goes once, until it is
//! told to delete it. Each of its screens keeps its own: spyc's are deleted
//! before it leaves the alternate one, or gives it to a program.
//!
//! An image it may have lost is sent again but stays on the list, since it may
//! as well be there still.

use std::cell::Cell;

use super::named;

#[derive(Clone, Copy)]
struct Held {
    id: u32,
    /// The terminal may have lost it.
    doubtful: bool,
}

thread_local! {
    /// The one thread that draws, and that gives the terminal back, a panic's
    /// hook on it included, has the list.
    static HELD: Cell<Vec<Held>> = const { Cell::new(Vec::new()) };
}

fn with<T>(f: impl FnOnce(&mut Vec<Held>) -> T) -> T {
    let mut held = HELD.take();
    let said = f(&mut held);
    HELD.set(held);
    said
}

/// The terminal was sent the data of the image `id`.
pub fn sent(id: u32) {
    with(|held| {
        held.retain(|image| image.id != id);
        held.push(Held {
            id,
            doubtful: false,
        });
    });
}

/// Whether the terminal has the image `id`, as far as spyc can know.
pub fn has(id: u32) -> bool {
    with(|held| held.iter().any(|image| image.id == id && !image.doubtful))
}

/// The terminal may have lost its images: it was reset, say, or another program
/// had it.
pub fn may_be_lost() {
    with(|held| held.iter_mut().for_each(|image| image.doubtful = true));
}

/// The screen was cleared, which not every terminal's images outlast.
pub fn screen_was_cleared() {
    if !named::keeps_images_over_a_clear() {
        may_be_lost();
    }
}

/// Another terminal is in the last one's place.
pub fn another_terminal() {
    HELD.set(Vec::new());
}

/// What has the terminal delete each image that `stays` doesn't want.
pub fn delete_unless(stays: impl Fn(u32) -> bool) -> String {
    let gone: Vec<Held> = with(|held| held.extract_if(.., |image| !stays(image.id)).collect());
    let in_tmux = !gone.is_empty() && named::images_in_tmux();
    gone.iter().map(|image| delete(image.id, in_tmux)).collect()
}

/// What has the terminal delete them all.
pub fn delete_all() -> String {
    delete_unless(|_| false)
}

/// `d=I` frees the image's data, where `d=i` only takes it off the screen.
fn delete(id: u32, in_tmux: bool) -> String {
    let command = format!("\x1b_Ga=d,d=I,i={id},q=2\x1b\\");
    if in_tmux {
        format!("\x1bPtmux;{}\x1b\\", command.replace('\x1b', "\x1b\x1b"))
    } else {
        command
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_image_that_may_be_lost_is_sent_again_and_still_deleted() {
        another_terminal();
        // As the terminal the tests are run from has it.
        let in_tmux = named::images_in_tmux();
        sent(7);
        sent(8);
        assert!(has(7) && has(8) && !has(9));
        may_be_lost();
        assert!(!has(7) && !has(8));
        sent(7);
        assert!(has(7));
        assert_eq!(delete_unless(|id| id == 7), delete(8, in_tmux));
        assert_eq!(delete_all(), delete(7, in_tmux));
        assert_eq!(delete_all(), "");
    }

    #[test]
    fn a_delete_goes_through_tmux_to_the_terminal_outside_it() {
        assert_eq!(delete(7, false), "\x1b_Ga=d,d=I,i=7,q=2\x1b\\");
        assert_eq!(
            delete(7, true),
            "\x1bPtmux;\x1b\x1b_Ga=d,d=I,i=7,q=2\x1b\x1b\\\x1b\\"
        );
    }

    /// Whatever gives the terminal back deletes the images first: on the screen
    /// after spyc's nothing would.
    #[test]
    fn every_way_the_terminal_is_given_away_deletes_the_images() {
        let terminal = crate::guard_support::production_half(include_str!("../terminal.rs"));
        let taken = crate::guard_support::production_half(include_str!("taken.rs"));
        for (from, f, before) in [
            (
                &terminal,
                "pub fn restore_screen(",
                "terminal_restore_seq()",
            ),
            (
                &terminal,
                "pub fn restore_on_panic(",
                "terminal_restore_seq()",
            ),
            (&terminal, "pub fn detach_reset(", "terminal_restore_seq()"),
            (&terminal, "pub fn suspend_tui(", "Clear(ClearType::All)"),
            (&taken, "pub fn leave(", "terminal_restore_seq()"),
        ] {
            let body = from.split_once(f).unwrap_or_else(|| panic!("{f} exists")).1;
            let body = body.split_once("\n\u{7d}\n").expect("its body ends").0;
            let deletes = body.find("held_images::delete_all()");
            let deletes = deletes.unwrap_or_else(|| panic!("{f} deletes no image"));
            let leaves = body.find(before).expect("it leaves the screen");
            assert!(deletes < leaves, "{f} deletes them too late");
        }
    }
}
