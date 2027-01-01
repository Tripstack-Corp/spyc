//! An archive's unwritten changes when spyc ends and nobody was asked about
//! them: they are kept, never deleted with the other extracted files (#2464).

use super::*;
use crate::handover_fault::Point;

const CHANGED: &str = "# changed by an agent\n";
/// What is saved over a member after a question named its archive.
const LATER: &str = "// saved after the question\n";

/// A named session's app with `pkg.zip` mounted, extracted where spyc extracts
/// under its state root, its `README.md` read. `check` gets the extracted
/// copy, for an agent to change, and the folder spyc extracts under.
fn with_extracted(check: impl FnOnce(&mut App, &Path, &Path)) {
    with_extracted_from("pkg.zip", build_zip, check);
}

fn with_extracted_from(name: &str, build: fn(&Path), check: impl FnOnce(&mut App, &Path, &Path)) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(tmp.path()).unwrap();
    crate::state::with_state_root(&dir.join("state"), || {
        let archive = dir.join(name);
        build(&archive);
        let archives = dir.join("state/archives");
        let mut app = App::test_app(dir.clone());
        app.state.session_name = Some("ANISE".into());
        let staging = archives.join(format!("{}-0123456789abcdef", std::process::id()));
        mount_inline(&mut app, &archive, &staging);
        app.apply(&Action::Down(1)).unwrap();
        let fx = app.apply(&Action::Take).unwrap();
        settle(&mut app, fx);
        let mount = app.state.mounts.get(&archive).expect("mounted");
        let copy = mount.staging_path(mount.index.get("README.md").unwrap());
        assert!(copy.exists(), "premise: the member was extracted");
        check(&mut app, &copy, &archives);
    });
}

/// How many files under `dir` hold the change.
fn copies_changed(dir: &Path) -> usize {
    copies_of(dir, CHANGED)
}

/// How many files under `dir` hold `text`.
fn copies_of(dir: &Path, text: &str) -> usize {
    let mut found = 0;
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            found += copies_of(&entry.path(), text);
        } else if std::fs::read_to_string(entry.path()).is_ok_and(|t| t == text) {
            found += 1;
        }
    }
    found
}

/// The names in `dir`.
fn names(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect()
}

/// Extract `src/main.rs`, a second member of the archive mounted, as reading
/// it does: its extracted copy.
fn second_member(app: &mut App) -> PathBuf {
    use crate::app::archive_ops::MaterializeThen;
    use crate::app::file_ops::PagerDest;
    let archive = (app.state.mounts.iter().next().unwrap())
        .archive()
        .to_path_buf();
    let at = archive.join("src/main.rs");
    let then = MaterializeThen::OpenPager(PagerDest::Overlay { scroll: None });
    let fx = app.open_member(&at, then);
    settle(app, fx);
    // Closed again, or it takes the key a question waits for.
    press(app, 'q');
    assert!(app.view.project().pager.is_none(), "premise: it closed");
    let copy = app.state.mounts.get(&archive).unwrap().bytes_at(&at);
    let copy = copy.expect("a member");
    assert!(copy.exists(), "premise: the member was extracted");
    copy
}

fn press(app: &mut App, key: char) {
    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
    app.handle_input(Event::Key(KeyEvent::new(
        KeyCode::Char(key),
        KeyModifiers::NONE,
    )))
    .unwrap();
}

/// The question on the screen is answered yes.
fn yes(app: &mut App) {
    let asking = |app: &App| matches!(app.state.mode, crate::app::Mode::Prompting(_));
    assert!(asking(app), "premise: a question waits");
    press(app, 'y');
    assert!(!asking(app), "premise: it was answered");
}

/// This spyc has gone: what it left under the state root is a dead process's.
/// Its editors' folders are found there, as extracted files are.
pub(super) fn it_has_gone(archives: &Path) {
    let own = std::process::id().to_string();
    for dir in [archives.to_path_buf(), archives.with_file_name("edits")] {
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some(rest) = name.strip_prefix(&own) {
                std::fs::rename(entry.path(), dir.join(format!("4194304{rest}"))).unwrap();
            }
        }
    }
}

/// The list of changes in the one folder of kept changes, which has the
/// changed copy too.
fn kept_with(archives: &Path) -> String {
    let kept: Vec<PathBuf> = std::fs::read_dir(archives)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    let [folder] = &kept[..] else {
        panic!("more than the kept folder is left: {kept:?}");
    };
    assert!(
        folder
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("unwritten-"),
        "a start's sweep would delete {folder:?}"
    );
    assert_eq!(copies_changed(&folder.join("files")), 1, "{folder:?}");
    std::fs::read_to_string(folder.join("changes.txt")).unwrap()
}

/// What a handover does once the session's new jar runs.
fn let_the_jars_go(app: &mut App) {
    let saved = app
        .save_released(Point::DetachSaved)
        .expect("the session saved as released");
    app.release_jars(saved, Point::DetachReleased);
}

/// Nothing was unwritten at the `^d`, so it asked nothing; an agent saves a
/// member while the session's jar starts, before the extracted files go.
#[test]
fn a_change_saved_after_a_detach_was_let_through_is_kept() {
    with_extracted(|app, copy, archives| {
        app.detach();
        assert!(app.runtime.handover_state.asked, "premise: it goes ahead");
        std::fs::write(copy, CHANGED).unwrap();
        let_the_jars_go(app);
        assert_eq!(copies_changed(archives), 1, "the change was dropped");
        let list = kept_with(archives);
        assert!(list.contains("/pkg.zip\n"), "{list}");
        assert!(list.contains("changed README.md\n"), "{list}");
    });
}

#[test]
fn a_change_saved_after_a_quit_was_let_through_is_kept() {
    with_extracted(|app, copy, archives| {
        app.quit_command();
        assert!(app.state.should_quit, "premise: it quits at once");
        std::fs::write(copy, CHANGED).unwrap();
        app.run_teardown();
        assert_eq!(copies_changed(archives), 1, "the change was dropped");
    });
}

/// The changes a yes let go are dropped, with every other extracted file.
#[test]
fn the_changes_a_yes_let_go_are_dropped() {
    with_extracted(|app, copy, archives| {
        std::fs::write(copy, CHANGED).unwrap();
        app.detach();
        yes(app);
        assert!(app.runtime.handover_state.asked, "premise: a yes detaches");
        let_the_jars_go(app);
        assert_eq!(copies_changed(archives), 0);
        assert_eq!(std::fs::read_dir(archives).unwrap().count(), 0);
    });
    with_extracted(|app, copy, archives| {
        std::fs::write(copy, CHANGED).unwrap();
        app.quit_command();
        yes(app);
        assert!(app.state.should_quit, "premise: a yes quits");
        app.run_teardown();
        assert_eq!(copies_changed(archives), 0);
        assert_eq!(std::fs::read_dir(archives).unwrap().count(), 0);
    });
}

/// A lost terminal can be asked nothing, and its spyc leaves the extracted
/// files; the next spyc's start keeps the changes among them.
#[test]
fn a_change_unwritten_when_the_terminal_is_lost_outlives_the_next_start() {
    with_extracted(|app, copy, archives| {
        std::fs::write(copy, CHANGED).unwrap();
        app.end_loop(&Err(crate::app::proc::lost_on_write(anyhow::anyhow!(
            "gone"
        ))));
        it_has_gone(archives);
        crate::app::archive::sweep_orphan_staging();
        assert_eq!(copies_changed(archives), 1, "the next start deleted it");
        assert!(kept_with(archives).contains("changed README.md\n"));
        app.state.flash_info("1 tab restored");
        app.say_kept_archives();
        let said = &app.state.flash.as_ref().expect("a flash").text;
        assert!(said.starts_with("unwritten changes to pkg.zip"), "{said}");
        assert!(said.contains("1 tab restored"), "{said}");
    });
}

/// `spyc shutdown` ends the session with the archives its user let go; one it
/// didn't name, as when it was changed after the question, is kept.
#[test]
fn a_shutdown_drops_only_the_archives_it_names() {
    use crate::mcp_cmd::{McpCommand, McpResponse, UnwrittenArchive};
    for (named, left) in [(true, 0), (false, 1)] {
        with_extracted(|app, copy, archives| {
            std::fs::write(copy, CHANGED).unwrap();
            let asked = app.execute_mcp_command(McpCommand::UnwrittenArchives);
            let McpResponse::Ok { message } = asked else {
                panic!("{asked:?}");
            };
            let answer: serde_json::Value = serde_json::from_str(&message).unwrap();
            let archive: UnwrittenArchive =
                serde_json::from_value(answer["archives"][0].clone()).expect("named");
            assert!(archive.path.ends_with("/pkg.zip"), "{answer}");
            let drop = if named { vec![archive] } else { Vec::new() };
            app.execute_mcp_command(McpCommand::Shutdown {
                drop,
                unanswered: None,
            });
            assert!(app.state.should_quit);
            app.run_teardown();
            assert_eq!(copies_changed(archives), left, "named: {named}");
        });
    }
}

// ── a yes lets go what its question showed ───────────────────────────────────

/// A way out that asks: its name, what asks, what a yes does, and how spyc
/// then ends.
type WayOut = (&'static str, fn(&mut App), fn(&mut App), fn(&mut App));

/// `Q` once more, inside its window however slow the test runs.
fn press_again(app: &mut App) {
    if let Some(asked) = &mut app.state.quit_pending {
        *asked += std::time::Duration::from_secs(3600);
    }
    app.request_quit();
}

const WAYS_OUT: &[WayOut] = &[
    (":q", App::quit_command, yes, App::run_teardown),
    ("Q", App::request_quit, press_again, App::run_teardown),
    ("^d", |app| app.detach(), yes, let_the_jars_go),
];

/// The person said yes to what the question named: a change to the same
/// archive saved while it waited, to another member or once more to the same
/// one, isn't among it.
#[test]
fn a_change_saved_while_the_question_waits_is_kept() {
    for (way, asks, agrees, ends) in WAYS_OUT {
        for same_member in [false, true] {
            with_extracted(|app, copy, archives| {
                let other = second_member(app);
                std::fs::write(copy, CHANGED).unwrap();
                asks(app);
                std::fs::write(if same_member { copy } else { &other }, LATER).unwrap();
                agrees(app);
                ends(app);
                assert_eq!(
                    copies_of(archives, LATER),
                    1,
                    "{way} dropped a change nobody was asked about (same member: {same_member})"
                );
            });
        }
    }
}

/// The same for one saved after the yes, while `^d`'s session jar starts.
#[test]
fn a_change_saved_after_a_yes_is_kept() {
    with_extracted(|app, copy, archives| {
        let other = second_member(app);
        std::fs::write(copy, CHANGED).unwrap();
        app.detach();
        yes(app);
        assert!(app.runtime.handover_state.asked, "premise: a yes detaches");
        std::fs::write(&other, LATER).unwrap();
        let_the_jars_go(app);
        assert_eq!(copies_of(archives, LATER), 1, "the change was dropped");
        let list = kept_with(archives);
        assert!(list.contains("changed src/main.rs\n"), "{list}");
    });
}

/// A change saved just as spyc ends, which its watch hasn't named yet, is
/// found all the same.
#[test]
fn a_change_the_watch_has_not_named_yet_is_kept() {
    use crate::app::archive::StagingWatch;
    with_extracted(|app, copy, archives| {
        let (wake, _woken) = std::sync::mpsc::channel();
        // It watches another folder, so it never names this one's change.
        let elsewhere = archives.with_file_name("elsewhere");
        let watch = StagingWatch::start(&elsewhere, wake).expect("a watch");
        let archive = (app.state.mounts.iter().next().unwrap()).archive();
        let archive = archive.to_path_buf();
        app.runtime.staging_watches.insert(archive, watch);
        app.quit_command();
        assert!(app.state.should_quit, "premise: it quits at once");
        std::fs::write(copy, CHANGED).unwrap();
        app.run_teardown();
        assert_eq!(copies_changed(archives), 1, "the change was dropped");
    });
}

// ── an editor open as its spyc dies ──────────────────────────────────────────

/// `e` stops the loop until the editor exits, so spyc has heard nothing of
/// what the editor saved when its terminal closes or it is killed. The next
/// start keeps the save and says so, once.
#[test]
fn a_save_in_an_editor_still_open_as_spyc_dies_outlives_the_next_start() {
    with_extracted(|app, copy, archives| {
        let handed = app.editor_file(copy).expect("a file for the editor");
        std::fs::write(&handed, CHANGED).unwrap();
        it_has_gone(archives);
        crate::app::archive::sweep_orphan_staging();
        assert_eq!(copies_changed(archives), 1, "the next start keeps no copy");
        let list = kept_with(archives);
        assert!(list.contains("/pkg.zip\n"), "{list}");
        assert!(list.contains("changed README.md\n"), "{list}");
        app.say_kept_archives();
        let said = app.flash_text().unwrap_or_default();
        assert!(said.starts_with("unwritten changes to pkg.zip"), "{said}");
        crate::app::archive::sweep_orphan_staging();
        kept_with(archives);
    });
}

/// An editor that saved nothing, or only what spyc then took back, leaves
/// nothing of its own to keep.
#[test]
fn an_editor_with_nothing_unsaid_as_spyc_dies_leaves_nothing_more_to_keep() {
    with_extracted(|app, copy, archives| {
        let handed = app.editor_file(copy).expect("a file for the editor");
        // Saved with no change.
        let same = std::fs::read(&handed).unwrap();
        std::fs::write(&handed, same).unwrap();
        it_has_gone(archives);
        crate::app::archive::sweep_orphan_staging();
        assert_eq!(names(archives), [] as [String; 0], "nothing was changed");
    });
    with_extracted(|app, copy, archives| {
        let handed = app.editor_file(copy).expect("a file for the editor");
        std::fs::write(&handed, CHANGED).unwrap();
        assert!(app.settle_archive_edits(), "premise: the save is noticed");
        app.settle_unwritten_notes();
        it_has_gone(archives);
        crate::app::archive::sweep_orphan_staging();
        // One folder, with the one change.
        kept_with(archives);
    });
}

/// An agent's change to one member and a save in the open editor of another
/// are one archive's, kept in two folders: the save where the archive has it.
#[test]
fn an_agents_change_and_an_open_editors_save_are_both_kept() {
    with_extracted(|app, copy, archives| {
        let other = second_member(app);
        let handed = app.editor_file(&other).expect("a file for the editor");
        std::fs::write(copy, CHANGED).unwrap();
        app.settle_archive_edits();
        app.settle_unwritten_notes();
        std::fs::write(&handed, LATER).unwrap();
        it_has_gone(archives);
        crate::app::archive::sweep_orphan_staging();
        let kept = names(archives);
        assert_eq!(kept.len(), 2, "{kept:?}");
        assert_eq!(copies_changed(archives), 1, "the agent's change went");
        let save = |folder: &String| archives.join(folder).join("files/src/main.rs");
        assert!(
            (kept.iter()).any(|f| std::fs::read_to_string(save(f)).is_ok_and(|t| t == LATER)),
            "the save isn't where the archive has it: {kept:?}"
        );
        app.say_kept_archives();
        let said = app.flash_text().unwrap_or_default();
        assert!(said.starts_with("unwritten changes to pkg.zip"), "{said}");
    });
}

// ── the list of an archive's unwritten changes ───────────────────────────────

/// `dir`, which nothing can be written in until this drops.
struct Unwritable(PathBuf);

impl Unwritable {
    fn new(dir: &Path) -> Self {
        Self::set(dir, 0o500);
        Self(dir.to_path_buf())
    }

    fn set(dir: &Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode)).unwrap();
    }
}

impl Drop for Unwritable {
    fn drop(&mut self) {
        Self::set(&self.0, 0o700);
    }
}

/// The lists beside the extracted files.
fn lists(archives: &Path) -> usize {
    let mut names = names(archives);
    names.retain(|n| n.ends_with(".changed"));
    names.len()
}

/// A list that couldn't be written is said, and written once it can be: with
/// no list, the start after a kill deletes the change.
#[test]
fn a_list_that_could_not_be_written_is_said_and_tried_again() {
    with_extracted(|app, copy, archives| {
        std::fs::write(copy, CHANGED).unwrap();
        assert!(app.settle_archive_edits(), "premise: the change is noticed");
        let unwritable = Unwritable::new(archives);
        app.settle_unwritten_notes();
        assert_eq!(lists(archives), 0, "premise: nothing can be written there");
        let said = app.flash_text().unwrap_or_default().to_string();
        assert!(said.contains("pkg.zip"), "nothing says so: {said:?}");
        app.state.note_flash_drawn();
        app.state.flash_info("something else");
        app.settle_unwritten_notes();
        assert_eq!(
            app.flash_text(),
            Some("something else"),
            "said at each look"
        );
        drop(unwritable);
        app.settle_unwritten_notes();
        assert_eq!(lists(archives), 1, "the list was never written");
    });
}

/// An archive with nothing unwritten any more has no list, which would have
/// the next start say it has.
#[test]
fn the_list_goes_once_nothing_is_unwritten() {
    with_extracted(|app, copy, archives| {
        std::fs::write(copy, CHANGED).unwrap();
        app.settle_archive_edits();
        app.settle_unwritten_notes();
        assert_eq!(lists(archives), 1, "premise: a list was written");
        let _ = app.cmd_archive("discard");
        app.settle_unwritten_notes();
        assert_eq!(lists(archives), 0, "the list outlived the change");
    });
}

/// A `^d` answered yes that then can't go ahead: spyc stays, and the yes with
/// it. A loop that later ends with nobody asked keeps the changes.
#[test]
fn a_yes_to_a_detach_that_stays_lets_nothing_go_later() {
    with_extracted(|app, copy, archives| {
        std::fs::write(copy, CHANGED).unwrap();
        // The session can't be saved: a file is where its folder goes.
        std::fs::write(archives.with_file_name("sessions"), "").unwrap();
        app.detach();
        yes(app);
        app.prepare_handover();
        assert!(!app.runtime.handover_state.held(), "premise: spyc stays");
        app.run_teardown();
        assert_eq!(copies_changed(archives), 1, "a stale yes dropped it");
    });
}

/// Extracted files that can't be moved to a folder of their own stay, their
/// list beside them, for the next start to try again.
#[test]
fn a_tree_that_can_not_be_moved_stays_for_the_next_start() {
    with_extracted(|app, copy, archives| {
        app.quit_command();
        assert!(app.state.should_quit, "premise: it quits at once");
        std::fs::write(copy, CHANGED).unwrap();
        app.settle_archive_edits();
        app.settle_unwritten_notes();
        {
            let _unwritable = Unwritable::new(archives);
            app.run_teardown();
        }
        assert_eq!(copies_changed(archives), 1, "the change was deleted");
        it_has_gone(archives);
        crate::app::archive::sweep_orphan_staging();
        assert!(kept_with(archives).contains("changed README.md\n"));
    });
}

// ── while a written archive is read again (#2545) ────────────────────────────

/// `:archive write` has landed, `README.md`'s edit in the archive, and
/// `src/main.rs` was saved while it ran. `check` gets the re-read, not yet run,
/// and `src/main.rs`'s extracted copy.
fn with_a_read_back(check: impl FnOnce(&mut App, Vec<Effect>, &Path, &Path)) {
    with_a_read_back_of("pkg.zip", build_zip, check);
}

fn with_a_read_back_of(
    name: &str,
    build: fn(&Path),
    check: impl FnOnce(&mut App, Vec<Effect>, &Path, &Path),
) {
    with_extracted_from(name, build, |app, copy, archives| {
        std::fs::write(copy, CHANGED).unwrap();
        let other = second_member(app);
        let write = app.cmd_archive("write");
        app.settle_unwritten_notes();
        run(app, write);
        std::fs::write(&other, LATER).unwrap();
        let read = landed(app);
        assert!(app.dirty_mounts().is_empty(), "premise: it is unmounted");
        check(app, read, &other, archives);
    });
}

/// What the worker does of `write`.
fn run(app: &App, write: Vec<Effect>) {
    for effect in write {
        if let Effect::Archive(op) = effect {
            app.file_archive_outcome(run_archive_op(op));
        }
    }
}

/// Apply the write's outcome: the re-read it asks for.
fn landed(app: &mut App) -> Vec<Effect> {
    let (_, read) = app.apply_archive_outcomes();
    let reads = |e: &Effect| matches!(e, Effect::Archive(ArchiveOp::Mount { hold: Some(_), .. }));
    assert!(
        read.iter().any(reads),
        "premise: it is read again: {read:?}"
    );
    read
}

fn asks_about_later_changes(app: &App) {
    let crate::app::Mode::Prompting(p) = &app.state.mode else {
        panic!("it asked nothing: {:?}", app.flash_text());
    };
    assert!(
        p.prefix
            .contains("pkg.zip, just written, may have later changes"),
        "{}",
        p.prefix
    );
    assert!(
        !p.prefix.contains("^d"),
        "a ^d drops them too: {}",
        p.prefix
    );
}

/// The folder in view is no folder until the archive is open again.
#[test]
fn a_refresh_while_a_written_archive_is_read_again_loses_no_later_change() {
    with_a_read_back(|app, read, _, _| {
        app.state.refresh_listing();
        settle(app, read);
        let archive = app.dirty_mounts().pop().expect("it isn't pending");
        let mount = app.state.mounts.get(&archive).unwrap();
        let copy = mount.staging_path(mount.index.get("src/main.rs").unwrap());
        assert_eq!(std::fs::read_to_string(copy).unwrap(), LATER);
        let dir = app.state.cur().listing.dir.clone();
        assert!(
            app.state.mounts.contains(&dir),
            "the view isn't in the archive again: {}",
            dir.display()
        );
    });
}

#[test]
fn a_yes_while_a_written_archive_is_read_again_drops_its_later_changes() {
    with_a_read_back(|app, _read, _, archives| {
        app.quit_command();
        asks_about_later_changes(app);
        yes(app);
        app.run_teardown();
        nothing_is_kept(archives);
    });
}

/// The archive is read, and the later change pending in it, before the yes: it
/// is the change the question was about.
#[test]
fn a_yes_after_the_archive_is_read_again_drops_what_the_question_was_about() {
    with_a_read_back(|app, read, _, archives| {
        app.quit_command();
        asks_about_later_changes(app);
        settle(app, read);
        assert_eq!(app.dirty_mounts().len(), 1, "premise: it is pending");
        yes(app);
        app.run_teardown();
        nothing_is_kept(archives);
    });
}

#[test]
fn a_change_saved_once_the_question_was_asked_and_the_archive_read_is_kept() {
    with_a_read_back(|app, read, other, archives| {
        app.quit_command();
        settle(app, read);
        let archive = app.dirty_mounts().remove(0);
        let mount = app.state.mounts.get(&archive).unwrap();
        let copy = mount.staging_path(mount.index.get("src/main.rs").unwrap());
        assert_ne!(copy, other, "premise: it is read into a tree of its own");
        std::fs::write(copy, "// and again\n").unwrap();
        yes(app);
        app.run_teardown();
        assert_eq!(copies_of(archives, "// and again\n"), 1);
    });
}

/// The question names the changes as the write runs; it lands, and the archive
/// is read again, before the yes.
#[test]
fn a_yes_to_a_question_asked_while_the_write_ran_drops_what_it_named() {
    with_extracted(|app, copy, archives| {
        std::fs::write(copy, CHANGED).unwrap();
        let other = second_member(app);
        let write = app.cmd_archive("write");
        std::fs::write(&other, LATER).unwrap();
        app.quit_command();
        run(app, write);
        let read = landed(app);
        settle(app, read);
        yes(app);
        app.run_teardown();
        nothing_is_kept(archives);
    });
}

/// Nobody is asked: only what the archive doesn't have is kept.
#[test]
fn a_spyc_ended_unasked_while_an_archive_is_read_again_keeps_its_later_changes() {
    with_a_read_back(|app, _read, _, archives| {
        app.run_teardown();
        only_the_later_change_is_kept(archives, "pkg.zip");
    });
    with_a_read_back_of("pkg.tar.gz", build_tar_gz, |app, _read, _, archives| {
        app.run_teardown();
        only_the_later_change_is_kept(archives, "pkg.tar.gz");
    });
}

/// A member another program saved before the write came to it is in the
/// archive, though the write wasn't told of it: nothing of it is kept.
#[test]
fn a_change_the_write_took_unasked_is_not_kept_as_later() {
    with_extracted_from("pkg.tar.gz", build_tar_gz, |app, copy, archives| {
        std::fs::write(copy, CHANGED).unwrap();
        let other = second_member(app);
        let write = app.cmd_archive("write");
        std::fs::write(&other, LATER).unwrap();
        run(app, write);
        let _read = landed(app);
        app.run_teardown();
        nothing_is_kept(archives);
    });
}

/// Once the archive is open again the list of what was extracted is of no use.
#[test]
fn an_archive_read_again_leaves_no_list_of_what_was_extracted() {
    with_a_read_back(|app, read, _, archives| {
        settle(app, read);
        assert_eq!(app.dirty_mounts().len(), 1, "premise: it is open again");
        let mut left = names(archives);
        left.retain(|name| name.ends_with(".reading"));
        assert_eq!(left, [] as [String; 0]);
    });
}

/// spyc loses its terminal while a written archive is read again: the next
/// keeps what the archive doesn't have, and no more.
#[test]
fn a_spyc_whose_terminal_went_as_an_archive_is_read_again_leaves_only_the_later_change() {
    with_a_read_back(|app, read, _, archives| {
        app.leave_unwritten_noted();
        drop(read);
        it_has_gone(archives);
        crate::app::archive::sweep_orphan_staging();
        only_the_later_change_is_kept(archives, "pkg.zip");
    });
}

/// A later change that couldn't be put back waits, held; another write of the
/// archive keeps it in a folder of its own.
#[test]
fn a_later_change_not_put_back_outlives_the_next_write() {
    with_a_read_back(|app, read, _, archives| {
        let held = app.runtime.archive_held.values().next().unwrap();
        held.hold_copies();
        let folder = |name: &String| name.contains(".held-") && !name.contains(".note");
        let folder = names(archives).into_iter().find(folder).expect("held");
        {
            let _unwritable = Unwritable::new(&archives.join(folder).join("src"));
            settle(app, read);
        }
        let said = app.flash_text().unwrap_or_default().to_string();
        assert!(said.contains("couldn't be put back"), "premise: {said}");
        let archive = app.runtime.archive_held.keys().next().unwrap().clone();
        let fx = app.open_member(
            &archive.join("README.md"),
            crate::app::archive_ops::MaterializeThen::OpenPager(
                crate::app::file_ops::PagerDest::Overlay { scroll: None },
            ),
        );
        settle(app, fx);
        let mount = app.state.mounts.get(&archive).unwrap();
        let copy = mount.staging_path(mount.index.get("README.md").unwrap());
        std::fs::write(copy, "# changed again\n").unwrap();
        let write = app.cmd_archive("write");
        run(app, write);
        let read = landed(app);
        settle(app, read);
        let kept = names(archives);
        let kept: Vec<&String> = kept
            .iter()
            .filter(|n| n.starts_with("unwritten-"))
            .collect();
        let [folder] = kept[..] else {
            panic!("not one folder: {kept:?}");
        };
        assert_eq!(copies_of(&archives.join(folder), LATER), 1, "it is gone");
    });
}

/// A save as long as the one before it, over the same file: its time alone says
/// that the question wasn't about it.
#[test]
fn a_change_as_long_saved_while_the_question_waits_is_kept() {
    with_extracted(|app, copy, archives| {
        std::fs::write(copy, CHANGED).unwrap();
        app.quit_command();
        let asked_at = std::fs::metadata(copy).unwrap().modified().unwrap();
        let again = CHANGED.replace("agent", "tnega");
        std::fs::write(copy, &again).unwrap();
        let file = std::fs::File::options().write(true).open(copy).unwrap();
        file.set_modified(asked_at + std::time::Duration::from_secs(1))
            .unwrap();
        yes(app);
        app.run_teardown();
        assert_eq!(copies_of(archives, &again), 1, "the save is gone");
    });
}

/// Killed before the worker holds the copies, the loop having gone round: they
/// are in the staging tree still, and so is its list.
#[test]
fn a_spyc_killed_before_the_copies_are_held_leaves_them_all_to_the_next() {
    with_a_read_back(|app, read, _, archives| {
        app.settle_unwritten_notes();
        drop(read);
        it_has_gone(archives);
        crate::app::archive::sweep_orphan_staging();
        assert_eq!(copies_of(archives, LATER), 1);
    });
}

/// The re-read fails, so the archive is no longer open: its later changes wait
/// for it, a quit still asks about them, and a spyc that is killed leaves them
/// to the next.
#[test]
fn later_changes_outlive_a_failed_read_and_a_spyc_that_is_killed() {
    with_a_read_back(|app, read, _, archives| {
        std::fs::remove_file(archives.with_file_name("../pkg.zip")).unwrap();
        settle(app, read);
        assert!(app.state.mounts.is_empty(), "premise: the read failed");
        app.quit_command();
        asks_about_later_changes(app);
        press(app, 'n');
        it_has_gone(archives);
        crate::app::archive::sweep_orphan_staging();
        only_the_later_change_is_kept(archives, "pkg.zip");
        // Another start leaves it as it is.
        crate::app::archive::sweep_orphan_staging();
        only_the_later_change_is_kept(archives, "pkg.zip");
    });
}

/// A copy whose note couldn't be written is kept too: nothing says that the
/// archive has it.
#[test]
fn held_copies_without_a_note_are_kept() {
    with_a_read_back(|app, read, _, archives| {
        let held = app.runtime.archive_held.values().next().unwrap();
        held.hold_copies();
        drop(read);
        let note = |name: &String| name.contains(".note");
        let note = names(archives).into_iter().find(note).expect("a note");
        std::fs::remove_file(archives.join(note)).unwrap();
        it_has_gone(archives);
        crate::app::archive::sweep_orphan_staging();
        assert_eq!(copies_of(archives, LATER), 1);
        assert_eq!(copies_changed(archives), 1);
    });
}

fn only_the_later_change_is_kept(archives: &Path, name: &str) {
    let [folder] = &names(archives)[..] else {
        panic!("not one folder: {:?}", names(archives));
    };
    assert!(folder.starts_with("unwritten-"), "{folder}");
    assert_eq!(
        copies_of(archives, LATER),
        1,
        "the later change was dropped"
    );
    assert_eq!(copies_changed(archives), 0, "what the archive has is kept");
    let list = std::fs::read_to_string(archives.join(folder).join("changes.txt")).unwrap();
    assert!(list.contains(&format!("/{name}\n")), "{list}");
    assert!(list.ends_with("\n\nchanged src/main.rs\n"), "{list}");
}

fn nothing_is_kept(archives: &Path) {
    let left = names(archives);
    assert!(
        !left.iter().any(|name| name.starts_with("unwritten-")),
        "a yes dropped it, and it is kept: {left:?}"
    );
    assert_eq!(
        (copies_of(archives, LATER), copies_changed(archives)),
        (0, 0)
    );
}

// ── while `:archive unmount` asks (#2546) ────────────────────────────────────

/// `:archive unmount` of a changed archive asks, `save` is done to the copies
/// of its `README.md` and `src/main.rs`, and `check` sees the question
/// answered `n`.
fn unmount_answered_no(save: fn(&Path, &Path), check: impl FnOnce(&mut App)) {
    let _cwd = CwdGuard;
    with_extracted(|app, copy, _| {
        app.state.active_project_mut().config.archive.write_back = crate::config::WriteBack::Ask;
        let other = second_member(app);
        std::fs::write(copy, CHANGED).unwrap();
        let fx = app.cmd_archive("unmount");
        settle(app, fx);
        assert!(asks_to_write(app).is_some(), "premise: it asks");
        save(copy, &other);
        press(app, 'n');
        check(app);
    });
}

/// The question on the screen whether to write an archive back, if it is one.
fn asks_to_write(app: &App) -> Option<&str> {
    match &app.state.mode {
        crate::app::Mode::Prompting(p) => p.prefix.contains("back to").then_some(&*p.prefix),
        crate::app::Mode::Normal => None,
    }
}

/// An agent saves meanwhile, another member or the same one again: the `n` was
/// to the changes there were as it asked.
#[test]
fn a_change_saved_while_an_unmount_asks_is_asked_about_before_it_goes() {
    fn another(_: &Path, other: &Path) {
        std::fs::write(other, LATER).unwrap();
    }
    fn the_same(copy: &Path, _: &Path) {
        std::fs::write(copy, LATER).unwrap();
    }
    for (how, save) in [
        ("another", another as fn(&Path, &Path)),
        ("the same", the_same),
    ] {
        unmount_answered_no(save, |app| {
            let asked = asks_to_write(app).unwrap_or("nothing");
            assert!(asked.contains("changed again"), "{how}: it asks {asked}");
            assert_eq!(app.dirty_mounts().len(), 1, "{how}: the save is gone");
            press(app, 'n');
            assert!(asks_to_write(app).is_none(), "{how}: it asks once more");
            assert!(app.state.mounts.is_empty(), "{how}: it stays mounted");
        });
    }
}

#[test]
fn an_unmount_answered_no_drops_the_changes_it_named() {
    unmount_answered_no(
        |_, _| {},
        |app| {
            assert!(asks_to_write(app).is_none(), "it asks again");
            assert!(app.state.mounts.is_empty(), "it stays mounted");
        },
    );
}

/// What an editor left that can't be put back is said on a frame of its own,
/// not with the next key's, and once (#2795).
#[test]
fn an_edit_that_cant_be_put_back_asks_for_a_frame() {
    with_extracted(|app, copy, _| {
        let handed = app.editor_file(copy).expect("a file for the editor");
        std::fs::remove_file(&handed).unwrap();
        std::os::unix::fs::symlink(copy, &handed).unwrap();
        let drawn = app.settle_archive_edits();
        let said = app.flash_text().unwrap_or_default().to_string();
        assert!(said.contains("isn't put back"), "premise: {said:?}");
        assert!(drawn, "said, and no frame asked for");
        assert!(!app.settle_archive_edits(), "said again");
    });
}

/// A question asked again as the work it names ends (#2811) still agrees only to
/// the changes there were as it was asked: its words count archives, so they say
/// nothing of one saved since.
#[test]
fn a_change_saved_before_the_question_is_asked_again_is_kept() {
    with_extracted(|app, copy, archives| {
        std::fs::write(copy, CHANGED).unwrap();
        let work = app.start_file_work("the copy to dest".into());
        app.quit_command();
        std::fs::write(copy, LATER).unwrap();
        drop(work);
        assert!(app.settle_leave_question(), "premise: asked again");
        let asked = match &app.state.mode {
            Mode::Prompting(up) => up.prefix.clone(),
            Mode::Normal => String::new(),
        };
        assert!(asked.starts_with("1 archive(s) have"), "{asked}");
        assert!(!asked.contains("the copy"), "{asked}");
        yes(app);
        app.run_teardown();
        assert_eq!(copies_of(archives, LATER), 1, "dropped unasked");
    });
}
