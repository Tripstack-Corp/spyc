//! The mark an ended tab has on the divider of spyc's screen, for the
//! integration tests that say none has one.

/// The first divider that spyc drew in `text`, on a terminal of `size`, with
/// `mark` on a tab: each frame is looked at, so a mark that went again counts,
/// and what came of one that isn't whole yet.
pub fn ever_marked(text: &str, size: (usize, usize), mark: char) -> Option<String> {
    const DRAWN: &str = "\x1b[?2026l";
    let marked = format!("]{mark}");
    let frames = text.match_indices(DRAWN).map(|(at, _)| at);
    frames.chain([text.len()]).find_map(|at| {
        let screen = super::screen::shown(&text[..at], size);
        let divider = screen.lines().find(|row| row.contains("─[1]"))?;
        divider.contains(&marked).then(|| divider.to_string())
    })
}

/// A test looks as soon as the tabs are drawn, which can be before the frame
/// that marked one is whole.
#[test]
fn a_mark_in_a_frame_not_yet_whole_counts() {
    let first = "\x1b[?2026h\x1b[2;1H─[1]  cat\x1b[?2026l";
    let marked = format!("{first}\x1b[?2026h\x1b[2;5H?");
    assert_eq!(ever_marked(first, (3, 20), '?'), None);
    assert!(ever_marked(&marked, (3, 20), '?').is_some());
    let gone = format!("{marked}\x1b[?2026l\x1b[?2026h\x1b[2;5H \x1b[?2026l");
    assert!(ever_marked(&gone, (3, 20), '?').is_some());
}
