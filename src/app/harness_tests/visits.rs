//! The folders the user enters are written to `frecency.json` off the loop
//! (#2704), and each is in the file by the time spyc ends or hands its session
//! to another spyc.

use std::path::Path;

use super::*;
use crate::fs::atomic::steps_of;
use crate::handover_fault::Point;
use crate::state::Frecency;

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

/// Whether `folder` is in the list another spyc would read now.
fn written(folder: &Path) -> bool {
    !Frecency::load()
        .search(&folder.to_string_lossy())
        .is_empty()
}

/// A write of the list under way, which ends when the test sends its end.
fn begun(app: &App) -> crate::fs::WakingSender<std::io::Result<()>> {
    let writes = &app.runtime.visits.landed;
    writes.sender_awaited(app.loop_waker(Wake::Visits))
}

/// One write is under way at a time, and a folder entered meanwhile is written
/// once that one has landed, whose wake asks for it.
#[test]
fn a_folder_entered_during_a_slow_write_is_written_after_it() {
    with_folders(|app, [one, two]| {
        let slow = begun(app);
        app.state.chdir(one).unwrap();
        app.settle_visits();
        app.state.chdir(two).unwrap();
        app.settle_visits();
        let out = app.runtime.visits.landed.awaited();
        assert_eq!(out, 1, "two writes at once");
        assert_eq!(app.state.frecency.search("two"), [two], "`J` waits for it");
        let (wake, woken) = std::sync::mpsc::channel();
        app.runtime.pane_wake_tx = Some(wake);
        slow.send(Ok(())).unwrap();
        let on_the_loop = steps_of(|| app.settle_visits());
        assert_eq!(on_the_loop, [], "the loop itself wrote the list");
        woken.recv().expect("its landing wakes the loop");
        app.settle_visits();
        assert!(written(one) && written(two));
        assert!(!app.runtime.visits.under_way(), "nothing was entered since");
        app.settle_visits();
        assert!(!app.runtime.visits.under_way(), "it writes with no cause");
        assert!(woken.try_recv().is_err(), "it wakes with no cause");
    });
}

/// Each way out, and each handover before the session is saved for the spyc
/// that takes it, has the folder entered last in the file, though a write
/// before it is still under way.
#[test]
fn no_way_out_leaves_a_folder_unwritten() {
    type Way = (&'static str, fn(&mut App));
    let ways: [Way; 3] = [
        ("a quit", App::run_teardown),
        ("a closed terminal", |app| {
            let gone = crate::app::proc::lost_on_write(anyhow::anyhow!("gone"));
            app.end_loop(&Err(gone));
        }),
        ("a handover's save", |app| {
            app.save_released(Point::DetachSaved).expect("a save");
        }),
    ];
    for (way, ends) in ways {
        with_folders(|app, [one, two]| {
            app.state.session_id = Some(1);
            app.state.chdir(one).unwrap();
            app.settle_visits();
            app.state.chdir(two).unwrap();
            ends(app);
            assert!(written(one) && written(two), "{way} lost a folder");
        });
    }
}

/// A folder entered once the session is saved for the spyc that takes it, as
/// while that one's jar starts, is written before this one ends.
#[test]
fn a_folder_entered_after_a_handovers_save_is_written_as_it_ends() {
    with_folders(|app, [one, two]| {
        app.state.session_id = Some(1);
        let saved = app.save_released(Point::DetachSaved).expect("a save");
        app.state.chdir(one).unwrap();
        app.settle_visits();
        app.state.chdir(two).unwrap();
        let handover = crate::app::detach::Handover {
            name: "one".to_string(),
            in_place: false,
            exe: "spyc".into(),
            saved,
            taken: None,
        };
        app.hand_over(&handover).unwrap();
        assert!(written(one) && written(two));
    });
}

/// A list that couldn't be written, as on a full disk, isn't tried again and
/// again, and is written on the way out if it can be by then.
#[test]
fn a_list_that_could_not_be_written_is_written_on_the_way_out() {
    with_folders(|app, [one, _]| {
        let file = Frecency::disk_path().unwrap();
        std::fs::create_dir_all(&file).unwrap();
        app.state.chdir(one).unwrap();
        app.settle_visits();
        app.finish_visits();
        app.settle_visits();
        assert!(!app.runtime.visits.under_way(), "it tries again at once");
        std::fs::remove_dir(&file).unwrap();
        app.finish_visits();
        assert!(written(one));
    });
}

/// #2704: a crash's end gives up a write that the disk never finishes.
#[test]
fn a_crash_gives_up_a_write_that_never_lands() {
    with_folders(|app, [one, _]| {
        let never = begun(app);
        app.state.chdir(one).unwrap();
        app.finish_visits_within(std::time::Duration::from_millis(50));
        assert!(app.runtime.visits.under_way(), "it was told of an end");
        drop(never);
    });
}

/// Two spycs that write the list at once leave one of the two, whole, and
/// nothing beside it.
#[test]
fn two_lists_written_at_once_leave_one_whole() {
    with_folders(|_, folders| {
        let path = Frecency::disk_path().unwrap();
        let lists = folders.map(|folder| {
            let mut list = Frecency::default();
            for n in 0..200 {
                list.record(&folder.join(n.to_string()));
            }
            list
        });
        lists[0].save(&path).unwrap();
        std::thread::scope(|spycs| {
            let writers = lists.each_ref().map(|list| {
                let path = &path;
                spycs.spawn(move || (0..100).for_each(|_| list.save(path).unwrap()))
            });
            while writers.iter().any(|one| !one.is_finished()) {
                let read = Frecency::load();
                let of = folders.map(|f| read.search(&format!("{}/", f.display())).len());
                assert!(of == [200, 0] || of == [0, 200], "half a list: {of:?}");
            }
        });
        let left = std::fs::read_dir(path.parent().unwrap()).unwrap();
        let lists = left.filter(|e| {
            let name = e.as_ref().unwrap().file_name();
            name.to_string_lossy().contains("frecency")
        });
        assert_eq!(lists.count(), 1, "a part is left beside it");
    });
}
