//! What a file looks like in a [`PagerView`]: the special-file guards, its
//! markdown and JSON laid out, and the hex dump for binaries. No `App`, so the
//! workers that read a file (`loading`), reload it or open a special one can
//! run it off the main thread.

use std::path::Path;

use ratatui::text::Line;

use super::loading::{Limits, Request, load_whole, opens_on_its_other_side};
use crate::shell;
use crate::state::pager_positions::PagerPositions;
use crate::ui::pager::below::OtherSide;
use crate::ui::pager::panel::Look;
use crate::ui::pager::{PagerView, TabStops, tabs_as_spaces};
use crate::ui::plain_line;
use crate::ui::theme::Theme;

/// A file's tabs reach to the next stop of this many columns.
pub(super) const TAB_STOPS: TabStops = TabStops::Line(8);

/// Read `path` off disk, whole, and build a `PagerView` of it (markdown
/// render / syntax highlight / truncation banner / binary hex-dump), wrapping
/// markdown to `wrap_width` (or the centred-overlay body width when `None`).
/// No `&mut self` — `theme` and `open_as_rendered` are passed in — so the
/// live-reload worker can call it on a detached thread. Returns the error
/// string (instead of flashing) on a read failure; the caller decides where it
/// surfaces. Does NOT restore the per-file scroll position (the `&mut self`
/// wrapper does that, and the reload path preserves its own).
pub(in crate::app) fn build_pager_view(
    path: &Path,
    theme: &Theme,
    open_as_rendered: bool,
    wrap_width: Option<u16>,
) -> Result<PagerView, String> {
    let other_side = opens_on_its_other_side(path, open_as_rendered);
    build_pager_view_on(path, theme, other_side, wrap_width, Look::default())
}

/// Whether `view`, of the file at `path`, is to show the file's other side once
/// it is read again: the side the reader is on, or for one that had no other
/// the side it opens on.
pub(in crate::app) fn side_to_read_again(
    view: &PagerView,
    path: &Path,
    open_as_rendered: bool,
) -> bool {
    if view.alt_lines.is_some() || super::table::is_table_file(view) {
        view.is_on_its_other_side()
    } else {
        opens_on_its_other_side(path, open_as_rendered)
    }
}

/// [`build_pager_view`], opened on the file's other side if `other_side`, its
/// markdown laid out beside an `outline`.
pub(in crate::app) fn build_pager_view_on(
    path: &Path,
    theme: &Theme,
    other_side: bool,
    wrap_width: Option<u16>,
    outline: Look,
) -> Result<PagerView, String> {
    // A file under the state root, as an archive member's staged copy is, is
    // read through the held root (`state::private::member_path`), and the
    // view keeps the name the user knows it by.
    let read = crate::state::private::member_path(path)
        .map_err(|e| format!("{}: {e:#}", path.display()))?;
    refuse_what_blocks(&read)?;
    let mut view = load_whole(&Request {
        path: path.to_path_buf(),
        theme: theme.clone(),
        other_side,
        width: wrap_width.unwrap_or_else(|| {
            let (term_w, _) = crossterm::terminal::size().unwrap_or((80, 24));
            crate::ui::pager::centered_body_width(term_w)
        }),
        outline,
        limits: Limits::current(),
    })?;
    view.outline.look = outline;
    view.position_key = Some(PagerPositions::key(path));
    Ok(view)
}

/// `path` quoted for a `$PAGER` command line: an archive member's staged
/// copy named through the held state root (`state::private::member_path`),
/// or `''` when it fails that check.
pub(super) fn quoted_for_pager(path: &Path) -> String {
    let named = crate::state::private::member_path(path).unwrap_or_default();
    shell::shell_quote(&named.display().to_string())
}

/// Refuse a file whose reading would wait for someone. The reads are
/// byte-capped, so a *readable* streaming device (`/dev/zero`, `/dev/urandom`)
/// or block device samples fine — what we must avoid are the two block hazards:
///   * a FIFO or socket — opening/reading blocks waiting for a writer/peer;
///     detected via `metadata` (a stat, never blocks) and refused.
///   * a terminal (`/dev/stderr` → the tty) — reading blocks waiting for
///     input (the reported "Enter on /dev/stderr locks up"). Opening a char
///     device doesn't block, so open it and check `IsTerminal`; refuse a tty.
///
/// `fs::metadata` follows symlinks, so `/dev/stderr` resolves to the device.
fn refuse_what_blocks(path: &Path) -> Result<(), String> {
    let Ok(md) = std::fs::metadata(path) else {
        return Ok(());
    };
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt as _;
        let ft = md.file_type();
        if ft.is_fifo() || ft.is_socket() {
            return Err(format!("{name}: not a readable file"));
        }
    }
    if !md.is_file()
        && std::fs::File::open(path).is_ok_and(|f| std::io::IsTerminal::is_terminal(&f))
    {
        return Err(format!("{name}: refusing to read a terminal"));
    }
    Ok(())
}

/// `text`'s lines, without colours.
pub(super) fn plain_lines(text: &str) -> Vec<Line<'static>> {
    text.lines().map(|l| plain_line(l.to_string())).collect()
}

/// The JSON file `path` holding `text`, laid out; `None` for another file or
/// one that isn't strict JSON.
pub(super) fn json_laid_out(path: &Path, text: &str) -> Option<String> {
    crate::ui::json::is_json_path(path)
        .then(|| crate::ui::json::pretty_print(text))
        .flatten()
}

/// The markdown `text` rendered for a pager `body_w` columns wide, so wide
/// tables expand instead of wrapping into the 80-col prose budget, beside its
/// `outline` if it has headings.
pub(super) fn markdown_side(text: &str, theme: &Theme, body_w: u16, outline: Look) -> OtherSide {
    // Subtract the projected line-number gutter so a wide table doesn't
    // overflow the right edge of the viewport. The gutter is
    // `ilog10(lines) + 2` cells wide (see `pager::render`), and the RENDERED
    // line count can exceed the source's (soft-break-as-hard-break, table
    // expansion), so 4× the source count is a conservative estimate, which
    // buys ~1 digit of safety on the gutter.
    let source_line_count = text.lines().count().max(1);
    let gutter_w = u16::try_from(source_line_count.saturating_mul(4).ilog10()).unwrap_or(0) + 2;
    let room = body_w.saturating_sub(2);
    let width = room.saturating_sub(gutter_w);
    let beside = outline.width(room).map(|panel| width.saturating_sub(panel));
    // A line that starts with `#` is most likely a heading, and most headings
    // are such a line. A wrong guess is laid out twice.
    let guess = beside.filter(|_| text.lines().any(|line| line.trim_start().starts_with('#')));
    let side = markdown_laid_out(text, theme, guess.unwrap_or(width));
    let headings = side
        .fold
        .as_ref()
        .is_some_and(|fold| !fold.headings.is_empty());
    match beside.filter(|_| headings) {
        should if should == guess => side,
        should => markdown_laid_out(text, theme, should.unwrap_or(width)),
    }
}

/// The markdown `text` rendered `width` columns wide.
pub(super) fn markdown_laid_out(text: &str, theme: &Theme, width: u16) -> OtherSide {
    // The renderer wraps and pads what it lays out, so its copy of the text has
    // spaces for tabs; the source beside it keeps them.
    let spaced = tabs_as_spaces(text, TAB_STOPS);
    let doc = crate::ui::markdown::render_doc(&spaced, theme, Some(width.into()));
    let source = if doc.headings.is_empty() { "" } else { text };
    // The outline rides along with the rendered view: folding rebuilds `lines`
    // from this master copy rather than re-parsing, so it costs one clone here
    // and nothing per keystroke.
    let fold = Box::new(crate::ui::pager::outline::MarkdownFold::new(
        doc.lines.clone(),
        doc.headings,
        doc.mermaid_blocks.clone(),
        ratatui::style::Style::default()
            .fg(theme.status_suffix)
            .add_modifier(ratatui::style::Modifier::DIM),
        source.into(),
        width,
    ));
    OtherSide {
        lines: doc.lines,
        mermaid_blocks: doc.mermaid_blocks,
        fold: Some(fold),
    }
}

/// The view of a binary file called `name`: a hex dump via pretty-hex, styled
/// in the ui layer.
pub(super) fn hex_view(path: &Path, name: &str, theme: &Theme) -> Result<PagerView, String> {
    let lines = crate::ui::hex::hex_dump_lines(path, theme).map_err(|e| format!("hex: {e}"))?;
    Ok(PagerView::new_styled(format!("{name} [hex]"), lines))
}

#[cfg(test)]
mod tests {
    /// A source file with hidden characters in it opens with them in its
    /// lines, highlighted or not, so a copy is the file's own text.
    #[test]
    fn a_files_hidden_characters_are_in_a_copy_of_it() {
        let tmp = tempfile::tempdir().unwrap();
        let text = "let a = 1; // \u{202E}x\u{2066}\nlet b\u{200B} = \"1\r2\";\n";
        for name in ["a.rs", "a.unknown"] {
            let path = tmp.path().join(name);
            std::fs::write(&path, text).unwrap();
            let theme = crate::ui::theme::Theme::default();
            let view = super::build_pager_view(&path, &theme, true, Some(80)).unwrap();
            assert_eq!(view.save_content(), text, "{name}");
        }
    }

    /// The state root swapped for a link after spyc's start checked and held
    /// it, the folder it leads to holding another file at a member's staged
    /// place: the pager shows the checked root's copy.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_staged_member_is_paged_from_the_checked_root_after_a_root_swap() {
        use std::os::unix::fs::DirBuilderExt;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("spyc");
        let mine = tmp.path().join("mine");
        let member = std::path::Path::new("archives/2000000000-abc/notes.txt");
        for (top, text) in [(&root, "the member's own words"), (&mine, "FORGED")] {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(top.join(member).parent().unwrap())
                .unwrap();
            std::fs::write(top.join(member), text).unwrap();
        }
        crate::state::private::settle_root_at(&root).unwrap();
        std::fs::rename(&root, tmp.path().join("moved")).unwrap();
        std::os::unix::fs::symlink(&mine, &root).unwrap();

        let view = crate::state::with_state_root(&root, || {
            super::build_pager_view(
                &root.join(member),
                &crate::ui::theme::Theme::default(),
                false,
                None,
            )
        })
        .expect("the member is paged");
        let shown: String = view
            .lines
            .iter()
            .flat_map(|l| l.spans.iter().map(|s| s.content.to_string()))
            .collect();
        assert!(
            shown.contains("the member's own words") && !shown.contains("FORGED"),
            "the pager read through the link swapped in for the state root: {shown:?}"
        );
        assert_eq!(
            view.source_path.as_deref(),
            Some(root.join(member).as_path()),
            "the view keeps the name the user knows the file by"
        );
    }

    use crate::app::pager_handler::with_limits;
    use crate::app::{App, Effect};
    use crate::ui::pager::PagerView;

    /// `bytes` in a file called `name`, and the pager's view of it.
    fn paged(name: &str, bytes: &[u8]) -> (tempfile::TempDir, std::path::PathBuf, PagerView) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        let theme = crate::ui::theme::Theme::default();
        let view = super::build_pager_view(&path, &theme, false, None)
            .unwrap_or_else(|e| panic!("{name} opens: {e}"));
        (dir, path, view)
    }

    /// Each line of `view` as text.
    fn rows(view: &PagerView) -> Vec<String> {
        let text = |l: &ratatui::text::Line<'_>| l.spans.iter().map(|s| &*s.content).collect();
        view.lines.iter().map(text).collect()
    }

    /// #2486: a small Latin-1 file opens, with a mark for its odd byte, and
    /// the title says why the mark is there.
    #[test]
    fn a_latin_1_file_opens_with_a_mark_for_each_odd_byte() {
        let (_dir, path, view) = paged("latin1.txt", b"caf\xe9\nna\xefve\n");
        assert_eq!(rows(&view), ["caf\u{fffd}", "na\u{fffd}ve"]);
        assert!(view.title.contains("not UTF-8"), "{}", view.title);
        assert_eq!(view.source_path, Some(path), "`v` and `p` get the file");
    }

    /// One bad byte costs a UTF-8 file that byte and nothing else, near its
    /// start or past the 8 KiB the text check reads.
    #[test]
    fn one_bad_byte_leaves_the_rest_of_a_utf8_file_as_it_was() {
        for before in [3, 400] {
            let mut bytes = "déjà vu, encore une fois\n".repeat(before).into_bytes();
            bytes.extend_from_slice(b"bad \xff byte\n");
            bytes.extend_from_slice("après\n".as_bytes());
            let (_dir, _path, view) = paged("log.txt", &bytes);
            let rows = rows(&view);
            assert_eq!(rows.len(), before + 2);
            assert_eq!(rows[0], "déjà vu, encore une fois");
            assert_eq!(rows[before], "bad \u{fffd} byte");
            assert_eq!(rows[before + 1], "après");
            assert!(view.title.contains("not UTF-8"), "{}", view.title);
        }
    }

    /// The same for a file over the pager's limits, which says that it is cut.
    #[test]
    fn a_file_over_the_limits_opens_with_a_bad_byte_in_it() {
        let bytes = [&b"caf\xe9\n"[..], &b"xxxxxxxxx\n".repeat(100)].concat();
        for (most_bytes, most_lines, lines) in [(499, 1000, 51), (5000, 40, 40)] {
            let (_dir, _path, view) =
                with_limits(most_bytes, most_lines, || paged("big.log", &bytes));
            let rows = rows(&view);
            assert_eq!(rows[0], "caf\u{fffd}");
            assert_eq!(rows.len(), lines + 2, "the lines, a gap and why it ends");
            assert_eq!(
                rows[lines - 1],
                if lines == 51 { "xxxx" } else { "xxxxxxxxx" }
            );
            for said in ["truncated", "not UTF-8"] {
                assert!(view.title.contains(said), "{said}: {}", view.title);
            }
            assert!(!view.save_content().contains("truncated"), "no copy has it");
        }
    }

    /// A file exactly as long as the limits is whole.
    #[test]
    fn a_file_that_ends_at_the_limits_is_whole() {
        let bytes = b"one\ntwo\n";
        for (most_bytes, most_lines) in [(8, 100), (100, 2), (8, 2)] {
            let (_dir, _path, view) = with_limits(most_bytes, most_lines, || paged("a.txt", bytes));
            assert_eq!(rows(&view), ["one", "two"]);
            assert_eq!(view.title, "a.txt");
        }
    }

    /// A whole file is shown to its last byte, though that one could be the
    /// start of a character: `é` in Latin-1 starts one of three bytes.
    #[test]
    fn a_latin_1_file_that_ends_in_an_odd_byte_shows_a_mark_for_it() {
        for last in [b"\xe9", b"\xc3", b"\xf0"] {
            let (_dir, _path, view) = paged("latin1.txt", &[b"caf", &last[..]].concat());
            assert_eq!(rows(&view), ["caf\u{fffd}"]);
            assert!(view.title.contains("not UTF-8"), "{}", view.title);
        }
    }

    /// UTF-16 text without an ASCII character in it has no NUL to call it
    /// binary by. Its byte-order mark does, and it opens as other UTF-16 does.
    #[test]
    fn utf16_with_a_byte_order_mark_and_no_nul_opens_as_hex() {
        let text = "\u{feff}漢字仮名交じり文";
        for order in [u16::to_le_bytes, u16::to_be_bytes] {
            let bytes: Vec<u8> = text.encode_utf16().flat_map(order).collect();
            assert!(!bytes.contains(&0));
            let (_dir, _path, view) = paged("notes.txt", &bytes);
            assert_eq!(view.title, "notes.txt [hex]");
        }
    }

    /// JSON and Markdown, which have a view of their own beside the text, say
    /// it too, and in both views.
    #[test]
    fn json_and_markdown_that_are_not_utf8_say_so_in_both_views() {
        for (name, bytes) in [
            ("menu.json", &b"{\"b\":\"caf\xe9\",\"a\":[1,2]}\n"[..]),
            ("menu.md", b"# caf\xe9\n\ntext\n"),
        ] {
            let (_dir, path, _) = paged(name, bytes);
            let theme = crate::ui::theme::Theme::default();
            for rendered in [false, true] {
                let mut view = super::build_pager_view(&path, &theme, rendered, Some(60)).unwrap();
                for _ in 0..2 {
                    assert!(view.title.contains("not UTF-8"), "{}", view.title);
                    let text = view.visible_yank_text(false);
                    assert!(text.contains("caf\u{fffd}"), "{name}: {text}");
                    assert!(view.copied(&text, "yanked").contains("UTF-8"), "{name}");
                    assert!(view.toggle_markdown(), "{name} has two views");
                }
            }
        }
    }

    /// A file that is UTF-8 says nothing, not even when it holds the mark
    /// itself.
    #[test]
    fn a_utf8_file_with_the_mark_in_it_is_still_utf8() {
        let (_dir, _path, view) = paged("notes.txt", "a \u{fffd} of its own\n".as_bytes());
        assert_eq!(view.title, "notes.txt");
    }

    /// What counts as binary: a NUL in the first 8 KiB, as `grep` and git
    /// have it, or a NUL further on in a file that isn't UTF-8 either.
    #[test]
    fn a_file_with_a_nul_and_bad_bytes_is_binary_wherever_the_nul_is() {
        let long = [b'a'; 9000];
        for (bytes, hex) in [
            (b"\xe9\0".to_vec(), true),
            ([&long[..], b"\xe9\0\n"].concat(), true),
            ([&long[..], b"\0\n"].concat(), false),
            ([&long[..], b"\xe9\n"].concat(), false),
        ] {
            let (_dir, _path, view) = paged("blob", &bytes);
            assert_eq!(view.title.contains("[hex]"), hex, "{}", view.title);
        }
    }

    /// Bytes that some readers break a line at: Windows-1252's ellipsis is
    /// NEL's byte, and form feed and a lone CR sit beside it. The pager, a
    /// `:grep` hit, the diff and the blame all call a line by one number.
    #[test]
    fn a_grep_hit_the_diff_and_the_blame_number_the_lines_as_the_pager_does() {
        use crate::git::model::{DiffKind, LineOrigin};
        use crate::git::test_support::run_git;
        let odd = b"one \x85 two\x0c three \xe9\r\nfour\rfive \xa0\n".repeat(10);
        for name in ["odd.txt", "odd.rs"] {
            let committed = [&odd[..], b"old \xe9\n", &odd[..]].concat();
            let (dir, path, _) = paged(name, &committed);
            let root = std::fs::canonicalize(dir.path()).unwrap();
            run_git(&root, &["init", "-q", "--initial-branch=main"]);
            run_git(&root, &["add", "."]);
            run_git(&root, &["commit", "-qm", "odd"]);
            let blame = crate::git::blame::blame(&root, name).expect("a blame");
            let blamed = blame.lines.iter().find(|l| l.text.contains("old"));
            std::fs::write(&path, [&odd[..], b"needle \xe9\n", &odd[..]].concat()).unwrap();

            let theme = crate::ui::theme::Theme::default();
            let view = super::build_pager_view(&path, &theme, false, None).expect("it opens");
            let rows = rows(&view);
            let paged = rows.iter().position(|r| r.contains("needle")).unwrap() + 1;
            assert_eq!(rows.len(), 41, "{name}");

            let lines = crate::fs::grep::Lines::AsFiled;
            let hits = crate::fs::grep::search_to_vec(&root, "needle", lines, 10).unwrap();
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].line, paged as u64, "{name}: grep");
            assert_eq!(hits[0].text, rows[paged - 1], "{name}: grep");
            assert_eq!(
                blamed.expect("a line").lineno as usize,
                paged,
                "{name}: blame"
            );

            let diff = crate::git::diff_model::diff_head_to_worktree(&root, &[]).unwrap();
            let DiffKind::Text(hunks) = &diff.files[0].kind else {
                panic!("{name}: a text diff: {:?}", diff.files[0].kind);
            };
            let at = hunks[0]
                .lines
                .iter()
                .filter(|l| l.origin != LineOrigin::Remove);
            let above = at.take_while(|l| !l.text.contains("needle")).count();
            assert_eq!(hunks[0].new_start as usize + above, paged, "{name}: diff");
        }
    }

    /// What the last of `keys` asks for, pressed in a pager on the file `path`.
    fn pressed(path: &std::path::Path, keys: &str) -> Vec<Effect> {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = App::test_app(path.parent().unwrap().to_path_buf());
        let view = app.build_pager_view_for_file(path, None).expect("it opens");
        app.set_pager(view);
        let press = |k| app.handle_pager_key(KeyEvent::new(KeyCode::Char(k), KeyModifiers::NONE));
        keys.chars().map(press).last().expect("a key")
    }

    /// A copy can't hold the file's odd bytes, so the user hears when it holds
    /// marks: from `y`, `Y` or a selection, and only when there is one in it.
    #[test]
    fn a_yank_says_when_it_holds_marks_and_not_the_files_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("menu.txt");
        let latin1: &[u8] = b"caf\xe9\nplain\n";
        let utf8 = "caf\u{fffd}\nplain\n".as_bytes();
        for (bytes, keys, marks) in [
            (latin1, "y", true),
            (latin1, "Y", true),
            (latin1, "VVy", true),
            (latin1, "VjVy", false),
            (utf8, "y", false),
            (utf8, "VVy", false),
        ] {
            std::fs::write(&path, bytes).unwrap();
            let effects = pressed(&path, keys);
            let [Effect::CopyToPagerClipboard { ok_msg, .. }] = effects.as_slice() else {
                panic!("`{keys}` copies: {effects:?}");
            };
            assert_eq!(ok_msg.contains("UTF-8"), marks, "`{keys}`: {ok_msg}");
            assert_eq!(std::fs::read(&path).unwrap(), bytes);
        }
    }

    /// `v` hands the editor the file itself, never the marked text.
    #[test]
    fn the_editor_gets_the_file_and_not_the_marked_text() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("menu.txt");
        std::fs::write(&path, b"caf\xe9\n").unwrap();
        let asked = format!("{:?}", pressed(&path, "v"));
        assert!(asked.contains("menu.txt"), "{asked}");
        assert_eq!(std::fs::read(&path).unwrap(), b"caf\xe9\n");
    }
}
