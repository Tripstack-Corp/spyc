//! #2610: a tab's program has the window's size as it is now, never one the
//! window had. A change while `$` or the editor has the terminal goes to that
//! program alone, and the input reader hears its bell as a window's change.

use super::subshell::{PROMPT, drawn_after, shown_since};
use super::*;

/// Every width the one tab's program was given, up to `last`, as its jar's log
/// has them: a width given twice running is there once.
fn widths_until(world: &World, last: u16, a: &Spyc) -> Vec<u16> {
    let socket = world.jars().remove(0);
    let token = (world.state().join("spyc/jar-tokens")).join(socket.file_stem().unwrap());
    let token = spyc_jar::client::read_token_file(&token).unwrap();
    let (mut jar, _) = connect_jar(&socket, Role::Reader, &token);
    jar.send(&Msg::Replay { from: 0 }).unwrap();
    let mut given: Vec<u16> = Vec::new();
    let mut patience = patience::Patience::new("the tab's program is given the window's width");
    while given.last() != Some(&last) {
        if let Some(Msg::Resized { cols, .. }) = jar.recv(READ_POLL).unwrap() {
            given.push(cols);
            given.dedup();
        }
        patience.tick(|| format!("wanted {last}, given {given:?}; {}", a.tail()));
    }
    given
}

/// A visit to `$`, the window made `cols` wide during it.
fn visit(a: &Spyc, cols: u16) {
    let from = a.seen.lock().unwrap().len();
    a.type_keys(b"$");
    eventually(
        "the subshell prompts",
        || shown_since(a, from).contains(PROMPT),
        || a.tail(),
    );
    a.resize(30, cols);
    a.type_keys(b"echo left-$((6*7)); exit\r");
    drawn_after(a, from, "left-42");
}

/// The window made narrower during each of two visits to `$`: its tab's
/// program is given each width once, and none again that the window has left.
#[test]
fn a_window_resized_in_two_visits_to_a_subshell_never_goes_back_a_size() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let (home, alpha) = (world.home("ha", 1), world.project("alpha"));
    let vars = [("PS1", PROMPT), ("ENV", "")];
    let a = Spyc::start_with(&world, spyc, (&home, &alpha), &[], &vars);
    a.wait_drawn("alpha-files.txt");
    running(&world, &[(a.pid(), 1)]);
    for cols in [110, 100] {
        visit(&a, cols);
        widths_until(&world, cols, &a);
    }
    // A last change, handled after everything the visits left the loop.
    a.resize(30, 90);
    assert_eq!(
        widths_until(&world, 90, &a),
        [120, 110, 100, 90],
        "a size the window no longer had"
    );
}
