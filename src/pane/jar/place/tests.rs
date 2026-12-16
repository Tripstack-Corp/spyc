//! The checks and sweeps of [`super`]: where this user's jars and sessions
//! are trusted, and which of their sockets and tokens are swept.

use crate::fork_lock::Fork;

use std::path::Path;
use std::time::Duration;

use super::*;

/// A place in `dir`, as `Place::for_this_user` lays one out.
fn place_in(dir: &Path) -> Place {
    Place {
        binary: dir.join("spyc-jar"),
        dirs: vec![dir.join("spyc"), dir.join("spyc").join("jars")],
        tokens: dir.join("tokens"),
        hold: HOLD,
        repaint_hold: Duration::from_secs(2),
    }
}

/// A socket at `path` whose jar is gone: its file left behind, its lock
/// free.
fn stale_socket(path: &Path) {
    drop(std::os::unix::net::UnixListener::bind(path).unwrap());
    std::fs::write(spyc_jar::lock::path(path), b"").unwrap();
    assert_eq!(socket_state(path), SocketState::Stale, "premise");
}

/// A session's jar that has gone is swept as a pane's is (the 3.0 review,
/// E7): its socket, its lock file and its token.
#[test]
fn a_gone_sessions_socket_and_token_are_swept() {
    let dir = super::super::test_dir::TestDir::new("ps");
    let place = place_in(dir.path());
    let sessions = place.prepare_sessions().unwrap();
    let socket = sessions.join("CUMIN_TEST.sock");
    stale_socket(&socket);
    let token = super::super::tokens::new().unwrap();
    super::super::tokens::save(&place, &socket, &token).unwrap();
    assert!(
        super::super::tokens::load(&place, &socket).is_some(),
        "premise"
    );

    sweep(&place, Duration::ZERO);

    assert!(!socket.exists(), "the gone session's socket is left");
    assert!(
        super::super::tokens::load(&place, &socket).is_none(),
        "the gone session's token is kept"
    );
}

/// A place finds the saved sessions where spyc saves them, from the tokens'
/// directory, whichever thread asks: a sweep on a start's worker thread
/// reads the same sessions as the loop.
#[test]
fn a_place_finds_the_saved_sessions_where_spyc_saves_them() {
    let dir = super::super::test_dir::TestDir::new("ps");
    crate::state::with_state_root(dir.path(), || {
        let place = Place {
            tokens: tokens_dir().unwrap(),
            ..place_in(dir.path())
        };
        assert_eq!(
            Some(place.saved_sessions()),
            crate::state::sessions::sessions_dir()
        );
    });
}

/// A gone jar's socket that a saved session names, a tab's, a closed
/// project's tab's or a task's, is left with its free lock file for the
/// take-back that session's restore makes, whichever spyc sweeps; one no
/// saved session names is taken. Once the session is saved again naming none
/// of them, the next sweep takes them all.
#[test]
fn a_sweep_leaves_a_gone_jar_a_saved_session_names_until_none_names_it() {
    use crate::state::sessions::{ClosedProject, Manifest, SavedTab, SavedTask, save_session};
    let dir = super::super::test_dir::TestDir::new("pn");
    crate::state::with_state_root(dir.path(), || {
        let place = place_in(dir.path());
        place.prepare().unwrap();
        let [tab, closed, task, unnamed] =
            ["tab", "closed", "task", "unnamed"].map(|n| place.socket(n));
        for socket in [&tab, &closed, &task, &unnamed] {
            stale_socket(socket);
        }
        let naming = |socket: &Path| -> SavedTab {
            serde_json::from_value(serde_json::json!({
                "command": "cat", "label": "cat", "cwd": "/tmp", "jar_socket": socket
            }))
            .unwrap()
        };
        let mut session = Manifest::one_project(1, 1, "S1", "/tmp", vec![naming(&tab)]);
        session.closed_projects.push(ClosedProject {
            closed_secs: 1,
            project: Manifest::one_project(2, 1, "S2", "/tmp", vec![naming(&closed)])
                .projects
                .remove(0),
        });
        session.tasks.push(SavedTask {
            title: "x".into(),
            cmd_display: "x".into(),
            jar_socket: task.clone(),
        });
        save_session(&session).unwrap();

        assert_eq!(
            sweep(&place, Duration::ZERO),
            1,
            "a sweep took a gone jar a saved session names, or left one none names"
        );
        assert!(
            !unnamed.exists(),
            "the socket no saved session names is left"
        );
        for socket in [&tab, &closed, &task] {
            assert_eq!(
                socket_state(socket),
                SocketState::Stale,
                "a gone jar a saved session names lost its socket or its free lock: {}",
                socket.display()
            );
        }

        save_session(&Manifest::one_project(1, 2, "S1", "/tmp", Vec::new())).unwrap();
        assert_eq!(
            sweep(&place, Duration::ZERO),
            3,
            "the gone jars no saved session names any more are left"
        );
        for socket in [&tab, &closed, &task] {
            assert!(
                !socket.exists() && !spyc_jar::lock::path(socket).exists(),
                "a gone jar no saved session names is left: {}",
                socket.display()
            );
        }
    });
}

/// A session saved as a crashed spyc's reads, no running spyc named, its
/// tasks the jars at `sockets`.
fn naming(id: u64, epoch: u64, sockets: &[&Path]) -> crate::state::sessions::Manifest {
    let mut session =
        crate::state::sessions::Manifest::one_project(id, epoch, "SWEPT_TEST", "/tmp", Vec::new());
    session.pid = None;
    session.process_started = None;
    session.tasks = sockets
        .iter()
        .map(|socket| crate::state::sessions::SavedTask {
            title: "x".into(),
            cmd_display: "x".into(),
            jar_socket: socket.to_path_buf(),
        })
        .collect();
    session
}

/// A place in `root` with one gone jar's socket in it, its lock free.
fn a_gone_jar_in(root: &Path) -> (Place, std::path::PathBuf) {
    let place = place_in(root);
    place.prepare().unwrap();
    let socket = place.socket("gone");
    stale_socket(&socket);
    (place, socket)
}

/// Whether a sweep left the gone jar at `socket`: its socket and free lock.
fn left(socket: &Path) -> bool {
    socket_state(socket) == SocketState::Stale
}

/// A saved session file cut short, as a save renamed into place before its
/// data reached the disk leaves it after a power cut: the sweep can't tell
/// which jars it names, so it keeps every gone jar (#1934).
#[test]
fn a_session_file_cut_short_keeps_every_gone_jar() {
    let dir = super::super::test_dir::TestDir::new("pc");
    crate::state::with_state_root(dir.path(), || {
        let (place, socket) = a_gone_jar_in(dir.path());
        crate::state::sessions::save_session(&naming(1, 1, &[&socket])).unwrap();
        let file = dir.path().join("sessions").join("1.json");
        let text = std::fs::read(&file).unwrap();
        std::fs::write(&file, &text[..text.len() / 2]).unwrap();

        let swept = sweep(&place, Duration::ZERO);

        assert!(
            left(&socket),
            "a sweep took a gone jar while a session file it couldn't read may name it: the file cut to half its length, swept {swept}"
        );
    });
}

/// The same, the session file empty.
#[test]
fn an_empty_session_file_keeps_every_gone_jar() {
    let dir = super::super::test_dir::TestDir::new("pe");
    crate::state::with_state_root(dir.path(), || {
        let (place, socket) = a_gone_jar_in(dir.path());
        crate::state::sessions::save_session(&naming(1, 1, &[&socket])).unwrap();
        std::fs::write(dir.path().join("sessions").join("1.json"), b"").unwrap();

        let swept = sweep(&place, Duration::ZERO);

        assert!(
            left(&socket),
            "a sweep took a gone jar while an empty session file may name it: swept {swept}"
        );
    });
}

/// A session a newer spyc saved, in a format this spyc doesn't know, is read
/// for its jars' sockets alone, its other fields passed over: the gone jar
/// it names is left for the newer spyc's restore, and one it doesn't name is
/// taken.
#[test]
fn a_session_a_newer_spyc_saved_keeps_the_gone_jars_it_names() {
    let dir = super::super::test_dir::TestDir::new("pv");
    crate::state::with_state_root(dir.path(), || {
        let (place, socket) = a_gone_jar_in(dir.path());
        let unnamed = place.socket("unnamed");
        stale_socket(&unnamed);
        let mut newer = serde_json::to_value(naming(1, 1, &[&socket])).unwrap();
        newer["version"] = serde_json::json!(crate::state::sessions::MANIFEST_VERSION + 1);
        newer["a_later_field"] = serde_json::json!({ "what": "a newer spyc's" });
        let sessions = dir.path().join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        std::fs::write(
            sessions.join("1.json"),
            serde_json::to_string_pretty(&newer).unwrap(),
        )
        .unwrap();

        let swept = sweep(&place, Duration::ZERO);

        assert!(
            left(&socket),
            "an older spyc's sweep took a gone jar a newer spyc's saved session names: swept {swept}"
        );
        assert!(
            !unnamed.exists(),
            "a gone jar no saved session names is left beside a newer spyc's session"
        );
    });
}

/// A sessions directory this user can't read keeps every gone jar: none of
/// its sessions can be read.
#[test]
fn an_unreadable_sessions_directory_keeps_every_gone_jar() {
    use std::os::unix::fs::PermissionsExt;
    let dir = super::super::test_dir::TestDir::new("pu");
    crate::state::with_state_root(dir.path(), || {
        let (place, socket) = a_gone_jar_in(dir.path());
        crate::state::sessions::save_session(&naming(1, 1, &[&socket])).unwrap();
        let sessions = dir.path().join("sessions");
        std::fs::set_permissions(&sessions, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::read_dir(&sessions).is_ok() {
            std::fs::set_permissions(&sessions, std::fs::Permissions::from_mode(0o700)).unwrap();
            eprintln!("skipped: this user (root) reads a directory of mode 000");
            return;
        }

        let swept = sweep(&place, Duration::ZERO);
        std::fs::set_permissions(&sessions, std::fs::Permissions::from_mode(0o700)).unwrap();

        assert!(
            left(&socket),
            "a sweep took a gone jar while the sessions directory couldn't be read: swept {swept}"
        );
    });
}

/// What an unreadable session file keeps is bounded: the prune ranks it by
/// its write time, like any other, so once `MAX_SESSIONS` newer saves have
/// pruned it, the next sweep takes the gone jars no readable session names.
#[test]
fn a_bad_session_file_keeps_gone_jars_only_until_newer_saves_prune_it() {
    let dir = super::super::test_dir::TestDir::new("pb");
    crate::state::with_state_root(dir.path(), || {
        let (place, socket) = a_gone_jar_in(dir.path());
        crate::state::sessions::save_session(&naming(1, 1, &[])).unwrap();
        let bad = dir.path().join("sessions").join("1.json");
        std::fs::write(&bad, b"").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&bad)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - Duration::from_secs(3600))
            .unwrap();
        sweep(&place, Duration::ZERO);
        assert!(
            left(&socket),
            "a sweep took a gone jar while a session file it couldn't read may name it"
        );

        for id in (2..).take(crate::state::sessions::MAX_SESSIONS) {
            crate::state::sessions::save_session(&naming(id, id, &[])).unwrap();
        }
        assert!(
            !bad.exists(),
            "the unreadable session file outlived {} newer saves",
            crate::state::sessions::MAX_SESSIONS
        );
        sweep(&place, Duration::ZERO);

        assert!(
            !socket.exists(),
            "a gone jar no readable session names is kept once the unreadable file was pruned"
        );
    });
}

/// A session that moves to a new file while a sweep reads the sessions, as
/// `:attach project` moves one (the new file saved and synced, then the old
/// one removed), named its gone jar on the disk before and after: the sweep
/// leaves it.
#[test]
fn a_session_moving_to_a_new_file_while_a_sweep_reads_keeps_its_gone_jar() {
    let dir = super::super::test_dir::TestDir::new("pm");
    crate::state::with_state_root(dir.path(), || {
        let (place, socket) = a_gone_jar_in(dir.path());
        crate::state::sessions::save_session(&naming(1, 1, &[&socket])).unwrap();
        let moved = socket.clone();
        crate::state::sessions::mid_read::after_listing_for_test(move || {
            crate::state::sessions::save_session_durably(&naming(2, 2, &[&moved])).unwrap();
            crate::state::sessions::remove_session(1).unwrap();
        });

        let swept = sweep(&place, Duration::ZERO);

        assert!(
            crate::state::sessions::load_manifests()
                .iter()
                .any(|m| m.tasks.iter().any(|t| t.jar_socket == socket)),
            "premise: the session moved, and names the jar on the disk"
        );
        assert!(
            left(&socket),
            "a sweep took a gone jar while the session naming it moved to a new file (saved, then the old removed), named on disk before and after: swept {swept}"
        );
    });
}

/// A session that names a gone jar's socket through a link to its directory,
/// as a spyc whose `TMPDIR` is spelled through one records it, names that jar.
#[test]
fn a_session_naming_a_socket_through_a_linked_directory_keeps_its_gone_jar() {
    let dir = super::super::test_dir::TestDir::new("pl");
    crate::state::with_state_root(dir.path(), || {
        let (place, socket) = a_gone_jar_in(dir.path());
        let alias = dir.path().join("alias");
        std::os::unix::fs::symlink(dir.path(), &alias).unwrap();
        let spelled = alias.join(socket.strip_prefix(dir.path()).unwrap());
        assert_eq!(
            socket_state(&spelled),
            SocketState::Stale,
            "premise: one socket, two spellings"
        );
        crate::state::sessions::save_session(&naming(1, 1, &[&spelled])).unwrap();

        let swept = sweep(&place, Duration::ZERO);

        assert!(
            left(&socket),
            "a sweep took a gone jar a saved session names through a link to its directory: swept {swept}"
        );
    });
}

/// The jar binary this build made ([`test_dir::built_jar`]).
fn built_jar() -> std::path::PathBuf {
    super::super::test_dir::built_jar()
}

/// A pane's program, `cat`, in a real jar in `place`.
fn jarred(place: &Place, cwd: &Path) -> crate::pane::pty_host::PtyHost {
    crate::pane::pty_host::PtyHost::spawn(crate::pane::pty_host::PtySpec {
        project_env: &[],
        shell: None,
        command: "exec cat",
        rows: 24,
        cols: 80,
        cwd,
        env: &[],
        term: "dumb",
        nudge_winch: false,
        debug_dump: false,
        exec_replace: false,
        capture_launch_env: false,
        record: None,
        record_process: None,
        earlier: crate::pane::earlier::Earlier::None,
        forget: crate::pane::earlier::Forget::default(),
        jar: Some(super::super::Spec {
            place: place.clone(),
            name: "trust-test".into(),
            adopt: None,
            adopt_process: None,
            retake: false,
            replay_from: None,
            exit_linger: None,
            watch: None,
        }),
        keep_unfinished: false,
    })
    .unwrap()
}

fn set_mode(dir: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode)).unwrap();
}

/// Poll until `done` holds; a clock never decides that it won't
/// ([`crate::patience`]).
fn eventually(what: &str, done: impl FnMut() -> bool) {
    crate::patience::until(what, Duration::from_millis(20), done);
}

/// A jar's directory another user could have made, or could write in, holds
/// no orphan of this spyc's (the 3.0 review, E2): the orphan finder reads
/// it as it reads none.
#[test]
fn the_orphan_finder_trusts_no_directory_open_to_others() {
    let dir = super::super::test_dir::TestDir::new("pt");
    let place = Place {
        binary: built_jar(),
        ..place_in(dir.path())
    };
    let host = jarred(&place, dir.path());
    let socket = host.jar_socket().unwrap().to_path_buf();
    host.sever_jar();
    std::mem::forget(host);
    eventually("the jar is an orphan", || {
        super::super::orphans::find(Some(place.clone()))
            .iter()
            .any(|o| o.socket == socket)
    });

    set_mode(place.sockets(), 0o777);
    let found = super::super::orphans::find(Some(place.clone()));
    set_mode(place.sockets(), 0o700);

    assert!(
        found.is_empty(),
        "an orphan found in a directory open to others: {found:?}"
    );
}

/// A retake of a tab whose jar is in a directory another user could write in
/// leaves the tab detached at once, saying why (the 3.0 review, E2): the
/// ownership check's refusal is evidence about the socket, not a silence, so
/// the retake doesn't ask it again for as long as the jar runs (#1399).
#[test]
fn a_retake_under_a_directory_open_to_others_is_detached_at_once() {
    use std::io::Read;
    let dir = super::super::test_dir::TestDir::new("pr");
    let place = Place {
        binary: built_jar(),
        ..place_in(dir.path())
    };
    let host = jarred(&place, dir.path());
    let socket = host.jar_socket().unwrap().to_path_buf();
    host.sever_jar();
    std::mem::forget(host);
    let spec = super::super::Spec {
        place: place.clone(),
        name: "trust-test".into(),
        adopt: Some(socket.clone()),
        adopt_process: None,
        retake: true,
        replay_from: None,
        exit_linger: None,
        watch: None,
    };
    set_mode(place.sockets(), 0o777);
    let (tx, rx) = std::sync::mpsc::channel();
    let asked = socket.clone();
    std::thread::spawn(move || {
        let back = super::super::take::back(&spec, &asked, (24, 80));
        let _ = tx.send(back.map_err(|e| format!("{e:#}")));
    });
    // The bound only stops the test: a retake that came back has decided.
    let back = rx.recv_timeout(Duration::from_secs(10));
    set_mode(place.sockets(), 0o700);
    // The test's own jar and program: end them, which ends a retake still
    // asking too.
    if let Ok(fields) = spyc_jar::client::describe(&socket) {
        for key in ["program_pid", "pid"] {
            let pid = fields
                .iter()
                .find(|(k, _)| k == key)
                .and_then(|(_, v)| v.parse::<i32>().ok())
                .and_then(rustix::process::Pid::from_raw);
            if let Some(pid) = pid {
                let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
            }
        }
    }
    let jarred = back
        .expect("the retake was still asking: the refusal was taken for a silence")
        .expect("a retake")
        .expect("premise: the jar runs");
    assert!(
        jarred.adoption.is_none() && jarred.signals.is_none(),
        "taken back from a directory open to others"
    );
    let mut screen = String::new();
    jarred
        .master
        .try_clone_reader()
        .unwrap()
        .read_to_string(&mut screen)
        .unwrap();
    assert!(screen.contains("open to others"), "{screen:?}");
}

/// An agent's MCP proxy follows its pane's jar only from a place that is
/// this user's alone, the runtime directory's `spyc` included, as spawn
/// requires (the 3.0 review, E2).
#[test]
fn the_mcp_proxy_follows_no_jar_under_a_directory_open_to_others() {
    let dir = super::super::test_dir::TestDir::new("pt");
    crate::state::with_state_root(dir.path(), || {
        let place = Place {
            binary: built_jar(),
            ..place_in(dir.path())
        };
        let host = jarred(&place, dir.path());
        let socket = host.jar_socket().unwrap().to_path_buf();
        eventually("the jar names its owner's MCP socket", || {
            super::super::owner_mcp(&socket).is_some()
        });

        set_mode(&place.dirs[0], 0o777);
        let followed = super::super::owner_mcp(&socket);
        set_mode(&place.dirs[0], 0o700);

        assert_eq!(
            followed, None,
            "followed a jar under a directory open to others"
        );
        drop(host);
    });
}

/// A link in the sessions directory names no session, whatever it points at:
/// only a socket of this user's does (the 3.0 review, E2).
#[test]
fn a_link_in_the_sessions_directory_names_no_session() {
    let dir = super::super::test_dir::TestDir::new("pt");
    let place = Place {
        binary: built_jar(),
        ..place_in(dir.path())
    };
    let sessions = place.prepare_sessions().unwrap();
    let host = jarred(&place, dir.path());
    let real = host.jar_socket().unwrap().to_path_buf();
    let link = sessions.join("LINKED_TEST.sock");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    assert_eq!(
        socket_state(&link),
        SocketState::Live,
        "premise: it answers"
    );

    let found = super::super::attach::running(&sessions);

    assert!(
        found.iter().all(|r| r.socket != link),
        "a link taken for a session: {found:?}"
    );
    drop(host);
}

/// Every contact with a jar's socket goes through the one ownership check in
/// `place` (the 3.0 review, E2): no production code outside it connects,
/// looks a jar up or attaches by itself. Fails closed: `place` must hold
/// each call it wraps, and the scan must have read spyc's sources.
#[test]
fn every_jar_socket_is_reached_through_the_ownership_check() {
    const CALLS: &[&str] = &[
        "Client::connect(",
        "client::describe(",
        "spyc_jar::attach::run(",
        "answers_now(",
        "reach_now(",
    ];
    const PLACE: &str = "src/pane/jar/place.rs";
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let files: Vec<String> = crate::guard_support::repo_files(root, &["rs"])
        .into_iter()
        .filter(|p| p.starts_with("src/"))
        .filter(|p| {
            let name = p.rsplit('/').next().unwrap_or("");
            name != "tests.rs"
                && name != "test_support.rs"
                && name != "test_dir.rs"
                && name != "fake.rs"
                && !name.ends_with("_tests.rs")
                && !p.contains("_tests/")
                && !p.contains("/tests/")
        })
        .collect();
    assert!(
        files.len() > 200,
        "only {} source files read: the guard reads the wrong place",
        files.len()
    );
    let mut offenders = Vec::new();
    let mut wrapped = vec![false; CALLS.len()];
    for path in &files {
        let src = std::fs::read_to_string(root.join(path)).unwrap();
        let production = crate::guard_support::production_half(&src);
        for (n, line) in production.lines().enumerate() {
            let code = line.split("//").next().unwrap_or("");
            for (i, call) in CALLS.iter().enumerate() {
                if !code.contains(call) {
                    continue;
                }
                if path == PLACE {
                    wrapped[i] = true;
                } else {
                    offenders.push(format!("{path}:{}: {}", n + 1, line.trim()));
                }
            }
        }
    }
    assert!(
        offenders.is_empty(),
        "a jar's socket reached around the ownership check in {PLACE}:\n{}",
        offenders.join("\n")
    );
    let missing: Vec<_> = CALLS
        .iter()
        .zip(&wrapped)
        .filter(|(_, w)| !**w)
        .map(|(c, _)| *c)
        .collect();
    assert!(
        missing.is_empty(),
        "{PLACE} wraps none of {missing:?}: the guard checks nothing"
    );
}

/// A socket its jar hasn't made yet, in a directory this user holds alone,
/// is waited for, as `Client::connect` waits, not refused at once: a jar's
/// start and a retake ask before the jar binds (the refuter on E2's fix).
#[test]
fn a_socket_not_made_yet_in_a_trusted_directory_is_waited_for() {
    use spyc_jar::proto::{self, Msg, Role};
    let dir = super::super::test_dir::TestDir::new("pw");
    let place = place_in(dir.path());
    place.prepare().unwrap();
    let socket = place.socket("ffff");
    let at = socket.clone();
    // The jar binds a moment after the client first asks.
    let jar = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        let listener = std::os::unix::net::UnixListener::bind(&at).unwrap();
        let (mut conn, _) = listener.accept().unwrap();
        if let Ok(Some(Msg::Hello { .. })) = proto::read_msg(&mut conn) {
            let _ = proto::write_msg(
                &mut conn,
                &Msg::Welcome {
                    version: proto::VERSION,
                    child_pid: std::process::id(),
                    head: 0,
                    base: 0,
                    rows: 24,
                    cols: 80,
                },
            );
        }
    });
    let reached = connect(&socket, Role::Reader, Duration::from_secs(5), b"t")
        .map(|_| ())
        .map_err(|e| format!("{e:#}"));
    assert!(reached.is_ok(), "refused before the jar bound: {reached:?}");
    jar.join().unwrap();
}

/// Save, as a session's spyc would, a manifest named `name` whose spyc is
/// `pid`, started at `started`.
fn saved_session(name: &str, pid: u32, started: u64) {
    let manifest = crate::state::sessions::parse_manifest(serde_json::json!({
        "version": 2, "id": u64::from(pid) * 1000 + 7, "epoch_secs": 1, "name": name,
        "pid": pid, "process_started": started, "projects": []
    }))
    .expect("a session");
    crate::state::sessions::save_session(&manifest).unwrap();
}

/// A session token is forgotten at the next sweep once its session is gone
/// on evidence, though nothing is left of its jar to judge (the refuter on
/// E7): a crash with nobody attached, or a logout or reboot that emptied the
/// runtime directory. The evidence is the session's saved spyc, gone by its
/// start time. One whose spyc runs, or with no saved session, keeps its token,
/// and so its name (#1572).
#[test]
fn a_gone_sessions_token_is_forgotten_though_its_jar_left_nothing() {
    let dir = super::super::test_dir::TestDir::new("pg");
    let state = dir.path().join("state");
    std::fs::create_dir(&state).unwrap();
    crate::state::with_state_root(&state, || {
        let place = place_in(dir.path());
        let sessions = place.prepare_sessions().unwrap();
        let token = super::super::tokens::new().unwrap();
        let mut live = std::process::Command::new("sleep")
            .arg("30")
            .fork_spawn()
            .unwrap();
        let started = crate::proc_group::started_epoch_secs(live.id()).expect("its start time");
        let mut ended = std::process::Command::new("true").fork_spawn().unwrap();
        ended.wait().unwrap();
        // A start time far from now and from 0, which sysinfo gives for a
        // process it can't read (launchd, on macOS).
        saved_session("GONE_TEST", ended.id(), 1_000_000_000);
        saved_session("RUNNING_TEST", live.id(), started);
        for name in ["GONE_TEST", "RUNNING_TEST", "UNSAVED_TEST"] {
            let socket = sessions.join(format!("{name}.sock"));
            super::super::tokens::save(&place, &socket, &token).unwrap();
            super::super::session::write_name(&socket, "RENAMED_TEST").unwrap();
        }
        sweep(&place, Duration::ZERO);
        let kept = |name: &str| {
            super::super::tokens::load(&place, &sessions.join(format!("{name}.sock"))).is_some()
        };
        let named = |name: &str| {
            super::super::session::shown_name(&sessions.join(format!("{name}.sock"))).as_deref()
                == Some("RENAMED_TEST")
        };
        let (gone, running, unsaved) = (
            kept("GONE_TEST"),
            kept("RUNNING_TEST"),
            kept("UNSAVED_TEST"),
        );
        let names = (
            named("GONE_TEST"),
            named("RUNNING_TEST"),
            named("UNSAVED_TEST"),
        );
        let _ = live.kill();
        let _ = live.wait();
        assert!(!gone, "a gone session's token is kept");
        assert!(running, "a running session's token was forgotten");
        assert!(unsaved, "a token with no evidence either way was forgotten");
        assert_eq!(
            names,
            (false, true, true),
            "only a gone session's name is forgotten"
        );
    });
}

/// #1848: a session saved on another process table sharing this home (a
/// container beside this one on the same kernel, or another machine) is
/// none of this spyc's to judge gone, whatever its pid names here. Its token
/// and its name stay, and its saved file is left as it was.
#[test]
fn a_session_saved_on_another_process_table_keeps_its_token_and_name() {
    let dir = super::super::test_dir::TestDir::new("pe");
    let state = dir.path().join("state");
    std::fs::create_dir(&state).unwrap();
    crate::state::with_state_root(&state, || {
        let place = place_in(dir.path());
        let sessions = place.prepare_sessions().unwrap();
        let saved = crate::state::sessions::elsewhere::save(1, "ELSEWHERE_TEST", dir.path());
        let before = std::fs::read(&saved).unwrap();
        let socket = sessions.join("ELSEWHERE_TEST.sock");
        let token = super::super::tokens::new().unwrap();
        super::super::tokens::save(&place, &socket, &token).unwrap();
        super::super::session::write_name(&socket, "RENAMED_TEST").unwrap();

        sweep(&place, Duration::ZERO);

        assert_eq!(
            super::super::tokens::load(&place, &socket),
            Some(token),
            "the token of a session saved elsewhere was forgotten"
        );
        assert_eq!(
            super::super::session::shown_name(&socket).as_deref(),
            Some("RENAMED_TEST"),
            "the name of a session saved elsewhere was forgotten"
        );
        assert_eq!(
            std::fs::read(&saved).unwrap(),
            before,
            "the session saved elsewhere was rewritten"
        );
    });
}

/// #1427: a record counts as shown only where the user could see it: a
/// tab's note on its screen (`link.rs`) or a line of `spyc --jars`
/// (`listing.rs`). A line in the per-run `:stderr` log the user may never
/// open doesn't count. Fails closed: both are found.
#[test]
fn only_a_tabs_note_or_spyc_jars_marks_a_record_shown() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/pane/jar");
    let mut marking = std::collections::BTreeSet::new();
    let mut dirs = vec![root.clone()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
                continue;
            }
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if path.extension().is_none_or(|x| x != "rs") || name.ends_with("tests.rs") {
                continue;
            }
            let src =
                crate::guard_support::production_half(&std::fs::read_to_string(&path).unwrap());
            if src.contains("record_shown") && !src.contains("pub fn record_shown(") {
                marking.insert(path.strip_prefix(&root).unwrap().display().to_string());
            }
        }
    }
    let shown: std::collections::BTreeSet<String> = ["link.rs", "listing.rs"]
        .iter()
        .map(|s| (*s).to_string())
        .collect();
    assert_eq!(marking, shown, "where a record is marked shown");
}
