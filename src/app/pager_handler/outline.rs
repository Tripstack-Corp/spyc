//! The outline beside a markdown page or a diff in the app: its keys, what the
//! user set by hand for every pager, and the page laid out again behind the
//! user's back when the outline or the window leaves its text other room.
//!
//! The last is a worker's work, since a long page takes a while. Till it lands
//! the pager wraps the lines there are, so the page is whole at every moment.
//! [`App::settle_outlines`] compares what each pager in view was last drawn
//! with to what its text is laid out for, so it doesn't matter what changed it.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::PagerView;
use super::file_view::markdown_laid_out;
use crate::app::pager_stream::PagerStreamCmd;
use crate::app::{App, Effect, Wake};
use crate::ui::pager::below::OtherSide;
use crate::ui::pager::panel::{Look, NARROWEST, TEXT_KEEPS};
use crate::ui::room::Room;

/// How many columns `<` and `>` move the edge.
const STEP: u16 = 4;

/// Why the outline of a diff from the history stays as it is.
pub(super) const KEPT: &str = "a diff from the history stays as it was laid out: open it again";

/// What the user set with a key or the mouse, for every pager until spyc quits.
#[derive(Debug, Clone, Copy, Default)]
pub struct OutlineByHand {
    pub open: Option<bool>,
    pub width: Option<u16>,
}

/// A page laid out again, or `None` when its worker stopped short.
pub struct LaidOut {
    id: u32,
    side: Option<Box<OtherSide>>,
}

impl App {
    /// How a pager's outline is to look: as the config says, or as the user
    /// last set it.
    pub(in crate::app) fn outline_look(&self) -> Look {
        let config = &self.state.active_project().config.pager;
        let by_hand = self.view.outline_by_hand;
        Look {
            open: by_hand.open.unwrap_or(config.outline),
            percent: config.outline_width,
            by_hand: by_hand.width,
        }
    }

    /// Have each pager in view show its outline as it is to look.
    pub(in crate::app) fn show_outlines_as_asked(&mut self) {
        let look = self.outline_look();
        for view in self.pagers_in_view().into_iter().flatten() {
            view.outline.look = look;
            if let Some(covered) = view.covered.as_deref_mut() {
                covered.outline.look = look;
            }
        }
    }

    /// The pagers of the project in view that show files.
    fn pagers_in_view(&mut self) -> [Option<&mut PagerView>; 3] {
        let project = self.view.project_mut();
        [
            project.pager.as_mut(),
            project.pager_right.as_mut(),
            project.right_pager.as_mut(),
        ]
    }

    /// The outline's keys: `O`, `Tab`, `<` and `>` anywhere in a pager, and the
    /// ones that move in the outline while it has the keys. What it doesn't
    /// take does what it does in the text.
    pub(super) fn handle_pager_outline(&mut self, key: KeyEvent) -> Option<Vec<Effect>> {
        let view = active_pager_mut!(self)?;
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            // `^v` marks a place in the text, as `V` does.
            let marks = key.code == KeyCode::Char('v');
            view.give_outline_the_keys(view.outline_has_the_keys() && !marks);
            return None;
        }
        if view.picker.is_some() {
            return None;
        }
        let in_it = view.outline_has_the_keys();
        // It lost them where it no longer shows.
        view.give_outline_the_keys(in_it);
        match key.code {
            KeyCode::Char('O') => self.toggle_outline(),
            KeyCode::Tab if in_it => view.give_outline_the_keys(false),
            KeyCode::Tab => {
                let why = no_outline(view);
                view.give_outline_the_keys(why.is_none());
                let keys = "outline: j/k move \u{b7} Enter reads there \u{b7} Tab back";
                view.flash = why.or_else(|| Some(keys.into()));
            }
            KeyCode::Char('<') => self.widen_outline(false),
            KeyCode::Char('>') => self.widen_outline(true),
            KeyCode::Char('j') | KeyCode::Down if in_it => view.move_in_outline(1),
            KeyCode::Char('k') | KeyCode::Up if in_it => view.move_in_outline(-1),
            KeyCode::Char('g') | KeyCode::Home if in_it => view.move_in_outline(isize::MIN),
            KeyCode::Char('G') | KeyCode::End if in_it => view.move_in_outline(isize::MAX),
            KeyCode::Enter if in_it => {
                view.read_in_outline();
                view.give_outline_the_keys(false);
            }
            // A page closed, or a place marked in its text, is read again as
            // text.
            KeyCode::Char('q' | 'Q' | 'V') | KeyCode::Esc => {
                view.give_outline_the_keys(false);
                return None;
            }
            _ => return None,
        }
        Some(Vec::new())
    }

    /// `O`: show or hide the outline, in every pager from here on.
    fn toggle_outline(&mut self) {
        let open = self.outline_look().open;
        let Some(view) = active_pager_mut!(self) else {
            return;
        };
        if view.diff_kept {
            view.flash = Some(KEPT.into());
            return;
        }
        if !view.outline_shows()
            && let Some(why) = no_outline(view).filter(|_| open || !view.has_outline())
        {
            view.flash = Some(why);
            return;
        }
        view.give_outline_the_keys(false);
        if !open && !view.has_room_for_the_outline() {
            view.flash = Some(no_room(view));
        }
        self.view.outline_by_hand.open = Some(!open);
        self.show_outlines_as_asked();
    }

    /// `>` or `<`: the outline a step wider or narrower.
    fn widen_outline(&mut self, wider: bool) {
        let Some(view) = active_pager_mut!(self) else {
            return;
        };
        let Some((now, _)) = view.outline_widths(0) else {
            view.flash = no_outline(view);
            return;
        };
        if view.diff_kept {
            view.flash = Some(KEPT.into());
            return;
        }
        let to = if wider {
            now + STEP
        } else {
            now.saturating_sub(STEP)
        };
        let to = view.outline_widths(to).map_or(now, |(_, to)| to);
        if to == now {
            let how = if wider { "wide" } else { "narrow" };
            view.flash = Some(format!("the outline is as {how} as it gets"));
            return;
        }
        self.view.outline_by_hand.width = Some(to);
        self.show_outlines_as_asked();
    }

    /// Put the pages in that were laid out again, and have a worker lay out
    /// each page in view whose text has other room by now. Whether a view
    /// changed.
    pub(in crate::app) fn settle_outlines(&mut self) -> bool {
        let mut changed = false;
        for LaidOut { id, side } in self.runtime.project_mut().laid_out.drain() {
            let mut side = Some(side);
            self.view.each_pager(|view| {
                if view.is_laid_out_by(id)
                    && let Some(side) = side.take()
                {
                    changed |= view.lay_out_again(side.map(|side| *side));
                }
            });
        }
        // An edge still held may move again.
        if self.view.mouse_selection.is_some() {
            return changed;
        }
        let pager = self.view.project().pager.as_ref();
        if pager.is_some_and(PagerView::diff_has_other_room) {
            self.dispatch_pager_command(PagerStreamCmd::Rerender);
        }
        let first = self.runtime.next_stream_id;
        let asked: Vec<_> = (0..)
            .zip(self.pagers_in_view().into_iter().flatten())
            .filter_map(|(i, view)| {
                let id = first.wrapping_add(i);
                let (text, width) = view.ask_for_the_width(id)?;
                Some((id, text, width))
            })
            .collect();
        for (id, text, width) in asked {
            self.runtime.next_stream_id = id.wrapping_add(1);
            let theme = self.view.theme.clone();
            let cooking = self.start_cooking();
            let laid_out = &self.runtime.project().laid_out;
            let lands = laid_out.sender(self.runtime.pane_wake_tx.clone(), Wake::PagerStream);
            crate::app::landing::spawn_worker(
                lands,
                move || {
                    let _cooking = cooking;
                    let mut room = Room::for_file(text.len());
                    let side = markdown_laid_out(&text, &theme, width, &mut room);
                    LaidOut {
                        id,
                        side: side.ok().map(Box::new),
                    }
                },
                move |_| LaidOut { id, side: None },
            );
        }
        changed
    }
}

/// Why `view` shows no outline, or `None` if it does.
fn no_outline(view: &PagerView) -> Option<String> {
    if view.outline_shows() {
        None
    } else if view.has_diff() && !view.has_outline() {
        Some("no outline: this is one file with one hunk at most".into())
    } else if !view.has_outline() {
        Some("no outline: this has no headings (only rendered Markdown and diffs have one)".into())
    } else if !view.has_room_for_the_outline() {
        Some(no_room(view))
    } else {
        Some("the outline is hidden: O shows it".into())
    }
}

fn no_room(view: &PagerView) -> String {
    let (needs, has) = (TEXT_KEEPS + NARROWEST, view.room());
    format!("no room for the outline: it needs {needs} columns, this has {has}")
}
