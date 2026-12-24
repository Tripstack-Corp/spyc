//! A spyc whose own session jar answers and refuses it takes itself for no
//! plain spyc: that would start the session's tabs a second time. It says
//! what is wrong and ends with nothing started, and `spyc -r` brings a saved
//! session back. Its jar knows it by its pid, so neither the session's token
//! nor another owner makes the jar refuse it.

use super::own_jar::{Unlinked, with_a_startup_tab};
use super::*;

/// Wait for the session's spyc, `spyc`, to end: it started no tab, whose
/// starts `starts` counts and were `before`.
fn ends_having_started_nothing(spyc: u32, starts: &Path, before: usize) {
    eventually("the refused spyc to end, or to start its tab", || {
        !runs(spyc) || started_times(starts) > before
    });
    assert_eq!(
        started_times(starts),
        before,
        "a spyc its own jar refused took itself for a plain one, and started the session's tab"
    );
}

/// The program of the jar at `socket`, held before it leads a group.
fn held_program(socket: &Path) -> u32 {
    described(socket, "program_pid")
        .and_then(|pid| pid.parse().ok())
        .expect("the jar's program")
}

/// Reach the jar at `socket` as readers until it takes no more.
fn fill(socket: &Path, token: &[u8]) -> Vec<Client> {
    let mut readers = Vec::new();
    loop {
        match Client::connect(socket, Role::Reader, patience::HANG_GUARD, token) {
            Ok((reader, _)) => readers.push(reader),
            Err(e) => {
                let refused = e.downcast_ref::<spyc_jar::client::Refusal>().is_some();
                assert!(refused, "premise: the full jar refuses: {e:#}");
                return readers;
            }
        }
    }
}

/// Raise this process's open-file limit to `n`, if its hard limit allows, for
/// a test and the jars it starts, which inherit it: macOS usually gives 256.
fn allow_open_files(n: u64) {
    use rustix::process::{Resource, getrlimit, setrlimit};
    let mut limit = getrlimit(Resource::Nofile);
    if limit.current.is_some_and(|c| c < n) {
        limit.current = Some(limit.maximum.map_or(n, |m| m.min(n)));
        setrlimit(Resource::Nofile, limit).expect("raise the open-file limit");
    }
}

/// A `^d`'s session jar has as many connections as it takes when its spyc
/// connects. That spyc says so and ends, its tab's program running on, and
/// `spyc -r` takes the tab back.
#[test]
fn a_spyc_its_full_jar_refuses_says_so_and_spyc_r_brings_the_session_back() {
    allow_open_files(2048);
    let dirs = Dirs::new();
    let _sessions = EndSessions(&dirs);
    let (tab, held, starts, session) = detached_and_held_at(&dirs, "program-start");
    let name = session.file_stem().unwrap().to_string_lossy().into_owned();
    let token = std::fs::read(token_file(&dirs, &name)).expect("the session's token");
    let spyc = held_program(&session);
    let terminal = Watching::attach(&session, &token);
    let readers = fill(&session, &token);
    // A jar started from here on isn't held: a tab started again would show.
    std::fs::remove_file(dirs.root.path().join("pause/program-start")).unwrap();
    drop(held);
    ends_having_started_nothing(spyc, &starts, 1);
    terminal.wait_for("spyc to say its jar refuses it", "won't take it");
    let said = terminal.text();
    assert!(
        said.contains(&format!("session jar {name}"))
            && said.contains("as many connections")
            && said.contains("`spyc -r`"),
        "the line doesn't name the jar, why, and the way on: {said:?}"
    );
    let (code, signaled) = terminal.exited();
    assert!(
        code != 0 && !signaled,
        "spyc exited {code} (signaled: {signaled})"
    );
    drop(readers);
    terminal.let_the_jar_end();
    eventually("the session's jar to end", || {
        spyc_jar::lock::state(&session) != spyc_jar::lock::LockState::Held
    });

    let again = Attached::start(&dirs, &["-r"]);
    again.wait_for("the restore picker", "Enter restore");
    // A probe still waiting on its answer may take a key, so Enter goes again.
    let mut looks = 0;
    eventually("the tab taken back, or its program started again", || {
        if looks % 40 == 0 {
            again.type_keys(b"\r");
        }
        looks += 1;
        described(&tab.0, "owner").as_deref() == Some("connected") || started_times(&starts) > 1
    });
    assert_eq!(
        started_times(&starts),
        1,
        "`spyc -r` started the tab's program again: {:?}",
        again.text()
    );
}

/// A cleaner took the session jar's files and another session's jar is bound
/// at its name by the time its spyc connects: the jar there refuses it.
#[test]
fn a_spyc_whose_name_another_sessions_jar_took_says_so_and_starts_nothing() {
    let unlinked = Unlinked::new(&[]);
    let socket = unlinked.jar.socket.clone();
    let terminal = Watching::attach(&socket, TOKEN);
    let spyc = held_program(&socket);
    // Its jar takes nobody once held here, so the terminal attached first.
    own_jar::fifo(&unlinked.pause, "socket-check");
    let check = held_at(unlinked.pause.join("socket-check"));
    std::fs::remove_file(&socket).unwrap();
    std::fs::remove_file(spyc_jar::lock::path(&socket)).unwrap();
    let other = Jar::start(&unlinked.dirs, socket);
    other.wait_for_spyc();
    let others = spyc_of(&other);
    drop(unlinked.program);
    ends_having_started_nothing(spyc, &unlinked.starts, 0);
    terminal.wait_for(
        "spyc to say another session's jar has its name",
        &format!("another session's jar answers at {NAME}"),
    );
    let (code, signaled) = terminal.exited();
    assert!(
        code != 0 && !signaled,
        "spyc exited {code} (signaled: {signaled})"
    );
    assert!(runs(others), "the session that has the name ended");
    drop(check);
    terminal.let_the_jar_end();
}

/// The session's jar was upgraded by hand between two images of its spyc,
/// and its new image couldn't resume: it holds spyc and takes nobody. The
/// program is a shell until the upgrade failed, then `exec`s spyc, as an
/// `:upgrade` in place `exec`s its new image. Nobody can read what that
/// spyc says: a held jar shows no one its terminal.
#[test]
fn a_spyc_whose_jar_only_holds_it_ends_having_started_nothing() {
    use spyc_jar::proto::reason;
    let dirs = Dirs::new();
    let starts = with_a_startup_tab(&dirs);
    own_jar::fifo(dirs.root.path(), "go");
    let go = dirs.root.path().join("go");
    let script = format!(
        "read _ < {}; exec {}",
        go.display(),
        env!("CARGO_BIN_EXE_spyc")
    );
    let jar = Jar::start_argv(
        &dirs,
        session_socket(&dirs, NAME),
        &[],
        &[("SPYC_JAR_RESUME_FAULT", Path::new("error"))],
        vec!["/bin/sh".into(), "-c".into(), script],
        None,
    );
    keep_token(&dirs, NAME);
    let go = held_at(go);
    let spyc = program_of(jar.process.id());
    let (mut owner, _) = connect_jar(&jar.socket, Role::Owner, TOKEN);
    let binary = Path::new(env!("CARGO_BIN_EXE_spyc")).with_file_name("spyc-jar");
    let upgrade = Msg::Upgrade {
        binary: binary.display().to_string(),
    };
    owner.send(&upgrade).unwrap();
    let mut patience = patience::Patience::new("the session's jar to hold its program");
    loop {
        match owner.recv(READ_POLL).unwrap() {
            Some(Msg::Refused { reason, .. }) if reason == reason::UPGRADE_FAILED => break,
            Some(Msg::Refused { reason, .. }) if reason == reason::UPGRADE_BUSY => {
                owner.send(&upgrade).unwrap();
            }
            other => patience.tick(|| format!("the jar last said {other:?}")),
        }
    }
    assert!(
        jar.described("held").is_some(),
        "premise: the jar only holds its program"
    );
    drop(go);
    ends_having_started_nothing(spyc, &starts, 0);
}
