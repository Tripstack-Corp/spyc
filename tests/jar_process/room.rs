//! A jar with no descriptor to spare.

use std::sync::mpsc;

use super::*;

/// What the test hears: a reader's connection's end, or the jar at its
/// descriptors' limit (its `accept-full` pause, which the test holds).
enum Heard {
    Connected(Result<Client, String>),
    Full,
}

/// Issue #1338: a connection the jar has no descriptor for waits its turn,
/// rather than be closed. A jar limited to 40 descriptors takes readers one
/// at a time until it is full; the one that finds it full is held while the
/// jar is paused there, then a reader goes, and the held one is welcomed.
/// macOS's `accept` at its limit closes the connection it would have taken,
/// so a jar that calls it then turns a token holder away with end-of-file.
#[test]
fn a_connection_the_jar_has_no_room_for_waits_its_turn() {
    let pause = Pause::prepared(&["accept-full"]);
    let jar = Jar::spawn(
        Some("ulimit -n 40".to_string()),
        &pause.env(),
        None,
        &[],
        &["/bin/cat"],
    );
    let (tx, rx) = mpsc::channel();
    {
        let tx = tx.clone();
        let at = pause.dir.path().join("accept-full.at");
        std::thread::spawn(move || {
            // Opened to read and write, as the jar opens it: never waits.
            let reached = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(at)
                .and_then(|mut f| f.read_exact(&mut [0u8; 1]));
            if reached.is_ok() {
                let _ = tx.send(Heard::Full);
            }
        });
    }
    let mut welcomed = Vec::new();
    loop {
        let (socket, tx) = (jar.socket.clone(), tx.clone());
        std::thread::spawn(move || {
            let got = Client::connect(&socket, Role::Reader, WAIT, TOKEN)
                .map(|(c, _)| c)
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(Heard::Connected(got));
        });
        match rx.recv_timeout(WAIT) {
            Ok(Heard::Connected(Ok(c))) => welcomed.push(c),
            Ok(Heard::Connected(Err(e))) => {
                panic!(
                    "a token holder was turned away after {}: {e}",
                    welcomed.len()
                );
            }
            Ok(Heard::Full) => break,
            Err(e) => panic!(
                "neither a welcome nor a full jar after {}: {e}",
                welcomed.len()
            ),
        }
    }
    std::fs::OpenOptions::new()
        .write(true)
        .open(pause.dir.path().join("accept-full.go"))
        .and_then(|mut go| go.write_all(b"!"))
        .expect("let the jar go");
    drop(welcomed.pop());
    match rx.recv_timeout(WAIT) {
        Ok(Heard::Connected(Ok(_))) => {}
        Ok(Heard::Connected(Err(e))) => {
            panic!("the token holder that found the jar full was turned away: {e}");
        }
        Ok(Heard::Full) => panic!("the held token holder was never welcomed"),
        Err(e) => panic!("the held token holder was never welcomed: {e}"),
    }
}
