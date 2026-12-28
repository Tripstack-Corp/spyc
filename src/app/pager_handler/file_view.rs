//! Reading a file off disk into a [`PagerView`]: the special-file guards, the
//! big-file cap, markdown and JSON alternate views, syntax highlighting, and
//! the hex dump for binaries. A file is laid out in a room (`ui::room`), and is
//! plain text when it takes more. No `App`, so the live-reload and special-file
//! workers can run it off the main thread.

use std::path::Path;
use std::sync::Weak;

use ratatui::text::Line;

use crate::fs::ops::FileText;
use crate::shell;
use crate::ui::pager::{PagerView, TabStops, tabs_as_spaces};
use crate::ui::room::{Room, Stop};

/// A file's tabs reach to the next stop of this many columns.
const TAB_STOPS: TabStops = TabStops::Line(8);

/// Said in the title of a far file longer than what is read of it
/// (`remote::files::MOST`).
const FIRST_PART: &str = " \u{26a0} the first 5 MB";

/// Said in the title of a file whose colours and layout would take too much
/// (`ui::room`).
const PLAIN: &str = " \u{26a0} plain text: too much to lay out";

/// How a view is to look: `wrap` is the body's width, the centred overlay's
/// when `None`.
#[derive(Clone, Copy)]
struct Look<'a> {
    theme: &'a crate::ui::theme::Theme,
    rendered: bool,
    wrap: Option<u16>,
}

/// What a view is built from.
enum Body {
    /// A text file, of so many bytes in all.
    Text(FileText, u64),
    /// A binary file's hex dump.
    Hex(Vec<Line<'static>>),
}

/// Pure load+render half of [`App::build_pager_view_for_file`]: read `path`
/// off disk and build a `PagerView` (markdown render / syntax highlight /
/// big-file truncation banner / binary hex-dump), wrapping markdown to
/// `wrap_width` (or the centred-overlay body width when `None`). No
/// `&mut self` — `theme` and `open_as_rendered` are passed in — so the
/// live-reload worker can call it on a detached thread. Returns the error
/// string (instead of flashing) on a read/decode failure; the caller decides
/// where it surfaces. Does NOT restore the per-file scroll position (the
/// `&mut self` wrapper does that, and the reload path preserves its own).
pub(in crate::app) fn build_pager_view(
    path: &Path,
    theme: &crate::ui::theme::Theme,
    open_as_rendered: bool,
    wrap_width: Option<u16>,
) -> Result<PagerView, String> {
    // A file under the state root, as an archive member's staged copy is, is
    // read through the held root (`state::private::member_path`), and the
    // view keeps the name the user knows it by.
    let read = crate::state::private::member_path(path)
        .map_err(|e| format!("{}: {e:#}", path.display()))?;
    let body = read_body(&read, &name_of(path), theme)?;
    let has_text = matches!(body, Body::Text(..));
    let look = Look {
        theme,
        rendered: open_as_rendered,
        wrap: wrap_width,
    };
    let mut view = view_of(body, path, look, None)?;
    if has_text {
        view.source_path = Some(path.to_path_buf());
    }
    Ok(view)
}

fn name_of(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default();
    name.to_string_lossy().into_owned()
}

/// `path` quoted for a `$PAGER` command line: an archive member's staged
/// copy named through the held state root (`state::private::member_path`),
/// or `''` when it fails that check.
pub(super) fn quoted_for_pager(path: &Path) -> String {
    let named = crate::state::private::member_path(path).unwrap_or_default();
    shell::shell_quote(&named.display().to_string())
}

/// The view of `named`, a file on `host` whose first `bytes` were read, by its
/// host's name. It has no file on this side, not for a moment. It is built for
/// as long as somebody holds `wanted`.
pub(in crate::app) fn build_far_view(
    (host, named): (&str, &Path),
    mut bytes: Vec<u8>,
    more: bool,
    look: &FarLook,
    wanted: &Weak<()>,
) -> anyhow::Result<PagerView> {
    if more {
        bytes.truncate(whole_part(&bytes).len());
    }
    let size = bytes.len() as u64;
    let text = if shell::starts_as_text(&bytes) {
        crate::fs::ops::as_text(bytes, false)
    } else {
        Err(bytes)
    };
    let body = match text {
        Ok(text) => Body::Text(text, size),
        Err(bytes) => Body::Hex(crate::ui::hex::hex_lines(&bytes, more, &look.theme)),
    };
    let near = Look {
        theme: &look.theme,
        rendered: look.rendered,
        wrap: Some(look.wrap),
    };
    let mut view = view_of(body, named, near, Some(wanted)).map_err(anyhow::Error::msg)?;
    let mut title = format!("{host}:{}", named.display());
    // What the builder adds: a hex dump, text that isn't UTF-8 or is plain.
    title.push_str(view.title.strip_prefix(&name_of(named)).unwrap_or_default());
    if more {
        title.push_str(FIRST_PART);
    }
    view.title = title;
    view.saveable = true;
    view.far = Some(host.to_string());
    Ok(view)
}

/// `bytes`, cut off a longer file, up to its last whole line, or in a file of
/// one line up to its last whole character.
fn whole_part(bytes: &[u8]) -> &[u8] {
    if let Some(end) = bytes.iter().rposition(|&b| b == b'\n') {
        return &bytes[..=end];
    }
    match std::str::from_utf8(bytes) {
        Err(e) if e.error_len().is_none() => &bytes[..e.valid_up_to()],
        _ => bytes,
    }
}

/// How a far file's pager is to look, taken where it is asked for.
#[derive(Debug)]
pub(in crate::app) struct FarLook {
    pub theme: crate::ui::theme::Theme,
    pub rendered: bool,
    pub wrap: u16,
}

/// What the file at `path`, called `name`, holds.
fn read_body(path: &Path, name: &str, theme: &crate::ui::theme::Theme) -> Result<Body, String> {
    // Special-file guard, applied BEFORE the text sniff (`looks_like_text`
    // opens + reads the path). The reads further down are already byte-capped
    // (`read_hex_window` / `read_truncated`), so a *readable* streaming device
    // (`/dev/zero`, `/dev/urandom`) or block device samples fine — what we must
    // avoid are the two block hazards:
    //   * a FIFO or socket — opening/reading blocks waiting for a writer/peer;
    //     detected via `metadata` (a stat, never blocks) and refused.
    //   * a terminal (`/dev/stderr` → the tty) — reading blocks waiting for
    //     input (the reported "Enter on /dev/stderr locks up"). Opening a char
    //     device doesn't block, so open it and check `IsTerminal`; refuse a tty.
    // `fs::metadata` follows symlinks, so `/dev/stderr` resolves to the device.
    if let Ok(md) = std::fs::metadata(path) {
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
    }
    if shell::looks_like_text(path) {
        let size = std::fs::metadata(path).map_or(0, |m| m.len());
        // Big files used to OOM us: reading it all + syntect every
        // token = file size × ~50 in pager state. Cap at
        // MAX_PAGER_BYTES; past that, load just MAX_PAGER_LINES of
        // plain text and tell the user how to hand off to $PAGER
        // for the full thing.
        let text = crate::fs::ops::read_text(path, size).map_err(|e| format!("read: {e}"))?;
        if let Some(text) = text {
            return Ok(Body::Text(text, size));
        }
    }
    let lines = crate::ui::hex::hex_dump_lines(path, theme).map_err(|e| format!("hex: {e}"))?;
    Ok(Body::Hex(lines))
}

/// The view of `body`, the file `named`, laid out in a room that is a share of
/// its size (`ui::room`) and for as long as somebody holds `wanted`. One that
/// takes more is shown as plain text, all of it, and its title says so.
fn view_of(
    body: Body,
    named: &Path,
    look: Look<'_>,
    wanted: Option<&Weak<()>>,
) -> Result<PagerView, String> {
    let name = name_of(named);
    let (file, size) = match body {
        Body::Text(file, size) => (file, size),
        Body::Hex(lines) => return Ok(PagerView::new_styled(format!("{name} [hex]"), lines)),
    };
    let mut view = if file.truncated {
        first_lines(&name, &file.text, size, look.theme)
    } else {
        let mut room = Room::for_file(file.text.len());
        if let Some(wanted) = wanted {
            room = room.while_held(wanted);
        }
        match laid_out(&name, named, &file.text, look, &mut room) {
            Ok(view) => view,
            Err(Stop::GivenUp) => return Err("given up".into()),
            Err(Stop::Full) => {
                PagerView::new_styled(format!("{name}{PLAIN}"), plain_lines(&file.text))
            }
        }
    };
    view.tab_stops = Some(TAB_STOPS);
    if file.not_utf8 {
        view.title.push_str(crate::ui::pager::NOT_UTF8);
        view.not_utf8 = true;
    }
    Ok(view)
}

fn plain_lines(text: &str) -> Vec<Line<'static>> {
    text.lines().map(|l| Line::from(l.to_string())).collect()
}

/// `text`, all of the file `named`, in its colours, and for JSON and Markdown
/// laid out too (`m` toggles).
fn laid_out(
    name: &str,
    named: &Path,
    text: &str,
    look: Look<'_>,
    room: &mut Room,
) -> Result<PagerView, Stop> {
    // JSON pretty-print: try parse + canonical re-emit. On a
    // successful parse with output differing from the raw
    // bytes, `lines` holds the pretty version and `alt_lines`
    // holds the raw (`m` toggles). Re-uses the alt-view
    // machinery currently named for markdown (`alt_lines`,
    // `markdown_rendered`) — the name stays markdown-specific even
    // though JSON pretty-print also rides it.
    let pretty = if crate::ui::json::is_json_path(named) {
        crate::ui::json::pretty_print(text, room)?
    } else {
        None
    };
    // Source-side lines: syntect-highlighted if available.
    let coloured = |text: &str, room: &mut Room| -> Result<Vec<Line<'static>>, Stop> {
        let lines = crate::ui::syntax::highlight_in(name, text, room)?;
        Ok(lines.unwrap_or_else(|| plain_lines(text)))
    };
    let source_lines = coloured(text, room)?;
    if let Some(pretty) = pretty.filter(|pretty| pretty != text) {
        // Pretty differs from raw: build a styled view of the
        // pretty bytes, stash the (already-highlighted) raw
        // lines as alt for the `m` toggle.
        let mut v = PagerView::new_styled(name, coloured(&pretty, room)?);
        v.alt_lines = Some(source_lines);
        // `markdown_rendered = true` semantically means
        // "the processed/alt-form is in `lines`". Same
        // interpretation for JSON: pretty is "rendered".
        v.markdown_rendered = true;
        return Ok(v);
    }
    if crate::ui::markdown::is_markdown_path(named) {
        return markdown_view(name, text, source_lines, look, room);
    }
    Ok(PagerView::new_styled(name, source_lines))
}

/// The view of `text`, Markdown whose own lines are `source_lines`.
fn markdown_view(
    name: &str,
    text: &str,
    source_lines: Vec<Line<'static>>,
    look: Look<'_>,
    room: &mut Room,
) -> Result<PagerView, Stop> {
    // Pre-compute both views; `m` toggles. Yank/save
    // always hit the source via `source_text()`. Which
    // view shows first is configurable via
    // `[markdown] open_as_rendered`. Skipped for
    // truncated files since markdown rendering of half a
    // doc looks weird (broken refs, half-closed code
    // fences).
    // Hint the markdown renderer at the actual pager body
    // width so wide tables expand instead of wrapping into
    // the 80-col prose budget. Centred overlay pager
    // claims 90% of the terminal minus block borders;
    // matches the `pager_inner_area` math.
    //
    // Subtract the projected line-number gutter so a wide
    // table doesn't overflow the right edge of the
    // viewport. The gutter is `ilog10(lines) + 2` cells
    // wide (see `pager::render`); we don't yet know the
    // RENDERED line count (it can exceed the source's
    // because of soft-break-as-hard-break + table
    // expansion), so use 4× the source count as a
    // conservative estimate, which buys ~1 digit of
    // safety on the gutter.
    // A caller-supplied `wrap` (the right-split column) wins;
    // otherwise wrap to the centred overlay body width. The
    // terminal-size query is lazy so the off-thread reload path
    // (which always supplies a width) never touches the tty.
    let body_w = look.wrap.unwrap_or_else(|| {
        let (term_w, _) = crossterm::terminal::size().unwrap_or((80, 24));
        crate::ui::pager::centered_body_width(term_w)
    }) as usize;
    let source_line_count = text.lines().count().max(1);
    let gutter_w = (source_line_count.saturating_mul(4)).max(1).ilog10() as usize + 2;
    let pager_w = body_w.saturating_sub(2 + gutter_w);
    // The renderer wraps and pads what it lays out, so its copy of the
    // text has spaces for tabs; the source beside it keeps them.
    let spaced = tabs_as_spaces(text, TAB_STOPS);
    let crate::ui::markdown::MarkdownDoc {
        lines: rendered,
        mermaid_blocks,
        headings,
    } = crate::ui::markdown::render_doc_in(&spaced, look.theme, Some(pager_w), room)?;
    // The outline rides along with the rendered view: folding rebuilds
    // `lines` from this master copy rather than re-parsing, so it costs
    // one clone here and nothing per keystroke.
    let fold = Box::new(crate::ui::pager::outline::MarkdownFold {
        lines: rendered.clone(),
        headings,
        mermaid_blocks: mermaid_blocks.clone(),
        folded: std::collections::BTreeSet::new(),
        marker: ratatui::style::Style::default()
            .fg(look.theme.status_suffix)
            .add_modifier(ratatui::style::Modifier::DIM),
    });
    let (shown, other) = if look.rendered {
        (rendered, source_lines)
    } else {
        // Source first: `lines` holds source, `alt_lines`
        // holds the rendered view, `markdown_rendered`
        // is false. `m` swap is symmetric. The mermaid block
        // ranges index the rendered view, so `visible_mermaid_block`
        // ignores them until the user toggles to rendered.
        (source_lines, rendered)
    };
    let mut v = PagerView::new_styled(name, shown);
    v.alt_lines = Some(other);
    v.markdown_rendered = look.rendered;
    v.mermaid_blocks = mermaid_blocks;
    v.md_fold = Some(fold);
    Ok(v)
}

/// The view of `text`, the first lines of the file `name` of `size` bytes:
/// highlighting them would blow the memory the cut is there to save.
fn first_lines(name: &str, text: &str, size: u64, theme: &crate::ui::theme::Theme) -> PagerView {
    let megabytes = size / (1024 * 1024);
    let title = format!("{name} \u{26a0} truncated · {megabytes} MB");
    let mut v = PagerView::new_styled(title, plain_lines(text));
    // Append a banner row pointing at the escape
    // hatch so the user knows the cap fired and what
    // to do.
    let warn_style = ratatui::style::Style::default()
        .fg(theme.pick)
        .add_modifier(ratatui::style::Modifier::BOLD);
    v.lines.push_back(Line::from(""));
    v.lines.push_back(Line::from(ratatui::text::Span::styled(
        format!(
            "[truncated at {} lines · {megabytes} MB total · press p to open in $PAGER]",
            crate::fs::ops::MAX_PAGER_LINES,
        ),
        warn_style,
    )));
    // Also flash an immediate hint — the banner is at
    // the bottom and the user might not scroll there
    // before wondering what happened to their file.
    v.flash = Some(format!(
        "truncated at {} lines · press p for full file in $PAGER",
        crate::fs::ops::MAX_PAGER_LINES
    ));
    v
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_file_cut_short_ends_at_a_whole_line_or_character() {
        for (cut, whole) in [
            (&b"one\ntwo\nth"[..], &b"one\ntwo\n"[..]),
            (b"caf\xc3", b"caf"),
            (b"caf\xc3\xa9", b"caf\xc3\xa9"),
            (b"\xff\xfe", b"\xff\xfe"),
            (b"", b""),
        ] {
            assert_eq!(super::whole_part(cut), whole);
        }
    }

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

    use crate::app::{App, Effect};
    use crate::fs::ops::{MAX_PAGER_BYTES, MAX_PAGER_LINES};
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

    /// The same for a file over the pager's cap, which is read line by line.
    #[test]
    fn a_file_over_the_cap_opens_with_a_bad_byte_in_it() {
        let mut bytes = b"caf\xe9\n".to_vec();
        bytes.resize(bytes.len() + MAX_PAGER_BYTES as usize, b'x');
        for at in (100..bytes.len()).step_by(100) {
            bytes[at] = b'\n';
        }
        let (_dir, _path, view) = paged("big.log", &bytes);
        assert_eq!(rows(&view)[0], "caf\u{fffd}");
        assert!(view.lines.len() > MAX_PAGER_LINES, "the lines and a banner");
        for said in ["truncated", "not UTF-8"] {
            assert!(view.title.contains(said), "{said}: {}", view.title);
        }
    }

    /// The cap can fall inside a character, after any of its bytes. That
    /// character is left out, and the file isn't called something it isn't.
    #[test]
    fn a_character_the_cap_cuts_in_two_is_no_bad_byte() {
        let cap = MAX_PAGER_BYTES as usize;
        for character in ["é", "€", "😀"] {
            for before in 0..character.len() {
                let mut text = "x".repeat(before);
                text.push_str(&character.repeat(cap / character.len() + 8));
                let (_dir, _path, view) = paged("one-line.txt", text.as_bytes());
                assert!(!view.title.contains("not UTF-8"), "{}", view.title);
                let whole = cap - (cap - before) % character.len();
                assert!(rows(&view)[0] == text[..whole], "{before} and {character}");
            }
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

    /// The byte the cap falls after can look like the start of a character
    /// and be an odd byte: what follows it in the file tells.
    #[test]
    fn an_odd_byte_just_before_the_cap_is_shown_and_told() {
        let cap = MAX_PAGER_BYTES as usize;
        for odd in [0xe9, 0xc3, 0xf0] {
            let mut bytes = vec![b'x'; cap + 64];
            bytes[cap - 1] = odd;
            let (_dir, _path, view) = paged("one-line.txt", &bytes);
            assert!(view.title.contains("not UTF-8"), "{}", view.title);
            assert!(rows(&view)[0].ends_with("x\u{fffd}"));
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

    /// What the rows of `view` take: their text and the spans that hold it.
    fn held(view: &PagerView) -> usize {
        let span = |s: &ratatui::text::Span<'_>| s.content.len() + size_of_val(s);
        let line = |l: &ratatui::text::Line<'_>| l.spans.iter().map(span).sum::<usize>();
        let alt = view.alt_lines.iter().flatten().map(line).sum::<usize>();
        view.lines.iter().map(line).sum::<usize>() + alt
    }

    /// Files made to grow as they are laid out, each of about so many bytes.
    #[allow(clippy::type_complexity)]
    const HOSTILE: [(&str, fn(usize) -> String); 3] = [
        ("bullets.md", |size| "- ".repeat(size / 2)),
        ("list.md", |size| {
            let mut text = "- ".repeat(size / 20);
            text.push_str(&"a ".repeat((size - text.len()) / 2));
            text
        }),
        ("deep.json", |size| {
            let deep = format!("{}{}", "[".repeat(120), "]".repeat(120));
            let rows = vec![deep; size / 241];
            format!("[{}]\n", rows.join(","))
        }),
    ];

    /// A file that would fill the memory once laid out is shown as plain text,
    /// all of it, and its title says so.
    #[test]
    fn a_file_that_grows_too_much_as_it_is_laid_out_is_shown_as_plain_text() {
        let mut wrong = Vec::new();
        for (name, make) in HOSTILE {
            let mut grew = Vec::new();
            for size in [50_000, 100_000, 200_000] {
                let text = make(size);
                let (_dir, path, view) = paged(name, text.as_bytes());
                grew.push(held(&view) / text.len());
                assert_eq!(view.source_path, Some(path));
                // A list isn't too much once its indent is held.
                if name == "deep.json" && !view.title.contains("plain text") {
                    wrong.push(format!("{name}, {size} bytes: {}", view.title));
                }
                if view.title.contains("plain text") {
                    assert!(view.save_content() == text, "{name}: not its own text");
                }
            }
            if grew[2] > 2 * grew[0].max(1) || grew[2] > 110 {
                wrong.push(format!("{name}: {grew:?} times the file"));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// `size` bytes at least of a `package-lock.json`.
    fn package_lock(size: usize) -> String {
        use std::fmt::Write as _;
        let mut text =
            String::from("{\n  \"name\": \"app\",\n  \"lockfileVersion\": 3,\n  \"packages\": {\n");
        for n in 0.. {
            let _ = write!(
                text,
                "    \"node_modules/package-{n}\": {{\n      \"version\": \"4.{n}.1\",\n      \
                 \"resolved\": \"https://registry.npmjs.org/package-{n}/-/package-{n}-4.{n}.1.tgz\",\n      \
                 \"integrity\": \"sha512-{n:086}==\",\n      \"dev\": true,\n      \"dependencies\": {{\n        \
                 \"tslib\": \"^2.{n}.0\"\n      }},\n      \"engines\": {{\n        \"node\": \">=14\"\n      }}\n    }}"
            );
            if text.len() >= size {
                break;
            }
            text.push_str(",\n");
        }
        text.push_str("\n  }\n}\n");
        text
    }

    /// Ordinary files, this repository's largest pages, a lock file as it is
    /// written and on one line, and small numbers, are laid out as ever.
    #[test]
    fn ordinary_files_are_laid_out() {
        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let lock = package_lock(300_000);
        let value: serde_json::Value = serde_json::from_str(&lock).expect("premise: JSON");
        let mut files = vec![
            ("package-lock.json", lock),
            ("minified.json", value.to_string()),
            // The most that ordinary text grows by: a row for each two bytes.
            ("digits.json", format!("[{}1]\n", "1,".repeat(50_000))),
            (
                "table.md",
                format!("|a|b|c|\n|-|-|-|\n{}", "|1|2|3|\n".repeat(40_000)),
            ),
        ];
        for page in ["README.md", "ARCHITECTURE.md", "docs/features/pane.md"] {
            files.push(("page.md", std::fs::read_to_string(repo.join(page)).unwrap()));
        }
        for (name, text) in files {
            let (_dir, _path, view) = paged(name, text.as_bytes());
            assert_eq!(view.title, name);
            let laid_out = view.alt_lines.is_some() || name == "package-lock.json";
            assert!(laid_out, "{name}");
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
