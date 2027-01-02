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
use crate::keymap::view_keys::{Does, GAP, KeyView, MARGIN, Shown, ViewKey, fitting};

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
                Does::Own(_) => row.keys != ["O"] || self.has_an_outline(),
            })
            .collect()
    }

    /// Whether `action` does what `view` shows it for, as things stand: a mount
    /// refuses some, a zoom pins the keyboard, of the ways to a pane one leads
    /// there, and a program on the alternate screen has no history.
    fn offers(&self, view: KeyView, action: &Action) -> bool {
        let pane = &self.state.active_project().pane;
        let tabs = self.runtime.project().pane_tabs.as_ref();
        let zoomed = pane.zoom != state::ZoomTarget::None;
        let open = tabs.is_some();
        match action {
            Action::PaneFocusDown => open && !pane.pane_hidden && !zoomed,
            Action::PaneFocusUp => !zoomed,
            Action::TogglePane => open && pane.pane_hidden,
            Action::PaneNewTab => {
                (view == KeyView::Pane || !open) && self.state.place_refusal(action).is_none()
            }
            Action::PaneScrollEnter => self.pane_has_a_history(),
            Action::PaneNextTab => tabs.is_some_and(|tabs| tabs.len() > 1),
            _ => self.state.place_refusal(action).is_none(),
        }
    }

    /// Whether the pager with the keyboard has headings to list.
    fn has_an_outline(&self) -> bool {
        self.active_pager_ref()
            .is_some_and(crate::ui::pager::PagerView::has_outline)
    }

    /// The keys the idle prompt row shows in `width` cells. None with the hints
    /// off, under a full-frame pager, which covers the row, or where a zoomed
    /// pane's status bar has it.
    fn row_keys(&self, width: u16) -> Vec<Shown> {
        let project = self.state.active_project();
        let shares_the_status_bar = project.pane.zoom == state::ZoomTarget::BottomPane
            && project.config.layout.status_position == StatusPosition::Top;
        if !self.key_hints().teaches() || self.modal_pager_open() || shares_the_status_bar {
            return Vec::new();
        }
        let Some(view) = self.key_view() else {
            return Vec::new();
        };
        if view == KeyView::Pager && self.pager_is_in_a_mode() {
            return Vec::new();
        }
        fitting(self.keys_shown(view), usize::from(width))
    }

    /// The menu's key as the status bar names it, beside a prompt row of `width`
    /// cells: the view's own, as the user has it bound, until a menu first
    /// opens, and only where the row's keys don't. A flash or a chord on the row changes
    /// nothing, so the bar doesn't shift as one comes and goes, and nor does it
    /// gain the key under a prompt or a pager over the frame, where `.` opens
    /// no menu.
    pub(super) fn menu_key_on_the_bar(&self, width: u16) -> Option<String> {
        let menu_key = |keys: Vec<Shown>| {
            let opens_it = |row: &ViewKey| {
                matches!(
                    row.does,
                    Does::Act(Action::ContextMenu | Action::PaneContextMenu)
                )
            };
            let row = keys.into_iter().find(|(_, row)| opens_it(row));
            row.map(|(key, _)| key)
        };
        if !self.teaches_the_menu_key() || menu_key(self.row_keys(width)).is_some() {
            return None;
        }
        menu_key(self.keys_shown(self.key_view()?))
    }

    /// The idle prompt row's keys ([`Self::row_keys`]), drawn.
    pub(super) fn view_keys_line(&self, width: u16) -> Option<Line<'static>> {
        let keys = self.row_keys(width);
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
