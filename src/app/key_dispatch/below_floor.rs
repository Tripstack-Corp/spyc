//! Input on a terminal below the size a frame is laid out in (#1874). The
//! frame there is one line of notice, so a key or a click would act on a
//! screen nobody can see: only detach answers, as `^d`, `Space d` or, from
//! the pane, `^a Space d`, or as a key bound to detach (`map … detach`),
//! whatever pager, menu or overlay was open when the terminal shrank. A key
//! bound to a script starts nothing, and a script already running carries on.
//! The floor applies where the terminal's keys, pastes and clicks are
//! dispatched, [`App::handle_input`], and where those held for a folder are,
//! [`App::give_held`]; a guard below keeps it there.

use anyhow::Result;
use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

use super::super::modal::Modal;
use super::super::route::{self, RouteSnapshot};
use super::super::{App, Effect};
use crate::keymap::{Action, BoundAction, Resolver, ResolverOutcome, UserKeymap};

impl App {
    /// A key, paste or mouse event from the terminal: the one place the floor
    /// applies. Below it a paste and every mouse event are dropped, a drag
    /// under way ends without finishing, and a key answers only on its way to
    /// detach ([`Self::key_below_the_floor`]).
    pub(in crate::app) fn handle_input(&mut self, event: Event) -> Result<Vec<Effect>> {
        let below = self.frame_too_small();
        let effects = self.disarming_detach(event, |app, event| match event {
            Event::Key(key) if below => app.key_below_the_floor(key),
            Event::Key(key) => app.handle_key(key),
            Event::Paste(_) if below => Ok(Vec::new()),
            Event::Paste(text) => Ok(app.handle_paste(text)),
            Event::Mouse(_) if below => {
                app.abandon_drag();
                Ok(Vec::new())
            }
            Event::Mouse(mouse) => Ok(app.handle_mouse(mouse)),
            _ => Ok(Vec::new()),
        });
        // A prompt it opened is about the list the user sees now.
        self.state.note_asked_on();
        effects
    }

    /// A key or paste that arrived through [`Self::handle_input`] and was held
    /// for a folder, now that the folder is open: what it does, with the floor
    /// as it is now.
    pub(in crate::app) fn give_held(&mut self, event: Event) -> Result<Vec<Effect>> {
        let below = self.frame_too_small();
        let effects = self.disarming_detach(event, |app, event| match event {
            Event::Key(key) if below => app.key_below_the_floor(key),
            Event::Key(key) => app.dispatch_key(key),
            Event::Paste(text) if !below => Ok(app.dispatch_paste(text)),
            _ => Ok(Vec::new()),
        });
        self.state.note_asked_on();
        effects
    }

    /// `key` below the floor. A key that ends a detach chord detaches, and one
    /// that begins or continues a chord arms it, if the chord can still end in
    /// detach. Any other key is dropped and cancels the chord it would have
    /// ended, so nothing it began can finish. A pager, a menu or an overlay
    /// is not drawn, so it takes no key: the key routes as if it were closed
    /// ([`under_the_undrawn`]). A key for the pane's program is dropped, and
    /// a prompt takes only detach. A key bound to a script starts nothing.
    fn key_below_the_floor(&mut self, key: KeyEvent) -> Result<Vec<Effect>> {
        let snap = under_the_undrawn(self.route_snapshot());
        match route::route_input(snap, route::InputKind::Key(key)) {
            route::InputSink::Resolver => {}
            route::InputSink::Prompt => return self.detach_through_prompt(key),
            _ => return Ok(Vec::new()),
        }
        let keymap = &self.state.active_project().user_keymap;
        let mut trial = self.state.resolver.clone();
        let outcome = trial.feed(key, keymap);
        if matches!(outcome, ResolverOutcome::Pending) && !leads_to_detach(&trial, keymap) {
            self.state.resolver.cancel();
            return Ok(Vec::new());
        }
        let by_leader = self.state.resolver.in_leader();
        if !by_leader && detaches_outcome(&outcome) && self.asks_before_detach(key, None) {
            self.state.resolver = trial;
            return Ok(Vec::new());
        }
        match outcome {
            ResolverOutcome::Action(Action::Detach) => {
                self.state.resolver = trial;
                self.dispatch_key_action(Action::Detach, key.code)
            }
            ResolverOutcome::User(bound) if detaches(&bound) => {
                self.state.resolver = trial;
                self.dispatch_key_binding(bound)
            }
            ResolverOutcome::Pending => {
                self.state.resolver = trial;
                Ok(Vec::new())
            }
            ResolverOutcome::Action(_) | ResolverOutcome::User(_) | ResolverOutcome::Ignored => {
                self.state.resolver.cancel();
                Ok(Vec::new())
            }
        }
    }

    /// Whether `outcome`, of `key` alone, detaches and is a first press, which
    /// only asks (`app/detach/asks_first.rs`).
    pub(super) fn only_asks_to_detach(
        &mut self,
        outcome: &ResolverOutcome,
        key: KeyEvent,
        unseen: Option<crate::app::FlashMessage>,
    ) -> bool {
        let asks = detaches_outcome(outcome) && self.asks_before_detach(key, unseen);
        if asks {
            self.clear_chord_hint();
        }
        asks
    }

    /// A key typed into a prompt below the floor. Nothing draws the prompt, a
    /// Lua script's "keep waiting?" among them, so it takes no key, but a key
    /// that detaches on its own (`^d`, or one bound to detach) passes through.
    fn detach_through_prompt(&mut self, key: KeyEvent) -> Result<Vec<Effect>> {
        let mut fresh = self.state.resolver.clone();
        fresh.cancel();
        let outcome = fresh.feed(key, &self.state.active_project().user_keymap);
        if detaches_outcome(&outcome) && self.asks_before_detach(key, None) {
            return Ok(Vec::new());
        }
        match outcome {
            ResolverOutcome::Action(Action::Detach) => {
                self.dispatch_key_action(Action::Detach, key.code)
            }
            ResolverOutcome::User(bound) if detaches(&bound) => self.dispatch_key_binding(bound),
            _ => Ok(Vec::new()),
        }
    }

    /// The terminal grew back above the floor: a chord still pending was typed
    /// where nothing showed it, so it ends here rather than taking the next key
    /// as its end. An open menu stays open.
    pub(super) fn end_blind_chord(&mut self) {
        self.state.resolver.cancel();
        let menu_open = self
            .view
            .chord_hint
            .as_ref()
            .is_some_and(|hint| hint.menu.is_some());
        if !menu_open {
            self.clear_chord_hint();
        }
    }
}

/// `snap` with what nothing draws below the floor closed: a pager, an
/// object's menu and every overlay but a running capture. A key then routes to
/// the region beneath, where detach resolves as on a bare list, and the pane's
/// program, an editor and a capture still own the keys that are theirs.
fn under_the_undrawn(snap: RouteSnapshot) -> RouteSnapshot {
    RouteSnapshot {
        modal: snap.modal.filter(|modal| *modal == Modal::Capture),
        menu_open: false,
        pager_mount: None,
        right_preview_focused: false,
        ..snap
    }
}

/// Whether `bound` is the detach action, as a plain binding or a `:detach`.
fn detaches(bound: &BoundAction) -> bool {
    match bound {
        BoundAction::Plain(action) => *action == Action::Detach,
        BoundAction::Command(line) => line.trim() == "detach",
        _ => false,
    }
}

/// Whether an outcome detaches.
fn detaches_outcome(outcome: &ResolverOutcome) -> bool {
    match outcome {
        ResolverOutcome::Action(action) => *action == Action::Detach,
        ResolverOutcome::User(bound) => detaches(bound),
        ResolverOutcome::Pending | ResolverOutcome::Ignored => false,
    }
}

/// Whether the pending `chord` can still end in detach: one or two more keys
/// detach after it, where the first of them alone would not. `^a` and `Space`
/// can (`^a Space d`, `Space d`); `g` cannot, since `g ^d` detaches only as
/// `^d` alone does.
fn leads_to_detach(chord: &Resolver, keymap: &UserKeymap) -> bool {
    let mut fresh = chord.clone();
    fresh.cancel();
    candidate_keys().any(|first| {
        if detaches_outcome(&fresh.clone().feed(first, keymap)) {
            return false;
        }
        let mut next = chord.clone();
        match next.feed(first, keymap) {
            ResolverOutcome::Pending => {
                candidate_keys().any(|second| detaches_outcome(&next.clone().feed(second, keymap)))
            }
            outcome => detaches_outcome(&outcome),
        }
    })
}

/// Every key a chord could continue with: the printable characters, the
/// control letters and the named keys a binding can take.
fn candidate_keys() -> impl Iterator<Item = KeyEvent> {
    let plain = (' '..='~').map(|c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    let control = ('a'..='z').map(|c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL));
    let named = [
        KeyCode::Esc,
        KeyCode::Enter,
        KeyCode::Tab,
        KeyCode::Backspace,
    ]
    .into_iter()
    .chain((1..=12).map(KeyCode::F))
    .map(|code| KeyEvent::new(code, KeyModifiers::NONE));
    plain.chain(control).chain(named)
}

#[cfg(test)]
mod floor_guard {
    use crate::guard_support::{code_only, production_half, test_module_files};
    use crate::size_guard::{is_test_module, rust_sources};
    use std::path::Path;

    /// The functions that may ask whether the frame fits: input dispatch, the
    /// resize that leaves panes their size, the frame that draws the notice,
    /// and the note that a frame has shown a question. Key, mouse and Lua handling never ask (#1874): the floor is one
    /// rule in one place.
    const ALLOWED: &[(&str, &str)] = &[
        ("src/app/key_dispatch/below_floor.rs", "handle_input"),
        ("src/app/key_dispatch/below_floor.rs", "give_held"),
        ("src/app/key_dispatch/mod.rs", "handle_resize"),
        ("src/app/render/layout.rs", "frame_too_small"),
        ("src/app/render/mod.rs", "render_once"),
        ("src/app/unseen_ends.rs", "note_frame_drawn"),
    ];

    /// The name of the function the byte at `at` sits in.
    fn enclosing_fn(code: &str, at: usize) -> &str {
        let before = &code[..at];
        let start = before.rfind("fn ").map_or(0, |i| i + 3);
        before[start..]
            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .next()
            .unwrap_or_default()
    }

    #[test]
    fn the_floor_is_checked_only_where_input_is_dispatched() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR"));
        let sources = rust_sources(repo);
        let declared = test_module_files(&sources, is_test_module);
        let mut checks = Vec::new();
        for (path, src) in &sources {
            if is_test_module(path) || declared.contains(path) {
                continue;
            }
            let code = code_only(&production_half(src));
            for shape in ["frame_too_small(", "frame_fits("] {
                for (at, _) in code.match_indices(shape) {
                    // The definition, not a check.
                    if code[..at].ends_with("fn ") {
                        continue;
                    }
                    checks.push((path.clone(), enclosing_fn(&code, at).to_string()));
                }
            }
        }
        assert!(
            checks
                .iter()
                .any(|(p, f)| p == ALLOWED[0].0 && f == ALLOWED[0].1),
            "found no floor check in input dispatch: the guard checks nothing ({checks:?})"
        );
        let stray: Vec<_> = checks
            .iter()
            .filter(|(p, f)| !ALLOWED.iter().any(|(ap, af)| p == ap && f == af))
            .collect();
        assert!(
            stray.is_empty(),
            "the floor is checked outside input dispatch: {stray:?}. Key, mouse and Lua \
             handling take input already past App::handle_input"
        );
    }
}
