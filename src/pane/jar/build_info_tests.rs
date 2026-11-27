//! The store's check of a `spyc-jar` copy, under load (the 3.0 review,
//! C11): a copy whose `build-info` doesn't answer in time may be slow, not
//! broken, and what spyc says of it says so.

// A module of its own, which the jar's source scans read as a test's.
#[cfg(test)]
mod checks {
    use super::super::store;
    use super::super::test_dir::TestDir;

    /// C11, as the owner decided: a store copy whose `build-info` doesn't
    /// answer within the bound falls back to the `spyc-jar` beside spyc, and
    /// the reason names the bound and says the copy may be slow, not broken.
    /// The source here answers at once; its copy in the store never does.
    #[test]
    #[ignore = "red until #1444 (C11): fix/build-info-truth-1444"]
    fn a_store_copy_slow_to_answer_is_said_slow_not_broken() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TestDir::new("jbi");
        let source = dir.path().join("spyc-jar");
        std::fs::write(
            &source,
            format!(
                "#!/bin/sh\ncase \"$0\" in */jar-bin/*) exec sleep 3600;; esac\nprintf '%s\\n%s\\n' '{}' '{}'\n",
                store::OURS.commit,
                store::OURS.built
            ),
        )
        .unwrap();
        std::fs::set_permissions(&source, std::fs::Permissions::from_mode(0o755)).unwrap();
        let outcome = store::install(&dir.path().join("jar-bin"), &source, store::OURS);
        let store::Binary::Beside(at, why) = outcome else {
            panic!("premise: the copy didn't answer and the source did: {outcome:?}");
        };
        assert_eq!(at, source);
        assert!(
            why.contains("within 60 s") && why.contains("slow"),
            "the fallback's reason: {why}"
        );
    }
}
