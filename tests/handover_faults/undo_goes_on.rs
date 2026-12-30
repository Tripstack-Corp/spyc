//! An `:undo` of a folder over one of its name, cut short with some of its files in: the
//! next one brings the others (#2701).

use super::detach_window::hold;
use super::*;

/// How many files the removed folder has.
const FILES: usize = 40;

fn names(dir: &Path) -> Vec<String> {
    let there = std::fs::read_dir(dir).into_iter().flatten();
    let named = there.map(|e| e.unwrap().file_name().to_string_lossy().into_owned());
    named.collect()
}

#[test]
fn an_undo_cut_short_goes_on_with_the_next_one() {
    let _turn = Turn::take();
    let (world, fifo) = World::pausing_spyc_at("restore.joins");
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let (home, project) = (world.home("ha", 0), world.project("alpha"));
    let big = project.join("big");
    std::fs::remove_file(project.join("alpha-files.txt")).unwrap();
    std::fs::create_dir(&big).unwrap();
    let file = |n: usize| big.join(format!("f{n}"));
    for n in 0..FILES {
        std::fs::write(file(n), format!("file {n}\n")).unwrap();
    }
    let graveyard = world.state().join("spyc/graveyard");

    let mut a = Spyc::start(&world, spyc, (&home, &project), &[], None);
    a.wait_drawn("big");
    a.type_keys(b"Ry");
    eventually(
        "it is away",
        || a.text().contains(":graveyard"),
        || a.tail(),
    );
    assert!(!big.exists(), "premise");
    std::fs::create_dir(&big).unwrap();
    std::fs::write(big.join("mine"), "new").unwrap();
    // The second goes on from what the first brought, and is cut short too.
    let mut before = 0;
    for _ in 0..2 {
        a.type_keys(b":undo\r");
        let gate = hold(&fifo, "spyc stands with a part of the folder in");
        // SAFETY: a plain call, to the spyc this test started and hasn't waited for.
        assert_eq!(unsafe { libc::kill(a.pid(), libc::SIGKILL) }, 0);
        a.exit();
        drop(gate);
        let part = (0..FILES).filter(|n| file(*n).exists()).count();
        assert!(before < part && part < FILES, "premise: {before}, {part}");
        assert_eq!(names(&graveyard).len(), 2, "premise: the entry stays");
        before = part;
        a = Spyc::start(&world, spyc, (&home, &project), &[], None);
        a.wait_drawn("big");
    }

    // What reaches the point from now on goes on.
    std::fs::remove_file(&fifo).unwrap();
    let b = a;
    b.type_keys(b":undo\r");
    let done = || names(&graveyard).is_empty();
    eventually(
        "the undo ends",
        || done() || b.text().contains("exists"),
        || b.tail(),
    );
    assert!(done(), "it was refused: {}", b.tail());
    for n in 0..FILES {
        let text = std::fs::read_to_string(file(n));
        assert_eq!(text.ok(), Some(format!("file {n}\n")), "f{n}");
    }
    assert_eq!(std::fs::read_to_string(big.join("mine")).unwrap(), "new");
    assert_eq!(names(&big).len(), FILES + 1, "nothing of spyc's stays");
}
