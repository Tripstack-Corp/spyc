//! With no thread to be had for its work, an archive is as it was: it can be
//! opened, read and written once there is one (#2688).

use super::replaced::{NAMES, OPENED, entered, opened, packed};
use super::resaved::{badge, text};
use super::*;
use crate::app::archive_ops::MaterializeThen;
use crate::app::file_ops::PagerDest;
use crate::app::landing::tests::with_no_threads;

const NONE: &str = "no thread could be started for it";
const SAVED: &str = "saved by an agent\n";

/// Run the archive op in `effects` with no thread to be had, land what came
/// of it and return what that asks for.
fn refused(app: &mut App, effects: Vec<Effect>) -> Vec<Effect> {
    let mut ops = effects.into_iter();
    let (Some(Effect::Archive(op)), None) = (ops.next(), ops.next()) else {
        panic!("not one archive op: {:?}", app.flash_text());
    };
    with_no_threads(|| app.spawn_archive_op(op));
    app.apply_archive_outcomes().1
}

fn assert_said(app: &App, how: &str) {
    let said = app.flash_text().unwrap_or_default();
    assert!(said.contains(NONE), "{how}: {said:?}");
}

#[test]
fn an_archive_not_read_for_want_of_a_thread_opens_later() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(tmp.path()).unwrap();
    crate::state::with_state_root(&dir.join("state"), || {
        for name in NAMES {
            let archive = dir.join(name);
            std::fs::write(&archive, packed(name, OPENED)).unwrap();
            let mut app = App::test_app(dir.clone());
            let fx = app.request_mount(&archive, false);
            let fx = refused(&mut app, fx);
            assert!(fx.is_empty(), "{name}: {fx:?}");
            assert_said(&app, name);
            assert!(app.state.mounts.is_empty(), "{name}");
            let fx = app.request_mount(&archive, false);
            settle(&mut app, fx);
            assert!(app.state.mounts.get(&archive).is_some(), "{name}");
        }
    });
}

#[test]
fn a_member_not_read_for_want_of_a_thread_is_read_later() {
    entered("pkg.zip", false, |app, archive, _| {
        let then = MaterializeThen::OpenPager(PagerDest::Overlay { scroll: None });
        let fx = app.open_member(&archive.join("a.txt"), then);
        let fx = refused(app, fx);
        assert!(fx.is_empty(), "{fx:?}");
        assert_said(app, "a member");
        opened(app, archive, "a.txt");
        assert_eq!(text(app, archive, "a.txt"), "original a\n");
    });
}

#[test]
fn a_write_not_made_for_want_of_a_thread_is_made_later() {
    for name in NAMES {
        entered(name, false, |app, archive, _| {
            std::fs::write(opened(app, archive, "a.txt"), SAVED).unwrap();
            app.scan_archive_edits();
            let fx = app.cmd_archive("write");
            let fx = refused(app, fx);
            assert!(fx.is_empty(), "{name}: {fx:?}");
            assert_said(app, name);
            assert_eq!(badge(app, archive), "~1", "{name}");
            let fx = app.cmd_archive("write");
            settle(app, fx);
            assert_eq!(badge(app, archive), "", "{name}: {:?}", app.flash_text());
            assert_eq!(text(app, archive, "a.txt"), SAVED, "{name}");
        });
    }
}

/// The read that follows a write. What an agent saved since the write is
/// pending once the archive is open again.
#[test]
fn an_archive_not_read_again_for_want_of_a_thread_keeps_what_was_saved() {
    for name in NAMES {
        entered(name, false, |app, archive, _| {
            std::fs::write(opened(app, archive, "a.txt"), "changed\n").unwrap();
            let late = opened(app, archive, "b.txt");
            app.scan_archive_edits();
            let fx = app.cmd_archive("write");
            let [Effect::Archive(op)] = &fx[..] else {
                panic!("{name}: not one write: {fx:?}");
            };
            assert!(matches!(op, ArchiveOp::Write { .. }), "{name}: {op:?}");
            let Some(Effect::Archive(op)) = fx.into_iter().next() else {
                unreachable!("just matched");
            };
            app.file_archive_outcome(run_archive_op(op));
            let (_, fx) = app.apply_archive_outcomes();
            std::fs::write(late, SAVED).unwrap();
            let fx = refused(app, fx);
            assert!(fx.is_empty(), "{name}: {fx:?}");
            assert_said(app, name);
            assert!(app.state.mounts.is_empty(), "{name}: premise");
            let fx = app.request_mount(archive, false);
            settle(app, fx);
            opened(app, archive, "a.txt");
            opened(app, archive, "b.txt");
            assert_eq!(text(app, archive, "a.txt"), "changed\n", "{name}");
            assert_eq!(text(app, archive, "b.txt"), SAVED, "{name}");
            let mount = app.state.mounts.get(archive).expect("mounted");
            assert!(mount.journal.is_replaced("b.txt"), "{name}: not pending");
        });
    }
}
