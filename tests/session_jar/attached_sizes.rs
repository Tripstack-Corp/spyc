//! The size of the terminal attached to a session: spyc's layout after a resize
//! through the client, every size down to none and an attach from a terminal that
//! has no size.

use super::*;

/// #1874: an attached terminal squeezed to every size from 0x0 to 4x12, one
/// at a time, past the 3x10 floor on both sides. The session's spyc hears
/// each size, draws for it and lives through it, and draws its frame again
/// once the terminal grows back.
#[test]
fn an_attached_session_lives_through_every_size_up_to_4x12() {
    let dirs = Dirs::new();
    let jar = session(&dirs, NAME);
    let mut term = Attached::start(&dirs, &["attach", NAME]);
    term.wait_drawn(NAME);
    let mut heard = 0;
    for rows in 0..=4u16 {
        for cols in 0..=12u16 {
            let printed = jar.printed();
            term.resize(rows, cols);
            let size = format!("{rows}x{cols}");
            eventually(&format!("the session to hear {size} and draw"), || {
                assert!(
                    spyc_runs(&jar),
                    "the session's spyc ended at {size}; the terminal showed:\n{:?}",
                    term.text()
                );
                jar.described("size").as_deref() == Some(size.as_str()) && jar.printed() > printed
            });
            heard += 1;
        }
    }
    assert_eq!(heard, 5 * 13, "every size from 0x0 to 4x12 was heard");
    let mark = term.text().len();
    term.resize(30, 100);
    patience::until_seen(
        "the frame drawn again at 30x100",
        Duration::from_millis(50),
        || term.text().get(mark..).is_some_and(|t| t.contains(NAME)),
        || format!("the terminal showed:\n{:?}", term.text().get(mark..)),
    );
    term.quit_spyc();
}

/// #1874: an attached session below the floor takes no key but detach. `Q Q`
/// and `:q` typed there quit nothing, and `^d` detaches, the session's spyc
/// running on.
#[test]
fn an_attached_session_below_the_floor_takes_only_detach() {
    let dirs = Dirs::new();
    let jar = session(&dirs, NAME);
    let mut term = Attached::start(&dirs, &["attach", NAME]);
    term.wait_drawn(NAME);
    let printed = jar.printed();
    term.resize(2, 9);
    eventually("the session to hear 2x9 and draw", || {
        jar.described("size").as_deref() == Some("2x9") && jar.printed() > printed
    });
    term.type_keys(b"QQ:q\ry\r\x04\x04");
    let _ = term.exit();
    assert!(
        spyc_runs(&jar),
        "the keys typed below the floor ended the session's spyc: {:?}",
        term.text()
    );
}

/// What `term` shows of what it was sent from `from` on.
fn screen_from(term: &Attached, from: usize, (rows, cols): (u16, u16)) -> String {
    let text = term.text();
    screen::shown(&text[from..], (rows.into(), cols.into()))
}

/// Whether `screen` has a whole frame of [`noting_tab`]'s: the top line, the
/// divider from side to side and what the tab's program printed below it.
fn laid_out(screen: &str) -> bool {
    let mut rows = screen.lines();
    rows.any(|row| row.contains(NAME))
        && rows.any(|row| row.contains("[1]") && row.ends_with('─'))
        && rows.any(|row| row.starts_with("ready"))
}

/// The last size a tab's program noted in `log`, as `stty` says it.
fn last_told(log: &Path) -> Option<(u16, u16)> {
    let told = std::fs::read_to_string(log).ok()?;
    let (rows, cols) = told.lines().last()?.split_once(' ')?;
    Some((rows.parse().ok()?, cols.parse().ok()?))
}

/// A tab whose program notes each size its terminal gets in the file given back.
fn noting_tab(dirs: &Dirs, term: &Attached) -> (EndTabJar, PathBuf) {
    let log = dirs.root.path().join("sizes");
    let program = test_programs::sh_c(&test_programs::notes_each_size_in(&log));
    let tab = tied::open_tab(dirs, term, &program);
    term.wait_for("the tab's program", "ready");
    (tab, log)
}

/// A terminal resized while attached shows what one that attaches at that size
/// does, and the tab's program is told the room it has there.
#[test]
fn a_window_resized_through_the_client_is_laid_out_as_one_of_that_size() {
    let dirs = Dirs::new();
    let jar = session(&dirs, NAME);
    let mut term = Attached::start(&dirs, &["attach", NAME]);
    term.wait_drawn(NAME);
    let (_tab, log) = noting_tab(&dirs, &term);
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    for size in [(44, 130), (20, 64), (30, 100)] {
        let from = term.text().len();
        let told_before = last_told(&log);
        term.resize(size.0, size.1);
        eventually("the tab's program to be told of the resize", || {
            last_told(&log).is_some_and(|told| Some(told) != told_before && told.1 <= size.1)
        });
        let told = last_told(&log).unwrap();
        // The program is told before spyc draws, and `^\` leaves at once.
        patience::until_seen(
            &format!("the window to show its whole layout at {size:?}"),
            Duration::from_millis(50),
            || laid_out(&screen_from(&term, from, size)),
            || screen_from(&term, from, size),
        );
        assert!(
            told.0 > 0 && told.0 < size.0 && told.1 + 2 >= size.1,
            "{told:?} in {size:?}"
        );
        term.type_keys(&[0x1c]);
        assert!(term.exit().success());
        // Its screen as spyc left it, before what the detach says.
        let sent = term.text()[from..].to_string();
        let resized = screen::shown(before(&sent, "\x1b[?1049l"), (size.0.into(), size.1.into()));

        term = Attached::start_sized(&dirs, spyc, &["attach", NAME], &[], KITTY, size);
        term.wait_drawn(NAME);
        patience::until_seen(
            &format!("{size:?} to be laid out as the window resized to it was"),
            Duration::from_millis(50),
            || screen_from(&term, 0, size) == resized,
            || {
                format!(
                    "resized:\n{resized}\nattached:\n{}",
                    screen_from(&term, 0, size)
                )
            },
        );
        assert_eq!(last_told(&log), Some(told), "told again at the attach");
    }
    assert!(spyc_runs(&jar));
}

/// A terminal that has no size yet: the session is drawn as in one of 24 by 80,
/// no tab's program hears of no room, and the terminal's size is taken once it
/// has one.
#[test]
fn a_session_attached_from_a_terminal_with_no_size_is_drawn_and_works() {
    let dirs = Dirs::new();
    let jar = session(&dirs, NAME);
    let first = Attached::start(&dirs, &["attach", NAME]);
    first.wait_drawn(NAME);
    let (_tab, log) = noting_tab(&dirs, &first);
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let mut term = first;
    for (none, taken) in [((0, 0), (24, 80)), ((0, 90), (24, 90)), ((33, 0), (33, 80))] {
        term.type_keys(&[0x1c]);
        assert!(term.exit().success());
        term = Attached::start_sized(&dirs, spyc, &["attach", NAME], &[], KITTY, none);
        term.wait_drawn(NAME);
        let heard = format!("{}x{}", taken.0, taken.1);
        assert_eq!(jar.described("size"), Some(heard), "{none:?}");
        // The window's title says the name before the first frame does.
        patience::until_seen(
            &format!("the session's name on the screen of {none:?}"),
            Duration::from_millis(50),
            || screen_from(&term, 0, taken).contains(NAME),
            || screen_from(&term, 0, taken),
        );
        eventually("the tab's program to be told its room", || {
            last_told(&log).is_some_and(|(_, cols)| cols + 2 >= taken.1 && cols <= taken.1)
        });
        let from = term.text().len();
        term.resize(30, 100);
        eventually("the size the terminal has now", || {
            jar.described("size").as_deref() == Some("30x100")
                && screen_from(&term, from, (30, 100)).contains(NAME)
        });
    }
    let told = std::fs::read_to_string(&log).unwrap();
    let no_room = |line: &str| line.split(' ').any(|side| side == "0");
    assert!(!told.lines().any(no_room), "{told}");
    term.type_keys(b"\x01k");
    term.quit_spyc();
}

/// #2638: the size of a terminal that attaches is told to a tab out of view
/// too. The pane is hidden, so no frame lays its tab out, and the window's
/// change comes while the input reader is parked, which hears none: only the
/// look at the size after the attach tells it.
#[test]
fn a_hidden_tab_is_told_the_size_of_the_terminal_that_attaches() {
    use typed_early::{PARKS, hold_the_reader, session_that_stops};
    let dirs = Dirs::new();
    for n in 10..34 {
        std::fs::write(dirs.project.join(format!("{n}-{}", "x".repeat(60))), "").unwrap();
    }
    let (jar, pause) = session_that_stops(&dirs);
    keep_token(&dirs, NAME);
    let mut first = Attached::start(&dirs, &["attach", NAME]);
    first.wait_drawn(NAME);
    let (_tab, log) = noting_tab(&dirs, &first);
    // F10, which hides the pane from the list and from the pane alike.
    first.type_keys(b"\x1b[21~");
    // The keys go in reads of their own: `^\` leaves only where it is alone.
    first.wait_for("the pane to be hidden", "pane hidden");
    first.type_keys(&[0x1c]);
    assert!(first.exit().success());
    let looks = hold_the_reader(&jar, &pause);
    own_jar::fifo(&pause, PARKS);
    let size = (44, 130);
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let mut second = Attached::start_sized(&dirs, spyc, &["attach", NAME], &[], KITTY, size);
    let parks = held_at(pause.join(PARKS));
    eventually("the jar to have the terminal's size", || {
        jar.described("size").as_deref() == Some("44x130")
    });
    drop(looks);
    drop(parks);
    patience::until_seen(
        "the hidden tab to be told the terminal's size",
        Duration::from_millis(50),
        || last_told(&log).is_some_and(|(_, cols)| (120..=130).contains(&cols)),
        || format!("it was last told {:?}", last_told(&log)),
    );
    second.quit_spyc();
}
