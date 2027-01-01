//! A pane's scroll mode: browsing its scrollback, and saving it to a file.

use crate::pane::engine::TerminalScreen as _;

impl super::Pane {
    /// True when the user is browsing scrollback history.
    pub const fn is_scrolling(&self) -> bool {
        self.scrolling
    }

    /// The live screen's lines, as [`Self::visible_lines`] has them, wherever the
    /// pane is scrolled to: what its program shows now.
    pub fn live_lines(&self) -> Vec<String> {
        self.with_screen_mut(|s| {
            let at = s.scrollback();
            s.set_scrollback(0);
            let live = s.contents();
            s.set_scrollback(at);
            live.lines().map(String::from).collect()
        })
    }

    /// Enter scroll mode without shifting the view. The mode flag
    /// drives the divider re-colour and tab uppercase that signal
    /// "you've left live view" — shifting the viewport would just
    /// add a jarring jump.
    pub const fn enter_scroll_mode(&mut self) {
        self.scrolling = true;
    }

    /// Exit scroll mode and snap back to live.
    pub fn exit_scroll_mode(&mut self) {
        self.scrolling = false;
        self.scroll_offset = 0;
        self.apply_scroll();
    }

    /// Scroll up (further into history) by `n` lines.
    pub fn scroll_up(&mut self, n: usize) {
        let max = self.max_scrollback();
        self.scroll_offset = self.scroll_offset.saturating_add(n).min(max);
        self.apply_scroll();
    }

    /// Scroll down (toward live) by `n` lines. If we're at the live
    /// position, this is a no-op while still in scroll mode (use
    /// `exit_scroll_mode` to leave).
    pub fn scroll_down_or_exit(&mut self, n: usize) {
        self.scroll_offset = self.scroll_offset.saturating_sub(n);
        self.apply_scroll();
    }

    /// Jump to the oldest line in scrollback.
    pub fn scroll_to_top(&mut self) {
        self.scroll_offset = self.max_scrollback().max(1);
        self.apply_scroll();
    }

    /// Jump back to live view (stays in scroll mode; user must
    /// explicitly `exit_scroll_mode` to leave).
    pub fn scroll_to_bottom(&mut self) {
        self.scroll_offset = 0;
        self.apply_scroll();
    }

    /// Save full scrollback + screen contents to a timestamped file.
    pub fn save_to_file(&self) -> std::io::Result<std::path::PathBuf> {
        // The seam's `contents()` is viewport-only. Walk the full
        // scrollback + live screen via the page-walk in `lines_from_scrollback`.
        let text = self.with_screen_mut(|s| {
            crate::ui::scrollback::lines_from_scrollback(s)
                .into_iter()
                .map(|l| {
                    l.spans
                        .iter()
                        .map(|sp| sp.content.as_ref())
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
                .join("\n")
        });

        let text = text.trim_end().to_string() + "\n";
        crate::fs::saved::save_new(&std::env::current_dir()?, "spyc_pane", &text)
    }

    /// The real maximum scrollback offset: the engine's actual buffered
    /// history length, not a guess. `scrollback_len` probes it via
    /// `set_scrollback(usize::MAX)` + readback (restoring the live offset),
    /// so clamping against it matches what the engine will actually accept —
    /// no phantom offset above the real top.
    fn max_scrollback(&self) -> usize {
        self.with_screen_mut(crate::ui::scrollback::scrollback_len)
    }

    /// Push `scroll_offset` into the engine, then sync it back to the value it
    /// actually clamped to. Without the read-back, `scroll_offset` could sit
    /// *above* the engine's real top (e.g. after `g` set it to a stale 10_000
    /// guess) — then every `scroll_down` just decrements a phantom counter
    /// with no visible movement until it falls back below the real length
    /// (the "scroll-down is dead" / "dead zone after g" dead zone). Keeping
    /// the field equal to the engine's clamp keeps Top/Bot and the key math
    /// honest.
    fn apply_scroll(&mut self) {
        let off = self.scroll_offset;
        let clamped = self.with_screen_mut(|s| {
            s.set_scrollback(off);
            s.scrollback()
        });
        self.scroll_offset = clamped;
    }
}
