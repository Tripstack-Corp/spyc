//! A tab whose jar's socket path is longer than a socket's can be says so
//! before anything is started, as a session's does (#1851).

// A module of its own, which the jar's source scans read as a test's.
#[cfg(test)]
mod checks {
    use std::os::unix::fs::PermissionsExt;
    use std::time::Duration;

    use super::super::place::{HOLD, Place};
    use super::super::test_dir::TestDir;
    use super::super::{Spec, spawn, tokens};

    /// #1851: with a socket directory too long to hold one, a tab's start
    /// says which directory, why, and what to set, and it starts no jar and
    /// saves no token.
    #[test]
    fn a_tab_whose_socket_path_is_too_long_says_which_directory() {
        let dir = TestDir::new("lp");
        let started = dir.path().join("started");
        let binary = dir.path().join("noting-jar");
        let body = format!(
            "#!/bin/sh\necho $$ >> '{}'\nexec '{}' \"$@\"\n",
            started.display(),
            super::super::test_dir::built_jar().display()
        );
        crate::fork_lock::write_file(&binary, body).unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();
        let base = dir.path().join("d".repeat(100));
        let place = Place {
            binary,
            dirs: vec![base.clone(), base.join("jars")],
            tokens: dir.path().join("tokens"),
            hold: HOLD,
            repaint_hold: Duration::from_secs(2),
        };
        let socket = place.socket("0123456789abcdef");
        let forget = crate::pane::earlier::Forget::default();
        let e = spawn(
            &Spec {
                place: place.clone(),
                name: "0123456789abcdef".into(),
                adopt: None,
                adopt_process: None,
                retake: false,
                only_back: false,
                after_quit: None,
                replay_from: None,
                exit_linger: None,
                watch: None,
                info: Vec::new(),
            },
            "true",
            &["true".into()],
            dir.path(),
            (24, 80),
            &[],
            (crate::pane::earlier::Earlier::None, &forget),
        )
        .map(drop)
        .expect_err("no socket can be bound there");
        let said = format!("{e:#}");
        assert!(!started.exists(), "a jar was started: {said}");
        assert!(tokens::load(&place, &socket).is_none(), "a token was saved");
        assert!(!forget.forgot(), "the tab forgot its program: {said}");
        for part in [
            "too long",
            &place.sockets().display().to_string(),
            &format!("{} bytes", socket.as_os_str().len()),
            "XDG_RUNTIME_DIR",
            "TMPDIR",
        ] {
            assert!(said.contains(part), "it doesn't say {part:?}: {said}");
        }
    }
}
