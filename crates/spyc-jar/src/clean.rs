//! Text spyc and its jar didn't write, made fit to show (#1868).
//!
//! Such text is a process's command line, a tab's label or command, a
//! program's name, a refusal that came off a socket. Every question, flash,
//! stand-in line and terminal message built from such a name goes through
//! [`shown`]. It lives here because spyc depends on this crate and never the
//! reverse, so both use the one cleaner.

use unicode_width::{UnicodeWidthChar as _, UnicodeWidthStr as _};

/// The most of a name a question, a flash or a stand-in line shows, in
/// columns, the cut's count included.
pub const NAME_AT_MOST: usize = 60;

/// `text` as it may be shown, in at most `at_most` columns.
///
/// Each control character (an escape sequence's `ESC`, a line break) and
/// each [`unseen`] one (a bidi override or isolate, a zero-width one) is
/// escaped, `\u{202e}`, so it is seen and does nothing to the text around
/// it. A run of other whitespace becomes one space, so padding can't push the
/// rest out of view. Past `at_most` columns the text is cut, by display
/// width, and the characters cut counted,
/// `… (+40 more chars)`, so a long name reads as long rather than as its
/// start; the count fits inside `at_most`, given room for it (some 25
/// characters). Shown again, it is unchanged.
pub fn shown(text: &str, at_most: usize) -> String {
    let mut out = String::new();
    let mut in_space = false;
    for c in text.trim().chars() {
        if c.is_control() || unseen(c) {
            out.extend(c.escape_default());
            in_space = false;
        } else if c.is_whitespace() {
            if !in_space {
                out.push(' ');
            }
            in_space = true;
        } else {
            out.push(c);
            in_space = false;
        }
    }
    if out.width() <= at_most {
        return out;
    }
    let total = out.chars().count();
    // The count of everything is at least as wide as the count of what's cut.
    let room = at_most.saturating_sub(cut_mark(total).width());
    let mut kept = String::new();
    let mut columns = 0;
    for c in out.chars() {
        columns += c.width().unwrap_or(0);
        if columns > room {
            break;
        }
        kept.push(c);
    }
    // A sequence can be wider than its characters (an emoji and its
    // variation selector): the whole is measured.
    while kept.width() > room {
        kept.pop();
    }
    let kept = kept.trim_end();
    format!("{kept}{}", cut_mark(total - kept.chars().count()))
}

/// A name as a question, a flash or a stand-in line shows it: [`shown`] at
/// [`NAME_AT_MOST`].
pub fn shown_name(name: &str) -> String {
    shown(name, NAME_AT_MOST)
}

/// What a cut of `hidden` characters says.
fn cut_mark(hidden: usize) -> String {
    format!("… (+{hidden} more chars)")
}

/// A format character (Unicode's general category Cf, as of Unicode 16.0).
///
/// One changes how the text around it is drawn and is not seen itself.
/// Among them the bidi overrides, embeddings, isolates and marks, the
/// zero-width space, joiners and no-break space, the soft hyphen, the
/// interlinear annotation characters, and the tag characters. The unassigned
/// U+2065 and the unassigned rest of the tag block (U+E0000 to U+E007F) are
/// in too: they are default-ignorable, so a later Unicode version draws
/// nothing for them either.
///
/// Out: combining marks and variation selectors (category Mn), which change
/// how the character before them looks but reorder and hide nothing; and the
/// line and paragraph separators (Zl, Zp), which [`shown`] makes a space.
pub const fn unseen(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{0600}'..='\u{0605}'
            | '\u{061C}'
            | '\u{06DD}'
            | '\u{070F}'
            | '\u{0890}'..='\u{0891}'
            | '\u{08E2}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}'
            | '\u{FEFF}'
            | '\u{FFF9}'..='\u{FFFB}'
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
    use super::{NAME_AT_MOST, shown, shown_name, unseen};

    /// One of each range `unseen` holds, its first and its last.
    const FORMAT: &[char] = &[
        '\u{00AD}',
        '\u{0600}',
        '\u{0605}',
        '\u{061C}',
        '\u{06DD}',
        '\u{070F}',
        '\u{0890}',
        '\u{0891}',
        '\u{08E2}',
        '\u{180E}',
        '\u{200B}',
        '\u{200F}',
        '\u{202A}',
        '\u{202E}',
        '\u{2060}',
        '\u{2066}',
        '\u{2069}',
        '\u{206F}',
        '\u{FEFF}',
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
            }
        }
    }
}
