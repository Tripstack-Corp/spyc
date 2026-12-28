//! #2771: the real program asks before a copy or a move replaces a file, once for the
//! whole of it, and a way out with the question up is a no.

use crate::read_back::{SPYC, a_frame_shows, wait_shown};
use crate::*;

const ASKS: &str = "2 files there would be replaced";

/// Whether to type at this look of `eventually`'s: at the first, and every second and a half
/// after it. The question leaves keys out until none has come for a while.
fn now_and_again() -> impl FnMut() -> bool {
    let mut looks = 0_u32;
    move || {
        looks += 1;
        looks % 32 == 1
    }
}

/// `y` to a copy or a move that asks whether to replace what is there.
pub fn agree_to_replace(spyc: &Attached) {
    const ASKS: &str = "there would be replaced [y/N]";
    wait_shown(spyc, "it asks", ASKS);
    let mut types = now_and_again();
    eventually("it is answered", || {
        let text = spyc.text();
        let last_frame = text.rfind("\x1b[?2026l").expect("a frame");
        let asks = a_frame_shows(&text, last_frame, ASKS);
        if asks && types() {
            spyc.type_keys(b"y");
        }
        !asks
    });
}

/// `notes` in the project, and one in its `to` with two of its files.
fn project() -> (Dirs, PathBuf) {
    let dirs = Dirs::new();
    let to = dirs.project.join("to");
    for (notes, text) in [
        (dirs.project.join("notes"), "new"),
        (to.join("notes"), "old"),
    ] {
        std::fs::create_dir_all(notes.join("deep")).unwrap();
        for at in ["a.txt", "deep/b.txt"] {
            std::fs::write(notes.join(at), text).unwrap();
        }
    }
    (dirs, to)
}

/// `keys` typed on `notes`, the first row, up to the question.
fn asked(dirs: &Dirs, keys: &[u8]) -> Attached {
    let spyc = Attached::start_program(dirs, Path::new(SPYC), &[], &[]);
    spyc.wait_drawn(&dirs.mark());
    spyc.type_keys(keys);
    wait_shown(&spyc, "it asks", ASKS);
    spyc
}

fn texts(to: &Path) -> Vec<String> {
    let read = |at| std::fs::read_to_string(to.join("notes").join(at)).unwrap();
    vec![read("a.txt"), read("deep/b.txt")]
}

/// The `y` typed ahead is no answer, whether the list took it for a chord's first key or the
/// question was up. Nor is the next, which comes too soon after it. One typed later is.
#[test]
fn a_copy_asks_before_it_replaces() {
    let (dirs, to) = project();
    let mut spyc = asked(&dirs, b"cto\ry");
    let from = spyc.text().len();
    spyc.type_keys(b"y");
    assert_eq!(texts(&to), ["old", "old"]);
    // A key every second and a half. One of them may come as the copy ends.
    let mut looks = 0_u32;
    eventually("the copy is done", || {
        looks += 1;
        let done = a_frame_shows(&spyc.text(), from, "copied 1 item");
        if !done && looks.is_multiple_of(32) {
            spyc.type_keys(b"y");
        }
        done
    });
    assert_eq!(texts(&to), ["new", "new"]);
    // `F12` is no key of spyc's: it ends the chord such a key began.
    spyc.type_keys(b"\x1b[24~");
    spyc.quit_spyc();
}

#[test]
fn every_way_out_at_the_question_is_a_no() {
    // `Esc`, `^d`, which hands the session to a jar, and `:q`, which quits.
    for keys in [&b"\x1b"[..], b"\x04", b":q\r"] {
        let (dirs, to) = project();
        let _sessions = EndSessions(&dirs);
        let mut spyc = asked(&dirs, b"cto\r");
        let from = spyc.text().len();
        let mut types = now_and_again();
        eventually("it is answered", || {
            let done = a_frame_shows(&spyc.text(), from, "nothing copied")
                || spyc.child.try_wait().unwrap().is_some();
            if !done && types() {
                spyc.type_keys(keys);
            }
            done
        });
        assert_eq!(texts(&to), ["old", "old"], "{keys:?}");
        spyc.quit_spyc();
    }
}

/// The terminal closes with the question up.
#[test]
fn a_spyc_that_ends_at_the_question_replaces_nothing() {
    let (dirs, to) = project();
    let mut spyc = asked(&dirs, b"cto\r");
    send_signal(
        spyc.child.process_id().expect("its pid"),
        rustix::process::Signal::HUP,
    );
    let _ = spyc.exit();
    assert_eq!(texts(&to), ["old", "old"]);
}
