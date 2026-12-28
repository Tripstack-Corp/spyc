//! What a fold does to a search, whose hits are places in the lines it replaces.

use super::*;

/// The outline's page, searched for `query`.
fn searched(query: &str) -> PagerView {
    let mut v = outline_view();
    v.begin_search();
    query.chars().for_each(|c| v.search_push_char(c));
    assert!(
        v.commit_search(OUTLINE_VIEWPORT),
        "premise: {query} is there"
    );
    v
}

/// The hit's line, which holds `query`.
fn hit_of(v: &PagerView, query: &str) -> Option<usize> {
    let line = v.current_match_line()?;
    let text = v.lines.get(line).map(plain_text);
    assert!(
        text.as_deref()
            .is_some_and(|text| text.to_lowercase().contains(query)),
        "a hit on line {line} of {}: {text:?}",
        v.lines.len()
    );
    Some(line)
}

/// `n` and `N` go to the hits that are in view of the folds, both ways round.
#[test]
fn n_and_shift_n_go_to_the_hits_a_fold_leaves() {
    for fold in [PagerView::toggle_fold, PagerView::fold_all] {
        for forward in [true, false] {
            let mut v = searched("o");
            v.scroll = v.lines.len();
            v.clamp_scroll_auto();
            assert!(fold(&mut v, OUTLINE_VIEWPORT));
            for _ in 0..8 {
                if forward {
                    v.search_repeat(OUTLINE_VIEWPORT);
                } else {
                    v.search_repeat_opposite(OUTLINE_VIEWPORT);
                }
                assert!(hit_of(&v, "o").is_some());
            }
        }
    }
}

/// A search whose hits are all folded away says so, and has them again once
/// they are unfolded.
#[test]
fn a_search_outlasts_the_fold_of_its_only_hit() {
    let mut v = searched("gamma");
    assert_eq!(v.status_text().as_deref(), Some("/gamma  1/1"));
    assert!(v.fold_all(OUTLINE_VIEWPORT));
    assert_eq!(v.status_text().as_deref(), Some("/gamma  0 shown"));
    v.search_repeat(OUTLINE_VIEWPORT);
    v.search_repeat_opposite(OUTLINE_VIEWPORT);
    assert_eq!(hit_of(&v, "gamma"), None);
    assert!(v.unfold_all(OUTLINE_VIEWPORT));
    v.search_repeat(OUTLINE_VIEWPORT);
    assert!(hit_of(&v, "gamma").is_some());
    assert_eq!(v.status_text().as_deref(), Some("/gamma  1/1"));
}

/// The words a fold puts beside its heading go with it, and a search for them
/// ends.
#[test]
fn a_search_for_a_folds_own_words_ends_with_it() {
    let mut v = outline_view();
    assert!(v.fold_all(OUTLINE_VIEWPORT));
    v.begin_search();
    "lines".chars().for_each(|c| v.search_push_char(c));
    assert!(
        v.commit_search(OUTLINE_VIEWPORT),
        "premise: it says how many"
    );
    assert!(v.unfold_all(OUTLINE_VIEWPORT));
    assert!(!v.is_searched());
}

/// Marked lines aren't those lines once a fold has replaced them.
#[test]
fn a_fold_leaves_nothing_marked() {
    let mut v = outline_view();
    let last = v.lines.len() - 1;
    v.visual = Some(VisualSelection {
        anchor: 1,
        cursor: last,
        anchor_col: 0,
        cursor_col: 0,
        kind: VisualKind::Line,
    });
    assert!(v.fold_all(OUTLINE_VIEWPORT));
    assert!(v.visual.is_none());
}

/// Whatever took lines away, `n` goes to none that isn't there.
#[test]
fn n_looks_again_once_its_line_has_gone() {
    let lines = |n: usize| (0..n).map(|i| format!("line {i}")).collect();
    let mut v = PagerView::new_plain("v", lines(40));
    v.last_viewport_h.set(OUTLINE_VIEWPORT);
    v.last_body_w.set(60);
    v.begin_search();
    "line".chars().for_each(|c| v.search_push_char(c));
    assert!(v.commit_search(OUTLINE_VIEWPORT));
    v.search_repeat_opposite(OUTLINE_VIEWPORT);
    assert_eq!(v.current_match_line(), Some(39), "premise: at the last");
    v.lines.truncate(5);
    v.search_repeat_opposite(OUTLINE_VIEWPORT);
    assert!(hit_of(&v, "line").is_some());
}
