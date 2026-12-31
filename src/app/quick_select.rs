//! Quick Select (`^a u`): snapshot the visible pane, label every
//! matched URL / path / git-sha / IP / custom pattern, and install a
//! key-intercepting overlay that yanks (or, in capitals, opens, or with Ctrl
//! types into the tab) the picked match. Extracted verbatim from `app/mod.rs` (the
//! impl-extraction sweep). The open / key-handler / overlay-render
//! entry points are `pub` (called from `actions` / `key_dispatch` /
//! `render`); the dispatch / yank / url helpers are module-internal.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;

use super::clipboard::SaidIn;
use super::{App, Effect, PaneInput, PaneTarget};
use crate::agent::{chrome, detect_rules};
use crate::pane::AgentActivity;
use crate::pane::quick_select::{Intent, Match};
use crate::state::sessions::AgentKind;

impl App {
    /// `^a u` — enter Quick Select. Snapshot the visible pane,
    /// scan for matches across the built-in + user patterns,
    /// assign labels, and install the picker as a key-intercepting
    /// overlay. Bails with a flash if there's nothing pickable, or if the
    /// live pane isn't drawn: a picker with unseen labels would take the next
    /// keys, and one could copy or open something.
    pub fn open_quick_select(&mut self) {
        use crate::pane::quick_select::{QuickSelect, assign_labels, build_patterns, scan};
        if self.runtime.project().pane_tabs.is_some() && self.in_view_tab().is_none() {
            self.state.flash_error("quick select: the pane isn't shown");
            return;
        }
        if self.view.project().scroll_pager.is_some() {
            // `Esc` is the scrollback's only while the keyboard is on it.
            let leave = if self.state.pane_focused() {
                "Esc"
            } else {
                "^a j, then Esc,"
            };
            self.state.flash_error(format!(
                "quick select labels the live pane: press {leave} to leave the scrollback first"
            ));
            return;
        }
        let Some(tabs) = self.runtime.project_mut().pane_tabs.as_mut() else {
            self.state.flash_error("quick select: pane is closed");
            return;
        };
        // Always scan the *visible* viewport — labels must land on
        // text the user can see.
        let mut shown = tabs.active().shown();
        let agent = tabs.active_info().agent();
        if matches!(
            agent.kind(),
            crate::state::sessions::AgentKind::Codex | crate::state::sessions::AgentKind::Agy
        ) && !tabs.active().is_scrolling()
        {
            shown.rows.truncate(agent.output_len(&shown.rows));
        }
        let patterns = build_patterns(&self.state.active_project().config.scan_patterns);
        let mut matches = scan(&shown, &patterns);
        if matches.is_empty() {
            self.state.flash_info("quick select: no matches in view");
            return;
        }
        assign_labels(&mut matches, shown.from);
        self.view.quick_select = Some(QuickSelect {
            matches,
            tab: tabs.active_info().id.clone(),
            pending_first: None,
            intent: Intent::default(),
        });
        self.view.needs_full_repaint = true;
    }

    /// Key handler for the Quick Select overlay. Owns input until
    /// the picker exits. Bindings:
    ///   `q` / `Esc`            — exit, no action
    ///   one-letter labels      — commit immediately
    ///   uppercase one-letter   — commit with "open" intent
    ///   two-letter labels      — first key narrows, second commits;
    ///                            uppercase anywhere = open intent
    ///   Ctrl with either       — commit with "type" intent
    ///   a letter of no label   — ignored; as a second letter, exits
    pub fn handle_quick_select_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let Some(qs) = self.view.quick_select.as_mut() else {
            return Vec::new();
        };

        let close = |this: &mut Self| {
            this.view.quick_select = None;
            this.view.needs_full_repaint = true;
        };

        if key.code == KeyCode::Esc {
            close(self);
            return Vec::new();
        }
        let reports = crate::terminal::keyboard_enhancement_supported();
        let Some((c, ctrl)) = letter_of(key, reports) else {
            return Vec::new();
        };

        // `q`/`Q` always exits — labels never use it (alphabet check
        // covered in unit test) so this is unambiguous.
        if c.eq_ignore_ascii_case(&'q') && qs.pending_first.is_none() {
            close(self);
            return Vec::new();
        }

        // Either letter of a label says what for.
        let intent = if ctrl {
            Intent::Type
        } else if c.is_ascii_uppercase() {
            Intent::Open
        } else {
            qs.intent
        };
        let typed: String = (qs.pending_first.into_iter())
            .chain([c.to_ascii_lowercase()])
            .collect();
        // No label begins another, so a whole one is that match's alone.
        if let Some(m) = qs.matches.iter().find(|m| m.label == typed).cloned() {
            let tab = std::mem::take(&mut qs.tab);
            close(self);
            return self.dispatch_quick_select(&m, intent, tab);
        } else if qs.pending_first.is_some() {
            close(self);
        } else if qs.matches.iter().any(|m| m.label.starts_with(&typed)) {
            qs.pending_first = typed.chars().next();
            qs.intent = intent;
        }
        Vec::new()
    }

    /// Route a picked match to the right action, given user
    /// intent. See the action matrix in `docs/features/pane.md` ("Quick Select").
    fn dispatch_quick_select(&mut self, m: &Match, intent: Intent, tab: String) -> Vec<Effect> {
        let kind_label = m.kind.label().to_string();
        // The kind × intent decision is the pure `quick_select_action`; this
        // method only executes the chosen (impure) action.
        match quick_select_action(m, intent) {
            QsAction::Yank => self.yank_quick_select(&m.text, &kind_label),
            QsAction::OpenUrl(url) => self.open_url_or_flash(&url),
            QsAction::JumpPath(path) => self.jump_to_pane_path(&path),
            QsAction::GitShow(sha) => self.open_git_show_pager(&sha),
            // IPv4 and template-less Custom: fall back to yank with a hint
            // that explains why nothing else happened.
            QsAction::YankNoHandler => {
                let ok = format!("yanked {kind_label} (no open handler)");
                self.copy_and_say(m.text.clone(), ok, SaidIn::Status);
            }
            QsAction::Type => return self.type_quick_select(&m.text, &kind_label, tab),
        }
        Vec::new()
    }

    fn yank_quick_select(&mut self, text: &str, kind_label: &str) {
        let ok = format!("yanked {kind_label}: {}", preview(text));
        self.copy_and_say(text.to_owned(), ok, SaidIn::Status);
    }

    /// Paste `text` to the tab `tab`, whose screen it was on, and send nothing
    /// after it: the user goes on typing or presses Enter.
    fn type_quick_select(&mut self, text: &str, kind_label: &str, tab: String) -> Vec<Effect> {
        if let Some(why) = self.takes_no_match(&tab) {
            self.state
                .flash_error(format!("the {kind_label} wasn't typed: {why}"));
            return Vec::new();
        }
        vec![Effect::SendToPane {
            target: PaneTarget::Tab(tab),
            input: PaneInput::Paste {
                text: text.chars().filter(|c| !c.is_control()).collect(),
            },
            on_ok: Some(format!("typed {kind_label}: {}", preview(text))),
            err_prefix: Some("quick select"),
        }]
    }

    /// Why a match isn't typed at the program in `tab` now. An agent that asks
    /// something could take it for the answer, as it could one that reads a
    /// paste as keys. The screen is read as it is now, not as it was labelled.
    fn takes_no_match(&self, tab: &str) -> Option<&'static str> {
        let Some((_, entry)) = self.runtime.tab_of_pane(tab) else {
            return Some("its tab has gone");
        };
        let info = &entry.info;
        // Of one on another host, the command alone tells.
        let agent = match info.agent() {
            agent if agent.kind() == AgentKind::Other => info.named_agent(),
            agent => agent,
        };
        let blocked = |said| said == Some(AgentActivity::Blocked);
        let lines = entry.pane.visible_lines();
        let on_screen = detect_rules::scan(&lines, agent.detection_rules()).map(|(state, _)| state);
        if blocked(info.reported.as_ref().map(|report| report.status))
            || blocked(info.said_activity())
            || blocked(on_screen)
        {
            return Some("the agent asks something, and it could answer that");
        }
        if !agent.takes_text(&lines) {
            return Some(
                "the agent's input box isn't on the screen, and it could answer a question",
            );
        }
        // Of what spyc has no rule for, or doesn't know for an agent, as in a tab
        // of `cd api && claude`. Claude's own box said enough above.
        if agent.kind() != AgentKind::Claude && chrome::choices_shown(&lines) {
            return Some("a list of choices is on the screen, and it could pick one");
        }
        // Not known to be on is as good as off: only a tab in a jar knows the two apart.
        (agent.kind() != AgentKind::Other && entry.pane.known_paste_mode() != Some(true))
            .then_some("the agent takes no paste now")
    }

    /// Hand `target` to the system handler via the `open` crate
    /// (cross-platform: macOS `open`, Linux `xdg-open`, Windows
    /// `start`). The crate spawns the launcher as a detached child
    /// and returns immediately, so the system handler never blocks
    /// our event loop.
    fn open_url_or_flash(&mut self, url: &str) {
        match open::that_detached(url) {
            Ok(()) => {
                let preview: String = url.chars().take(80).collect();
                let ellipsis = if url.len() > 80 { "…" } else { "" };
                self.state
                    .flash_info(format!("opening: {preview}{ellipsis}"));
            }
            Err(e) => self.state.flash_error(format!("open: {e:#}")),
        }
    }

    /// Close the picker once the tab it labelled isn't the one that is drawn, as
    /// when that tab has closed: its labels are on nothing that is shown, and
    /// it would go on taking the keys.
    pub(super) fn settle_quick_select(&mut self) {
        let Some(picker) = self.view.quick_select.as_ref() else {
            return;
        };
        let tabs = self.runtime.project().pane_tabs.as_ref();
        let drawn = self.in_view_tab().is_some()
            && tabs.is_some_and(|tabs| tabs.active_info().id == picker.tab);
        if !drawn {
            self.view.quick_select = None;
            self.view.needs_full_repaint = true;
        }
    }

    /// Render label overlay on top of the pane. Drawn after the
    /// pane widget so labels paint over the live terminal grid; small
    /// inverted-colour cells next to each match's start position.
    pub fn render_quick_select_overlay(&self, frame: &mut Frame, pane_rect: ratatui::layout::Rect) {
        use ratatui::style::{Color, Modifier, Style};
        let Some(qs) = self.view.quick_select.as_ref() else {
            return;
        };
        let label_style = Style::default()
            .fg(Color::Black)
            .bg(self.view.theme.pick)
            .add_modifier(Modifier::BOLD);
        let pending_style = Style::default()
            .fg(Color::Black)
            .bg(self.view.theme.prompt_prefix)
            .add_modifier(Modifier::BOLD);
        for m in &qs.matches {
            // Skip labels that would render outside the pane rect.
            // (Matches whose row exceeded the pane height are
            // possible if the snapshot happened to be longer than
            // the visible region — defensive.)
            if m.row >= pane_rect.height as usize || m.col >= pane_rect.width as usize {
                continue;
            }
            // 2-letter narrowing: labels that begin with another letter
            // go; those that don't are highlighted (the user sees their
            // narrowing land).
            let style = if let Some(first) = qs.pending_first {
                if m.label.starts_with(first) {
                    pending_style
                } else {
                    Style::default().fg(self.view.theme.status_suffix)
                }
            } else {
                label_style
            };
            let text = if let Some(first) = qs.pending_first {
                if m.label.starts_with(first) {
                    // Show only the *second* letter, since the
                    // first is already committed.
                    m.label.chars().nth(1).map(|c| c.to_string())
                } else {
                    None
                }
            } else {
                Some(m.label.clone())
            };
            let Some(text) = text else { continue };
            // At the right edge, as far left as its letters need to be seen.
            let width = (text.len() as u16).min(pane_rect.width);
            let label_rect = ratatui::layout::Rect {
                x: pane_rect.x + (m.col as u16).min(pane_rect.width - width),
                y: pane_rect.y + m.row as u16,
                width,
                height: 1,
            };
            // A wide character that the label begins in the middle of would be
            // drawn over its first letter.
            if label_rect.x > pane_rect.x
                && let Some(before) = frame
                    .buffer_mut()
                    .cell_mut((label_rect.x - 1, label_rect.y))
                && crate::ui::display_width(before.symbol()) > 1
            {
                before.set_char(' ');
            }
            // Over the program's own backgrounds, which mono may draw as it
            // draws the label's.
            for (position, letter) in label_rect.positions().zip(text.chars()) {
                if let Some(cell) = frame.buffer_mut().cell_mut(position) {
                    let bg = style.bg.unwrap_or_default();
                    let over = self.view.theme.mark(cell.style(), bg);
                    cell.set_char(letter).set_style(over.patch(style));
                }
            }
        }
    }
}

/// The letter that `key` types and whether Ctrl was held with it. A terminal
/// that `reports` no keys sends `^i` as Tab and `^m` as Enter.
const fn letter_of(key: KeyEvent, reports: bool) -> Option<(char, bool)> {
    match key.code {
        KeyCode::Char(c) => Some((c, key.modifiers.contains(KeyModifiers::CONTROL))),
        KeyCode::Tab if !reports => Some(('i', true)),
        KeyCode::Enter if !reports => Some(('m', true)),
        _ => None,
    }
}

/// `text` as a message says it.
fn preview(text: &str) -> String {
    let start: String = text.chars().take(60).collect();
    let ellipsis = if start.len() < text.len() { "…" } else { "" };
    format!("{start}{ellipsis}")
}

/// What a picked Quick Select match should do, given the user's intent
/// (lowercase = yank, uppercase = open, Ctrl = type). Split out of `dispatch_quick_select`
/// as a pure decision so the whole action matrix is unit-testable without
/// touching the clipboard / OS opener / git.
#[derive(Debug, PartialEq, Eq)]
enum QsAction {
    /// Copy the match text to the clipboard.
    Yank,
    /// Hand a URL to the system opener.
    OpenUrl(String),
    /// Navigate spyc to a filesystem path.
    JumpPath(String),
    /// Open `git show <sha>` in the pager.
    GitShow(String),
    /// No opener for this kind (IPv4, template-less custom) — yank + hint.
    YankNoHandler,
    /// Paste the match to the tab it was on.
    Type,
}

/// The Quick Select action matrix. Lowercase intent always yanks; uppercase
/// opens per kind — URL → opener, path → navigate, SHA → git show, custom
/// with a `url_template` → the filled URL — and kinds with no opener fall
/// back to a yank-with-hint.
fn quick_select_action(m: &Match, intent: Intent) -> QsAction {
    use crate::pane::quick_select::MatchKind;
    match intent {
        Intent::Copy => return QsAction::Yank,
        Intent::Type => return QsAction::Type,
        Intent::Open => {}
    }
    match &m.kind {
        MatchKind::Url => QsAction::OpenUrl(m.text.clone()),
        MatchKind::Path => QsAction::JumpPath(m.text.clone()),
        MatchKind::GitSha => QsAction::GitShow(m.text.clone()),
        MatchKind::Custom {
            url_template: Some(t),
            ..
        } => QsAction::OpenUrl(t.replace("{}", &m.text)),
        MatchKind::Ipv4 | MatchKind::Custom { .. } => QsAction::YankNoHandler,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pane::quick_select::MatchKind;

    fn m(kind: MatchKind, text: &str) -> Match {
        Match {
            text: text.to_string(),
            kind,
            label: "a".to_string(),
            row: 0,
            col: 0,
        }
    }

    #[test]
    fn a_plain_label_copies_and_ctrl_types_whatever_it_is() {
        for kind in [
            MatchKind::Url,
            MatchKind::Path,
            MatchKind::GitSha,
            MatchKind::Ipv4,
        ] {
            assert_eq!(
                quick_select_action(&m(kind.clone(), "x"), Intent::Copy),
                QsAction::Yank
            );
            assert_eq!(
                quick_select_action(&m(kind, "x"), Intent::Type),
                QsAction::Type
            );
        }
    }

    /// Tab and Enter are letters only in a terminal that can't tell them from
    /// `^i` and `^m`.
    #[test]
    fn tab_and_enter_are_keys_of_their_own_where_the_terminal_reports_them() {
        let key = |code, with| KeyEvent::new(code, with);
        for (code, letter) in [(KeyCode::Tab, 'i'), (KeyCode::Enter, 'm')] {
            let bare = key(code, KeyModifiers::NONE);
            assert_eq!(letter_of(bare, false), Some((letter, true)));
            assert_eq!(letter_of(bare, true), None);
            let held = key(KeyCode::Char(letter), KeyModifiers::CONTROL);
            assert_eq!(letter_of(held, true), Some((letter, true)));
        }
        let plain = key(KeyCode::Char('a'), KeyModifiers::NONE);
        assert_eq!(letter_of(plain, true), Some(('a', false)));
    }

    #[test]
    fn uppercase_opens_per_kind() {
        assert_eq!(
            quick_select_action(&m(MatchKind::Url, "https://e.com"), Intent::Open),
            QsAction::OpenUrl("https://e.com".to_string())
        );
        assert_eq!(
            quick_select_action(&m(MatchKind::Path, "/tmp/x"), Intent::Open),
            QsAction::JumpPath("/tmp/x".to_string())
        );
        assert_eq!(
            quick_select_action(&m(MatchKind::GitSha, "abc123"), Intent::Open),
            QsAction::GitShow("abc123".to_string())
        );
    }

    #[test]
    fn uppercase_custom_with_template_fills_the_url() {
        let kind = MatchKind::Custom {
            name: "JIRA".to_string(),
            url_template: Some("https://j/browse/{}".to_string()),
        };
        assert_eq!(
            quick_select_action(&m(kind, "PROJ-42"), Intent::Open),
            QsAction::OpenUrl("https://j/browse/PROJ-42".to_string())
        );
    }

    #[test]
    fn uppercase_kinds_without_an_opener_yank_with_hint() {
        assert_eq!(
            quick_select_action(&m(MatchKind::Ipv4, "1.2.3.4"), Intent::Open),
            QsAction::YankNoHandler
        );
        let kind = MatchKind::Custom {
            name: "X".to_string(),
            url_template: None,
        };
        assert_eq!(
            quick_select_action(&m(kind, "v"), Intent::Open),
            QsAction::YankNoHandler
        );
    }
}
