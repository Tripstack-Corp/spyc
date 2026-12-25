//! An archive written while a file is still being copied into it. The write
//! takes what is there of the file so far, says it wrote it, and leaves nothing
//! pending, so it is refused until the copy is done.

use super::read_back::{SPYC, a_frame_shows, pauses};
use super::read_back_saves::{ZIP, in_zip, put};
use super::*;

const POINT: &str = "copy.begun";
const TEXT: &str = "all of the file\n";

/// A spyc in the open archive, `big.txt` on its way in by `p`, or by `c` if
/// `by_c`. The copy goes on once what this returns is dropped.
fn on_its_way(dirs: &Dirs, by_c: bool) -> (Attached, spyc_jar::pause::Gate) {
    put(dirs, ZIP, &["a.txt"]);
    std::fs::write(dirs.project.join("big.txt"), TEXT).unwrap();
    let pauses = pauses(dirs, POINT);
    let env: &[(&str, &Path)] = &[
        ("SPYC_PAUSE", Path::new(POINT)),
        ("SPYC_PAUSE_DIR", &pauses),
    ];
    let spyc = Attached::start_program(dirs, Path::new(SPYC), &[], env);
    spyc.wait_drawn(&dirs.mark());
    let enter = || {
        eventually("on the archive", || dirs.context_shows(ZIP));
        spyc.type_keys(b"\r");
        eventually("the archive is entered", || dirs.context_shows("a.txt"));
    };
    eventually("on the file outside", || dirs.context_shows("big.txt"));
    if !by_c {
        spyc.type_keys(b"yyj");
        enter();
        spyc.type_keys(b"p");
        return (spyc, held_at(pauses.join(POINT)));
    }
    // An archive takes a copy once it is open.
    spyc.type_keys(b"j");
    enter();
    spyc.type_keys(b"u");
    eventually("on the archive", || dirs.context_shows(ZIP));
    spyc.type_keys(b"k");
    eventually("on the file outside", || dirs.context_shows("big.txt"));
    spyc.type_keys(format!("c{ZIP}\r").as_bytes());
    let held = held_at(pauses.join(POINT));
    spyc.type_keys(b"j");
    enter();
    (spyc, held)
}

fn a_write_waits_for_the_copy(by_c: bool) {
    let dirs = Dirs::new();
    let (mut spyc, held) = on_its_way(&dirs, by_c);
    let zip = dirs.project.join(ZIP);
    let before = spyc.text().len();
    spyc.type_keys(b":archive write\r");
    let refused = || a_frame_shows(&spyc.text(), before, "still being copied into pkg.zip");
    eventually("the write is answered", || {
        let failed = a_frame_shows(&spyc.text(), before, "NOT written");
        refused() || failed || in_zip(&zip, "big.txt").is_some()
    });
    assert_eq!(in_zip(&zip, "big.txt"), None, "a part of it is written");
    assert!(refused(), "it isn't said why: {:?}", spyc.text());
    drop(held);
    eventually("it is written", || {
        spyc.type_keys(b":archive write\r");
        let written = in_zip(&zip, "big.txt");
        assert!(
            written.as_deref().is_none_or(|text| text == TEXT),
            "a part of it is written: {written:?}"
        );
        written.is_some()
    });
    spyc.type_keys(b":q\ry");
    assert!(spyc.exit().success(), "{:?}", spyc.text());
}

#[test]
fn an_archive_isnt_written_with_a_part_of_a_file_being_put_in() {
    a_write_waits_for_the_copy(false);
}

#[test]
fn an_archive_isnt_written_while_a_file_is_copied_in() {
    a_write_waits_for_the_copy(true);
}
