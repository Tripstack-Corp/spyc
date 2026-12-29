//! A text file's diff in pieces: its rows' places are settled by its text and
//! width alone, and each piece can be laid out again once its colours (the
//! syntax's and the changed words') are known, in as many rows as before.
//!
//! [`FileColours`] is what a colouring has come to so far. It is taken further
//! a piece at a time and from the top, since syntect carries its state from
//! line to line, and it outlives a layout: `|` or a resize lays out from it.

use std::ops::Range;

use ratatui::text::Line;

use super::{DiffLayout, DiffOpts, intraline, prepare_file, split, unified_rows};
use crate::config::Intraline;
use crate::git::model::{DiffKind, DiffLine, FileDiff, Hunk, LineOrigin};
use crate::ui::syntax::Highlighter;
use crate::ui::theme::Theme;

/// How many units (diff lines, or side-by-side pairs) a piece has at most.
pub const PIECE_UNITS: usize = 200;

/// All a layout depends on besides the diff itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Look {
    pub theme: Theme,
    pub layout: DiffLayout,
    /// The width side-by-side rows are sized to; no other layout reads it.
    pub width: usize,
    pub opts: DiffOpts,
}

/// One diff line of a file, and where it is.
#[derive(Debug, Clone, Copy)]
pub(super) struct Side {
    hunk: u32,
    /// Its place in the hunk.
    line: u32,
    /// Its place among all the file's diff lines.
    flat: u32,
    /// Its place among its side's lines, which [`SideColours`] goes by.
    pub(super) nth: u32,
    /// Its line number in the file.
    pub(super) no: u32,
    /// The place in the hunk of the line it was changed from or to.
    mate: Option<u32>,
}

impl Side {
    pub(super) fn text(self, hunks: &[Hunk]) -> &str {
        &self.of(hunks).text
    }

    /// Whether it ends its file with no newline.
    pub(super) fn has_no_newline(self, hunks: &[Hunk]) -> bool {
        self.of(hunks).no_newline
    }

    fn of(self, hunks: &[Hunk]) -> &DiffLine {
        &hunks[self.hunk as usize].lines[self.line as usize]
    }
}

/// What is laid out as a whole: a hunk's header, or the rows of one diff line
/// or of one side-by-side pair.
#[derive(Debug, Clone, Copy)]
pub(super) enum Unit {
    Header(u32),
    Context {
        old: Side,
        new: Side,
    },
    /// Side by side, a removed line and the added one beside it, or either
    /// alone; unified, always one alone.
    Change {
        old: Option<Side>,
        new: Option<Side>,
    },
}

/// The units of a file's `hunks`, in the order they are laid out.
///
/// git gives a change region's removes before its adds. They are paired one to
/// one, and only a pair gets its changed words marked.
fn units(hunks: &[Hunk], layout: DiffLayout) -> Vec<Unit> {
    let mut out = Vec::new();
    let (mut flat, mut old_nth, mut new_nth) = (0u32, 0u32, 0u32);
    for (h, hunk) in (0u32..).zip(hunks) {
        out.push(Unit::Header(h));
        let (mut old_no, mut new_no) = (hunk.old_start, hunk.new_start);
        let lines = &hunk.lines;
        let run = |from: usize, origin: LineOrigin| {
            let same = lines[from..].iter().take_while(|l| l.origin == origin);
            same.count()
        };
        let mut side = |at: usize, old: bool, mate: Option<usize>| {
            let (nth, no) = if old {
                (&mut old_nth, &mut old_no)
            } else {
                (&mut new_nth, &mut new_no)
            };
            let side = Side {
                hunk: h,
                line: place(at),
                flat: flat + place(at),
                nth: *nth,
                no: *no,
                mate: mate.map(place),
            };
            *nth += 1;
            *no += 1;
            side
        };
        let mut i = 0;
        while i < lines.len() {
            if lines[i].origin == LineOrigin::Context {
                let (old, new) = (side(i, true, None), side(i, false, None));
                out.push(Unit::Context { old, new });
                i += 1;
                continue;
            }
            let removed = run(i, LineOrigin::Remove);
            let adds = i + removed;
            let added = run(adds, LineOrigin::Add);
            let old_at = |k: usize| (k < removed).then_some(i + k);
            let new_at = |k: usize| (k < added).then_some(adds + k);
            let mut old = |k: usize| old_at(k).map(|at| side(at, true, new_at(k)));
            let olds: Vec<_> = (0..removed.max(added)).map(&mut old).collect();
            let mut new = |k: usize| new_at(k).map(|at| side(at, false, old_at(k)));
            let news: Vec<_> = (0..removed.max(added)).map(&mut new).collect();
            match layout {
                DiffLayout::SideBySide => {
                    let pairs = olds.into_iter().zip(news);
                    out.extend(pairs.map(|(old, new)| Unit::Change { old, new }));
                }
                DiffLayout::Unified => {
                    let alone = |side| Unit::Change {
                        old: side,
                        new: None,
                    };
                    out.extend(olds.into_iter().filter(Option::is_some).map(alone));
                    let alone = |side| Unit::Change {
                        old: None,
                        new: side,
                    };
                    out.extend(news.into_iter().filter(Option::is_some).map(alone));
                }
            }
            i = adds + added;
        }
        flat += place(lines.len());
    }
    out
}

/// A place in a diff, which `MAX_DIFF_LINES` and one more file bound.
fn place(at: usize) -> u32 {
    u32::try_from(at).unwrap_or(u32::MAX)
}

/// One side's syntax colours, from its first line on.
#[derive(Default)]
struct SideColours {
    /// `None` when syntect doesn't know the language, or has failed on a line.
    highlighter: Option<Highlighter>,
    lines: Vec<Line<'static>>,
    /// The next line to colour: its hunk and its place there.
    next: (usize, usize),
}

impl SideColours {
    fn new(file: &FileDiff, hunks: &[Hunk], old: bool) -> Self {
        let first = hunks.iter().flat_map(|h| &h.lines);
        let first = first.filter(|l| on_side(l.origin, old)).map(|l| &*l.text);
        // A shebang names a language too, in the first line that has text.
        let first = first.take(1).find(|text| !text.is_empty());
        Self {
            highlighter: Highlighter::for_file(super::file_name(file), first),
            ..Self::default()
        }
    }

    /// Colour this side's lines before its `upto`th. `false` when syntect
    /// fails on one: the side is then plain, those coloured already too. Also
    /// `false` once `stopped`, which keeps those.
    fn advance(
        &mut self,
        hunks: &[Hunk],
        old: bool,
        upto: usize,
        stopped: &dyn Fn() -> bool,
    ) -> bool {
        let Some(highlighter) = self.highlighter.as_mut() else {
            return true;
        };
        while self.lines.len() < upto {
            let Some(hunk) = hunks.get(self.next.0) else {
                break;
            };
            let Some(line) = hunk.lines.get(self.next.1) else {
                self.next = (self.next.0 + 1, 0);
                continue;
            };
            if stopped() {
                return false;
            }
            self.next.1 += 1;
            if !on_side(line.origin, old) {
                continue;
            }
            let Some(line) = highlighter.line(&line.text) else {
                self.highlighter = None;
                self.lines = Vec::new();
                return false;
            };
            self.lines.push(line);
        }
        true
    }

    /// Whether what is known holds for the side's lines before its `upto`th.
    const fn reaches(&self, upto: usize) -> bool {
        self.highlighter.is_none() || self.lines.len() >= upto
    }
}

const fn on_side(origin: LineOrigin, old: bool) -> bool {
    match origin {
        LineOrigin::Context => true,
        LineOrigin::Remove => old,
        LineOrigin::Add => !old,
    }
}

/// What the colouring of one file has come to.
pub struct FileColours {
    old: SideColours,
    new: SideColours,
    /// By a line's place in the file, the parts of it that changed; `None`
    /// where they aren't known yet.
    changed: Vec<Option<Vec<Range<usize>>>>,
    /// The granularity `changed` was computed at.
    intraline: Intraline,
}

impl FileColours {
    pub fn new(file: &FileDiff, intraline: Intraline) -> Self {
        let hunks = hunks(file);
        Self {
            old: SideColours::new(file, hunks, true),
            new: SideColours::new(file, hunks, false),
            changed: vec![None; hunks.iter().map(|h| h.lines.len()).sum()],
            intraline,
        }
    }

    /// Mark changed words at `intraline`'s granularity from now on.
    pub fn at(&mut self, intraline: Intraline) {
        if self.intraline != intraline {
            self.intraline = intraline;
            self.changed.fill(None);
        }
    }

    /// Find every colour of `file`, whose colours these are.
    pub fn find_all(&mut self, file: &FileDiff) {
        let units = units(hunks(file), DiffLayout::Unified);
        if !self.advance(hunks(file), &units, &|| false) {
            // A side that failed is plain now, which leaves the other.
            self.advance(hunks(file), &units, &|| false);
        }
    }

    /// Find the colours of `units`, and of all before them. `false` when
    /// syntect failed on a side, whose lines are then plain from the first, or
    /// once `stopped`, asked before each line: a piece of long lines takes
    /// seconds.
    fn advance(&mut self, hunks: &[Hunk], units: &[Unit], stopped: &dyn Fn() -> bool) -> bool {
        for &unit in units {
            if stopped() {
                return false;
            }
            if let Unit::Change { old, new } = unit {
                for (side, is_old) in [(old, true), (new, false)] {
                    if let Some(side) = side {
                        self.find_changed(hunks, side, is_old);
                    }
                }
            }
        }
        let (old, new) = reach(units);
        let old = self.old.advance(hunks, true, old, stopped);
        let new = self.new.advance(hunks, false, new, stopped);
        old && new
    }

    fn find_changed(&mut self, hunks: &[Hunk], side: Side, is_old: bool) {
        let Some(mate) = side.mate else { return };
        let at = side.flat as usize;
        if self.changed[at].is_some() {
            return;
        }
        let mate_at = at - side.line as usize + mate as usize;
        let text = side.text(hunks);
        let mate_text = &hunks[side.hunk as usize].lines[mate as usize].text;
        let (old, new) = if is_old {
            intraline::intra_change_ranges(text, mate_text, self.intraline)
        } else {
            intraline::intra_change_ranges(mate_text, text, self.intraline)
        };
        let (own, mates) = if is_old { (old, new) } else { (new, old) };
        self.changed[at] = Some(own);
        self.changed[mate_at] = Some(mates);
    }

    /// Whether every colour of `units` is known.
    fn cover(&self, units: &[Unit]) -> bool {
        let (old, new) = reach(units);
        let marked = |side: Option<Side>| {
            side.is_none_or(|s| s.mate.is_none() || self.changed[s.flat as usize].is_some())
        };
        self.old.reaches(old)
            && self.new.reaches(new)
            && units.iter().all(|unit| match *unit {
                Unit::Change { old, new } => marked(old) && marked(new),
                Unit::Header(_) | Unit::Context { .. } => true,
            })
    }

    /// The syntax's colours for `side`.
    pub(super) fn line(&self, side: Side, is_old: bool) -> Option<&Line<'static>> {
        let colours = if is_old { &self.old } else { &self.new };
        colours.lines.get(side.nth as usize)
    }

    /// The changed parts of `side`'s text.
    pub(super) fn changed(&self, side: Side) -> &[Range<usize>] {
        self.changed[side.flat as usize].as_deref().unwrap_or(&[])
    }
}

/// How many lines of the old side and of the new one `units` reach to.
fn reach(units: &[Unit]) -> (usize, usize) {
    let (mut old_to, mut new_to) = (0, 0);
    for unit in units {
        let (old, new) = match *unit {
            Unit::Header(_) => (None, None),
            Unit::Context { old, new } => (Some(old), Some(new)),
            Unit::Change { old, new } => (old, new),
        };
        old_to = old.map_or(old_to, |s| s.nth as usize + 1);
        new_to = new.map_or(new_to, |s| s.nth as usize + 1);
    }
    (old_to, new_to)
}

fn hunks(file: &FileDiff) -> &[Hunk] {
    match &file.kind {
        DiffKind::Text(hunks) => hunks,
        _ => &[],
    }
}

/// Some of a file's units, and the rows they take.
#[derive(Debug, Clone)]
pub struct Piece {
    units: Range<usize>,
    /// The rows, by their place in the view.
    pub rows: Range<usize>,
    /// Laid out with its colours, so there is nothing more to do.
    pub coloured: bool,
}

/// A file as laid out for one [`Look`].
pub struct FilePlan {
    /// The file's rows, by their place in the view, its header the first.
    pub rows: Range<usize>,
    /// The row of each hunk's header.
    pub hunks: Vec<usize>,
    units: Vec<Unit>,
    /// The width of side-by-side line numbers.
    lnum_w: usize,
    pub pieces: Vec<Piece>,
}

/// Lay `file` out below what `out` holds: each piece in the colours known for
/// all of it, else plain. `None` once it is `stopped`.
pub fn lay_out_file(
    file: &FileDiff,
    colours: Option<&FileColours>,
    look: &Look,
    stopped: impl Fn() -> bool,
    out: &mut Vec<Line<'static>>,
) -> Option<FilePlan> {
    if stopped() {
        return None;
    }
    let first = out.len();
    let mut plan = FilePlan {
        rows: first..first,
        hunks: Vec::new(),
        units: Vec::new(),
        lnum_w: 0,
        pieces: Vec::new(),
    };
    let Some(hunks) = prepare_file(file, &look.theme, out) else {
        plan.rows.end = out.len();
        return Some(plan);
    };
    plan.units = units(hunks, look.layout);
    plan.lnum_w = split::lnum_width(hunks);
    for from in (0..plan.units.len()).step_by(PIECE_UNITS) {
        if stopped() {
            return None;
        }
        let units = from..plan.units.len().min(from + PIECE_UNITS);
        let known = colours.filter(|c| c.cover(&plan.units[units.clone()]));
        let at = out.len();
        for part in from_header_to_header(&plan.units, units.clone()) {
            if matches!(plan.units[part.start], Unit::Header(_)) {
                plan.hunks.push(out.len());
            }
            rows(hunks, &plan, part, known, look, out);
        }
        plan.pieces.push(Piece {
            units,
            rows: at..out.len(),
            coloured: known.is_some(),
        });
    }
    plan.rows.end = out.len();
    Some(plan)
}

/// `piece` of `units`, parted before each hunk's header.
fn from_header_to_header(units: &[Unit], piece: Range<usize>) -> Vec<Range<usize>> {
    let mut parts = Vec::new();
    let mut from = piece.start;
    let of_it = units.iter().enumerate().take(piece.end);
    for (at, unit) in of_it.skip(piece.start + 1) {
        if matches!(unit, Unit::Header(_)) {
            parts.push(from..at);
            from = at;
        }
    }
    parts.push(from..piece.end);
    parts
}

/// The rows of `file`'s piece `at` in its colours, which `colours` is taken as
/// far as. `None` when syntect failed on the way: the file's pieces before
/// this one have colours that no longer stand. Also `None` once `stopped`,
/// with the colours found so far kept.
pub fn colour_piece(
    file: &FileDiff,
    plan: &FilePlan,
    at: usize,
    colours: &mut FileColours,
    look: &Look,
    stopped: &dyn Fn() -> bool,
) -> Option<Vec<Line<'static>>> {
    let units = plan.pieces[at].units.clone();
    if !colours.advance(hunks(file), &plan.units[units.clone()], stopped) {
        return None;
    }
    let mut out = Vec::with_capacity(plan.pieces[at].rows.len());
    rows(hunks(file), plan, units, Some(&*colours), look, &mut out);
    Some(out)
}

fn rows(
    hunks: &[Hunk],
    plan: &FilePlan,
    units: Range<usize>,
    colours: Option<&FileColours>,
    look: &Look,
    out: &mut Vec<Line<'static>>,
) {
    let units = &plan.units[units];
    match look.layout {
        DiffLayout::Unified => unified_rows(hunks, units, colours, &look.theme, out),
        DiffLayout::SideBySide => split::rows(hunks, units, plan.lnum_w, colours, look, out),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::model::FileStatus;
    use crate::ui::diff_render::{highlight_diff, lay_out_diff, render_diff_highlighted};

    fn file(name: &str, hunks: Vec<Hunk>) -> FileDiff {
        FileDiff {
            old_path: Some(name.into()),
            new_path: Some(name.into()),
            status: FileStatus::Modified,
            lang_hint: String::new(),
            kind: DiffKind::Text(hunks),
        }
    }

    /// A hunk with a line for each of `lines`, whose first character is its
    /// origin.
    fn hunk<S: AsRef<str>>(lines: &[S]) -> Hunk {
        let line = |line: &S| DiffLine {
            origin: match line.as_ref().chars().next() {
                Some('+') => LineOrigin::Add,
                Some('-') => LineOrigin::Remove,
                _ => LineOrigin::Context,
            },
            text: line.as_ref()[1..].to_owned(),
            no_newline: false,
        };
        Hunk {
            old_start: 1,
            old_lines: 1,
            new_start: 1,
            new_lines: 1,
            lines: lines.iter().map(line).collect(),
        }
    }

    fn texts(rows: &[Line<'_>]) -> Vec<String> {
        let text = |l: &Line<'_>| l.spans.iter().map(|s| s.content.as_ref()).collect();
        rows.iter().map(text).collect()
    }

    fn looks() -> impl Iterator<Item = Look> {
        let layouts = [
            (DiffLayout::Unified, 80),
            (DiffLayout::SideBySide, 60),
            (DiffLayout::SideBySide, 131),
        ];
        layouts.into_iter().map(|(layout, width)| Look {
            theme: Theme::default(),
            layout,
            width,
            opts: DiffOpts::default(),
        })
    }

    /// Every way a hunk can go: a long one, uneven regions, a comment open
    /// across lines, Windows line breaks, joiners a colour parts from their
    /// letter, wide characters, tabs, and lines with nothing in them.
    fn model() -> crate::git::model::DiffModel {
        let cut = format!("+{}", "more than a cell has room for ".repeat(1_500));
        let long: Vec<String> = (0..PIECE_UNITS * 3)
            .map(|i| {
                let origin = [' ', '-', '-', '+', ' '][i % 5];
                format!("{origin}\tlet v{i} = \"some words that are long enough to wrap\"; // {i}")
            })
            .chain([cut])
            .collect();
        let odd = [
            " /* a comment that",
            "-goes on // \u{200d}\u{200d}",
            "-and ends */ let s = \"می\u{200c}خواهم 日本語日本語日本語日本語日本語日本語\";",
            "+goes on for longer",
            "+and ends */ let s = \"می\u{200c}خواهد 日本語日本語日本語日本語日本語日本\";",
            "+fn f() {} // e\u{301} \u{2764}\u{fe0f} \u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}",
            " // a Windows line\r",
            "-let a = 1; // was\r",
            "+let a = 2; // was\r",
            "-let b = 1; // break\r",
            "+let b = 1; // break",
            " \r",
            " ",
            "-",
            "+ ",
            " ",
        ];
        let mut last = hunk(&[
            "-the last line, once",
            "+the last line, now",
            " and the end",
        ]);
        last.lines
            .iter_mut()
            .for_each(|line| line.no_newline = true);
        crate::git::model::DiffModel {
            files: vec![
                file("long.rs", vec![hunk(&long), hunk(&odd), last]),
                file("odd.rs", vec![hunk(&odd)]),
                file("plain.nothing", vec![hunk(&odd)]),
                file("empty.rs", Vec::new()),
            ],
            truncated: true,
        }
    }

    /// The plain rows and the coloured ones say the same, row for row, so a
    /// piece that lands moves nothing; and coloured piece by piece, in any
    /// order of files, the view is what laying it out whole gives.
    #[test]
    fn pieces_take_the_rows_the_plain_layout_gave_them() {
        let model = model();
        let whole = highlight_diff(&model);
        for look in looks() {
            let mut view = Vec::new();
            let plans = lay_out_diff(&model, &look.theme, &mut view, |_, file, out| {
                lay_out_file(file, None, &look, || false, out)
            })
            .unwrap();
            let plain = texts(&view);
            let mut first = 0;
            for (file, plan) in model.files.iter().zip(&plans).rev() {
                let mut colours = FileColours::new(file, look.opts.intraline);
                for (at, piece) in plan.pieces.iter().enumerate() {
                    assert!(!piece.coloured);
                    let rows =
                        colour_piece(file, plan, at, &mut colours, &look, &|| false).unwrap();
                    assert_eq!(rows.len(), piece.rows.len(), "{look:?}");
                    view.splice(piece.rows.clone(), rows);
                    first += 1;
                }
            }
            assert!(
                first > model.files.len(),
                "premise: the long file is in pieces"
            );
            assert_eq!(texts(&view), plain, "{look:?}");
            let Look {
                theme,
                layout,
                width,
                opts,
            } = &look;
            let at_once = render_diff_highlighted(&model, &whole, theme, *layout, *width, *opts);
            assert_eq!(view, at_once);
        }
    }

    /// Laid out again half way, a file keeps the colours it has, and nothing
    /// is coloured whose colours aren't all known.
    #[test]
    fn a_new_layout_takes_up_the_colours_found_so_far() {
        let model = model();
        let file = &model.files[0];
        let mut looks = looks();
        let look = looks.next().unwrap();
        let mut colours = FileColours::new(file, look.opts.intraline);
        let plan = lay_out_file(file, None, &look, || false, &mut Vec::new()).unwrap();
        assert!(colour_piece(file, &plan, 0, &mut colours, &look, &|| false).is_some());
        for look in std::iter::once(look).chain(looks) {
            let mut rows = Vec::new();
            let plan = lay_out_file(file, Some(&colours), &look, || false, &mut rows).unwrap();
            let coloured: Vec<bool> = plan.pieces.iter().map(|p| p.coloured).collect();
            assert!(!coloured[1..].contains(&true), "{coloured:?}");
            assert!(coloured[0] || look.layout == DiffLayout::SideBySide);
            let again = lay_out_file(file, None, &look, || false, &mut Vec::new()).unwrap();
            assert!(again.pieces.iter().all(|p| !p.coloured));
        }
        let mut word = FileColours::new(file, Intraline::Word);
        word.at(Intraline::Word);
        let by_word = looks_at(Intraline::Word);
        assert!(colour_piece(file, &plan, 0, &mut word, &by_word, &|| false).is_some());
        assert!(word.changed.iter().any(Option::is_some));
        word.at(Intraline::Char);
        assert!(word.changed.iter().all(Option::is_none));
    }

    /// Added lines have no changed words to wait for, but their syntax counts.
    #[test]
    fn a_piece_of_added_lines_waits_for_its_syntax() {
        let added = vec!["+let a = 1;"; PIECE_UNITS * 2];
        let file = file("added.rs", vec![hunk(&added)]);
        let look = looks_at(Intraline::Char);
        let lay_out = |colours: &FileColours| {
            let plan = lay_out_file(&file, Some(colours), &look, || false, &mut Vec::new());
            plan.unwrap()
        };
        let mut colours = FileColours::new(&file, Intraline::Char);
        let plan = lay_out(&colours);
        assert!(colour_piece(&file, &plan, 0, &mut colours, &look, &|| false).is_some());
        let coloured = lay_out(&colours).pieces.into_iter().map(|p| p.coloured);
        assert_eq!(coloured.collect::<Vec<_>>(), [true, false, false]);
    }

    /// A closed view's worker stops at the next line and not at the next piece,
    /// and what it found holds: gone on with, the piece comes out whole.
    #[test]
    fn a_stopped_piece_ends_at_its_next_line() {
        let changed: Vec<String> = (0..PIECE_UNITS)
            .map(|i| format!("{}let v{i} = \"{i}\";", ["-", "+"][i % 2]))
            .collect();
        let file = file("long.rs", vec![hunk(&changed)]);
        let look = looks_at(Intraline::Char);
        let plan = lay_out_file(&file, None, &look, || false, &mut Vec::new()).unwrap();
        let mut colours = FileColours::new(&file, Intraline::Char);
        let asked = std::cell::Cell::new(0);
        // Past the changed words of the piece, which are found first.
        let stopped = || {
            asked.set(asked.get() + 1);
            asked.get() > PIECE_UNITS + 10
        };
        assert!(colour_piece(&file, &plan, 0, &mut colours, &look, &stopped).is_none());
        assert_eq!(
            asked.get(),
            PIECE_UNITS + 12,
            "once more for the other side"
        );
        let found = colours.old.lines.len();
        assert!((1..=10).contains(&found), "{found} lines");
        assert!(colours.old.highlighter.is_some(), "it didn't fail");

        let mut calm = FileColours::new(&file, Intraline::Char);
        let calm = colour_piece(&file, &plan, 0, &mut calm, &look, &|| false);
        let rest = colour_piece(&file, &plan, 0, &mut colours, &look, &|| false);
        assert!(calm.is_some() && rest == calm);
        let at_once = colour_piece(&file, &plan, 0, &mut colours, &look, &|| true);
        assert!(at_once.is_none());
    }

    /// A minified file's one line is text and no more: no colours, no changed
    /// words, and no stop inside it that a closed view would wait for.
    #[test]
    fn a_line_of_thousands_of_words_stays_plain_in_a_diff() {
        let long = |name: &str| format!("let {name} = [1, 2, 3]; ").repeat(1_000);
        let hunk = hunk(&[
            "-let a = 1;".to_owned(),
            format!("-{}", long("a")),
            "+let a = 2;".to_owned(),
            format!("+{}", long("b")),
        ]);
        let file = file("min.js", vec![hunk]);
        let look = looks_at(Intraline::Char);
        let plan = lay_out_file(&file, None, &look, || false, &mut Vec::new()).unwrap();
        let mut colours = FileColours::new(&file, Intraline::Char);
        let rows = colour_piece(&file, &plan, 0, &mut colours, &look, &|| false).unwrap();
        // The hunk's header, then a gutter and the text's spans.
        let spans: Vec<usize> = rows[1..].iter().map(|r| r.spans.len()).collect();
        assert!(
            spans[0] > 3 && spans[2] > 3,
            "a short line has colours: {spans:?}"
        );
        assert_eq!((spans[1], spans[3]), (2, 2));
    }

    fn looks_at(intraline: Intraline) -> Look {
        let mut look = looks().next().unwrap();
        look.opts.intraline = intraline;
        look
    }
}
