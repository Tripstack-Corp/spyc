//! A tab whose terminal closes before its program ends (#2311). On macOS
//! the close comes during the session leader's exit, before the exit can be
//! waited for, so a loop that looks at once can miss the status; a busy
//! machine holds the two apart longer, and a program that lets go of its
//! terminal holds them apart as long as it likes. Here the test holds them
//! apart: the host's terminal is a socket the test closes, and its program a
//! child that ends when the test lets it.

use std::os::unix::net::UnixStream;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use portable_pty::PtySize;

use super::{InputWriter, PtyHost, native};
use crate::fork_lock::Fork as _;
use crate::pane::tabs::{AsGiven, PaneTabs, TabEntry, TabInfo};
use crate::pane::{Pane, PaneEngine, PaneWake};

/// A host whose program is `program` and whose terminal's output is
/// `output`: the terminal closes when the other end of `output` does,
/// whatever `program` is doing.
fn host_apart(program: std::process::Child, output: UnixStream) -> PtyHost {
    let size = PtySize {
        rows: 24,
        cols: 80,
        pixel_width: 0,
        pixel_height: 0,
    };
    let (master, _slave) = native::open(size).expect("a PTY for the host's input");
    let input =
        InputWriter::new(portable_pty::MasterPty::take_writer(&master).expect("the PTY's writer"))
            .expect("the host's input");
    PtyHost::running(
        (Box::new(master), Box::new(output), input, Box::new(program)),
        (24, 80),
        false,
    )
}

/// The label `tabs`' tab has.
fn label(tabs: &PaneTabs) -> String {
    tabs.active_info()
        .label
        .as_given(AsGiven::ForTest)
        .to_string()
}

/// As the loop does: at each wake, drain the tab and mark it, until `done`.
fn on_each_wake(
    tabs: &mut PaneTabs,
    woken: &mpsc::Receiver<()>,
    what: &str,
    done: fn(&PaneTabs) -> bool,
) {
    let mut patience = crate::patience::Patience::new(what);
    while !done(tabs) {
        if woken.try_recv().is_ok() {
            tabs.active_mut().drain_output();
            tabs.mark_exited();
        }
        patience.tick(|| format!("the tab is labelled {:?}", label(tabs)));
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The program's exit is seen once it comes, the loop woken for it, and the
/// tab's `[exited ?]`, put up at the terminal's close, takes its status.
#[test]
fn a_tab_whose_terminal_closes_before_its_program_ends_shows_its_exit() {
    let dir = tempfile::tempdir().unwrap();
    let go = dir.path().join("go");
    let script = format!("{}; exit 3", crate::test_programs::held_until(&go));
    let program = std::process::Command::new("sh")
        .args(["-c", &script])
        .fork_spawn()
        .expect("start the program");
    let (terminal, output) = UnixStream::pair().unwrap();
    let (tx, woken) = mpsc::channel();
    let wake: PaneWake = Arc::new(move || {
        let _ = tx.send(());
    });
    let engine = <PaneEngine as crate::pane::engine::Engine>::new(24, 80, 100);
    let pane = Pane::adopt(host_apart(program, output), engine, wake);
    let mut tabs = PaneTabs::new(TabEntry::new(pane, TabInfo::new("held", dir.path())));

    drop(terminal);
    on_each_wake(&mut tabs, &woken, "the terminal's close", |tabs| {
        tabs.active().is_closed()
    });
    assert_eq!(
        label(&tabs),
        "held [exited ?]",
        "premise: the program runs on past its terminal"
    );
    std::fs::write(&go, "").unwrap();
    on_each_wake(&mut tabs, &woken, "the tab's program to end", |tabs| {
        tabs.active().exit_status().is_some()
    });
    assert_eq!(
        tabs.active()
            .exit_status()
            .map(portable_pty::ExitStatus::exit_code),
        Some(3)
    );
    assert_eq!(label(&tabs), "held [exited 3]");
}
