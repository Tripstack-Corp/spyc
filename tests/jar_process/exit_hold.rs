//! How long a jar keeps the exit of a program that ended with nobody there.

use super::*;

/// How long the jars here keep an exit nobody collects (`--linger-ms`).
const HOLD: Duration = Duration::from_secs(2);

/// A jar told to keep an exit for [`HOLD`], whose owner left longer ago than
/// that before its program was let end: a hold counted from the owner's
/// leaving is over at the exit.
struct EndedAlone {
    jar: Jar,
    files: tempfile::TempDir,
}

impl EndedAlone {
    fn new() -> Self {
        let files = socket_dir();
        let go = files.path().join("go");
        // The program dates its end by the file it makes just before it. A
        // file's date can be a clock tick old (10 ms at most), and so can the
        // jar's: the sleep keeps the first the earlier by more than that.
        let program = format!(
            "{}; : > '{}'; sleep 0.05; echo RESULT=42; exit 7",
            test_programs::held_until(&go),
            files.path().join("ending").display()
        );
        let hold = HOLD.as_millis().to_string();
        let mut jar = Jar::start(&["--linger-ms", &hold], &sh(&program));
        let owner = jar.connect(Role::Owner);
        owner.send(&Msg::Replay { from: 0 }).expect("replay");
        // spyc crashes. The jar says for how many whole seconds it has had
        // no owner.
        drop(owner);
        eventually("the owner to be gone for longer than the hold", || {
            described(&jar, "owner")
                .strip_prefix("none for ")
                .and_then(|s| s.strip_suffix(" s"))
                .and_then(|s| s.parse().ok())
                .is_some_and(|secs: u64| secs > HOLD.as_secs())
        });
        std::fs::write(&go, "").expect("let the program end");
        Self { jar, files }
    }

    /// A new owner, come once the jar has the exit; `None` when the jar had
    /// ended by the time it was asked.
    fn new_owner(&mut self) -> Option<Client> {
        let mut exit = String::new();
        eventually("the exit, or the jar's end", || {
            let ended = self.jar.process.try_wait().ok().flatten().is_some();
            exit = spyc_jar::client::describe(&self.jar.socket)
                .map_or_else(|_| String::new(), |f| field(&f, "exit"));
            ended || !exit.is_empty()
        });
        if exit.is_empty() {
            return None;
        }
        assert_eq!(exit, "7", "the program's exit");
        match answered(&self.jar, Role::Owner, TOKEN) {
            Ok(owner) => Some(owner),
            Err(e) => {
                // An ending jar's socket goes before its connections do.
                assert!(
                    !self.jar.socket.exists(),
                    "the jar, still there, took no new owner: {e:#}"
                );
                None
            }
        }
    }

    /// The jar ends well, and no sooner than [`HOLD`] after its program did,
    /// by the times the two left: the program's file, and the jar's directory,
    /// last changed as the jar took its socket and its lock file out of it.
    fn assert_held_from_the_exit(&mut self) {
        assert!(self.jar.ended(), "the jar ends once its hold is over");
        let status = self.jar.process.wait().expect("the jar's status");
        assert!(status.success(), "the jar's exit status: {status:?}");
        assert!(!self.jar.socket.exists(), "the jar left its socket");
        let changed = |at: &std::path::Path| {
            std::fs::metadata(at)
                .and_then(|m| m.modified())
                .unwrap_or_else(|e| panic!("when {} changed: {e}", at.display()))
        };
        let ending = changed(&self.files.path().join("ending"));
        let gone = changed(self.jar.dir.path());
        let held = gone.duration_since(ending).expect("the jar outlives it");
        assert!(held >= HOLD, "the jar kept the exit for only {held:?}");
    }
}

/// A program that ends while nobody is there keeps its exit for the hold,
/// counted from the exit, not from when its owner left: an owner that comes
/// back at once finds it, with the last of the output. A loaded machine can
/// bring this one back after the hold; the jar's end then says whether it
/// kept to it.
#[test]
fn an_exit_with_nobody_there_is_kept_from_the_exit() {
    let mut alone = EndedAlone::new();
    let Some(mut back) = alone.new_owner() else {
        alone.assert_held_from_the_exit();
        return;
    };
    back.send(&Msg::Replay { from: 0 }).expect("replay");
    let seen = read_until(&mut back, true, |s| {
        s.frames.iter().any(|f| matches!(f, Msg::Exited { .. }))
    });
    assert!(
        seen.contains("RESULT=42"),
        "the last of the output is there"
    );
    assert!(
        seen.frames
            .iter()
            .any(|f| matches!(f, Msg::Exited { code: 7, .. })),
        "{:?}",
        seen.frames
    );
}

/// The same hold with nobody coming back: the jar ends by itself, the whole
/// hold after the exit.
#[test]
fn an_exit_nobody_comes_back_for_is_held_from_the_exit() {
    EndedAlone::new().assert_held_from_the_exit();
}
