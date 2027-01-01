//! What a row of the open which-key popup does once it is clicked or
//! `Enter`ed, and the key named after it.

use crossterm::event::MouseEvent;

use super::{ChordHintLayout, entry_at};
use crate::app::{App, Effect, FrameLayout};
use crate::keymap::live_key::Place;

impl App {
    /// A pager's row: what its key does in the pager, through the same
    /// [`PagerAction`](crate::app::pager_handler::PagerAction), its key named after.
    /// The pager covers the status bar, so while it stays open the hint goes
    /// into it, where the key's own message would.
    fn fire_pager_row(
        &mut self,
        action: crate::app::pager_handler::PagerAction,
        key: Option<String>,
    ) -> Vec<Effect> {
        self.clear_chord_hint();
        let fx = self.apply_pager_action(action);
        self.name_the_key(key, action.describe(), action.name(), None);
        self.relocate_flash_into_pager();
        fx
    }

    /// A command row, clicked or `Enter`ed: run it as typing its command
    /// does, a make target as `:make <target>` and a task as `:fg N`, then
    /// name that command over the pager it opened. A row to edit opens the
    /// `:` line as `:` opens it, holding its command with the cursor after
    /// it, unrun; the line shows the command, so no key is named, and nor is
    /// one for a row that goes to an agent. A row with nothing to run leaves
    /// the menu open.
    fn fire_command_row(
        &mut self,
        run: Option<crate::app::view_state::CommandRow>,
        key: Option<String>,
        label: &str,
    ) -> Vec<Effect> {
        use crate::app::view_state::CommandRow;
        let Some(run) = run else {
            return Vec::new();
        };
        self.clear_chord_hint();
        let (fx, name, unlabelled) = match run {
            CommandRow::Make(run) => {
                self.run_make(&run);
                (Vec::new(), "make".to_string(), "make target")
            }
            CommandRow::Typed(line) => {
                let name = crate::app::command_table::split_name_args(line.trim())
                    .0
                    .to_string();
                (self.dispatch_command(&line), name, "command")
            }
            CommandRow::Edit(line) => return self.open_command_line_holding(line),
            CommandRow::Agent(pane) => return self.go_to_claimer(&pane),
            CommandRow::DropClaims { name, ids } => return self.ask_to_drop_claims(&name, ids),
        };
        let label = if label.is_empty() { unlabelled } else { label };
        self.name_the_key(key, label, &name, None);
        self.relocate_flash_into_pager();
        fx
    }

    /// Open the `:` line as `:` opens it, holding `line` with the cursor
    /// after it, unrun.
    pub(in crate::app::mouse) fn open_command_line_holding(&mut self, line: String) -> Vec<Effect> {
        let fx = self
            .apply(&crate::keymap::Action::CommandPrompt)
            .unwrap_or_else(|e| {
                self.state.flash_error(format!("{e:#}"));
                Vec::new()
            });
        self.set_prompt_text(line);
        fx
    }

    /// The open which-key popup laid out on `frame` exactly as the renderer
    /// lays it out over `layout`.
    pub(in crate::app) fn chord_hint_drawn(
        &self,
        layout: &FrameLayout,
        frame: ratatui::layout::Rect,
    ) -> Option<ChordHintLayout> {
        let hint = self.view.chord_hint.as_ref()?;
        hint.laid_out(
            frame,
            layout.divider.map(|r| r.y),
            layout.vdivider.map(|r| r.x),
        )
    }

    /// Whether `ev` is on the open which-key popup, laid out exactly as the
    /// renderer lays it out, and the entry under the pointer there, if any.
    pub(in crate::app::mouse) fn chord_menu_at(
        &self,
        layout: &FrameLayout,
        frame: ratatui::layout::Rect,
        ev: MouseEvent,
    ) -> (bool, Option<usize>) {
        let Some(menu) = self.chord_hint_drawn(layout, frame) else {
            return (false, None);
        };
        let on = menu
            .rect
            .contains(ratatui::layout::Position::new(ev.column, ev.row));
        (on, entry_at(&menu, ev.column, ev.row))
    }

    /// Name `key`, the key a fired row stands for, unless the user has learned
    /// it (`menu_hints`): as the flash when the action said nothing, else in
    /// front of what the action said, so its own message, an error especially,
    /// still shows. `label` is cleaned where it is shown: a make row's is the
    /// Makefile's comment. `key` is the row's key as the menu shows it: a make
    /// row's target name is cleaned where the row is built (`make_menu`).
    pub(in crate::app::mouse) fn name_the_key(
        &mut self,
        key: Option<String>,
        label: &str,
        name: &str,
        before: Option<String>,
    ) {
        let Some(key) = key else {
            return;
        };
        if !self.names_the_key(name) {
            return;
        }
        match self.state.flash.as_mut() {
            Some(said) if Some(&said.text) != before.as_ref() => {
                said.text = format!("{key} · {}", said.text);
            }
            _ => self
                .state
                .flash_info(format!("{key}  {}", spyc_jar::clean::shown_name(label))),
        }
    }

    /// A click on entry `index` of the open which-key popup: what the row's key
    /// would do, through the key's own path. A range row (`1-9`) can't say
    /// which member, so it names its keys and leaves the menu open for them.
    pub(in crate::app) fn fire_chord_row(&mut self, index: usize) -> Vec<Effect> {
        use crate::app::HintEntry;
        use crate::keymap::ChordEntry;
        if self.closed_a_menu_of_elsewhere() {
            return Vec::new();
        }
        // The entry, and the key that does the same, named once the row has
        // fired, so it can be typed next time.
        let Some((entry, key, label)) = self.view.chord_hint.as_ref().and_then(|hint| {
            let (keys, label) = hint.rows.get(index)?;
            let entry = hint.entries.get(index)?.clone();
            let key = crate::keymap::menu::key_hint(hint.prefix, keys);
            // An object's menu shows each row's key as the user has it bound;
            // a chord's popup, the defaults the chord completes.
            let key = match &entry {
                HintEntry::Chord(ChordEntry::Act(_, action)) if hint.menu.is_none() => {
                    self.key_now(&key, action, Place::Chord)
                }
                _ => Some(key).filter(|key| !key.is_empty()),
            };
            Some((entry, key, label.clone()))
        }) else {
            return Vec::new();
        };
        // A row fired is its key typed, and a key clears the status bar's
        // message (`handle_key`): what shows after is the row's own, never one
        // left from before and taken into a pager as the row's answer.
        self.state.flash = None;
        let entry = match entry {
            HintEntry::Pager(action) => return self.fire_pager_row(action, key),
            HintEntry::Command(run) => return self.fire_command_row(run, key, &label),
            HintEntry::Chord(entry) => entry,
        };
        match entry {
            ChordEntry::Act(_, action) => {
                let label = action.describe();
                let name = action.canonical_name();
                let may = self.state.may_click(&action);
                let action = self.state.resolver.take_menu_action(action);
                self.clear_chord_hint();
                if !may {
                    return Vec::new();
                }
                let fx = self
                    .update(crate::app::update::UiMsg::Action(action))
                    .unwrap_or_else(|e| {
                        self.state.flash_error(format!("{e:#}"));
                        Vec::new()
                    });
                self.name_the_key(key, label, name, None);
                fx
            }
            ChordEntry::Sub(_, _, seq) => {
                self.state.resolver.enter(seq);
                // Drawn now, not after the keyboard's hesitation delay: the
                // user is already reading a menu.
                self.clear_chord_hint();
                self.view.chord_hint_due = Some(std::time::Instant::now());
                Vec::new()
            }
            ChordEntry::Range(keys, _) => {
                self.state
                    .flash_info(format!("{keys}: type the one you want"));
                Vec::new()
            }
        }
    }
}
