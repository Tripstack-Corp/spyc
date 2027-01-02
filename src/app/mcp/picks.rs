//! The MCP tools that change what the focused column marks and shows: its
//! filter and its picks. A chord half typed at the list ends, since the key that
//! ends it was to act on what was there before.

use crate::app::App;
use crate::mcp_cmd::McpResponse;

impl App {
    /// `set_filter`: in the focused column.
    pub(super) fn mcp_set_filter(&mut self, pattern: Option<String>) -> McpResponse {
        if let Some(refused) = self.no_picks_while_opening() {
            return refused;
        }
        self.end_chord_of(self.state.focused_side());
        match pattern {
            Some(ref p) if p.is_empty() => self.state.cur_mut().temp_filter = None,
            Some(p) => self.state.cur_mut().temp_filter = Some(p),
            None => self.state.cur_mut().temp_filter = None,
        }
        self.state.rebuild_rows_keeping_cursor();
        let count = self.state.cur().rows.len();
        // An agent's pattern, so cleaned before it is flashed (#1868).
        let label = self
            .state
            .cur()
            .temp_filter
            .as_deref()
            .map_or_else(|| "(cleared)".to_owned(), spyc_jar::clean::shown_name);
        self.state.flash_info(format!("[mcp] filter: {label}"));
        self.write_context();
        McpResponse::Ok {
            message: format!("filter applied, {count} items visible"),
        }
    }

    /// `pick_files`: in the focused column, among its folder's entries.
    pub(super) fn mcp_pick_files(&mut self, patterns: &[String]) -> McpResponse {
        if let Some(refused) = self.no_picks_while_opening() {
            return refused;
        }
        if let Some(why) = self.state.refused_there("pick files") {
            return McpResponse::Error { message: why };
        }
        self.end_chord_of(self.state.focused_side());
        // Collect matches first (immutable borrow of the focused
        // commander's entries), then insert — `cur()`/`cur_mut()` borrow
        // all of `state`, so iterating entries while inserting picks in
        // the same loop would alias. Targets the FOCUSED column.
        let mut errors = Vec::new();
        let mut to_pick: Vec<std::path::PathBuf> = Vec::new();
        for pat_str in patterns {
            match glob::Pattern::new(pat_str) {
                Ok(pat) => {
                    for e in &self.state.cur().listing.entries {
                        if pat.matches(&e.name) {
                            to_pick.push(e.path.clone());
                        }
                    }
                }
                Err(e) => errors.push(format!("{pat_str}: {e}")),
            }
        }
        if !errors.is_empty() {
            return McpResponse::Error {
                message: format!("invalid patterns: {}", errors.join(", ")),
            };
        }
        let total = to_pick.len();
        for path in &to_pick {
            self.state.cur_mut().picks.insert(path);
        }
        let next_gen = self.state.cur().list_generation.wrapping_add(1);
        self.state.cur_mut().list_generation = next_gen;
        self.state.flash_info(format!(
            "[mcp] picked {}",
            crate::words::counted(total, "file")
        ));
        self.write_context();
        McpResponse::Ok {
            message: format!(
                "picked {}, {} total",
                crate::words::counted(total, "file"),
                self.state.cur().picks.len()
            ),
        }
    }

    /// `clear_picks`: in the focused column.
    pub(super) fn mcp_clear_picks(&mut self) -> McpResponse {
        self.end_chord_of(self.state.focused_side());
        let count = self.state.cur().picks.len();
        self.state.cur_mut().picks.clear();
        let next_gen = self.state.cur().list_generation.wrapping_add(1);
        self.state.cur_mut().list_generation = next_gen;
        self.state.flash_info("[mcp] picks cleared");
        self.write_context();
        McpResponse::Ok {
            message: format!("cleared {}", crate::words::counted(count, "pick")),
        }
    }
}
