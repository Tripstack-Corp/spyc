//! What changes in a folder after its names are read and before it is watched
//! (#60).

use std::time::SystemTime;

use super::meanwhile::{lists, refresh_until};
use super::*;
use crate::app::watch::WatchNote;

/// Date `dir` itself long ago, as a folder nobody touches is.
pub(super) fn settled(dir: &Path) {
    let long_ago = SystemTime::now() - Duration::from_secs(3600);
    let times = std::fs::FileTimes::new().set_modified(long_ago);
    let dir = std::fs::File::open(dir).unwrap();
    dir.set_times(times).unwrap();
}

/// A watcher that takes its time: it is asked, and says nothing yet.
pub(super) fn with_a_watcher(on: &mut Loop) {
    let (tx, _) = std::sync::mpsc::channel();
    on.ctx.watch_tx = Some(std::sync::Arc::new(tx));
    on.app.sync_watch(&mut on.ctx);
}

/// The watcher says that the folder on screen is watched now.
fn watched(on: &mut Loop) {
    let listed = vec![on.dir().to_path_buf()];
    let number = on.app.runtime.listing_refresh.watch_asked;
    let note = WatchNote::Listening { number, listed };
    on.app.runtime.watch_notes.land(note);
    on.pass();
}

/// `u` and `:cd` out of the tree watched: the walk that watches the new folder
/// takes longer than every refresh its landing asks for, and a file is made in
/// it meanwhile.
#[test]
fn a_file_made_before_its_folder_is_watched_is_listed() {
    for keys in ["u", ":cd ../other\n"] {
        with_loop(|on| {
            let target = match keys {
                "u" => on.here.parent().unwrap().to_path_buf(),
                _ => on.other(),
            };
            settled(&target);
            with_a_watcher(on);
            let start = on.ctx.last_refresh;
            on.keys(keys);
            on.land();
            assert_eq!(on.dir(), target, "premise");
            on.app.sync_watch(&mut on.ctx);
            refresh_until(on, start, 0..5, |_| false);

            std::fs::write(target.join("0late.txt"), "").unwrap();
            watched(on);
            refresh_until(on, start, 5..15, |on| lists(on, "0late"));
            assert!(lists(on, "0late"), "{keys:?}");
        });
    }
}

/// A folder nothing changed in is read once, however large it is.
#[test]
fn a_folder_that_did_not_change_is_read_once() {
    with_loop(|on| {
        let other = on.other();
        settled(&other);
        let reads = ReadWatch::counting(&other);
        with_a_watcher(on);
        let start = on.ctx.last_refresh;
        on.keys(":cd ../other\n");
        on.land();
        on.app.sync_watch(&mut on.ctx);
        watched(on);
        refresh_until(on, start, 0..5, |_| false);
        assert_eq!(on.dir(), other, "premise");
        assert_eq!(reads.reads(), 1);
    });
}

/// `^L` looks at the disk: a file whose event was lost is listed.
#[test]
fn ctrl_l_lists_a_file_that_went_unheard() {
    with_loop(|on| {
        std::fs::write(on.here.join("0late.txt"), "").unwrap();
        let start = on.ctx.last_refresh;
        on.ctrl('l');
        refresh_until(on, start, 0..5, |on| lists(on, "0late"));
        assert!(lists(on, "0late"));
    });
}
