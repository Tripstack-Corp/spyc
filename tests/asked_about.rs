#![cfg(unix)]
//! #2702: `dd` and `R` in the real spyc remove what they asked about, and nothing that
//! came to its path between the question and the answer.
// Helpers outside `#[test]` fns, where `.config/clippy.toml`'s test allowance stops.
#![allow(clippy::unwrap_used)]

use std::path::Path;

#[path = "../src/fork_lock.rs"]
mod fork_lock;
#[path = "common/own_spyc.rs"]
mod own_spyc;
#[path = "../src/patience.rs"]
mod patience;
#[path = "../src/running.rs"]
mod running;
#[path = "common/screen.rs"]
mod screen;
#[path = "../src/test_jars.rs"]
mod test_jars;
use own_spyc::Spyc;

/// Answer `keys`' question about `notes.txt` with a `y`, after `meanwhile`. What spyc says.
fn answered(keys: &str, meanwhile: impl Fn(&Path)) -> (Spyc, String) {
    let spyc = Spyc::started();
    spyc.types(keys);
    spyc.until_shown("remove 1 file(s)?");
    meanwhile(&spyc.home.join("p/notes.txt"));
    spyc.types("y");
    spyc.until("the removal's end", |s| {
        let shown = s.screen();
        shown.contains("NOT removed") || shown.contains("removed 1 item(s)")
    });
    let shown = spyc.screen();
    (spyc, shown)
}

/// The file is kept beside, so that no disk gives its number again.
fn moved_aside(at: &Path) {
    std::fs::rename(at, at.with_file_name("kept.txt")).unwrap();
}

#[test]
fn a_folder_that_came_to_the_files_path_is_not_removed() {
    for keys in ["dd", "R"] {
        let (spyc, shown) = answered(keys, |at| {
            moved_aside(at);
            std::fs::create_dir(at).unwrap();
            std::fs::write(at.join("work.txt"), "work").unwrap();
        });
        assert_eq!(
            spyc.file("p/notes.txt/work.txt"),
            "work",
            "{keys}:\n{shown}"
        );
        assert!(shown.contains("a folder is there now"), "{keys}:\n{shown}");
    }
}

#[test]
fn another_file_that_came_to_the_path_is_not_removed() {
    let (spyc, shown) = answered("dd", |at| {
        moved_aside(at);
        std::fs::write(at, "another").unwrap();
    });
    assert_eq!(spyc.file("p/notes.txt"), "another", "{shown}");
    assert!(shown.contains("another file is there now"), "{shown}");
    // What is there now is on the list by then, and the same keys are for that.
    spyc.types("dd");
    spyc.until_shown("remove 1 file(s)?");
    spyc.types("y");
    spyc.until_shown("removed 1 item(s)");
    assert!(!spyc.home.join("p/notes.txt").exists());
}

/// One written to in place is the file that was asked about.
#[test]
fn a_file_written_to_since_the_question_is_removed() {
    let (spyc, shown) = answered("dd", |at| std::fs::write(at, "more").unwrap());
    assert!(!spyc.home.join("p/notes.txt").exists(), "{shown}");
}
