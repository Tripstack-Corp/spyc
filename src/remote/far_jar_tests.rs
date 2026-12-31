//! Unit tests of a far jar's scripts' shape, and of the reading of their
//! answers. `tests/remote_host/far_jar.rs` runs them through real OpenSSH.

use super::*;
use crate::remote::Target;

fn at() -> Ready {
    Ready {
        target: Target::LinuxX86_64,
        runtime: "/run/user/1000/spyc".into(),
        state: "/home/me/.local/state/spyc".into(),
        entry: "/home/me/.local/state/spyc/jar-bin/3.0.0-0123456789ab".into(),
        jar: "/home/me/.local/state/spyc/jar-bin/3.0.0-0123456789ab/spyc-jar".into(),
        jar_sha256: "0123456789ab".repeat(5) + "0123",
        spyc_sha256: "0123456789ab".repeat(5) + "0123",
        sockets: "/run/user/1000/spyc/jars".into(),
        home: "/home/me".into(),
        here: "9e107d".into(),
        pushed: false,
    }
}

/// Both scripts go to the far side's login shell inside single quotes, so
/// neither holds a quote, a backslash, a `!` or a line's end.
#[test]
fn scripts_hold_nothing_a_login_shell_would_read() {
    for script in [
        start_script(&at(), "0123").expect("a start"),
        ask_script(&at(), "0123", "/run/user/1000/spyc/jars/0123.sock").expect("a question"),
    ] {
        for c in ['\'', '\\', '!', '\n'] {
            assert!(!script.contains(c), "{c:?} in {script}");
        }
    }
}

/// A tab's line of one program is that program, under the pid that is noted
/// and signalled: dash, the `/bin/sh` of Debian and Ubuntu, would stay as its
/// parent. A line only a shell can run keeps its shell, which outlives the
/// `SIGTERM` that asks what it runs to end.
#[test]
fn one_program_takes_the_place_of_the_shell_that_starts_it() {
    let runs = |command| noting_itself(&at(), "0123", command, None).pop();
    for (typed, run) in [
        ("claude --resume x", "exec claude --resume x"),
        ("FOO=1 bash", "FOO=1 exec bash"),
    ] {
        assert_eq!(runs(typed).as_deref(), Some(run), "{typed}");
    }
    for typed in ["cd api && claude", "make; claude", "exec > log; make"] {
        let run = runs(typed).expect("a line");
        assert!(
            run.starts_with("trap ") && run.ends_with(&format!("; {typed}")),
            "{run}"
        );
    }
}

/// What a far jar is started with, its flags in version 1's words (#2834).
fn flags() -> Vec<String> {
    let script = start_script(&at(), "0123").expect("a start");
    let line = script.split("--wire 1 ").nth(1).expect("the jar's flags");
    let flags = line.split(')').next().expect("their end");
    flags.split(' ').map(str::to_string).collect()
}

/// A far jar keeps 2 MiB more than another: its snapshot may be that much
/// older, and with no spyc there as much more can still be printed after it.
#[test]
fn a_far_jar_keeps_six_mebibytes() {
    let flags = flags();
    assert!(
        flags.windows(2).any(|f| f == ["--ring", "6291456"]),
        "{flags:?}"
    );
}

/// What a far jar sends ahead of its owner's answers is what `^c` waits
/// behind on a slow link.
#[test]
fn a_far_jar_sends_a_quarter_of_a_mebibyte_ahead() {
    let flags = flags();
    assert!(
        flags.windows(2).any(|f| f == ["--window", "262144"]),
        "{flags:?}"
    );
}

/// A path a shell would read is put in neither script.
#[test]
fn a_path_a_shell_would_read_is_refused() {
    assert!(ask_script(&at(), "0123", "/run/$(x).sock").is_err());
    assert!(start_script(&at(), "a b").is_err());
    let odd = Ready {
        jar_sha256: String::new(),
        ..at()
    };
    assert!(
        start_script(&odd, "0123").is_err(),
        "nothing to check it by"
    );
}

/// Only a `ready` line with a pid and an instance is a start, only `failed`
/// says that none was made, and anything else may have been one.
#[test]
fn only_the_far_sides_word_says_a_start_made_nothing() {
    assert_eq!(read_start("ready 42 abc\n"), Began::Ready("abc".into()));
    assert_eq!(
        read_start("failed no room\n"),
        Began::Refused("no room".into())
    );
    for said in [
        "",
        "ready",
        "ready 42",
        "ready x abc",
        "ready 42 abc more",
        "hi",
    ] {
        assert!(
            matches!(read_start(said), Began::Unheard(_)),
            "{said:?} says nothing of the start"
        );
    }
}

/// An answer spyc doesn't know tells nothing: only `gone` is a jar gone, and
/// only `never` a start that never was.
#[test]
fn an_unknown_answer_tells_nothing() {
    assert_eq!(read_ask("runs abc\n"), Word::Runs(Some("abc".into())));
    assert_eq!(read_ask("runs \n"), Word::Runs(None));
    assert_eq!(read_ask("gone\n"), Word::Gone);
    assert_eq!(read_ask("never\n"), Word::Never);
    assert_eq!(read_ask("left 42\n"), Word::Left(42));
    assert_eq!(read_ask("elsewhere\n"), Word::Elsewhere);
    for said in [
        "",
        "failed no room",
        "unknown busy",
        "nohash",
        "held",
        "left",
        "left x",
    ] {
        assert!(matches!(read_ask(said), Word::Unknown(_)), "{said:?}");
    }
}
