//! #2193: a session attached from inside one of its own tabs, past the check
//! `spyc attach` makes of its environment, as through `ssh localhost`. The
//! tab would draw the session, whose next frame would draw the tab, for ever.

use super::*;

/// A word of why its terminal was let go, as the tab shows it: spyc draws a
/// line's words apart.
const WHY: &str = "showed;";

/// The session lets that terminal go, and the tab says why. Attached again
/// from outside, the session shows the tab as any other.
#[test]
fn a_session_attached_from_its_own_tab_lets_that_terminal_go_and_says_why() {
    let dirs = Dirs::new();
    let jar = session(&dirs, NAME);
    let outside = Attached::start(&dirs, &["attach", NAME]);
    outside.wait_drawn(NAME);
    let over = dirs.root.path().join("over");
    // A login shell through ssh has neither variable; `--force` takes the
    // session over from the terminal outside.
    let nested = test_programs::sh_c(&format!(
        "env -u SPYC_PANE_ID -u SPYC_JAR_SOCKET {} attach --force {NAME}; echo > {}; exec cat",
        env!("CARGO_BIN_EXE_spyc"),
        over.display()
    ));
    outside.type_keys(b"\x01c");
    outside.wait_for("the new tab's prompt", "pane command:");
    // The prompt offers `claude`: rubbed out first.
    outside.type_keys(b"\x7f\x7f\x7f\x7f\x7f\x7f");
    outside.type_keys(format!("{nested}\r").as_bytes());
    eventually("the tab's own attach to end", || over.exists());
    assert_eq!(
        jar.described("owner_pid").as_deref(),
        Some(""),
        "a terminal is still attached"
    );
    let again = Attached::start(&dirs, &["attach", NAME]);
    again.wait_for("the tab saying why", WHY);
}
