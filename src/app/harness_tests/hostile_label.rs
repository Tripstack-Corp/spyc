//! #1868: a tab's label a program supplied, hostile here: escapes, format
//! characters and hundreds of columns. It is kept as given, and each place
//! that shows it shows it escaped and cut.

use super::jar_start::{built_jar, end, jar_app, land, short_dir, tabs};
use super::*;

/// Escapes, a C1 CSI, a bidi override, a zero-width space, an isolate,
/// combining marks and wide characters.
const HOSTILE: &str = "\u{1b}]0;pwn\u{7}\u{1b}[2J\u{9b}31m\u{202e}\u{200b}\u{2066}evil e\u{301}\u{301} \u{6f22}\u{5b57}\u{6f22}\u{5b57}";

/// [`HOSTILE`] and 220 more columns.
fn hostile() -> String {
    format!("{HOSTILE}{}", "x".repeat(220))
}

/// A character shown text never holds as itself.
fn raw(c: char) -> bool {
    c.is_control() || spyc_jar::clean::unseen(c)
}

/// `text` shows [`hostile`] escaped, never as itself, and cut.
fn shown_cleaned(text: &str) {
    assert!(!text.chars().any(raw), "the label shows raw: {text:?}");
    assert!(
        text.contains(r"\u{1b}]0;pwn"),
        "the label shows escaped: {text:?}"
    );
    assert!(
        !text.contains(&"x".repeat(80)),
        "the label shows uncut: {text:?}"
    );
}

/// `:detach tab` refused for want of a save names the tab cleaned.
#[test]
fn detach_tab_names_the_tab_cleaned() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        assert!(app.open_pane_tab_in("cat", dir.path()));
        land(&mut app);
        tabs(&mut app).active_info_mut().relabel(&hostile());
        // A file where the sessions directory goes, so the save fails.
        std::fs::write(dir.path().join("sessions"), "in the way").unwrap();
        app.detach_tab("");
        let flash = app.flash_text().unwrap_or_default().to_string();
        end(&mut app);
        shown_cleaned(&flash);
    });
}
