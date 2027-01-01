//! The order the user put their tabs in (#1679), kept as a session goes on: over
//! `^d` and `spyc attach`, `:upgrade`, and a quit and `spyc -r`.

use super::*;

const SIZE: (usize, usize) = (30, 100);

/// Its terminal's screen now.
fn screen_of(term: &Attached) -> String {
    screen::shown(&term.text(), SIZE)
}

fn wait_shown(term: &Attached, needle: &str) {
    patience::until_seen(
        "the screen",
        Duration::from_millis(50),
        || screen_of(term).contains(needle),
        || format!("no {needle:?} on\n{}", screen_of(term)),
    );
}

/// Wait for the divider to number the tabs `names` in that order.
fn wait_order(term: &Attached, names: [&str; 3]) {
    let labels = || -> Vec<String> {
        let screen = screen_of(term);
        let row = screen.lines().find(|line| line.contains("[1]"));
        let after = |n: usize| {
            let (_, rest) = row?.split_once(&format!("[{n}]"))?;
            let label = rest.split('─').next()?;
            let label = label.trim_matches(|c: char| !c.is_alphanumeric());
            Some(label.to_owned())
        };
        (1..).map_while(after).collect()
    };
    patience::until_seen(
        "the tabs in order",
        Duration::from_millis(50),
        || labels() == names,
        || format!("not {names:?} but {:?} on\n{}", labels(), screen_of(term)),
    );
}

#[test]
fn an_order_of_tabs_is_kept_over_a_detach_an_upgrade_and_a_quit() {
    let dirs = Dirs::new();
    let _sessions = EndSessions(&dirs);
    let built = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let bin = dirs.root.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let spyc = bin.join("spyc");
    fork_lock::copy_program(built, &spyc).unwrap();
    fork_lock::copy_program(built.with_file_name("spyc-jar"), bin.join("spyc-jar")).unwrap();
    let env: &[(&str, &Path)] = &[("SPYC_PANE_CMD", Path::new("cat"))];

    let mut plain = Attached::start_program(&dirs, &spyc, &[], env);
    plain.wait_drawn(&dirs.mark());
    for (i, name) in ["aa", "bb", "cc"].into_iter().enumerate() {
        plain.type_keys(b"\x01c");
        wait_shown(&plain, "pane command:");
        plain.type_keys(b"\r");
        wait_shown(&plain, &format!("[{}]", i + 1));
        plain.type_keys(b"\x01r");
        wait_shown(&plain, "tab name:");
        plain.type_keys(format!("\x7f\x7f\x7f{name}\r").as_bytes());
        wait_shown(&plain, &format!(" {name} "));
    }
    wait_order(&plain, ["aa", "bb", "cc"]);
    plain.type_keys(b"\x01k:tab-order 1\r");
    wait_order(&plain, ["cc", "aa", "bb"]);
    plain.type_keys(b"\x04\x04");
    assert!(plain.exit().success(), "{:?}", plain.text());

    let mut back = Attached::start_program(&dirs, &spyc, &["attach"], env);
    wait_order(&back, ["cc", "aa", "bb"]);
    let set_up = || back.text().matches(ALT_SCREEN).count();
    let before = set_up();
    fork_lock::copy_program(built, bin.join("new")).unwrap();
    std::fs::rename(bin.join("new"), &spyc).unwrap();
    back.type_keys(b":upgrade\r");
    eventually("the new spyc to set the terminal up", || set_up() > before);
    wait_order(&back, ["cc", "aa", "bb"]);
    back.type_keys(b":tab-order 2\r");
    wait_order(&back, ["aa", "cc", "bb"]);
    back.quit_spyc();

    let mut again = Attached::start_program(&dirs, &spyc, &["-r"], env);
    wait_shown(&again, "Enter restore");
    again.type_keys(b"\r");
    wait_order(&again, ["aa", "cc", "bb"]);
    // `cc` was in view, so it is the one that moves.
    again.type_keys(b":tab-order 3\r");
    wait_order(&again, ["aa", "bb", "cc"]);
    again.quit_spyc();
}
