//! `:attach project` and `:attach tab` of a session a terminal has are asked
//! about first (`app::project_move::take_ask`). The other session's jar and spyc
//! are stand-ins here; the move through real ones is
//! `tests/jar_adopt/moves.rs`'s.

use std::io::{BufRead as _, Read as _, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use spyc_jar::proto::{self, Msg};

use super::super::project_move::cmd_attach;
use super::jar_start::short_dir;
use super::*;
use crate::fork_lock::Fork as _;
use crate::state::sessions::{Manifest, load_manifests, save_session_durably};

/// A process that runs until dropped: a session's spyc, or a terminal's client.
struct Program(std::process::Child);

impl Program {
    fn start() -> Self {
        let child = std::process::Command::new("sleep").arg("600").fork_spawn();
        Self(child.expect("sleep starts"))
    }

    fn pid(&self) -> u32 {
        self.0.id()
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The pid of a process that has ended.
fn ended_pid() -> u32 {
    let mut child = std::process::Command::new("true").fork_spawn().unwrap();
    child.wait().unwrap();
    child.id()
}

type Fields = Vec<(String, String)>;

/// The session `SAGE`, run by another spyc: its jar says what the test has it
/// say, and its spyc lets it go when asked, as a real one does.
struct Sage {
    says: Arc<Mutex<Fields>>,
    spyc: Program,
    /// How often its spyc was asked to let it go.
    asked: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    sockets: [PathBuf; 2],
    served: Vec<std::thread::JoinHandle<()>>,
}

impl Sage {
    fn says(&self, spyc: u32, owner: &[(&str, String)]) {
        let mut fields = vec![("program_pid".to_string(), spyc.to_string())];
        fields.extend(owner.iter().map(|(k, v)| ((*k).to_string(), v.clone())));
        *self.says.lock().unwrap() = fields;
    }

    fn attached_by(&self, client: u32) {
        let owner = [
            ("owner", "connected".into()),
            ("owner_pid", client.to_string()),
        ];
        self.says(self.spyc.pid(), &owner);
    }

    /// No client, for the reason `left`.
    fn unattached(&self, left: &str) {
        let owner = [
            ("owner", "none for 3 s".into()),
            ("owner_left", left.into()),
        ];
        self.says(self.spyc.pid(), &owner);
    }

    fn asked(&self) -> usize {
        self.asked.load(SeqCst)
    }

    /// Serve each connection to `socket` until the test ends.
    fn serve(&mut self, socket: &Path, answer: impl Fn(UnixStream) + Send + 'static) {
        let listener = UnixListener::bind(socket).unwrap();
        let stop = Arc::clone(&self.stop);
        self.served.push(std::thread::spawn(move || {
            while let Ok(conn) = crate::fork_lock::accept_unforked(&listener) {
                if stop.load(SeqCst) {
                    return;
                }
                let _ = conn.set_read_timeout(Some(Duration::from_secs(5)));
                answer(conn);
            }
        }));
    }
}

impl Drop for Sage {
    fn drop(&mut self) {
        self.stop.store(true, SeqCst);
        for (socket, served) in self.sockets.iter().zip(self.served.drain(..)) {
            let _ = UnixStream::connect(socket);
            let _ = served.join();
        }
    }
}

/// A jar's answer to a lookup: `says`.
fn describe(mut conn: UnixStream, says: &Mutex<Fields>) {
    let Ok(Some(Msg::Hello { .. })) = proto::read_msg(&mut conn) else {
        return;
    };
    let welcome = Msg::Welcome {
        version: proto::VERSION,
        child_pid: 0,
        head: 0,
        base: 0,
        rows: 24,
        cols: 80,
    };
    if proto::write_msg(&mut conn, &welcome).is_ok()
        && matches!(proto::read_msg(&mut conn), Ok(Some(Msg::Describe)))
    {
        let fields = says.lock().unwrap().clone();
        let _ = proto::write_msg(&mut conn, &Msg::Description { fields });
    }
}

/// A spyc's answer to `spyc/release`: `session` saved as no running spyc's.
fn let_go(mut conn: UnixStream, state: &Path, session: &Manifest) {
    let mut reader = std::io::BufReader::new(conn.try_clone().unwrap());
    let mut length = 0;
    let mut header = String::new();
    while reader.read_line(&mut header).is_ok_and(|n| n > 2) {
        if let Some(n) = header.strip_prefix("Content-Length:") {
            length = n.trim().parse().unwrap();
        }
        header.clear();
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    assert!(String::from_utf8_lossy(&body).contains("spyc/release"));
    let session = Manifest {
        pid: None,
        ..session.clone()
    };
    crate::state::with_state_root(state, || save_session_durably(&session)).unwrap();
    let body = format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{{\"session\":{}}}}}",
        session.id
    );
    let _ = write!(conn, "Content-Length: {}\r\n\r\n{body}", body.len());
}

/// A spyc with one project open, and `SAGE` run by another, holding a project
/// for each of `tabs` with so many tabs, attached in a terminal that runs.
fn beside_sage(tabs: &[usize], test: impl FnOnce(&mut App, &Sage, &mut Manifest)) {
    let tmp = short_dir();
    let base = std::fs::canonicalize(tmp.path()).unwrap();
    let (state, run) = (base.join("state"), base.join("run"));
    let (sessions, tokens) = (run.join("s"), state.join("jar-tokens"));
    let (here, home) = (base.join("here"), base.join("home"));
    for dir in [&here, &home, &sessions, &tokens] {
        std::fs::create_dir_all(dir).unwrap();
    }
    for private in [&state, &run, &sessions, &tokens] {
        std::fs::set_permissions(private, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    crate::config::with_home_root(&home, || {
        crate::state::with_state_root(&state, || {
            let mut app = App::test_app_in_jars(here.clone(), &tmp);
            let home = app.state.active;
            app.ready_test_project(home, &here);
            let spyc = Program::start();
            let mut saved = saved_sage(&mut app, &base, tabs);
            saved.pid = Some(spyc.pid());
            save_session_durably(&saved).unwrap();
            let token = tokens.join("SAGE");
            std::fs::write(&token, "a-token").unwrap();
            std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).unwrap();

            let (root, mcp) = (
                state.clone(),
                state.join(format!("mcp-{}.sock", spyc.pid())),
            );
            let jar = sessions.join("SAGE.sock");
            let mut sage = Sage {
                says: Arc::default(),
                spyc,
                asked: Arc::default(),
                stop: Arc::default(),
                sockets: [jar.clone(), mcp.clone()],
                served: Vec::new(),
            };
            sage.attached_by(std::process::id());
            let says = Arc::clone(&sage.says);
            sage.serve(&jar, move |conn| describe(conn, &says));
            let (asked, session) = (Arc::clone(&sage.asked), saved.clone());
            sage.serve(&mcp, move |conn| {
                asked.fetch_add(1, SeqCst);
                let_go(conn, &root, &session);
            });
            app.runtime.sessions_dir = Some(sessions.clone());
            test(&mut app, &sage, &mut saved);
        });
    });
}

/// `SAGE` as its spyc saves it.
fn saved_sage(app: &mut App, base: &Path, tabs: &[usize]) -> Manifest {
    let mut saved: Option<Manifest> = None;
    for (n, tabs) in tabs.iter().enumerate() {
        let dir = base.join(format!("there-{n}"));
        std::fs::create_dir(&dir).unwrap();
        let project = app.add_test_project(&dir);
        let mut one = app.moved_manifest(project, "SAGE");
        app.forget_project(project, "it is another spyc's");
        one.projects[0].tabs = vec![cat_in(&dir); *tabs];
        match &mut saved {
            Some(saved) => saved.projects.append(&mut one.projects),
            None => saved = Some(one),
        }
    }
    saved.expect("a project")
}

fn cat_in(dir: &Path) -> crate::state::sessions::SavedTab {
    let tab = serde_json::json!({ "command": "cat", "label": "cat", "cwd": dir });
    serde_json::from_value(tab).unwrap()
}

/// What the loop does once `:attach`'s worker has landed, the tabs it brought
/// started: whether it asks.
fn landed(app: &mut App) -> Option<String> {
    crate::patience::until("the look to land", Duration::from_millis(20), || {
        app.apply_attach_releases()
    });
    app.offer_take_session();
    app.land_starting_tabs();
    question(app)
}

fn question(app: &App) -> Option<String> {
    match &app.state.mode {
        Mode::Prompting(p) => Some(p.prefix.clone()),
        Mode::Normal => None,
    }
}

fn attach(app: &mut App, what: &str) -> Option<String> {
    app.state.flash = None;
    cmd_attach(app, what);
    landed(app)
}

/// A key pressed with what is up now drawn.
fn press(app: &mut App, code: KeyCode) {
    app.note_frame_drawn(app.runtime.inputs_handled);
    typed_ahead(app, code);
}

/// A key typed before a frame showed what is up now, taken by the loop.
fn typed_ahead(app: &mut App, code: KeyCode) {
    app.runtime.inputs_handled += 1;
    app.handle_input(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)))
        .unwrap();
}

fn flash(app: &App) -> String {
    app.flash_text().unwrap_or_default().to_string()
}

fn tabs_here(app: &App) -> usize {
    let tabs = app.runtime.project().pane_tabs.as_ref();
    tabs.map_or(0, crate::pane::PaneTabs::len)
}

#[test]
fn a_session_in_a_live_terminal_is_asked_about_and_a_yes_brings_its_projects() {
    beside_sage(&[1, 2], |app, sage, _| {
        let asked = attach(app, "project SAGE").expect("taken with nothing asked");
        for said in [
            "SAGE is open in another terminal",
            "2 projects and 3 tabs",
            "Bring its projects here?",
            "closes there",
        ] {
            assert!(asked.contains(said), "{said:?} isn't in {asked:?}");
        }
        assert_eq!(sage.asked(), 0, "asked for before the user said yes");
        press(app, KeyCode::Char('y'));
        assert_eq!(landed(app), None, "asked twice");
        assert_eq!(sage.asked(), 1);
        assert_eq!(app.state.open_projects().count(), 3, "{}", flash(app));
        assert!(flash(app).contains("attached SAGE's projects"));
    });
}

#[test]
fn attach_tab_asks_and_a_yes_brings_its_tabs() {
    beside_sage(&[2], |app, sage, _| {
        let asked = attach(app, "tab SAGE").expect("taken with nothing asked");
        assert!(asked.contains("1 project and 2 tabs"), "{asked}");
        assert!(asked.contains("into the project in view?"), "{asked}");
        press(app, KeyCode::Char('Y'));
        assert_eq!(landed(app), None);
        assert_eq!((sage.asked(), tabs_here(app)), (1, 2), "{}", flash(app));
    });
}

/// Any key but `y` leaves the session with its terminal, its file as it was and
/// this spyc too, and it can be asked for again.
#[test]
fn anything_but_a_yes_leaves_both_as_they_were() {
    beside_sage(&[2], |app, sage, saved| {
        for (what, key) in [
            ("project SAGE", KeyCode::Char('n')),
            ("tab SAGE", KeyCode::Enter),
            ("project SAGE", KeyCode::Esc),
            ("tab SAGE", KeyCode::Char(' ')),
        ] {
            assert!(attach(app, what).is_some(), "{key:?}: {}", flash(app));
            press(app, key);
            assert_eq!(question(app), None, "{key:?} left the question up");
            assert!(
                flash(app).contains("SAGE stays where it is"),
                "{}",
                flash(app)
            );
            assert!(!app.offer_take_session(), "asked again");
            assert_eq!((sage.asked(), tabs_here(app)), (0, 0), "{key:?}");
            assert_eq!(app.state.open_projects().count(), 1);
            let there = load_manifests().into_iter().find(|m| m.id == saved.id);
            assert_eq!(there.and_then(|m| m.pid), saved.pid);
        }
    });
}

/// Detached, its connection closed, or its client's process ended while the jar
/// still names it: nothing is asked.
#[test]
fn a_session_no_live_terminal_has_is_taken_unasked() {
    type State = fn(&Sage);
    let free: [(&str, State); 3] = [
        ("detached", |sage| sage.unattached("detached")),
        ("closed", |sage| sage.unattached("closed")),
        ("a dead client", |sage| sage.attached_by(ended_pid())),
    ];
    for (which, state) in free {
        beside_sage(&[1], |app, sage, _| {
            state(sage);
            assert_eq!(attach(app, "tab SAGE"), None, "{which}: asked");
            let said = flash(app);
            assert_eq!((sage.asked(), tabs_here(app)), (1, 1), "{which}: {said}");
        });
    }
}

/// A client dropped for its silence, as when its computer sleeps, attaches
/// again by itself: it has the session still.
#[test]
fn a_session_whose_terminal_fell_silent_is_asked_about() {
    beside_sage(&[1], |app, sage, _| {
        sage.unattached("silent");
        assert!(attach(app, "project SAGE").is_some());
        assert_eq!(sage.asked(), 0);
    });
}

/// A `y` is for what the question showed: a session changed since stays where it
/// is, saying so, and can be asked for again.
#[test]
fn a_yes_takes_no_session_that_has_changed_since() {
    let other = Program::start();
    let pid = other.pid();
    let attached = |client: u32| {
        [
            ("owner", "connected".into()),
            ("owner_pid", client.to_string()),
        ]
    };
    let me = std::process::id();
    type Change<'a> = &'a dyn Fn(&Sage, &mut Manifest);
    let ended = "it ended or started again";
    let changes: [(&str, &str, Change); 5] = [
        (
            "another terminal",
            "the terminal that has it changed",
            &|sage, _| sage.attached_by(pid),
        ),
        ("another spyc", ended, &|sage, _| {
            sage.says(pid, &attached(me));
        }),
        ("another spyc, detached", ended, &|sage, _| {
            sage.says(pid, &[]);
        }),
        ("ended", "its jar stopped naming its spyc", &|sage, _| {
            sage.says.lock().unwrap().clear();
        }),
        (
            "another tab",
            "the projects or tabs it holds changed",
            &|_, saved| {
                let one = saved.projects[0].tabs[0].clone();
                saved.projects[0].tabs.push(one);
                save_session_durably(saved).unwrap();
            },
        ),
    ];
    for (which, why, change) in changes {
        beside_sage(&[1], |app, sage, saved| {
            assert!(attach(app, "tab SAGE").is_some(), "{which}: not asked");
            change(sage, saved);
            press(app, KeyCode::Char('y'));
            app.state.flash = None;
            assert_eq!(landed(app), None, "{which}");
            let said = flash(app);
            assert_eq!((sage.asked(), tabs_here(app)), (0, 0), "{which}: {said}");
            assert!(
                said.contains(&format!("{why}, so nothing moved")),
                "{which}: {said}"
            );
            sage.attached_by(me);
            assert!(attach(app, "tab SAGE").is_some(), "{which}: not again");
        });
    }
}

/// One that has ended by the `y`, or that a third spyc took, isn't said to stay
/// where it is.
#[test]
fn a_yes_to_a_session_that_has_gone_says_so() {
    beside_sage(&[1], |app, sage, saved| {
        for its_jar_goes in [false, true] {
            sage.attached_by(std::process::id());
            assert!(attach(app, "tab SAGE").is_some(), "premise: {}", flash(app));
            let (socket, aside) = (&sage.sockets[0], sage.sockets[0].with_extension("gone"));
            if its_jar_goes {
                std::fs::rename(socket, &aside).unwrap();
            } else {
                let ended = [("exit", "0".to_string())];
                sage.says(saved.pid.unwrap(), &ended);
            }
            press(app, KeyCode::Char('y'));
            app.state.flash = None;
            assert_eq!(landed(app), None);
            if its_jar_goes {
                std::fs::rename(&aside, socket).unwrap();
            }
            let said = flash(app);
            assert!(
                said.contains("it can't be reached any more"),
                "{its_jar_goes}: {said}"
            );
            assert!(
                !said.contains("stays where it is"),
                "{its_jar_goes}: {said}"
            );
            assert_eq!((sage.asked(), tabs_here(app)), (0, 0), "{said}");
        }
    });
}

/// `:attach tab` brings the tabs of one project. A session that has two by the
/// `y`, though its terminal let it go, stays, and is `:attach project`'s.
#[test]
fn a_yes_for_tabs_takes_no_session_that_has_two_projects_since() {
    beside_sage(&[1, 1], |app, sage, saved| {
        let both = saved.clone();
        saved.projects.truncate(1);
        save_session_durably(saved).unwrap();
        assert!(attach(app, "tab SAGE").is_some(), "premise: {}", flash(app));
        sage.unattached("detached");
        save_session_durably(&both).unwrap();
        press(app, KeyCode::Char('y'));
        app.state.flash = None;
        assert_eq!(landed(app), None);
        let said = flash(app);
        assert_eq!((sage.asked(), tabs_here(app)), (0, 0), "{said}");
        assert!(said.contains("projects or tabs it holds changed"), "{said}");
        cmd_attach(app, "tab SAGE");
        assert!(flash(app).contains("holds 2 projects"), "{}", flash(app));
    });
}

/// The look reads the session's last save, which can be a moment behind it: a
/// second project it was let go with opens beside the others, and isn't lost
/// into the project in view.
#[test]
fn a_second_project_a_save_didnt_name_yet_comes_as_a_project() {
    beside_sage(&[1, 1], |app, sage, saved| {
        saved.projects.truncate(1);
        save_session_durably(saved).unwrap();
        assert!(attach(app, "tab SAGE").is_some(), "premise: {}", flash(app));
        press(app, KeyCode::Char('y'));
        assert_eq!(landed(app), None);
        assert_eq!(sage.asked(), 1, "premise: {}", flash(app));
        assert_eq!(app.state.open_projects().count(), 3, "{}", flash(app));
    });
}

/// `:attach` lists each session as the question has it.
#[test]
fn the_list_says_who_has_a_session_as_the_question_does() {
    beside_sage(&[1], |app, sage, _| {
        let listed = |app: &mut App| {
            cmd_attach(app, "");
            let pager = app.view.project_mut().pager.take().expect("the list");
            let text = pager.source_yank_text(false);
            let row = text.lines().find(|l| l.starts_with("SAGE"));
            row.unwrap_or_else(|| panic!("{text}")).to_string()
        };
        assert!(listed(app).contains("attached"), "premise");
        sage.unattached("silent");
        assert!(listed(app).contains(" attached "), "{}", listed(app));
        sage.attached_by(ended_pid());
        assert!(listed(app).contains(" detached "), "{}", listed(app));
        sage.unattached("detached");
        assert!(listed(app).contains(" detached "), "{}", listed(app));
    });
}

/// A terminal that let the session go while the question was up closes nothing.
#[test]
fn a_yes_holds_once_the_terminal_has_gone() {
    beside_sage(&[1], |app, sage, _| {
        assert!(attach(app, "tab SAGE").is_some());
        sage.unattached("detached");
        press(app, KeyCode::Char('y'));
        assert_eq!(landed(app), None);
        assert_eq!((sage.asked(), tabs_here(app)), (1, 1), "{}", flash(app));
    });
}

/// The look ends whenever it does: the question waits for the prompt that is
/// open, and takes no key typed before it was drawn.
#[test]
fn the_question_waits_for_an_open_prompt_and_for_its_frame() {
    beside_sage(&[1], |app, sage, _| {
        cmd_attach(app, "project SAGE");
        app.state.mode = Mode::Prompting(Prompt::simple(PromptKind::MakeDir, "mkdir: "));
        assert_eq!(landed(app).as_deref(), Some("mkdir: "));
        app.state.mode = Mode::Normal;
        assert!(app.offer_take_session(), "never asked");
        let asked = question(app);
        for ahead in ['y', 'x'] {
            typed_ahead(app, KeyCode::Char(ahead));
            assert_eq!(question(app), asked, "{ahead:?} typed ahead answered it");
        }
        assert_eq!(sage.asked(), 0);
        press(app, KeyCode::Char('y'));
        assert_eq!(landed(app), None);
        assert_eq!(sage.asked(), 1);
    });
}

/// A `:attach` from `spyc -c` and one a key is bound to ask too.
#[test]
fn an_attach_from_the_command_line_or_a_bound_key_asks_too() {
    beside_sage(&[1], |app, sage, _| {
        app.queue_startup_commands(vec![":attach tab SAGE".into()]);
        assert!(app.settle_startup_commands().is_some(), "premise: it ran");
        assert!(landed(app).is_some(), "spyc -c: {}", flash(app));
        press(app, KeyCode::Char('n'));
        let binding = crate::keymap::user::UserBinding {
            chord: crate::config::dsl::parse_key("<F8>").expect("a key"),
            action: crate::keymap::BoundAction::Command("attach project SAGE".into()),
        };
        app.state.active_project_mut().user_keymap.push(binding);
        press(app, KeyCode::F(8));
        assert!(landed(app).is_some(), "a bound key: {}", flash(app));
        assert_eq!(sage.asked(), 0);
    });
}
