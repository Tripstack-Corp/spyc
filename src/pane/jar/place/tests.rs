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
    super::super::test_dir::dead_socket(path);
    std::fs::write(spyc_jar::lock::path(path), b"").unwrap();
    assert_eq!(socket_state(path), SocketState::Stale, "premise");
}

/// A session's jar that has gone is swept as a pane's is (#1402): its socket,
/// its lock file and its token.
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

/// What a gone session's last terminal was is swept, and a live one's kept.
#[test]
fn a_gone_sessions_terminal_is_swept() {
    let dir = super::super::test_dir::TestDir::new("pt");
    crate::state::with_state_root(dir.path(), || {
        let place = place_in(dir.path());
        let sessions = place.prepare_sessions().unwrap();
        let [gone, live] = ["CUMIN_TEST", "SUMAC_TEST"].map(|n| sessions.join(format!("{n}.sock")));
        stale_socket(&gone);
        let _live = std::os::unix::net::UnixListener::bind(&live).unwrap();
        for socket in [&gone, &live] {
            let said = super::super::session::Said::default();
            super::super::session::name_terminal(socket, &said).unwrap();
        }
        let kept = |name: &str| {
            let root = crate::state::state_root().unwrap();
            root.join("session-terminals").join(name).exists()
        };
        assert!(kept("CUMIN_TEST") && kept("SUMAC_TEST"), "premise");

        // Too young for its socket to be swept: its free lock tells.
        sweep(&place, Duration::from_secs(3600));

        assert!(!kept("CUMIN_TEST"), "the gone session's terminal is left");
        assert!(kept("SUMAC_TEST"), "the live session's terminal is gone");
    });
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

/// A session a newer spyc saved, in a format newer than this spyc writes,
/// may name a socket in a way this spyc doesn't know: the sweep keeps every
/// gone jar while it is there, the one it names in this format's way and the
/// one it names in no way this spyc reads (#1934).
#[test]
fn a_session_a_newer_spyc_saved_keeps_every_gone_jar() {
    for shape in [
        "jar_socket",
        "jar.socket",
        "jar_socket as an object",
        "jar_sockets",
    ] {
        let dir = super::super::test_dir::TestDir::new("pv");
        crate::state::with_state_root(dir.path(), || {
            let (place, socket, unnamed) = two_gone_jars_in(dir.path());
            let task = match shape {
                "jar_socket" => serde_json::json!({ "title": "x", "jar_socket": socket }),
                "jar.socket" => serde_json::json!({ "title": "x", "jar": { "socket": socket } }),
                "jar_socket as an object" => {
                    serde_json::json!({ "title": "x", "jar_socket": { "path": socket } })
                }
                _ => serde_json::json!({ "title": "x", "jar_sockets": [socket] }),
            };
            let newer = serde_json::json!({
                "version": crate::state::sessions::MANIFEST_VERSION + 1,
                "id": 1,
                "tasks": [task],
                "a_later_field": { "what": "a newer spyc's" },
            });
            put_session_file(dir.path(), "1.json", newer.to_string().as_bytes());

            let swept = sweep(&place, Duration::ZERO);

            assert!(
                left(&socket) && left(&unnamed),
                "an older spyc's sweep took a gone jar beside a newer spyc's saved session naming its socket as {shape}, a format it doesn't know: swept {swept} (named left: {}, unnamed left: {})",
                left(&socket),
                left(&unnamed)
            );
        });
    }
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

/// A place in `root` with two gone jars' sockets in it, their locks free: one a
/// test's session names, one none does.
fn two_gone_jars_in(root: &Path) -> (Place, std::path::PathBuf, std::path::PathBuf) {
    let (place, named) = a_gone_jar_in(root);
    let unnamed = place.socket("unnamed");
    stale_socket(&unnamed);
    (place, named, unnamed)
}

/// Put `bytes` in `root`'s sessions directory as the file `name`, `0600` and
/// this user's, as spyc's own saves are.
fn put_session_file(root: &Path, name: &str, bytes: &[u8]) {
    crate::state::private::write(&root.join("sessions").join(name), bytes).unwrap();
}

/// The inode of the file at `path`.
fn inode(path: &Path) -> u64 {
    use std::os::unix::fs::MetadataExt;
    std::fs::symlink_metadata(path).unwrap().ino()
}

/// What a sweep beside a FIFO in the sessions directory, or a link to one,
/// did: whether it opened the FIFO to read and so waited for a writer (the
/// test is one only while a reader waits), how many it took, and whether it
/// left the jar a saved session names and the one none does.
fn sweep_beside_a_fifo(prefix: &str, through_a_link: bool) -> (bool, usize, bool, bool) {
    use std::os::unix::fs::OpenOptionsExt;
    let dir = super::super::test_dir::TestDir::new(prefix);
    crate::state::with_state_root(dir.path(), || {
        let (place, named, unnamed) = two_gone_jars_in(dir.path());
        crate::state::sessions::save_session(&naming(1, 1, &[&named])).unwrap();
        let sessions = dir.path().join("sessions");
        let fifo = if through_a_link {
            dir.path().join("fifo")
        } else {
            sessions.join("7.json")
        };
        let made = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .fork_status()
            .unwrap();
        assert!(made.success(), "premise: mkfifo {}", fifo.display());
        if through_a_link {
            std::os::unix::fs::symlink(&fifo, sessions.join("7.json")).unwrap();
        }
        let nonblocking = i32::try_from(rustix::fs::OFlags::NONBLOCK.bits()).unwrap();
        let sweeper = std::thread::spawn(move || sweep(&place, Duration::ZERO));
        let mut waited = false;
        crate::patience::until(
            "the sweep returns or waits on the FIFO",
            Duration::from_millis(5),
            || {
                waited = std::fs::OpenOptions::new()
                    .write(true)
                    .custom_flags(nonblocking)
                    .open(&fifo)
                    .is_ok();
                waited || sweeper.is_finished()
            },
        );
        let swept = sweeper.join().unwrap();
        (waited, swept, left(&named), left(&unnamed))
    })
}

/// A FIFO in the sessions directory is no session a restore reads
/// (`state::private` opens none): the sweep never opens it to read, which
/// would wait for a writer and hold every jar start after it, and passes it
/// over (#1934).
#[test]
fn a_fifo_in_the_sessions_directory_never_holds_the_sweep() {
    let (waited, swept, named, unnamed) = sweep_beside_a_fifo("pf", false);

    assert!(
        !waited,
        "the jar sweep opened a FIFO in the sessions directory to read and waited for a writer: swept {swept}"
    );
    assert!(
        named && !unnamed,
        "a sweep beside a FIFO in the sessions directory didn't pass it over as a restore does: swept {swept} (named left: {named}, unnamed left: {unnamed})"
    );
}

/// The same through a link in the sessions directory to a FIFO elsewhere.
#[test]
fn a_link_to_a_fifo_in_the_sessions_directory_never_holds_the_sweep() {
    let (waited, swept, named, unnamed) = sweep_beside_a_fifo("pq", true);

    assert!(
        !waited,
        "the jar sweep followed a link in the sessions directory to a FIFO and waited on it for a writer: swept {swept}"
    );
    assert!(
        named && !unnamed,
        "a sweep beside a link to a FIFO didn't pass it over as a restore does: swept {swept} (named left: {named}, unnamed left: {unnamed})"
    );
}

/// Two session files changed in place between their reads, each at the inode
/// it was listed with, the jar's name moving from the second to the first:
/// the jar was named on the disk before the read and after it, so the sweep
/// leaves it (#1934).
#[test]
fn a_session_file_changed_at_its_listed_inode_is_read_again() {
    let dir = super::super::test_dir::TestDir::new("pi");
    crate::state::with_state_root(dir.path(), || {
        let (place, named, unnamed) = two_gone_jars_in(dir.path());
        crate::state::sessions::save_session(&naming(1, 1, &[])).unwrap();
        crate::state::sessions::save_session(&naming(2, 2, &[&named])).unwrap();
        let sessions = dir.path().join("sessions");
        let (first, second) = (sessions.join("1.json"), sessions.join("2.json"));
        let listed = (inode(&first), inode(&second));
        let now_first = serde_json::to_vec(&naming(1, 3, &[&named])).unwrap();
        let now_second = serde_json::to_vec(&naming(2, 4, &[])).unwrap();
        let (at_first, at_second) = (first.clone(), second.clone());
        crate::state::sessions::mid_read::before_reads_for_test(move |path| {
            if path != at_second {
                return true;
            }
            for (file, text) in [(&at_first, &now_first), (&at_second, &now_second)] {
                use std::io::Write as _;
                let mut f = std::fs::OpenOptions::new()
                    .write(true)
                    .truncate(true)
                    .open(file)
                    .unwrap();
                f.write_all(text).unwrap();
            }
            false
        });

        let swept = sweep(&place, Duration::ZERO);

        assert_eq!(
            (inode(&first), inode(&second)),
            listed,
            "premise: each file at the inode it was listed with"
        );
        assert!(
            left(&named),
            "a sweep took a gone jar named on the disk before and after: its name moved between two session files changed mid-read, each at the inode it was listed with, swept {swept}"
        );
        assert!(
            !left(&unnamed),
            "premise: the read settles and takes the jar none names"
        );
    });
}

/// The same through spyc's own saves, each a new file renamed into place, so
/// a file system that hands a freed inode to the next new file can leave
/// each at the inode it was listed with. Whether it does is the file
/// system's, so a run that reuses none checks the re-list alone: evidence,
/// beside the test above.
#[test]
fn saves_that_reuse_the_listed_inodes_never_hide_a_moved_name() {
    let mut hidden = Vec::new();
    for saves in 1..=3 {
        for interleaved in [true, false] {
            for _ in 0..4 {
                let dir = super::super::test_dir::TestDir::new("pj");
                crate::state::with_state_root(dir.path(), || {
                    let (place, named, _) = two_gone_jars_in(dir.path());
                    crate::state::sessions::save_session(&naming(1, 1, &[])).unwrap();
                    crate::state::sessions::save_session(&naming(2, 2, &[&named])).unwrap();
                    let sessions = dir.path().join("sessions");
                    let (first, second) = (sessions.join("1.json"), sessions.join("2.json"));
                    let listed = (inode(&first), inode(&second));
                    let (at_second, moved) = (second.clone(), named.clone());
                    crate::state::sessions::mid_read::before_reads_for_test(move |path| {
                        if path != at_second {
                            return true;
                        }
                        let save = crate::state::sessions::save_session;
                        for epoch in (10..).step_by(2).take(saves) {
                            save(&naming(1, epoch, &[&moved])).unwrap();
                            if interleaved {
                                save(&naming(2, epoch + 1, &[])).unwrap();
                            }
                        }
                        for epoch in (100..).take(if interleaved { 0 } else { saves }) {
                            save(&naming(2, epoch, &[])).unwrap();
                        }
                        false
                    });

                    let swept = sweep(&place, Duration::ZERO);

                    let reused = (inode(&first), inode(&second)) == listed;
                    if !left(&named) {
                        hidden.push(format!(
                            "{saves} save(s) each, interleaved {interleaved}, both inodes as listed {reused}, swept {swept}"
                        ));
                    }
                });
            }
        }
    }
    assert!(
        hidden.is_empty(),
        "a sweep took a gone jar named on the disk before and after, its name moved between two files saved over mid-read: {hidden:?}"
    );
}

/// A saved session naming a socket by bytes that don't decode, a number
/// past 255 among them beside its text, names a socket the read can't know:
/// the sweep keeps every gone jar while it is there (#1934). On Linux the
/// socket's path isn't UTF-8, so its text is lossy, as a save writes it.
#[test]
fn socket_bytes_that_do_not_decode_keep_every_gone_jar() {
    use std::os::unix::ffi::OsStrExt;
    let dir = super::super::test_dir::TestDir::new("pw");
    #[cfg(target_os = "linux")]
    let odd = dir.path().join(std::ffi::OsStr::from_bytes(b"r\xe9"));
    // APFS refuses a name that isn't UTF-8 (EILSEQ); the bytes still don't decode.
    #[cfg(not(target_os = "linux"))]
    let odd = dir.path().join("r\u{e9}");
    std::fs::create_dir(&odd).unwrap();
    crate::state::with_state_root(&odd, || {
        let (place, named, unnamed) = two_gone_jars_in(&odd);
        crate::state::sessions::save_session(&naming(1, 1, &[])).unwrap();
        let mut bytes: Vec<serde_json::Value> = named
            .as_os_str()
            .as_bytes()
            .iter()
            .map(|b| (*b).into())
            .collect();
        bytes.push(300.into());
        let mut session = serde_json::to_value(naming(2, 2, &[])).unwrap();
        session["tasks"] = serde_json::json!([{
            "title": "x",
            "cmd_display": "x",
            "jar_socket": named.to_string_lossy(),
            "jar_socket_bytes": bytes,
        }]);
        put_session_file(&odd, "2.json", session.to_string().as_bytes());

        let swept = sweep(&place, Duration::ZERO);

        assert!(
            left(&named) && left(&unnamed),
            "a sweep took a gone jar beside a session naming a socket by bytes that don't decode, which it can't know: swept {swept} (named left: {}, unnamed left: {})",
            left(&named),
            left(&unnamed)
        );
    });
}

/// A session a spyc saved before #1821 names a socket whose path isn't UTF-8
/// by its text alone, each byte that isn't UTF-8 read as U+FFFD: the sweep
/// leaves the gone jar whose socket's path reads as that text (#1934).
// Linux only: APFS refuses a name that isn't UTF-8, so a path's text is its bytes there.
#[cfg(target_os = "linux")]
#[test]
fn a_session_naming_a_socket_by_its_lossy_text_alone_keeps_its_gone_jar() {
    use std::os::unix::ffi::OsStrExt;
    let dir = super::super::test_dir::TestDir::new("px");
    let odd = dir.path().join(std::ffi::OsStr::from_bytes(b"r\xe9"));
    std::fs::create_dir(&odd).unwrap();
    crate::state::with_state_root(&odd, || {
        let (place, named, unnamed) = two_gone_jars_in(&odd);
        let mut session = serde_json::to_value(naming(1, 1, &[])).unwrap();
        session["tasks"] = serde_json::json!([
            { "title": "x", "cmd_display": "x", "jar_socket": named.to_string_lossy() }
        ]);
        put_session_file(&odd, "1.json", session.to_string().as_bytes());

        let swept = sweep(&place, Duration::ZERO);

        assert!(
            left(&named),
            "a sweep took a gone jar an older spyc's saved session names by its socket's lossy text: swept {swept}"
        );
        assert!(
            !left(&unnamed),
            "a gone jar no saved session names is left beside an older spyc's session"
        );
    });
}

/// A session naming a socket through a link to its directory whose name
/// isn't UTF-8 names it by its saved bytes, which resolve, and not by its
/// text, which doesn't (#1934). The link spelled in UTF-8 is
/// `a_session_naming_a_socket_through_a_linked_directory_keeps_its_gone_jar`.
// Linux only: APFS refuses a name that isn't UTF-8, so a path's text is its bytes there.
#[cfg(target_os = "linux")]
#[test]
fn a_session_naming_a_socket_through_a_non_utf8_link_names_it_by_its_bytes() {
    use std::os::unix::ffi::OsStrExt;
    let dir = super::super::test_dir::TestDir::new("py");
    crate::state::with_state_root(dir.path(), || {
        let (place, socket) = a_gone_jar_in(dir.path());
        let alias = dir.path().join(std::ffi::OsStr::from_bytes(b"l\xff"));
        std::os::unix::fs::symlink(&place.dirs[0], &alias).unwrap();
        let spelled = alias.join(socket.strip_prefix(&place.dirs[0]).unwrap());
        assert_eq!(
            socket_state(&spelled),
            SocketState::Stale,
            "premise: one socket, two spellings"
        );
        crate::state::sessions::save_session(&naming(1, 1, &[&spelled])).unwrap();

        let swept = sweep(&place, Duration::ZERO);

        assert!(
            left(&socket),
            "a sweep took a gone jar a saved session names by its bytes, through a link whose name isn't UTF-8: swept {swept}"
        );
    });
}

/// A bad session file whose write time is well ahead of the clock, as one
/// saved before the clock was set back reads, goes once `MAX_SESSIONS`
/// readable saves are there, so it holds the sweep back no longer than any
/// bad file does (#2116).
#[test]
fn a_bad_session_file_dated_ahead_of_the_clock_goes_after_max_sessions_saves() {
    let dir = super::super::test_dir::TestDir::new("pa");
    crate::state::with_state_root(dir.path(), || {
        let (place, _, unnamed) = two_gone_jars_in(dir.path());
        crate::state::sessions::save_session(&naming(1, 1, &[])).unwrap();
        let bad = dir.path().join("sessions").join("1.json");
        std::fs::write(&bad, b"").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&bad)
            .unwrap()
            .set_modified(std::time::SystemTime::now() + Duration::from_hours(24))
            .unwrap();

        let max = crate::state::sessions::MAX_SESSIONS;
        for id in (2..).take(max) {
            crate::state::sessions::save_session(&naming(id, id, &[])).unwrap();
        }
        let there = bad.exists();
        let swept = sweep(&place, Duration::ZERO);

        assert!(
            !there && !left(&unnamed),
            "an empty session file dated a day ahead of the clock outlived {max} readable saves (there: {there}), and a sweep still kept every gone jar: swept {swept}"
        );
    });
}

/// One session moving to a new file mid-read settles on the read's next
/// pass, so the sweep still takes the gone jar no session names (#1934).
#[test]
fn a_session_moving_mid_read_settles_and_the_sweep_takes_the_jar_none_names() {
    let dir = super::super::test_dir::TestDir::new("pm");
    crate::state::with_state_root(dir.path(), || {
        let (place, named, unnamed) = two_gone_jars_in(dir.path());
        crate::state::sessions::save_session(&naming(1, 1, &[&named])).unwrap();
        let moved = named.clone();
        crate::state::sessions::mid_read::after_listing_for_test(move || {
            crate::state::sessions::save_session_durably(&naming(2, 2, &[&moved])).unwrap();
            crate::state::sessions::remove_session(1).unwrap();
        });

        let swept = sweep(&place, Duration::ZERO);

        assert!(
            left(&named),
            "a sweep took a gone jar a session moving mid-read names"
        );
        assert!(
            !left(&unnamed),
            "a read never settled after one session moved mid-read: the sweep kept a gone jar no session names (swept {swept})"
        );
    });
}

/// A listing that changes at every pass of the read, a new session file
/// each time, reads as unsure after the read's passes run out: the sweep
/// keeps every gone jar, and returns (#1934).
#[test]
fn a_listing_that_never_settles_keeps_every_gone_jar() {
    let dir = super::super::test_dir::TestDir::new("pn");
    crate::state::with_state_root(dir.path(), || {
        let (place, named, unnamed) = two_gone_jars_in(dir.path());
        crate::state::sessions::save_session(&naming(1, 1, &[&named])).unwrap();
        let sessions = dir.path().join("sessions");
        let mut passes: u64 = 0;
        crate::state::sessions::mid_read::after_listings_for_test(move || {
            passes += 1;
            let id = 100 + passes;
            let session = serde_json::to_vec(&naming(id, id, &[])).unwrap();
            crate::state::private::write(&sessions.join(format!("{id}.json")), &session).unwrap();
            passes < 50
        });

        let swept = sweep(&place, Duration::ZERO);

        assert!(
            left(&named) && left(&unnamed),
            "a sweep took a gone jar while the sessions' listing changed at every pass: swept {swept}"
        );
    });
}

/// A session file a restore reads but no spyc follows as a session keeps
/// every gone jar while it is there; a link or a directory a restore passes
/// over (`state::private` opens none) names nothing, as it names nothing a
/// restore takes back (#1934).
#[test]
fn session_files_no_spyc_follows_keep_every_gone_jar_and_those_a_restore_passes_over_name_nothing()
{
    let valid = serde_json::to_string(&naming(9, 9, &[])).unwrap();
    let with = |key: &str, value: serde_json::Value| {
        let mut session = serde_json::to_value(naming(9, 9, &[])).unwrap();
        session[key] = value;
        session.to_string().into_bytes()
    };
    let mut bom = b"\xef\xbb\xbf".to_vec();
    bom.extend_from_slice(valid.as_bytes());
    let unsure: Vec<(&str, Vec<u8>)> = vec![
        ("an empty file", Vec::new()),
        (
            "a session cut inside its last brace",
            valid.as_bytes()[..valid.len() - 1].to_vec(),
        ),
        ("a JSON array", b"[]".to_vec()),
        (
            "an array holding a session",
            format!("[{valid}]").into_bytes(),
        ),
        ("a number", b"42".to_vec()),
        ("a string", b"\"x\"".to_vec()),
        ("null", b"null".to_vec()),
        ("true", b"true".to_vec()),
        ("a session after a BOM", bom),
        (
            "a session with trailing garbage",
            format!("{valid}\n}}garbage").into_bytes(),
        ),
        (
            "200 nested arrays",
            format!("{}{}", "[".repeat(200), "]".repeat(200)).into_bytes(),
        ),
        ("a byte that isn't UTF-8", b"{\"title\": \"\xff\"}".to_vec()),
        (
            "a version that isn't a number",
            with("version", serde_json::json!("3")),
        ),
        (
            "a jar_socket that isn't text",
            with(
                "tasks",
                serde_json::json!([{ "title": "x", "cmd_display": "x", "jar_socket": ["/x.sock"] }]),
            ),
        ),
    ];
    for (case, bytes) in unsure {
        let dir = super::super::test_dir::TestDir::new("pt");
        crate::state::with_state_root(dir.path(), || {
            let (place, named, unnamed) = two_gone_jars_in(dir.path());
            crate::state::sessions::save_session(&naming(1, 1, &[&named])).unwrap();
            put_session_file(dir.path(), "9.json", &bytes);

            let swept = sweep(&place, Duration::ZERO);

            assert!(
                left(&named) && left(&unnamed),
                "a sweep took a gone jar beside a session file no spyc follows, {case}: swept {swept}"
            );
        });
    }
    for case in [
        "a dangling link",
        "a link to a directory",
        "a link to itself",
        "a link to a session elsewhere",
        "a directory",
    ] {
        let dir = super::super::test_dir::TestDir::new("pt");
        crate::state::with_state_root(dir.path(), || {
            let (place, named, unnamed) = two_gone_jars_in(dir.path());
            crate::state::sessions::save_session(&naming(1, 1, &[&named])).unwrap();
            let at = dir.path().join("sessions").join("9.json");
            match case {
                "a dangling link" => {
                    std::os::unix::fs::symlink(dir.path().join("nothing"), &at).unwrap();
                }
                "a link to a directory" => std::os::unix::fs::symlink(dir.path(), &at).unwrap(),
                "a link to itself" => std::os::unix::fs::symlink(&at, &at).unwrap(),
                "a link to a session elsewhere" => {
                    let elsewhere = dir.path().join("elsewhere.json");
                    let naming_it = serde_json::to_vec(&naming(9, 9, &[&unnamed])).unwrap();
                    std::fs::write(&elsewhere, naming_it).unwrap();
                    std::os::unix::fs::symlink(&elsewhere, &at).unwrap();
                }
                _ => std::fs::create_dir(&at).unwrap(),
            }

            let swept = sweep(&place, Duration::ZERO);

            assert!(
                left(&named) && !left(&unnamed),
                "a sweep beside {case} in the sessions directory didn't pass it over as a restore does: swept {swept} (named left: {}, unnamed left: {})",
                left(&named),
                left(&unnamed)
            );
        });
    }
}

/// Files saved over (renamed into place) between their reads, the jar's
/// name moving from the second to the first, are read again (#1934).
#[test]
fn files_saved_over_between_their_reads_are_read_again() {
    let dir = super::super::test_dir::TestDir::new("po");
    crate::state::with_state_root(dir.path(), || {
        let (place, named, unnamed) = two_gone_jars_in(dir.path());
        crate::state::sessions::save_session(&naming(1, 1, &[])).unwrap();
        crate::state::sessions::save_session(&naming(2, 2, &[&named])).unwrap();
        let at_second = dir.path().join("sessions").join("2.json");
        let moved = named.clone();
        crate::state::sessions::mid_read::before_reads_for_test(move |path| {
            if path != at_second {
                return true;
            }
            crate::state::sessions::save_session(&naming(1, 3, &[&moved])).unwrap();
            crate::state::sessions::save_session(&naming(2, 4, &[])).unwrap();
            false
        });

        let swept = sweep(&place, Duration::ZERO);

        assert!(
            left(&named),
            "a sweep took a gone jar named on the disk before and after, moved between files saved over mid-read: swept {swept}"
        );
        assert!(
            !left(&unnamed),
            "premise: the read settles and takes the jar none names"
        );
    });
}

/// A project's saved variables (`:setenv -p`) are its own, whatever their
/// names: a session saving one named as a socket field, which a restore
/// reads whole with the variable back, names no socket by it, and the sweep
/// still takes the gone jar no session names (#1934).
#[test]
fn a_saved_variable_named_as_a_socket_field_never_stops_every_sweep() {
    for (name, value) in [
        ("jar_socket_bytes", "1"),
        ("jar_socket_bytes", "[1,2]"),
        ("jar_socket_bytes", ""),
        ("jar_socket", "1"),
    ] {
        let dir = super::super::test_dir::TestDir::new("ph");
        crate::state::with_state_root(dir.path(), || {
            let (place, named, unnamed) = two_gone_jars_in(dir.path());
            let mut env = crate::envset::ProjectEnv::default();
            env.set(name, value, true);
            let mut session = naming(1, 1, &[&named]);
            session.projects[0].env = env.saved();
            crate::state::sessions::save_session(&session).unwrap();
            let restored = crate::state::sessions::load_manifests();
            assert!(
                restored.len() == 1
                    && restored[0].jar_sockets().any(|s| s == named.as_path())
                    && restored[0].projects[0].env == env.saved(),
                "premise: a restore reads the session whole, its variable {name} back"
            );

            let swept = sweep(&place, Duration::ZERO);

            assert!(
                left(&named),
                "a sweep took a gone jar a saved session names"
            );
            assert!(
                !left(&unnamed),
                "a session spyc saved itself, which a restore reads whole (its project's :setenv -p {name}={value:?}), kept every gone jar: no sweep takes anything while it is saved (swept {swept})"
            );
        });
    }
}

/// A restore point a restore reads whole goes by its write time, as every
/// session file does, never before older ones: here one whose project saved
/// a variable named as a socket field (#1934).
#[test]
fn a_restore_point_a_restore_reads_whole_is_never_pruned_before_older_ones() {
    let dir = super::super::test_dir::TestDir::new("ph");
    crate::state::with_state_root(dir.path(), || {
        let older = crate::state::sessions::MAX_SESSIONS - 1;
        for id in (1..).take(older) {
            crate::state::sessions::save_session(&naming(id, id, &[])).unwrap();
        }
        let mut session = naming(50, 50, &[]);
        session.projects[0]
            .env
            .insert("jar_socket_bytes".into(), "1".into());
        crate::state::sessions::save_session(&session).unwrap();
        crate::state::sessions::save_session(&naming(60, 60, &[])).unwrap();

        let sessions = dir.path().join("sessions");
        let oldest_left = sessions.join("1.json").exists();
        assert!(
            sessions.join("50.json").exists(),
            "a restore point a restore reads whole (its project saved :setenv -p jar_socket_bytes=1) was pruned before {older} older ones (the oldest left: {oldest_left})"
        );
    });
}

/// The prune ranks a file no spyc reads as a session by its write time, as
/// any session that holds something: newer than the oldest save, it outlives
/// it (#1934).
#[test]
fn the_prune_ranks_a_file_no_spyc_reads_by_its_write_time_alone() {
    let dir = super::super::test_dir::TestDir::new("ph");
    crate::state::with_state_root(dir.path(), || {
        for id in (1..).take(crate::state::sessions::MAX_SESSIONS - 1) {
            crate::state::sessions::save_session(&naming(id, id, &[])).unwrap();
        }
        put_session_file(dir.path(), "50.json", b"{");
        crate::state::sessions::save_session(&naming(60, 60, &[])).unwrap();

        let sessions = dir.path().join("sessions");
        let (bad, oldest) = (
            sessions.join("50.json").exists(),
            sessions.join("1.json").exists(),
        );
        assert!(
            bad && !oldest,
            "the prune ranked a file it can't read by that, not by its write time: the bad file, newer than the oldest save, left {bad}; the oldest save left {oldest}"
        );
    });
}

/// `jar_socket_bytes` saved as `null` beside a socket's text reads as no
/// bytes, as a restore reads it: the text names the socket, and the sweep
/// stays sure (#1934).
#[test]
fn socket_bytes_saved_as_null_read_as_none() {
    let dir = super::super::test_dir::TestDir::new("ph");
    crate::state::with_state_root(dir.path(), || {
        let (place, named, unnamed) = two_gone_jars_in(dir.path());
        let mut session = serde_json::to_value(naming(1, 1, &[&named])).unwrap();
        session["tasks"][0]["jar_socket_bytes"] = serde_json::Value::Null;
        assert!(
            crate::state::sessions::parse_manifest(session.clone())
                .is_some_and(|m| m.jar_sockets().any(|s| s == named.as_path())),
            "premise: a restore reads the socket by its text"
        );
        put_session_file(dir.path(), "1.json", session.to_string().as_bytes());

        let swept = sweep(&place, Duration::ZERO);

        assert!(
            left(&named) && !left(&unnamed),
            "a sweep beside a session saving its socket's bytes as null, which a restore reads by the socket's text, didn't read it so: swept {swept} (named left: {}, unnamed left: {})",
            left(&named),
            left(&unnamed)
        );
    });
}

/// The sweep reads only the sessions directory's `.json` files, as a restore
/// reads them (`load_manifests_in`): a file of another name, a session moved
/// aside or a stray copy, names nothing a restore takes back, so the gone jar
/// only it names is swept (#1934).
#[test]
fn a_file_in_the_sessions_directory_not_named_json_names_nothing() {
    let dir = super::super::test_dir::TestDir::new("pj");
    crate::state::with_state_root(dir.path(), || {
        let (place, named, unnamed) = two_gone_jars_in(dir.path());
        crate::state::sessions::save_session(&naming(1, 1, &[&named])).unwrap();
        let aside = serde_json::to_string(&naming(2, 2, &[&unnamed])).unwrap();
        for name in ["2.json.open-to-others", "2.json~", "2"] {
            put_session_file(dir.path(), name, aside.as_bytes());
        }
        let restored = crate::state::sessions::load_manifests_in(&dir.path().join("sessions"));
        assert_eq!(
            restored.iter().map(|m| m.id).collect::<Vec<_>>(),
            [1],
            "premise: a restore reads the `.json` file alone"
        );

        let swept = sweep(&place, Duration::ZERO);

        assert!(
            left(&named) && !left(&unnamed),
            "a sweep read a file in the sessions directory a restore never reads, one not named `.json`: swept {swept} (named left: {}, unnamed left: {})",
            left(&named),
            left(&unnamed)
        );
    });
}

/// Every place a saved session may hold a jar's socket, at every version a
/// restore reads, is one the sweep names. The format's places are found by
/// the walk that pins each manifest field's version decision
/// (`cross_version_tests::jar_socket_places`), which parses every struct and
/// enum a manifest holds and refuses a type it can't find. A place starts
/// from a field's type: every field holding a type that may hold a path, as
/// a path, as text or as bytes, directly or through `Option`, `Vec`, a map
/// or a newtype, is one unless `cross_version_tests::NOT_SOCKETS` lists it
/// as not a socket, with what it holds, and so is every field whose name
/// says socket in any case; then every type holding one. Whether a type may
/// hold a path is decided in one table, `cross_version_tests::LEAVES`, each
/// leaf with its reason: a new leaf fails the walk until that table decides
/// it, and an entry can't leave the decision out. That table is where the
/// decision is made, and a reviewer reads it: a type that can hold a path
/// decided as one that can't is the one edit this test can't catch. The
/// places must be the ones the sessions here fill. So a new field anywhere
/// a manifest reaches that may hold a path fails this until the sweep reads
/// it, through the restore's reader (`Manifest::jar_sockets`) and a session
/// here filling it, or `NOT_SOCKETS` lists it, whatever its name, however
/// rustfmt lays it out and whether a struct, an enum or a newtype holds it,
/// rather than a sweep taking its jar. It fails closed: when the walk finds
/// no field that may hold a path, none of the 8 places here, or a field
/// `NOT_SOCKETS` lists that no longer may hold one. A version a restore
/// refuses keeps every gone jar (#1934).
#[test]
fn every_place_a_saved_session_holds_a_jar_socket_is_one_the_sweep_names() {
    use crate::state::sessions::{ClosedProject, MANIFEST_VERSION, Manifest, SavedTab, SavedTask};
    let filled: std::collections::BTreeSet<String> = [
        "ClosedProject.project",
        "Manifest.closed_projects",
        "Manifest.projects",
        "Manifest.tasks",
        "ManifestV1.tabs",
        "SavedProject.tabs",
        "SavedTab.jar_socket",
        "SavedTask.jar_socket",
    ]
    .map(String::from)
    .into();
    let places = crate::state::sessions::cross_version_tests::jar_socket_places();
    assert!(
        filled.iter().any(|place| places.contains(place)),
        "premise: the walk finds where the saved-session format holds a jar's socket: {places:?}"
    );
    assert_eq!(
        places, filled,
        "where the saved-session format may hold a jar's socket: a place this test doesn't fill, the restore's reader and the sweep may not read; a field that may hold a path but holds no socket goes in cross_version_tests::NOT_SOCKETS"
    );

    let tab = |socket: &Path| -> SavedTab {
        serde_json::from_value(serde_json::json!({
            "command": "cat", "label": "cat", "cwd": "/tmp", "jar_socket": socket
        }))
        .unwrap()
    };
    let mut accepted = Vec::new();
    let versions = (0..=MANIFEST_VERSION + 1).map(Some).chain([None]);
    for version in versions {
        let dir = super::super::test_dir::TestDir::new("ph");
        crate::state::with_state_root(dir.path(), || {
            let place = place_in(dir.path());
            place.prepare().unwrap();
            let [open, closed, task, flat, unnamed] =
                ["open", "closed", "task", "flat", "unnamed"].map(|n| place.socket(n));
            for socket in [&open, &closed, &task, &flat, &unnamed] {
                stale_socket(socket);
            }
            let (session, placed) = if let Some(version) = version {
                let mut session =
                    Manifest::one_project(1, 1, "EVERY_TEST", "/tmp", vec![tab(&open)]);
                session.pid = None;
                session.process_started = None;
                session.closed_projects.push(ClosedProject {
                    closed_secs: 1,
                    project: Manifest::one_project(2, 1, "EVERY_TEST", "/tmp", vec![tab(&closed)])
                        .projects
                        .remove(0),
                });
                session.tasks.push(SavedTask {
                    title: "x".into(),
                    cmd_display: "x".into(),
                    jar_socket: task.clone(),
                });
                let mut session = serde_json::to_value(session).unwrap();
                session["version"] = version.into();
                (session, vec![&open, &closed, &task])
            } else {
                let session = serde_json::json!({
                    "id": 1, "saved_at": "", "epoch_secs": 1, "cwd": "/tmp",
                    "tabs": [tab(&flat)], "active_tab": 0, "pane_height_pct": 30,
                    "pane_focused": false,
                });
                (session, vec![&flat])
            };
            let read = crate::state::sessions::parse_manifest(session.clone()).map(|m| {
                m.jar_sockets()
                    .map(Path::to_path_buf)
                    .collect::<std::collections::BTreeSet<_>>()
            });
            put_session_file(dir.path(), "1.json", session.to_string().as_bytes());

            let swept = sweep(&place, Duration::ZERO);

            let all = [&open, &closed, &task, &flat, &unnamed];
            let Some(read) = read else {
                assert!(
                    all.iter().all(|s| left(s)),
                    "a sweep took a gone jar beside a session of version {version:?}, which a restore refuses: swept {swept}"
                );
                return;
            };
            accepted.push(version);
            assert_eq!(
                read,
                placed
                    .iter()
                    .copied()
                    .cloned()
                    .collect::<std::collections::BTreeSet<_>>(),
                "a restore of version {version:?} doesn't take back a socket from every place the session holds one"
            );
            for socket in all {
                assert_eq!(
                    left(socket),
                    placed.contains(&socket),
                    "a sweep beside a session of version {version:?} took a gone jar it names, or left one it doesn't: {} (swept {swept})",
                    socket.display()
                );
            }
        });
    }
    assert!(
        accepted.contains(&None) && accepted.contains(&Some(MANIFEST_VERSION)),
        "premise: a restore reads a session of this spyc's version and one saved before versions: read {accepted:?}"
    );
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
        earlier: crate::pane::earlier::Earlier::None,
        forget: crate::pane::earlier::Forget::default(),
        jar: Some(super::super::Spec {
            place: place.clone(),
            name: "trust-test".into(),
            adopt: None,
            adopt_process: None,
            retake: false,
            only_back: false,
            after_quit: None,
            replay_from: None,
            exit_linger: None,
            watch: None,
            info: Vec::new(),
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
/// no orphan of this spyc's (#1404): the orphan finder reads it as it reads
/// none.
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
/// leaves the tab detached at once, saying why (#1404): the ownership check's
/// refusal is evidence about the socket, not a silence, so the retake doesn't
/// ask it again for as long as the jar runs (#1399).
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
        only_back: false,
        after_quit: None,
        replay_from: None,
        exit_linger: None,
        watch: None,
        info: Vec::new(),
    };
    set_mode(place.sockets(), 0o777);
    let (tx, rx) = std::sync::mpsc::channel();
    let asked = socket.clone();
    std::thread::spawn(move || {
        let back =
            super::super::take::back(&spec, &asked, (24, 80)).map(super::super::take::Back::jarred);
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
                crate::test_jars::signal_program(pid, rustix::process::Signal::KILL);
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
/// requires (#1404).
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
            super::super::owner_mcp_answered(&socket)
                .ok()
                .flatten()
                .is_some()
        });

        set_mode(&place.dirs[0], 0o777);
        let followed = super::super::owner_mcp_answered(&socket).ok().flatten();
        set_mode(&place.dirs[0], 0o700);

        assert_eq!(
            followed, None,
            "followed a jar under a directory open to others"
        );
        drop(host);
    });
}

/// A link in the sessions directory names no session, whatever it points at:
/// only a socket of this user's does (#1404).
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

/// spyc's sources under `root`, but for its tests' own files.
fn spycs_sources(root: &Path) -> Vec<String> {
    let files: Vec<String> = crate::guard_support::repo_files(root, &["rs"])
        .into_iter()
        .filter(|p| p.starts_with("src/"))
        .filter(|p| {
            let name = p.rsplit('/').next().unwrap_or("");
            name != "tests.rs"
                && name != "test_support.rs"
                && name != "test_dir.rs"
                && name != "test_jars.rs"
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
    files
}

/// SPYC-TRAP `jar-asked-on-disk-first`: an owner's hello starts a held jar's
/// program, so only `place`'s three owner connections, which first clear the
/// start's mark, name the owner's role. A new road that asks a jar for its
/// program is one of these callers. Fails closed on the roads there are.
#[test]
fn every_owners_hello_clears_the_start_mark_first() {
    const PLACE: &str = "src/pane/jar/place.rs";
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let (mut named, mut roads) = (Vec::new(), Vec::new());
    for path in spycs_sources(root) {
        let src = std::fs::read_to_string(root.join(&path)).unwrap();
        let code = crate::guard_support::code_only(&crate::guard_support::production_half(&src));
        named.extend(code.matches("Role::Owner").map(|_| path.clone()));
        if path != PLACE && code.contains("place::connect_owner") {
            roads.push(path);
        }
    }
    assert_eq!(
        named, [PLACE; 3],
        "an owner's hello around the start's mark"
    );
    roads.sort();
    assert_eq!(
        roads,
        ["end_held", "end_left", "mod", "orphans", "remote", "take"]
            .map(|f| format!("src/pane/jar/{f}.rs")),
        "the roads to a jar's program: a start, a take-back, a restart's end, the end of what a \
         start gone was to take back, a discard, a remote tab's"
    );
}

/// Every contact with a jar's socket goes through the one ownership check in
/// `place` (#1404): no production code outside it connects, looks a jar up or
/// attaches by itself. Fails closed: `place` must hold each call it wraps,
/// and the scan must have read spyc's sources.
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
    let files = spycs_sources(root);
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
/// start and a retake ask before the jar binds.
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
/// on evidence, though nothing is left of its jar to judge: a crash with
/// nobody attached, or a logout or reboot that emptied the runtime directory.
/// The evidence is the session's saved spyc, gone by its start time. One whose
/// spyc runs, or with no saved session, keeps its token, and so its name
/// (#1572).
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

/// #2090: a jar whose socket a cleaner took still runs while its lock is
/// held, and may while its lock can't be read: its record, shown or being
/// trimmed, is neither swept nor listed as a gone jar's. Once it has gone, both
/// are.
#[test]
fn a_jar_that_lost_its_socket_keeps_its_record_until_its_lock_is_free() {
    let dir = super::super::test_dir::TestDir::new("plr");
    let place = place_in(dir.path());
    place.prepare().unwrap();
    let socket = place.socket("aaaaaaaaaaaaaaaa");
    let record = spyc_jar::record::path(&socket);
    let trimmed = PathBuf::from(format!("{}.new", record.display()));
    std::fs::write(&record, "x\n").unwrap();
    std::fs::write(&trimmed, "x\n").unwrap();
    record_shown(&socket);
    let lock = spyc_jar::lock::path(&socket);
    let look = || {
        let listed = lone_records(place.sockets());
        sweep(&place, Duration::ZERO);
        (listed.len(), record.exists(), trimmed.exists())
    };

    let held = super::super::client_rule_tests::HeldLock::of(&socket);
    assert_eq!(look(), (0, true, true), "its lock held");
    drop(held);
    std::fs::remove_file(&lock).unwrap();
    std::fs::create_dir(&lock).unwrap();
    assert_eq!(look(), (0, true, true), "its lock not one that can be read");
    std::fs::remove_dir(&lock).unwrap();
    std::fs::write(&lock, "").unwrap();
    assert_eq!(look(), (1, false, false), "its lock free");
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

/// A record set aside says how many went before it, in this spyc's words or 3.0's, whose
/// records may still be there.
#[test]
fn a_record_says_how_many_went_before_it_in_either_wording() {
    let dir = tempfile::tempdir().unwrap();
    let record = dir.path().join("j.sock.1.log");
    for (says, went) in [
        (format!("spyc: 5{WENT} {ASIDE_AT_MOST}."), 5),
        (
            "spyc: 7 older record(s) set aside at this socket went, to keep no more than 64."
                .to_owned(),
            7,
        ),
        ("a line of the jar's own".to_owned(), 0),
    ] {
        std::fs::write(&record, format!("the jar's line\n{says}\n")).unwrap();
        assert_eq!(went_before(&record), went, "{says}");
    }
}
