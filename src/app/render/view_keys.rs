//! The keys of the view that has the keyboard, on the prompt row while it is
//! idle and first in `?`: `keymap::view_keys`'s list, as the user has the keys
//! bound, less what would do nothing just now.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::style::Style;
use ratatui::text::{Line, Span};

use crate::app::route::{InputKind, InputSink, RouteSnapshot, route_input};
use crate::app::{App, View, state};
use crate::config::StatusPosition;
use crate::keymap::Action;
use crate::keymap::view_keys::{Does, GAP, KeyView, MARGIN, Shown, fitting};

impl App {
    /// The view a plain key typed now would reach, from the router itself.
    /// `None` where a menu, a pop-up or a `V` editor takes it, whose keys are
    /// its own.
    pub(in crate::app) fn key_view(&self) -> Option<KeyView> {
        let plain = KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE);
        let snap = RouteSnapshot {
            // The chord that opened `?` is over.
            resolver_pending: false,
            ..self.route_snapshot()
        };
        match route_input(snap, InputKind::Key(plain)) {
            InputSink::Resolver => Some(match self.state.cur().view {
                View::Dir => KeyView::List,
                View::Inventory => KeyView::Inventory,
                View::Graveyard => KeyView::Graveyard,
            }),
            InputSink::BottomPane | InputSink::PaneExitedFlash => Some(KeyView::Pane),
            InputSink::PagerKey => Some(KeyView::Pager),
            _ => None,
        }
    }

    /// `view`'s keys that would do what they say now.
    pub(in crate::app) fn keys_shown(&self, view: KeyView) -> Vec<Shown> {
        view.live(&self.state.active_project().user_keymap)
            .filter(|(_, row)| match &row.does {
                Does::Act(action) => self.offers(view, action),
                Does::Own(_) => true,
            })
            .collect()
    }

    /// Whether `action` does what `view` shows it for, as things stand: a mount
    /// refuses some, a zoom pins the keyboard, and of the ways to a pane one
    /// leads there.
    fn offers(&self, view: KeyView, action: &Action) -> bool {
        let pane = &self.state.active_project().pane;
        let tabs = self.runtime.project().pane_tabs.as_ref();
        let zoomed = pane.zoom != state::ZoomTarget::None;
        let open = tabs.is_some();
        match action {
            Action::PaneFocusDown => open && !pane.pane_hidden && !zoomed,
            Action::PaneFocusUp => !zoomed,
            Action::TogglePane => open && pane.pane_hidden,
            Action::PaneNewTab => view == KeyView::Pane || !open,
            Action::PaneNextTab => tabs.is_some_and(|tabs| tabs.len() > 1),
            _ => self.state.mount_refusal(action).is_none(),
        }
    }

    /// What the idle prompt row shows in `width` cells. Nothing with the hints
    /// off, under a full-frame pager, which covers the row, or where a zoomed
    /// pane's status bar has it.
    pub(super) fn view_keys_line(&self, width: u16) -> Option<Line<'static>> {
        let project = self.state.active_project();
        let shares_the_status_bar = project.pane.zoom == state::ZoomTarget::BottomPane
            && project.config.layout.status_position == StatusPosition::Top;
        if !self.key_hints().teaches() || self.modal_pager_open() || shares_the_status_bar {
            return None;
        }
        let view = self.key_view()?;
        if view == KeyView::Pager && self.pager_is_in_a_mode() {
            return None;
        }
        let keys = fitting(self.keys_shown(view), usize::from(width));
        let key_style = Style::default().fg(self.view.theme.status_path);
        let label_style = Style::default().fg(self.view.theme.status_suffix);
        let mut spans = Vec::with_capacity(keys.len() * 3);
        for (i, (key, row)) in keys.into_iter().enumerate() {
            spans.push(Span::raw(" ".repeat(if i == 0 { MARGIN } else { GAP })));
            spans.push(Span::styled(key, key_style));
            spans.push(Span::styled(format!(" {}", row.label), label_style));
        }
        (!spans.is_empty()).then(|| Line::from(spans))
    }

    /// Whether the pager with the keyboard reads its keys as a search, a line
    /// number or a selection's, not as its own.
    fn pager_is_in_a_mode(&self) -> bool {
        self.active_pager_ref().is_some_and(|pager| {
            pager.is_typing_search()
                || pager.jump_buf.is_some()
                || pager.is_visual()
                || pager.is_placement()
        })
    }
}
