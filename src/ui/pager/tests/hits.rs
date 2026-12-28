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

/// The list answers as a plain one of the same hits does, however it was put
/// together: hits of a line and of many, near each other and far, added one at
/// a time, cut and joined.
#[test]
fn a_list_of_hits_is_the_plain_list_of_them() {
    use super::super::hits::Hits;
    let mut seed = 7_u64;
    let mut next = |below: u64| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        ((seed >> 33) % below) as usize
    };
    let mut some = |n: usize| {
        let (mut line, mut from) = (0, 0);
        let hit = |_| {
            if next(3) == 0 {
                line += next(400);
                from = 0;
            }
            from += [0, 1, 200, 70_000][next(4)];
            let bytes = (from, from + [0, 1, 5, 300][next(4)]);
            Hit { line, bytes }
        };
        let mut hits: Vec<Hit> = (0..n).map(hit).collect();
        hits.sort_by_key(|hit| (hit.line, hit.bytes.0));
        hits
    };
    let same = |hits: &Hits, plain: &[Hit]| {
        assert_eq!(hits.len(), plain.len());
        assert_eq!(hits.is_empty(), plain.is_empty());
        assert_eq!(hits.last(), plain.last().copied());
        assert!(hits.iter().eq(plain.iter().copied()));
        assert_eq!(hits.get(plain.len()), None);
        for i in (0..plain.len()).step_by(37).chain([255, 256, 257]) {
            assert_eq!(hits.get(i), plain.get(i).copied(), "{i}");
            assert!(hits.from(i).eq(plain.iter().skip(i).copied()), "{i}");
            let Some((line, byte)) = plain.get(i).map(Hit::place) else {
                continue;
            };
            for place in [(line, byte), (line, byte + 1), (line + 1, 0), (0, 0)] {
                let at = plain.partition_point(|hit| hit.place() < place);
                assert_eq!(hits.first_from(place), at, "{place:?}");
                let ahead = plain.iter().position(|hit| hit.place() >= place);
                assert_eq!(hits.nearest(place, false), ahead.unwrap_or(0));
                let behind = plain.iter().rposition(|hit| hit.place() <= place);
                assert_eq!(hits.nearest(place, true), behind.unwrap_or(plain.len() - 1));
            }
        }
    };
    for n in [0, 1, 2, 255, 256, 257, 512, 1500] {
        for cut in [0, 1, 200, 256, 300, 512, 1499, 9999] {
            let mut plain = some(n);
            let mut hits: Hits = plain.iter().copied().collect();
            same(&hits, &plain);
            plain.truncate(cut);
            hits.truncate(cut);
            same(&hits, &plain);
            let lines = plain.last().map_or(0, |hit| hit.line + 1);
            let later = some(cut.min(700));
            hits.append(later.iter().copied().collect(), lines);
            plain.extend(later.into_iter().map(|hit| Hit {
                line: hit.line + lines,
                ..hit
            }));
            same(&hits, &plain);
            let end = Hit {
                line: plain.last().map_or(3, |hit| hit.line + 200),
                bytes: (9, 12),
            };
            hits.push(end);
            plain.push(end);
            same(&hits, &plain);
        }
    }
}

/// A search finds the lines whose lowercase, taken whole as the query's is,
/// holds the query's: a last sigma's is `ς` in both.
#[test]
fn a_search_lowercases_a_line_as_it_does_the_query() {
    use super::super::scroll_search::hits_in;
    let texts = [
        "ΟΔΟΣ",
        "ΟΔΟΣ ΑΘΗΝΑΣ",
        "οδος",
        "οδοσ",
        "Σ",
        "aΣ b",
        "ΑΣΑ",
        "İstanbul",
        "ISTANBUL",
        "\u{212a}elvin",
        "KELVIN k",
        "STRASSE",
        "Straße ẞ",
        "日本語 Fn",
        "FN main()",
        "",
        " ",
    ];
    let lines: Vec<Line<'static>> = texts.iter().map(|text| Line::from(*text)).collect();
    let rule = PagerView::new_plain("a", Vec::<String>::new()).tab_rule();
    for query in texts {
        let found: Vec<usize> = hits_in(&lines, query, rule)
            .iter()
            .map(|h| h.line)
            .collect();
        let holds = |text: &&str| text.to_lowercase().contains(&query.to_lowercase());
        let want: Vec<usize> = (0..texts.len()).filter(|i| holds(&texts[*i])).collect();
        assert_eq!(found, want, "{query:?}");
    }
}

/// `n` to a hit whose line has been replaced by a shorter one since, as while a
/// git view's new layout lands.
#[test]
fn n_to_a_line_replaced_by_a_shorter_one_goes_to_the_line() {
    let lines = vec!["some words".to_owned(), "more words".to_owned()];
    let mut view = PagerView::new_plain("a", lines);
    view.last_body_w.set(40);
    view.begin_search();
    "words".chars().for_each(|c| view.search_push_char(c));
    assert!(view.commit_search(12));
    view.lines[1] = Line::from("}");
    view.search_repeat(12);
    assert_eq!(view.current_match_line(), Some(1));
}
