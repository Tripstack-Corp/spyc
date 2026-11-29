//! A jar whose socket was deleted binds it again only in a directory that is
//! its user's alone (the 3.0 review, E2): one open to others, which another
//! user could have made where the jar's was, isn't trusted, and the jar says
//! so on its standard error rather than listen there. A jar whose directory
//! has gone where it can't make it again (a logout's) looks again soon.

use super::*;

#[test]
fn a_jar_never_binds_its_socket_again_in_a_directory_open_to_others() {
    use std::os::unix::fs::PermissionsExt;
    // A debug build looks at its socket this often, not once a minute.
    let mut jar = Jar::start_env(
        &[("SPYC_JAR_SOCKET_CHECK_MS", std::path::Path::new("100"))],
        &[],
        &sh("sleep 1000"),
    );
    let _owner = jar.connect(Role::Owner);
    let dir = jar.socket.parent().expect("its directory").to_path_buf();
    // Opened first: the jar looks at its socket often, and one
    // that found it gone before the directory opened would bind there at once.
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777)).expect("open it");
    std::fs::remove_file(&jar.socket).expect("delete the socket");
    let said = || std::fs::read_to_string(jar.stderr.path()).unwrap_or_default();
    let until = Instant::now() + WAIT;
    loop {
        assert!(
            !jar.socket.exists(),
            "the jar listened again in a directory open to others"
        );
        if said().contains("open to others") {
            break;
        }
        assert!(
            Instant::now() < until,
            "the jar never said why it doesn't listen again: {:?}",
            said()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).expect("close it");
    eventually("the socket back in its private directory", || {
        jar.socket.exists()
    });
}

/// R3-1 (issue #1425, round 3 of slice J's refuter): on Linux without
/// lingering, logind removes `/run/user/UID` at the user's last logout
/// while a jar runs on, and the jar can't make it again under the root-owned
/// `/run/user`. At the next login the directory comes back empty, and a
/// `spyc -r` before the jar's next socket check, a minute away, finds
/// nothing there and starts the program again. So a check that can't put
/// the jar's files back is followed by a short one, not the minute.
///
/// Here the first check comes at once and every one after it an hour later,
/// so only a short check can bring the socket back within the test. As the
/// first begins (`socket-check`), the jar's directory goes and a file takes
/// its place, so nothing can be made there; as it ends (`socket-checked`),
/// the directory is back, empty, as a login makes it.
#[test]
#[ignore = "red until R3-1 (fix/jar-socket-retry-1425)"]
fn a_jar_whose_directory_comes_back_listens_there_again_at_a_short_check() {
    use std::os::unix::fs::DirBuilderExt;
    let pause = Pause::new(&["socket-check", "socket-checked"]);
    let mut env = pause.env().to_vec();
    env.push((
        "SPYC_JAR_SOCKET_FIRST_CHECK_MS",
        std::path::Path::new("100"),
    ));
    env.push(("SPYC_JAR_SOCKET_CHECK_MS", std::path::Path::new("3600000")));
    let jar = Jar::start_env(&env, &[], &sh("sleep 1000"));
    let dir = jar.dir.path().to_path_buf();
    let lock = spyc_jar::lock::path(&jar.socket);

    let at = pause.reached("socket-check");
    std::fs::remove_dir_all(&dir).expect("log out: its directory goes");
    std::fs::write(&dir, b"").expect("and nothing can be made in its place");
    drop(at);
    let checked = pause.reached("socket-checked");
    assert!(
        !jar.socket.exists(),
        "the jar put its socket back where it can't"
    );
    std::fs::remove_file(&dir).expect("log in");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&dir)
        .expect("its directory back, empty");
    drop(checked);
    eventually(
        "the jar's socket and lock file back at a short check, an hour before its next full one",
        || jar.socket.exists() && lock.exists(),
    );
    let fields = spyc_jar::client::describe(&jar.socket).expect("the jar answers there");
    assert!(fields.iter().any(|(k, _)| k == "program_pid"), "{fields:?}");
}
