//! `:cd <host>:<folder>` shows a folder on another host in the column (#2182),
//! and nothing done there reaches a file here. The host is this machine, so
//! each far path is also one here: a key that forgot where the column is would
//! find that file and act on it.

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use ratatui::{Terminal, TerminalOptions, Viewport, backend::CrosstermBackend, layout::Rect};

use super::*;
use crate::app::{ForegroundExec, RunCtx};

/// An App in `<dir>/here`, with the loop's own calls for a key.
pub(super) struct Column<'a> {
    pub scene: &'a Scene,
    pub app: App,
    ctx: RunCtx,
    terminal: crate::Tui,
    fg: ForegroundExec,
    /// The local folder the column starts in, which holds `near.txt`.
    pub here: PathBuf,
    /// `~/srv` on the host: `sub/inner.txt`, `a.rs`, `b.txt`, `link` to `sub`.
    pub srv: PathBuf,
}

impl<'a> Column<'a> {
    pub fn new(scene: &'a Scene) -> Self {
        let srv = scene.ssh.remote_dir().join("srv");
        std::fs::create_dir_all(srv.join("sub")).unwrap();
        for (name, text) in [
            ("sub/inner.txt", "in\n"),
            ("a.rs", "one\ntwo\n"),
            ("b.txt", "b\n"),
        ] {
            std::fs::write(srv.join(name), text).unwrap();
        }
        std::os::unix::fs::symlink("sub", srv.join("link")).unwrap();
        let here = scene.dir.path().join("here");
        std::fs::create_dir_all(&here).unwrap();
        std::fs::write(here.join("near.txt"), "near\n").unwrap();
        let (here, srv) = (here.canonicalize().unwrap(), srv.canonicalize().unwrap());
        let mut app = scene.app();
        app.state.chdir(&here).unwrap();
        app.set_pane_focus(false);
        Self {
            scene,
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
                park: Arc::default(),
                acked: Arc::default(),
                reader_done: Arc::default(),
                reader: std::thread::current(),
            },
            here,
            srv,
        }
    }

    pub fn press(&mut self, code: KeyCode) {
        self.press_with(code, KeyModifiers::empty());
    }

    pub fn press_with(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        let (_unused, read_err) = std::sync::mpsc::channel();
        let key = Event::Key(KeyEvent::new(code, modifiers));
        self.app
            .dispatch_effective(
                Ok(crate::app::Message::Input(key)),
                &mut self.terminal,
                &self.fg,
                &std::sync::atomic::AtomicBool::new(false),
                &read_err,
                &mut self.ctx,
            )
            .unwrap();
        self.app
            .settle_typed_ahead(&mut self.ctx, &mut self.terminal, &self.fg);
        self.app.settle_folders();
    }

    /// Type `keys`, `\n` being `Enter`.
    pub fn keys(&mut self, keys: &str) {
        for c in keys.chars() {
            self.press(match c {
                '\n' => KeyCode::Enter,
                '\u{1b}' => KeyCode::Esc,
                c => KeyCode::Char(c),
            });
        }
    }

    pub fn run(&mut self, effects: Vec<Effect>) {
        self.app.run_effects(effects, &mut self.terminal, &self.fg);
    }

    /// A frame shows what there is, a folder's failure to open too.
    pub fn frame(&mut self) {
        self.app.note_failure_drawn(self.app.runtime.inputs_handled);
    }

    /// Type `keys` at what a frame shows, then land the folder they open.
    pub fn go(&mut self, keys: &str) {
        self.frame();
        self.app.state.flash = None;
        self.keys(keys);
        let then = self.app.land_open_folders();
        self.run(then);
        self.app
            .settle_typed_ahead(&mut self.ctx, &mut self.terminal, &self.fg);
    }

    /// `:cd` to the host's `~/srv`.
    pub fn far(&mut self) {
        let to = format!(":cd {}:{}\n", self.scene.name, self.srv.display());
        self.go(&to);
        assert_eq!(self.title(), self.named("srv"), "{}", self.said());
    }

    /// `path` of the host's home, as the title names it.
    pub fn named(&self, path: &str) -> String {
        let home = self.srv.parent().unwrap();
        format!("{}:{}", self.scene.name, home.join(path).display())
    }

    pub fn title(&self) -> String {
        self.app.header_parts().0
    }

    pub fn said(&self) -> String {
        self.app.flash_text().unwrap_or_default().to_string()
    }

    pub fn rows(&self) -> Vec<String> {
        let rows = &self.app.state.cur().rows;
        rows.iter().map(|r| r.display.clone()).collect()
    }

    pub fn under(&self) -> String {
        let col = self.app.state.cur();
        col.rows[col.cursor.index].display.clone()
    }

    pub fn on(&mut self, name: &str) {
        let at = self.rows().iter().position(|row| row == name);
        self.app.state.cur_mut().cursor.index = at.unwrap_or_else(|| panic!("no row {name}"));
    }
}

/// Run `test` in a column whose host is `name`.
pub(super) fn with_column(name: &'static str, test: impl FnOnce(&mut Column)) {
    let Some(scene) = Scene::new(name) else {
        return;
    };
    scene.run(|scene| test(&mut Column::new(scene)));
}

/// The list's own keys work there: moving, entering, climbing, filtering,
/// sorting, a file in the pager, and the ways back.
#[test]
fn a_column_browses_a_folder_on_a_host() {
    with_column("fc-browse", |on| {
        on.far();
        assert_eq!(on.rows(), ["sub/", "a.rs", "b.txt", "link"]);
        on.keys("j");
        assert_eq!(on.under(), "a.rs");
        on.keys("G");
        assert_eq!(on.under(), "link");
        on.keys("gg/b.t\n");
        assert_eq!(on.under(), "b.txt");
        on.keys("=*.rs\n");
        assert_eq!(on.rows(), ["a.rs"]);
        on.keys("=\n");
        assert_eq!(on.rows().len(), 4);

        on.on("a.rs");
        for key in ["\n", "e"] {
            on.go(key);
            let (title, _, text) = files::paged(&on.app);
            assert_eq!((title, text.as_str()), (on.named("srv/a.rs"), "one\ntwo\n"));
            on.app.clear_pager();
        }

        on.on("sub/");
        on.go("\n");
        assert_eq!(on.title(), on.named("srv/sub"), "{}", on.said());
        assert_eq!(on.rows(), ["inner.txt"]);
        on.go("u");
        assert_eq!((on.title(), on.under()), (on.named("srv"), "sub/".into()));
        on.on("link");
        on.go("\n");
        assert_eq!(on.title(), on.named("srv/sub"), "a link is followed there");
        on.go(":cd ..\n");
        assert_eq!(on.title(), on.named("srv"));

        on.go(&format!(":cd :{}\n", on.here.display()));
        assert_eq!(on.app.state.cur().listing.dir, on.here);
        on.go("''");
        assert_eq!(on.title(), on.named("srv"), "{}", on.said());
        on.go("''");
        assert_eq!(on.app.state.cur().listing.dir, on.here);

        on.go(&format!(":cd {}:\n", on.scene.name));
        assert_eq!(on.title(), on.named("").trim_end_matches('/'));
        for _ in 0..40 {
            on.go("u");
        }
        assert_eq!(
            on.title(),
            format!("{}:/", on.scene.name),
            "it stops at `/`"
        );
    });
}

/// A name spyc doesn't know as a host is said, with what to do. A local folder
/// of that name wins, as itself and as `./name:`.
#[test]
fn a_local_folder_named_like_a_host_wins() {
    with_column("fc-names", |on| {
        on.go(":cd nowhere:/srv\n");
        let said = on.said();
        assert!(
            said.contains("nowhere") && said.contains(":remote add"),
            "{said}"
        );
        assert_eq!(on.app.state.cur().listing.dir, on.here);

        let own = on.here.join("fc-names:");
        std::fs::create_dir(&own).unwrap();
        for typed in ["fc-names:", "./fc-names:"] {
            on.go(&format!(":cd {typed}\n"));
            assert_eq!(
                on.app.state.cur().listing.dir,
                own,
                "{typed}: {}",
                on.said()
            );
            on.go("u");
        }
        assert!(
            crate::remote::ssh::hosts().connected("fc-names").is_none(),
            "a local name connected the host"
        );
    });
}

/// Each key that would write, run a program or pick is refused in one sentence
/// naming the host, though the path is one here too.
#[test]
fn a_key_that_would_act_on_the_file_is_refused() {
    with_column("fc-refuse", |on| {
        on.far();
        on.on("a.rs");
        let col = |on: &Column| on.app.state.cur().picks.len();
        for keys in [
            "R",
            "dd",
            "M",
            "c",
            "O",
            "yy",
            "Y",
            "p",
            "z",
            "i",
            "t",
            "T",
            "+",
            "!",
            ";",
            "$",
            "V",
            "D",
            " m",
            "Ha",
            "Hx",
            "gd",
            "gb",
            "gM",
            "gw",
            "gP",
            "gS",
            ":!touch ran\n",
            ":;touch ran\n",
            ":exec\n",
            ":grep one\n",
            ":make\n",
            ":chmod 600\n",
            ":project .\n",
            ":startdir .\n",
            ":archive a.tar b.txt\n",
            ":undo\n",
            ":diff\n",
        ] {
            on.app.state.flash = None;
            on.go(keys);
            let said = on.said();
            let refused = said.contains("can't ") && said.contains(" fc-refuse");
            assert!(refused, "{keys:?} said {said:?}");
            assert!(matches!(on.app.state.mode, Mode::Normal), "{keys:?} asks");
            assert_eq!(on.title(), on.named("srv"), "{keys:?} moved");
            assert_eq!(col(on), 0, "{keys:?} picked");
            assert!(on.app.state.inventory.items().next().is_none(), "{keys:?}");
            on.keys("\u{1b}");
        }
        assert_eq!(
            std::fs::read_to_string(on.srv.join("a.rs")).unwrap(),
            "one\ntwo\n"
        );
        assert!(!on.srv.join("ran").exists() && !on.here.join("ran").exists());
        assert!(on.app.runtime.project().pane_tabs.is_none(), "a tab opened");
    });
}

/// What goes by the column's folder outside the list goes by its last local
/// one: the process, the saved session and the folder of a new tab.
#[test]
fn a_far_folder_is_never_the_process_or_the_session_folder() {
    with_column("fc-saved", |on| {
        on.far();
        on.on("a.rs");
        assert_eq!(on.app.desired_process_cwd(), on.here);
        assert_eq!(
            on.app
                .state
                .pane_cwd_for(crate::config::NewTabCwd::BrowseDir),
            on.here
        );
        let project = on.app.closed_snapshot(on.app.state.active).project;
        assert_eq!(project.left_cwd.as_deref(), Some(on.here.as_path()));
        assert!(project.left_column.is_none(), "a far cursor was saved");
        let context = on.app.snapshot_context();
        assert!(
            !context.cwd.exists(),
            "an agent's read finds {:?}",
            context.cwd
        );
        assert!(context.search_root.is_none(), "{:?}", context.search_root);
        assert_eq!(
            on.app.state.tool_root(crate::app::state::Side::Left),
            on.here
        );

        // Nothing that reads a folder again asks the host or empties the list.
        let rows = on.rows();
        on.app.state.refresh_listing();
        on.app.reread_columns();
        on.app.spawn_listing_refresh();
        on.app.land_open_folders();
        assert_eq!((on.rows(), on.title()), (rows, on.named("srv")));
    });
}

/// A slow host leaves the old folder in the column, which `Esc` keeps. A folder
/// that can't be shown says what it is, and never as an empty one. With the
/// link gone moving about makes no other; a typed `:cd host:` does.
#[test]
fn a_slow_a_lost_and_an_odd_folder_each_say_so() {
    with_column("fc-odd", |on| {
        on.far();
        let held = on.scene.ssh.hold_far("id", "");
        on.on("sub/");
        on.app.state.flash = None;
        on.keys("\n");
        held.wait_began(|| on.scene.ssh.said());
        assert_eq!(
            on.title(),
            on.named("srv"),
            "it left before the host answered"
        );
        if let Some(opening) = on.app.state.cur_mut().opening.as_mut() {
            opening.shown = true;
        }
        let notice = on.app.folder_notice().expect("the prompt row says so");
        assert!(notice.contains(&on.named("srv/sub")), "{notice}");
        on.keys("\u{1b}");
        assert!(on.said().starts_with("cancelled opening"), "{}", on.said());
        assert_eq!((on.title(), on.rows().len()), (on.named("srv"), 4));
        held.go();
        held.remove();
        on.app.land_open_folders();

        let shut = on.srv.join("shut");
        std::fs::create_dir(&shut).unwrap();
        let mode = |m| std::os::unix::fs::PermissionsExt::from_mode(m);
        std::fs::set_permissions(&shut, mode(0)).unwrap();
        std::os::unix::fs::symlink("round", on.srv.join("round")).unwrap();
        for (path, why) in [
            ("gone", "isn't there"),
            ("a.rs", "isn't a folder"),
            ("shut", "can't be read by your user there"),
            ("round", "leads back to itself"),
        ] {
            let to = format!(":cd {}:{}\n", on.scene.name, on.srv.join(path).display());
            on.go(&to);
            assert!(on.said().contains(why), "{path}: {}", on.said());
            assert_eq!(on.title(), on.named("srv"), "{path}");
        }
        std::fs::set_permissions(&shut, mode(0o700)).unwrap();

        crate::remote::ssh::hosts().end(on.scene.name);
        on.on("sub/");
        on.go("\n");
        assert!(
            on.said().contains(":remote connect fc-odd"),
            "{}",
            on.said()
        );
        assert_eq!(on.title(), on.named("srv"));
        assert!(crate::remote::ssh::hosts().connected("fc-odd").is_none());
        on.far();
    });
}

/// A host's folder is said to be empty once it came and holds nothing, and not
/// the one here that is left while it is on its way.
#[test]
fn a_far_folder_is_empty_only_once_it_came() {
    let says = |on: &mut Column| {
        let drawn = crate::app::harness_tests::clicks::drawn(&mut on.app);
        let cells = drawn.content.iter().map(ratatui::buffer::Cell::symbol);
        cells.collect::<String>().contains("This folder is empty")
    };
    with_column("fc-empty", |on| {
        // A first time there, which connects the host.
        on.far();
        std::fs::create_dir(on.srv.join("bare")).unwrap();
        std::fs::create_dir(on.here.join("bare-here")).unwrap();
        on.app.state.chdir(&on.here.join("bare-here")).unwrap();
        assert!(says(on), "premise: a folder here");
        let to = format!(":cd {}:{}/bare\n", on.scene.name, on.srv.display());
        let held = on.scene.ssh.hold_far_back("id");
        on.keys(&to);
        held.wait_began(|| on.scene.ssh.said());
        let opening = on.app.state.cur_mut().opening.as_mut();
        opening.expect("premise: it opens").shown = true;
        assert!(!says(on), "said before it came");
        held.go();
        held.remove();
        on.app.land_open_folders();
        assert_eq!(on.title(), on.named("srv/bare"), "{}", on.said());
        assert!(says(on), "not said once it came");
    });
}

/// Names are the host's to choose: each shows harmlessly on one row, is entered
/// as the bytes it is, and none leads out of the folder.
#[test]
fn a_name_that_is_a_trick_is_shown_as_what_it_is() {
    with_column("fc-names2", |on| {
        for name in ["a\u{1b}[2Jb", "two\nlines", "$(touch ran)", "it's", "-rf"] {
            std::fs::create_dir(on.srv.join(name)).unwrap();
            std::fs::write(on.srv.join(name).join("in"), "").unwrap();
        }
        on.far();
        let rows = on.rows();
        assert_eq!(rows.len(), 9, "{rows:?}");
        assert!(
            !rows.iter().any(|r| r.contains(['\u{1b}', '\n'])),
            "{rows:?}"
        );
        for (at, named) in rows.iter().enumerate() {
            on.app.state.cur_mut().cursor.index = at;
            let row = &on.app.state.cur().rows[at];
            if row.kind != crate::fs::EntryKind::Dir || row.display == "sub/" {
                continue;
            }
            on.go("\n");
            assert_eq!(on.rows(), ["in"], "{:?}: {}", named, on.said());
            assert!(!on.title().contains(['\u{1b}', '\n']), "{:?}", on.title());
            on.go("u");
            assert_eq!(on.under(), *named);
        }
        assert!(!on.srv.join("ran").exists(), "a shell there read a name");
    });
}

/// The top line names the host's folder and says that it is only read, at both
/// widths, a production host by its mark too. A refusal and a slow folder are
/// said below the list.
#[test]
fn the_screen_says_where_the_column_is() {
    with_column("box", |on| {
        let width_of = |on: &mut Column, width: u16| {
            let buf = super::super::projects_attention::draw(&mut on.app, width);
            let row = |y| (0..width).map(|x| buf[(x, y)].symbol()).collect::<String>();
            (0..buf.area.height).map(row).collect::<Vec<_>>()
        };
        let shows = |on: &mut Column, what: &str, needles: &[&str]| {
            for width in [80, 160] {
                let rows = width_of(on, width);
                println!("--- {what}, {width} wide");
                for row in &rows {
                    println!("{}", row.trim_end());
                }
                let all = rows.join("\n");
                for needle in needles {
                    assert!(
                        all.contains(needle),
                        "{what} at {width}: no {needle:?}\n{all}"
                    );
                }
            }
        };
        on.far();
        on.app.state.flash = None;
        shows(on, "a far folder", &["box:/", "/srv", "read only", "a.rs"]);
        on.on("a.rs");
        on.go("dd");
        shows(on, "a refusal", &["only looks at files"]);
        let held = on.scene.ssh.hold_far("id", "");
        on.on("sub/");
        on.app.state.flash = None;
        on.keys("\n");
        held.wait_began(|| on.scene.ssh.said());
        if let Some(opening) = on.app.state.cur_mut().opening.as_mut() {
            opening.shown = true;
        }
        shows(on, "a slow folder", &["opening (Esc gives up)", "a.rs"]);
        on.keys("\u{1b}");
        held.go();
        held.remove();
        on.app.land_open_folders();
        let remote = &mut on.app.state.active_project_mut().config.remote;
        remote.production.insert("box".into());
        shows(on, "a production host", &["\u{25b2} read only"]);
    });
}

/// What isn't a key of the list is refused there too: a binding of the user's,
/// and an agent is told where the user is.
#[test]
fn a_binding_and_an_agent_are_refused_there() {
    use crate::keymap::BoundAction;
    with_column("fc-others", |on| {
        on.far();
        for bound in [
            BoundAction::UnixCmd("touch ran".into()),
            BoundAction::PatternPick("*".into()),
            BoundAction::Command("!touch ran".into()),
        ] {
            on.app.state.flash = None;
            let effects = on.app.apply_user(&bound).unwrap();
            assert!(effects.is_empty(), "{bound:?}");
            let said = on.said();
            let refused = said.contains("can't ") && said.contains(" fc-others");
            assert!(refused, "{bound:?}: {said}");
        }
        assert!(on.app.state.cur().picks.is_empty());

        let context = on.app.snapshot_context();
        assert_eq!(context.on_another_host, Some(on.named("srv")));
    });
}
