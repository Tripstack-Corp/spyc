//! What a crash would otherwise lose: each change to what a session's file
//! holds is one the autosave sees (#2495), and a save under way as the
//! terminal closes is waited for (#2534).

use std::time::Duration;

use super::jar_start::short_dir;
use super::*;

const ID: u64 = 2495;

/// An app with a tab, session [`ID`], going by `BASIL`, in a state directory
/// of its own.
fn with_a_tab(body: impl FnOnce(&mut App, &std::path::Path)) {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        app.state.session_id = Some(ID);
        app.state.session_name = Some("BASIL".into());
        app.open_landed_tab_in("cat", &dir);
        body(&mut app, &dir);
    });
}

/// The loop's autosave: a change seen, then its debounce run out.
fn settle(app: &mut App, ctx: &mut RunCtx) {
    let at = app.view.started_at;
    app.settle_autosave(at, ctx);
    app.settle_autosave(at + Duration::from_secs(3), ctx);
}

/// The session on disk.
fn saved() -> crate::state::sessions::Manifest {
    (crate::state::sessions::load_manifests().into_iter())
        .find(|m| m.id == ID)
        .expect("a save")
}

/// #2495: `:name` alone is a change to save, so `spyc -r` after a crash
/// finds the session by its new name.
#[test]
fn a_new_name_alone_is_saved() {
    with_a_tab(|app, _| {
        let mut ctx = RunCtx::for_test();
        settle(app, &mut ctx);
        app.finish_autosave();
        assert_eq!(saved().name, "BASIL", "premise: saved before the rename");
        app.name_session("SUMAC".into());
        settle(app, &mut ctx);
        app.finish_autosave();
        assert_eq!(saved().name, "SUMAC", "{:?}", app.flash_text());
    });
}

type Change = fn(&mut App, &std::path::Path);

fn active_tab(app: &mut App) -> &mut crate::pane::tabs::TabEntry {
    let tabs = app.runtime.project_mut().pane_tabs.as_mut();
    &mut tabs.expect("the tab").tabs_mut()[0]
}

/// Each of these is in the session's file, and changes with no other change
/// beside it.
const CHANGES: [(&str, Change); 5] = [
    ("the session's name", |app, _| {
        app.state.session_name = Some("SUMAC".into());
    }),
    ("a tab's label", |app, _| {
        active_tab(app).info.relabel("renamed");
    }),
    ("the previewed file", |app, dir| {
        app.view
            .project_mut()
            .right_pager
            .as_mut()
            .expect("a preview")
            .source_path = Some(dir.join("another"));
    }),
    ("the project's name", |app, dir| {
        app.state.active_project_mut().config.project =
            Some(crate::config::project_file::ProjectFile {
                path: dir.join("renamed.toml"),
                label: "renamed".into(),
            });
    }),
    ("that a tab's program has ended", |app, _| {
        let pane = &mut active_tab(app).pane;
        pane.host.shutdown(Duration::from_secs(10));
        assert!(pane.is_closed(), "premise: its end was seen");
    }),
];

/// #2495: the autosave sees each change to what the file holds.
#[test]
fn each_change_to_what_the_file_holds_moves_the_fingerprint() {
    let mut unseen = Vec::new();
    for (what, change) in CHANGES {
        with_a_tab(|app, dir| {
            app.state.active_project_mut().vsplit = Some(state::VSplit {
                width_pct: 50,
                mode: state::VsplitMode::TopOnly,
                focus: state::Side::Left,
            });
            let mut preview = PagerView::new_plain("preview", Vec::new());
            preview.source_path = Some(dir.join("one"));
            app.view.project_mut().right_pager = Some(preview);
            let text = |app: &mut App| {
                let mut json = serde_json::to_value(app.build_manifest()).unwrap();
                json["epoch_secs"] = 0.into();
                json["saved_at"] = "".into();
                json.to_string()
            };
            let (before, held) = (app.session_fingerprint(), text(app));
            change(app, dir);
            assert_ne!(text(app), held, "premise: the file holds {what}");
            if app.session_fingerprint() == before {
                unseen.push(what);
            }
        });
    }
    assert_eq!(
        unseen,
        [] as [&str; 0],
        "no autosave follows a change to these"
    );
}

/// #2534: a terminal that closes as an autosave is being written ends spyc
/// once that save is on disk, not before.
#[test]
fn a_closed_terminal_waits_for_the_autosave_in_flight() {
    with_a_tab(|app, _| {
        settle(app, &mut RunCtx::for_test());
        assert_eq!(app.runtime.autosaves.awaited(), 1, "premise: in flight");
        app.end_loop(&Err(crate::app::proc::lost_on_write(anyhow::anyhow!(
            "gone"
        ))));
        assert_eq!(
            app.runtime.autosaves.awaited(),
            0,
            "spyc ended with the session still being written"
        );
        assert_eq!(saved().name, "BASIL");
    });
}

/// #2534: a crash's end gives up an autosave the disk never finishes, and the
/// log says that it hadn't been written.
#[test]
fn a_closed_terminal_gives_up_a_save_that_never_lands() {
    with_a_tab(|app, _| {
        // A save begun, its worker's word never sent.
        let landed = app
            .runtime
            .autosaves
            .sender_awaited(app.loop_waker(crate::app::Wake::Autosave));
        let (ended, end) = std::sync::mpsc::channel();
        std::thread::scope(|s| {
            // Lands it for a wait with no end, which fails rather than hangs.
            s.spawn(move || {
                let _ = end.recv_timeout(Duration::from_secs(60));
                let _ = landed.send(Err(std::io::Error::other("the test's end")));
            });
            app.finish_autosave_within(Duration::from_millis(50));
            ended.send(()).unwrap();
        });
        app.settle_events();
        assert!(
            (app.state.events.iter()).any(|e| e.text.contains("may not have been written")),
            "spyc waited for the save, or gave it up without a word"
        );
    });
}
