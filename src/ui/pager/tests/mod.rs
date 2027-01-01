//! Unit tests for the pager. The visual / block / placement selection cluster
//! lives in the `selection` submodule (split out under the 800-LoC rule); this
//! module holds scroll-math, wrapping, rendering, and markdown-toggle tests
//! plus the helpers shared with `selection` (`sample_view`, `plain_text`).

use super::layout::{line_plain_text, pager_inner_area, visual_rows, wrap_line, wrap_line_capped};
use super::*;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::Span;

mod above;
mod below;
mod diff;
mod fold_search;
mod hidden;
mod hits;
mod outline_cost;
mod panel;
mod scroll_cost;
mod selection;
mod selection_render;
mod shown_part;
mod swapped;
mod tabs;
mod tall_line;

fn plain_text(line: &Line<'_>) -> String {
    line.spans.iter().map(|s| s.content.as_ref()).collect()
}

/// Regression test for the wrap-vs-bottom bug: a file with
/// long lines that wrap to multiple visual rows would lose the
/// trailing logical lines when scrolled to "Bot". Reported on
/// `docs/assets/spyc-logo.svg` (154 logical lines, several wrap to 2
/// rows each, viewport ~40 rows). The user saw "Bot" but lines
/// 151-154 never appeared.
///
/// Cause: `scroll_max` computed the cap from logical line
/// count, ignoring that wrapped lines consume extra visual
/// rows. Fix: when wrap is on and `body_w` is known, walk the
/// lines from the end summing visual rows; the highest scroll
/// value that still includes the last line in the viewport is
/// the true max.
#[test]
fn scroll_max_accounts_for_wrapped_visual_rows() {
    // 5 logical lines; each one is 60 chars wide. With body_w=20
    // each line takes 3 visual rows. Viewport is 6 visual rows
    // (= 2 logical lines fully unwrapped). Without the fix,
    // scroll_max = 5 - 6 = 0 (saturating; "All"); with the fix
    // we should be able to scroll through ~3 logical lines so
    // line 5's content lands in the last visible row.
    let view = PagerView::new_plain("test", vec!["x".repeat(60); 5]);
    view.last_body_w.set(20);
    assert!(
        view.scroll_max(6) >= 3,
        "scroll_max({}) too small — content past visual viewport \
             will be unreachable",
        view.scroll_max(6),
    );
}

/// The render pass computes the multi-column partition once and feeds it to
/// the position indicator via `position_indicator_multi`. That shared-partition
/// path must produce the same label as the original `position_indicator`
/// (which re-partitions internally) for the same view + viewport — the
/// invariant the dedup relies on.
#[test]
fn position_indicator_multi_matches_recomputing_path() {
    // Two columns with a blank line, so the partition isn't a trivial even cut.
    let mut lines: Vec<String> = (0..40).map(|i| format!("line {i}")).collect();
    lines[18] = String::new(); // section break shifts the chunk boundary
    let mut view = PagerView::new_plain("t", lines);
    view.columns = 2;
    let chunks = super::layout::partition_lines_static(&view.lines, 2);
    for (scroll, vh) in [(0usize, 6u16), (3, 6), (8, 6), (100, 6)] {
        view.scroll = scroll;
        assert_eq!(
            view.position_indicator_multi(&chunks, vh),
            view.position_indicator(vh),
            "shared-partition indicator diverged at scroll={scroll} vh={vh}"
        );
    }
}

/// Regression test for the "stuck at bottom" search bug in the
/// help pager (which is multi-column). With `ncols >= 2`, `scroll`
/// is interpreted per-column (each column applies the same offset
/// within its own chunk). `scroll_to_match` used to feed the
/// global line index straight into `self.scroll`, so a match in
/// column 2+ overshot `scroll_max` (= longest-chunk - vh) and got
/// clamped to the bottom — hiding the match. Symptom users hit:
/// `/show` in the help overlay then `n n n n` left the view stuck
/// at the bottom.
#[test]
fn scroll_to_match_translates_to_chunk_local_offset_in_multi_col() {
    // 200 lines, no blank lines so partition_lines_static cuts at
    // exactly idx 100 (blank-line search finds nothing in the
    // window and falls back to the ideal cut). Matches every 50:
    // {0, 50, 100, 150}. col1 chunk = [0, 100), col2 = [100, 200).
    let lines: Vec<String> = (0..200)
        .map(|i| {
            if i % 50 == 0 {
                format!("line {i} show")
            } else {
                format!("line {i}")
            }
        })
        .collect();
    let mut view = PagerView::new_plain("help", lines);
    view.columns = 2;
    let viewport = 24u16;

    view.begin_search();
    for c in "show".chars() {
        view.search_push_char(c);
    }
    assert!(view.commit_search(viewport));

    // After commit: cursor=0 (line 0), scroll=0.
    assert_eq!(view.scroll, 0);

    // n → line 50 in col1 chunk. Chunk-local idx = 50, scroll = 50 - 8 = 42.
    view.search_next(viewport);
    assert_eq!(
        view.scroll, 42,
        "n into mid-col1 should land near the match"
    );

    // n → line 100 (start of col2 chunk). Chunk-local idx = 0, scroll = 0.
    // Pre-fix: target = 100 - 8 = 92, clamped to scroll_max = 100 - 24 = 76 → bottom.
    view.search_next(viewport);
    assert_eq!(
        view.scroll, 0,
        "n onto first col2 match should reset scroll to the top of col2's chunk, \
             not pin to scroll_max"
    );

    // n → line 150 in col2 chunk. Chunk-local idx = 50, scroll = 42.
    // Pre-fix: target = 142, clamped to 76 → "stuck at bottom".
    view.search_next(viewport);
    assert_eq!(
        view.scroll, 42,
        "n onto mid-col2 match should land mid-chunk, not pin to scroll_max"
    );
}

#[test]
fn scroll_max_logical_when_no_wrap_or_no_body_w() {
    let mut view = PagerView::new_plain("test", vec!["x".repeat(60); 10]);
    // wrap off → logical-line behaviour. 10 - 4 = 6 pins the last line to the
    // bottom; +1 reserves a row for the `[EOF]` marker (long-file end signal).
    view.wrap = false;
    assert_eq!(view.scroll_max(4), 7);
    // wrap on but body_w = 0 (e.g. before first render) →
    // fall back to logical-line behaviour so we don't return a
    // bogus value when the wrap-aware path can't compute.
    view.wrap = true;
    view.last_body_w.set(0);
    assert_eq!(view.scroll_max(4), 7);
}

#[test]
fn wrap_short_line_returns_one_piece() {
    let line = Line::from("hello");
    let pieces = wrap_line(&line, 80);
    assert_eq!(pieces.len(), 1);
    assert_eq!(plain_text(&pieces[0]), "hello");
}

#[test]
fn wrap_long_line_hard_breaks() {
    let line = Line::from("aaaaabbbbbcccccddddd");
    let pieces = wrap_line(&line, 5);
    assert_eq!(pieces.len(), 4);
    assert_eq!(plain_text(&pieces[0]), "aaaaa");
    assert_eq!(plain_text(&pieces[1]), "bbbbb");
    assert_eq!(plain_text(&pieces[2]), "ccccc");
    assert_eq!(plain_text(&pieces[3]), "ddddd");
}

#[test]
fn wrap_preserves_styled_spans_across_break() {
    let red = Style::default().fg(ratatui::style::Color::Red);
    let blue = Style::default().fg(ratatui::style::Color::Blue);
    let line = Line::from(vec![
        Span::styled("aaaaa", red),
        Span::styled("BBBBB", blue),
    ]);
    let pieces = wrap_line(&line, 4);
    // 10 chars at width 4 ⇒ 3 visual rows (4+4+2). Spans split
    // across the break preserve their style on each side.
    assert_eq!(pieces.len(), 3);
    assert_eq!(plain_text(&pieces[0]), "aaaa");
    assert_eq!(pieces[0].spans[0].style, red);
    assert_eq!(plain_text(&pieces[1]), "aBBB");
    assert_eq!(pieces[1].spans[0].style, red);
    assert_eq!(pieces[1].spans[1].style, blue);
    assert_eq!(plain_text(&pieces[2]), "BB");
    assert_eq!(pieces[2].spans[0].style, blue);
}

#[test]
fn wrap_handles_wide_chars() {
    // A single CJK char is 2 cols wide; in a 3-col viewport
    // we fit one per row.
    let line = Line::from("漢字漢");
    let pieces = wrap_line(&line, 3);
    assert_eq!(pieces.len(), 3);
    assert_eq!(plain_text(&pieces[0]), "漢");
    assert_eq!(plain_text(&pieces[1]), "字");
    assert_eq!(plain_text(&pieces[2]), "漢");
}

#[test]
fn wrap_zero_width_returns_clone() {
    let line = Line::from("anything");
    let pieces = wrap_line(&line, 0);
    assert_eq!(pieces.len(), 1);
    assert_eq!(plain_text(&pieces[0]), "anything");
}

// Shared fixture for the visual-mode tests (in `selection`) and the
// scroll-to-bottom / mount / inner-area tests below.
fn sample_view() -> PagerView {
    PagerView::new_plain("v", (0..20).map(|i| format!("line {i}")).collect())
}

// ── Scroll to the bottom, the lower-pane mount ──────────────────────────────

#[test]
fn pending_scroll_to_bottom_default_is_false() {
    let view = sample_view();
    assert!(
        !view.pending_scroll_to_bottom.get(),
        "constructors should leave the flag off by default"
    );
}

#[test]
fn scroll_to_bottom_with_viewport_lands_in_bottom_window() {
    // 20 lines, viewport=5: content-pin max 15, +1 for the [EOF] row → 16
    // (last line visible one row up, end marker on the bottom row).
    let mut view = sample_view();
    view.scroll_to_bottom(5);
    assert_eq!(view.scroll, 16);
}

#[test]
fn lower_pane_mount_renders_borderless() {
    // Render-side check (no actual frame): pager_inner_area for
    // LowerPane mount returns the area as-is — and the borderless
    // branch of the render block uses `Block::default()` with no
    // borders. Verify the rect helper still uses the rect as-is.
    let mut view = sample_view();
    view.mount = Mount::LowerPane;
    let slot = Rect::new(0, 21, 100, 19);
    assert_eq!(pager_inner_area(slot, &view), slot);
}

// ── Mount enum & rect dispatch ───────────────────────────────────

#[test]
fn mount_default_is_overlay() {
    let view = sample_view();
    assert_eq!(view.mount, Mount::Overlay);
}

#[test]
fn pager_inner_area_overlay_centers() {
    // 100x40 frame, default Mount::Overlay → centred 90×92 %.
    let view = sample_view();
    let frame = Rect::new(0, 0, 100, 40);
    let inner = pager_inner_area(frame, &view);
    assert!(inner.width < frame.width, "should be narrower than frame");
    assert!(inner.height < frame.height, "should be shorter than frame");
    assert!(inner.x > frame.x, "should be inset from left");
    assert!(inner.y > frame.y, "should be inset from top");
}

#[test]
fn pager_inner_area_overlay_full_width_uses_whole_area() {
    let mut view = sample_view();
    view.full_width = true;
    let frame = Rect::new(0, 0, 100, 40);
    assert_eq!(pager_inner_area(frame, &view), frame);
}

#[test]
fn pager_inner_area_top_pane_uses_area_as_is() {
    let mut view = sample_view();
    view.mount = Mount::TopPane;
    // Caller would pass the top-pane slot rect; pager must
    // honour it verbatim (no extra centring / fit logic).
    let slot = Rect::new(0, 0, 100, 20);
    assert_eq!(pager_inner_area(slot, &view), slot);
}

/// The fit-to-content box (the `L` long listing) sized itself from the LOGICAL
/// line count, so content wider than the body wrapped to several rows each and
/// the overflow was hidden inside an under-sized frame — the reported symptom
/// was a long listing of 3 files showing a clipped, seemingly-garbled table.
/// The height must come from visual rows.
#[test]
fn fit_to_content_height_counts_wrapped_rows_not_lines() {
    // A 160-col terminal ⇒ a 90% box of 144 ⇒ a 142-col body. Long-listing rows
    // run past 200 columns, so each wraps to 2 visual rows.
    let area = Rect::new(0, 0, 160, 60);
    let wide: Vec<String> = (0..4).map(|i| format!("{i}{}", "x".repeat(200))).collect();
    let mut view = PagerView::new_plain("long listing — /tmp", wide);
    view.fit_to_content = true;
    assert!(view.wrap, "the fit-to-content pager wraps");

    let rect = pager_inner_area(area, &view);
    // 4 lines × 2 visual rows + 2 borders + 1 status row.
    assert_eq!(
        rect.height, 11,
        "the box must fit all 8 visual rows, not 4+3=7"
    );

    // Narrow content of the same line count still gets the compact box, so the
    // fix doesn't just inflate every fit-to-content pager.
    let narrow: Vec<String> = (0..4).map(|i| format!("line {i}")).collect();
    let mut view = PagerView::new_plain("summary", narrow);
    view.fit_to_content = true;
    assert_eq!(pager_inner_area(area, &view).height, 7);
}

/// The fit-to-content box counts its rows at the body's width after the time
/// gutter: lines that fit beside the line numbers alone wrap once times show.
#[test]
fn fit_to_content_height_counts_rows_after_the_time_gutter() {
    // A 160-col terminal ⇒ a 144-col box ⇒ 142 columns inside its borders,
    // less 2 for the line numbers: 140, or 134 with the time gutter too.
    let area = Rect::new(0, 0, 160, 60);
    let lines: Vec<String> = (0..4).map(|i| format!("{i}{}", "x".repeat(137))).collect();
    let mut view = PagerView::new_plain("timed", lines);
    view.fit_to_content = true;
    assert_eq!(pager_inner_area(area, &view).height, 7);
    for i in 0..4 {
        view.display_only.set_time(i, "09:00".to_owned());
    }
    // 4 lines × 2 visual rows + 2 borders + 1 status row.
    assert_eq!(pager_inner_area(area, &view).height, 11);
}

/// The fit-to-content box never exceeds the standard 92% height — the whole
/// point of the mode is that a short summary doesn't get a near-full-screen
/// frame, and wrap-aware sizing must not turn wide content into a full screen.
#[test]
fn fit_to_content_height_stays_capped_at_the_centered_height() {
    let area = Rect::new(0, 0, 160, 60);
    let many: Vec<String> = (0..500)
        .map(|i| format!("{i}{}", "x".repeat(400)))
        .collect();
    let mut view = PagerView::new_plain("huge", many);
    view.fit_to_content = true;
    let capped = pager_inner_area(area, &view);
    assert_eq!(
        capped.height,
        60 * 92 / 100,
        "capped at the centered height"
    );
}

#[test]
fn pager_inner_area_top_pane_ignores_full_width_and_fit() {
    // Pane mounts deliberately ignore the overlay sizing
    // flags — the slot's rect already defines the footprint.
    let mut view = sample_view();
    view.mount = Mount::TopPane;
    view.full_width = true;
    view.fit_to_content = true;
    let slot = Rect::new(5, 2, 80, 15);
    assert_eq!(pager_inner_area(slot, &view), slot);
}

#[test]
fn pager_inner_area_lower_pane_uses_area_as_is() {
    let mut view = sample_view();
    view.mount = Mount::LowerPane;
    let slot = Rect::new(0, 21, 100, 19);
    assert_eq!(pager_inner_area(slot, &view), slot);
}

// ── snapshot tests (TestBackend) ──────────────────────────────
//
// Glyph-level snapshots of the pager's four interesting modes:
// ANSI input (colour-tagged source), hex dump styling, line-number
// gutter, and search highlight. We capture symbols only (no
// styling) — same trade-off as `ui::status::tests`. A regression
// that breaks layout, gutter width, search-bar formatting, or
// hex-dump structure will diff visibly.

use crate::ui::theme::Theme;
use ratatui::{Terminal, backend::TestBackend};

fn render_pager_to_string(view: &PagerView, w: u16, h: u16) -> String {
    let backend = TestBackend::new(w, h);
    let mut terminal = Terminal::new(backend).unwrap();
    let theme = Theme::default();
    terminal
        .draw(|f| {
            let area = Rect::new(0, 0, w, h);
            super::render(f, area, view, &theme);
        })
        .unwrap();
    let buf = terminal.backend().buffer().clone();
    let mut out = String::new();
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            out.push_str(buf.cell((x, y)).map_or(" ", |c| c.symbol()));
        }
        out.push('\n');
    }
    // Trim trailing whitespace per line and drop trailing blank
    // lines so the snapshot stays tight.
    out.lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n")
        .trim_end()
        .to_string()
}

#[test]
fn snapshot_pager_hex() {
    use std::io::Write;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bin");
    let mut f = std::fs::File::create(&path).unwrap();
    f.write_all(b"\x7fELF\x02\x01\x01\x00hello, spyc!").unwrap();
    let lines = crate::ui::hex::hex_dump_lines(&path, &Theme::default()).unwrap();
    let mut view = PagerView::new_styled("bin", lines);
    view.full_width = true;
    let out = render_pager_to_string(&view, 80, 6);
    insta::assert_snapshot!(out);
}

#[test]
fn snapshot_pager_line_numbers() {
    // 12 lines so the gutter is at least 2 digits wide, which is
    // the case the renderer has to right-align.
    let lines: Vec<String> = (1..=12).map(|i| format!("line {i}")).collect();
    let mut view = PagerView::new_plain("notes.txt", lines);
    view.full_width = true;
    // show_line_numbers is on by default in new_plain; assert.
    assert!(view.show_line_numbers);
    let out = render_pager_to_string(&view, 40, 14);
    insta::assert_snapshot!(out);
}

#[test]
fn snapshot_pager_search_highlight() {
    let mut view = PagerView::new_plain(
        "search.txt",
        vec![
            "alpha".to_string(),
            "beta needle".to_string(),
            "gamma".to_string(),
            "delta needle".to_string(),
            "epsilon".to_string(),
        ],
    );
    view.full_width = true;
    view.begin_search();
    for c in "needle".chars() {
        view.search_push_char(c);
    }
    // Viewport height matches what we'll render with.
    let committed = view.commit_search(8);
    assert!(committed, "search query should match");
    let out = render_pager_to_string(&view, 50, 8);
    insta::assert_snapshot!(out);
}

// ── yank title header ─────────────────────────────────────────

#[test]
fn title_header_prepended_when_include_true() {
    let view = PagerView::new_plain("!cargo build", vec!["hello".into(), "world".into()]);
    let out = view.with_title_header(view.source_text(), true);
    assert_eq!(out, "# !cargo build\n\nhello\nworld");
}

// ── backward search (`?`) and direction-aware n/N ─────────────

fn hits_at(lines: &[usize]) -> super::hits::Hits {
    let hit = |line: &usize| Hit {
        line: *line,
        bytes: (0, 0),
    };
    lines.iter().map(hit).collect()
}

#[test]
fn select_match_forward_picks_first_at_or_after_anchor() {
    let m = hits_at(&[5, 15, 25]);
    // Anchor below the first match → the first match.
    assert_eq!(m.nearest((0, 0), false), 0);
    // Anchor exactly on a match → that match (stays put).
    assert_eq!(m.nearest((15, 0), false), 1);
    // Anchor between matches → the next one down.
    assert_eq!(m.nearest((16, 0), false), 2);
    // Anchor past the last match → wraps to the first.
    assert_eq!(m.nearest((99, 0), false), 0);
}

#[test]
fn select_match_backward_picks_last_at_or_before_anchor() {
    let m = hits_at(&[5, 15, 25]);
    // Anchor past the last match → the last match.
    assert_eq!(m.nearest((99, 0), true), 2);
    // Anchor exactly on a match → that match.
    assert_eq!(m.nearest((15, 0), true), 1);
    // Anchor between matches → the previous one up.
    assert_eq!(m.nearest((14, 0), true), 0);
    // Anchor above the first match → wraps to the last.
    assert_eq!(m.nearest((0, 0), true), 2);
}

#[test]
fn select_match_single_match_always_lands_on_it() {
    let m = hits_at(&[7]);
    assert_eq!(m.nearest((0, 0), false), 0);
    assert_eq!(m.nearest((100, 0), false), 0);
    assert_eq!(m.nearest((0, 0), true), 0);
    assert_eq!(m.nearest((100, 0), true), 0);
}

/// Matches at lines 5/15/25; a view scrolled into the middle.
fn needle_view() -> PagerView {
    let lines: Vec<String> = (0..30)
        .map(|i| {
            if i % 10 == 5 {
                format!("line {i} needle")
            } else {
                format!("line {i}")
            }
        })
        .collect();
    PagerView::new_plain("t", lines)
}

fn run_search(view: &mut PagerView, backward: bool, viewport: u16) {
    if backward {
        view.begin_search_backward();
    } else {
        view.begin_search();
    }
    for c in "needle".chars() {
        view.search_push_char(c);
    }
    assert!(view.commit_search(viewport));
}

#[test]
fn forward_search_lands_below_current_scroll_not_top_of_file() {
    let mut view = needle_view();
    view.scroll = 20; // below the line-15 match, above line-25
    run_search(&mut view, false, 10);
    // Forward from line 20 finds line 25, NOT line 5 (the old top-of-file jump).
    assert_eq!(view.current_match_line(), Some(25));
}

#[test]
fn backward_search_lands_above_current_scroll() {
    let mut view = needle_view();
    view.scroll = 20;
    run_search(&mut view, true, 10);
    // Backward from line 20 finds line 15.
    assert_eq!(view.current_match_line(), Some(15));
}

#[test]
fn n_repeats_in_direction_shift_n_against_it() {
    let viewport = 10u16;

    // Forward search: n walks down (wraps), N walks up.
    let mut fwd = needle_view();
    fwd.scroll = 0;
    run_search(&mut fwd, false, viewport); // lands on 5
    assert_eq!(fwd.current_match_line(), Some(5));
    fwd.search_repeat(viewport); // n → 15
    assert_eq!(fwd.current_match_line(), Some(15));
    fwd.search_repeat_opposite(viewport); // N → 5
    assert_eq!(fwd.current_match_line(), Some(5));
    fwd.search_repeat_opposite(viewport); // N → wraps up to 25
    assert_eq!(fwd.current_match_line(), Some(25));

    // Backward search: n walks up (wraps), N walks down.
    let mut bwd = needle_view();
    bwd.scroll = 29;
    run_search(&mut bwd, true, viewport); // lands on 25
    assert_eq!(bwd.current_match_line(), Some(25));
    bwd.search_repeat(viewport); // n → 15
    assert_eq!(bwd.current_match_line(), Some(15));
    bwd.search_repeat(viewport); // n → 5
    assert_eq!(bwd.current_match_line(), Some(5));
    bwd.search_repeat(viewport); // n → wraps down to 25
    assert_eq!(bwd.current_match_line(), Some(25));
    bwd.search_repeat_opposite(viewport); // N → 5
    assert_eq!(bwd.current_match_line(), Some(5));
}

#[test]
fn title_header_skipped_when_include_false() {
    let view = PagerView::new_plain("!cargo build", vec!["hello".into()]);
    let out = view.with_title_header(view.source_text(), false);
    assert_eq!(out, "hello");
}

#[test]
fn title_header_skipped_when_title_empty() {
    // Empty title (rare but possible) ⇒ no header even with
    // include_title = true — pasting "# \n\n..." is uglier than
    // pasting just the content.
    let view = PagerView::new_plain("", vec!["hello".into()]);
    let out = view.with_title_header(view.source_text(), true);
    assert_eq!(out, "hello");
}

// ── markdown toggle scroll preservation ───────────────────────

/// Build a markdown-enabled pager: `lines` is the rendered side
/// (10 entries), `alt_lines` is the source side (5 entries).
/// The two sides have intentionally different sizes — that's the
/// whole reason the old "reset to 0" rule existed.
fn md_view() -> PagerView {
    let rendered: Vec<Line<'static>> = (0..10)
        .map(|i| Line::from(format!("rendered{i}")))
        .collect();
    let source: Vec<Line<'static>> = (0..5).map(|i| Line::from(format!("source{i}"))).collect();
    let mut v = PagerView::new_styled("README.md", rendered);
    v.alt_lines = Some(source);
    v
}

#[test]
fn toggle_markdown_first_time_projects_proportionally() {
    let mut v = md_view();
    // 10 rendered lines, currently at line 8 (≈ 89% down).
    v.scroll = 8;
    assert!(v.toggle_markdown());
    // Source side has 5 lines (max scroll = 4). 8/9 * 4 ≈ 3.55 → 3.
    assert_eq!(v.scroll, 3);
}

#[test]
fn toggle_markdown_round_trip_restores_exact_position() {
    let mut v = md_view();
    v.scroll = 7;
    // rendered → source (proportional projection)
    v.toggle_markdown();
    let source_landing = v.scroll;
    // user reads source, scrolls a bit
    v.scroll = 1;
    // source → rendered (must restore the user's *original* 7, not
    // the proportional projection of 1)
    v.toggle_markdown();
    assert_eq!(v.scroll, 7, "rendered side should restore prior position");
    // rendered → source again (must restore the 1 we left at)
    v.toggle_markdown();
    assert_eq!(
        v.scroll, 1,
        "source side should restore the position we left it at"
    );
    // sanity: source_landing wasn't already 1 (otherwise the test
    // would falsely pass even with broken memory).
    assert_ne!(source_landing, 1);
}

#[test]
fn toggle_markdown_clamps_restored_scroll_to_new_bounds() {
    // If the saved value is past the end of the new buffer (can
    // happen if a buffer gets shorter between visits — not common
    // for markdown but the clamp is cheap insurance), we should
    // land at the last valid index, not panic or sit past EOF.
    let mut v = md_view();
    v.saved_alt_scroll = Some(99);
    v.scroll = 0;
    v.toggle_markdown();
    // Source side has 5 lines → max scroll index 4.
    assert_eq!(v.scroll, 4);
}

#[test]
fn toggle_markdown_no_alt_returns_false() {
    let mut v = PagerView::new_plain("plain.txt", vec!["hi".into()]);
    assert!(!v.toggle_markdown());
    assert_eq!(v.scroll, 0);
}

/// A file taller than the viewport can now scroll one row past the last line
/// so the `[EOF]` end marker renders at the true bottom (it used to only show
/// for files that fit the viewport). The last content line stays visible.
#[test]
fn long_file_shows_eof_marker_at_bottom() {
    use ratatui::{Terminal, backend::TestBackend};
    let lines: Vec<String> = (0..100).map(|i| format!("line {i}")).collect();
    let mut view = PagerView::new_plain("long.txt", lines);
    let theme = Theme::default();
    let mut term = Terminal::new(TestBackend::new(40, 20)).unwrap();
    term.draw(|f| render(f, f.area(), &view, &theme)).unwrap(); // sets last_viewport_h
    view.scroll_to_bottom_auto();
    term.draw(|f| render(f, f.area(), &view, &theme)).unwrap();
    let buf = term.backend().buffer().clone();
    let mut text = String::new();
    for y in 0..20 {
        for x in 0..40 {
            text.push_str(buf.cell((x, y)).unwrap().symbol());
        }
        text.push('\n');
    }
    assert!(
        text.contains("[EOF]"),
        "the [EOF] marker renders at the bottom:\n{text}"
    );
    assert!(
        text.contains("line 99"),
        "the last content line stays visible:\n{text}"
    );
}

/// A document whose line count EXACTLY equals the viewport height used to lose
/// the `[EOF]` marker: `scroll_max` gated its end-marker row on `base > 0`, and
/// `base` (= `lines - viewport_h`) is 0 both for a document *shorter* than the
/// viewport (which has a spare row, so the marker renders anyway) and for one
/// that fills it exactly (which has no spare row and could not scroll to make
/// one). Reported on a 136-line file in a 136-row pager viewport.
#[test]
fn exact_fit_file_can_still_reach_the_eof_marker() {
    use ratatui::{Terminal, backend::TestBackend};
    // 20 terminal rows ⇒ a centred 18-row overlay ⇒ a 16-row content viewport.
    let lines: Vec<String> = (0..16).map(|i| format!("line {i}")).collect();
    let mut view = PagerView::new_plain("exact.txt", lines);
    let theme = Theme::default();
    let mut term = Terminal::new(TestBackend::new(40, 20)).unwrap();
    term.draw(|f| render(f, f.area(), &view, &theme)).unwrap();
    assert_eq!(
        usize::from(view.last_viewport_h.get()),
        view.lines.len(),
        "the test's geometry must actually be an exact fit"
    );
    view.scroll_to_bottom_auto();
    term.draw(|f| render(f, f.area(), &view, &theme)).unwrap();
    let buf = term.backend().buffer().clone();
    let mut text = String::new();
    for y in 0..20 {
        for x in 0..40 {
            text.push_str(buf.cell((x, y)).unwrap().symbol());
        }
        text.push('\n');
    }
    assert!(
        text.contains("[EOF]"),
        "an exactly-viewport-height file must still signal its end:\n{text}"
    );
}

/// The end-marker row reservation must not cost an exact-fit document its "All"
/// label: every line IS on screen at scroll 0. "All" therefore asks "is the
/// whole document visible right now?", which the reservation makes a different
/// question from `scroll_max == 0`.
#[test]
fn exact_fit_keeps_the_all_label_until_it_scrolls_to_the_marker() {
    let mut view = PagerView::new_plain("exact.txt", (0..16).map(|i| i.to_string()).collect());
    assert_eq!(
        view.scroll_max(16),
        1,
        "one row reserved for the end marker"
    );
    assert_eq!(view.position_indicator(16), "All");
    view.scroll = 1;
    assert_eq!(
        view.position_indicator(16),
        "Bot",
        "on the marker row the first line is gone — no longer 'All'"
    );

    // A document shorter than the viewport has a spare row already, so it needs
    // no reservation and can't scroll at all.
    let short = PagerView::new_plain("short.txt", (0..10).map(|i| i.to_string()).collect());
    assert_eq!(short.scroll_max(16), 0);
    assert_eq!(short.position_indicator(16), "All");
}

/// The position indicator used to be measured against `inner - 2` (the borders)
/// while the body ALSO gave up a row to the search/status bar — so a
/// search-active pager, and every multi-column one (which always reserves that
/// row), did its scroll math one row too tall and could label the view "All"
/// with a line still off-screen.
#[test]
fn indicator_is_measured_against_the_same_viewport_as_the_body() {
    use ratatui::{Terminal, backend::TestBackend};
    let lines: Vec<String> = (0..16).map(|i| format!("line {i}")).collect();
    let mut view = PagerView::new_plain("jump.txt", lines);
    view.jump_buf = Some("1".into()); // reserves the status row
    let theme = Theme::default();
    let mut term = Terminal::new(TestBackend::new(40, 20)).unwrap();
    term.draw(|f| render(f, f.area(), &view, &theme)).unwrap();
    let buf = term.backend().buffer().clone();
    let mut text = String::new();
    for y in 0..20 {
        for x in 0..40 {
            text.push_str(buf.cell((x, y)).unwrap().symbol());
        }
        text.push('\n');
    }
    assert!(
        !text.contains("line 15"),
        "premise: the status row pushes the last line off-screen at scroll 0:\n{text}"
    );
    assert!(
        !text.contains("All"),
        "the indicator must not claim the whole document is visible:\n{text}"
    );
}

// ---- Scroll math (u16 saturation, wrap-row reachability) -----------

/// `scroll` is a `usize`: a `u16` would stop any pager over 65 535 lines (a
/// big log, a generated file) at line 65 536. The bottom of a 70k-line
/// document is reachable.
#[test]
fn scroll_reaches_beyond_u16_max_lines() {
    let mut view = PagerView::new_plain("big", (0..70_000).map(|i| i.to_string()).collect());
    view.wrap = false;
    view.scroll_to_bottom(10);
    assert!(
        view.scroll > u16::MAX as usize,
        "scroll {} should exceed the old u16 cap of 65535",
        view.scroll
    );
    // logical scroll_max = 70_000 - 10, +1 for the [EOF] end-marker row.
    assert_eq!(view.scroll, 69_991);
}

/// `visual_rows` can't count wrapped rows as `total_width.div_ceil(width)`,
/// which assumes perfect packing. A wide (2-cell) glyph that doesn't fit the
/// last cell of a row is pushed whole to the next row, so the true count is
/// higher. The greedy walk must match `wrap_line`.
#[test]
fn visual_rows_counts_wide_char_greedy_waste() {
    // FULLWIDTH 'A' is 2 cells. 5 of them = 10 cells. div_ceil(10,5)=2, but
    // greedy fits 2 per 5-cell row (1 cell wasted) → 3 rows, matching wrap_line.
    let wide = Line::from("\u{ff21}".repeat(5));
    assert_eq!(visual_rows(&wide, 5, 4), 3);
    assert_eq!(visual_rows(&wide, 5, 4), wrap_line(&wide, 5).len());
    // ASCII packs perfectly: 10 chars at width 5 = 2 rows.
    let ascii = Line::from("x".repeat(10));
    assert_eq!(visual_rows(&ascii, 5, 4), 2);
    // A glyph wider than the whole width is forced onto one row (never zero).
    assert_eq!(visual_rows(&Line::from("\u{ff21}".to_string()), 1, 4), 1);
    // Empty line is one visual row.
    assert_eq!(visual_rows(&Line::from(""), 5, 4), 1);
    // A tab counts as `tab_width` breakable cells: "\t\tx" at width 4, tab=4 →
    // 8 cells of indent + 'x' = 9 cells → 3 rows (matches the expanded render).
    let tabbed = Line::from("\t\tx");
    assert_eq!(visual_rows(&tabbed, 4, 4), 3);
}

/// Finding `ui/pager/selection.rs:281`: the visual-cursor auto-scroll assumed
/// one logical line == one screen row, so under wrap the cursor slid off the
/// bottom without the viewport following. It must count *visual* rows.
#[test]
fn scroll_to_keep_visible_is_wrap_aware() {
    // 5 lines, each 60 wide; body_w=20 → 3 visual rows each. Viewport = 6 rows.
    let mut view = PagerView::new_plain("t", vec!["x".repeat(60); 5]);
    view.wrap = true;
    view.last_body_w.set(20);
    view.enter_visual();
    view.visual_jump_to(4, 6); // jump the cursor to the last line
    // Logical math would leave scroll=0 (line 4 < 0+6) and lines 0,1 (6 rows)
    // would fill the viewport, hiding line 4. Wrap-aware: walk back from 4
    // (3+3=6 fits, +3=9 overflows) → top = line 3, so line 4 sits at the bottom.
    assert_eq!(view.scroll, 3, "viewport must follow the cursor under wrap");
    // With wrap off, the logical math applies: line 4, vh 6 → still visible at 0.
    let mut plain = PagerView::new_plain("t", vec!["x".repeat(60); 5]);
    plain.wrap = false;
    plain.enter_visual();
    plain.visual_jump_to(4, 6);
    assert_eq!(plain.scroll, 0, "no wrap: 5 lines fit in 6 rows, no scroll");
}

/// Finding `ui/pager/render.rs:180`: the render path materialized a logical
/// line's *entire* wrapped expansion every frame even though only the visible
/// rows are painted. `wrap_line_capped` bounds the work to `max_rows`, and the
/// capped prefix must equal the full expansion's prefix (so output is identical).
#[test]
fn wrap_line_capped_bounds_to_visible_rows() {
    let line = Line::from("x".repeat(100)); // 10 rows at width 10
    let full = wrap_line(&line, 10);
    assert_eq!(full.len(), 10);
    let capped = wrap_line_capped(&line, 10, 3);
    assert_eq!(capped.len(), 3, "bounded to the 3 requested rows");
    for i in 0..3 {
        assert_eq!(
            plain_text(&capped[i]),
            plain_text(&full[i]),
            "row {i} differs"
        );
    }
    // max_rows past the real row count is a no-op (full expansion).
    assert_eq!(wrap_line_capped(&line, 10, 999).len(), 10);
}

// ── outline folding ───────────────────────────────────────────────────

/// Viewport for the outline tests. Deliberately SMALLER than the document:
/// `scroll_max` pins `scroll` to 0 whenever the content fits on screen, so a
/// viewport tall enough to show everything makes every scroll assertion below
/// vacuously pass.
const OUTLINE_VIEWPORT: u16 = 3;

/// A rendered-markdown pager over `# One / ## Two / ### Three / ## Four`.
fn outline_view() -> PagerView {
    outline_of("# One\n\nalpha\n\n## Two\n\nbeta\n\n### Three\n\ngamma\n\n## Four\n\ndelta\n")
}

fn outline_of(src: &str) -> PagerView {
    let theme = crate::ui::theme::Theme::default();
    let doc = crate::ui::markdown::render_doc(src, &theme, Some(60));
    let mut v = PagerView::new_styled("doc.md", doc.lines.clone());
    v.markdown_rendered = true;
    v.alt_lines = Some(Vec::new());
    v.md_fold = Some(Box::new(outline::MarkdownFold::new(
        doc.lines,
        doc.headings,
        doc.mermaid_blocks,
        Style::default(),
        src.into(),
        60,
    )));
    v.last_viewport_h.set(OUTLINE_VIEWPORT);
    // `scroll_max` is wrap-aware, so a body width of 0 makes every line wrap
    // into nothing and pins the scroll ceiling at 0. Wide enough here that
    // nothing wraps and the ceiling is the plain line count.
    v.last_body_w.set(60);
    v
}

fn body_lines(v: &PagerView) -> Vec<String> {
    v.lines.iter().map(plain_text).collect()
}

/// `za` collapses the section the viewport is in, and leaves the cursor on the
/// heading it just folded rather than wherever that row moved to.
#[test]
fn toggling_a_fold_hides_the_section_and_keeps_the_heading_in_view() {
    let mut v = outline_view();
    v.scroll = 6; // inside "## Two"'s body ("beta")
    assert!(
        v.toggle_fold(OUTLINE_VIEWPORT),
        "there is an outline to act on"
    );

    let lines = body_lines(&v);
    assert!(
        lines.iter().any(|l| l.starts_with("## Two")),
        "the heading stays: {lines:?}"
    );
    assert!(
        !lines.iter().any(|l| l == "beta" || l == "gamma"),
        "the body and its nested section are hidden: {lines:?}"
    );
    assert!(
        lines.iter().any(|l| l == "## Four"),
        "the next sibling is untouched: {lines:?}"
    );
    assert_eq!(
        plain_text(&v.lines[v.scroll]).split("  ").next(),
        Some("## Two"),
        "the fold anchors on the heading it collapsed"
    );

    // And back.
    assert!(v.toggle_fold(OUTLINE_VIEWPORT));
    assert!(
        body_lines(&v).iter().any(|l| l == "gamma"),
        "unfolding restores the nested section too"
    );
}

/// The bug this design is most exposed to: `scroll` indexes the FOLDED buffer
/// while the outline indexes the unfolded one. A second fold has to translate
/// through `md_kept` first, or it resolves the wrong heading and collapses a
/// section the user was not looking at.
#[test]
fn a_second_fold_resolves_against_the_folded_line_numbering() {
    let mut v = outline_view();
    v.scroll = 6;
    v.toggle_fold(OUTLINE_VIEWPORT); // fold "## Two"

    // "## Four" is now near the top of a much shorter buffer. Put the viewport
    // on it by NAME, so the test says what the user did rather than an index.
    let four = body_lines(&v)
        .iter()
        .position(|l| l == "## Four")
        .expect("## Four is on screen");
    v.scroll = four + 1; // its body, "delta"
    assert!(v.toggle_fold(OUTLINE_VIEWPORT));

    let lines = body_lines(&v);
    assert!(
        lines.iter().any(|l| l.starts_with("## Four")),
        "## Four collapsed: {lines:?}"
    );
    assert!(
        !lines.iter().any(|l| l == "delta"),
        "its body went away: {lines:?}"
    );
    assert!(
        lines.iter().any(|l| l.starts_with("## Two")),
        "the first fold is still folded, not clobbered: {lines:?}"
    );
    assert!(
        lines.iter().any(|l| l == "alpha"),
        "and an unrelated section was NOT collapsed: {lines:?}"
    );
}

/// `zM` then `zR` round-trips to exactly the original buffer.
#[test]
fn fold_all_then_unfold_all_restores_the_document() {
    let mut v = outline_view();
    let original = body_lines(&v);

    assert!(v.fold_all(OUTLINE_VIEWPORT));
    assert!(
        v.lines.len() < original.len(),
        "something actually collapsed"
    );

    assert!(v.unfold_all(OUTLINE_VIEWPORT));
    assert_eq!(body_lines(&v), original, "zR is the exact inverse of zM");
    assert!(v.md_kept.iter().enumerate().all(|(i, &k)| i == k));
}

/// A page that all fits can't scroll its front matter away, so no heading is
/// ever at or above the top. After `zM`, `za` opens the sections on screen one
/// by one, then folds and opens the first.
#[test]
fn a_short_page_with_front_matter_opens_again_after_folding_all() {
    const TALL: u16 = 40;
    let mut v =
        outline_of("---\nname: x\n---\n\n# One\n\nalpha\n\n## Two\n\nbeta\n\n## Three\n\ngamma\n");
    v.last_viewport_h.set(TALL);
    let original = body_lines(&v);
    assert_eq!(v.scroll_max(TALL), 0, "it all fits: {original:?}");

    assert!(v.fold_all(TALL));
    for shown in ["alpha", "beta", "gamma"] {
        assert!(!body_lines(&v).iter().any(|l| l == shown), "{shown}");
        assert!(v.toggle_fold(TALL), "opening the section of {shown}");
        let lines = body_lines(&v);
        assert!(lines.iter().any(|l| l == shown), "{shown}: {lines:?}");
    }
    assert_eq!(body_lines(&v), original);

    assert!(v.toggle_fold(TALL));
    assert!(!body_lines(&v).iter().any(|l| l == "alpha"), "One folds");
    assert!(v.toggle_fold(TALL));
    assert_eq!(body_lines(&v), original, "and opens");
}

/// On such a page `za` takes the section gone to in the outline, not the first.
#[test]
fn on_a_page_that_all_fits_za_takes_the_section_gone_to() {
    const TALL: u16 = 40;
    let mut v = outline_of("---\nname: x\n---\n\n# One\n\nalpha\n\n## Two\n\nbeta\n");
    v.last_viewport_h.set(TALL);
    let original = body_lines(&v);
    v.move_in_outline(1);
    v.move_in_outline(1);
    assert!(v.toggle_fold(TALL));
    let lines = body_lines(&v);
    assert!(lines.iter().any(|l| l == "alpha"), "One stays: {lines:?}");
    assert!(!lines.iter().any(|l| l == "beta"), "Two folds: {lines:?}");
    assert!(v.toggle_fold(TALL));
    assert_eq!(body_lines(&v), original, "and opens");
}

/// With the front matter on top of a longer page, `za` takes a heading on
/// screen, never one below it.
#[test]
fn front_matter_that_fills_the_screen_has_no_section_to_fold() {
    let keys = "key: v\n".repeat(8);
    let mut v = outline_of(&format!("---\n{keys}---\n\n# One\n\nalpha\n"));
    let original = body_lines(&v);
    assert!(!v.toggle_fold(OUTLINE_VIEWPORT), "no heading is on screen");
    assert_eq!(body_lines(&v), original);
}

/// With the top line half scrolled off, its rows above the screen don't count:
/// a heading that is on screen is one `za` takes.
#[test]
fn a_heading_under_a_half_scrolled_line_is_on_screen() {
    // One rendered line, of six rows at ten columns.
    let long = "word ".repeat(11);
    let mut v = outline_of(&format!(
        "{long}\n\n# One\n\nalpha\n\n{}",
        "end\n\n".repeat(9)
    ));
    v.wrap = true;
    v.last_body_w.set(10);
    v.last_viewport_h.set(OUTLINE_VIEWPORT);
    assert!(!v.toggle_fold(OUTLINE_VIEWPORT), "no heading is on screen");
    // To its last row: that, a blank one and the heading are the screen.
    while v.top_place().0 == 0 {
        v.scroll_by(1, OUTLINE_VIEWPORT);
    }
    v.scroll_by(-1, OUTLINE_VIEWPORT);
    let (line, byte) = v.top_place();
    assert!(line == 0 && byte > 0, "half scrolled: {line}, {byte}");
    assert!(v.toggle_fold(OUTLINE_VIEWPORT), "the heading is on screen");
    assert!(!body_lines(&v).iter().any(|l| l == "alpha"), "One folds");
}

/// Below a line taller than the screen, the last section is too short to get
/// to the top row. Its heading, folded by `za` or gone to by `]]`, stays on the
/// screen, with the end of the tall line above it (#2794).
#[test]
fn a_heading_below_a_tall_line_stays_on_screen() {
    const VH: u16 = 5;
    // At ten columns the line takes six rows.
    let long = "word ".repeat(11);
    let heading_shown = |v: &PagerView| {
        let lines = body_lines(v);
        let one = lines.iter().position(|l| l.starts_with("## One"));
        let one = one.expect("the heading is there");
        v.top_place().0 <= one && one < v.first_below(VH)
    };
    let view = |body: &str| {
        let mut v = outline_of(&format!("# Zero\n\n{long}\n\n## One\n\n{body}"));
        v.wrap = true;
        v.last_body_w.set(10);
        v.last_viewport_h.set(VH);
        v
    };

    let mut v = view("a\n\nb\n\nc\n");
    v.scroll = body_lines(&v)
        .iter()
        .position(|l| l == "## One")
        .expect("premise: its heading");
    assert!(heading_shown(&v), "premise: One on the top row");
    assert!(v.toggle_fold(VH));
    assert!(!body_lines(&v).iter().any(|l| l == "a"), "One folds");
    assert!(heading_shown(&v), "za: {:?}", v.top_place());

    let mut v = view("a\n");
    assert!(v.goto_heading(true, VH));
    assert!(heading_shown(&v), "]]: {:?}", v.top_place());
}

/// `[[` / `]]` move between headings and report the ends rather than wrapping —
/// same contract as the wheel over the file list.
#[test]
fn heading_motion_stops_at_the_ends() {
    let mut v = outline_view();
    v.scroll = 0; // on "# One"
    assert!(
        !v.goto_heading(false, OUTLINE_VIEWPORT),
        "already at the first heading"
    );

    for expected in ["## Two", "### Three", "## Four"] {
        assert!(
            v.goto_heading(true, OUTLINE_VIEWPORT),
            "moving to {expected}"
        );
        assert_eq!(plain_text(&v.lines[v.scroll]), expected);
    }
    assert!(
        !v.goto_heading(true, OUTLINE_VIEWPORT),
        "no heading past the last"
    );
    assert!(v.goto_heading(false, OUTLINE_VIEWPORT), "and back up again");
}

/// Every outline verb is inert on a pager with no outline — a plain text file,
/// and a markdown buffer while the `m` toggle is showing the source (whose line
/// numbers don't match the outline's).
#[test]
fn outline_verbs_are_inert_without_a_rendered_outline() {
    let mut plain = PagerView::new_plain("notes.txt", vec!["a".into(), "b".into()]);
    assert!(!plain.has_outline());
    assert!(!plain.toggle_fold(OUTLINE_VIEWPORT));
    assert!(!plain.fold_all(OUTLINE_VIEWPORT));
    assert!(!plain.unfold_all(OUTLINE_VIEWPORT));
    assert!(!plain.goto_heading(true, 20));

    let mut source_side = outline_view();
    source_side.markdown_rendered = false;
    assert!(
        !source_side.has_outline(),
        "the outline indexes the RENDERED lines only"
    );
    assert!(!source_side.toggle_fold(OUTLINE_VIEWPORT));
}

/// A multi-column pager handed a rect past the buffer's edge draws only what
/// fits (#1874): its column rule was written row by row, past the last one.
#[test]
fn a_multi_column_pager_past_the_buffer_edge_draws_only_what_fits() {
    let mut view = PagerView::new_plain("help", (0..40).map(|i| format!("line {i}")).collect());
    view.columns = 2;
    let theme = Theme::default();
    for buffer_h in [0, 2] {
        let mut terminal = Terminal::new(TestBackend::new(40, buffer_h)).unwrap();
        terminal
            .draw(|f| super::render(f, Rect::new(0, 0, 40, 12), &view, &theme))
            .unwrap();
    }
}

/// The top row of a `w` columns wide pager on a file called `name` that isn't
/// all UTF-8, with `flash` beside its title.
fn title_row_of_odd_file(name: &str, w: u16, flash: Option<String>) -> String {
    let mut view = PagerView::new_plain(format!("{name} · not UTF-8"), vec!["caf\u{fffd}".into()]);
    view.not_utf8 = true;
    view.flash = flash;
    let shown = render_pager_to_string(&view, w, 12);
    shown.lines().find(|l| l.contains('┌')).unwrap().to_owned()
}

/// The warning that a copy has marks in it, #2486, is there to its last letter
/// at 80 columns, whatever the file is called.
#[test]
fn the_warning_on_a_copy_with_marks_is_whole_at_80_columns() {
    let mut view = PagerView::new_plain("menu.txt", Vec::new());
    view.not_utf8 = true;
    let long = "a-much-longer-name-than-a-title-row-has-room-for-at-80-columns.txt";
    for name in ["menu.txt", "menu-of-spring-2003.txt", long] {
        for said in [
            "yanked source to clipboard",
            "yanked 120 lines to clipboard",
        ] {
            let flash = view.copied("caf\u{fffd}", said);
            let row = title_row_of_odd_file(name, 80, Some(flash));
            assert!(row.contains("\u{fffd} stands for non-UTF-8 bytes"), "{row}");
        }
    }
}

/// A long name gives way to "not UTF-8" in a narrow window, and keeps its
/// start and its ending. One that fits is left alone.
#[test]
fn a_long_name_leaves_room_for_not_utf8_at_40_columns() {
    let row = title_row_of_odd_file("a-fairly-long-file-name-from-2003.txt", 40, None);
    assert!(row.contains("2003.txt · not UTF-8"), "{row}");
    assert!(row.contains("┌  a-fa"), "{row}");
    let row = title_row_of_odd_file("latin1.txt", 40, None);
    assert!(row.contains("┌  latin1.txt · not UTF-8"), "{row}");
}

/// A flash with no room beside the title takes its place, but for a file that
/// isn't all UTF-8: that one's name is cut, and both are read.
#[test]
fn a_flash_takes_a_long_titles_place_but_not_the_word_not_utf8() {
    let long = "a-much-longer-name-than-a-title-row-has-room-for-at-80-columns.txt";
    let said = "yanked 120 lines to clipboard";
    let mut view = PagerView::new_plain(long, vec!["text".into()]);
    view.flash = Some(said.into());
    let shown = render_pager_to_string(&view, 80, 12);
    let row = shown.lines().find(|l| l.contains('┌')).unwrap();
    assert!(row.contains(said) && !row.contains("a-much"), "{row}");

    let row = title_row_of_odd_file(long, 80, Some(said.into()));
    assert!(row.contains(said) && row.contains("· not UTF-8"), "{row}");
}

/// The position a bordered pager shows after `c` hides its time gutter is
/// measured at the width the text now has, on the same frame (#2292): a view
/// whose text fits once the gutter is gone reads `All`, not `Top`.
#[test]
fn the_position_after_c_is_measured_at_the_new_width() {
    let theme = Theme::default();
    let area = Rect::new(0, 0, 60, 14);
    let footer = |view: &PagerView| {
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
        terminal
            .draw(|f| super::render(f, area, view, &theme))
            .unwrap();
        let buf = terminal.backend().buffer().clone();
        let inner = pager_inner_area(area, view);
        let bottom = inner.y + inner.height - 1;
        (0..area.width)
            .map(|x| buf.cell((x, bottom)).map_or(" ", |c| c.symbol()))
            .collect::<String>()
    };
    let mut view = PagerView::new_plain("transcript", vec!["x".into()]);
    view.show_line_numbers = false;
    view.display_only.set_time(0, "09:00".to_owned());
    footer(&view);
    let timed_w = usize::from(view.last_body_w.get());
    let rows = usize::from(view.last_viewport_h.get());
    // Each line wraps beside the gutter and fits a row without it, so the
    // view overflows with the times and fits without them.
    view.lines = (0..rows - 1)
        .map(|_| Line::from("y".repeat(timed_w + 3)))
        .collect();
    assert!(footer(&view).contains(" Top "), "{}", footer(&view));

    assert!(view.toggle_times());

    let shown = footer(&view);
    assert!(shown.contains(" All "), "{shown}");
}

/// After a list's rows are replaced under a search, `n` goes from the cursor
/// to the nearest match in the search's direction, by the rows as they are
/// now, whether or not the cursor's own row matches. With no match left the
/// search ends.
#[test]
fn a_search_goes_on_over_replaced_lines() {
    let lines = |rows: &[&str]| -> Vec<Line<'static>> {
        rows.iter().map(|r| Line::from((*r).to_owned())).collect()
    };
    let old = ["hit", "miss", "hit", "miss"];
    let new = ["miss", "hit", "miss", "HIT", "hit"];
    for (backward, on, lands) in [
        (false, 1, 3),
        (false, 2, 3),
        (false, 0, 1),
        (true, 3, 1),
        (true, 2, 1),
        (true, 0, 4),
    ] {
        let mut view = PagerView::new_plain("list", old.map(str::to_owned).to_vec());
        view.picker_cursor = Some(0);
        if backward {
            view.begin_search_backward();
        } else {
            view.begin_search();
        }
        "hit".chars().for_each(|c| view.search_push_char(c));
        assert!(view.commit_search(10), "premise");
        view.lines = lines(&new).into();
        view.picker_cursor = Some(on);
        view.find_matches_again();
        view.search_repeat(10);
        assert_eq!(
            view.picker_cursor,
            Some(lands),
            "from {on}, back: {backward}"
        );
        view.lines = lines(&["miss"]).into();
        view.find_matches_again();
        assert!(matches!(view.search, Search::Off));
    }
}

/// In a list to choose from, `n` and `N` go to the next row with a match,
/// however many a row has, and the cursor, not a hit's colour, shows where.
#[test]
fn in_a_picker_n_goes_from_row_to_row() {
    let rows = ["feature-search-sessions", "main", "search"];
    let mut view = PagerView::new_plain("list", rows.map(str::to_owned).to_vec());
    view.picker_cursor = Some(0);
    view.begin_search();
    view.search_push_char('s');
    assert!(view.commit_search(10));
    view.search_repeat(10);
    assert_eq!(view.picker_cursor, Some(2));
    view.search_repeat(10);
    assert_eq!(view.picker_cursor, Some(0));
    view.search_repeat_opposite(10);
    assert_eq!(view.picker_cursor, Some(2));
    let shown = view.hits_shown(2, 0..rows[2].len()).unwrap_or_default();
    assert!(!shown.is_empty() && shown.iter().all(|(_, current)| !current));
}

/// Over replaced lines a list's search goes on from the cursor's row, also
/// where the match in it isn't at its start: `n` goes to the next row.
#[test]
fn a_search_over_replaced_lines_goes_on_from_a_row_with_a_match_inside_it() {
    let rows = ["a hit", "x", "b hit"].map(str::to_owned).to_vec();
    let mut view = PagerView::new_plain("list", rows.clone());
    view.picker_cursor = Some(0);
    view.begin_search();
    "hit".chars().for_each(|c| view.search_push_char(c));
    assert!(view.commit_search(10));
    let again: Vec<Line<'static>> = rows.into_iter().map(Line::from).collect();
    view.lines = again.into();
    view.find_matches_again();
    view.search_repeat(10);
    assert_eq!(view.picker_cursor, Some(2));
}
