//! #2361: closing spyc's terminal types nothing into it. portable-pty's
//! `take_writer` gives a writer that, as it drops, writes a newline and the
//! terminal's end-of-file character (`^D`), and spyc reads that `^D` as Detach:
//! a test that closed the terminal while spyc still read could start a
//! handover.

use super::*;

/// Typed after the writer drops. The terminal keeps the order of what is
/// typed into it, so what its program reads before this is what the drop
/// typed.
const MARK: &[u8] = b"#";

/// The key writer [`Spyc::start_closable`] gives a terminal, dropped as
/// [`Spyc::close_terminal`] drops it, but with the terminal kept open: a
/// program there that reads its keys raw, as spyc does, reads nothing from
/// the drop.
// `_master` is named for keeping the PTY open; this types through it too.
#[allow(clippy::used_underscore_binding)]
#[test]
fn dropping_a_closable_terminals_key_writer_types_nothing() {
    let _turn = Turn::take();
    let world = World::new();
    let (script, read) = (world.root.join("reads-keys"), world.root.join("read"));
    write_program(
        &script,
        format!(
            "#!/bin/sh\nstty raw -echo\necho reads its keys\nexec cat > '{}'\n",
            read.display()
        ),
    )
    .unwrap();
    let home = world.home("ha", 0);
    let mut a = Spyc::start_closable(&world, &script, (&home, &world.project("alpha")));
    eventually(
        "the program reads its keys",
        || a.text().contains("reads its keys"),
        || a.tail(),
    );
    *a.keys.lock().unwrap() = Box::new(std::io::sink());
    // Through a plain copy, which types only this whatever the harness's does.
    let master = own_copy(&**a._master.lock().unwrap().as_ref().unwrap());
    std::fs::File::from(master).write_all(MARK).unwrap();
    let mut typed = Vec::new();
    eventually(
        "the program reads the mark",
        || {
            typed = std::fs::read(&read).unwrap_or_default();
            typed.ends_with(MARK)
        },
        || a.tail(),
    );
    typed.truncate(typed.len() - MARK.len());
    assert!(
        typed.is_empty(),
        "dropping the key writer typed {typed:02x?} into the terminal"
    );
    a.close_terminal();
    a.exit();
}
