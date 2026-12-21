//! What a jar says about itself (R31), and what saying it costs the jar.
//! These tests live here, not beside `crates/spyc-jar/tests/wire_v1.rs`:
//! the jar binary is built by spyc's package, so the `spyc-jar` crate's own
//! tests can't start one.

use super::*;

/// Issue #1476: a jar a test is handed has bound its socket, so the test's
/// first `describe` reaches it. A `describe` tries to reach a jar for two
/// seconds, and a loaded machine can start one later than that: two tests
/// whose first word to their jar was a `describe` failed with its socket not
/// there yet. A jar spawned this instant hasn't bound one.
#[test]
fn a_jar_handed_to_a_test_has_bound_its_socket() {
    let jar = Jar::start(&[], &["/bin/cat"]);
    assert!(
        jar.socket.exists(),
        "the test was handed its jar before the jar bound its socket"
    );
    spyc_jar::client::describe(&jar.socket).expect("the first describe reaches the jar");
}

/// Review finding B8 (issue #1443): a `describe` does no file-system work
/// under the jar's lock, so a slow file system (a hung network home) can't
/// stop the jar serving its owner. A lookup's `describe` pauses as it is
/// about to ask the file system (`describe-reads`); the owner's ping is
/// answered meanwhile.
#[test]
fn a_describe_waiting_on_the_file_system_holds_up_nobody() {
    let pause = Pause::new(&["describe-reads"]);
    let mut jar = Jar::start_env(&pause.env(), &[], &["/bin/cat"]);
    let mut owner = jar.connect(Role::Owner);
    let socket = jar.socket.clone();
    let asking = std::thread::spawn(move || spyc_jar::client::describe(&socket).map(|_| ()));
    let at = pause.reached("describe-reads");
    owner.send(&Msg::Ping { n: 1443 }).expect("ping");
    let mut patience = Patience::new("the owner's pong while a describe waits");
    let mut answered = false;
    while !answered && !patience.over() {
        answered = matches!(
            owner.recv(Duration::from_millis(200)),
            Ok(Some(Msg::Pong { n: 1443 }))
        );
    }
    drop(at);
    let _ = asking.join();
    assert!(
        answered,
        "the owner's ping went unanswered while a describe waited on the file system"
    );
}

/// The number printed after `tag`, once the line it is on has ended.
fn number_after(text: &[u8], tag: &str) -> Option<u32> {
    let text = String::from_utf8_lossy(text);
    let rest = &text[text.find(tag)? + tag.len()..];
    let end = rest.find(['\r', '\n'])?;
    rest[..end].trim().parse().ok()
}

/// G8h (issue #1448): a spyc that takes a pane back from its jar (a
/// restore, `:upgrade`, `:attach`) can't tell which process group turned
/// the kitty keyboard flags in force on, and takes the group in front for
/// it: a shell in front of a stopped program that left its flags on is then
/// sent kitty-encoded keys it can't read; so is one in front of a program
/// that ended without turning them off. The jar, which reads every byte the
/// program prints, says which group it was (`kitty_owner` in its
/// description). A job pushes the flags, waits until the test has seen it
/// print (so the jar read the push while that job was in front), then ends
/// without popping them, and its shell takes the terminal back. (A shell
/// that isn't interactive doesn't go on past a job that stops.)
#[test]
fn a_jar_names_the_group_that_turned_on_the_kitty_keyboard_flags() {
    let script = r#"set -m
sh -c 'printf "\033[>1u"; echo "PUSHED $$"; read line; exit 0'
echo "BACK $$"
exec sleep 1000"#;
    let mut jar = Jar::start(&[], &sh(script));
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let seen = read_until(&mut owner, true, |s| {
        number_after(&s.text, "PUSHED ").is_some()
    });
    let job = number_after(&seen.text, "PUSHED ").expect("the job's pid");
    owner
        .send(&Msg::Input {
            bytes: b"\n".to_vec(),
        })
        .expect("let the job end");
    let in_front = |s: &Seen| {
        s.frames.iter().rev().find_map(|f| match f {
            Msg::Foreground { pgid } => Some(*pgid),
            _ => None,
        })
    };
    let seen = read_until(&mut owner, true, |s| {
        number_after(&s.text, "BACK ").is_some_and(|shell| in_front(s) == Some(shell))
    });
    let shell = number_after(&seen.text, "BACK ").expect("the shell's pid");
    let fields = spyc_jar::client::describe(&jar.socket).expect("describe");
    let named = fields
        .iter()
        .find(|(k, _)| k == "kitty_owner")
        .map(|(_, v)| v.clone());
    assert_eq!(
        named,
        Some(job.to_string()),
        "the job {job} turned the kitty flags on, and its shell {shell} is in front: {fields:?}"
    );
}

/// The pairs spyc tells a tab's jar (`app/jar_info.rs`) and reads back
/// from it once the spyc that told them has gone (`pane/jar/orphans.rs`),
/// with the values told here.
const TOLD: &[(&str, &str)] = &[
    ("is", "pane"),
    ("label", "claude"),
    ("command", "claude --resume"),
    ("agent", "claude"),
    ("project", "spyc"),
    ("project_home", "/home/someone/spyc"),
    ("pane_id", "0193a4b2-7c1d-7e8f-9a0b-1c2d3e4f5a6b"),
];

/// The value of `key` in `fields`, or none where the jar gives none.
fn pair<'a>(fields: &'a [(String, String)], key: &str) -> Option<&'a str> {
    fields
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

/// Whether `value` is a whole number in decimal, as spyc parses a pid.
fn is_count(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit())
}

/// Whether `value` is how a jar with no owner says so, `none` or `none for
/// N s`, whose `none` spyc reads.
fn says_no_owner(value: &str) -> bool {
    value == "none"
        || value
            .strip_prefix("none for ")
            .and_then(|rest| rest.strip_suffix(" s"))
            .is_some_and(is_count)
}

/// Send `msg`, then a ping, and wait for its pong: the jar reads an owner's
/// frames in order, so what came before the ping has been taken in. What
/// the owner is sent meanwhile goes into `seen`.
fn taken_in(owner: &mut Client, seen: &mut Seen, msg: &Msg, n: u64) {
    owner.send(msg).expect("send to the jar");
    owner.send(&Msg::Ping { n }).expect("ping the jar");
    loop {
        match next_msg(owner) {
            Ok(Some(Msg::Pong { n: got })) if got == n => return,
            Ok(Some(m)) => seen.take(m),
            other => panic!("the owner's connection ended: {other:?}"),
        }
    }
}

/// Read what the owner is sent into `seen` until `done` holds.
fn read_on(owner: &mut Client, seen: &mut Seen, done: impl Fn(&Seen) -> bool) {
    while !done(seen) {
        match next_msg(owner) {
            Ok(Some(m)) => seen.take(m),
            other => panic!("the owner's connection ended: {other:?}"),
        }
    }
}

/// #1449 H9: each `describe` key spyc reads from a jar is there, in the
/// grammar spyc reads it in, from a jar of this build: while an owner is
/// attached, once its program has exited, and once that owner has gone. A
/// later spyc reads these from a version-1 jar for as long as it runs, so a
/// key renamed, or a value spelled another way, is a new version.
///
/// Issue #2352: the program's start is slow, so the jar writes its start
/// notice into the terminal before the program prints a byte. The jar's
/// start is held (`program-start`) past the notice's bound, here 200 ms (a
/// debug build's `SPYC_JAR_START_NOTICE_MS`), until the owner has the
/// notice.
#[test]
fn every_describe_key_spyc_reads_keeps_its_grammar() {
    // The program pushes kitty keyboard flags, so the jar names their owner.
    let argv = ["/bin/sh", "-c", "printf '\\033[>1u'; read line; exit 3"];
    let pause = Pause::new(&["program-start"]);
    let mut env = pause.env().to_vec();
    env.push(("SPYC_JAR_START_NOTICE_MS", std::path::Path::new("200")));
    let since_epoch = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("after the epoch")
            .as_secs()
    };
    let before = since_epoch();
    let mut jar = Jar::spawn_placed(
        Placed {
            socket: None,
            cwd: Some("prog".into()),
        },
        (None, &env),
        None,
        &[],
        &argv,
        Some(spyc_jar::cli::UNTIL_READ),
    );
    let mut owner = jar.connect(Role::Owner);
    let held = pause.reached("program-start");
    let mut seen = Seen::default();
    taken_in(&mut owner, &mut seen, &Msg::Replay { from: 0 }, 0);
    for (n, (key, value)) in (1..).zip(TOLD) {
        let told = Msg::SetInfo {
            key: (*key).to_string(),
            value: (*value).to_string(),
        };
        taken_in(&mut owner, &mut seen, &told, n);
    }
    // spyc's own socket, which the pane's hooks follow (R30a), and what kind
    // of terminal an attached client is (R18).
    let kinds = [
        ("owner_mcp", "/tmp/spyc/mcp-4242.sock"),
        ("terminal", "ssh"),
        // Which spyc owns the jar, in its own word (#2182).
        ("owner_spyc", "4242@host-a"),
    ];
    for (n, (key, value)) in (100..).zip(kinds) {
        let told = Msg::SetInfo {
            key: key.to_string(),
            value: value.to_string(),
        };
        taken_in(&mut owner, &mut seen, &told, n);
    }
    read_on(&mut owner, &mut seen, |s| s.contains("hasn't started"));
    drop(held);

    // Until the jar has read the program's push, its first 5 bytes, which the
    // jar notes before it logs them. The wait doesn't name `kitty_owner`, so
    // a rename of the key fails below, naming it.
    eventually("the jar to read the program's push", || {
        spyc_jar::client::describe(&jar.socket).is_ok_and(|f| {
            pair(&f, "log")
                .and_then(|log| log.split(", ").nth(1))
                .and_then(|n| n.strip_suffix(" printed"))
                .and_then(|n| n.parse::<u64>().ok())
                .is_some_and(|n| n >= 5)
        })
    });
    let fields = spyc_jar::client::describe(&jar.socket).expect("describe");
    let program = jar.program.expect("the welcome names the program");
    assert_eq!(pair(&fields, "owner"), Some("connected"), "{fields:?}");
    assert_eq!(
        pair(&fields, "owner_pid"),
        Some(std::process::id().to_string().as_str()),
        "the owner's pid, in decimal: {fields:?}"
    );
    assert_eq!(
        pair(&fields, "program"),
        Some(argv.join(" ").as_str()),
        "the program's arguments, joined by single spaces: {fields:?}"
    );
    assert_eq!(
        pair(&fields, "program_pid"),
        Some(program.to_string().as_str()),
        "the program's pid, in decimal: {fields:?}"
    );
    let cwd = jar.dir.path().join("prog");
    assert_eq!(
        pair(&fields, "cwd"),
        Some(cwd.display().to_string().as_str()),
        "the program's directory, as started: {fields:?}"
    );
    let build = pair(&fields, "build").expect("a build, empty outside a store");
    assert!(
        !build.contains('/') && !build.contains(char::is_whitespace),
        "a build is one store entry's name, or empty: {build:?}"
    );
    for (key, value) in TOLD.iter().copied().chain(kinds) {
        assert_eq!(pair(&fields, key), Some(value), "{key} as told: {fields:?}");
    }
    // What `spyc jars` (`pane/jar/listing.rs`) reads: when the jar started,
    // which it parses, the jar's own pid, and the linger, log and record it
    // shows as they are.
    let created = pair(&fields, "created")
        .and_then(|at| at.parse::<u64>().ok())
        .expect("when the jar started, in seconds since the epoch, in decimal");
    assert!(
        (before.saturating_sub(5)..=since_epoch() + 5).contains(&created),
        "the jar started at {created} s, between {before} s and now: {fields:?}"
    );
    let jar_pid = pair(&fields, "pid").expect("the jar's own pid");
    assert!(
        is_count(jar_pid) && Some(jar_pid) != pair(&fields, "program_pid"),
        "the jar's own pid, in decimal: {fields:?}"
    );
    let linger = pair(&fields, "linger").expect("how long the program runs on with no owner");
    assert!(
        linger == "until an owner returns" || linger.strip_suffix(" ms").is_some_and(is_count),
        "a linger is `until an owner returns` or `N ms`: {linger:?}"
    );
    assert!(
        pair(&fields, "log").is_some_and(|log| !log.is_empty()),
        "what the jar's log holds: {fields:?}"
    );
    assert_eq!(
        pair(&fields, "record"),
        Some(
            spyc_jar::record::path(&jar.socket)
                .display()
                .to_string()
                .as_str()
        ),
        "the record a failed jar leaves beside its socket: {fields:?}"
    );
    for key in ["exit", "owner_left"] {
        assert_eq!(
            pair(&fields, key),
            None,
            "{key} before it happened: {fields:?}"
        );
    }
    let spyc = pair(&fields, "owner_spyc").expect("the owner's own word");
    assert!(
        spyc.split_once('@')
            .is_some_and(|(pid, host)| is_count(pid) && !host.is_empty()),
        "`owner_spyc` is `PID@HOST`: {spyc:?}"
    );
    // A jar that gives all four forgets `owner_spyc` with its owner, so spyc
    // takes it at its word (`pane/jar/take.rs`).
    for key in [
        "program_cwd",
        "foreground_pid",
        "foreground_command",
        "foreground_cwd",
    ] {
        assert!(pair(&fields, key).is_some(), "{key} is there: {fields:?}");
    }
    let kitty = pair(&fields, "kitty_owner").expect("`kitty_owner`, the kitty flags' owner");
    assert!(
        is_count(kitty),
        "`kitty_owner` is a process group in decimal: {kitty:?}"
    );

    owner
        .send(&Msg::Input {
            bytes: b"\n".to_vec(),
        })
        .expect("let the program end");
    loop {
        match next_msg(&mut owner) {
            Ok(Some(Msg::Exited { .. })) => break,
            Ok(Some(_)) => {}
            other => panic!("the owner's connection ended: {other:?}"),
        }
    }
    let fields = spyc_jar::client::describe(&jar.socket).expect("describe");
    assert_eq!(
        pair(&fields, "exit"),
        Some("3"),
        "an exit is its code in decimal, or `signal N`: {fields:?}"
    );

    drop(owner);
    eventually("the jar to say why its owner left", || {
        let fields = spyc_jar::client::describe(&jar.socket).expect("describe");
        pair(&fields, "owner_left").is_some()
    });
    let fields = spyc_jar::client::describe(&jar.socket).expect("describe");
    assert_eq!(
        pair(&fields, "owner_left"),
        Some("closed"),
        "why the owner left: `closed`, `detached` or `silent`: {fields:?}"
    );
    let no_owner = pair(&fields, "owner").expect("an owner field");
    assert!(says_no_owner(no_owner), "with no owner: {no_owner:?}");
    assert_eq!(
        pair(&fields, "owner_pid"),
        Some(""),
        "no owner's pid: {fields:?}"
    );
    assert_eq!(
        pair(&fields, "owner_mcp"),
        None,
        "the socket of an owner that has gone: {fields:?}"
    );
    assert_eq!(
        pair(&fields, "owner_spyc"),
        None,
        "the word of an owner that has gone: {fields:?}"
    );
    for (key, value) in TOLD {
        assert_eq!(
            pair(&fields, key),
            Some(*value),
            "{key}, kept once its owner went: {fields:?}"
        );
    }
    assert_eq!(pair(&fields, "exit"), Some("3"), "{fields:?}");

    // A program a signal ended: `signal N`, the signal's number, which is 9
    // for `SIGKILL` on every host a jar runs on.
    let killed = Jar::start(&[], &["/bin/sh", "-c", "kill -KILL $$"]);
    eventually("the jar to say its program ended", || {
        spyc_jar::client::describe(&killed.socket).is_ok_and(|f| pair(&f, "exit").is_some())
    });
    let fields = spyc_jar::client::describe(&killed.socket).expect("describe");
    assert_eq!(
        pair(&fields, "exit"),
        Some("signal 9"),
        "an exit by a signal is `signal N`: {fields:?}"
    );
}
