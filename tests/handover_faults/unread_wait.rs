//! `^d` typed into a real spyc whose program has read nothing of a long paste.
//! `^c` ends its wait: spyc stays, no session's jar was started, and the
//! program gets the paste whole. With no key it goes at the wait's limit, as it
//! always did, and the terminal says whose input may be lost.

use super::starting_tab::drawn_since;
use super::*;

#[path = "unread_wait_ends.rs"]
mod ends;

/// Far past what a terminal holds.
const PASTE: usize = 200_000;

struct Pasted {
    world: World,
    a: Spyc,
    before: Before,
}

impl Pasted {
    /// Let the program read.
    fn lets_it_read(&self) {
        std::fs::write(self.world.root.join("go"), "").unwrap();
    }

    fn got(&self) -> Vec<u8> {
        std::fs::read(self.world.root.join("got")).unwrap_or_default()
    }

    fn says(&self, at: usize, what: &str) {
        eventually(
            &format!("spyc says {what:?}"),
            || drawn_since(&self.a.seen, at).contains(&squeezed(what)),
            || self.a.tail(),
        );
    }

    fn seen(&self) -> usize {
        self.a.seen.lock().unwrap().len()
    }
}

/// How much input waits unread in the terminal at `path`.
fn waits_in(path: &str) -> u64 {
    use std::os::unix::fs::OpenOptionsExt;
    let flags = (rustix::fs::OFlags::NOCTTY | rustix::fs::OFlags::NONBLOCK).bits();
    let tty = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(flags.cast_signed())
        .open(path)
        .unwrap();
    rustix::io::ioctl_fionread(&tty).unwrap()
}

/// A plain spyc with a tab whose program reads nothing until it is let, the
/// paste typed at it, `^d` typed in the list and its question up.
fn detach_asks() -> Pasted {
    asks_by(b"\x04")
}

/// [`detach_asks`], `keys` typed for the `^d`.
fn asks_by(keys: &[u8]) -> Pasted {
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let at = |name: &str| world.root.join(name);
    let script = at("reader");
    let program = test_programs::notes_its_start_and_reads_once_let(
        &world.starts_file(),
        &at("go"),
        &at("got"),
    );
    let tty = at("tty").display().to_string();
    write_program(&script, format!("#!/bin/sh\ntty > {tty}\n{program}\n")).unwrap();
    let home = world.home("ha", 0);
    std::fs::write(
        home.join(".spycrc.toml"),
        format!("[pane]\ntabs = [\"{}\"]\n", script.display()),
    )
    .unwrap();
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let a = Spyc::start(&world, spyc, (&home, &world.project("alpha")), &[], None);
    a.wait_drawn("alpha-files.txt");
    a.wait_drawn("reads-later");
    let before = running(&world, &[(a.pid(), 1)]);
    a.type_keys(b"\x01j");
    let mut paste = b"\x1b[200~".to_vec();
    paste.resize(paste.len() + PASTE, b'x');
    paste.extend(b"\x1b[201~");
    a.type_keys(&paste);
    // A jar that hasn't come to the paste yet looks as one that passed it on.
    eventually(
        "the paste fills the program's terminal",
        || waits_in(std::fs::read_to_string(&tty).unwrap().trim()) > 512,
        || a.tail(),
    );
    a.type_keys(&[b"\x01k", keys].concat());
    let pasted = Pasted { world, a, before };
    pasted.says(0, "hasn't read all its input");
    pasted
}

/// `^c` in the wait keeps spyc, and the paste is read whole. A `^d` then goes,
/// losing nothing.
#[test]
fn ctrl_c_ends_the_wait_for_an_unread_paste_and_nothing_is_lost() {
    stopped_by_ctrl_c(b"\x04");
}

/// So it does when the detach was typed as `:detach`.
#[test]
fn ctrl_c_ends_a_detach_commands_wait_and_nothing_is_lost() {
    stopped_by_ctrl_c(b":detach\r");
}

fn stopped_by_ctrl_c(keys: &[u8]) {
    let _turn = Turn::take();
    let mut p = asks_by(keys);
    let at = p.seen();
    p.a.type_keys(b"y");
    p.says(at, "detach (^c stops): waiting for");
    p.a.type_keys(b"\x03");
    p.says(at, "detach: stopped waiting; spyc stays");
    p.lets_it_read();
    eventually(
        "the program reads the paste",
        || p.got().len() == PASTE,
        || format!("{} bytes; {}", p.got().len(), p.a.tail()),
    );
    assert!(p.got().iter().all(|b| *b == b'x'), "not as it was pasted");
    assert!(p.a.child.try_wait().unwrap().is_none(), "{}", p.a.tail());
    assert!(p.world.sessions().is_empty(), "a session's own jar started");
    p.a.type_keys(b"\x04\x04");
    assert!(p.a.exit().success(), "the ^d failed: {}", p.a.tail());
    nothing_lost(&p.world, &p.before, "a ^d after a stopped wait");
}

/// With no key typed the `^d` goes at the wait's limit, through a whole
/// handover, and says what may be lost.
#[test]
fn a_detach_goes_at_the_limit_from_a_program_that_reads_nothing() {
    let _turn = Turn::take();
    let mut p = detach_asks();
    p.a.type_keys(b"y");
    assert!(p.a.exit().success(), "the ^d failed: {}", p.a.tail());
    let said = squeezed(&p.a.text());
    assert!(
        said.contains(&squeezed("hadn't read all its input, and may have lost")),
        "it went unsaid: {}",
        p.a.tail()
    );
    nothing_lost(
        &p.world,
        &p.before,
        "a ^d from a program that reads nothing",
    );
}
