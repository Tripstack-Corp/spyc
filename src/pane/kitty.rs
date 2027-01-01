//! Keys for a program that asks for the kitty keyboard protocol (#1176): which
//! process group owns the flags in force, and whether a key goes to the
//! program by them or the legacy way.
//! docs/architecture/panes.md → "Keys for a program that asks for the kitty keyboard protocol".

use super::{Pane, engine};

impl Pane {
    /// The kitty keyboard flags the program pushed, in force on its screen.
    pub fn kitty_keyboard_flags(&self) -> u8 {
        self.modes.get().kitty_flags
    }

    /// Whether the program takes `Shift-PgUp` itself rather than leave it to
    /// open its history (#66): it has the alternate screen, has pushed kitty
    /// keyboard flags or has asked for modified keys, or the tab is starting or
    /// being taken back and what it asked for isn't known yet.
    pub fn takes_its_own_keys(&self) -> bool {
        self.seems_to_take_its_own_keys() || engine::Engine::modify_other_keys(&*self.lock_parser())
    }

    /// [`Self::takes_its_own_keys`] but for modified keys, which only the
    /// engine knows of: this doesn't wait for its lock.
    pub fn seems_to_take_its_own_keys(&self) -> bool {
        let known = !self.starting && self.host.replay_ended();
        !known || self.is_alternate_screen() || self.keys_go_by_kitty()
    }

    /// Whether a key would go by the kitty protocol now ([`kitty_route`]):
    /// flags that another program left on aren't those of the one in front.
    fn keys_go_by_kitty(&self) -> bool {
        let flags = self.kitty_keyboard_flags();
        if flags == 0 {
            return false;
        }
        let front = self.foreground_pgrp();
        kitty_route(flags, self.kitty_owner, front, group_alive).0 == KittyRoute::Kitty
    }

    /// Whether the program would now get `^[` as the lone byte `Esc` is.
    pub fn gets_esc_for_ctrl_bracket(&self) -> bool {
        let waits = self.would_hold_a_key() || self.kitty_answer_pending();
        !waits && !self.keys_go_by_kitty()
    }

    /// After output: a program that just pushed kitty keyboard flags owns them,
    /// and with none in force nobody does. A tab taken back has the owner its
    /// jar names instead ([`Self::take_kitty_answer`]).
    pub(super) fn note_kitty_owner(&mut self) {
        self.take_kitty_answer();
        if self.kitty_keyboard_flags() == 0 {
            self.kitty_owner = None;
            return;
        }
        if self.kitty_owner.is_none() && !self.kitty_answer_pending() {
            self.kitty_owner = self.foreground_pgrp();
        }
    }

    /// `key` by the kitty keyboard protocol, when the program in the
    /// foreground pushed its flags (#1176); `None` sends it the legacy way.
    pub(super) fn kitty_key(&mut self, key: crossterm::event::KeyEvent) -> Option<Vec<u8>> {
        let flags = self.kitty_keyboard_flags();
        if flags == 0 {
            self.kitty_owner = None;
            return None;
        }
        let fg = self.foreground_pgrp();
        let (route, owner) = kitty_route(flags, self.kitty_owner, fg, group_alive);
        self.kitty_owner = owner;
        match route {
            KittyRoute::Legacy => None,
            KittyRoute::EndThenLegacy => {
                engine::Engine::end_kitty_keyboard(&mut *self.lock_parser());
                None
            }
            KittyRoute::Kitty => engine::Engine::encode_kitty_key(&*self.lock_parser(), key),
        }
    }
}

impl Pane {
    /// Whether a taken-back tab still waits for its jar to say who owns the
    /// flags, its answer taken if it has come.
    #[cfg(test)]
    pub fn kitty_owner_pending(&mut self) -> bool {
        self.settle_kitty_answer();
        self.kitty_answer_pending()
    }

    /// Have `group` be the one that pushed the flags in force.
    pub const fn flags_pushed_by(&mut self, group: u32) {
        self.kitty_owner = Some(group);
    }

    /// Whether a taken-back tab's keys wait on its jar's answer: one awaited,
    /// or come but not yet applied to flags that are off until the replay
    /// brings them.
    pub(crate) const fn kitty_answer_pending(&self) -> bool {
        self.kitty_owner_asked.is_some() || self.kitty_owner_named.is_some()
    }

    /// The jar's answer to who owns the flags, taken whenever it has come and
    /// applied once the flags are on here, from the snapshot or the replay: a
    /// group it names is the owner; none, or no answer in the jar's own time
    /// (the asking thread gave up, said when it held up what was typed),
    /// leaves the owner as the pane notes it. Once the pane has replayed to
    /// where the jar was, flags that were off there, or are off now, make the
    /// answer moot: it is dropped, and with it any wait, so no input is ever
    /// held past that. The fact noted at the replay's end counts as well as
    /// the flags now, since the pane may look before that end is noted and
    /// next only once the program has pushed its flags past it (#2029).
    pub(super) fn take_kitty_answer(&mut self) {
        use std::sync::mpsc::TryRecvError;
        if !self.kitty_answer_pending() {
            return;
        }
        if let Some(answer) = &self.kitty_owner_asked {
            match answer.try_recv() {
                Ok(owner) => {
                    self.kitty_owner_named = Some(Answer(owner));
                    self.kitty_owner_asked = None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.kitty_owner_named = Some(Answer(None));
                    self.kitty_owner_asked = None;
                    if !self.held_input.held.is_empty() {
                        self.kitty_note = Some(
                            "its jar didn't say in time who turned the kitty keyboard flags on; \
                             what was typed meanwhile went by the program in front"
                                .into(),
                        );
                    }
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        // The end first: once it is noted, the flags read after it are the
        // replay's or later, never from before the replay was parsed.
        let ended = self.host.replay_ended();
        #[cfg(test)]
        if let Some(hold) = BETWEEN_READS.with(|h| h.borrow_mut().take()) {
            hold();
        }
        let on = self.kitty_keyboard_flags() != 0;
        if ended && (!on || self.host.replay_ended_with_flags_off()) {
            self.kitty_owner_asked = None;
            self.kitty_owner_named = None;
        } else if on && let Some(Answer(Some(owner))) = self.kitty_owner_named.take() {
            self.kitty_owner = Some(owner);
        }
    }
}

#[cfg(test)]
thread_local! {
    /// A test's hold point (#2029): run once in [`Pane::take_kitty_answer`],
    /// between its two reads, the replay's end and the flags.
    pub(super) static BETWEEN_READS: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

/// The jar's answer, come: the group it names, if any.
pub(super) struct Answer(Option<u32>);

/// How a key reaches a pane's program, by [`kitty_route`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum KittyRoute {
    Legacy,
    Kitty,
    /// The flags' owner is gone: pop them, then send this key the legacy way.
    EndThenLegacy,
}

/// Who gets kitty-encoded keys, from the flags in force, the group that pushed
/// them, the pane's foreground group and whether a group is still alive; with
/// the owner to keep.
///
/// SPYC-TRAP(kitty-keys-follow-the-owner): flags outlive a program that
/// crashes or is stopped without popping them, and a shell handed
/// kitty-encoded keys can't read its own Enter. So only the owning group gets
/// them, and the flags are popped once that group is gone. With the foreground
/// unknown (a jar that hasn't said), the program that asked is believed.
pub(super) fn kitty_route(
    flags: u8,
    owner: Option<u32>,
    fg: Option<u32>,
    alive: impl Fn(u32) -> bool,
) -> (KittyRoute, Option<u32>) {
    if flags == 0 {
        return (KittyRoute::Legacy, None);
    }
    match (owner.or(fg), fg) {
        (Some(owner), Some(fg)) if owner != fg => {
            if alive(owner) {
                (KittyRoute::Legacy, Some(owner))
            } else {
                (KittyRoute::EndThenLegacy, None)
            }
        }
        (owner, _) => (KittyRoute::Kitty, owner),
    }
}

/// Whether any process is left in group `pgid`. One that exists but can't be
/// signalled (`EPERM`) is alive.
pub(super) fn group_alive(pgid: u32) -> bool {
    let Some(pid) = i32::try_from(pgid)
        .ok()
        .and_then(rustix::process::Pid::from_raw)
    else {
        return false;
    };
    !matches!(
        rustix::process::test_kill_process_group(pid),
        Err(rustix::io::Errno::SRCH)
    )
}
