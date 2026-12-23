//! #2579: `^C` in the viewer of a `!` command that waits for a slow
//! `spyc-jar` cancels it. A stand-in `spyc-jar` beside a copy of spyc says
//! nothing until the test lets it, so spyc's check of it holds the command's
//! start, for ever in one test. The command never runs, spyc goes on as if it
//! had ended, and a quit waits for nothing.

use super::starting_tab::drawn_since;
use super::*;

/// The files a case watches.
struct Marks {
    /// The stand-in was asked its build.
    began: PathBuf,
    /// Lets the stand-in answer.
    go: PathBuf,
    /// The cancelled command ran.
    ran: PathBuf,
}

/// A spyc whose `spyc-jar` answers nothing yet, with a `!` command that
/// waits for it cancelled by `^C`.
fn cancelled(world: &World) -> (Spyc, Marks) {
    let marks = Marks {
        began: world.root.join("began"),
        go: world.root.join("go"),
        ran: world.root.join("ran"),
    };
    let built = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let bin = world.root.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let spyc = bin.join("spyc");
    copy_program(built, &spyc).unwrap();
    let jar = built.with_file_name("spyc-jar");
    write_program(
        bin.join("spyc-jar"),
        test_programs::gated_jar(Some(&marks.began), &marks.go, &jar),
    )
    .unwrap();
    // macOS scans a new executable on its first run: not inside the waits.
    let _ = std::process::Command::new(&spyc)
        .arg("--version")
        .fork_output();
    let dirs = (world.home("ha", 0), world.project("alpha"));
    let a = Spyc::start(world, &spyc, (&dirs.0, &dirs.1), &[], None);
    a.wait_drawn("alpha-files.txt");
    eventually("spyc-jar is asked", || marks.began.exists(), || a.tail());
    a.type_keys(format!("!touch {}\r", marks.ran.display()).as_bytes());
    eventually(
        "the command's viewer opens",
        || squeezed(&a.text()).contains("running...("),
        || a.tail(),
    );
    let at = a.seen.lock().unwrap().len();
    a.type_keys(b"\x03");
    eventually(
        "the viewer says the command was interrupted",
        || drawn_since(&a.seen, at).contains("interrupted"),
        || a.tail(),
    );
    (a, marks)
}

#[test]
fn a_cancelled_capture_doesnt_hold_a_quit_while_spyc_jar_never_answers() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (mut a, marks) = cancelled(&world);
    a.type_keys(b"q:q\r");
    assert!(a.exit().success(), "the quit failed: {}", a.tail());
    assert!(!marks.ran.exists(), "the cancelled command ran");
}

#[test]
fn a_cancelled_capture_never_runs_once_spyc_jar_answers() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (a, marks) = cancelled(&world);
    std::fs::write(&marks.go, "").unwrap();
    let second = world.root.join("second");
    a.type_keys(format!("q!touch {}\r", second.display()).as_bytes());
    eventually(
        "the next command runs",
        || {
            assert!(!marks.ran.exists(), "the cancelled command ran");
            second.exists()
        },
        || a.tail(),
    );
    assert!(!marks.ran.exists(), "the cancelled command ran");
}
