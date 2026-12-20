//! Unit tests of the bootstrap's pure half: its scripts' shape, and its
//! reading of what the far side says.

use super::*;

const LINUX: &str =
    "uname=Linux x86_64\nuid=1000\nruntime=/run/user/1000\ntmpdir=\nstate=\nhome=/home/me\n";

/// Every script goes to the far side's login shell inside single quotes, so
/// none holds a quote, a backslash, a `!` or a line's end.
#[test]
fn scripts_hold_nothing_a_login_shell_would_read() {
    let wanted = wanted();
    for script in [
        PROBE.to_string(),
        found_script(&wanted),
        push_script(&wanted, "spyc-jar", 42),
    ] {
        for c in ['\'', '\\', '!', '\n'] {
            assert!(!script.contains(c), "{c:?} in {script}");
        }
    }
}

/// The entry a Linux far side's store would hold.
fn wanted() -> Wanted {
    Wanted {
        state: "/home/me/.local/state/spyc".into(),
        store: "/home/me/.local/state/spyc/jar-bin".into(),
        entry: "/home/me/.local/state/spyc/jar-bin/3.0.0-0123456789ab".into(),
        jar_sha256: "0123456789ab".repeat(5) + "0123",
        spyc_sha256: "ba9876543210".repeat(5) + "ba98",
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

/// An entry that isn't this build's, or that the local store's rules don't
/// trust, is read as one to replace; a directory spyc won't use, as refused
/// with why; a far side with no SHA-256 program, as one.
#[test]
fn an_untrusted_or_refused_entry_is_read() {
    assert_eq!(parse_found("untrusted\n"), Found::Untrusted);
    assert_eq!(parse_found("nohash\n"), Found::NoHash);
    assert_eq!(
        parse_found("refuse /h/.local/state/spyc/jar-bin is a link\n"),
        Found::Refused("/h/.local/state/spyc/jar-bin is a link".into())
    );
}

/// The entry's files are hashed against this build's before anything in
/// the entry runs.
#[test]
fn nothing_in_an_entry_runs_before_its_hashes_match() {
    let wanted = wanted();
    let script = found_script(&wanted);
    let run = script
        .find("build-info")
        .expect("the script runs build-info");
    for sha256 in [&wanted.jar_sha256, &wanted.spyc_sha256] {
        let at = script
            .find(sha256.as_str())
            .expect("the script checks each hash");
        assert!(at < run, "{sha256} checked before the run: {script}");
    }
}

/// Only plain characters pass, which no shell reads: ASCII letters and
/// digits, and `/ . _ - + , : @ =`.
#[test]
fn a_far_path_holding_anything_but_plain_characters_is_refused() {
    assert_eq!(word("/home/me-2/a_b.c+d,e:f@g=h/3.0.0-ab"), Ok(()));
    for c in [
        '&', ';', '|', '<', '>', '(', ')', '*', '?', '[', ']', '{', '}', '#', '~', '%', '^', 'é',
        '\t',
    ] {
        let path = format!("/home/a{c}b");
        assert!(word(&path).is_err(), "{path:?}");
    }
}

/// Every path a script names is quoted wherever the script reads it, the
/// push's clean-up included.
#[test]
fn scripts_quote_every_path_they_read() {
    let wanted = wanted();
    for script in [found_script(&wanted), push_script(&wanted, "spyc-jar", 42)] {
        for var in ["$s", "$r", "$e", "$t"] {
            for (at, _) in script.match_indices(var) {
                assert!(
                    script[..at].ends_with('"'),
                    "{var} unquoted at {at}: {script}"
                );
            }
        }
    }
}
