//! A window closed in the middle of a `p` or an `:undo`: what stands under the name
//! is whole or isn't there, and what isn't there is still where it came from.

use super::detach_window::hold;
use super::*;

fn names(dir: &Path) -> Vec<String> {
    let there = std::fs::read_dir(dir).into_iter().flatten();
    let named = there.map(|e| e.unwrap().file_name().to_string_lossy().into_owned());
    named.collect()
}

/// `alpha-files.txt`, taken away by `away`, comes back by `back`, and the window
/// closes with that at `point`. It is whole then, or still in spyc's `store`.
fn closed_at(point: &str, away: (&[u8], &str), back: &[u8], store: &str) {
    let _turn = Turn::take();
    let (world, fifo) = World::pausing_spyc_at(point);
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let (home, project) = (world.home("ha", 0), world.project("alpha"));
    let file = project.join("alpha-files.txt");
    let text = "all of the file\n".repeat(100_000);
    std::fs::write(&file, &text).unwrap();
    let mut a = Spyc::start_closable(&world, spyc, (&home, &project));
    a.wait_drawn("alpha-files.txt");
    a.type_keys(away.0);
    eventually("it is away", || a.text().contains(away.1), || a.tail());
    let _ = std::fs::remove_file(&file);
    let pid = a.spyc_pid();
    a.type_keys(back);
    let gate = hold(&fifo, &format!("spyc stands at {point}"));
    a.close_terminal();
    // Most likely ending by now. It is held to the same if it isn't.
    std::thread::sleep(std::time::Duration::from_millis(300));
    drop(gate);
    eventually(
        "spyc ends, its terminal closed",
        || !alive(pid),
        || format!("spyc {pid} still runs"),
    );
    let left = names(&project);
    if left.is_empty() {
        assert_eq!(names(&world.state().join("spyc").join(store)).len(), 2);
    } else {
        assert_eq!(left, ["alpha-files.txt"]);
        assert!(std::fs::read_to_string(&file).unwrap() == text, "a part");
    }
}

#[test]
fn a_window_closed_in_the_middle_of_a_put_leaves_no_part() {
    closed_at("copy.begun", (b"yy", "yanked 1"), b"p", "inventory");
}

#[test]
fn a_window_closed_in_the_middle_of_an_undo_leaves_no_part() {
    let away: (&[u8], &str) = (b"Ry", "recoverable: gy");
    closed_at("restore.halfway", away, b":undo\r", "graveyard");
}
