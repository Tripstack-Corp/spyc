//! Input a jarred tab's program doesn't read (the 3.0 review, C4): past the
//! jar's inbox the jar refuses it, and spyc says so as a tab without a jar
//! says its full queue, "input was not sent", never dropping it unsaid.

use super::jar_start::{WAIT, built_jar, jar_app, land, short_dir, shows, tabs};
use std::time::{Duration, Instant};

/// A test's program is ended before the test is: a pane's jar outlives it.
const END: Duration = Duration::from_millis(500);

/// What a tab says of input it couldn't send, with a jar or without.
const NOT_SENT: &str = "input was not sent";

/// The jar's reason for refusing input (version 1's text).
const UNREAD: &str = "the program isn't reading its input";

/// C4: a program that never reads its input, sent more than the jar's inbox
/// holds a megabyte at a time (each write a full input queue refuses is made
/// again, as a user would): the jar refuses some, and the tab says so in a
/// full queue's words, with the jar's reason. The program holds its terminal
/// raw: a canonical one discards a line past its limit rather than fill, so
/// the jar's writes never wait and its inbox fills only as a race.
#[test]
fn input_a_jarred_program_never_reads_is_said_not_sent() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        assert!(app.open_pane_tab_in(
            "sh -c 'stty raw -echo; printf ready; exec tail -f /dev/null'",
            dir.path()
        ));
        land(&mut app);
        shows(&mut app, "ready");
        let chunk = vec![b'x'; 1 << 20];
        // Past the jar's 16 MiB inbox, with room.
        let most = 48;
        let mut sent = 0;
        let until = Instant::now() + WAIT * 3;
        let said = loop {
            if sent < most {
                match tabs(&mut app).active_mut().send_bytes(&chunk) {
                    Ok(()) => sent += 1,
                    Err(e) if format!("{e:#}").contains(NOT_SENT) => {}
                    Err(e) => panic!("the write failed otherwise: {e:#}"),
                }
            }
            app.drain_pane_output();
            if let Some(flash) = app.flash_text().filter(|t| t.contains(UNREAD)) {
                break flash.to_string();
            }
            assert!(
                Instant::now() < until,
                "{sent} MiB sent to a program that reads nothing, and the jar's refusal unsaid"
            );
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(said.contains(NOT_SENT), "{said}");
        tabs(&mut app).active_mut().shutdown_reporting(END, || {});
    });
}
