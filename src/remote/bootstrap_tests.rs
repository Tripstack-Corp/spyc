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
        run_checked(
            &format!("{}/spyc-jar", wanted.entry),
            &wanted.jar_sha256,
            "probe",
        )
        .unwrap(),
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

/// A far variable holding a line break is named, never the far side's
/// answer; an answer naming another is odd.
#[test]
fn a_line_break_in_a_far_variable_is_named() {
    assert_eq!(
        line_break("newline=XDG_STATE_HOME\n").to_string(),
        "the far side's $XDG_STATE_HOME holds a line break, which spyc won't put in a command"
    );
    assert!(
        line_break("newline=PATH\n")
            .to_string()
            .contains("didn't ask"),
        "an answer spyc didn't ask for"
    );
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

/// A far jar is run from inside its directory, once the directory, the file
/// and its SHA-256 there have been checked, and never by its path (#2289).
#[test]
fn a_far_jar_runs_from_inside_its_checked_directory() {
    let wanted = wanted();
    let jar = format!("{}/spyc-jar", wanted.entry);
    let script = run_checked(&jar, &wanted.jar_sha256, "--wire 1").unwrap();
    let at = |what: &str| {
        script
            .find(what)
            .unwrap_or_else(|| panic!("{what} in {script}"))
    };
    let run = at("exec \"./spyc-jar\" --wire 1");
    assert!(at("cd \"$d\"") < at("fk \"./spyc-jar\""), "{script}");
    assert!(at("fk \"./spyc-jar\"") < run, "{script}");
    assert!(at(&wanted.jar_sha256) < run, "{script}");
    assert!(!script.contains(&format!("exec \"{jar}\"")), "{script}");
    let found = found_script(&wanted);
    assert!(
        found.contains("./spyc-jar build-info") && !found.contains("/spyc-jar\" build-info"),
        "{found}"
    );
    assert!(run_checked(&jar, "", "probe").is_err(), "no hash to check");
    assert!(run_checked("spyc-jar", &wanted.jar_sha256, "probe").is_err());
}

/// Of ASCII, only plain characters pass, which no shell reads: letters and
/// digits, and `/ . _ - + , : @ =`.
#[test]
fn a_far_path_holding_anything_but_plain_characters_is_refused() {
    assert_eq!(word("/home/me-2/a_b.c+d,e:f@g=h/3.0.0-ab"), Ok(()));
    for c in [
        '&', ';', '|', '<', '>', '(', ')', '*', '?', '[', ']', '{', '}', '#', '~', '%', '^', '\t',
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

/// A far path of non-ASCII letters passes: a far `HOME` of `/home/josé`,
/// or of a CJK name.
#[test]
fn a_far_path_of_non_ascii_letters_passes() {
    for path in [
        "/home/josé",
        "/home/josé/.local/state/spyc/jar-bin/3.0.0-0123456789ab",
        "/home/张伟",
        "/home/山田/.local/state/spyc",
        "/srv/한국어/日本語-é",
    ] {
        assert_eq!(word(path), Ok(()), "{path:?}");
    }
}

/// Every control character is refused, C0 and C1 alike (U+0085 and U+009B
/// among them), and named by its code point, so none reaches the terminal
/// raw.
#[test]
fn a_far_path_holding_a_control_character_is_refused_and_named_readably() {
    let controls: Vec<char> = (0u32..=0x1F)
        .chain([0x7F])
        .chain(0x80..=0x9F)
        .filter_map(char::from_u32)
        .collect();
    assert_eq!(controls.len(), 65, "premise: C0, DEL and C1");
    assert!(controls.contains(&'\u{85}') && controls.contains(&'\u{9b}'));
    for c in controls {
        assert!(c.is_control(), "premise: {c:?} is a control character");
        let path = format!("/home/a{c}b");
        let Err(failure) = word(&path) else {
            panic!("{path:?} passed");
        };
        let said = failure.to_string();
        assert!(!said.contains(c), "{c:?} raw in {said:?}");
        let named = format!("U+{:04X}", u32::from(c));
        assert!(said.contains(&named), "names {named}: {said:?}");
    }
}

/// The ASCII characters a shell reads that a far locale's double-byte
/// character (GBK, Big5, Shift-JIS) can end in stay refused, after a
/// non-ASCII letter as well as alone, and are named.
#[test]
fn the_shell_characters_a_double_byte_character_can_end_in_stay_refused() {
    for c in ['\\', '`', '|'] {
        for path in [format!("/home/a{c}b"), format!("/home/a{c}")] {
            let Err(failure) = word(&path) else {
                panic!("{path:?} passed");
            };
            assert!(
                failure.to_string().contains(&format!("{c:?}")),
                "names {c:?}: {failure}"
            );
        }
        let after = format!("/home/中{c}");
        assert!(word(&after).is_err(), "{after:?} passed");
    }
}

/// A U+FFFD, which stands in spyc's reading of the far side's answer for
/// bytes that weren't UTF-8, is refused: the path it stands for isn't one
/// spyc can name.
#[test]
fn a_far_path_that_wasnt_utf8_is_refused() {
    let path = String::from_utf8_lossy(b"/home/jos\xe9").into_owned();
    assert!(
        path.contains(char::REPLACEMENT_CHARACTER),
        "premise: {path:?}"
    );
    assert!(word(&path).is_err(), "{path:?} passed");
}
