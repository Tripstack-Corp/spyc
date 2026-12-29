//! The folders the user enters are written to `frecency.json` off the loop
//! (#2704), and each is in the file by the time spyc ends or hands its session
//! to another spyc.

use std::path::Path;

use super::*;
use crate::fs::atomic::steps_of;

/// An app beside the folders `one` and `two`, with a state directory of its
/// own.
fn with_folders(body: impl FnOnce(&mut App, [&Path; 2])) {
    let tmp = super::jar_start::short_dir();
    let root = std::fs::canonicalize(tmp.path()).unwrap();
    let folders = ["one", "two"].map(|name| root.join("here").join(name));
    for folder in &folders {
        std::fs::create_dir_all(folder).unwrap();
    }
    crate::state::with_state_root(&root.join("state"), || {
        let mut app = App::test_app_in_jars(root.join("here"), &tmp);
        body(&mut app, [&folders[0], &folders[1]]);
    });
}

/// A disk that is slow to take the list holds up no key, and `J` offers the
/// folder at once.
#[test]
fn entering_a_folder_writes_nothing_on_the_loop() {
    with_folders(|app, [one, _]| {
        let on_the_loop = steps_of(|| app.state.chdir(one).unwrap());
        assert_eq!(app.state.frecency.search("one"), [one]);
        assert_eq!(on_the_loop, [], "the loop itself wrote the list");
    });
}
