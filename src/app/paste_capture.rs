//! Capturing what the user pastes into an agent pane.
//!
//! An agent reads the system clipboard *itself* when its paste key arrives —
//! the terminal never carries image bytes — so the keystroke is spyc's only
//! signal, and the moment it passes is the only moment the same image is still
//! there to be read. This module decides whether a given keystroke is that
//! signal; the read itself is an `Effect` handled off-thread.
//!
//! The decision is deliberately narrow. Firing on the wrong key would mean
//! reading (and encoding) the clipboard on a keystroke that meant something
//! else — `^v` is readline's quoted-insert in a shell — so the capture is
//! gated on the focused tab actually running an agent that declares the key.

use crossterm::event::KeyEvent;

use crate::app::{App, Effect, image_ops};

/// The inputs [`capture`] needs, lifted off the live tab so the decision
/// is testable without a pty. `Copy` — same shape as `route.rs`'s snapshot.
#[derive(Clone, Copy, Debug)]
pub struct PasteSnapshot {
    /// The keys the agent uses to paste an image. Empty for a
    /// shell tab or an agent spyc has no verified key for.
    pub paste_keys: &'static [KeyEvent],
    /// Whether the user has left the capture enabled (`[pane]
    /// preview_pasted_images`).
    pub enabled: bool,
    /// Whether the tab's program runs on another host (#2182).
    pub remote: bool,
}

/// What spyc does with an agent's paste key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Capture {
    /// Nothing: the key only forwards.
    None,
    /// Read the clipboard alongside forwarding the key: the agent reads the
    /// same clipboard itself.
    Alongside,
    /// Read the clipboard *instead of* forwarding the key, push the image to
    /// the tab's host and type its path there: a remote agent's own
    /// clipboard read finds nothing on a headless host. Whatever
    /// `preview_pasted_images` says, as the paste itself depends on it.
    Instead,
}

/// What `key` asks of spyc in the focused tab: whether it is the agent's
/// image-paste key, and so whether spyc reads the clipboard alongside
/// forwarding it, or in its place.
///
/// Compares code *and* modifiers: `v` and `^v` are different keystrokes, and
/// matching on the code alone would fire the capture on every letter `v` the
/// user types into a prompt.
pub fn capture(snap: PasteSnapshot, key: KeyEvent) -> Capture {
    let paste = snap
        .paste_keys
        .iter()
        .any(|k| k.code == key.code && k.modifiers == key.modifiers);
    match (paste, snap.remote, snap.enabled) {
        (false, _, _) | (true, false, false) => Capture::None,
        (true, true, _) => Capture::Alongside,
        (true, false, true) => Capture::Alongside,
    }
}

impl App {
    /// A key for the focused tab: forwarded, with the clipboard captured
    /// alongside when it is the agent's paste key, or in its place for a
    /// remote agent.
    pub(crate) fn forward_pane_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        // The agent reads the system clipboard itself on its paste key
        // (the terminal can't carry image bytes), so this is spyc's one
        // chance to keep a copy of what it just took. Purely additive:
        // the key still forwards below, unmodified.
        let (capture, how) = self.plan_clipboard_capture(key);
        // A remote agent's paste key isn't forwarded: spyc pastes the
        // image's far path in its place (`remote_agent`).
        if how == Capture::Instead {
            return capture;
        }
        // Commit prompt tracking only after the input queue accepts it.
        // Clipboard capture rides alongside the key forward, which the
        // Claude vim `Esc` guard may drop (`esc_guard`).
        let mut effects = self.send_pane_key(key);
        effects.extend(capture);
        effects
    }

    /// The capture effect for `key`, if it's the focused agent's paste key.
    /// Empty otherwise — the common case, and cheap: no clipboard access
    /// happens here, only on the worker the effect spawns.
    pub(crate) fn plan_clipboard_capture(&self, key: KeyEvent) -> (Vec<Effect>, Capture) {
        let Some(tabs) = self.runtime.project().pane_tabs.as_ref() else {
            return (Vec::new(), Capture::None);
        };
        let info = tabs.active_info();
        let host = self.active_far_host();
        let snap = PasteSnapshot {
            paste_keys: info.agent().image_paste_keys(),
            enabled: self
                .state
                .active_project()
                .config
                .pane
                .preview_pasted_images,
            remote: host.is_some(),
        };
        let how = capture(snap, key);
        if how == Capture::None {
            return (Vec::new(), how);
        }
        let op = image_ops::ClipboardCaptureOp {
            tab_id: info.id.clone(),
            epoch: self
                .state
                .active_project()
                .pane
                .image_capture_epochs
                .get(&info.id)
                .copied()
                .unwrap_or(0),
            far: host,
        };
        (vec![Effect::CaptureClipboardImage(op)], how)
    }

    /// Drop the focused tab's uncommitted images — its prompt was submitted, so
    /// the agent's transcript is the record from here on.
    pub(crate) fn clear_pending_images_for_active_tab(&mut self) {
        let Some(id) = self
            .runtime
            .project()
            .pane_tabs
            .as_ref()
            .map(|t| t.active_info().id.clone())
        else {
            return;
        };
        self.state
            .active_project_mut()
            .pane
            .pending_images
            .remove(&id);
        let epoch = self
            .state
            .active_project_mut()
            .pane
            .image_capture_epochs
            .entry(id)
            .or_default();
        *epoch = epoch.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyModifiers};

    fn should_capture(snap: PasteSnapshot, key: KeyEvent) -> bool {
        capture(snap, key) != Capture::None
    }

    fn ctrl_v() -> KeyEvent {
        KeyEvent::new(KeyCode::Char('v'), KeyModifiers::CONTROL)
    }

    fn snap(paste_keys: &'static [KeyEvent], enabled: bool) -> PasteSnapshot {
        PasteSnapshot {
            paste_keys,
            enabled,
            remote: false,
        }
    }

    fn remote(paste_keys: &'static [KeyEvent], enabled: bool) -> PasteSnapshot {
        PasteSnapshot {
            remote: true,
            ..snap(paste_keys, enabled)
        }
    }

    /// A remote agent's own clipboard read finds nothing on a headless host,
    /// so spyc pastes in place of the key, whatever the preview switch says.
    #[test]
    fn a_remote_agents_paste_key_is_captured_in_its_place() {
        let claude = crate::agent::detect("claude").image_paste_keys();
        assert_eq!(capture(remote(claude, true), ctrl_v()), Capture::Instead);
        assert_eq!(capture(remote(claude, false), ctrl_v()), Capture::Instead);
        assert_eq!(capture(snap(claude, true), ctrl_v()), Capture::Alongside);
        let plain_v = KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE);
        assert_eq!(capture(remote(claude, true), plain_v), Capture::None);
    }

    /// A remote shell's `^v` is readline's quoted-insert: it forwards.
    #[test]
    fn a_remote_tab_with_no_paste_key_forwards_it() {
        assert_eq!(capture(remote(&[], true), ctrl_v()), Capture::None);
    }

    #[test]
    fn the_agents_paste_key_captures() {
        assert!(should_capture(
            snap(crate::agent::detect("claude").image_paste_keys(), true),
            ctrl_v()
        ));
    }

    /// The bug this guards: matching the code alone would fire a clipboard read
    /// (and a full RGBA encode) on every literal `v` the user types.
    #[test]
    fn a_bare_v_is_not_the_paste_key() {
        let plain_v = KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE);
        assert!(!should_capture(
            snap(crate::agent::detect("claude").image_paste_keys(), true),
            plain_v
        ));
    }

    /// A shell tab declares no paste key — `^v` there is readline's
    /// quoted-insert, and reading the clipboard would be pure waste.
    #[test]
    fn a_tab_with_no_paste_key_never_captures() {
        assert!(!should_capture(snap(&[], true), ctrl_v()));
    }

    #[test]
    fn the_config_switch_turns_it_off() {
        assert!(!should_capture(
            snap(crate::agent::detect("claude").image_paste_keys(), false),
            ctrl_v()
        ));
    }

    /// Sanity on the wiring the decision depends on: claude declares `^v`, agy
    /// declares `^v` and `Alt+v`, and a plain shell declares nothing.
    #[test]
    fn claude_declares_ctrl_v_and_a_shell_declares_nothing() {
        let alt_v = KeyEvent::new(KeyCode::Char('v'), KeyModifiers::ALT);
        assert_eq!(
            crate::agent::detect("claude").image_paste_keys(),
            &[ctrl_v()]
        );
        assert_eq!(
            crate::agent::detect("agy").image_paste_keys(),
            &[ctrl_v(), alt_v]
        );
        assert!(should_capture(
            snap(crate::agent::detect("agy").image_paste_keys(), true),
            ctrl_v()
        ));
        assert!(should_capture(
            snap(crate::agent::detect("agy").image_paste_keys(), true),
            alt_v
        ));
        assert_eq!(crate::agent::detect("zsh").image_paste_keys(), []);
    }
}
