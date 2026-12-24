//! #2620: what is pasted as spyc is continued after a stop from outside it.
//! spyc takes its terminal back then, and set it to the shell's line mode on
//! the way: a line there is held to 4095 bytes on Linux, and the terminal
//! dropped the rest of a paste that came meanwhile.

use super::detach_window::hold;
use super::*;
use rustix::process::{Pid, Signal, kill_process};

/// The point spyc stands at as it takes its terminal back.
const TAKES_BACK: &str = "continued.modes";

/// More than a terminal's line holds, each part of it unlike the next.
fn long_text() -> String {
    let parts: Vec<String> = (0..5000).map(|n| format!("{n:05}.")).collect();
    parts.concat()
}

/// spyc, its one tab a program that writes what it reads to `got`, is stopped
/// and continued, and a paste comes as it sets its terminal's modes: the
/// program reads all of it.
#[test]
fn a_paste_as_spyc_is_continued_reaches_the_program_whole() {
    let _turn = Turn::take();
    let (world, point) = World::pausing_spyc_later(TAKES_BACK);
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let home = world.home("ha", 0);
    let got = world.root.join("got");
    let program = format!(
        "sh -c 'stty raw -echo || exit 1; echo reads-now; exec cat > {}'",
        got.display()
    );
    std::fs::write(
        home.join(".spycrc.toml"),
        format!("[pane]\njars = true\ntabs = [{program:?}]\n"),
    )
    .unwrap();
    let a = Spyc::start(&world, spyc, (&home, &world.project("alpha")), &[], None);
    a.wait_drawn("alpha-files.txt");
    a.wait_drawn("reads-now");
    let read = || std::fs::read_to_string(&got).unwrap_or_default();
    a.type_keys(b"\x011begin:");
    let short = || format!("the program read {} bytes; {}", read().len(), a.tail());
    eventually("the program reads a key", || read() == "begin:", short);

    make_fifo(&point);
    let pid = Pid::from_raw(a.pid()).unwrap();
    kill_process(pid, Signal::STOP).unwrap();
    kill_process(pid, Signal::CONT).unwrap();
    let gate = hold(&point, "spyc, continued, takes its terminal back");
    a.type_keys(format!("\x1b[200~{}\x1b[201~", long_text()).as_bytes());
    drop(gate);
    eventually("spyc has its terminal raw", || a.raw(), || a.tail());
    // The end once more, for a paste that lost its own.
    a.type_keys(b"\x1b[201~:end");
    eventually(
        "the program reads what follows the paste",
        || read().ends_with(":end"),
        short,
    );
    let (read, want) = (read(), format!("begin:{}:end", long_text()));
    assert!(
        read == want,
        "the program read {} of the {} bytes typed: a hole from byte {}",
        read.len(),
        want.len(),
        read.bytes()
            .zip(want.bytes())
            .take_while(|(r, w)| r == w)
            .count()
    );
}
