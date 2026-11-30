//! What a jar says about itself (R31), and what saying it costs the jar.

use super::*;

/// Review finding B8 (issue #1443): a `describe` does no file-system work
/// under the jar's lock, so a slow file system (a hung network home) can't
/// stop the jar serving its owner. A lookup's `describe` pauses as it is
/// about to ask the file system (`describe-reads`); the owner's ping is
/// answered meanwhile.
#[test]
#[ignore = "red until #1443 B8 (fix/jar-describe-unlocked-1443)"]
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
