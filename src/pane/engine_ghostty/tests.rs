//! Tests relocated from `engine_ghostty/mod.rs` to keep the engine itself under
//! the 800-line guideline. They reach the engine's private internals -- the raw
//! terminal handle, the mode reader -- so they are a child of it rather than a
//! sibling the way `app/mod_tests.rs` is; nested modules use `super::super::` to
//! get back to `engine_ghostty`.

/// The seam's contract, run against this engine.
#[cfg(test)]
mod seam_contract {
    use super::super::*;
    use crate::pane::engine::conformance;

    fn fed(rows: u16, cols: u16, bytes: &[u8]) -> GhosttyEngine {
        let mut e = <GhosttyEngine as Engine>::new(rows, cols, 10_000);
        e.process(bytes);
        e
    }

    #[test]
    fn reports_what_the_engine_holds() {
        conformance::reports_what_the_engine_holds::<GhosttyEngine>();
    }

    #[test]
    fn past_the_edge_is_absence_not_blankness() {
        conformance::past_the_edge_is_absence_not_blankness::<GhosttyEngine>();
    }

    #[test]
    fn a_row_reads_as_its_cells_do() {
        conformance::a_row_reads_as_its_cells_do::<GhosttyEngine>();
    }

    #[test]
    fn mouse_protocol_maps_through_the_model_enums() {
        conformance::mouse_protocol_maps_through_the_model_enums::<GhosttyEngine>();
    }

    #[test]
    fn set_scrollback_clamps_to_the_real_length() {
        conformance::set_scrollback_clamps_to_the_real_length::<GhosttyEngine>();
    }

    #[test]
    fn reports_the_modes_the_pane_branches_on() {
        conformance::reports_the_modes_the_pane_branches_on::<GhosttyEngine>();
    }

    #[test]
    fn contents_between_stops_before_its_end_column() {
        conformance::contents_between_stops_before_its_end_column::<GhosttyEngine>();
    }

    /// A frame filled by the render state and one filled by coordinate must be
    /// the same frame.
    ///
    /// Two fill paths exist because the render state only ever presents the
    /// live viewport, so history reads cannot use it. Two paths that drift
    /// would give the pane one grid and the scrollback pager another, and
    /// nothing else in the tree would notice — the render is snapshot-tested
    /// against ITSELF. This is the check that does not share their model.
    #[test]
    fn both_fills_agree_on_the_live_viewport() {
        let e = fed(
            6,
            24,
            // The last line is a background-colour ERASE: a row painted to the
            // edge by `ESC[K` under SGR, which stores its colour in the cell's
            // content tag rather than a style. Added after that shape shipped
            // a bug this corpus was too narrow to see.
            "\x1b[31mred\x1b[0m \x1b[1;4mbold-u\x1b[0m\r\n\
             wide \u{3042}\u{3044}\u{3046} tail\r\n\
             \x1b[2mdim\x1b[0m \x1b[7mrev\x1b[0m\r\n\
             \x1b[30;42mHDR\x1b[K\x1b[0m\r\n\
             plain\r\n"
                .as_bytes(),
        );
        let s = e.screen();

        let mut via_grid = Frame::default();
        s.fill_from_grid_ref(&mut via_grid);
        let mut reader = Reader::new();
        assert!(
            reader.begin(s.t, s.geometry()).is_some(),
            "the render state fill must succeed on a live viewport"
        );
        let via_rs = reader.frame();

        assert_eq!(via_rs.size(), via_grid.size(), "geometry");
        assert_eq!(via_rs.rows, via_grid.rows, "styles and text");
    }

    /// A scrolled-back view reads history, and the offset clamps to what
    /// exists — `ui::scrollback` discovers the length by asking for
    /// `usize::MAX` and reading back.
    #[test]
    fn the_view_offset_walks_history_and_clamps() {
        let mut e = <GhosttyEngine as Engine>::new(3, 12, 10_000);
        for i in 0..20 {
            e.process(format!("L{i:02}\r\n").as_bytes());
        }
        let s = e.screen_mut();
        assert_eq!(s.scrollback(), 0, "starts at the live edge");
        s.set_scrollback(usize::MAX);
        let len = s.scrollback();
        assert!(len > 0 && len <= 20, "clamped to real history, got {len}");
        s.set_scrollback(2);
        assert_eq!(s.scrollback(), 2);
        let text = s.contents();
        assert!(
            text.contains("L16") || text.contains("L15"),
            "a 2-row scrollback shows older rows, got {text:?}"
        );
        s.set_scrollback(0);
        assert!(s.contents().contains("L19"), "back at the live edge");
    }
}

/// The four engine-side defects [#34](https://github.com/Tripstack-Corp/spyc/issues/34)
/// turned out to be, each pinned against the shipped engine.
///
/// The spike found these by differential against the incumbent and named them
/// in `docs/archive/VT_ENGINE_SPIKE.md`; the bytes here are its fixtures. They
/// are asserted in-crate rather than in `spikes/vt-engine/`, which is excluded
/// from the workspace and so runs only when someone remembers — a defect that
/// took an engine swap to fix deserves a test that runs on every push.
#[cfg(test)]
mod issue_34_engine_defects {
    use super::super::*;

    fn screen_of(rows: u16, cols: u16, bytes: &[u8]) -> GhosttyEngine {
        let mut e = <GhosttyEngine as Engine>::new(rows, cols, 10_000);
        e.process(bytes);
        e
    }

    /// `ESC ( 0` selects DEC special graphics, so `lqqqk` is a box, not
    /// letters. vt100 does not implement SCS at all and renders the literal
    /// text — garbage in any pane whose child draws boxes.
    #[test]
    fn scs_box_drawing_draws_boxes() {
        let e = screen_of(5, 20, b"\x1b(0lqqqk\r\nx  x\r\nmqqqj\x1b(B\r\n");
        let text = e.screen().contents();
        let row0 = text.lines().next().unwrap_or_default();
        assert_eq!(row0, "┌───┐", "SCS box drawing, got {row0:?}");
        assert!(
            text.lines().nth(2).unwrap_or_default().starts_with('└'),
            "the bottom edge too, got {text:?}"
        );
    }

    /// A row written before a DECSTBM scroll region is set must survive it.
    /// vt100 loses it.
    #[test]
    fn a_row_written_before_decstbm_survives() {
        let e = screen_of(
            8,
            20,
            b"\x1b[2J\x1b[H\x1b[3;6rheader\r\n\x1b[3Hone\r\ntwo\r\nthree\r\nfour\r\nfive\r\nsix\r\nseven\r\neight\r\n",
        );
        let text = e.screen().contents();
        assert!(
            text.contains("header"),
            "the pre-region row must survive, got {text:?}"
        );
    }

    /// Content scrolled out of a TOP-ANCHORED DECSTBM region reaches history.
    /// vt100 retains zero rows, which is why a codex pane's scrollback was
    /// always empty — codex confines its transcript to a scroll region.
    ///
    /// Top-anchored is the whole point, and the first version of this test got
    /// it wrong by reusing the spike's `3;6` fixture. A region that does not
    /// start at row 1 scrolls its lines within the screen, so none of them
    /// leave it and history correctly stays empty — measured at `2;6` and
    /// `3;6`, both 0 rows, against 15 at `1;6`. The engine was right and the
    /// test was wrong.
    #[test]
    fn a_top_anchored_scroll_region_accumulates_scrollback() {
        let mut e = <GhosttyEngine as Engine>::new(8, 20, 10_000);
        e.process(b"\x1b[2J\x1b[H\x1b[1;6r");
        for i in 0..20 {
            e.process(format!("line {i:02}\r\n").as_bytes());
        }
        let s = e.screen_mut();
        s.set_scrollback(usize::MAX);
        assert!(
            s.scrollback() > 0,
            "a scroll-region child must accumulate scrollback, got {}",
            s.scrollback()
        );
    }

    /// A tag-sequence grapheme survives past 18 bytes. vt100's `Cell` has
    /// `CONTENT_BYTES = 22` and drops silently at 18; the Scotland flag needs
    /// 28, so it lost two of its six tag characters.
    #[test]
    fn a_tag_sequence_grapheme_survives_past_eighteen_bytes() {
        let flag = "\u{1F3F4}\u{E0067}\u{E0062}\u{E0073}\u{E0063}\u{E0074}\u{E007F}";
        assert!(flag.len() > 18, "the fixture must exceed the old limit");
        let e = screen_of(3, 20, format!("{flag}|end\r\n").as_bytes());
        let mut got = String::new();
        e.screen().cell_text(0, 0, &mut got);
        assert_eq!(
            got.chars().count(),
            flag.chars().count(),
            "every codepoint of the cluster survives: {got:?}"
        );
        assert_eq!(got, flag);
    }

    /// A cluster of more than 64 bytes and 32 characters, as a long emoji
    /// sequence, is read whole from the screen and from a scrolled-back view
    /// (#2794).
    #[test]
    fn a_cluster_of_more_than_sixty_four_bytes_is_read_whole() {
        let long = "\u{1F469}\u{200D}".repeat(16) + "\u{1F469}";
        assert!(long.len() > 64 && long.chars().count() > 32, "premise");
        let e = screen_of(3, 20, format!("{long}|end\r\n").as_bytes());
        let mut got = String::new();
        e.screen().cell_text(0, 0, &mut got);
        assert_eq!(got, long, "the screen");
        let mut whole = Frame::default();
        e.screen().fill_from_grid_ref(&mut whole);
        let mut got = String::new();
        whole.cell_text(0, 0, &mut got);
        assert_eq!(got, long, "the grid, as for history");
    }
}

/// A real captured terminal stream through the pane widget, pinned as a
/// golden: each row's text, then its style runs.
///
/// The golden was taken while this rendering matched vt100's cell for cell.
/// That comparison against a second engine caught the background-colour-erase
/// bug `both_fills_agree_on_the_live_viewport` could not, since both of
/// ghostty's fills were wrong the same way; an instrument that shares the
/// subject's model inherits its blind spots. vt100 is gone (#453), so the
/// golden keeps its verdict: a pin bump that changes how a coloured run ends in
/// erased cells fails here.
#[cfg(test)]
mod htop_golden {
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    use ratatui::widgets::Widget as _;

    use crate::pane::PaneWidget;
    use crate::pane::engine::Engine as EngineT;

    fn render<E: EngineT>(bytes: &[u8], rows: u16, cols: u16) -> Buffer {
        let mut e = E::new(rows, cols, 10_000);
        e.process(bytes);
        let area = Rect::new(0, 0, cols, rows);
        let mut buf = Buffer::empty(area);
        PaneWidget {
            screen: e.screen(),
            focused: true,
            dimmed: false,
            selection: None,
        }
        .render(area, &mut buf);
        buf
    }

    /// Text and style runs. A blank cell's foreground is left out: a cell
    /// erased under SGR has nothing to paint, and vt100 and ghostty disagreed
    /// about what it holds.
    fn describe(buf: &Buffer, rows: u16, cols: u16) -> String {
        use std::fmt::Write as _;
        let mut out = String::new();
        for r in 0..rows {
            let mut text = String::new();
            let mut runs: Vec<(u16, u16, String)> = Vec::new();
            for c in 0..cols {
                let Some(cell) = buf.cell((c, r)) else {
                    continue;
                };
                text.push_str(cell.symbol());
                let s = cell.style();
                let fg = if cell.symbol().trim().is_empty() {
                    None
                } else {
                    s.fg
                };
                let key = format!("bg={:?} fg={fg:?} mod={:?}", s.bg, s.add_modifier);
                match runs.last_mut() {
                    Some((_, end, k)) if *k == key => *end = c + 1,
                    _ => runs.push((c, c + 1, key)),
                }
            }
            let _ = writeln!(out, "{r:02} |{text}|");
            for (start, end, key) in runs {
                let _ = writeln!(out, "   {start}..{end} {key}");
            }
        }
        out
    }

    /// htop is the case that exercises meters, a full-width header bar, a
    /// selected row and the function-key footer — every one of which is a
    /// coloured run that ends in erased cells.
    #[test]
    fn htop_renders_as_it_did_beside_vt100() {
        // Absolute, via the manifest dir: tests share a process, so a
        // relative path breaks the moment another test changes the cwd.
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("spikes/vt-engine/fixtures/htop.bin");
        let bytes = std::fs::read(&fixture)
            .unwrap_or_else(|e| panic!("the spike's htop capture at {}: {e}", fixture.display()));
        let (rows, cols) = (24u16, 80);
        let buf = render::<super::super::GhosttyEngine>(&bytes, rows, cols);
        insta::assert_snapshot!("htop_through_the_pane_widget", describe(&buf, rows, cols));
    }
}

/// How much of the engine a frame reads.
#[cfg(test)]
mod frame_cost {
    use super::super::*;
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    use ratatui::widgets::Widget as _;

    use crate::pane::PaneWidget;

    /// A draw goes to the screen for a row, not for each cell of one.
    #[test]
    fn a_draw_goes_to_the_screen_once_a_row() {
        let mut e = <GhosttyEngine as Engine>::new(10, 40, 0);
        e.process("\x1b[31mred\x1b[0m \u{3042} plain".as_bytes());
        let area = Rect::new(0, 0, 40, 10);
        let mut buf = Buffer::empty(area);
        let before = e.screen().frame_reads.get();
        PaneWidget {
            screen: e.screen(),
            focused: true,
            dimmed: false,
            selection: None,
        }
        .render(area, &mut buf);
        assert_eq!(e.screen().frame_reads.get() - before, 10);
        assert_eq!(buf[(4, 0)].symbol(), "\u{3042}", "and it drew the row");
    }

    /// Output on one row has a frame read that row again, not the screen. The
    /// engine may count the row the cursor left as changed too.
    #[test]
    fn a_changed_row_is_the_only_one_read_again() {
        let mut e = <GhosttyEngine as Engine>::new(60, 200, 0);
        for row in 1..=60 {
            e.process(format!("\x1b[{row};1Hrow {row}").as_bytes());
        }
        assert!(e.screen().contents().contains("row 60"));
        let before = e.screen().rows_read();
        e.process(b"\x1b[8;1Hnew 8");
        let text = e.screen().contents();
        assert!(text.contains("new 8") && text.contains("row 60"));
        let read = e.screen().rows_read() - before;
        assert!((1..=2).contains(&read), "{read} rows read for one changed");
    }

    /// With no output since the last frame, the next reads nothing.
    #[test]
    fn a_quiet_screen_is_not_read_again() {
        let mut e = <GhosttyEngine as Engine>::new(60, 200, 0);
        e.process(b"at rest");
        let _ = e.screen().contents();
        let before = e.screen().rows_read();
        let _ = e.screen().contents();
        assert_eq!(e.screen().rows_read(), before);
    }
}

/// A frame keeps the rows that didn't change. Whatever was done to the
/// terminal, it must read as one filled whole by coordinate, which keeps
/// nothing and uses no changed mark.
#[cfg(test)]
mod kept_rows {
    use super::super::*;
    use proptest::prelude::*;

    /// A frame held through a synchronized update is an earlier screen's, and
    /// isn't compared.
    fn assert_as_filled_whole(e: &GhosttyEngine, after: &str) {
        if e.screen().holding() {
            return;
        }
        let mut whole = Frame::default();
        e.screen().fill_from_grid_ref(&mut whole);
        e.screen().read_wraps(&mut whole);
        e.screen().with_frame(|kept| {
            assert_eq!(kept.size(), whole.size(), "after {after}");
            for (y, (k, w)) in kept.rows.iter().zip(&whole.rows).enumerate() {
                assert_eq!(k, w, "row {y} after {after}");
                let y = y as u16;
                assert_eq!(kept.row_wrapped(y), whole.row_wrapped(y), "wrap of {y}");
            }
        });
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(400))]

        #[test]
        fn a_frame_kept_in_part_is_the_screen(
            script in prop::collection::vec(any::<u8>(), 1..600),
            steps in prop::collection::vec((0..6_u8, 1..12_u16, 1..40_u16), 1..40),
        ) {
            compare_at_every_step(&script, &steps);
        }
    }

    fn compare_at_every_step(script: &[u8], steps: &[(u8, u16, u16)]) {
        let mut e = <GhosttyEngine as Engine>::new(8, 30, 100);
        let stream = crate::fuzz_support::escape_stream(script);
        let mut chunks = stream.chunks(stream.len() / steps.len() + 1);
        for &(what, a, b) in steps {
            e.process(chunks.next().unwrap_or(b"\r\nx"));
            match what {
                // Read through history and back, as a pager opening does.
                0 => {
                    e.screen_mut().set_scrollback(usize::from(a));
                    assert_as_filled_whole(&e, "a scroll");
                    e.screen_mut().set_scrollback(0);
                }
                1 => e.screen_mut().set_size(a, b),
                // Two changes between frames.
                2 => continue,
                _ => {}
            }
            assert_as_filled_whole(&e, "output");
        }
    }

    /// libghostty can end a soft wrap without marking the row changed. A row
    /// kept with the old flag would have a copy join two lines. The random
    /// test found this one.
    #[test]
    fn a_wrap_ended_on_an_unmarked_row_is_seen() {
        let script = [
            11, 32, 103, 129, 0, 165, 0, 108, 60, 218, 0, 0, 15, 0, 0, 0, 0, 0, 15, 0, 0, 15, 27,
            0, 2, 1, 0, 14, 0, 0, 1, 17, 0, 104, 0, 0, 0, 0, 0, 152, 0, 0, 87, 0, 141, 0, 228, 90,
            0, 5, 127, 125, 12, 38, 71, 54, 32, 0, 0, 41, 1, 131, 32, 46, 0, 73, 0, 0, 164, 0, 0,
            181, 225, 14, 217, 60, 0,
        ];
        let mut steps = [(0, 1, 1); 9];
        steps[0] = (1, 3, 1);
        for i in [2, 3, 5] {
            steps[i] = (2, 1, 1);
        }
        steps[4] = (3, 1, 1);
        compare_at_every_step(&script, &steps);
    }

    /// The programs recorded for the engine's spike, a read at a time.
    #[test]
    fn recorded_programs_read_as_the_screen_at_every_step() {
        let dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("spikes/vt-engine/fixtures");
        let mut frames = 0;
        for name in [
            "agent-claude",
            "agent-codex",
            "agent-agy",
            "htop",
            "heavy-redraw",
            "shell-color",
        ] {
            let bytes = std::fs::read(dir.join(format!("{name}.bin"))).expect("a recording");
            let mut e = <GhosttyEngine as Engine>::new(24, 80, 1_000);
            for chunk in bytes.chunks(61) {
                e.process(chunk);
                assert_as_filled_whole(&e, name);
                frames += usize::from(!e.screen().holding());
            }
        }
        assert!(frames > 300, "{frames} frames compared");
    }

    /// A jar's snapshot brings another terminal of the same size: no row of
    /// the one before it is kept.
    #[test]
    fn a_restored_terminal_keeps_no_row_of_the_last() {
        let mut from = <GhosttyEngine as Engine>::new(4, 20, 100);
        from.process(b"new");
        let snapshot = from.encode_snapshot().expect("encodes");
        let mut e = <GhosttyEngine as Engine>::new(4, 20, 100);
        e.process(b"old\r\nold\r\nold\r\nold");
        assert!(e.screen().contents().contains("old"));
        assert!(e.restore_snapshot(&snapshot));
        assert_eq!(e.screen().contents().trim_end(), "new");
        assert_as_filled_whole(&e, "a restore");
    }

    /// The restored terminal has a reader of its own, so a frame of the last
    /// one, still being read, neither changes nor is waited for.
    #[test]
    fn a_restored_terminal_is_read_beside_a_frame_of_the_last() {
        let mut from = <GhosttyEngine as Engine>::new(4, 20, 100);
        from.process(b"new");
        let snapshot = from.encode_snapshot().expect("encodes");
        let mut e = <GhosttyEngine as Engine>::new(4, 20, 100);
        e.process(b"old");
        assert_eq!(e.screen().contents().trim_end(), "old");
        let last = Arc::clone(&e.screen().reader);
        let mut being_read = lock(&last);
        assert!(e.restore_snapshot(&snapshot));
        assert!(
            e.screen().reader.try_lock().is_ok(),
            "a read of the restored terminal waits for a frame of the last"
        );
        assert_eq!(e.screen().contents().trim_end(), "new");
        assert_eq!(being_read.frame().contents().trim_end(), "old");
    }

    /// A frame given another shape holds nothing of use, so it is read whole,
    /// though the terminal has no row marked as changed.
    #[test]
    fn a_frame_given_another_shape_is_read_whole() {
        let mut e = <GhosttyEngine as Engine>::new(6, 20, 100);
        e.process(b"one\r\ntwo\r\nthree\r\nfour\r\nfive\r\nsix");
        let s = e.screen();
        let mut whole = Frame::default();
        s.fill_from_grid_ref(&mut whole);
        let mut reader = Reader::new();
        for rows in [3, 6] {
            assert!(reader.begin(s.t, (rows, 20)).is_some());
            assert_eq!(reader.frame().rows, whole.rows[..usize::from(rows)]);
        }
    }
}

/// Grapheme clustering (DEC mode 2027), pinned against `ui::display_width`.
///
/// Ghostty-scoped rather than part of the `E: Engine` conformance suite, as
/// `issue_34_engine_defects` is: a capability beyond the contract, which vt100
/// lacked (it laid the flag out as two narrow cells, the ZWJ family across six
/// columns and the VS16 heart in one).
#[cfg(test)]
mod grapheme_cluster_width {
    use super::super::*;

    /// One regional-indicator pair: 🇨🇦.
    const FLAG: &str = "\u{1f1e8}\u{1f1e6}";
    /// A ZWJ sequence: 👨‍👩‍👧.
    const FAMILY: &str = "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}";
    /// Base plus skin-tone modifier: 👍🏽.
    const SKIN_TONE: &str = "\u{1f44d}\u{1f3fd}";
    /// Emoji presentation selector: ❤️. Widens a codepoint that is narrow bare.
    const HEART_VS16: &str = "\u{2764}\u{fe0f}";
    /// spyc's own status-bar logo: 🌶️ — the same VS16 shape.
    const CHILLI: &str = "\u{1f336}\u{fe0f}";

    /// Columns the engine spent laying `s` out on a fresh grid.
    ///
    /// A cell counts as occupied when it carries text or is a wide glyph's
    /// continuation; a trailing run of blank narrow cells is the unused rest
    /// of the row.
    fn columns_used(s: &str) -> usize {
        let mut e = <GhosttyEngine as Engine>::new(2, 40, 0);
        e.process(s.as_bytes());
        let screen = e.screen();
        let mut last = 0;
        let mut text = String::new();
        for col in 0..40u16 {
            let Some(st) = screen.cell_style(0, col) else {
                break;
            };
            text.clear();
            screen.cell_text(0, col, &mut text);
            if !text.is_empty() || st.wide == Wide::Tail {
                last = usize::from(col) + 1;
            }
        }
        last
    }

    /// The engine and `ui::display_width` are the two halves of one pipeline —
    /// a producer budgets columns the way `display_width` counts them, the
    /// engine lays the bytes out, ratatui re-emits the grid — so a shape they
    /// disagree on is drawn misaligned. Before mode 2027 was enabled the engine
    /// summed per-codepoint widths: the flag took 4 columns against a budget of
    /// 2, and the VS16 heart took 1.
    #[test]
    fn every_cluster_shape_costs_what_display_width_budgets() {
        for s in [
            FLAG,
            FAMILY,
            SKIN_TONE,
            HEART_VS16,
            CHILLI,
            "\u{2705}",  // ✅ — already wide bare
            "\u{3042}",  // CJK, the baseline wide case
            "\u{2764}",  // bare heart: narrow, and must STAY narrow
            "e\u{0301}", // combining acute: one column
            "ab",        // and clustering must not disturb plain ASCII
        ] {
            assert_eq!(
                columns_used(s),
                crate::ui::display_width(s),
                "engine vs display_width on {:?}",
                s.escape_unicode().to_string()
            );
        }
    }

    /// Agreeing on the total is not enough: the whole cluster must land in ONE
    /// head cell. Split across cells the column count could still come out
    /// right while `contents_between` (selection text) and `ui::scrollback`
    /// reassemble the codepoints by luck.
    #[test]
    fn a_cluster_lands_in_one_cell_not_one_per_codepoint() {
        for s in [FLAG, FAMILY, SKIN_TONE, HEART_VS16, CHILLI] {
            let mut e = <GhosttyEngine as Engine>::new(2, 40, 0);
            e.process(s.as_bytes());
            let screen = e.screen();
            let mut text = String::new();
            assert!(screen.cell_text(0, 0, &mut text));
            assert_eq!(
                text,
                s,
                "the head cell must carry the whole cluster, got {:?}",
                text.escape_unicode().to_string()
            );
            assert_eq!(screen.cell_style(0, 0).map(|c| c.wide), Some(Wide::Head));
            assert_eq!(screen.cell_style(0, 1).map(|c| c.wide), Some(Wide::Tail));
        }
    }

    /// A child running `reset` emits RIS, which restores every mode to its
    /// reset default. Clustering is set through `OPT_MODE_DEFAULT` precisely so
    /// it survives that; `OPT_MODE` alone would set the live value and let RIS
    /// silently drop the pane back to per-codepoint layout.
    #[test]
    fn a_child_reset_does_not_drop_clustering() {
        let mut e = <GhosttyEngine as Engine>::new(2, 40, 0);
        assert!(e.screen().mode(MODE_GRAPHEME_CLUSTER), "enabled at init");
        e.process(b"\x1bc");
        assert!(
            e.screen().mode(MODE_GRAPHEME_CLUSTER),
            "RIS must restore mode 2027 set, not clear it"
        );
        e.process(FLAG.as_bytes());
        assert_eq!(columns_used(FLAG), 2, "and layout still clusters after RIS");
    }
}

/// DEC mode 2026: while a child has an update open, the screen presents the
/// last frame it finished. A frame is presented when something reads it, as
/// the render does.
#[cfg(test)]
mod synchronized_output {
    use super::super::*;

    fn engine(rows: u16, cols: u16) -> GhosttyEngine {
        <GhosttyEngine as Engine>::new(rows, cols, 100)
    }

    fn rows(e: &GhosttyEngine) -> Vec<String> {
        e.screen()
            .contents()
            .split('\n')
            .map(String::from)
            .collect()
    }

    /// The previous redraw, finished, with the cursor parked on its first row.
    const FRAME: &[u8] = b"a 1\r\nb 1\r\nc 1\x1b[2F";

    /// brew's download list ends each line with a newline and then erases the
    /// line it landed on, so mid-update the NEXT line is blank until it is
    /// rewritten. A terminal that paints that state flickers on every redraw.
    #[test]
    fn an_open_update_presents_the_last_finished_frame() {
        let mut e = engine(4, 20);
        e.process(FRAME);
        assert_eq!(rows(&e)[..3], ["a 1", "b 1", "c 1"]);

        e.process(b"\x1b[?2026ha 2\r\n\x1b[K");
        assert_eq!(
            rows(&e)[..3],
            ["a 1", "b 1", "c 1"],
            "a half-drawn update must not be presented"
        );

        e.process(b"b 2\r\n\x1b[Kc 2\x1b[K\x1b[2F\x1b[?2026l");
        assert_eq!(rows(&e)[..3], ["a 2", "b 2", "c 2"], "closing presents it");
    }

    #[test]
    fn the_cursor_holds_with_the_frame() {
        let mut e = engine(4, 20);
        e.process(b"ready\x1b[1;3H");
        let _ = rows(&e);
        e.process(b"\x1b[?2026h\x1b[?25l\x1b[3;5H");
        assert_eq!(e.screen().cursor_position(), (0, 2), "position holds");
        assert!(!e.screen().hide_cursor(), "visibility holds");

        e.process(b"\x1b[?2026l");
        assert_eq!(e.screen().cursor_position(), (2, 4));
        assert!(e.screen().hide_cursor());
    }

    #[test]
    fn the_open_update_reaches_the_seam() {
        let mut e = engine(4, 20);
        assert!(!e.synchronized_update());
        e.process(b"\x1b[?2026h");
        assert!(e.synchronized_update());
        e.process(b"\x1b[?2026l");
        assert!(!e.synchronized_update());
    }

    /// The pane's timeout for a child that never closes its update.
    #[test]
    fn ending_an_open_update_presents_what_was_written() {
        let mut e = engine(4, 20);
        e.process(FRAME);
        let _ = rows(&e);
        e.process(b"\x1b[?2026ha 2\r\n\x1b[K");
        assert_eq!(rows(&e)[..3], ["a 1", "b 1", "c 1"], "held");

        e.end_synchronized_update();
        assert!(!e.synchronized_update());
        assert_eq!(rows(&e)[..3], ["a 2", "", "c 1"]);
    }

    /// ghostty clears the mode on resize so the new size shows at once; the
    /// hold must not outlive it.
    #[test]
    fn a_resize_ends_the_update() {
        let mut e = engine(4, 20);
        e.process(FRAME);
        let _ = rows(&e);
        e.process(b"\x1b[?2026ha 2\r\n\x1b[K");
        e.screen_mut().set_size(5, 20);
        assert!(!e.synchronized_update());
        assert_eq!(rows(&e)[..3], ["a 2", "", "c 1"]);
    }

    /// An update reopened before anything is presented at the new size must
    /// not hold the old size's frame.
    #[test]
    fn a_frame_from_before_a_resize_is_not_held() {
        let mut e = engine(4, 20);
        e.process(FRAME);
        let _ = rows(&e);
        e.screen_mut().set_size(5, 20);
        e.process(b"\x1b[?2026h");
        assert_eq!(rows(&e).len(), 5);
    }

    /// Nothing finished to hold, so what is there is presented: a task's
    /// captured output can end mid-update.
    #[test]
    fn with_no_frame_presented_an_open_update_shows() {
        let mut e = engine(4, 20);
        e.process(b"\x1b[?2026hpartial");
        assert_eq!(rows(&e)[0], "partial");
    }

    #[test]
    fn scrolling_back_is_not_held() {
        let mut e = engine(2, 20);
        e.process(b"old\r\nb 1\r\nc 1");
        let _ = rows(&e);
        e.process(b"\x1b[?2026h\x1b[Hb 2");
        e.screen_mut().set_scrollback(1);
        assert_eq!(rows(&e), ["old", "b 2"]);
    }
}

/// The child's queries (#486): what the pane answers, and what it leaves
/// unanswered because the answer would not be true of spyc.
#[cfg(test)]
mod child_queries {
    use super::super::*;

    fn replies_to(query: &[u8]) -> Vec<u8> {
        let mut e = <GhosttyEngine as Engine>::new(24, 80, 100);
        e.process(query);
        e.take_replies()
    }

    #[test]
    fn decrqm_reports_clustering_set() {
        assert_eq!(replies_to(b"\x1b[?2027$p"), b"\x1b[?2027;1$y");
    }

    /// Recognized and currently reset: how claude learns spyc holds frames.
    #[test]
    fn decrqm_reports_synchronized_output_supported() {
        assert_eq!(replies_to(b"\x1b[?2026$p"), b"\x1b[?2026;2$y");
    }

    /// A name that doesn't start with `ghostty` or `kitty`: those would invite
    /// image escapes spyc never draws.
    #[test]
    fn xtversion_names_spyc() {
        let want = concat!("\x1bP>|spyc ", env!("CARGO_PKG_VERSION"), "\x1b\\");
        assert_eq!(replies_to(b"\x1b[>0q"), want.as_bytes());
    }

    /// Ghostty's own answers, less clipboard access (52), which spyc lacks.
    #[test]
    fn device_attributes_quack_as_a_colour_vt220() {
        assert_eq!(replies_to(b"\x1b[c"), b"\x1b[?62;22c");
        assert_eq!(replies_to(b"\x1b[>c"), b"\x1b[>1;10;0c");
    }

    #[test]
    fn status_and_cursor_position_are_reported() {
        assert_eq!(replies_to(b"\x1b[5n"), b"\x1b[0n");
        assert_eq!(replies_to(b"\x1b[3;5H\x1b[6n"), b"\x1b[3;5R");
    }

    /// A cursor's place is told as asked, but for the two that begin as a key with
    /// a modifier does: those have a zero in front, and are the same place.
    #[test]
    fn no_cursor_position_begins_as_a_key_does() {
        for col in 1..=80 {
            let zero = if col == 3 || col == 5 { "0" } else { "" };
            let asked = format!("\x1b[1;{col}H\x1b[6n");
            let told = String::from_utf8(replies_to(asked.as_bytes())).unwrap();
            assert_eq!(told, format!("\x1b[{zero}1;{col}R"));
        }
    }

    /// The kitty keyboard flags in force, `0` until a program pushes any
    /// (#1176): spyc encodes keys by them.
    #[test]
    fn kitty_keyboard_flags_are_reported() {
        assert_eq!(replies_to(b"\x1b[?u"), b"\x1b[?0u");
        assert_eq!(replies_to(b"\x1b[>5u\x1b[?u"), b"\x1b[?5u");
    }

    /// Modified keys (xterm's `modifyOtherKeys` mode 2) are seen as asked for,
    /// and as given up (#66): a program that asks takes `Shift-PgUp` itself.
    #[test]
    fn modified_keys_are_seen_as_asked_for() {
        let mut e = <GhosttyEngine as Engine>::new(24, 80, 100);
        assert!(!e.modify_other_keys());
        e.process(b"\x1b[>4;1m");
        assert!(!e.modify_other_keys(), "mode 1 leaves Ctrl-. as it is");
        e.process(b"\x1b[>4;2m");
        assert!(e.modify_other_keys());
        e.process(b"\x1b[>4m");
        assert!(!e.modify_other_keys());
    }

    #[test]
    fn decrqss_reports_the_scroll_region() {
        assert_eq!(
            replies_to(b"\x1b[2;10r\x1bP$qr\x1b\\"),
            b"\x1bP1$r2;10r\x1b\\"
        );
    }

    /// #2185: the pen's 24-bit colour, asked for, comes back whole, so a spyc
    /// started over SSH from this pane (no `COLORTERM` forwarded) learns that
    /// the pane draws truecolor.
    #[test]
    fn decrqss_reports_a_24_bit_colour() {
        assert_eq!(
            replies_to(b"\x1b[38;2;1;2;3m\x1bP$qm\x1b\\"),
            b"\x1bP1$r0;38:2::1:2:3m\x1b\\"
        );
    }

    #[test]
    fn replies_are_taken_once() {
        let mut e = <GhosttyEngine as Engine>::new(24, 80, 100);
        e.process(b"\x1b[5n");
        assert_eq!(e.take_replies(), b"\x1b[0n");
        assert_eq!(e.take_replies(), [] as [u8; 0]);
    }

    /// Each of these has an answer libghostty-vt could give that would be
    /// false of spyc's pane, or that a child could use against itself.
    #[test]
    fn untrue_or_unsafe_answers_stay_unsent() {
        let silent: &[(&str, &[u8])] = &[
            (
                "XTGETTCAP Ms: Ghostty's terminfo, not spyc's",
                b"\x1bP+q4d73\x1b\\",
            ),
            ("XTGETTCAP RGB", b"\x1bP+q524742\x1b\\"),
            (
                "OSC 4: Ghostty's palette, not the host's",
                b"\x1b]4;1;?\x1b\\",
            ),
            ("OSC 11: no background is known", b"\x1b]11;?\x1b\\"),
            ("title report: an injection path", b"\x1b]2;x\x07\x1b[21t"),
            (
                "kitty graphics: spyc draws no images",
                b"\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\",
            ),
            ("glyph protocol: Ghostty-only", b"\x1b_25a1;s\x1b\\"),
            (
                "cell borders: ratatui's cells carry none",
                b"\x1bP1+bcell-border;q\x1b\\",
            ),
            ("DA3: the Ghostty app leaves it unanswered", b"\x1b[=c"),
            ("ENQ answerback", b"\x05"),
            ("size in cells", b"\x1b[18t"),
            (
                "size in pixels: spyc's cell size is a placeholder",
                b"\x1b[14t",
            ),
            ("colour scheme", b"\x1b[?996n"),
        ];
        let answered: Vec<&str> = silent
            .iter()
            .filter(|(_, query)| !replies_to(query).is_empty())
            .map(|(why, _)| *why)
            .collect();
        assert!(answered.is_empty(), "answered: {answered:#?}");
    }

    /// A child flooding queries cannot grow the pending replies without limit.
    #[test]
    fn pending_replies_are_bounded() {
        let mut e = <GhosttyEngine as Engine>::new(24, 80, 100);
        e.process(&b"\x1b[6n".repeat(100_000));
        let n = e.take_replies().len();
        assert!(n > 0 && n <= 64 * 1024, "{n} bytes pending");
    }
}

/// What a program says about itself (#927): its status reports (OSC 7501) and
/// the shell's prompt starts (OSC 133), as the engine hands them to the loop.
#[cfg(test)]
mod program_status {
    use super::super::*;
    use crate::pane::engine::{BlockedOn, ProgramEvent, ProgramState, ProgramStatus};

    fn events(chunks: &[&[u8]]) -> Vec<ProgramEvent> {
        let mut e = <GhosttyEngine as Engine>::new(24, 80, 100);
        for chunk in chunks {
            e.process(chunk);
        }
        e.take_program_events()
    }

    fn blocked_deploy() -> ProgramEvent {
        ProgramEvent::Status(ProgramStatus {
            id: String::new(),
            state: ProgramState::Blocked,
            blocked_on: Some(BlockedOn::Permission),
            app: "deploy".into(),
        })
    }

    const REPORT: &[u8] = b"\x1b]7501;state=blocked:kind=permission:app=deploy\x1b\\";

    #[test]
    fn a_report_reaches_the_loop_decoded() {
        assert_eq!(events(&[REPORT]), [blocked_deploy()]);
    }

    #[test]
    fn a_report_split_across_reads_is_one_report() {
        assert_eq!(events(&[&REPORT[..17], &REPORT[17..]]), [blocked_deploy()]);
    }

    /// A report's text carried inside another string is that string's data.
    /// (An ESC inside one ends it, so `ESC ]` there does start a real OSC.)
    #[test]
    fn a_report_inside_another_string_is_not_one() {
        let text = &REPORT[1..REPORT.len() - 2]; // `]7501;…`, no ESC
        for (name, open) in [
            ("DCS", &b"\x1bP"[..]),
            ("APC", b"\x1b_"),
            ("OSC 2", b"\x1b]2;"),
        ] {
            let mut bytes = open.to_vec();
            bytes.extend_from_slice(text);
            bytes.extend_from_slice(b"\x1b\\");
            assert_eq!(events(&[&bytes]), [], "inside {name}");
        }
    }

    #[test]
    fn a_shell_prompt_start_is_reported() {
        assert_eq!(events(&[b"\x1b]133;A\x07"]), [ProgramEvent::PromptStart]);
    }

    #[test]
    fn the_support_query_is_answered() {
        let mut e = <GhosttyEngine as Engine>::new(24, 80, 100);
        e.process(b"\x1b]7501;?\x1b\\");
        let reply = e.take_replies();
        assert!(
            reply.starts_with(b"\x1b]7501;?") && reply.windows(7).any(|w| w == b"blocked"),
            "{:?}",
            String::from_utf8_lossy(&reply)
        );
    }

    #[test]
    fn events_are_taken_once_and_bounded() {
        let mut e = <GhosttyEngine as Engine>::new(24, 80, 100);
        e.process(&b"\x1b]7501;state=working\x1b\\".repeat(1000));
        assert_eq!(e.take_program_events().len(), 256);
        assert_eq!(e.take_program_events(), []);
    }
}

/// The kitty keyboard protocol for the program that asks (#1176): its flags
/// are reported and popped, and a key is encoded by them as the spec says.
#[cfg(test)]
mod kitty_keys {
    use super::super::*;
    use crossterm::event::{KeyCode as K, KeyEvent, KeyModifiers as M};

    fn pushed(push: &str) -> GhosttyEngine {
        let mut e = <GhosttyEngine as Engine>::new(24, 80, 100);
        e.process(push.as_bytes());
        e
    }

    fn enc(e: &GhosttyEngine, code: K, mods: M) -> String {
        let out = e
            .encode_kitty_key(KeyEvent::new(code, mods))
            .expect("a key the engine names");
        String::from_utf8(out).expect("utf-8")
    }

    #[test]
    fn the_flags_are_reported_and_popped() {
        let mut e = pushed("\x1b[>1u\x1b[>5u");
        assert_eq!(e.kitty_keyboard_flags(), 5);
        e.process(b"\x1b[?u");
        assert_eq!(
            e.take_replies(),
            b"\x1b[?5u",
            "answered through the allowlist"
        );
        e.end_kitty_keyboard();
        assert_eq!(e.kitty_keyboard_flags(), 0, "every push popped");
    }

    /// Flag 1, disambiguate: text stays text, and what legacy keys can't tell
    /// apart gets its own escape.
    #[test]
    fn disambiguate_tells_apart_what_legacy_keys_cannot() {
        let e = pushed("\x1b[>1u");
        let cases: &[(K, M, &str)] = &[
            (K::Char('a'), M::NONE, "a"),
            (K::Char('A'), M::SHIFT, "A"),
            (K::Char('!'), M::SHIFT, "!"),
            (K::Char('é'), M::NONE, "é"),
            (K::Enter, M::NONE, "\r"),
            (K::Tab, M::NONE, "\t"),
            (K::Up, M::NONE, "\x1b[A"),
            (K::F(5), M::NONE, "\x1b[15~"),
            (K::Enter, M::SHIFT, "\x1b[13;2u"),
            (K::Char('i'), M::CONTROL, "\x1b[105;5u"),
            (K::Esc, M::NONE, "\x1b[27u"),
            (K::Char('v'), M::CONTROL | M::ALT, "\x1b[118;7u"),
            (K::Char('k'), M::SUPER, "\x1b[107;9u"),
            (K::BackTab, M::SHIFT, "\x1b[9;2u"),
        ];
        for (code, mods, want) in cases {
            assert_eq!(enc(&e, *code, *mods), *want, "{code:?} {mods:?}");
        }
    }

    /// Flag 8, every key as an escape: the key's unshifted code, Shift as a
    /// modifier, and an `A` from a host that reports no Shift still has one.
    #[test]
    fn all_keys_as_escapes_report_the_unshifted_key() {
        let e = pushed("\x1b[>9u");
        assert_eq!(enc(&e, K::Char('a'), M::NONE), "\x1b[97u");
        assert_eq!(enc(&e, K::Char('A'), M::SHIFT), "\x1b[97;2u");
        assert_eq!(enc(&e, K::Char('A'), M::NONE), "\x1b[97;2u");
        assert_eq!(enc(&e, K::Enter, M::NONE), "\x1b[13u");
        assert_eq!(enc(&e, K::Char('é'), M::NONE), "\x1b[233u");
    }

    /// Flag 16, associated text: what the key typed rides along.
    #[test]
    fn associated_text_rides_along() {
        let e = pushed("\x1b[>25u");
        assert_eq!(enc(&e, K::Char('A'), M::SHIFT), "\x1b[97;2;65u");
    }

    #[test]
    fn a_key_with_no_name_goes_the_legacy_way() {
        let e = pushed("\x1b[>1u");
        assert_eq!(
            e.encode_kitty_key(KeyEvent::new(
                K::Media(crossterm::event::MediaKeyCode::Play),
                M::NONE
            )),
            None
        );
    }
}

/// #2644: what the library itself keeps of a full screen made smaller and put back, with
/// nothing written meanwhile. Were it to keep it all, spyc needn't hold a smaller size
/// back (`Pane::fit`).
#[cfg(test)]
mod smaller_and_back {
    use super::super::*;

    const ROWS: u16 = 6;
    const COLS: u16 = 20;

    /// The rows of a screen begun with `start`, its cursor left by `cursor`, after a time
    /// at `size`; `None` when they are as they were.
    fn left(start: &str, cursor: &str, size: (u16, u16), budget: usize) -> Option<Vec<String>> {
        let mut e = <GhosttyEngine as Engine>::new(ROWS, COLS, budget);
        e.process(start.as_bytes());
        for n in 0..ROWS {
            let end = if n + 1 < ROWS { "\r\n" } else { "" };
            e.process(format!("row{n} abcdefghijk{end}").as_bytes());
        }
        e.process(cursor.as_bytes());
        let read = |e: &GhosttyEngine| -> Vec<String> {
            let all = e.screen().contents();
            all.lines().map(|l| l.trim_end().to_string()).collect()
        };
        let was = read(&e);
        e.screen_mut().set_size(size.0, size.1);
        e.screen_mut().set_size(ROWS, COLS);
        Some(read(&e)).filter(|now| *now != was)
    }

    const LOWER: (u16, u16) = (3, COLS);
    const NARROWER: (u16, u16) = (ROWS, 8);

    /// The alternate screen loses what doesn't fit, whatever history the primary has.
    #[test]
    fn the_alternate_screen_loses_what_doesnt_fit() {
        for budget in [0, 10_000] {
            for start in [
                "\x1b[?1049h",
                "a\r\nb\r\nc\r\nd\r\ne\r\nf\r\ng\x1b[?1049h\x1b[H",
            ] {
                for cursor in ["", "\x1b[H"] {
                    let rows = left(start, cursor, LOWER, budget).expect("rows lost");
                    let kept: Vec<_> = rows.iter().filter(|r| !r.is_empty()).collect();
                    assert_eq!(
                        kept,
                        ["row3 abcdefghijk", "row4 abcdefghijk", "row5 abcdefghijk"]
                    );
                    let rows = left(start, cursor, NARROWER, budget).expect("columns lost");
                    assert_eq!(rows[0], "row0 abc");
                }
            }
        }
    }

    /// The primary one wraps its lines and moves rows into its history. They come back
    /// with the cursor on the last row, and not with it further up, where an agent's is.
    #[test]
    fn the_primary_screen_loses_rows_with_the_cursor_above_the_last() {
        for budget in [0, 10_000] {
            for size in [LOWER, NARROWER] {
                assert_eq!(left("", "", size, budget), None, "{size:?}, {budget}");
                let rows = left("", "\x1b[3;4H", size, budget);
                assert!(rows.is_some(), "{size:?}, {budget}: all there");
            }
        }
    }

    #[test]
    fn a_screen_made_larger_and_put_back_is_as_it_was() {
        for start in ["", "\x1b[?1049h"] {
            for cursor in ["", "\x1b[H", "\x1b[3;4H"] {
                assert_eq!(
                    left(start, cursor, (9, 30), 10_000),
                    None,
                    "{start:?} {cursor:?}"
                );
            }
        }
    }
}
