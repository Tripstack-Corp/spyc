//! #1439: `:upgrade` with an older spyc installed over the one that runs.

use super::*;
use crate::fork_lock::{copy_program, write_program};

/// The owner's ruling: an older install is called older and asked about, and
/// the default answer is no. The session stays on its spyc after an Enter, and
/// goes to the installed one after a `y`, its tab's program running on.
#[test]
fn an_older_install_is_called_older_and_asked() {
    let dirs = dirs();
    let bin = dirs.root.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let built = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let spyc = bin.join("spyc");
    copy_program(built, &spyc).unwrap();
    copy_program(built.with_file_name("spyc-jar"), bin.join("spyc-jar")).unwrap();
    let mut left = Leftovers(Vec::new());
    let mut first = Spyc::start_from(&spyc, &dirs, &[]);
    left.0.push(first.pid());
    first.eventually("the tab's program starts", || {
        !noted(&dirs.pidfile).is_empty()
    });
    let agent = noted(&dirs.pidfile)[0];
    left.0.push(agent);
    first.eventually("the tab's output shows", || first.shows("ready-mark"));
    let (name, socket, jar_spyc) = detach_plain(&mut first, &dirs, &mut left);
    let first = Spyc::start_from(&spyc, &dirs, &["attach", &name]);
    left.0.push(first.pid());
    first.eventually("the session drawn", || {
        first.since_last_screen().contains(&name)
            && first.since_last_screen().contains("ready-mark")
    });

    // An older release put back: it says so, and runs as this build does.
    let next = bin.join("spyc.new");
    write_program(
        &next,
        format!(
            "#!/bin/sh\n[ \"$1\" = --version ] && {{ echo 'spyc 0.1.0 (0ld)'; exit 0; }}\nexec '{}' \"$@\"\n",
            built.display()
        ),
    )
    .unwrap();
    std::fs::rename(&next, &spyc).unwrap();

    let screens = first.screens();
    let since = |from: usize| {
        squeezed(&String::from_utf8_lossy(
            &first.seen.lock().unwrap()[from..],
        ))
    };
    let ask = || {
        let from = first.printed();
        first.type_keys(b":upgrade\r");
        first.eventually("the installed spyc called older", || {
            since(from).contains("anolderspycisinstalled")
        });
    };
    ask();
    let from = first.printed();
    first.type_keys(b"\r");
    first.eventually("told the session stays", || {
        since(from).contains("spycstays")
    });
    assert_eq!(first.screens(), screens, "an Enter moved the session");

    ask();
    first.type_keys(b"y");
    first.eventually("the installed spyc draws the session", || {
        first.screens() > screens && first.since_last_screen().contains(&name)
    });
    assert_eq!(
        described(&socket, "program_pid").as_deref(),
        Some(jar_spyc.as_str()),
        "moved in place: the same pid"
    );
    first.eventually("the tab taken back", || {
        first.since_last_screen().contains("ready-mark")
    });
    assert_eq!(noted(&dirs.pidfile), [agent], "the program ran on");

    first.type_keys(b":q\r");
    first.eventually("spyc asks whether to quit", || {
        squeezed(&first.since_last_screen()).contains("quitanyway?[y/N]")
    });
    first.type_keys(b"y");
    eventually("quitting ends the tab's program", || !alive(agent));
}
