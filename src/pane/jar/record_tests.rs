//! A jar that fails leaves a record beside its socket (#1427), and a tab
//! whose jar failed says where it is, so the user has something to read.

// A module of its own, which the jar's source scans read as a test's.
#[cfg(test)]
mod checks {
    use std::path::PathBuf;
    use std::time::Duration;

    use crate::pane::pty_host::{PtyEvent, PtyHost, PtySpec};

    use super::super::place::{HOLD, Place};
    use super::super::test_dir::TestDir;

    /// The `spyc-jar` this build made.
    fn built_jar() -> PathBuf {
        let exe = std::env::current_exe().unwrap();
        super::super::warmed(
            exe.ancestors()
                .skip(1)
                .map(|d| d.join("spyc-jar"))
                .find(|j| j.is_file())
                .expect("a built spyc-jar: make test builds it"),
        )
    }

    /// #1427: a tab whose jar fails (here its input thread panics, as the
    /// debug build's `SPYC_JAR_PANIC` asks) says, on its screen, where the
    /// jar's record of it is.
    #[test]
    fn a_tab_whose_jar_failed_names_its_record() {
        let dir = TestDir::new("jrc");
        let place = Place {
            binary: built_jar(),
            dirs: vec![
                dir.path().join("spyc"),
                dir.path().join("spyc").join("jars"),
            ],
            tokens: dir.path().join("tokens"),
            hold: HOLD,
            repaint_hold: Duration::from_secs(2),
        };
        let spec = super::super::spec_for(Some(place.clone()), "0123456789abcdef", None).unwrap();
        let socket = place.socket("0123456789abcdef");
        let env = [("SPYC_JAR_PANIC".to_string(), "jar-input".to_string())];
        let mut host = PtyHost::spawn(PtySpec {
            project_env: &env,
            shell: None,
            command: "printf ready; exec cat",
            rows: 24,
            cols: 80,
            cwd: dir.path(),
            env: &[],
            term: "dumb",
            nudge_winch: false,
            debug_dump: false,
            exec_replace: false,
            capture_launch_env: false,
            jar: Some(spec),
            record: None,
            record_process: None,
            earlier: crate::pane::earlier::Earlier::None,
            forget: crate::pane::earlier::Forget::default(),
            keep_unfinished: false,
        })
        .unwrap();
        let rx = host.event_rx.take().unwrap();
        let mut seen = Vec::new();
        let mut typed = false;
        loop {
            match rx.recv_timeout(Duration::from_secs(20)) {
                Ok(PtyEvent::Bytes(b)) => seen.extend(b),
                Ok(PtyEvent::Closed) => break,
                Err(e) => panic!(
                    "the tab never ended: {e}: {:?}",
                    String::from_utf8_lossy(&seen)
                ),
            }
            if !typed && String::from_utf8_lossy(&seen).contains("ready") {
                host.write_all(b"x").unwrap();
                typed = true;
            }
        }
        let record = spyc_jar::record::path(&socket).display().to_string();
        let screen = String::from_utf8_lossy(&seen);
        assert!(typed, "premise: the program started: {screen:?}");
        assert!(
            screen.contains(&record),
            "the tab didn't say where its jar's record is: {screen:?}"
        );
    }

    /// #1427: a restored tab whose jar failed while no spyc ran starts a new
    /// jar at the same socket. The old record was never shown, and the new
    /// jar ends well, removing its own record. What the old one said is still
    /// kept beside the socket.
    #[test]
    fn a_new_jar_ending_well_keeps_the_old_unshown_record() {
        let dir = TestDir::new("jrp");
        let place = Place {
            binary: built_jar(),
            dirs: vec![
                dir.path().join("spyc"),
                dir.path().join("spyc").join("jars"),
            ],
            tokens: dir.path().join("tokens"),
            hold: HOLD,
            repaint_hold: Duration::from_secs(2),
        };
        place.prepare().unwrap();
        let socket = place.socket("0123456789abcdef");
        let record = spyc_jar::record::path(&socket);
        std::fs::write(&record, "old jar: thread jar-input panicked\n").unwrap();
        let spec = super::super::spec_for(Some(place), "0123456789abcdef", None).unwrap();
        let mut host = PtyHost::spawn(PtySpec {
            project_env: &[],
            shell: None,
            command: "printf ready; exit 0",
            rows: 24,
            cols: 80,
            cwd: dir.path(),
            env: &[],
            term: "dumb",
            nudge_winch: false,
            debug_dump: false,
            exec_replace: false,
            capture_launch_env: false,
            jar: Some(spec),
            record: None,
            record_process: None,
            earlier: crate::pane::earlier::Earlier::None,
            forget: crate::pane::earlier::Forget::default(),
            keep_unfinished: false,
        })
        .unwrap();
        let rx = host.event_rx.take().unwrap();
        spyc_jar::patience::install_hang_sampler();
        loop {
            match rx.recv_timeout(crate::patience::HANG_GUARD) {
                Ok(PtyEvent::Closed) => break,
                Ok(_) => {}
                Err(e) => panic!("hang guard, not a verdict: the tab never ended: {e}"),
            }
        }
        let _ = host.reap_exit();
        crate::patience::until(
            "premise: the new jar to end",
            Duration::from_millis(50),
            || !socket.exists(),
        );
        let kept = std::fs::read_dir(socket.parent().unwrap())
            .unwrap()
            .filter_map(Result::ok)
            .filter_map(|e| std::fs::read_to_string(e.path()).ok())
            .any(|text| text.contains("old jar: thread jar-input panicked"));
        assert!(
            kept,
            "the old jar's unshown record went with the new jar's good end"
        );
    }

    /// #1792: the protocol says what a record's lines are, for a reader of
    /// any later release: each kind's marker, what a line spyc doesn't know
    /// does, and example lines that read as their markers say.
    #[test]
    fn the_protocol_documents_a_records_format() {
        let doc = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/docs/architecture/jars/wire-v1.md"
        ))
        .expect("docs/architecture/jars/wire-v1.md");
        let section = doc
            .split("\n### A jar's record\n")
            .nth(1)
            .expect("wire-v1.md has a section on a jar's record");
        let section = section.split("\n### ").next().unwrap_or_default();
        let section = section.split("\n## ").next().unwrap_or_default();
        for kind in spyc_jar::record::Kind::ALL {
            assert!(
                section.contains(&format!("`{}`", kind.marker())),
                "the record's section doesn't name {kind:?}'s marker"
            );
        }
        assert!(
            section.contains("decides nothing"),
            "the record's section doesn't say what an unknown line does"
        );
        let example = section
            .split("```text\n")
            .nth(2)
            .and_then(|b| b.split("```").next())
            .expect("the record's section has an example after its format");
        assert!(!example.trim().is_empty(), "an empty example");
        for line in example.lines() {
            let marker = line
                .split_once(": ")
                .and_then(|(head, _)| head.rsplit(' ').next())
                .unwrap_or_default();
            assert_eq!(
                spyc_jar::record::read(line).map(|(k, _)| k.marker()),
                Some(marker),
                "an example line doesn't read as its marker says: {line}"
            );
        }
    }
}
