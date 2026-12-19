//! Unit tests of the bootstrap's pure half: its scripts' shape, and its
//! reading of what the far side says.

use super::*;

const LINUX: &str =
    "uname=Linux x86_64\nuid=1000\nruntime=/run/user/1000\ntmpdir=\nstate=\nhome=/home/me\n";

/// Every script goes to the far side's login shell inside single quotes, so
/// none holds a quote, a backslash, a `!` or a line's end.
#[test]
fn scripts_hold_nothing_a_login_shell_would_read() {
    let entry = "/home/me/.local/state/spyc/jar-bin/3.0.0-0123456789ab";
    for script in [
        PROBE.to_string(),
        found_script(entry),
        push_script("/home/me/.local/state/spyc/jar-bin", entry, "spyc-jar", 42),
    ] {
        for c in ['\'', '\\', '!', '\n'] {
            assert!(!script.contains(c), "{c:?} in {script}");
        }
    }
}

/// A Linux far side: its runtime directory, its state under `$HOME`.
#[test]
fn a_far_side_says_its_target_and_directories() {
    assert_eq!(
        Far::parse(LINUX),
        Ok(Far {
            uname: "Linux x86_64".into(),
            runtime: "/run/user/1000/spyc".into(),
            sockets: "/run/user/1000/spyc/jars".into(),
            state: "/home/me/.local/state/spyc".into(),
        })
    );
}

/// `$XDG_STATE_HOME` wins over `$HOME`; with no runtime directory and no
/// `$TMPDIR`, the runtime directory is `/tmp/spyc-<uid>`, as locally.
#[test]
fn the_far_directories_follow_the_local_rules() {
    let said = "uname=Darwin arm64\nuid=501\nruntime=\ntmpdir=\nstate=/s\nhome=/Users/me\n";
    let far = Far::parse(said).expect("read");
    assert_eq!(far.state, "/s/spyc");
    assert_eq!(far.runtime, "/tmp/spyc-501");
    let said = "uname=Darwin arm64\nuid=501\nruntime=\ntmpdir=/var/t\nstate=\nhome=/Users/me\n";
    assert_eq!(Far::parse(said).expect("read").runtime, "/var/t/spyc");
}

/// An answer missing a line, holding one twice or one spyc didn't ask for,
/// or with no home, is refused.
#[test]
fn an_odd_answer_is_refused() {
    let missing = LINUX.replace("uid=1000\n", "");
    let twice = format!("{LINUX}home=/x\n");
    let extra = format!("{LINUX}what=1\n");
    let homeless = LINUX.replace("home=/home/me", "home=");
    let relative = LINUX.replace("home=/home/me", "home=me");
    for said in [missing, twice, extra, homeless, relative, String::new()] {
        assert!(Far::parse(&said).is_err(), "{said:?}");
    }
}

/// A far path with a character a shell reads, or white space, is refused;
/// an ordinary one isn't.
#[test]
fn a_far_path_a_shell_would_read_is_refused() {
    assert_eq!(word("/home/me/.local/state/spyc/jar-bin/3.0.0-ab"), Ok(()));
    for path in [
        "/home/a b",
        "/home/a'b",
        "/home/$x",
        "/home/a\"b",
        "/home/a\\b",
        "/h/`x`",
        "/h/a!",
    ] {
        assert!(word(path).is_err(), "{path:?}");
    }
}

/// An entry's answer: absent, a build, or a `spyc-jar` that couldn't run.
#[test]
fn an_entrys_answer_is_read() {
    assert_eq!(parse_found("absent\n"), Found::Absent);
    assert_eq!(
        parse_found("abc123\n2026-12-19T00:00:00Z\nrc=0\n"),
        Found::Build(("abc123".into(), "2026-12-19T00:00:00Z".into()))
    );
    assert_eq!(
        parse_found("sh: 1: /e/spyc-jar: Permission denied\nrc=126\n"),
        Found::CantRun("sh: 1: /e/spyc-jar: Permission denied, exit 126".into())
    );
    assert_eq!(parse_found("rc=1\n"), Found::CantRun("exit 1".into()));
}
