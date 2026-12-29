//! Prompt-line key handling: the command/search prompt editor, the vi-style
//! prompt editor, and the history-bucket helpers. Split from key_dispatch.rs.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::state::History;

use crate::app::command_table::setenv_name;
use crate::app::session::EditedHistory;
use crate::app::update::UiMsg;
use crate::app::{App, Effect, HistoryBucket, Mode, Prompt, PromptKind, history_bucket_for};

/// What a prompt's history keeps of `text`: `text`, but a `setenv` line
/// (`setenv [-p] NAME=VALUE`) by its name alone, `setenv NAME`, so Up
/// finds it, the value is written to no history file, and Enter on the line
/// recalled sets nothing until `=VALUE` is added.
fn history_entry(text: &str) -> String {
    match text.strip_prefix("setenv") {
        Some(rest) if rest.starts_with(' ') => format!("setenv {}", setenv_name(rest)),
        _ => text.to_string(),
    }
}

impl App {
    pub(super) fn handle_prompt_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        if let Some(effects) = self.handle_confirm_key(key) {
            return effects;
        }
        // Shell prompts (`!` / `;`) use the vi line editor + history.
        let has_editor = matches!(
            &self.state.mode,
            Mode::Prompting(p) if p.editor.is_some()
        );
        if has_editor {
            return self.handle_vi_prompt_key(key);
        }

        // --- Simple prompts (search, jump, pattern-pick, etc.) ---

        // ^C cancels too (vi muscle memory; same as Esc).
        let ctrl_c =
            matches!(key.code, KeyCode::Char('c')) && key.modifiers.contains(KeyModifiers::CONTROL);
        // Esc cancels; Backspace on an empty buffer cancels too.
        let backspace_on_empty = matches!(key.code, KeyCode::Backspace)
            && matches!(&self.state.mode, Mode::Prompting(p) if p.buffer.is_empty());
        if matches!(key.code, KeyCode::Esc) || backspace_on_empty || ctrl_c {
            self.cancel_prompt();
            return Vec::new();
        }
        if matches!(key.code, KeyCode::Enter) {
            let Mode::Prompting(p) = std::mem::replace(&mut self.state.mode, Mode::Normal) else {
                return Vec::new();
            };
            // Prompt submission is infallible (update wraps it in Ok).
            return self.update(UiMsg::Prompt(p)).unwrap_or_default();
        }

        // (J's history Up/Down used to live here; v1.33.0 promoted
        // J to a vi-line-editor prompt so handle_vi_prompt_key now
        // owns its history navigation alongside the other vi
        // prompts. Other simple prompts don't have history buckets.)

        // Tab completion.
        if matches!(key.code, KeyCode::Tab | KeyCode::Char('\t')) {
            // Extract the buffer before taking &mut self.
            let buffer = if let Mode::Prompting(p) = &self.state.mode {
                p.buffer.clone()
            } else {
                return Vec::new();
            };
            let is_search = matches!(
                &self.state.mode,
                Mode::Prompting(p) if matches!(p.kind, PromptKind::Search { .. })
            );
            if is_search {
                if !buffer.is_empty() {
                    self.state.cur_mut().temp_filter = Some(format!("{buffer}*"));
                    self.state.rebuild_rows_keeping_cursor();
                }
            } else if matches!(
                &self.state.mode,
                Mode::Prompting(p) if p.kind.wants_path_completion()
            ) {
                return self.tab_completes();
            }
            return Vec::new();
        }
        self.clear_tab_preview();

        // Edit the buffer. Scoped borrow so we can run search afterwards.
        {
            let Mode::Prompting(prompt) = &mut self.state.mode else {
                return Vec::new();
            };
            match key.code {
                KeyCode::Backspace => {
                    prompt.buffer.pop();
                }
                KeyCode::Char(c) => {
                    if key.modifiers.contains(KeyModifiers::CONTROL) {
                        match c {
                            'u' | 'U' => prompt.buffer.clear(),
                            'w' | 'W' => {
                                while matches!(prompt.buffer.chars().last(), Some(c) if c.is_whitespace())
                                {
                                    prompt.buffer.pop();
                                }
                                while matches!(prompt.buffer.chars().last(), Some(c) if !c.is_whitespace())
                                {
                                    prompt.buffer.pop();
                                }
                            }
                            _ => {}
                        }
                    } else {
                        prompt.buffer.push(c);
                    }
                }
                _ => {}
            }
        }

        self.follow_search();
        Vec::new()
    }

    /// For an active search, re-run the match incrementally against the original
    /// cursor position, so typing narrows towards a result but backspace widens
    /// again.
    pub(super) fn follow_search(&mut self) {
        let search_info = if let Mode::Prompting(Prompt {
            kind: PromptKind::Search { saved_cursor },
            buffer,
            asked_on,
            ..
        }) = &self.state.mode
        {
            let from = self.state.row_of(asked_on.as_deref(), *saved_cursor);
            Some((from, buffer.clone()))
        } else {
            None
        };
        if let Some((saved, query)) = search_info {
            // Move the FOCUSED column's cursor (`find_match` already searches
            // `cur()`); hardcoding `left` made `/` in `b` scroll `a`.
            if query.is_empty() {
                self.state.cur_mut().cursor.index = saved;
            } else if let Some(i) = self.state.find_match(&query, saved, false) {
                self.state.cur_mut().cursor.index = i;
            }
            let len = self.state.cur().rows.len();
            self.state.cur_mut().cursor.clamp(len);
        }
    }

    /// Resolve a [`HistoryBucket`] to the owning `History`. The split
    /// from [`history_bucket_for`] keeps the kind→bucket decision pure
    /// (and testable) while this side does the `&mut self` projection.
    const fn history_bucket_mut(&mut self, bucket: HistoryBucket) -> &mut History {
        match bucket {
            HistoryBucket::Shell => &mut self.state.history,
            HistoryBucket::PaneCmd => &mut self.state.pane_history,
            HistoryBucket::PaneCwd => &mut self.state.pane_cwd_history,
            HistoryBucket::Jump => &mut self.state.jump_history,
            HistoryBucket::Command => &mut self.state.command_history,
            HistoryBucket::Project => &mut self.state.project_history,
        }
    }

    /// The open prompt's own history, if it keeps one. Each kind has its own:
    /// a line recalled at another would be run there, as `make sync-all` from
    /// `!` would at `:`.
    const fn history_for_prompt(&mut self) -> Option<&mut History> {
        let Mode::Prompting(p) = &self.state.mode else {
            return None;
        };
        match history_bucket_for(&p.kind) {
            Some(bucket) => Some(self.history_bucket_mut(bucket)),
            None => None,
        }
    }

    /// Forget how far back the open prompt had browsed.
    pub(in crate::app) fn end_history_browse(&mut self) {
        if let Some(hist) = self.history_for_prompt() {
            hist.reset_nav();
        }
    }

    /// Handle keys for shell prompts that use the vi line editor.
    pub(super) fn handle_vi_prompt_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        use crate::ui::line_edit::EditResult;

        // Tab completion — intercept before feeding to the editor so we
        // don't depend on the editor's Tab handling (which varies by
        // terminal key delivery).
        if matches!(key.code, KeyCode::Tab | KeyCode::Char('\t')) {
            let wants_path = matches!(
                &self.state.mode,
                Mode::Prompting(p) if p.kind.wants_path_completion()
            );
            if wants_path {
                return self.tab_completes();
            }
            return Vec::new();
        }
        // Non-Tab key ends the Tab cycle — clear the cycle state *and* its
        // paired preview filter together, so the preview doesn't linger behind
        // the prompt (and stays clearable on a later cancel).
        self.clear_tab_preview();

        // ^C in any prompt cancels and returns to normal mode --
        // vi muscle memory. Distinct from Esc only in keystroke,
        // identical in effect.
        if matches!(key.code, KeyCode::Char('c')) && key.modifiers.contains(KeyModifiers::CONTROL) {
            self.cancel_prompt();
            return Vec::new();
        }

        // `!?` and `J?` — when the buffer is empty and the user
        // types '?', immediately open the matching history popup (no
        // Enter needed). Mirrors spy's `J ?` muscle memory and
        // matches the long-standing `!?` shell-history affordance.
        // For `J`, the popup exists at `show_jump_history_popup` but
        // was previously only reachable via `J <Esc> <Space>` — two
        // prerequisites a spy user is unlikely to know.
        //
        // Leave via `cancel_prompt`, not a bare `mode = Normal`: opening the
        // popup abandons the prompt, so the search cursor / pending new-tab
        // state must be restored too. (The Tab preview filter is already
        // cleared by the non-Tab-key handler above.)
        if key.code == KeyCode::Char('?')
            && let Mode::Prompting(Prompt {
                ref kind,
                ref buffer,
                ..
            }) = self.state.mode
            && buffer.is_empty()
        {
            match kind {
                PromptKind::ShellCmdCaptured => {
                    self.cancel_prompt();
                    self.show_history_popup();
                    return Vec::new();
                }
                PromptKind::Jump => {
                    self.cancel_prompt();
                    self.show_jump_history_popup();
                    return Vec::new();
                }
                _ => {}
            }
        }

        // `<Space>` or `?` in Normal mode opens the history popup. The
        // full sequence is `Esc Space` (or `Esc ?`): first Esc enters
        // Normal mode (the standard vi-line-editor behaviour); Space/`?`
        // then asks for the bigger pager view. Reads more naturally
        // than double-Esc and doesn't fight Esc's "back out of
        // something" muscle memory.
        //
        // `?` is included so the `!?` affordance keeps working *after*
        // the user has started browsing history with `Esc k`: the
        // empty-buffer `?` block above only fires on a fresh prompt, so
        // once a command is recalled into the buffer it no longer
        // matches — but in Normal mode `?` is otherwise a no-op in the
        // line editor, so we route it here to the same viewer.
        //
        // Dispatched by prompt kind ([`Self::prompt_history_popup`]): `J`'s
        // jump history, or the history editor over the shell's history for
        // `!`/`;` or `:`'s own for `:`, whose Enter runs the line as that
        // prompt would. Any other prompt opens none; the key is the editor's.
        if matches!(key.code, KeyCode::Char(' ' | '?'))
            && let Some(popup) = self.prompt_history_popup()
        {
            self.cancel_prompt();
            match popup {
                HistoryPopup::Jump => self.show_jump_history_popup(),
                HistoryPopup::Editor(edited) => self.show_history_editor(edited),
            }
            return Vec::new();
        }

        // `→`/`End` on an empty buffer load the suggestion for editing: the
        // keys a shell autosuggestion is taken with, and no-ops otherwise when
        // nothing is typed.
        if matches!(key.code, KeyCode::Right | KeyCode::End)
            && let Mode::Prompting(p) = &mut self.state.mode
            && p.buffer.is_empty()
            && let Some(suggestion) = p.suggestion.clone()
        {
            if let Some(editor) = p.editor.as_mut() {
                editor.set_content_keep_mode(&suggestion);
            }
            p.buffer = suggestion;
            return Vec::new();
        }

        // Feed key to the editor.
        let result = {
            let Mode::Prompting(prompt) = &mut self.state.mode else {
                return Vec::new();
            };
            let editor = prompt.editor.as_mut().expect("checked above");
            let r = editor.feed(key);
            // Sync the buffer for display (prompt.buffer drives rendering).
            prompt.buffer = editor.text();
            r
        };

        match result {
            EditResult::Submit => {
                let Mode::Prompting(mut p) = std::mem::replace(&mut self.state.mode, Mode::Normal)
                else {
                    return Vec::new();
                };
                // An empty buffer is showing the suggestion, so that's what it
                // submits — and what history records.
                if p.buffer.is_empty()
                    && let Some(suggestion) = p.suggestion.take()
                {
                    p.buffer = suggestion;
                }
                // Push to the appropriate history before dispatching.
                // Buckets stay isolated -- shell, pane command, pane
                // cwd, jump destinations, and `:` commands don't
                // cross-pollute each other's Up/Down browse. Same
                // `history_bucket_for` mapping the browse path uses.
                // `push` keeps nothing of an empty line.
                if let Some(bucket) = history_bucket_for(&p.kind) {
                    let hist = self.history_bucket_mut(bucket);
                    hist.push(&history_entry(p.buffer.trim()));
                    hist.reset_nav();
                }
                // Prompt submission is infallible (update wraps it in Ok).
                return self.update(UiMsg::Prompt(p)).unwrap_or_default();
            }
            EditResult::Cancel => self.cancel_prompt(),
            EditResult::HistoryPrev => {
                let current_text = {
                    let Mode::Prompting(p) = &self.state.mode else {
                        return Vec::new();
                    };
                    p.buffer.clone()
                };
                let hist = self.history_for_prompt();
                if let Some(entry) = hist.and_then(|h| h.prev(&current_text)) {
                    let entry = entry.to_string();
                    let Mode::Prompting(p) = &mut self.state.mode else {
                        return Vec::new();
                    };
                    if let Some(ed) = p.editor.as_mut() {
                        ed.set_content_keep_mode(&entry);
                    }
                    p.buffer = entry;
                }
            }
            EditResult::HistoryNext => {
                let Some(hist) = self.history_for_prompt() else {
                    return Vec::new();
                };
                if !hist.is_browsing() {
                    return Vec::new();
                }
                let replacement = match hist.next() {
                    Some(entry) => entry.to_string(),
                    None => hist.stashed().to_string(),
                };
                let Mode::Prompting(p) = &mut self.state.mode else {
                    return Vec::new();
                };
                if let Some(ed) = p.editor.as_mut() {
                    ed.set_content_keep_mode(&replacement);
                }
                p.buffer = replacement;
            }
            // Tab is intercepted before editor.feed() — this arm is
            // only reachable if the editor somehow returns it.
            EditResult::TabComplete | EditResult::Continue => {}
        }
        Vec::new()
    }
}

impl App {
    /// The history popup `Space` or `?` opens from the prompt in view, once
    /// `Esc` has put its line editor in Normal mode (not after `r`, whose
    /// character the key is): `J`'s jump history, the
    /// shell's for a `!` or `;` prompt, `:`'s for `:`, and none for any other.
    fn prompt_history_popup(&self) -> Option<HistoryPopup> {
        let Mode::Prompting(prompt) = &self.state.mode else {
            return None;
        };
        let normal = prompt
            .editor
            .as_ref()
            .is_some_and(|e| e.mode == crate::ui::line_edit::Mode::Normal && !e.awaits_character());
        match prompt.kind {
            _ if !normal => None,
            PromptKind::Jump => Some(HistoryPopup::Jump),
            PromptKind::ShellCmd | PromptKind::ShellCmdCaptured => {
                Some(HistoryPopup::Editor(EditedHistory::Shell))
            }
            PromptKind::Command => Some(HistoryPopup::Editor(EditedHistory::Command)),
            _ => None,
        }
    }
}

/// Which history popup `Esc Space` (or `Esc ?`) opens from a prompt.
enum HistoryPopup {
    /// `J`'s: the directories jumped to.
    Jump,
    /// The history editor over the shell's history or `:`'s.
    Editor(EditedHistory),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_setenv_is_kept_by_its_name() {
        assert_eq!(history_entry("setenv FOO=tok"), "setenv FOO");
        assert_eq!(history_entry("setenv -p  FOO=a=b"), "setenv -p FOO");
        assert_eq!(history_entry("setenv FOO"), "setenv FOO");
        assert_eq!(history_entry("setenv FOO tok"), "setenv FOO");
        assert_eq!(history_entry("setenv -p FOO tok=="), "setenv -p FOO");
        for kept in [
            "setenvx FOO=1",
            "unsetenv FOO",
            "echo setenv FOO=1",
            "set x=1",
        ] {
            assert_eq!(history_entry(kept), kept);
        }
    }

    fn key(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }

    fn shell_prompt_app(kind: PromptKind) -> App {
        let mut app = App::test_app(std::env::temp_dir());
        app.seed_rows(&["alpha", "beta"]);
        app.state.mode = Mode::Prompting(Prompt::shell(kind, "!"));
        app
    }

    /// Simulate the state a Tab-completion preview leaves behind: a cycle
    /// `tab_state` paired with a `temp_filter` that's narrowing the listing.
    fn arm_tab_preview(app: &mut App) {
        app.view.tab_state = Some(crate::app::TabState {
            original_buf: String::new(),
            buf_prefix: String::new(),
            word_base: String::new(),
            matches: vec!["alpha".into(), "beta".into()],
            cycle_index: 0,
        });
        app.state.active_project_mut().left.temp_filter = Some("a*".to_string());
    }

    /// Regression: a non-Tab key ends the Tab cycle, so the paired preview
    /// filter must be cleared with it — not left lingering behind the prompt.
    #[test]
    fn non_tab_key_clears_tab_preview_filter() {
        let mut app = shell_prompt_app(PromptKind::ShellCmd);
        arm_tab_preview(&mut app);
        app.handle_vi_prompt_key(key('x'));
        assert!(app.view.tab_state.is_none(), "tab_state must clear");
        assert!(
            app.state.active_project().left.temp_filter.is_none(),
            "paired Tab-preview filter must clear with the cycle state"
        );
    }

    /// Regression: escaping to the history popup must not leave the Tab-preview
    /// filter (or a stale `tab_state`) behind the popup; the prompt is abandoned.
    #[test]
    fn history_popup_escape_clears_tab_preview() {
        let mut app = shell_prompt_app(PromptKind::ShellCmdCaptured);
        arm_tab_preview(&mut app);
        // Empty buffer + `?` opens the shell-history popup.
        app.handle_vi_prompt_key(key('?'));
        assert!(
            app.state.active_project().left.temp_filter.is_none(),
            "preview filter must not leak past the popup escape"
        );
        assert!(app.view.tab_state.is_none(), "tab_state must not leak");
        assert!(
            matches!(app.state.mode, Mode::Normal),
            "prompt is abandoned when the popup opens"
        );
    }

    fn arrow(app: &mut App, code: KeyCode) {
        app.handle_vi_prompt_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    fn typed(app: &App) -> String {
        match &app.state.mode {
            Mode::Prompting(p) => p.buffer.clone(),
            Mode::Normal => panic!("the prompt closed"),
        }
    }

    /// `Down` with nothing newer to go to (#2783), in each prompt with a history: at
    /// first, and again once `Up` and `Down` have brought back what was typed.
    #[test]
    fn down_keeps_what_is_typed() {
        for kind in [
            PromptKind::ShellCmdCaptured,
            PromptKind::ShellCmd,
            PromptKind::Command,
        ] {
            let mut app = shell_prompt_app(kind);
            app.history_for_prompt().unwrap().push("older");
            app.handle_vi_prompt_key(key('a'));
            arrow(&mut app, KeyCode::Down);
            assert_eq!(typed(&app), "a");
            arrow(&mut app, KeyCode::Up);
            assert_eq!(typed(&app), "older");
            arrow(&mut app, KeyCode::Down);
            assert_eq!(typed(&app), "a");
            app.handle_vi_prompt_key(key('b'));
            arrow(&mut app, KeyCode::Down);
            assert_eq!(typed(&app), "ab");
        }
    }

    /// What is typed on an older line stays there while the prompt is open: the
    /// arrows that leave the line bring it back (#2809). The history keeps the
    /// line as it was run, and the next prompt shows that.
    #[test]
    fn what_is_typed_on_an_older_line_is_kept_while_the_prompt_is_open() {
        for kind in [|| PromptKind::ShellCmd, || PromptKind::Command] {
            let mut app = shell_prompt_app(kind());
            for line in ["one", "two"] {
                app.history_for_prompt().unwrap().push(line);
            }
            app.handle_vi_prompt_key(key('a'));
            arrow(&mut app, KeyCode::Up);
            app.handle_vi_prompt_key(key('2'));
            arrow(&mut app, KeyCode::Up);
            app.handle_vi_prompt_key(key('1'));
            // Nothing is older: the line stays as typed.
            arrow(&mut app, KeyCode::Up);
            assert_eq!(typed(&app), "one1");
            for line in ["two2", "a", "a"] {
                arrow(&mut app, KeyCode::Down);
                assert_eq!(typed(&app), line);
            }
            for line in ["two2", "one1"] {
                arrow(&mut app, KeyCode::Up);
                assert_eq!(typed(&app), line);
            }
            app.cancel_prompt();
            app.state.mode = Mode::Prompting(Prompt::shell(kind(), "!"));
            for line in ["two", "one"] {
                arrow(&mut app, KeyCode::Up);
                assert_eq!(typed(&app), line, "the next prompt");
            }
        }
    }

    /// A prompt left for its history's list while it showed an older line: the next
    /// prompt starts at its own text.
    #[test]
    fn down_keeps_what_is_typed_after_a_prompt_left_for_its_list() {
        let mut app = shell_prompt_app(PromptKind::ShellCmdCaptured);
        app.state.history.push("older");
        arrow(&mut app, KeyCode::Up);
        esc_space(&mut app);
        assert!(matches!(app.state.mode, Mode::Normal), "premise");
        app.state.mode = Mode::Prompting(Prompt::shell(PromptKind::ShellCmdCaptured, "!"));
        app.handle_vi_prompt_key(key('a'));
        arrow(&mut app, KeyCode::Down);
        assert_eq!(typed(&app), "a");
    }

    fn esc_space(app: &mut App) {
        app.handle_vi_prompt_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        app.handle_vi_prompt_key(key(' '));
    }

    /// The control: `Esc Space` in a `!` prompt opens its history.
    #[test]
    fn esc_space_in_a_shell_prompt_opens_its_history() {
        let mut app = App::test_app(std::env::temp_dir());
        app.state.history.push("echo hi");
        app.state.mode = Mode::Prompting(Prompt::shell(PromptKind::ShellCmdCaptured, "!"));
        esc_space(&mut app);
        let title = app.view.project().pager.as_ref().map(|v| v.title.clone());
        assert!(
            title.as_deref().is_some_and(|t| t.starts_with("history")),
            "{title:?}"
        );
    }

    /// A space typed into a `!` command is text: only Normal mode's `Space`
    /// opens the history.
    #[test]
    fn a_space_typed_in_a_shell_prompt_is_text() {
        let mut app = App::test_app(std::env::temp_dir());
        app.state.history.push("echo hi");
        app.state.mode = Mode::Prompting(Prompt::shell(PromptKind::ShellCmdCaptured, "!"));
        app.handle_vi_prompt_key(key('a'));
        app.handle_vi_prompt_key(key(' '));
        assert!(app.view.project().pager.is_none(), "a history popup opened");
        let Mode::Prompting(prompt) = &app.state.mode else {
            panic!("the prompt closed");
        };
        assert_eq!(prompt.buffer, "a ");
    }

    /// Guard the gate: a user-set `=`/`:limit` filter has no paired `tab_state`,
    /// so ordinary prompt editing must NOT wipe it.
    #[test]
    fn user_limit_filter_survives_prompt_editing() {
        let mut app = shell_prompt_app(PromptKind::ShellCmd);
        app.state.active_project_mut().left.temp_filter = Some("*.rs".to_string());
        app.handle_vi_prompt_key(key('x'));
        assert_eq!(
            app.state.active_project().left.temp_filter.as_deref(),
            Some("*.rs"),
            "a user limit filter (no tab_state) must survive editing"
        );
    }
}
