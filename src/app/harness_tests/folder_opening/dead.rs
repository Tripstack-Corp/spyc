//! A disk that doesn't answer keeps the thread of each read it was asked for
//! until it does, so the reads asked of it are bounded (#60).

use super::meanwhile::lists;
use super::*;

/// Take what lands until `done`.
fn land_until(on: &mut Loop, what: &str, done: impl Fn(&Loop) -> bool) {
    crate::patience::until(what, Duration::from_millis(5), || {
        on.pass();
        done(on)
    });
}

/// Opening the same dead folder again and again leaves a few reads, and the
/// try under way is served by them: it opens once the disk answers, with what
/// was made since the read it waited on began.
#[test]
fn a_dead_folder_tried_forty_times_leaves_a_few_reads() {
    with_loop(|on| {
        let slow = ReadWatch::holding(&on.sub);
        for _ in 0..40 {
            on.keys("\n");
            slow.until_held();
            on.press(KeyCode::Esc);
        }
        on.keys("\ndd");
        slow.let_go();
        land_until(on, "the folder", |on| on.dir() == on.sub);
        assert_eq!(on.asked_to_delete(), Some(&[on.sub.join("inner.txt")][..]));
        assert!(slow.reads() <= 4, "{} reads", slow.reads());
    });
}

/// Folders that all fail to answer are bounded together. Past the bound a
/// folder isn't opened, and the user is told why; it opens once they answer.
#[test]
fn many_dead_folders_leave_a_bounded_number_of_reads() {
    with_loop(|on| {
        let dead: Vec<PathBuf> = (0..40).map(|n| on.sub.join(format!("d{n:02}"))).collect();
        let held: Vec<ReadWatch> = (dead.iter())
            .map(|dir| {
                std::fs::create_dir(dir).unwrap();
                ReadWatch::holding(dir)
            })
            .collect();
        let mut refused = 0;
        for (dir, slow) in dead.iter().zip(&held) {
            on.keys(&format!(":cd {}\n", dir.display()));
            on.pass();
            if on.app.state.cur().opening.is_none() {
                assert!(
                    on.said().contains("waiting on a slow disk"),
                    "{:?}",
                    on.said()
                );
                refused += 1;
                continue;
            }
            slow.until_held();
            on.press(KeyCode::Esc);
        }
        assert_eq!(refused, 40 - 32);

        drop(held);
        crate::patience::until("a folder to open", Duration::from_millis(5), || {
            on.pass();
            if on.dir() == on.here && on.app.state.cur().opening.is_none() {
                on.keys("\n");
            }
            on.dir() == on.sub
        });
        assert!(lists(on, "d39"));
    });
}
