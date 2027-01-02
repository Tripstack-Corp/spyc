//! Opening a folder leaves the loop free (#60). The read runs on a worker,
//! which each test holds with a [`ReadWatch`], so a "slow" folder answers when
//! the test says so and no clock decides anything. A read on the loop's own
//! thread panics there instead of hanging.
//!
//! Nothing here runs the process-cwd settle: it moves the cwd for every test
//! beside this one.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crossterm::event::Event;
use ratatui::{Terminal, TerminalOptions, Viewport, backend::CrosstermBackend, layout::Rect};

use super::*;
use crate::app::{ForegroundExec, View};
use crate::fs::read_watch::ReadWatch;

/// The loop's own calls, one at a time: a key in, then what it does before it
/// waits again.
struct Loop {
    app: App,
    ctx: RunCtx,
    terminal: crate::Tui,
    fg: ForegroundExec,
    /// `root/here`, where the column starts, and `root/here/sub`.
    here: PathBuf,
    sub: PathBuf,
}

impl Loop {
    fn send(&mut self, event: Event) {
        let (_unused, read_err) = std::sync::mpsc::channel();
        self.app
            .dispatch_effective(
                Ok(Message::Input(event)),
                &mut self.terminal,
                &self.fg,
                &std::sync::atomic::AtomicBool::new(false),
                &read_err,
                &mut self.ctx,
            )
            .unwrap();
        self.settle();
    }

    fn press(&mut self, code: KeyCode) {
        self.send(Event::Key(KeyEvent::new(code, KeyModifiers::empty())));
    }

    fn ctrl(&mut self, c: char) {
        self.send(Event::Key(KeyEvent::new(
            KeyCode::Char(c),
            KeyModifiers::CONTROL,
        )));
    }

    fn keys(&mut self, keys: &str) {
        for c in keys.chars() {
            self.press(match c {
                '\n' => KeyCode::Enter,
                c => KeyCode::Char(c),
            });
        }
    }

    fn run(&mut self, effects: Vec<Effect>) {
        self.app.run_effects(effects, &mut self.terminal, &self.fg);
    }

    /// The steps before a wait that opening a folder takes part in.
    fn settle(&mut self) {
        while let Some(effects) = self.app.settle_startup_commands() {
            self.run(effects);
        }
        self.app
            .settle_typed_ahead(&mut self.ctx, &mut self.terminal, &self.fg);
        self.app.settle_folders();
    }

    /// Drain what landed, as each pass begins. Its frame shows a folder that
    /// failed to open, but no question: a test says when one is seen.
    fn pass(&mut self) {
        self.app
            .drain_landed_work(&mut self.ctx, &mut self.terminal, &self.fg);
        self.settle();
        let inputs = self.app.runtime.inputs_handled;
        self.app.note_failure_drawn(inputs);
    }

    /// Wait for one worker's result, then take it. A look that finds a column's
    /// folder where it was isn't one: it changes nothing.
    fn land(&mut self) {
        let results = &mut self.app.runtime.file_results;
        crate::patience::until("a read to land", Duration::from_millis(1), || {
            results.any(|(_, outcome)| !outcome.changes_nothing())
        });
        self.pass();
    }

    fn dir(&self) -> &Path {
        &self.app.state.cur().listing.dir
    }

    /// `root/other`, which holds `o.txt`.
    fn other(&self) -> PathBuf {
        self.here.parent().unwrap().join("other")
    }

    /// Put the cursor on `path`'s row.
    fn on(&mut self, path: &Path) {
        self.app.state.focus_on_path(path);
        let col = self.app.state.cur();
        assert_eq!(col.rows[col.cursor.index].path, path, "premise: a row");
    }

    fn said(&self) -> &str {
        self.app.flash_text().unwrap_or_default()
    }

    /// The files a `[y/N]` delete asks about.
    fn asked_to_delete(&self) -> Option<&[PathBuf]> {
        self.app.state.pending_delete_preview.as_deref()
    }
}

/// `root/here/{0dir/,sub/{inner.txt,later.txt},z.txt}` and `root/other/o.txt`,
/// with the column in `here` and its cursor on `sub`. The deletes ask.
fn with_loop(test: impl FnOnce(&mut Loop)) {
    let tmp = tempfile::tempdir().unwrap();
    let jars = super::jar_start::short_dir();
    let root = std::fs::canonicalize(tmp.path()).unwrap();
    let (here, state_dir) = (root.join("here"), root.join("state"));
    let sub = here.join("sub");
    for dir in [&sub, &here.join("0dir"), &root.join("other"), &state_dir] {
        std::fs::create_dir_all(dir).unwrap();
    }
    for file in [
        sub.join("inner.txt"),
        sub.join("later.txt"),
        here.join("z.txt"),
        root.join("other/o.txt"),
    ] {
        std::fs::write(file, "text\n").unwrap();
    }
    crate::state::with_state_root(&state_dir, || {
        let mut app = App::test_app_in_jars(here.clone(), &jars);
        app.state.refresh_listing();
        let mut on = Loop {
            app,
            ctx: RunCtx::for_test(),
            terminal: Terminal::with_options(
                CrosstermBackend::new(crate::term_out::TermOut::default()),
                TerminalOptions {
                    viewport: Viewport::Fixed(Rect::new(0, 0, 100, 32)),
                },
            )
            .unwrap(),
            fg: ForegroundExec {
                park: std::sync::Arc::default(),
                acked: std::sync::Arc::default(),
                reader_done: std::sync::Arc::default(),
                reader: std::thread::current(),
            },
            here,
            sub: sub.clone(),
        };
        on.on(&sub);
        test(&mut on);
        on.app.land_unlanded_capture();
    });
}

/// `Enter`, `e`, `u` and `:cd` each hand the read to a worker and come back
/// with the column where it was, then land it.
#[test]
fn each_way_in_or_out_leaves_the_loop_free_while_the_folder_is_slow() {
    for keys in ["\n", "e", "u", ":cd sub\n"] {
        with_loop(|on| {
            let target = if keys == "u" {
                on.here.parent().unwrap().to_path_buf()
            } else {
                on.sub.clone()
            };
            let slow = ReadWatch::holding(&target);

            on.keys(keys);
            slow.until_held();
            assert_eq!(on.dir(), on.here, "{keys:?} moved before the read");

            slow.let_go();
            on.land();
            assert_eq!(on.dir(), target, "{keys:?}");
            assert_eq!(slow.reads_on_this_thread(), 0, "{keys:?}");
            if keys == "u" {
                let col = on.app.state.cur();
                assert_eq!(col.rows[col.cursor.index].path, on.here);
            }
        });
    }
}

/// The reason keys are held: `dd` typed after `Enter` is about the folder being
/// opened, whenever it opens, and never about the one being left.
#[test]
fn a_delete_typed_while_a_folder_opens_is_for_that_folder() {
    with_loop(|on| {
        let slow = ReadWatch::holding(&on.sub);
        on.keys("\ndd");
        slow.until_held();
        assert_eq!(on.asked_to_delete(), None, "in the folder being left");

        slow.let_go();
        on.land();
        assert_eq!(on.asked_to_delete(), Some(&[on.sub.join("inner.txt")][..]));
    });
}

/// Held keys apply in order: `j` moves in the new folder before `dd` asks.
#[test]
fn keys_typed_ahead_apply_in_the_order_they_were_typed() {
    with_loop(|on| {
        let slow = ReadWatch::holding(&on.sub);
        on.keys("\njdd");
        slow.let_go();
        on.land();
        assert_eq!(on.asked_to_delete(), Some(&[on.sub.join("later.txt")][..]));
    });
}

/// A held key may open a folder too. What follows it waits for that one.
#[test]
fn a_typed_ahead_open_holds_the_keys_after_it() {
    with_loop(|on| {
        std::fs::create_dir(on.sub.join("0deep")).unwrap();
        std::fs::write(on.sub.join("0deep/a.txt"), "").unwrap();
        let (slow, deep) = (
            ReadWatch::holding(&on.sub),
            ReadWatch::holding(&on.sub.join("0deep")),
        );
        on.keys("\n\ndd");
        slow.let_go();
        on.land();
        assert_eq!(on.dir(), on.sub);
        assert_eq!(on.asked_to_delete(), None, "`dd` is for the second folder");

        deep.let_go();
        on.land();
        assert_eq!(
            on.asked_to_delete(),
            Some(&[on.sub.join("0deep/a.txt")][..])
        );
    });
}

/// `Esc` stays put, drops what was typed for the folder and leaves the list
/// answering. The read ends later and changes nothing.
#[test]
fn esc_gives_up_and_a_late_read_changes_nothing() {
    with_loop(|on| {
        let slow = ReadWatch::holding(&on.sub);
        on.keys("\ndd");
        on.press(KeyCode::Esc);
        let said = on.app.flash_text().unwrap_or_default().to_string();
        assert!(said.contains("sub"), "says what it gave up on: {said:?}");
        on.press(KeyCode::Char('G'));
        assert_eq!(on.app.state.cur().cursor.index, 2, "the list answers");

        slow.let_go();
        on.land();
        assert_eq!(on.dir(), on.here);
        assert_eq!(on.app.state.cur().cursor.index, 2);
        assert_eq!(on.asked_to_delete(), None);
    });
}

/// The last request wins, whichever read ends last.
#[test]
fn a_newer_open_drops_the_older() {
    with_loop(|on| {
        let other = on.here.parent().unwrap().join("other");
        let open = |path: &Path| {
            vec![Effect::ChangeDir {
                path: path.to_path_buf(),
                focus: None,
                on_ok: None,
                err_prefix: "chdir",
            }]
        };
        let (first, last) = (ReadWatch::holding(&on.sub), ReadWatch::holding(&other));
        on.run(open(&on.sub.clone()));
        on.keys("dd");
        on.run(open(&other));
        assert!(on.said().contains("wasn't done"), "{:?}", on.said());

        last.let_go();
        on.land();
        assert_eq!(on.dir(), other);
        first.let_go();
        on.land();
        assert_eq!(on.dir(), other, "the older read landed late");
        assert_eq!(on.asked_to_delete(), None, "`dd` was for the older");
    });
}

/// A column that is moved on the loop, as by a mount's unmounting, is taken
/// from an open still under way, and from the keys typed for it.
#[test]
fn a_move_made_meanwhile_drops_the_open_and_its_keys() {
    with_loop(|on| {
        let slow = ReadWatch::holding(&on.sub);
        let other = on.here.parent().unwrap().join("other");
        on.keys("\ndd");
        on.app.state.chdir(&other).unwrap();
        assert!(on.said().contains("wasn't done"), "{:?}", on.said());
        slow.let_go();
        on.land();
        assert_eq!(on.dir(), other);
        assert_eq!(on.asked_to_delete(), None);
    });
}

/// A folder that can't be opened leaves the column, and the keys typed for
/// it are never run in the folder it leaves.
#[test]
fn a_folder_that_fails_to_open_takes_its_keys_with_it() {
    with_loop(|on| {
        on.keys(":cd nowhere\n");
        assert_eq!(on.app.flash_text(), None, "it was read on the loop");
        on.keys("dd");
        on.land();
        assert_eq!(on.dir(), on.here);
        assert_eq!(on.asked_to_delete(), None);
        let said = on.app.flash_text().unwrap_or_default();
        assert!(said.starts_with("cd: "), "{said:?}");
        on.keys("dd");
        assert_eq!(on.asked_to_delete(), Some(&[on.sub.clone()][..]));
    });
}

/// A worker that panics lands too: the list answers again.
#[test]
fn a_worker_that_panics_lets_the_list_go() {
    with_loop(|on| {
        let slow = ReadWatch::holding(&on.sub);
        on.keys("\ndd");
        slow.until_held();
        slow.fail();
        on.land();
        assert_eq!(on.dir(), on.here);
        assert_eq!(on.asked_to_delete(), None);
        on.keys("G");
        assert_eq!(on.app.state.cur().cursor.index, 2, "the list answers");
    });
}

/// The pane takes its keys while a folder opens. Moving there leaves the
/// list, so the keys typed for the folder reach neither.
#[test]
fn the_pane_takes_keys_while_a_folder_opens() {
    with_loop(|on| {
        let here = on.here.clone();
        assert!(on.app.open_landed_tab_in("cat", &here), "premise: a tab");
        on.app.set_pane_focus(false);
        on.app.snapshot_pane_routing();
        let slow = ReadWatch::holding(&on.sub);
        on.keys("\ndd");
        on.ctrl('a');
        on.keys("j");
        assert!(on.app.state.pane_focused(), "`^a j` goes to the pane");
        on.app.view.focus_chord_completed = None;
        let sent = on.app.handle_key(key('x')).unwrap();
        assert_eq!(sent.pane_key(), Some(key('x')), "a key reaches it");

        slow.let_go();
        on.land();
        assert_eq!(on.dir(), on.sub, "the folder still opens");
        assert_eq!(on.asked_to_delete(), None);
    });
}

/// A chord begun with `^a` is finished by the user's next key, not by one
/// typed earlier for the list. The held keys follow it.
#[test]
fn a_chord_under_way_as_the_folder_lands_ends_first() {
    with_loop(|on| {
        let slow = ReadWatch::holding(&on.sub);
        on.keys("\ndd");
        on.ctrl('a');
        slow.let_go();
        on.land();
        assert!(on.app.state.resolver.is_pending(), "still the user's chord");
        assert_eq!(on.asked_to_delete(), None);
        on.press(KeyCode::Esc);
        assert_eq!(on.asked_to_delete(), Some(&[on.sub.join("inner.txt")][..]));
    });
}

/// A paste is held in its place: here the path of a `:cd`.
#[test]
fn a_paste_is_held_among_the_keys() {
    with_loop(|on| {
        let slow = ReadWatch::holding(&on.sub);
        let other = on.here.parent().unwrap().join("other");
        on.keys("\n:cd ");
        on.send(Event::Paste(other.display().to_string()));
        on.keys("\n");
        slow.let_go();
        on.land();
        assert_eq!(on.dir(), on.sub);
        on.land();
        assert_eq!(on.dir(), other);
    });
}

/// The user is in another project when the folder lands: it opens in its own
/// project, the one in view is untouched, and no key typed for it is run.
#[test]
fn a_folder_lands_in_its_own_project_only() {
    with_loop(|on| {
        let other = on.here.parent().unwrap().join("other");
        let x = on.app.state.active;
        let y = on.app.add_test_project(&other);
        let slow = ReadWatch::holding(&on.sub);
        on.keys("\ndd");
        on.app.make_active(y);
        on.keys("dd");
        let mine = other.join("o.txt");
        assert_eq!(on.asked_to_delete(), Some(&[mine][..]), "`y` goes on");
        on.press(KeyCode::Esc);

        slow.let_go();
        on.land();
        assert_eq!(on.dir(), other);
        assert_eq!(on.asked_to_delete(), None);
        let theirs = &on.app.state.project(x).unwrap().left.listing.dir;
        assert_eq!(*theirs, on.sub);
    });
}

#[test]
fn a_folder_that_lands_for_a_closed_project_is_dropped() {
    with_loop(|on| {
        let other = on.here.parent().unwrap().join("other");
        let x = on.app.state.active;
        let y = on.app.add_test_project(&other);
        let slow = ReadWatch::holding(&on.sub);
        on.keys("\ndd");
        on.app.make_active(y);
        on.app.remove_test_project(x);
        slow.let_go();
        on.land();
        assert_eq!(on.dir(), other);
        assert_eq!(on.asked_to_delete(), None);
    });
}

/// `spyc -c 'cd sub' -c 'sort mtime'`: the second waits for the first, however
/// slow, and `Esc` ends the list rather than run it in the wrong folder.
#[test]
fn a_startup_command_waits_for_the_cd_before_it() {
    use crate::fs::listing::SortMode;
    for gives_up in [false, true] {
        with_loop(|on| {
            let slow = ReadWatch::holding(&on.sub);
            let commands = ["cd sub", "sort mtime"].map(ToString::to_string);
            on.app.queue_startup_commands(commands.to_vec());
            on.pass();
            slow.until_held();
            assert_eq!(on.app.state.cur().sort_order, SortMode::Name, "too soon");
            if gives_up {
                on.press(KeyCode::Esc);
            }
            slow.let_go();
            on.land();
            let (dir, sort) = if gives_up {
                (on.here.clone(), SortMode::Name)
            } else {
                (on.sub.clone(), SortMode::Mtime)
            };
            assert_eq!(on.dir(), dir);
            assert_eq!(on.app.state.cur().sort_order, sort);
            assert_eq!(on.app.state.startup_commands, [""; 0]);
        });
    }
}

/// What a list of effects asks for after a folder change sees the new folder.
#[test]
fn the_effects_after_a_folder_change_wait_for_it() {
    with_loop(|on| {
        let slow = ReadWatch::holding(&on.sub);
        let relative = |path: &str| Effect::ChangeDir {
            path: path.into(),
            focus: None,
            on_ok: None,
            err_prefix: "chdir",
        };
        std::fs::create_dir(on.sub.join("deep")).unwrap();
        on.run(vec![relative("sub"), relative("deep")]);
        slow.let_go();
        on.land();
        on.land();
        assert_eq!(on.dir(), on.sub.join("deep"));
    });
}

/// A folder that opens at once is drawn once, open: the key that asked draws
/// no frame of the old one.
#[test]
fn a_fast_folder_is_drawn_once() {
    with_loop(|on| {
        on.ctx.draw = crate::app::run::Draw::default();
        let read = ReadWatch::counting(&on.sub);
        on.keys("\n");
        assert!(!on.ctx.draw.is_dirty(), "a frame of the folder being left");
        on.land();
        assert!(on.ctx.draw.is_dirty());
        assert_eq!(on.dir(), on.sub);
        assert_eq!((read.reads(), read.reads_on_this_thread()), (1, 0));
    });
}

/// The indicator comes once, after its delay, and wakes the loop for nothing
/// more. With no folder opening nothing is armed.
#[test]
fn the_indicator_shows_once_for_a_slow_folder_only() {
    with_loop(|on| {
        let now = on.ctx.last_refresh;
        assert!(!on.app.settle_folder_notice(now, &mut on.ctx));
        assert_eq!(on.ctx.scheduler.next(), None);

        let slow = ReadWatch::holding(&on.sub);
        on.keys("\n");
        assert!(!on.app.settle_folder_notice(now, &mut on.ctx));
        let due = on.ctx.scheduler.next().expect("a wake for the indicator");
        assert!(on.app.settle_folder_notice(due, &mut on.ctx), "it shows");
        assert_eq!(on.ctx.scheduler.next(), None, "nothing ticks");
        assert!(!on.app.settle_folder_notice(due, &mut on.ctx), "once");
        let screen = drawn(&mut on.app);
        assert!(screen.contains("opening"), "{screen}");
        slow.let_go();
        on.land();
        assert!(!drawn(&mut on.app).contains("opening"));
    });
}

/// The frame's text.
fn drawn(app: &mut App) -> String {
    drawn_at(app, (100, 32))
}

/// [`drawn`], in a terminal of this size.
fn drawn_at(app: &mut App, size: (u16, u16)) -> String {
    app.view.term_size = size;
    let backend = ratatui::backend::TestBackend::new(size.0, size.1);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|frame| app.render(frame)).unwrap();
    let buffer = terminal.backend().buffer();
    buffer
        .content()
        .iter()
        .map(ratatui::buffer::Cell::symbol)
        .collect()
}

/// `Enter` on a link asks the worker what it points at: a folder opens, and a
/// file opens in the pager.
#[cfg(unix)]
#[test]
fn a_link_is_followed_off_the_loop() {
    with_loop(|on| {
        let (to_dir, to_file) = (on.here.join("1dir"), on.here.join("1file"));
        std::os::unix::fs::symlink(&on.sub, &to_dir).unwrap();
        std::os::unix::fs::symlink(on.sub.join("inner.txt"), &to_file).unwrap();
        on.app.state.refresh_listing();
        on.on(&to_file);
        on.keys("\n");
        assert!(on.app.view.project().pager.is_none(), "not on the loop");
        jumps::land_all(on);
        let pager = on.app.view.project_mut().pager.take().expect("a pager");
        assert_eq!(pager.source_path.as_deref(), Some(to_file.as_path()));
        on.app.snapshot_pane_routing();

        let slow = ReadWatch::holding(&on.sub);
        on.on(&to_dir);
        on.keys("\n");
        slow.let_go();
        on.land();
        assert_eq!(on.dir(), on.sub);
    });
}

/// `Enter` in the inventory opens the item's folder, then the item.
#[test]
fn an_inventory_item_opens_once_its_folder_has() {
    with_loop(|on| {
        let item = on.sub.join("later.txt");
        let col = on.app.state.cur_mut();
        col.view = View::Inventory;
        col.rows = vec![crate::app::RowData {
            path: item.clone(),
            display: "later.txt".into(),
            kind: crate::fs::EntryKind::File,
            deleted: false,
            away: false,
            entry_id: None,
        }];
        col.cursor.index = 0;
        let slow = ReadWatch::holding(&on.sub);
        on.keys("\n");
        assert!(on.app.view.project().pager.is_none());
        slow.let_go();
        jumps::land_all(on);
        assert_eq!(on.dir(), on.sub);
        let col = on.app.state.cur();
        assert_eq!(col.rows[col.cursor.index].path, item);
        let pager = on.app.view.project().pager.as_ref().expect("a pager");
        assert_eq!(pager.source_path.as_deref(), Some(item.as_path()));
    });
}

/// A click names a row of the folder being left, so it opens and marks
/// nothing there while another opens.
#[test]
fn a_click_on_a_row_does_nothing_while_a_folder_opens() {
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    let _lock = crate::mouse_test_lock();
    with_loop(|on| {
        crate::set_mouse_capture_for_test(true);
        let slow = ReadWatch::holding(&on.sub);
        on.keys("\n");
        let at = on.app.state.cur().cursor.index;
        let (column, row) = clicks::drawn_at(&mut on.app, "z.txt");
        for button in [MouseButton::Left, MouseButton::Left, MouseButton::Right] {
            on.send(Event::Mouse(MouseEvent {
                kind: MouseEventKind::Down(button),
                column,
                row,
                modifiers: KeyModifiers::NONE,
            }));
        }
        crate::set_mouse_capture_for_test(false);
        assert_eq!(on.app.state.cur().cursor.index, at);
        assert!(on.app.view.list_selection.is_none());
        assert!(on.app.view.project().pager.is_none(), "z.txt opened");
        assert!(!on.app.menu_is_open());
        slow.let_go();
        on.land();
        assert_eq!(on.dir(), on.sub);
    });
}

/// `root/here/1file`, a link to a file, with the cursor on it.
#[cfg(unix)]
fn on_a_link_to_a_file(on: &mut Loop) {
    let link = on.here.join("1file");
    std::os::unix::fs::symlink(on.sub.join("inner.txt"), &link).unwrap();
    on.app.state.refresh_listing();
    on.on(&link);
}

/// Keys typed after `Enter` on a link are for what it opens: here `q` for the
/// pager, not for the list under it.
#[cfg(unix)]
#[test]
fn keys_typed_as_a_link_opens_a_file_are_for_its_pager() {
    with_loop(|on| {
        on_a_link_to_a_file(on);
        on.keys("\nqG");
        on.land();
        assert!(on.app.view.project().pager.is_none(), "`q` closed it");
        let col = on.app.state.cur();
        assert_eq!(col.cursor.index, col.rows.len() - 1, "then `G`");
    });
}

/// An editor takes the terminal, and what was typed before it did is dropped
/// rather than run at the list once it ends.
#[cfg(unix)]
#[test]
fn keys_typed_as_a_link_opens_in_an_editor_are_dropped() {
    with_loop(|on| {
        on_a_link_to_a_file(on);
        on.keys("edd");
        let results = &mut on.app.runtime.file_results;
        crate::patience::until("the link's read", Duration::from_millis(1), || {
            !results.is_empty()
        });
        // Not run: it would start the editor.
        let (_, effects) = on.app.apply_file_outcomes();
        assert!(
            effects
                .iter()
                .any(|effect| matches!(effect, Effect::ForegroundExec { .. })),
            "premise: an editor"
        );
        on.settle();
        assert_eq!(on.asked_to_delete(), None);
    });
}

/// A script's requests after one that opens a folder see that folder, and a
/// repeated one goes on from it. The move is the script's, not the user's.
#[test]
fn a_scripts_requests_wait_for_the_folder_it_opens() {
    use crate::lua::LuaRequest;
    with_loop(|on| {
        std::fs::create_dir(on.sub.join("0deep")).unwrap();
        std::fs::write(on.sub.join("0deep/a.txt"), "").unwrap();
        let slow = ReadWatch::holding(&on.sub);
        let requests = vec![
            LuaRequest::Action {
                name: "enter_or_display".into(),
                count: Some(2),
            },
            LuaRequest::Pick(vec!["*".into()]),
        ];
        let effects = on.app.apply_lua_requests(requests);
        on.run(effects);
        on.app.runtime.lua_events.applying_requests = false;
        assert_eq!(on.app.state.cur().picks.iter().count(), 0, "too soon");

        slow.let_go();
        on.land();
        assert!(on.app.runtime.lua_events.applying_requests);
        on.land();
        let deep = on.sub.join("0deep");
        assert_eq!(on.dir(), deep, "twice in");
        let picks: Vec<_> = on.app.state.cur().picks.iter().collect();
        assert_eq!(picks, [&deep.join("a.txt")]);
    });
}

/// `^a s` sends the selection to the pane. While a folder opens there is none
/// yet: the rows are the old folder's.
#[test]
fn the_old_folders_selection_is_not_sent_to_the_pane() {
    with_loop(|on| {
        let here = on.here.clone();
        assert!(on.app.open_landed_tab_in("cat", &here), "premise: a tab");
        on.app.set_pane_focus(false);
        on.app.snapshot_pane_routing();
        assert!(!on.app.send_selection_to_pane().is_empty(), "premise");
        let slow = ReadWatch::holding(&on.sub);
        on.keys("\n");
        assert!(on.app.send_selection_to_pane().is_empty());
        assert!(on.app.pipe_content_to_pane(false).is_empty());
        assert!(on.said().contains("opening"), "{:?}", on.said());
        slow.let_go();
        on.land();
        assert!(!on.app.send_selection_to_pane().is_empty());
    });
}

/// The user moves to another project while `spyc -c 'cd sub'` opens: what
/// follows it isn't run there instead.
#[test]
fn a_startup_command_waits_wherever_the_user_goes() {
    use crate::fs::listing::SortMode;
    with_loop(|on| {
        let other = on.here.parent().unwrap().join("other");
        let y = on.app.add_test_project(&other);
        let slow = ReadWatch::holding(&on.sub);
        let commands = ["cd sub", "sort mtime"].map(ToString::to_string);
        on.app.queue_startup_commands(commands.to_vec());
        on.pass();
        on.app.make_active(y);
        on.pass();
        assert_eq!(on.app.state.cur().sort_order, SortMode::Name, "too soon");
        slow.let_go();
    });
}

/// A `dd` half typed as a script opens a folder doesn't end on the rows being
/// left.
#[test]
fn a_chord_half_typed_at_the_list_ends_as_a_folder_opens() {
    with_loop(|on| {
        let slow = ReadWatch::holding(&on.sub);
        on.keys("d");
        on.run(vec![Effect::ChangeDir {
            path: "sub".into(),
            focus: None,
            on_ok: None,
            err_prefix: "chdir",
        }]);
        on.keys("d");
        assert_eq!(on.asked_to_delete(), None);
        slow.let_go();
        on.land();
        assert_eq!(on.asked_to_delete(), None);
    });
}

/// Keys typed after a quit are dropped, as they are when no folder held them.
#[test]
fn keys_typed_after_a_quit_are_dropped() {
    with_loop(|on| {
        let slow = ReadWatch::holding(&on.sub);
        on.keys("\n:q\ndd");
        slow.let_go();
        on.land();
        assert!(on.app.state.should_quit, "premise: `:q` quits");
        assert_eq!(on.asked_to_delete(), None);
    });
}

mod agents;
mod asked_about;
mod asks;
mod beside;
mod burst;
mod check10;
mod dead;
mod empty;
mod ends;
mod files;
mod files_and_removals;
mod files_beside;
mod files_model;
mod gap;
mod gone;
mod held_by_removal;
mod joined;
mod jumps;
mod kept;
mod launched;
mod left_behind;
mod links;
mod looks;
mod meanwhile;
mod named;
mod ninth;
mod not_here;
mod others_disk;
mod projects;
mod rarely;
mod refute;
mod removals;
mod reopened;
mod restored;
mod rows_to_delete;
mod running;
mod scripts;
mod traced;
mod waits;
mod whose;
mod worktrees;
