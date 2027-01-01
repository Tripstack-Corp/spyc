//! Characters that are there but can't be seen, or that turn the text round
//! them about, marked where the pager draws them (#2487): bidi controls,
//! zero-width characters, control characters, a carriage return inside a line.
//!
//! The view's own lines keep the text as it is, so a search and a copy see
//! the file's characters. The mark is put in as a row is drawn, and by
//! whatever measures a row: the scroll's row count, the pointer's column and
//! the side-by-side diff's cells.
//!
//! What a character does decides whether it is marked, within its grapheme
//! cluster: the joiner in a family emoji, or after an Arabic or Indic letter,
//! the tags of a flag and an emoji's variation selector are part of what is
//! seen, and are left alone.

use ratatui::style::{Color, Modifier};
use ratatui::text::{Line, Span};
use spyc_jar::clean::unseen;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthChar;

/// The tag sequences of the three flags emoji fonts draw: England, Scotland
/// and Wales. Any other run of tag characters spells text no one sees.
const TAG_FLAGS: [&str; 3] = ["gbeng", "gbsct", "gbwls"];

/// What is drawn in place of `c`: `^[` for a control character, as `less` and
/// vim write one, else its code point, `<U+202E>`.
fn mark(c: char) -> String {
    match u32::from(c) {
        n @ 0..0x20 => format!("^{}", char::from(n as u8 + b'@')),
        0x7f => "^?".to_owned(),
        n => format!("<U+{n:04X}>"),
    }
}

/// Whether `c` is marked wherever it isn't part of something seen. A tab isn't:
/// the pager lays it out.
const fn may_hide(c: char) -> bool {
    c != '\t'
        && (c.is_control()
            || selector(c)
            || matches!(c, '\u{2028}' | '\u{2029}' | '\u{E0080}'..='\u{E0FFF}')
            || (unseen(c) && !drawn_format(c)))
}

/// A format character with a shape of its own: the Arabic number signs, the
/// Quran's end of verse and their like.
const fn drawn_format(c: char) -> bool {
    matches!(
        c,
        '\u{0600}'..='\u{0605}'
            | '\u{06DD}'
            | '\u{070F}'
            | '\u{0890}'..='\u{0891}'
            | '\u{08E2}'
            | '\u{110BD}'
            | '\u{110CD}'
    )
}

/// A variation selector: it picks a form of the character before it. The first
/// four are Mongolian's own.
const fn selector(c: char) -> bool {
    matches!(
        c,
        '\u{180B}'..='\u{180D}'
            | '\u{180F}'
            | '\u{FE00}'..='\u{FE0F}'
            | '\u{E0100}'..='\u{E01EF}'
    )
}

/// A letter or sign of a script spelt with joiners and non-joiners: Arabic
/// and Syriac to Sinhala, Tibetan and Myanmar, Khmer and Mongolian.
const fn spelt_with_joiners(c: char) -> bool {
    matches!(
        c,
        '\u{0600}'..='\u{0DFF}'
            | '\u{0F00}'..='\u{109F}'
            | '\u{1780}'..='\u{18AF}'
            | '\u{FB50}'..='\u{FDFF}'
            | '\u{FE70}'..='\u{FEFC}'
    ) && !unseen(c)
}

/// Whether `c` is of a kind that `selector` picks a form of: a Mongolian
/// letter, a sign with an emoji form, an ideograph, or for the rest a letter or
/// sign from Myanmar's on that isn't an emoji. After any other it is seen by
/// no one.
const fn has_forms(c: char, selector: char) -> bool {
    let of_the_kind = match selector {
        '\u{180B}'..='\u{180F}' => matches!(c, '\u{1800}'..='\u{18AF}'),
        '\u{FE0E}' | '\u{FE0F}' => matches!(
            c,
            '0'..='9'
                | '#'
                | '*'
                | '©'
                | '®'
                | '\u{203C}'..='\u{303D}'
                | '\u{3297}'
                | '\u{3299}'
                | '\u{1F000}'..='\u{1FAFF}'
        ),
        '\u{E0100}'..='\u{E01EF}' => matches!(
            c,
            '\u{3400}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}' | '\u{20000}'..='\u{3FFFF}'
        ),
        _ => matches!(c, '\u{1000}'..='\u{1EFFF}' | '\u{20000}'..='\u{3FFFF}'),
    };
    of_the_kind && !c.is_whitespace() && !may_hide(c)
}

/// Whether `text` could hold a character to mark. The answer for nearly every
/// line, from one look at its bytes.
pub fn suspect(text: &str) -> bool {
    let plain = |b: &u8| (0x20..0x7f).contains(b) || *b == b'\t';
    !text.as_bytes().iter().all(plain) && text.chars().any(may_hide)
}

/// The characters of `text` to mark, by index.
fn hidden(text: &str) -> Vec<usize> {
    let mut out = Vec::new();
    let mut at = 0;
    for cluster in text.graphemes(true) {
        let chars: Vec<char> = cluster.chars().collect();
        for (i, &c) in chars.iter().enumerate() {
            if may_hide(c) && !part_of_what_is_seen(&chars, i) {
                out.push(at + i);
            }
        }
        at += chars.len();
    }
    out
}

/// Whether `cluster`'s character `i`, unseen itself, helps draw the rest.
fn part_of_what_is_seen(cluster: &[char], i: usize) -> bool {
    let Some(before) = i.checked_sub(1).map(|p| cluster[p]) else {
        return false;
    };
    match cluster[i] {
        c if selector(c) => has_forms(before, c),
        '\u{200C}' => spelt_with_joiners(before),
        // A cluster goes on to another wide character only where the joiner
        // joins the two.
        '\u{200D}' => {
            let after = cluster.get(i + 1).and_then(|c| c.width());
            spelt_with_joiners(before) || after.is_some_and(|w| w > 0)
        }
        '\u{E0020}'..='\u{E007F}' => {
            cluster[0] == '\u{1F3F4}'
                && TAG_FLAGS.iter().any(|flag| {
                    let tags = flag.chars().map(|c| u32::from(c) + 0xE0000);
                    let tags = tags.chain([0xE007F]);
                    cluster[1..].iter().map(|c| u32::from(*c)).eq(tags)
                })
        }
        _ => false,
    }
}

/// The characters of `line` to mark, by index across its spans. A carriage
/// return that ends the line isn't one: it is half of a Windows line break,
/// which `w` shows.
pub fn in_line(line: &Line<'_>) -> Vec<usize> {
    if !line.spans.iter().any(|s| suspect(&s.content)) {
        return Vec::new();
    }
    let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
    let mut out = hidden(&text);
    if text.ends_with('\r') {
        out.pop();
    }
    out
}

/// Whether any of `lines` has a character [`in_line`] marks.
pub fn any_marked<'a, 'b: 'a>(lines: impl IntoIterator<Item = &'a Line<'b>>) -> bool {
    lines.into_iter().any(|line| !in_line(line).is_empty())
}

/// [`any_marked`] of a text's first lines, but for a byte order mark that
/// starts them: it says how the file was saved, and hides nothing.
pub fn any_marked_from_the_start(lines: &[Line<'_>]) -> bool {
    let Some((first, rest)) = lines.split_first() else {
        return false;
    };
    let mut chars = first.spans.iter().flat_map(|s| s.content.chars());
    let order_mark = usize::from(chars.next() == Some('\u{FEFF}'));
    in_line(first).len() > order_mark || any_marked(rest)
}

/// Whether any line of `text` has a character to mark, as [`any_marked`] says
/// of lines. A table's cell marks a tab too, but a tab isn't hidden.
pub fn any_marked_in(text: &str) -> bool {
    let marked = |l: &str| {
        let l = l.strip_suffix('\r').unwrap_or(l);
        suspect(l) && !hidden(l).is_empty()
    };
    suspect(text) && text.split('\n').any(marked)
}

/// The characters of `text` to mark in a table's cell, by index: a tab and a
/// line's end too, since a cell lays none out.
pub fn in_cell(text: &str) -> Vec<usize> {
    let mut out = if suspect(text) {
        hidden(text)
    } else {
        Vec::new()
    };
    if text.contains('\t') {
        let tabs = text.chars().enumerate().filter(|(_, c)| *c == '\t');
        out.extend(tabs.map(|(i, _)| i));
        out.sort_unstable();
    }
    out
}

/// `line` with its characters at `hidden` replaced by their marks, in `colour`
/// and reversed so a mark isn't taken for the file spelling one out; on a cell
/// already reversed, as a cursor is, not.
pub fn mark_line(line: &Line<'static>, hidden: &[usize], colour: Color) -> Line<'static> {
    let mut marks = hidden.iter().copied().peekable();
    let mut at = 0;
    let mut out: Vec<Span<'static>> = Vec::with_capacity(line.spans.len() + 2 * hidden.len());
    for span in &line.spans {
        let mut style = span.style.fg(colour);
        style = if style.add_modifier.contains(Modifier::REVERSED) {
            style.remove_modifier(Modifier::REVERSED)
        } else {
            style.add_modifier(Modifier::REVERSED)
        };
        let mut plain = String::new();
        for c in span.content.chars() {
            if marks.next_if_eq(&at).is_some() {
                if !plain.is_empty() {
                    out.push(Span::styled(std::mem::take(&mut plain), span.style));
                }
                out.push(Span::styled(mark(c), style));
            } else {
                plain.push(c);
            }
            at += 1;
        }
        if !plain.is_empty() {
            out.push(Span::styled(plain, span.style));
        }
    }
    Line {
        spans: out,
        ..line.clone()
    }
}

/// `text` with each hidden character's mark in its place.
fn marked(text: &str) -> String {
    let mut marks = hidden(text).into_iter().peekable();
    let mut out = String::with_capacity(text.len());
    for (i, c) in text.chars().enumerate() {
        if marks.next_if_eq(&i).is_some() {
            out.push_str(&mark(c));
        } else {
            out.push(c);
        }
    }
    out
}

/// A title as it is drawn: its hidden characters marked, a tab too, since a
/// title lays none out.
pub fn title(text: &str) -> String {
    if !suspect(text) && !text.contains('\t') {
        return text.to_owned();
    }
    marked(text).replace('\t', &mark('\t'))
}

/// The columns `text` takes with its hidden characters marked, a tab as one.
pub fn width(text: &str) -> usize {
    if suspect(text) {
        super::display_width(&marked(text))
    } else {
        super::display_width(text)
    }
}

/// The columns a row of `spans` is drawn in, a tab as one. Its marks are looked
/// for in the whole row, since colouring can part a letter from its joiner.
pub fn row_width(spans: &[Span<'static>]) -> usize {
    let drawn = |spans: &[Span<'static>]| -> usize {
        let widths = spans.iter().map(|s| super::display_width(&s.content));
        widths.sum()
    };
    if !spans.iter().any(|s| suspect(&s.content)) {
        return drawn(spans);
    }
    let text: String = spans.iter().map(|s| s.content.as_ref()).collect();
    let line = Line::from(spans.to_vec());
    drawn(&mark_line(&line, &hidden(&text), Color::Reset).spans)
}

/// `text` in the pieces a row can be cut between, each with its place: its
/// grapheme clusters, and in one that has marks in it each of them and what
/// they part, as [`cells`] has it, so a run of them isn't one piece wider than
/// any row and an emoji beside one stays whole.
pub fn pieces(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.grapheme_indices(true).flat_map(|(at, cluster)| {
        let marks = if suspect(cluster) {
            hidden(cluster)
        } else {
            Vec::new()
        };
        let whole = marks.is_empty().then_some((at, cluster));
        let parted = parted(cluster, &marks).into_iter();
        let parted = parted.map(move |(i, piece)| (at + i, piece));
        whole.into_iter().chain(parted)
    })
}

/// `cluster` parted at its `marks`, some of its characters by index: each of
/// them, and the grapheme clusters between, with their places. Nothing with no
/// marks.
fn parted<'a>(cluster: &'a str, marks: &[usize]) -> Vec<(usize, &'a str)> {
    let mut out = Vec::new();
    let mut from = 0;
    let chars = cluster.char_indices().enumerate();
    for (_, (i, c)) in chars.filter(|(n, _)| marks.contains(n)) {
        let plain = cluster[from..i].grapheme_indices(true);
        out.extend(plain.map(|(p, seen)| (from + p, seen)));
        from = i + c.len_utf8();
        out.push((i, &cluster[i..from]));
    }
    if !marks.is_empty() {
        let plain = cluster[from..].grapheme_indices(true);
        out.extend(plain.map(|(p, seen)| (from + p, seen)));
    }
    out
}

/// `cluster`, one grapheme cluster, as the cells it is drawn in: each one's
/// first character's index in it and its columns. One cell for a cluster drawn
/// as it is; with marks in it, one for each column of a mark, which wraps as
/// text does, and one for each cluster the marks part.
pub fn cells(cluster: &str) -> Vec<(usize, usize)> {
    let marks = if suspect(cluster) {
        hidden(cluster)
    } else {
        Vec::new()
    };
    if marks.is_empty() {
        return vec![(0, super::display_width(cluster))];
    }
    let chars: Vec<char> = cluster.chars().collect();
    let mut out = Vec::new();
    let mut from = 0;
    for end in marks.into_iter().chain([chars.len()]) {
        let plain: String = chars[from..end].iter().collect();
        for seen in plain.graphemes(true) {
            out.push((from, super::display_width(seen)));
            from += seen.chars().count();
        }
        if let Some(&c) = chars.get(end) {
            out.extend(std::iter::repeat_n((end, 1), mark(c).len()));
        }
        from = end + 1;
    }
    out
}

/// The last character of what is drawn where `text`'s character `at` is: the
/// end of an emoji of several, but `at` itself for a mark or the letter beside
/// one.
pub fn cell_end(text: &str, at: usize) -> usize {
    let mut first = 0;
    for cluster in text.graphemes(true) {
        let len = cluster.chars().count();
        if at < first + len {
            let mut starts = cells(cluster).into_iter().map(|(i, _)| first + i);
            return starts.find(|i| *i > at).unwrap_or(first + len) - 1;
        }
        first += len;
    }
    at
}

/// The first character of what is drawn where `text`'s character `at` is: the
/// start of an emoji of several, but `at` itself for a mark or the letter
/// beside one.
pub fn cell_start(text: &str, at: usize) -> usize {
    let mut first = 0;
    for cluster in text.graphemes(true) {
        let len = cluster.chars().count();
        if at < first + len {
            let starts = cells(cluster).into_iter().map(|(i, _)| first + i);
            return starts.take_while(|i| *i <= at).last().unwrap_or(first);
        }
        first += len;
    }
    at
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What is marked, and what isn't because it is part of what is seen.
    #[test]
    fn a_character_is_marked_unless_it_helps_draw_another() {
        for (text, shown) in [
            ("if a\u{202E}b", "if a<U+202E>b"),
            ("\u{2066}x\u{2069}", "<U+2066>x<U+2069>"),
            ("ad\u{200B}min", "ad<U+200B>min"),
            ("ad\u{200D}min", "ad<U+200D>min"),
            ("ad\u{200C}min", "ad<U+200C>min"),
            ("\u{FEFF}use", "<U+FEFF>use"),
            ("a\u{00AD}b", "a<U+00AD>b"),
            ("a\u{2028}b", "a<U+2028>b"),
            ("\u{1b}[31mred\u{7}", "^[[31mred^G"),
            ("\0\u{7f}\u{9b}", "^@^?<U+009B>"),
            ("a\rb", "a^Mb"),
            // Seen, each of them.
            ("👨\u{200D}👩\u{200D}👧", "👨\u{200D}👩\u{200D}👧"),
            ("👩🏽\u{200D}💻", "👩🏽\u{200D}💻"),
            ("🏳\u{FE0F}\u{200D}🌈", "🏳\u{FE0F}\u{200D}🌈"),
            ("🇨🇦 1\u{FE0F}\u{20E3}", "🇨🇦 1\u{FE0F}\u{20E3}"),
            ("می\u{200C}خواهم", "می\u{200C}خواهم"),
            ("क्\u{200D}ष", "क्\u{200D}ष"),
            ("\u{06DD}", "\u{06DD}"),
            ("e\u{301} 日本", "e\u{301} 日本"),
            ("ᠠ\u{180B}", "ᠠ\u{180B}"),
            ("∩\u{FE00} 葛\u{E0100}", "∩\u{FE00} 葛\u{E0100}"),
            ("©\u{FE0F} ❤\u{FE0F}", "©\u{FE0F} ❤\u{FE0F}"),
            // Not joined to anything, or hung on something seen to hide text.
            ("👨\u{200D}", "👨<U+200D>"),
            ("می\u{200C}\u{200C}", "می\u{200C}<U+200C>"),
            ("👍\u{FE0F}\u{FE01}", "👍\u{FE0F}<U+FE01>"),
            ("a\u{E0101}", "a<U+E0101>"),
            ("ad\u{180B}min", "ad<U+180B>min"),
            ("ad\u{E0100}min", "ad<U+E0100>min"),
            ("é\u{FE01}", "é<U+FE01>"),
            ("é\u{FE0F}", "é<U+FE0F>"),
            ("👍\u{FE01}", "👍<U+FE01>"),
            ("a\u{E0080}b\u{E0FFF}", "a<U+E0080>b<U+E0FFF>"),
            ("👍\u{E0068}\u{E0069}", "👍<U+E0068><U+E0069>"),
        ] {
            assert_eq!(marked(text), shown, "{text:?}");
        }
        let flag = |tags: &str| -> String {
            let tags = tags.chars().map(|c| u32::from(c) + 0xE0000);
            let tags = tags.filter_map(char::from_u32);
            std::iter::once('\u{1F3F4}')
                .chain(tags)
                .chain(['\u{E007F}'])
                .collect()
        };
        assert_eq!(marked(&flag("gbsct")), flag("gbsct"));
        assert!(marked(&flag("rm-rf")).contains("<U+E0072><U+E006D>"));
    }

    /// A cluster's cells are the columns its marked text takes, and each says
    /// which character it stands for.
    #[test]
    fn a_marks_cells_are_its_columns() {
        for text in [
            "a",
            "日",
            "a\u{200D}",
            "\u{202E}",
            "👨\u{200D}👩\u{200D}👧",
            "👨\u{200D}👩\u{200D}",
        ] {
            let columns: usize = cells(text).iter().map(|(_, w)| w).sum();
            assert_eq!(columns, width(text), "{text:?}");
        }
        let at: Vec<usize> = cells("a\u{200D}").iter().map(|(i, _)| *i).collect();
        assert_eq!(at, [0, 1, 1, 1, 1, 1, 1, 1, 1]);
    }

    /// The title marks a tab and a line break too, and is otherwise as given.
    #[test]
    fn a_title_marks_a_tab_and_a_line_break() {
        assert_eq!(title("a\tb\nc\u{202E}d.rs"), "a^Ib^Jc<U+202E>d.rs");
        assert_eq!(title("é 日本.md"), "é 日本.md");
    }
}
