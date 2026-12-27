//! What a search holds: a file can have millions of places a query is at.

use super::*;

/// A search for a character that is all over a long line holds a few bytes for
/// each place, still counts and visits them all, and holds nothing once it is
/// given up.
#[test]
fn a_search_with_very_many_hits_holds_little_and_counts_them_all() {
    const HITS: usize = 200_000;
    let mut view = PagerView::new_plain("one line", vec!["ab 7 ".repeat(HITS)]);
    view.last_body_w.set(80);
    let before = view.held();
    view.begin_search();
    view.search_push_char('7');
    assert!(view.commit_search(20));
    assert_eq!(view.status_text(), Some(format!("/7  1/{HITS}")));
    view.search_repeat_opposite(20);
    assert_eq!(view.status_text(), Some(format!("/7  {HITS}/{HITS}")));
    view.search_repeat(20);
    assert_eq!(view.status_text(), Some(format!("/7  1/{HITS}")));
    let holds = view.held() - before;
    assert!(holds <= HITS * 6, "{holds} bytes for {HITS} hits");
    view.cancel_search();
    assert_eq!(view.held(), before);
}
