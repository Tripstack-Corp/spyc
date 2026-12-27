//! #2635: a user of macOS's own bash pastes two lines at it. That bash (3.2)
//! never asks for pastes to be marked, so spyc holds the lines, says so, takes
//! nothing typed for an answer and sends them on `^a >` alone.

use super::*;

/// The size of the terminal a spyc is started in.
const SCREEN: (usize, usize) = (30, 120);

const LINES: &[u8] = b"\x1b[200~echo one >> $RAN\necho two >> $RAN\n\x1b[201~";

#[test]
fn lines_pasted_into_macoss_bash_wait_for_the_chord_alone() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let home = world.home("ha", 0);
    std::fs::write(
        home.join(".spycrc.toml"),
        "[pane]\njars = true\ntabs = [\"/bin/bash --norc\"]\n",
    )
    .unwrap();
    let ran = world.root.join("ran");
    let vars = [
        ("RAN", ran.to_str().unwrap()),
        ("BASH_SILENCE_DEPRECATION_WARNING", "1"),
    ];
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let alpha = world.project("alpha");
    let mut a = Spyc::start_with(&world, spyc, (&home, &alpha), &[], &vars);
    let shows = |needle: &str| {
        let shown = || screen::shown(&a.text(), SCREEN);
        eventually(
            &format!("spyc shows {needle:?}"),
            || shown().contains(needle),
            shown,
        );
    };
    let lines = || std::fs::read_to_string(&ran).unwrap_or_default();
    shows("alpha-files.txt");
    shows("bash-");
    a.type_keys(b"\x01j");
    a.type_keys(LINES);
    shows("2 lines held till bash");
    a.type_keys(b"yes");
    shows("2 lines and 3 keys held");
    assert_eq!(lines(), "", "a key meant for the shell sent the lines");
    a.type_keys(b"\x01>");
    eventually("the lines run", || lines() == "one\ntwo\n", || a.tail());
    shows("sent 2 lines and 3 keys");
    // `yes` is on the prompt still, not run: `^u` clears it.
    a.type_keys(b"\x15echo three >> $RAN\r");
    eventually(
        "a line typed next runs",
        || lines().ends_with("three\n"),
        || a.tail(),
    );
    a.type_keys(b"exit\r");
    shows("[exited");
    a.type_keys(b"\x01k:q\r");
    assert!(a.exit().success(), "the quit failed: {}", a.tail());
}
