//! Quick Select — a labelled-overlay picker for URLs / paths / git
//! SHAs / IPs / custom-regex matches in the bottom pane's visible
//! output. Borrowed wholesale from WezTerm's "Quick Select" mode
//! (https://wezterm.org/quickselect.html); the user-visible model
//! is identical:
//!
//!   1. Press `^a u` to enter the mode.
//!   2. Spyc scans the visible viewport, finds matches for each
//!      registered pattern, and overlays a 1- or 2-letter label on
//!      each match: the shortest on those nearest the cursor's row,
//!      and the same one wherever a text is shown again (#908).
//!   3. Press the label letters → match is yanked to the clipboard,
//!      mode exits.
//!   4. Press the **uppercase** form of the label letters → "open"
//!      intent: URLs hand off to `open`/`xdg-open`, paths
//!      cursor-jump in spyc, SHAs `git show` into the pager.
//!      Other kinds fall back to yank with a flash hint.
//!   5. Hold **Ctrl** with the label → the match is typed into the tab.
//!   6. `q` or `Esc` exits without action.
//!
//! Why this lives under `pane/`: Quick Select is only meaningful
//! when there's a pty pane to scan, and its input is the pane's
//! visible text grid — co-located with the rest of the pane code.
//!
//! Scope: always scans exactly what's on screen at the moment of
//! `^a u`. That means scroll mode "just works" — scroll up to a
//! Claude reply, hit `^a u`, the URLs in *that* reply get labels.
//! We don't dip into off-screen scrollback; we couldn't draw labels
//! there anyway.
//!
//! Rows that the terminal wrapped are read as one line. Those a program
//! broke itself, as Claude does with an indent, are not: an address that
//! ends at the edge and one that goes on in the next row look the same.

use std::collections::HashMap;

use regex::Regex;

use super::engine::TerminalScreen;
use super::pathref::MARKS;
use crate::ui::display_width;

/// Reserved keys we mustn't generate as labels: `q`/`Q` exits the
/// mode; the alphabet skips both. Keeping it lowercase-only keeps
/// the uppercase forms free for the "open" intent (`A` opens `a`,
/// etc.). We also skip `j`/`k` so that someone who reflexively
/// reaches for vi motions during the mode just gets ignored input
/// instead of an accidental action.
const ALPHABET: &[u8] = b"abcdefghilmnoprstuvwxyz";

/// Hard cap. With a 23-letter alphabet, 23² = 529 two-letter
/// labels. If a viewport shows more texts than that, the farthest get
/// none: a forest of 3-letter labels would be unreadable.
pub const MAX_MATCHES: usize = ALPHABET.len() * ALPHABET.len();

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MatchKind {
    Url,
    Path,
    GitSha,
    Ipv4,
    /// User-defined pattern. `url_template` (if set) is the
    /// `https://.../{}` string that turns the matched text into
    /// an openable URL; `{}` is replaced with the match.
    Custom {
        name: String,
        url_template: Option<String>,
    },
}

impl MatchKind {
    /// Short tag for status flashes ("yanked URL", "yanked path").
    pub fn label(&self) -> &str {
        match self {
            Self::Url => "URL",
            Self::Path => "path",
            Self::GitSha => "SHA",
            Self::Ipv4 => "IP",
            Self::Custom { name, .. } => name,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Match {
    pub text: String,
    /// The [`MARKS`] printed right after a path, which may be its name's own.
    pub marks: String,
    pub kind: MatchKind,
    /// 1- or 2-letter label ([`assign_labels`]). Lowercase only;
    /// the dispatch layer reads the [`Intent`] from how it is typed.
    pub label: String,
    /// 0-based row in the snapshot (= row in the visible pane) where the
    /// match begins; one that the terminal wrapped goes on below it.
    pub row: usize,
    /// 0-based terminal column where the match begins — the display
    /// width of the line content preceding it, not a byte offset, so a
    /// label over a line with wide/multibyte chars still lands on the
    /// match (the overlay renders at `pane_rect.x + col`).
    pub col: usize,
}

/// Parsed/compiled Quick Select state, held on `App` while the
/// mode is active. The snapshot of visible text isn't retained —
/// we extract matches with their coordinates and let the live pane
/// keep rendering underneath. If the pane scrolls during the mode
/// the labels go stale; the simplest correct behaviour is to close
/// the picker on the next event tick that detects pane growth.
pub struct QuickSelect {
    pub matches: Vec<Match>,
    /// The tab the labels are over, by its id: what is typed goes there.
    pub tab: String,
    /// The first letter of a two-letter label, once typed.
    pub pending_first: Option<char>,
    /// What that first letter asked for, which holds for the second too.
    pub intent: Intent,
}

/// What a label is typed for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Intent {
    /// The label as it is: copy the match.
    #[default]
    Copy,
    /// In capitals: open it.
    Open,
    /// With Ctrl held: type it into the tab.
    Type,
}

/// What a pane shows, as [`scan`] reads it.
#[derive(Debug, Default)]
pub struct Shown {
    pub rows: Vec<String>,
    /// Whether each row goes on in the next with no line end.
    pub wrapped: Vec<bool>,
    pub cols: usize,
    /// The row that matches are ranked by their distance from: the cursor's,
    /// or the bottom one while the program hides it.
    pub from: usize,
}

impl super::Pane {
    /// What this pane shows, read at once.
    pub fn shown(&self) -> Shown {
        self.with_screen(|screen| {
            let (rows, cols) = screen.size();
            let bottom = rows.saturating_sub(1);
            let from = if screen.hide_cursor() {
                bottom
            } else {
                screen.cursor_position().0.min(bottom)
            };
            Shown {
                rows: screen.contents().lines().map(String::from).collect(),
                wrapped: (0..rows).map(|row| screen.row_wrapped(row)).collect(),
                cols: usize::from(cols),
                from: usize::from(from),
            }
        })
    }
}

/// A line of [`Shown`]: rows that the terminal wrapped, put together.
struct Line {
    text: String,
    /// Where each of its rows begins in `text`.
    starts: Vec<usize>,
    /// The first of them.
    row: usize,
}

impl Line {
    /// The row and the column of the byte `at`: the display width of what is
    /// before it in its row, not a count of bytes.
    fn place(&self, at: usize) -> (usize, usize) {
        let nth = self.starts.partition_point(|start| *start <= at) - 1;
        let col = display_width(&self.text[self.starts[nth]..at]);
        (self.row + nth, col)
    }
}

fn lines_of(shown: &Shown) -> Vec<Line> {
    let mut lines: Vec<Line> = Vec::new();
    let mut goes_on = false;
    for (row, text) in shown.rows.iter().enumerate() {
        if !goes_on {
            lines.push(Line {
                text: String::new(),
                starts: Vec::new(),
                row,
            });
        }
        let Some(line) = lines.last_mut() else {
            continue;
        };
        line.starts.push(line.text.len());
        line.text.push_str(text);
        goes_on = shown.wrapped.get(row).is_some_and(|wrapped| *wrapped);
        if goes_on {
            // A row's text ends before its blanks, which part its last word
            // from the next row's first.
            let blanks = shown.cols.saturating_sub(display_width(text));
            line.text.extend(std::iter::repeat_n(' ', blanks));
        }
    }
    lines
}

/// A single user-defined pattern from `.spycrc.toml`. Compiled
/// once at config load; bad regexes are dropped with a warning
/// and don't fail the whole config.
#[derive(Debug, Clone)]
pub struct CustomPattern {
    pub name: String,
    pub regex: Regex,
    pub url_template: Option<String>,
}

/// Built-in URL pattern. `\S+` reaches everything up to whitespace
/// (so `?foo=bar&baz=qux#anchor` is captured); we trim trailing
/// punctuation in `trim_url` before yielding the match because
/// `Look at https://example.com.` shouldn't include the period.
const URL_PATTERN: &str = r"https?://\S+";
/// 7-40 hex chars, word-bounded. 7 is `git --short`'s default;
/// the upper bound rules out 64-hex SHA-256 hashes that aren't
/// SHAs (commonly seen in Cargo.lock checksums).
const GIT_SHA_PATTERN: &str = r"\b[0-9a-f]{7,40}\b";
/// IPv4 — naïve but good enough for picker UX. Doesn't validate
/// that octets are 0-255 (would just refuse 256.256.256.256 etc.,
/// which never appear in real output anyway).
const IPV4_PATTERN: &str = r"\b\d{1,3}(?:\.\d{1,3}){3}\b";
/// Filesystem-ish paths. Conservative: must contain a `/` (no
/// bare filenames) and stop at whitespace, quote, or `>`. Lets
/// `gf`/`gF` keep their dedicated muscle-memory binding while
/// also surfacing paths via the picker.
const PATH_PATTERN: &str = r"[\w./~][\w./~+\-]*/[\w./~+\-]+";

/// The part of `s` that is the URL: up to a `)` or `]` that it didn't
/// open, as `(https://example.com/a)` and `[text](https://example.com)`
/// end in, and without the punctuation at its end, which is almost always
/// the *sentence's*. One that it did open stays, as in Wikipedia's
/// `Rust_(programming_language)`.
pub fn trim_url(s: &str) -> &str {
    let (mut round, mut square) = (0_usize, 0_usize);
    let mut end = s.len();
    for (at, c) in s.char_indices() {
        let opened = match c {
            '(' | ')' => &mut round,
            '[' | ']' => &mut square,
            _ => continue,
        };
        if matches!(c, '(' | '[') {
            *opened += 1;
        } else if *opened > 0 {
            *opened -= 1;
        } else {
            end = at;
            break;
        }
    }
    s[..end].trim_end_matches(['.', ',', ';', ':', '!', '?', '}', '>'])
}

/// Compile every built-in and user-defined regex into one
/// dispatch table. Returns one `(Regex, MatchKind)` per pattern;
/// the caller iterates each line through each regex.
///
/// We deliberately don't use `RegexSet`: it tells us *which*
/// regexes matched but not *where*, and we need the spans to
/// place labels. With the small fixed pattern count, individual
/// `Regex::find_at` is plenty fast (microseconds over a 24×200
/// viewport).
pub fn build_patterns(custom: &[CustomPattern]) -> Vec<(Regex, MatchKind)> {
    let mut out: Vec<(Regex, MatchKind)> = Vec::new();
    // Built-in order matters for overlap resolution: when two
    // regexes match overlapping text on the same line, we keep
    // the earlier pattern. URL first because it's the most
    // common reason to use the picker; path last (broadest, most
    // likely to over-match other things if it ran first).
    if let Ok(r) = Regex::new(URL_PATTERN) {
        out.push((r, MatchKind::Url));
    }
    if let Ok(r) = Regex::new(GIT_SHA_PATTERN) {
        out.push((r, MatchKind::GitSha));
    }
    if let Ok(r) = Regex::new(IPV4_PATTERN) {
        out.push((r, MatchKind::Ipv4));
    }
    for p in custom {
        out.push((
            p.regex.clone(),
            MatchKind::Custom {
                name: p.name.clone(),
                url_template: p.url_template.clone(),
            },
        ));
    }
    if let Ok(r) = Regex::new(PATH_PATTERN) {
        out.push((r, MatchKind::Path));
    }
    out
}

/// Find every match for every pattern in what is `shown`, dropping
/// overlapping matches (earlier pattern wins). Returns matches in
/// scan order — top-to-bottom, left-to-right — with no labels.
pub fn scan(shown: &Shown, patterns: &[(Regex, MatchKind)]) -> Vec<Match> {
    let mut out: Vec<Match> = Vec::new();
    for line in lines_of(shown) {
        // Per-line overlap rejection: track byte ranges already
        // claimed so a path regex can't double up on the URL it
        // already matched.
        let mut claimed: Vec<(usize, usize)> = Vec::new();
        let first = out.len();
        for (regex, kind) in patterns {
            let mut from = 0;
            while let Some(m) = regex.find_at(&line.text, from) {
                let text = if matches!(kind, MatchKind::Url) {
                    trim_url(m.as_str())
                } else {
                    m.as_str()
                };
                let (start, end) = (m.start(), m.start() + text.len());
                if text.is_empty() {
                    let Some(next) = line.text[start..].chars().next() else {
                        break;
                    };
                    from = start + next.len_utf8();
                    continue;
                }
                // What a URL leaves may hold the next one.
                from = end;
                if claimed.iter().any(|&(s, e)| start < e && end > s) {
                    continue;
                }
                claimed.push((start, end));
                let after = &line.text[end..];
                let marks = match kind {
                    MatchKind::Path => after.len() - after.trim_start_matches(MARKS).len(),
                    _ => 0,
                };
                let (row, col) = line.place(start);
                out.push(Match {
                    text: text.to_string(),
                    marks: after[..marks].to_string(),
                    kind: kind.clone(),
                    label: String::new(),
                    row,
                    col,
                });
            }
        }
        // Reading order within the line, so that of two matches as near to
        // the cursor the one read first has the first label.
        out[first..].sort_by_key(|m| (m.row, m.col));
    }
    out
}

/// A label for each of `found`, a text and its distance from the cursor's row:
/// one for each distinct text, by its nearest place, the nearest first. Those
/// have one letter and, past the alphabet, the last letters each begin a family
/// of two, as few as do, so no label begins another. `None` past
/// [`MAX_MATCHES`] texts.
pub fn labels(found: &[(&str, usize)]) -> Vec<Option<String>> {
    let mut nearest: HashMap<&str, usize> = HashMap::new();
    let mut texts: Vec<&str> = Vec::new();
    for &(text, distance) in found {
        nearest
            .entry(text)
            .and_modify(|d| *d = distance.min(*d))
            .or_insert_with(|| {
                texts.push(text);
                distance
            });
    }
    texts.sort_by_key(|text| nearest[text]);

    let letters = ALPHABET.len();
    let families = (texts.len().min(MAX_MATCHES))
        .saturating_sub(letters)
        .div_ceil(letters - 1);
    let (alone, begin) = ALPHABET.split_at(letters - families);
    let one = alone.iter().map(|a| char::from(*a).to_string());
    let two = begin.iter().flat_map(|a| {
        let first = char::from(*a);
        (ALPHABET.iter()).map(move |b| format!("{first}{}", char::from(*b)))
    });
    let given: HashMap<&str, String> = texts.into_iter().zip(one.chain(two)).collect();
    found
        .iter()
        .map(|(text, _)| given.get(text).cloned())
        .collect()
}

/// Give each of `matches` its label, `from` being the row to be near to, and
/// put the nearest first. One that gets none goes.
pub fn assign_labels(matches: &mut Vec<Match>, from: usize) {
    matches.sort_by_key(|m| m.row.abs_diff(from));
    let found: Vec<(&str, usize)> = (matches.iter())
        .map(|m| (m.text.as_str(), m.row.abs_diff(from)))
        .collect();
    let given = labels(&found);
    for (m, label) in matches.iter_mut().zip(given) {
        m.label = label.unwrap_or_default();
    }
    matches.retain(|m| !m.label.is_empty());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn defaults() -> Vec<(Regex, MatchKind)> {
        build_patterns(&[])
    }

    /// What `patterns` find in `lines`, none of them wrapped.
    fn scan(lines: &[String], patterns: &[(Regex, MatchKind)]) -> Vec<Match> {
        let shown = Shown {
            rows: lines.to_vec(),
            ..Shown::default()
        };
        super::scan(&shown, patterns)
    }

    /// `n` texts, each a row farther away than the one before.
    fn far_and_farther(n: usize) -> Vec<(String, usize)> {
        (0..n).map(|i| (i.to_string(), i)).collect()
    }

    fn labels_for(found: &[(String, usize)]) -> Vec<Option<String>> {
        let found: Vec<_> = found.iter().map(|(t, d)| (t.as_str(), *d)).collect();
        labels(&found)
    }

    #[test]
    fn scans_url_path_sha_ip() {
        let lines = vec![
            "see https://example.com/foo?bar=baz for details".to_string(),
            "  edited src/app/mod.rs:5520".to_string(),
            "commit 0691666cafe1234".to_string(),
            "ping 192.168.1.1 ok".to_string(),
        ];
        let pats = defaults();
        let matches = scan(&lines, &pats);
        let kinds: Vec<&MatchKind> = matches.iter().map(|m| &m.kind).collect();
        assert!(kinds.contains(&&MatchKind::Url));
        assert!(kinds.contains(&&MatchKind::Path));
        assert!(kinds.contains(&&MatchKind::GitSha));
        assert!(kinds.contains(&&MatchKind::Ipv4));
    }

    #[test]
    fn url_trailing_period_is_trimmed() {
        let lines = vec!["check https://example.com/foo. okay".to_string()];
        let pats = defaults();
        let matches = scan(&lines, &pats);
        let url = matches
            .iter()
            .find(|m| matches!(m.kind, MatchKind::Url))
            .expect("url match");
        assert_eq!(url.text, "https://example.com/foo");
    }

    #[test]
    fn url_query_string_kept() {
        let lines =
            vec!["see https://example.com/foo?bar=baz&qux=1#anchor for details".to_string()];
        let pats = defaults();
        let matches = scan(&lines, &pats);
        let url = matches
            .iter()
            .find(|m| matches!(m.kind, MatchKind::Url))
            .expect("url match");
        assert_eq!(url.text, "https://example.com/foo?bar=baz&qux=1#anchor");
    }

    #[test]
    fn path_doesnt_double_match_url() {
        // "https://example.com/foo" contains slashes; the path
        // pattern would gladly match `example.com/foo` if we let
        // it. Overlap rejection should prevent that.
        let lines = vec!["https://example.com/foo".to_string()];
        let pats = defaults();
        let matches = scan(&lines, &pats);
        let path_count = matches
            .iter()
            .filter(|m| matches!(m.kind, MatchKind::Path))
            .count();
        assert_eq!(
            path_count, 0,
            "path pattern bled into URL match: {matches:?}"
        );
    }

    #[test]
    fn matches_sorted_in_reading_order() {
        let lines = vec!["first src/a.rs second https://x.com third 192.168.1.1".to_string()];
        let pats = defaults();
        let matches = scan(&lines, &pats);
        let cols: Vec<usize> = matches.iter().map(|m| m.col).collect();
        let mut sorted = cols.clone();
        sorted.sort_unstable();
        assert_eq!(cols, sorted, "matches not in reading order: {matches:?}");
    }

    #[test]
    fn col_is_display_column_not_byte_offset() {
        // "日本 " is 5 columns but 7 bytes. The match must report the
        // column (5) so its label lands on the URL, not 2 cells too far
        // right (the byte-offset bug).
        let lines = vec!["日本 https://example.com".to_string()];
        let matches = scan(&lines, &defaults());
        let url = matches
            .iter()
            .find(|m| matches!(m.kind, MatchKind::Url))
            .expect("url match");
        assert_eq!(url.col, 5, "col should be a display column: {url:?}");
    }

    /// Whatever their number, each text has a label, none begins another, a
    /// nearer one's is never longer, and as many as can be are of one letter.
    #[test]
    fn labels_are_as_short_as_they_can_be_and_none_begins_another() {
        let letters = ALPHABET.len();
        for n in [0, 1, letters, letters + 1, 30, 45, 46, 300, MAX_MATCHES] {
            let given: Vec<String> = labels_for(&far_and_farther(n))
                .into_iter()
                .map(|label| label.expect("a label"))
                .collect();
            for (i, one) in given.iter().enumerate() {
                for other in &given[i + 1..] {
                    assert!(!other.starts_with(one.as_str()), "{n}: {one}, {other}");
                    assert!(!one.starts_with(other.as_str()), "{n}: {one}, {other}");
                }
            }
            assert!(given.is_sorted_by_key(String::len), "{n}: {given:?}");
            let short = given.iter().filter(|label| label.len() == 1).count();
            // One more of one letter would leave too few of two.
            let room = |alone: usize| alone + (letters - alone) * letters;
            assert!(short == n || room(short + 1) < n, "{n}: {short} short");
        }
        let given = labels_for(&far_and_farther(30));
        let short = |label: &&Option<String>| label.as_ref().is_some_and(|l| l.len() == 1);
        assert_eq!(given.iter().filter(short).count(), 22);
    }

    #[test]
    fn a_repeated_text_is_ranked_by_its_nearest_place() {
        let given = labels(&[("far", 9), ("twice", 12), ("near", 2), ("twice", 1)]);
        let given: Vec<_> = given.iter().map(|l| l.as_deref()).collect();
        assert_eq!(given, [Some("c"), Some("a"), Some("b"), Some("a")]);
    }

    /// Past the most there can be, the farthest have none.
    #[test]
    fn the_farthest_past_the_most_have_no_label() {
        let mut found = far_and_farther(MAX_MATCHES + 10);
        found.reverse();
        let given = labels_for(&found);
        assert!(given[..10].iter().all(Option::is_none));
        assert!(given[10..].iter().all(Option::is_some));
    }

    /// A pattern of the user's can match nothing at all, and is gone past.
    #[test]
    fn a_pattern_that_matches_nothing_ends() {
        let custom = [CustomPattern {
            name: "x".into(),
            regex: Regex::new("x*").unwrap(),
            url_template: None,
        }];
        let found = scan(&["é xx é".to_string()], &build_patterns(&custom));
        let texts: Vec<_> = found.iter().map(|m| m.text.as_str()).collect();
        assert_eq!(texts, ["xx"]);
    }

    #[test]
    fn alphabet_excludes_q_jk() {
        // q is the exit key; j/k are reflexive vi motions we want
        // to leave inert during the mode. Verify they aren't in
        // the label alphabet.
        for c in *b"qjk" {
            assert!(
                !ALPHABET.contains(&c),
                "{} is in the label alphabet",
                c as char
            );
        }
    }

    #[test]
    fn custom_pattern_round_trips_kind() {
        let custom = vec![CustomPattern {
            name: "jira".into(),
            regex: Regex::new(r"[A-Z]+-\d+").unwrap(),
            url_template: Some("https://example.atlassian.net/browse/{}".into()),
        }];
        let pats = build_patterns(&custom);
        let lines = vec!["fixed in PROJ-123".to_string()];
        let matches = scan(&lines, &pats);
        let m = matches
            .iter()
            .find(|m| matches!(m.kind, MatchKind::Custom { .. }))
            .expect("custom match");
        assert_eq!(m.text, "PROJ-123");
        if let MatchKind::Custom {
            ref name,
            ref url_template,
        } = m.kind
        {
            assert_eq!(name, "jira");
            assert_eq!(
                url_template.as_deref(),
                Some("https://example.atlassian.net/browse/{}")
            );
        }
    }
}
