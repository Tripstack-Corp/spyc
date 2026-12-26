//! Reading a file off disk into a [`PagerView`]: the special-file guards, the
//! big-file cap, markdown and JSON alternate views, syntax highlighting, and
//! the hex dump for binaries. No `App`, so the live-reload and special-file
//! workers can run it off the main thread.

use std::path::Path;

use crate::shell;
use crate::ui::pager::PagerView;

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
    let mut view = build_view_of(&read, theme, open_as_rendered, wrap_width)?;
    if view.source_path.is_some() {
        view.source_path = Some(path.to_path_buf());
    }
    Ok(view)
}

/// `path` quoted for a `$PAGER` command line: an archive member's staged
/// copy named through the held state root (`state::private::member_path`),
/// or `''` when it fails that check.
pub(super) fn quoted_for_pager(path: &Path) -> String {
    let named = crate::state::private::member_path(path).unwrap_or_default();
    shell::shell_quote(&named.display().to_string())
}

/// [`build_pager_view`] of the file at `path`, read there.
fn build_view_of(
    path: &Path,
    theme: &crate::ui::theme::Theme,
    open_as_rendered: bool,
    wrap_width: Option<u16>,
) -> Result<PagerView, String> {
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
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
        let file_size = std::fs::metadata(path).map_or(0, |m| m.len());
        // Big files used to OOM us: read_to_string + syntect every
        // token = file size × ~50 in pager state. Cap at
        // MAX_PAGER_BYTES; past that, load just MAX_PAGER_LINES of
        // plain text and tell the user how to hand off to $PAGER
        // for the full thing.
        let load_result = if file_size > crate::fs::ops::MAX_PAGER_BYTES {
            crate::fs::ops::read_truncated(path, crate::fs::ops::MAX_PAGER_LINES)
        } else {
            std::fs::read_to_string(path).map(|c| {
                let n = c.lines().count();
                (c, n, false)
            })
        };
        let (content, _line_count, truncated) = match load_result {
            Ok(t) => t,
            Err(e) => {
                return Err(format!("read: {e}"));
            }
        };
        let content = expand_tabs(&content);
        let is_md = crate::ui::markdown::is_markdown_path(path);
        // JSON pretty-print: try parse + canonical re-emit. On a
        // successful parse with output differing from the raw
        // bytes, `lines` holds the pretty version and `alt_lines`
        // holds the raw (`m` toggles). Re-uses the alt-view
        // machinery currently named for markdown (`alt_lines`,
        // `markdown_rendered`) — the name stays markdown-specific even
        // though JSON pretty-print also rides it.
        let json_pretty: Option<String> = if !truncated && crate::ui::json::is_json_path(path) {
            crate::ui::json::pretty_print(&content)
        } else {
            None
        };
        // Source-side lines: syntect-highlighted if available AND
        // we loaded the whole file (highlighting a partial file
        // would still mostly work but blows memory, and the
        // savings is the whole point of truncation).
        let source_lines: Vec<ratatui::text::Line<'static>> = if truncated {
            content
                .lines()
                .map(|l| ratatui::text::Line::from(l.to_string()))
                .collect()
        } else {
            crate::ui::syntax::highlight_to_lines(&name, &content).unwrap_or_else(|| {
                content
                    .lines()
                    .map(|l| ratatui::text::Line::from(l.to_string()))
                    .collect()
            })
        };
        let mut view = if let Some(pretty) = json_pretty {
            // Pretty differs from raw: build a styled view of the
            // pretty bytes, stash the (already-highlighted) raw
            // lines as alt for the `m` toggle.
            let pretty_lines: Vec<ratatui::text::Line<'static>> =
                crate::ui::syntax::highlight_to_lines(&name, &pretty).unwrap_or_else(|| {
                    pretty
                        .lines()
                        .map(|l| ratatui::text::Line::from(l.to_string()))
                        .collect()
                });
            let mut v = PagerView::new_styled(name.clone(), pretty_lines);
            if pretty != content {
                v.alt_lines = Some(source_lines);
                // `markdown_rendered = true` semantically means
                // "the processed/alt-form is in `lines`". Same
                // interpretation for JSON: pretty is "rendered".
                v.markdown_rendered = true;
            }
            v
        } else if is_md && !truncated {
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
            // A caller-supplied `wrap_width` (the right-split column) wins;
            // otherwise wrap to the centred overlay body width. The
            // terminal-size query is lazy so the off-thread reload path
            // (which always supplies a width) never touches the tty.
            let body_w = wrap_width.unwrap_or_else(|| {
                let (term_w, _) = crossterm::terminal::size().unwrap_or((80, 24));
                crate::ui::pager::centered_body_width(term_w)
            }) as usize;
            let source_line_count = content.lines().count().max(1);
            let gutter_w = (source_line_count.saturating_mul(4)).max(1).ilog10() as usize + 2;
            let pager_w = body_w.saturating_sub(2 + gutter_w);
            let doc = crate::ui::markdown::render_doc(&content, theme, Some(pager_w));
            let crate::ui::markdown::MarkdownDoc {
                lines: rendered,
                mermaid_blocks,
                headings,
            } = doc;
            // The outline rides along with the rendered view: folding rebuilds
            // `lines` from this master copy rather than re-parsing, so it costs
            // one clone here and nothing per keystroke.
            let fold = Box::new(crate::ui::pager::outline::MarkdownFold {
                lines: rendered.clone(),
                headings,
                mermaid_blocks: mermaid_blocks.clone(),
                folded: std::collections::BTreeSet::new(),
                marker: ratatui::style::Style::default()
                    .fg(theme.status_suffix)
                    .add_modifier(ratatui::style::Modifier::DIM),
            });
            if open_as_rendered {
                let mut v = PagerView::new_styled(name, rendered);
                v.alt_lines = Some(source_lines);
                v.markdown_rendered = true;
                v.mermaid_blocks = mermaid_blocks;
                v.md_fold = Some(fold);
                v
            } else {
                // Source first: `lines` holds source, `alt_lines`
                // holds the rendered view, `markdown_rendered`
                // is false. `m` swap is symmetric. The mermaid block
                // ranges index the rendered view, so `visible_mermaid_block`
                // ignores them until the user toggles to rendered.
                let mut v = PagerView::new_styled(name, source_lines);
                v.alt_lines = Some(rendered);
                v.markdown_rendered = false;
                v.mermaid_blocks = mermaid_blocks;
                v.md_fold = Some(fold);
                v
            }
        } else {
            let display_name = if truncated {
                format!(
                    "{name} \u{26a0} truncated · {} MB",
                    file_size / (1024 * 1024)
                )
            } else {
                name
            };
            let mut v = PagerView::new_styled(display_name, source_lines);
            if truncated {
                // Append a banner row pointing at the escape
                // hatch so the user knows the cap fired and what
                // to do.
                let warn_style = ratatui::style::Style::default()
                    .fg(theme.pick)
                    .add_modifier(ratatui::style::Modifier::BOLD);
                v.lines.push(ratatui::text::Line::from(""));
                v.lines
                    .push(ratatui::text::Line::from(ratatui::text::Span::styled(
                        format!(
                            "[truncated at {} lines · {} MB total · press p to open in $PAGER]",
                            crate::fs::ops::MAX_PAGER_LINES,
                            file_size / (1024 * 1024)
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
            }
            v
        };
        view.source_path = Some(path.to_path_buf());
        Ok(view)
    } else {
        // Binary file: hex dump via pretty-hex (styled in the ui layer).
        match crate::ui::hex::hex_dump_lines(path, theme) {
            Ok(lines) => {
                let mut view = PagerView::new_plain(format!("{name} [hex]"), Vec::new());
                view.lines = lines;
                Ok(view)
            }
            Err(e) => Err(format!("hex: {e}")),
        }
    }
}

/// Expand tab characters to spaces at 8-column tab stops (the pager renders
/// with a fixed tab width). Sole caller is `build_pager_view`.
fn expand_tabs(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut col = 0usize;
    for ch in s.chars() {
        if ch == '\t' {
            let spaces = 8 - (col % 8);
            for _ in 0..spaces {
                out.push(' ');
            }
            col += spaces;
        } else if ch == '\n' {
            out.push(ch);
            col = 0;
        } else {
            out.push(ch);
            col += 1;
        }
    }
    out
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
}
