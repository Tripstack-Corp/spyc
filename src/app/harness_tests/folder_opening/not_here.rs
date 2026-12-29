//! What isn't on this Mac yet (#2837): its mark in the list, how it goes, and
//! what `:grep` and `F` say of the ones they passed by. No real one is made, as
//! only the system can: a [`NotHere`] says it.

use super::files::{pager, z};
use super::*;
use crate::fs::not_here::stand_in::NotHere;

/// The screen, `w` by `h`, a line for each row.
fn screen(app: &mut App, w: u16, h: u16) -> String {
    app.view.term_size = (w, h);
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
    terminal.draw(|frame| app.render(frame)).unwrap();
    let buffer = terminal.backend().buffer();
    let row = |y| (0..w).map(move |x| buffer[(x, y)].symbol());
    let rows = (0..h).map(|y| row(y).collect::<String>().trim_end().to_owned());
    rows.collect::<Vec<_>>().join("\n")
}

/// Read the column's folder again, as a change in it has the loop do.
fn heard_a_change(on: &mut Loop) {
    on.app.spawn_listing_refresh();
    on.land();
}

fn ends(on: &mut Loop, ended: impl Fn(&App) -> bool) {
    crate::patience::until("the search to end", Duration::from_millis(5), || {
        on.app.drain_pager_stream();
        on.app.drain_find_picker();
        ended(&on.app)
    });
}

/// `:grep needle` to its end: its title and its lines.
fn grepped(on: &mut Loop) -> (String, Vec<String>) {
    on.app.open_grep_pager("needle");
    ends(on, |app| {
        !app.view.project().pager.as_ref().unwrap().streaming
    });
    let view = pager(on).unwrap();
    let lines = view.lines.iter().map(ToString::to_string).collect();
    (view.title.clone(), lines)
}

#[test]
fn a_file_and_a_folder_that_arent_here_are_marked_in_either_column() {
    with_loop(|on| {
        let away = [on.here.join("0dir"), z(on)].map(|path| NotHere::of(&path));
        heard_a_change(on);
        let shown = screen(&mut on.app, 80, 24);
        assert!(
            shown.contains("0dir/⇣") && shown.contains("z.txt⇣"),
            "{shown}"
        );
        assert!(!shown.contains("sub/⇣"), "{shown}");

        let other = on.other();
        let there = NotHere::of(&other.join("o.txt"));
        on.app.open_second_commander_at(&other);
        let shown = screen(&mut on.app, 80, 24);
        assert!(
            shown.contains("z.txt⇣") && shown.contains("o.txt⇣"),
            "{shown}"
        );
        drop((away, there));
    });
}

/// The mark takes no cell from any name but one that is cut, at any width, so
/// the list stays where it is as marks come and go.
#[test]
fn a_mark_moves_no_name() {
    with_loop(|on| {
        for n in 0..60 {
            let name = format!("{n:02}{}", "x".repeat(n % 23));
            std::fs::write(on.here.join(name), "").unwrap();
        }
        heard_a_change(on);
        let plain = [20, 40, 80, 120].map(|w| (w, screen(&mut on.app, w, 24)));
        let away: Vec<NotHere> = (0..60)
            .filter(|n| n % 3 != 0)
            .map(|n| NotHere::of(&on.here.join(format!("{n:02}{}", "x".repeat(n % 23)))))
            .collect();
        heard_a_change(on);
        for (w, plain) in plain {
            let marked = screen(&mut on.app, w, 24);
            assert!(marked.contains('⇣'), "{w}:\n{marked}");
            for (was, is) in plain.lines().zip(marked.lines()) {
                let was = was.chars().chain(std::iter::repeat(' '));
                for (is, was) in is.chars().zip(was) {
                    assert!(is == was || is == '⇣', "{w}:\n{plain}\n{marked}");
                }
            }
        }
        drop(away);
    });
}

/// The next read of the folder has it: what the watch starts, and what an open
/// does itself, as nothing says that the watch hears of a download.
#[test]
fn the_mark_goes_once_the_file_has_come() {
    with_loop(|on| {
        let away = NotHere::of(&z(on));
        heard_a_change(on);
        assert!(screen(&mut on.app, 80, 24).contains("z.txt⇣"));
        drop(away);
        heard_a_change(on);
        assert!(!screen(&mut on.app, 80, 24).contains('⇣'));

        let _comes = NotHere::until_read(&z(on));
        heard_a_change(on);
        assert!(screen(&mut on.app, 80, 24).contains("z.txt⇣"));
        on.on(&z(on));
        on.keys("\n");
        while pager(on).is_none() {
            on.land();
        }
        on.keys("q");
        crate::patience::until("the mark to go", Duration::from_millis(5), || {
            on.pass();
            !screen(&mut on.app, 80, 24).contains('⇣')
        });
    });
}

/// `:grep` finds what is here, and says what it passed by.
#[test]
fn a_search_of_contents_passes_by_what_isnt_here_and_says_so() {
    with_loop(|on| {
        for file in ["a.txt", "b.txt", "0dir/c.txt"] {
            std::fs::write(on.here.join(file), "needle\n").unwrap();
        }
        let hits = |lines: &[String]| {
            let mut hits: Vec<_> = lines.iter().filter(|l| l.ends_with(": needle")).collect();
            hits.sort();
            hits.into_iter().map(|l| l.clone()).collect::<Vec<_>>()
        };
        let all = [
            "0dir/c.txt:1:1: needle",
            "a.txt:1:1: needle",
            "b.txt:1:1: needle",
        ];
        let (title, lines) = grepped(on);
        assert_eq!(hits(&lines), all);
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert!(title.ends_with("— 3 matches"), "{title}");

        let file = NotHere::of(&on.here.join("b.txt"));
        let words = "1 file not on this Mac wasn't searched";
        let (title, lines) = grepped(on);
        assert_eq!(hits(&lines), all[..2]);
        assert_eq!(lines.last().unwrap(), words);
        assert!(
            title.ends_with(&format!("— 2 matches — {words}")),
            "{title}"
        );

        let folder = NotHere::of(&on.here.join("0dir"));
        let words = "1 file and 1 folder not on this Mac weren't searched";
        let (title, lines) = grepped(on);
        assert_eq!(hits(&lines), all[1..2]);
        assert_eq!(lines.last().unwrap(), words);
        assert!(title.ends_with(words), "{title}");
        drop((file, folder));
    });
}

/// `F` goes by names, so it lists a file that isn't here, and doesn't go into
/// a folder whose names would have to be fetched.
#[test]
fn a_search_of_names_goes_into_no_folder_that_isnt_here_and_says_so() {
    with_loop(|on| {
        let away = [z(on), on.sub.clone()].map(|path| NotHere::of(&path));
        on.app.open_find_picker();
        ends(on, |app| {
            app.runtime.find_picker.as_ref().unwrap().walk_complete
        });
        let picker = on.app.runtime.find_picker.as_ref().unwrap();
        assert_eq!(picker.filtered, [PathBuf::from("z.txt")]);
        let title = &pager(on).unwrap().title;
        assert!(
            title.ends_with("1 folder not on this Mac wasn't searched"),
            "{title}"
        );
        drop(away);
    });
}
