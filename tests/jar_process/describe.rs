//! What a jar says about itself (R31), and what saying it costs the jar.

use super::*;

/// Issue #1476: a jar a test is handed has bound its socket, so the test's
/// first `describe` reaches it. A `describe` tries to reach a jar for two
/// seconds, and a loaded machine can start one later than that: two tests
/// whose first word to their jar was a `describe` failed with its socket not
/// there yet. A jar spawned this instant hasn't bound one.
#[test]
#[ignore = "red until #1476 and fix/jar-test-bound-socket-1476"]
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
    let until = Instant::now() + WAIT;
    let mut answered = false;
    while !answered && Instant::now() < until {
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
