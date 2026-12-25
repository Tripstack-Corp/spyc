//! Text spyc and its jar didn't write, made fit to show (#1868).
//!
//! Such text is a process's command line, a tab's label or command, a
//! program's name, a refusal that came off a socket. Every question, flash,
//! stand-in line and terminal message built from such a name goes through
//! [`shown`], or [`shown_path`] for a path, which keeps its end. It lives
//! here because spyc depends on this crate and never the reverse, so both
//! use the one cleaner.

use unicode_width::UnicodeWidthStr as _;

/// The most of a name a question, a flash or a stand-in line shows, in
/// columns, the cut's count included.
pub const NAME_AT_MOST: usize = 60;

/// The narrowest bound [`shown`] and [`shown_path`] keep.
///
/// The cut's count needs that much room, so a smaller one is raised to it.
pub const AT_LEAST: usize = 24;

/// `text` as it may be shown, in at most `at_most` columns.
///
/// Each control character (an escape sequence's `ESC`, a line break) and
/// each [`unseen`] one (a bidi override or isolate, a zero-width one) is
/// escaped, `\u{202e}`, so it is seen and does nothing to the text around
/// it. A run of other whitespace becomes one space, so padding can't push the
/// rest out of view. Past `at_most` columns the text is cut, by display
/// width and never inside an escape, and the characters cut counted,
/// `… (+40 more chars)`, so a long name reads as long rather than as its
/// start; the count fits inside `at_most`, which is at least [`AT_LEAST`].
/// Shown again, it is unchanged.
pub fn shown(text: &str, at_most: usize) -> String {
    cut_end(&pieces(text, false), at_most)
}

/// [`shown`], a joiner inside a word or an emoji kept.
///
/// One or two zero-width joiners or non-joiners (U+200D, U+200C) between
/// characters that are seen are ordinary text: in an emoji sequence (woman
/// technologist), or in a Persian or Indic word. A longer run, or one at the
/// text's start or end, is escaped.
pub fn shown_joined(text: &str, at_most: usize) -> String {
    cut_end(&pieces(text, true), at_most)
}

fn cut_end(pieces: &[String], at_most: usize) -> String {
    let at_most = at_most.max(AT_LEAST);
    let out = pieces.concat();
    if out.width() <= at_most {
        return out;
    }
    let total = out.chars().count();
    // The count of everything is at least as wide as the count of what's cut.
    let room = at_most.saturating_sub(cut_mark(total).width());
    let mut kept: Vec<&str> = Vec::new();
    let mut columns = 0;
    for piece in pieces {
        columns += piece.width();
        if columns > room {
            break;
        }
        kept.push(piece);
    }
    // A sequence can be wider than its pieces (an emoji and its variation
    // selector): the whole is measured.
    while kept.concat().width() > room {
        kept.pop();
    }
    while kept
        .last()
        .is_some_and(|p| *p == " " || p.chars().all(joiner))
    {
        kept.pop();
    }
    let kept = kept.concat();
    format!("{kept}{}", cut_mark(total - kept.chars().count()))
}

/// A path as it may be shown, in at most `at_most` columns, its end kept.
///
/// Escaped as [`shown`] escapes, but cut at its front, so its end survives,
/// the last components that tell it from its neighbours:
/// `(+40 more chars) …/project/src/main.rs`. The cut falls where a
/// component starts when a whole one fits; a last component wider than the
/// room keeps its end. What is kept never starts with a mark that would join
/// the `…`. Shown again, it is unchanged.
pub fn shown_path(path: &str, at_most: usize) -> String {
    cut_front(&pieces(path, false), at_most)
}

/// [`shown_path`], a joiner inside a word or an emoji kept as
/// [`shown_joined`] keeps it.
pub fn shown_path_joined(path: &str, at_most: usize) -> String {
    cut_front(&pieces(path, true), at_most)
}

fn cut_front(pieces: &[String], at_most: usize) -> String {
    let at_most = at_most.max(AT_LEAST);
    let out = pieces.concat();
    if out.width() <= at_most {
        return out;
    }
    let total = out.chars().count();
    let room = at_most.saturating_sub(front_mark(total).width());
    let mut kept: Vec<&str> = Vec::new();
    let mut columns = 0;
    for piece in pieces.iter().rev() {
        columns += piece.width();
        if columns > room {
            break;
        }
        kept.push(piece);
    }
    kept.reverse();
    while kept.concat().width() > room {
        kept.remove(0);
    }
    if let Some(slash) = kept.iter().position(|p| *p == "/")
        && slash > 0
        && slash + 1 < kept.len()
    {
        kept.drain(..slash);
    }
    let lead = kept
        .iter()
        .take_while(|p| **p == " " || p.width() == 0)
        .count();
    let kept = kept[lead..].concat();
    format!("{}{kept}", front_mark(total - kept.chars().count()))
}

/// `text` with each control and [`unseen`] character escaped, and each line
/// or paragraph separator (U+2028, U+2029), nothing else.
///
/// It escapes as [`shown`] does, with no cut and its spacing kept: for text
/// whose place bounds and lays it out itself, a HUD cell or the terminal's
/// title. [`shown`] makes a separator a space; here it would stay, and some
/// programs that read what spyc prints break a line at one.
pub fn seen(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_control() || unseen(c) || separator(c) {
            out.extend(c.escape_default());
        } else {
            out.push(c);
        }
    }
    out
}

/// A line or paragraph separator, Unicode's Zl and Zp.
pub const fn separator(c: char) -> bool {
    matches!(c, '\u{2028}' | '\u{2029}')
}

/// [`seen`], a joiner inside a word or an emoji kept as [`shown_joined`]
/// keeps it, and a line or paragraph separator kept as it is.
///
/// For text that may be handed back as the name it is.
pub fn seen_joined(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (c, joins) in with_joins(text) {
        if !joins && (c.is_control() || unseen(c)) {
            out.extend(c.escape_default());
        } else {
            out.push(c);
        }
    }
    out
}

/// Each character of `text`, and whether it is a joiner between two that are
/// seen, in a run of one or two.
fn with_joins(text: &str) -> Vec<(char, bool)> {
    let mut out: Vec<(char, bool)> = text.chars().map(|c| (c, false)).collect();
    let mut at = 0;
    while at < out.len() {
        let run = out[at..].iter().take_while(|(c, _)| joiner(*c)).count();
        let seen_at = |i: usize| out.get(i).is_some_and(|(c, _)| visible(*c));
        if (1..=2).contains(&run) && at > 0 && seen_at(at - 1) && seen_at(at + run) {
            for (_, joins) in &mut out[at..at + run] {
                *joins = true;
            }
        }
        at += run.max(1);
    }
    out
}

/// A zero-width joiner or non-joiner.
const fn joiner(c: char) -> bool {
    matches!(c, '\u{200C}' | '\u{200D}')
}

/// A character [`seen`] keeps that takes a place of its own: a joiner beside
/// one joins it to its neighbour.
const fn visible(c: char) -> bool {
    !(c.is_control() || c.is_whitespace() || unseen(c))
}

/// `text` escaped as [`seen`] escapes it, or [`seen_joined`] when
/// `keep_joins`, as the pieces a cut keeps or drops whole: a character, or a
/// whole escape.
///
/// Each run of other whitespace becomes one space, and the ends are trimmed.
fn pieces(text: &str, keep_joins: bool) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (c, joins) in with_joins(text.trim()) {
        if keep_joins && joins {
            out.push(c.to_string());
        } else if c.is_control() || unseen(c) {
            out.push(c.escape_default().collect());
        } else if c.is_whitespace() {
            if out.last().is_none_or(|p| p != " ") {
                out.push(" ".to_owned());
            }
        } else {
            out.push(c.to_string());
        }
    }
    out
}

/// A name as a question, a flash or a stand-in line shows it: [`shown`] at
/// [`NAME_AT_MOST`].
pub fn shown_name(name: &str) -> String {
    shown(name, NAME_AT_MOST)
}

/// [`shown_name`], a joiner inside a word or an emoji kept as
/// [`shown_joined`] keeps it.
pub fn shown_name_joined(name: &str) -> String {
    shown_joined(name, NAME_AT_MOST)
}

/// The most a cut's mark counts; past it the mark says `9999999+`, so it fits
/// [`AT_LEAST`] whatever was cut.
const COUNT_AT_MOST: usize = 9_999_999;

/// The count a cut's mark gives for `hidden` characters.
fn count(hidden: usize) -> String {
    if hidden > COUNT_AT_MOST {
        format!("{COUNT_AT_MOST}+")
    } else {
        hidden.to_string()
    }
}

/// What a cut of `hidden` characters says.
fn cut_mark(hidden: usize) -> String {
    format!("… (+{} more chars)", count(hidden))
}

/// What a cut of a path's first `hidden` characters says.
fn front_mark(hidden: usize) -> String {
    format!("(+{} more chars) …", count(hidden))
}

/// A format character (Unicode's general category Cf, as of Unicode 16.0), or
/// another that Unicode has drawn as nothing (its default-ignorable ones).
///
/// One changes how the text around it is drawn and is not seen itself.
/// Among them the bidi overrides, embeddings, isolates and marks, the
/// zero-width space, joiners and no-break space, the soft hyphen, the
/// interlinear annotation characters, and the tag characters. The default-
/// ignorable ones outside Cf are the combining grapheme joiner, the Hangul
/// fillers, two Khmer inherent vowels, and the unassigned U+2065, U+FFF0 to
/// U+FFF8 and rest of the tag block (U+E0000 to U+E007F).
///
/// Out: other combining marks and the variation selectors (category Mn), which
/// change how the character before them looks but reorder and hide nothing; and
/// the line and paragraph separators ([`separator`]), which [`shown`] makes a
/// space and [`seen`] escapes.
pub const fn unseen(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{034F}'
            | '\u{0600}'..='\u{0605}'
            | '\u{061C}'
            | '\u{06DD}'
            | '\u{070F}'
            | '\u{0890}'..='\u{0891}'
            | '\u{08E2}'
            | '\u{115F}'..='\u{1160}'
            | '\u{17B4}'..='\u{17B5}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}'
            | '\u{3164}'
            | '\u{FEFF}'
            | '\u{FFA0}'
            | '\u{FFF0}'..='\u{FFFB}'
            | '\u{110BD}'
            | '\u{110CD}'
            | '\u{13430}'..='\u{1343F}'
            | '\u{1BCA0}'..='\u{1BCA3}'
            | '\u{1D173}'..='\u{1D17A}'
            | '\u{E0000}'..='\u{E007F}'
    )
}

#[cfg(test)]
mod tests {
    use super::{
        NAME_AT_MOST, seen, shown, shown_joined, shown_name, shown_path, shown_path_joined, unseen,
    };

    /// One of each range `unseen` holds, its first and its last.
    const FORMAT: &[char] = &[
        '\u{00AD}',
        '\u{034F}',
        '\u{0600}',
        '\u{0605}',
        '\u{061C}',
        '\u{06DD}',
        '\u{070F}',
        '\u{0890}',
        '\u{0891}',
        '\u{08E2}',
        '\u{115F}',
        '\u{1160}',
        '\u{17B4}',
        '\u{17B5}',
        '\u{180E}',
        '\u{200B}',
        '\u{200F}',
        '\u{202A}',
        '\u{202E}',
        '\u{2060}',
        '\u{2066}',
        '\u{2069}',
        '\u{206F}',
        '\u{3164}',
        '\u{FEFF}',
        '\u{FFA0}',
        '\u{FFF0}',
        '\u{FFF9}',
        '\u{FFFB}',
        '\u{110BD}',
        '\u{110CD}',
        '\u{13430}',
        '\u{1343F}',
        '\u{1BCA0}',
        '\u{1BCA3}',
        '\u{1D173}',
        '\u{1D17A}',
        '\u{E0001}',
        '\u{E0020}',
        '\u{E007F}',
    ];

    #[test]
    fn a_control_or_format_character_is_escaped_never_kept_or_dropped() {
        for &c in FORMAT
            .iter()
            .chain(&['\u{1b}', '\u{7}', '\n', '\r', '\t', '\u{85}', '\u{7f}'])
        {
            let out = shown(&format!("a{c}b"), NAME_AT_MOST);
            let escaped: String = c.escape_default().collect();
            assert_eq!(out, format!("a{escaped}b"), "{c:?}");
            assert!(!out.chars().any(|c| c.is_control() || unseen(c)), "{out:?}");
        }
    }

    #[test]
    fn what_is_seen_is_kept_and_whitespace_runs_are_one_space() {
        assert_eq!(
            shown("  tail -f   /dev/null\u{2028}x ", 60),
            "tail -f /dev/null x"
        );
        for c in ['\u{0301}', '\u{FE0F}', 'é', '中', '🦀'] {
            assert_eq!(shown(&format!("a{c}"), 60), format!("a{c}"), "{c:?}");
        }
    }

    /// A line or paragraph separator breaks a line for some programs that
    /// read what spyc prints: text whose spacing is kept shows it escaped
    /// (#2295).
    #[test]
    fn a_line_separator_is_escaped_where_the_spacing_is_kept() {
        assert_eq!(seen("a\u{2028}b\u{2029}c d"), "a\\u{2028}b\\u{2029}c d");
    }

    #[test]
    fn a_long_name_is_cut_inside_its_bound_and_the_cut_counted() {
        let long = format!("x{}", "y".repeat(400));
        let out = shown(&long, 120);
        assert!(out.ends_with("… (+300 more chars)"), "{out}");
        assert_eq!(out.chars().count(), 120);
        assert!(out.starts_with("xyyy"));
        let named = shown_name(&"z".repeat(1000));
        assert!(named.chars().count() <= NAME_AT_MOST, "{named}");
    }

    #[test]
    fn a_wide_name_is_cut_by_the_columns_it_takes() {
        use unicode_width::UnicodeWidthStr as _;
        let out = shown(&"中".repeat(100), 60);
        assert!(out.width() <= 60, "{out}");
        assert!(
            out.starts_with("中中中") && out.ends_with("more chars)"),
            "{out}"
        );
        let hearts = shown(&"\u{2764}\u{fe0f}".repeat(50), 30);
        assert!(hearts.width() <= 30, "{hearts}");
        let narrow = "a\u{0301}".repeat(60);
        assert_eq!(
            shown(&narrow, 60),
            narrow,
            "a combining mark takes no column"
        );
    }

    #[test]
    fn a_long_path_is_cut_at_its_front_where_a_component_starts() {
        use unicode_width::UnicodeWidthStr as _;
        let path = format!("/home/someone/{}src/main.rs", "deep/".repeat(30));
        let out = shown_path(&path, 40);
        assert!(out.width() <= 40, "{out}");
        let (mark, tail) = out.split_once(" …").expect("a cut is marked");
        assert!(
            tail.starts_with('/') && tail.ends_with("/src/main.rs"),
            "{out}"
        );
        let hidden = path.chars().count() - tail.chars().count();
        assert_eq!(mark, format!("(+{hidden} more chars)"), "{out}");
        assert!(
            path.ends_with(tail),
            "what is kept is the path's end: {out}"
        );
    }

    /// A path ending in `/` keeps the end of its last segment: the cut
    /// never lands on that closing slash and leaves only `…/`.
    #[test]
    fn a_trailing_slash_path_keeps_its_last_segment() {
        let out = shown_path(&format!("/{}/{}/", "y".repeat(50), "z".repeat(30)), 40);
        assert_eq!(out, format!("(+61 more chars) …{}/", "z".repeat(21)));
    }

    #[test]
    fn a_last_component_wider_than_the_room_keeps_its_end() {
        use unicode_width::UnicodeWidthStr as _;
        let out = shown_path(&format!("/a/{}Z", "b".repeat(100)), 40);
        assert!(out.width() <= 40, "{out}");
        assert!(out.ends_with("bbbZ") && !out.contains('/'), "{out}");
    }

    #[test]
    fn a_path_that_fits_is_only_escaped() {
        assert_eq!(shown_path("/tmp/a\u{202e}b", 60), "/tmp/a\\u{202e}b");
        let wide = format!("/{}", "中".repeat(40));
        let out = shown_path(&wide, 60);
        assert!(
            out.ends_with("中中中") && unicode_width::UnicodeWidthStr::width(out.as_str()) <= 60,
            "{out}"
        );
    }

    /// The cut's count needs some 24 columns: a smaller bound is raised to
    /// that, so what is shown fits and, shown again, is unchanged.
    #[test]
    fn a_small_bound_is_raised_so_shown_again_is_unchanged() {
        let long = "x".repeat(400);
        for at_most in 0..=30 {
            for cut in [shown, shown_path] {
                let once = cut(&long, at_most);
                assert_eq!(cut(&once, at_most), once, "at {at_most}");
                assert!(
                    unicode_width::UnicodeWidthStr::width(once.as_str()) <= at_most.max(24),
                    "{once:?} at {at_most}"
                );
            }
        }
    }

    #[test]
    fn seen_escapes_as_shown_does_and_keeps_the_rest() {
        let raw = "  a\u{202e}b\u{1b}[2J  c\u{E0041}  ";
        assert_eq!(seen(raw), "  a\\u{202e}b\\u{1b}[2J  c\\u{e0041}  ");
        assert_eq!(seen(&seen(raw)), seen(raw));
    }

    /// The cut's mark fits the floor whatever the count, so even a cut of
    /// a hundred million characters at [`AT_LEAST`] is shown again unchanged.
    #[test]
    fn the_cut_mark_fits_the_floor_for_any_count() {
        use unicode_width::UnicodeWidthStr as _;
        for hidden in [0, 99_999_999, 100_000_000, usize::MAX] {
            assert!(
                super::cut_mark(hidden).width() <= super::AT_LEAST,
                "{hidden}"
            );
            assert!(
                super::front_mark(hidden).width() <= super::AT_LEAST,
                "{hidden}"
            );
        }
    }

    /// A cut keeps or drops an escape whole: half of one would hide what it
    /// stands for.
    #[test]
    fn a_cut_never_splits_an_escape() {
        let end = shown(
            &format!("{}\u{202e}{}", "x".repeat(18), "y".repeat(100)),
            40,
        );
        assert_eq!(end, format!("{}… (+108 more chars)", "x".repeat(18)));
        let front = shown_path(
            &format!("/{}\u{202e}{}", "y".repeat(100), "x".repeat(18)),
            40,
        );
        assert_eq!(front, format!("(+109 more chars) …{}", "x".repeat(18)));
    }

    /// What a front cut keeps never starts with a mark that would join the
    /// `…` before it.
    #[test]
    fn a_front_cut_never_starts_with_a_joining_mark() {
        let path = format!("/{}\u{301}{}", "y".repeat(100), "x".repeat(21));
        assert_eq!(
            shown_path(&path, 40),
            format!("(+102 more chars) …{}", "x".repeat(21))
        );
    }

    #[test]
    fn a_path_of_wide_sequences_is_cut_by_the_columns_it_takes() {
        use unicode_width::UnicodeWidthStr as _;
        let out = shown_path(&format!("/{}", "\u{2764}\u{fe0f}".repeat(50)), 30);
        assert!(out.width() <= 30, "{out}");
        assert!(out.ends_with("\u{2764}\u{fe0f}"), "{out}");
    }

    /// Inside a word or an emoji a joiner is kept; a cut leaves none at its
    /// edge, where it would join the mark; and shown again it is unchanged.
    #[test]
    fn a_joiner_is_kept_inside_a_word_and_never_at_a_cut() {
        use unicode_width::UnicodeWidthStr as _;
        let woman = "\u{1F469}\u{200D}\u{1F4BB}";
        for kept in [woman, "\u{6CC}\u{200C}\u{62E}", "a\u{200D}\u{200C}b"] {
            assert_eq!(shown_joined(kept, 60), kept);
            assert_eq!(shown_path_joined(kept, 60), kept);
        }
        for (raw, out) in [
            ("a\u{200D}\u{200D}\u{200D}b", r"a\u{200d}\u{200d}\u{200d}b"),
            ("\u{200D}a\u{200C}", r"\u{200d}a\u{200c}"),
            ("a \u{200D}b", r"a \u{200d}b"),
        ] {
            assert_eq!(shown_joined(raw, 60), out, "{raw:?}");
            assert_eq!(shown_path_joined(raw, 60), out, "{raw:?}");
        }
        for text in [woman.repeat(40), "a\u{200C}".repeat(200) + "b"] {
            for at_most in 24..=40 {
                let end = shown_joined(&text, at_most);
                let front = shown_path_joined(&text, at_most);
                assert!(!end.contains("\u{200D}…") && !end.contains("\u{200C}…"));
                assert!(!front.contains("…\u{200D}") && !front.contains("…\u{200C}"));
                assert!(end.width() <= at_most && front.width() <= at_most);
                assert_eq!(shown_joined(&end, at_most), end);
                assert_eq!(shown_path_joined(&front, at_most), front);
            }
        }
    }

    #[test]
    fn a_cut_drops_the_space_beside_it_and_the_ends_are_trimmed() {
        assert_eq!(shown("  x   y  ", 60), "x y");
        assert_eq!(
            shown(&format!("{} {}", "a".repeat(20), "b".repeat(100)), 40),
            format!("{}… (+101 more chars)", "a".repeat(20))
        );
        assert_eq!(
            shown_path(&format!("{} {}", "a".repeat(100), "b".repeat(20)), 40),
            format!("(+101 more chars) …{}", "b".repeat(20))
        );
    }

    #[test]
    fn shown_again_it_is_unchanged() {
        for raw in [
            "a\u{202e}b\nc",
            &format!("{}\u{1b}[2J", "w ".repeat(200)),
            "plain",
            "\u{200b}\u{200b}",
            &"中".repeat(80),
        ] {
            for at_most in [30, 60, 300] {
                let once = shown(raw, at_most);
                assert_eq!(shown(&once, at_most), once, "{raw:?} at {at_most}");
                assert!(
                    unicode_width::UnicodeWidthStr::width(once.as_str()) <= at_most,
                    "{once:?}"
                );
                let path = shown_path(raw, at_most);
                assert_eq!(shown_path(&path, at_most), path, "{raw:?} at {at_most}");
                assert!(
                    unicode_width::UnicodeWidthStr::width(path.as_str()) <= at_most,
                    "{path:?}"
                );
            }
        }
    }
}
