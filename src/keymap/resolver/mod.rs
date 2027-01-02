//! Turns keystrokes into actions: the default keymap, counts and multi-key chords
//! (`gg`, the `^a` prefix, marks, the leader), and the continuations the chord
//! hint lists. A user binding wins on a key's first press, never mid-chord.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::action::{Action, ProjectAction};
use super::user::{BoundAction, UserKeymap};

mod groups;
mod hints;
pub use groups::{Fork, HintGroup, KeyFacts};
pub use hints::ChordEntry;

/// State carried between keystrokes while we wait for a multi-key sequence
/// to complete (count prefix, `gg`, future operator-pending, marks, search).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Resolver {
    count: Option<u32>,
    pending: PendingSeq,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum PendingSeq {
    #[default]
    Normal,
    /// Seen a `g`, waiting for a second one (`gg`).
    G,
    /// Seen `m`, waiting for a letter `a-z` to set that mark.
    Mark,
    /// Seen `'`, waiting for a letter `a-z` to jump to that mark.
    JumpMark,
    /// Seen the pane prefix, `^a` or `^w` (the payload says which), waiting for
    /// a pane-command letter (`j`/`k`/`s`/`+`/`-`/`\\`/`c`).
    W(PanePrefix),
    /// Seen uppercase `W`, waiting for a worktree sub-command (l/n/d).
    Worktree,
    /// Seen `y`, waiting for: `y` = take (inventory yank), `p` = yank pane.
    Yank,
    /// Seen uppercase `H`, waiting for a harpoon sub-command:
    /// `1`..`9` = jump to slot, `a` = append, `x` = remove, `h` = open menu.
    Harpoon,
    /// Seen `]`, waiting for a "next" sub-command (`g` git change, `p` pick).
    NextBracket,
    /// Seen `[`, waiting for a "prev" sub-command (`g` git change, `p` pick).
    PrevBracket,
    /// Seen `d`, waiting for the second `d` of the vim-style
    /// `dd` (or `Ndd`) delete chord. Cancels on any other key.
    D,
    /// Seen uppercase `Z`, waiting for the second `Z` of the
    /// vim-style `ZZ` quit chord. Cancels on any other key.
    Z,
    /// Seen `Ctrl-s`, waiting for a second-commander sub-command:
    /// `n` = open a second commander, `x` = close it. (Was `^z`; moved to `^s`
    /// so the commander chord doesn't SIGTSTP a focused shell pane.)
    CtrlS,
    /// Seen the leader (`Space` in list focus, or `^a Space` from pane focus),
    /// waiting for a global/workspace sub-command: `w` worktree submenu,
    /// `p`/`P` project-home jump/set, `s` session info, `?` help, `a` about.
    Leader,
}

/// The key that armed the pane prefix. The two arm the same chord, but each
/// sends itself on `↓`, and only `^w` sends itself on a second `^w`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanePrefix {
    CtrlA,
    CtrlW,
}

impl PanePrefix {
    /// The prefix Ctrl and `c` arm, `c` being `a` or `w` in either case.
    const fn armed_by(c: char) -> Self {
        if matches!(c, 'w' | 'W') {
            Self::CtrlW
        } else {
            Self::CtrlA
        }
    }

    /// The byte the key sends a terminal program.
    pub const fn byte(self) -> u8 {
        match self {
            Self::CtrlA => 0x01,
            Self::CtrlW => 0x17,
        }
    }

    /// The action that sends the key to the pane.
    const fn send(self) -> Action {
        match self {
            Self::CtrlA => Action::PaneSendPrefix,
            Self::CtrlW => Action::PaneSendCtrlW,
        }
    }
}

/// What the resolver produced from the latest keystroke.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolverOutcome {
    /// An action is ready to execute.
    Action(Action),
    /// A user-defined binding carrying inline data (unix cmd, preset pattern, …).
    User(BoundAction),
    /// Waiting for more input (e.g. count digits, or first `g` of `gg`).
    Pending,
    /// Unknown key, no effect.
    Ignored,
}

/// The `]` / `[` chords: each second key, with the jump `]` and then `[`
/// makes on it. The resolver and the chord hint both read it.
const BRACKET_JUMPS: [(&str, Action, Action); 2] = [
    ("g", Action::JumpNextGitChange, Action::JumpPrevGitChange),
    ("p", Action::JumpNextPick, Action::JumpPrevPick),
];

/// The jump a `]` (`next`) or `[` chord's second key names.
fn bracket_jump(next: bool, code: KeyCode) -> Option<Action> {
    BRACKET_JUMPS
        .into_iter()
        .find(|(key, ..)| matches!(code, KeyCode::Char(c) if key.chars().eq([c])))
        .map(|(_, fwd, back)| if next { fwd } else { back })
}

impl Resolver {
    pub fn new() -> Self {
        Self::default()
    }

    /// Non-zero count supplied by user, else 1.
    fn take_count(&mut self) -> usize {
        let n = self.count.take().unwrap_or(0);
        if n == 0 { 1 } else { n as usize }
    }

    const fn reset(&mut self) {
        self.count = None;
        self.pending = PendingSeq::Normal;
    }

    /// True while a multi-key sequence (gg, ma, 'a, Ctrl-W…) is in progress.
    /// Used by the App to decide whether to intercept or forward keys when
    /// the pty pane is focused.
    pub const fn is_pending(&self) -> bool {
        !matches!(self.pending, PendingSeq::Normal)
    }

    /// Whether a count was typed for the next key.
    pub const fn has_count(&self) -> bool {
        self.count.is_some()
    }

    /// Whether the next key ends a leader chord (`Space`, `^a Space`).
    pub const fn in_leader(&self) -> bool {
        matches!(self.pending, PendingSeq::Leader)
    }

    /// Display string for the current pending sequence, or `None` when idle.
    /// Shown in the prompt line so the user knows spyc is waiting for more input.
    /// Enter the leader chord directly, without a key having been pressed.
    ///
    /// The mouse entry point: a right-click is a spyc gesture, so it doesn't need
    /// the `^a` wake-up a keyboard leader requires from a focused pane (`Space` is
    /// literal text to the child; a right-click never is). Idempotent — a second
    /// right-click while already pending leaves it pending rather than nesting.
    pub const fn enter_leader(&mut self) {
        self.pending = PendingSeq::Leader;
    }

    /// Enter `seq` as its key would: the submenu a click on a `Sub` row opens.
    pub const fn enter(&mut self, seq: PendingSeq) {
        self.pending = seq;
    }

    /// The action a click on a menu row naming `action` fires: the pending
    /// count applied where that row's key applies it, and the chord disarmed
    /// as the key leaves it. Inside a chord only `Ndd` reads the count.
    pub fn take_menu_action(&mut self, action: Action) -> Action {
        let action = match action {
            Action::RemovePrompt(_) if self.pending == PendingSeq::D => {
                Action::RemovePrompt(self.count.map(|n| n as usize))
            }
            other => other,
        };
        self.reset();
        action
    }

    /// The count of a `dd` whose first `d` is typed, `None` with none typed
    /// before it.
    #[allow(clippy::option_option)]
    pub fn removal_begun(&self) -> Option<Option<usize>> {
        (self.pending == PendingSeq::D).then(|| self.count.map(|n| n as usize))
    }

    /// Abandon a pending sequence and its count, as a key that continues
    /// nothing does: the end of a chord that comes from no key, such as a
    /// click beside its menu.
    pub const fn cancel(&mut self) {
        self.reset();
    }

    pub fn pending_display(&self) -> Option<String> {
        let prefix = self.count.map_or_default(|n| n.to_string());
        let seq = match self.pending {
            PendingSeq::Normal if self.count.is_some() => "",
            PendingSeq::Normal => return None,
            PendingSeq::G => "g-",
            PendingSeq::Mark => "m-",
            PendingSeq::JumpMark => "'-",
            PendingSeq::W(PanePrefix::CtrlA) => "^a-",
            PendingSeq::W(PanePrefix::CtrlW) => "^w-",
            PendingSeq::Worktree => "W-",
            PendingSeq::Yank => "y-",
            PendingSeq::Harpoon => "H-",
            PendingSeq::NextBracket => "]-",
            PendingSeq::PrevBracket => "[-",
            PendingSeq::D => "d-",
            PendingSeq::Z => "Z-",
            PendingSeq::CtrlS => "^s-",
            PendingSeq::Leader => "leader-",
        };
        Some(format!("{prefix}{seq}"))
    }

    /// Mid-sequence: leader (`Space` / `^a Space`) — the global/workspace menu.
    /// `w` opens the worktree submenu (reusing the `W`-prefix sub-handler so
    /// `Space w l/n/d` == `W l/n/d`); the rest fire directly.
    fn feed_leader(&mut self, ev: KeyEvent) -> ResolverOutcome {
        if matches!(ev.code, KeyCode::Char('w' | 'W')) {
            self.pending = PendingSeq::Worktree;
            return ResolverOutcome::Pending;
        }
        let project = |p| ResolverOutcome::Action(Action::Project(p));
        let out = match ev.code {
            KeyCode::Char('p') => project(ProjectAction::JumpHome),
            KeyCode::Char('P') => project(ProjectAction::SetHomeHere),
            KeyCode::Char('n') => project(ProjectAction::Open),
            KeyCode::Char('x') => project(ProjectAction::Close),
            KeyCode::Char('j') => project(ProjectAction::List),
            KeyCode::Char(' ') => project(ProjectAction::Last),
            KeyCode::Char(']') => project(ProjectAction::Next),
            KeyCode::Char('[') => project(ProjectAction::Prev),
            KeyCode::Char('!') => project(ProjectAction::Attention),
            KeyCode::Char('b') => project(ProjectAction::Board),
            KeyCode::Char('h') => project(ProjectAction::Hosts),
            KeyCode::Char(d @ '1'..='9') => project(ProjectAction::ByIndex(d as u8 - b'0')),
            KeyCode::Char('s' | 'S') => ResolverOutcome::Action(Action::ShowMemory),
            KeyCode::Char('?') => ResolverOutcome::Action(Action::Help),
            KeyCode::Char('a') => ResolverOutcome::Action(Action::About),
            KeyCode::Char('m') => ResolverOutcome::Action(Action::MakeMenu),
            // From the pane `^d` is the program's, so `^a Space d` is the way.
            KeyCode::Char('d') => ResolverOutcome::Action(Action::Detach),
            _ => ResolverOutcome::Ignored,
        };
        self.reset();
        out
    }

    /// Mid-sequence: the `^a` (`^w`) pane prefix, waiting for its command.
    /// Combines screen(1)-style (`^a n` next, `^a p` prev, `^a c` new, `^a k`
    /// kill) with vim-style (`j`/`k` focus, `+`/`-` resize). Matches on the
    /// key *code* whatever the Ctrl modifier: holding Ctrl through the second
    /// key (`^a ^n`) is the natural way to fire the chord fast, and screen
    /// treats it the same as `^a n`. The exceptions are a held-Ctrl `a` and
    /// `w`, below.
    const fn feed_pane_prefix(&mut self, prefix: PanePrefix, ev: KeyEvent) -> ResolverOutcome {
        // `^a Space` → the global leader menu. This is the pane-focus path
        // into it: bare Space can't be intercepted while typing in the pane
        // (it's literal text), so `^a` wakes spyc and Space enters the menu.
        if matches!(ev.code, KeyCode::Char(' ')) {
            self.pending = PendingSeq::Leader;
            return ResolverOutcome::Pending;
        }
        let ctrl = ev.modifiers.contains(KeyModifiers::CONTROL);
        let out = match ev.code {
            // `^a ^a` (prefix prefix) — screen/tmux "last window": jump back to
            // the previously-active tab. Plain `^a a` focuses the left column.
            KeyCode::Char('a' | 'A') if ctrl => ResolverOutcome::Action(Action::PaneLastTab),
            // `^w ^w` — a literal `^w`, a shell's word erase: a key used often,
            // so Ctrl held and `w` tapped twice.
            KeyCode::Char('w' | 'W') if ctrl && matches!(prefix, PanePrefix::CtrlW) => {
                ResolverOutcome::Action(Action::PaneSendCtrlW)
            }
            // Vertical focus — j/J down (to pane), k up (to list/spyc row).
            // `a`/`A` used to alias `j` here; reclaimed below for the
            // a/b file-pane axis (numbers = PTY tabs, letters = file panes).
            KeyCode::Char('j' | 'J') => ResolverOutcome::Action(Action::PaneFocusDown),
            KeyCode::Char('k') => ResolverOutcome::Action(Action::PaneFocusUp),
            // Horizontal file-pane focus (vertical split): a/h → left (a),
            // b/l → right (b). `^a |` / `^a f` alias `^s |` / `^s f`: while
            // the pane owns the keyboard only `^a`/`^w`/`^\` are intercepted
            // (`is_spyc_meta_when_pane_focused`), so without these two the
            // split couldn't be opened or reshaped from the pane at all.
            // `^s` still hosts the whole family for a focused file column.
            KeyCode::Char('a' | 'A' | 'h') => ResolverOutcome::Action(Action::VsplitFocusLeft),
            KeyCode::Char('b' | 'B' | 'l') => ResolverOutcome::Action(Action::VsplitFocusRight),
            KeyCode::Char('|') => ResolverOutcome::Action(Action::VsplitToggle),
            KeyCode::Char('f') => ResolverOutcome::Action(Action::VsplitToggleHeight),
            KeyCode::Char('d' | 'D') => ResolverOutcome::Action(Action::ToggleDim),
            // Tab navigation (screen-style + vim bracket style).
            KeyCode::Char('n' | ']') => ResolverOutcome::Action(Action::PaneNextTab),
            KeyCode::Char('p' | '[') => ResolverOutcome::Action(Action::PanePrevTab),
            KeyCode::Char('c') => ResolverOutcome::Action(Action::PaneNewTab),
            KeyCode::Char('C') => ResolverOutcome::Action(Action::PaneNewTabAskCwd),
            KeyCode::Char('K' | 'x' | 'X') => ResolverOutcome::Action(Action::PaneCloseTab),
            KeyCode::Char(c @ '1'..='9') => {
                ResolverOutcome::Action(Action::PaneTabByIndex(c as u8 - b'0'))
            }
            KeyCode::Char('r') => ResolverOutcome::Action(Action::PaneRenameTab),
            KeyCode::Char('R') => ResolverOutcome::Action(Action::PaneRestartTab),
            KeyCode::Char('F') => ResolverOutcome::Action(Action::PaneForkTab),
            // Pane toggle / resize / scroll.
            KeyCode::Char('\\') => ResolverOutcome::Action(Action::TogglePane),
            KeyCode::Char('+' | '=') => ResolverOutcome::Action(Action::PaneGrow),
            KeyCode::Char('-' | '_') => ResolverOutcome::Action(Action::PaneShrink),
            KeyCode::Char('z' | 'Z') => ResolverOutcome::Action(Action::TogglePaneZoom),
            KeyCode::Char('v' | 'V') => ResolverOutcome::Action(Action::PaneScrollEnter),
            KeyCode::Char('t' | 'T') => ResolverOutcome::Action(Action::OpenThinkingHistory),
            // Send / pipe content to pane.
            KeyCode::Char('s' | 'S') => ResolverOutcome::Action(Action::PaneSendSelection),
            KeyCode::Char('P') => ResolverOutcome::Action(Action::PanePipeContent),
            KeyCode::Char('i' | 'I') => ResolverOutcome::Action(Action::PanePipeInventory),
            // Lines held for the tab's program: in, or gone. A Mac laptop's
            // `delete` is Backspace.
            KeyCode::Char('>') => ResolverOutcome::Action(Action::PaneSendHeld),
            KeyCode::Delete | KeyCode::Backspace => ResolverOutcome::Action(Action::PaneDropHeld),
            KeyCode::Char('u' | 'U') => ResolverOutcome::Action(Action::QuickSelectOpen),
            KeyCode::Char('g' | 'G') => ResolverOutcome::Action(Action::OpenImageGallery),
            KeyCode::Char('.') => ResolverOutcome::Action(Action::PaneContextMenu),
            // `^a ↓` / `^w ↓` — send the prefix that armed the chord to the pane
            // (tmux send-prefix): the child otherwise never receives it, but
            // Claude binds ^a (e.g. expand notes) and a shell ^w.
            KeyCode::Down => ResolverOutcome::Action(prefix.send()),
            // `^a Esc` — a plain `Esc`, past the Claude vim guard (`app::esc_guard`).
            KeyCode::Esc => ResolverOutcome::Action(Action::PaneSendEsc),
            // The one project key reached from inside an agent: two keys, not
            // `^a Space !`'s three.
            KeyCode::Char('!') => {
                ResolverOutcome::Action(Action::Project(ProjectAction::Attention))
            }
            _ => ResolverOutcome::Ignored,
        };
        self.reset();
        out
    }

    /// Feed a key through the resolver, first consulting the user keymap
    /// and falling through to the built-in default bindings.
    pub fn feed(&mut self, ev: KeyEvent, user: &UserKeymap) -> ResolverOutcome {
        // User bindings win at the top level only. Once a chord prefix is
        // pending, the next key completes the chord: a user binding is for a
        // single key, so letting it win there would break every chord built on
        // that key (`map f …` breaking `gf`, `map n …` breaking `^a n`). A
        // user binding for a prefix key itself (`map g …`) still wins, since
        // it fires before the chord can arm.
        if self.pending == PendingSeq::Normal
            && let Some(action) = user.find(&ev)
        {
            self.reset();
            return ResolverOutcome::User(action.clone());
        }
        let ctrl = ev.modifiers.contains(KeyModifiers::CONTROL);

        // Mid-sequence: Ctrl-A / Ctrl-W prefix waiting for a pane command.
        // Runs BEFORE the generic Ctrl block below, which would otherwise eat
        // a held-Ctrl second key (`^a ^n`) as an unknown control code and
        // reset the chord — the "rapid `^a-n` eats the command" regression —
        // and would take a second `^a` or `^w` for a fresh prefix.
        if let PendingSeq::W(prefix) = self.pending {
            return self.feed_pane_prefix(prefix, ev);
        }

        // Mid-sequence: `^s` (vertical-split) prefix waiting for a sub-command —
        // the whole split family: `|` open/close the preview, `r` open it again, `f` flip its
        // height, `n`/`x` the second commander. Matches on the key *code*
        // regardless of Ctrl (so `^s ^n` fires the same as `^s n`), mirroring the
        // `W` block above. Runs before the generic Ctrl block, which would
        // otherwise eat a held-Ctrl second key.
        if self.pending == PendingSeq::CtrlS {
            let out = match ev.code {
                KeyCode::Char('|') => ResolverOutcome::Action(Action::VsplitToggle),
                KeyCode::Char('r' | 'R') => ResolverOutcome::Action(Action::VsplitReopen),
                KeyCode::Char('f' | 'F') => ResolverOutcome::Action(Action::VsplitToggleHeight),
                KeyCode::Char('n' | 'N') => ResolverOutcome::Action(Action::OpenSecondCommander),
                KeyCode::Char('x' | 'X') => ResolverOutcome::Action(Action::CloseSecondCommander),
                _ => ResolverOutcome::Ignored,
            };
            self.reset();
            return out;
        }

        if self.pending == PendingSeq::Leader {
            return self.feed_leader(ev);
        }

        // Control-codes take priority and reset any pending state.
        if ctrl {
            let out = match ev.code {
                // `^d`: detach, leaving spyc running in its session's jar.
                // `^D` too: without the kitty keyboard protocol a terminal
                // sends both as the same byte, so neither can mean quit.
                KeyCode::Char('d' | 'D') => ResolverOutcome::Action(Action::Detach),
                KeyCode::Char('l' | 'L') => ResolverOutcome::Action(Action::Redraw),
                KeyCode::Char('b' | 'B') => ResolverOutcome::Action(Action::PageUp),
                KeyCode::Char('f' | 'F') => ResolverOutcome::Action(Action::PageDown),
                KeyCode::Char('t' | 'T') => ResolverOutcome::Action(Action::PickToggleAll),
                // Ctrl-W starts the pane-command prefix. We used to bind
                // it to `chmod +w`; that went to `!chmod +w %` to free the
                // key for split-nav. Note the match arm below starts the
                // pending sequence and falls through after resetting.
                KeyCode::Char(c @ ('w' | 'W' | 'a' | 'A')) => {
                    self.pending = PendingSeq::W(PanePrefix::armed_by(c));
                    return ResolverOutcome::Pending;
                }
                // Ctrl-s starts the second-commander prefix (^s n open, ^s x
                // close). Chosen over ^z: ^z to the lower pane is SIGTSTP, so
                // reaching for the commander chord while the shell pane is
                // focused would background a running process — ^s is at worst
                // XOFF (recoverable), and frees ^z for real shell suspend.
                KeyCode::Char('s' | 'S') => {
                    self.pending = PendingSeq::CtrlS;
                    return ResolverOutcome::Pending;
                }
                // `^X` (chmod +x) demoted to `:chmod` to free the key.
                KeyCode::Char('r' | 'R') => ResolverOutcome::Action(Action::ReloadConfig),
                // Ctrl-backslash toggles the split pane.
                _ if super::is_ctrl_backslash(ev) => ResolverOutcome::Action(Action::TogglePane),
                _ => ResolverOutcome::Ignored,
            };
            self.reset();
            return out;
        }

        // Mid-sequence: `d` already seen — vim-style delete chord.
        // `dd` (no count) → remove current selection (picks-or-
        //   cursor, same shape as `R`).
        // `Ndd` (count set before the first `d`) → remove cursor +
        //   N-1 entries below, ignoring picks. The count is the
        //   user being explicit about scope.
        // Anything else: cancel the chord silently.
        if self.pending == PendingSeq::D {
            let out = match ev.code {
                KeyCode::Char('d') => {
                    let count = self.count.take().map(|n| n as usize);
                    ResolverOutcome::Action(Action::RemovePrompt(count))
                }
                _ => ResolverOutcome::Ignored,
            };
            self.reset();
            return out;
        }

        // Mid-sequence: `Z` already seen — vim-style quit chord.
        // `ZZ` → Quit (which already auto-saves the session).
        // Anything else: cancel.
        if self.pending == PendingSeq::Z {
            let out = match ev.code {
                KeyCode::Char('Z') => ResolverOutcome::Action(Action::Quit),
                _ => ResolverOutcome::Ignored,
            };
            self.reset();
            return out;
        }

        // Mid-sequence: `g` already seen.
        if self.pending == PendingSeq::G {
            let out = match ev.code {
                KeyCode::Char('g') => ResolverOutcome::Action(Action::GotoFirst),
                KeyCode::Char('d') => ResolverOutcome::Action(Action::GitDiff),
                KeyCode::Char('D') => ResolverOutcome::Action(Action::GitDiffCached),
                KeyCode::Char('u') => ResolverOutcome::Action(Action::GitDiffUnstaged),
                KeyCode::Char('m') => ResolverOutcome::Action(Action::GitDiffBranch),
                KeyCode::Char('M') => ResolverOutcome::Action(Action::GitDiffWholeBranch),
                KeyCode::Char('b') => ResolverOutcome::Action(Action::GitBlame),
                KeyCode::Char('r') => ResolverOutcome::Action(Action::GitRestore),
                KeyCode::Char('f') => ResolverOutcome::Action(Action::GotoFile),
                KeyCode::Char('F') => ResolverOutcome::Action(Action::GotoFileLine),
                KeyCode::Char('V') => ResolverOutcome::Action(Action::Version),
                // `gh` (project home) was dropped — it's now `Space p` (the
                // leader/global menu), which removes the confusing `gh` vs `gw`
                // pair. `gw` (jump to the worktree root) stays as frame nav.
                KeyCode::Char('w') => ResolverOutcome::Action(Action::JumpWorktreeRoot),
                KeyCode::Char('P') => {
                    ResolverOutcome::Action(Action::Project(ProjectAction::SetHomeHere))
                }
                KeyCode::Char('S') => ResolverOutcome::Action(Action::SetStartDirHere),
                KeyCode::Char('B') => ResolverOutcome::Action(Action::OpenTaskViewer),
                KeyCode::Char('p') => ResolverOutcome::Action(Action::ReopenLastBuffer),
                // `gs` (sort reverse → :sort), `gU` (user@host → :whoami), and
                // `gy` (graveyard → :graveyard) were demoted to `:`-only to slim
                // the default map; re-bind via `map KEY command <name>`.
                _ => ResolverOutcome::Ignored,
            };
            self.reset();
            return out;
        }

        // Mid-sequence: uppercase W prefix waiting for a worktree command.
        if self.pending == PendingSeq::Worktree {
            let out = match ev.code {
                KeyCode::Char('l' | 'L') => ResolverOutcome::Action(Action::WorktreeList),
                KeyCode::Char('n' | 'N') => ResolverOutcome::Action(Action::WorktreeNew),
                KeyCode::Char('d' | 'D') => ResolverOutcome::Action(Action::WorktreeDelete),
                _ => ResolverOutcome::Ignored,
            };
            self.reset();
            return out;
        }

        // Mid-sequence: `H` (harpoon) prefix waiting for a sub-command.
        if self.pending == PendingSeq::Harpoon {
            let out = match ev.code {
                KeyCode::Char(c @ '1'..='9') => {
                    ResolverOutcome::Action(Action::HarpoonJump(c as u8 - b'0'))
                }
                KeyCode::Char('a' | 'A') => ResolverOutcome::Action(Action::HarpoonAppend),
                KeyCode::Char('x' | 'X') => ResolverOutcome::Action(Action::HarpoonRemove),
                KeyCode::Char('h') => ResolverOutcome::Action(Action::HarpoonOpenMenu),
                _ => ResolverOutcome::Ignored,
            };
            self.reset();
            return out;
        }

        // Mid-sequence: `[` or `]` waiting for a "next/prev <thing>"
        // sub-command.
        if matches!(
            self.pending,
            PendingSeq::PrevBracket | PendingSeq::NextBracket
        ) {
            let out = bracket_jump(self.pending == PendingSeq::NextBracket, ev.code)
                .map_or(ResolverOutcome::Ignored, ResolverOutcome::Action);
            self.reset();
            return out;
        }

        // Mid-sequence: `y` prefix waiting for a yank sub-command.
        if self.pending == PendingSeq::Yank {
            let out = match ev.code {
                KeyCode::Char('y') => ResolverOutcome::Action(Action::Take),
                KeyCode::Char('p') => ResolverOutcome::Action(Action::YankPrompt),
                KeyCode::Char('P') => ResolverOutcome::Action(Action::YankLastPrompt),
                KeyCode::Char('a') => ResolverOutcome::Action(Action::YankScrollback),
                KeyCode::Char('f') => ResolverOutcome::Action(Action::YankPaths),
                KeyCode::Char('d') => ResolverOutcome::Action(Action::YankDir),
                _ => ResolverOutcome::Ignored,
            };
            self.reset();
            return out;
        }

        // Mid-sequence: `m` (set mark) or `'` (jump to mark) waiting for a letter.
        if matches!(self.pending, PendingSeq::Mark | PendingSeq::JumpMark) {
            let is_set = self.pending == PendingSeq::Mark;
            let out = match ev.code {
                KeyCode::Char(c @ 'a'..='z') => ResolverOutcome::Action(if is_set {
                    Action::SetMark(c)
                } else {
                    Action::JumpMark(c)
                }),
                // '' (single-quote twice) = jump to previous directory.
                KeyCode::Char('\'') if !is_set => ResolverOutcome::Action(Action::JumpPrevDir),
                _ => ResolverOutcome::Ignored,
            };
            self.reset();
            return out;
        }

        // Pane toggle alternate paths: Ctrl-\ as a raw byte with no
        // CONTROL, and F10, an unambiguous fallback for terminals that
        // swallow Ctrl-\ entirely.
        if super::is_ctrl_backslash(ev) || matches!(ev.code, KeyCode::F(10)) {
            self.reset();
            return ResolverOutcome::Action(Action::TogglePane);
        }
        // F9 opens the pane with `claude --resume` to continue the last
        // conversation.
        if matches!(ev.code, KeyCode::F(9)) {
            self.reset();
            return ResolverOutcome::Action(Action::ResumePane);
        }

        match ev.code {
            // Count prefix. Leading zero is a motion (home column) in vi; here
            // we only accept digits after something non-zero.
            KeyCode::Char(c @ '0'..='9') => {
                let digit = u32::from(c as u8 - b'0');
                if digit == 0 && self.count.is_none() {
                    // Treat bare `0` as "start of line" — not meaningful yet; ignore.
                    ResolverOutcome::Ignored
                } else {
                    // Saturate rather than overflow: a pathologically long digit
                    // run (e.g. holding a key) would otherwise panic in debug and
                    // silently wrap in release. A count of u32::MAX is already far
                    // past any real listing, so saturation is harmless.
                    self.count = Some(
                        self.count
                            .unwrap_or(0)
                            .saturating_mul(10)
                            .saturating_add(digit),
                    );
                    ResolverOutcome::Pending
                }
            }

            // Motion — vi.
            KeyCode::Char('h') | KeyCode::Left => {
                let n = self.take_count();
                ResolverOutcome::Action(Action::Left(n))
            }
            KeyCode::Char('j') | KeyCode::Down => {
                let n = self.take_count();
                ResolverOutcome::Action(Action::Down(n))
            }
            KeyCode::Enter => {
                self.reset();
                ResolverOutcome::Action(Action::EnterOrDisplay)
            }
            // `d` is now a chord-arming key (vim parity: `dd` /
            // `Ndd` for delete). Bare `d` was previously an alias
            // for `Enter` (EnterOrDisplay) — that role is now
            // Enter-only.
            KeyCode::Char('d') => {
                self.pending = PendingSeq::D;
                ResolverOutcome::Pending
            }
            // `Z` arms `ZZ` (vim quit). A single `Z` is a no-op
            // unless followed by another `Z`; anything else
            // cancels the chord.
            KeyCode::Char('Z') => {
                self.pending = PendingSeq::Z;
                ResolverOutcome::Pending
            }
            KeyCode::Char('k') | KeyCode::Up => {
                let n = self.take_count();
                ResolverOutcome::Action(Action::Up(n))
            }
            KeyCode::Char('l') | KeyCode::Right => {
                let n = self.take_count();
                ResolverOutcome::Action(Action::Right(n))
            }
            // Space is the leader (global/workspace menu). It used to be a
            // redundant alias for Right (→); `l` / `→` keep that. From pane
            // focus the menu is reached via `^a Space` (see the `W` block) —
            // a bare Space there is literal text for the child.
            KeyCode::Char(' ') => {
                self.pending = PendingSeq::Leader;
                ResolverOutcome::Pending
            }

            KeyCode::PageUp => {
                self.reset();
                ResolverOutcome::Action(Action::PageUp)
            }
            KeyCode::PageDown => {
                self.reset();
                ResolverOutcome::Action(Action::PageDown)
            }

            // gg / G.
            KeyCode::Char('g') => {
                self.pending = PendingSeq::G;
                ResolverOutcome::Pending
            }
            KeyCode::Char('G') => {
                self.reset();
                ResolverOutcome::Action(Action::GotoLast)
            }

            // [g / ]g — jump cursor to prev/next git-changed entry.
            // Bracket pairs are reserved for "next/prev <thing>" jumps,
            // mirroring the [t/]t and [b/]b chords in the pager.
            KeyCode::Char('[') => {
                self.pending = PendingSeq::PrevBracket;
                ResolverOutcome::Pending
            }
            KeyCode::Char(']') => {
                self.pending = PendingSeq::NextBracket;
                ResolverOutcome::Pending
            }

            // Navigation.
            KeyCode::Char('e' | 'v') => {
                self.reset();
                ResolverOutcome::Action(Action::EnterOrEdit)
            }
            KeyCode::Char('u' | '-') => {
                self.reset();
                ResolverOutcome::Action(Action::Climb)
            }
            // `~` and the Home key both still jump to `$HOME`. `H` was
            // formerly an alias here but is now the harpoon chord prefix
            // (`H1`..`H9`, `Ha`, `Hx`, `Hh`); muscle-memory falls back
            // to `gh` (PROJECT_HOME) for the common case anyway.
            KeyCode::Char('~') | KeyCode::Home => {
                self.reset();
                ResolverOutcome::Action(Action::Home)
            }

            // Picks.
            KeyCode::Char('t') => {
                self.reset();
                ResolverOutcome::Action(Action::TogglePick)
            }
            KeyCode::Char('T') => {
                self.reset();
                ResolverOutcome::Action(Action::PickPatternPrompt)
            }

            // Inventory / yank prefix (yy = take, yp = yank pane).
            KeyCode::Char('y') => {
                self.pending = PendingSeq::Yank;
                ResolverOutcome::Pending
            }
            KeyCode::Char('Y') => {
                self.reset();
                ResolverOutcome::Action(Action::Untake)
            }
            KeyCode::Char('p') => {
                self.reset();
                ResolverOutcome::Action(Action::Drop)
            }
            KeyCode::Char('i') => {
                self.reset();
                ResolverOutcome::Action(Action::ToggleInventoryView)
            }
            KeyCode::Char('z') => {
                self.reset();
                ResolverOutcome::Action(Action::EmptyInventory)
            }

            // Ignore mask toggles.
            KeyCode::Char('a') => {
                self.reset();
                ResolverOutcome::Action(Action::ToggleMask(1))
            }
            KeyCode::Char('o') => {
                self.reset();
                ResolverOutcome::Action(Action::ToggleMask(2))
            }

            // Shell-out. `!` captures output into the in-app pager (with
            // ANSI colours preserved); `;` runs in the foreground for
            // interactive tools (vim, htop, etc.).
            KeyCode::Char('!') => {
                self.reset();
                ResolverOutcome::Action(Action::ShellCapturedPrompt)
            }
            KeyCode::Char(';') => {
                self.reset();
                ResolverOutcome::Action(Action::ShellForegroundPrompt)
            }
            KeyCode::Char('$') => {
                self.reset();
                ResolverOutcome::Action(Action::StartShell)
            }

            // Search.
            KeyCode::Char('/') => {
                self.reset();
                ResolverOutcome::Action(Action::SearchPrompt)
            }
            KeyCode::Char('n') => {
                self.reset();
                ResolverOutcome::Action(Action::SearchNext)
            }
            KeyCode::Char('N') => {
                self.reset();
                ResolverOutcome::Action(Action::SearchPrev)
            }

            // Filter.
            KeyCode::Char('=') => {
                self.reset();
                ResolverOutcome::Action(Action::LimitPrompt)
            }

            // Command line.
            KeyCode::Char(':') => {
                self.reset();
                ResolverOutcome::Action(Action::CommandPrompt)
            }

            // Jump.
            KeyCode::Char('J') => {
                self.reset();
                ResolverOutcome::Action(Action::JumpPrompt)
            }

            // Find file (project-wide fuzzy filename picker).
            KeyCode::Char('F') => {
                self.reset();
                ResolverOutcome::Action(Action::FindFile)
            }

            // File operations.
            KeyCode::Char('c') => {
                self.reset();
                ResolverOutcome::Action(Action::CopyPrompt)
            }
            KeyCode::Char('`') => {
                self.reset();
                ResolverOutcome::Action(Action::JumpStartDir)
            }
            KeyCode::Char('m') => {
                // Start of `m{a-z}` set-mark sequence.
                self.pending = PendingSeq::Mark;
                ResolverOutcome::Pending
            }
            KeyCode::Char('\'') => {
                // Start of `'{a-z}` jump-to-mark sequence.
                self.pending = PendingSeq::JumpMark;
                ResolverOutcome::Pending
            }
            KeyCode::Char('R') => {
                self.reset();
                ResolverOutcome::Action(Action::RemovePrompt(None))
            }
            KeyCode::Char('M') => {
                // `m` is the set-mark prefix (vi); move takes uppercase.
                self.reset();
                ResolverOutcome::Action(Action::MovePrompt)
            }
            KeyCode::Char('+') => {
                // Spy uses `N` for mkdir but we reserve `N` for vi's
                // reverse-search. `+` reads intuitively as "add a dir".
                self.reset();
                ResolverOutcome::Action(Action::MakeDirPrompt)
            }
            KeyCode::Char('O') => {
                self.reset();
                ResolverOutcome::Action(Action::NewFilePrompt)
            }
            KeyCode::Char('L') => {
                self.reset();
                ResolverOutcome::Action(Action::LongList)
            }
            // `f` (file type → :filetype) stays `:`-only to keep the map lean.
            KeyCode::Char('S') => {
                self.reset();
                ResolverOutcome::Action(Action::SortCycle)
            }

            // Help overlay.
            KeyCode::Char('?') | KeyCode::F(1) => {
                self.reset();
                ResolverOutcome::Action(Action::Help)
            }

            // `A` (activity monitor → :activity) and `s` (set env → :set)
            // demoted to `:`-only to slim the default map.

            // Git worktree prefix.
            KeyCode::Char('W') => {
                self.pending = PendingSeq::Worktree;
                ResolverOutcome::Pending
            }

            // Harpoon prefix (`H1`..`H9`, `Ha`, `Hx`, `Hh`).
            KeyCode::Char('H') => {
                self.pending = PendingSeq::Harpoon;
                ResolverOutcome::Pending
            }

            // Quit. Lowercase `q` is reserved for future macro recording
            // (see MacroRecordReserved); only `Q` quits via this binding.
            // `ZZ` and `:q` also quit.
            KeyCode::Char('Q') => {
                self.reset();
                ResolverOutcome::Action(Action::Quit)
            }
            KeyCode::Char('q') => {
                self.reset();
                ResolverOutcome::Action(Action::MacroRecordReserved)
            }

            KeyCode::Esc => {
                self.reset();
                ResolverOutcome::Pending
            }

            code => {
                self.reset();
                single_key_action(code).map_or(ResolverOutcome::Ignored, ResolverOutcome::Action)
            }
        }
    }
}

/// The keys that fire one action on their own, with no count and no chord: the
/// rest of [`Resolver::feed`]'s table, which is at its length pin.
const fn single_key_action(code: KeyCode) -> Option<Action> {
    Some(match code {
        // Display / edit in top pane.
        KeyCode::Char('D') => Action::DisplayInPane,
        KeyCode::Char('V') => Action::EditInPane,
        KeyCode::Char('I') => Action::ShowMemory,
        KeyCode::Char('C') => Action::ColorToggle,
        // The menu of the entry under the cursor.
        KeyCode::Char('.') => Action::ContextMenu,
        _ => return None,
    })
}

#[cfg(test)]
pub(super) mod tests;
