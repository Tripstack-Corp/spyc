//! What a tab shows: the state its dot has, what a blocked one waits on, and
//! its label, cleaned, with the mark an exit adds to it.

use std::time::Instant;

use super::{AgentActivity, TabInfo};
use crate::agent::status_hook::Background;

impl TabInfo {
    /// The activity its dot shows: a done the user hasn't seen keeps its teal
    /// `■` after the report decays to idle, until the tab is `seen` (in view,
    /// `App::in_view_tab`).
    pub fn shown_activity(&self, seen: bool) -> AgentActivity {
        if self.unseen_done.is_some() && !seen && self.activity == AgentActivity::Idle {
            AgentActivity::Done
        } else {
            self.activity
        }
    }

    /// What the tab's live `blocked` report waits on
    /// ([`super::ReportedStatus::blocked_on`]), else what a blocked screen shows it
    /// waiting on ([`Self::scrape_waits_on`]): a wait the agent draws with no
    /// hook of its own.
    pub fn blocked_on(&self) -> Option<&str> {
        self.reported
            .as_ref()
            .and_then(|r| r.blocked_on.as_deref())
            .or_else(|| {
                self.scrape_waits_on
                    .filter(|_| matches!(self.scrape_status, Some((AgentActivity::Blocked, _))))
            })
            .or_else(|| {
                self.program
                    .blocked_on()
                    .map(crate::pane::engine::BlockedOn::label)
            })
    }

    /// What a blocked tab waits for, as the ping, the HUD and `Space !` show
    /// it: [`Self::blocked_on`], then what the tool acts on when the report
    /// holds that (`Bash · Run the test suite`).
    pub fn waiting_for(&self) -> Option<std::borrow::Cow<'_, str>> {
        let label = self.blocked_on()?;
        let detail = self
            .reported
            .as_ref()
            .and_then(|r| r.blocked_detail.as_ref());
        Some(detail.map_or(std::borrow::Cow::Borrowed(label), |detail| {
            std::borrow::Cow::Owned(format!("{label} · {}", detail.as_str()))
        }))
    }

    /// The background work the tab's agent says it has running (#2427): what
    /// Antigravity's latest statusline shows, else what the turn end its hook
    /// last reported listed. `None` for an agent that doesn't say, as one does
    /// not once a prompt has begun its next turn. Claude's `Notification` is
    /// about the turn before it, so it changes nothing.
    pub fn background(&self) -> Option<Background> {
        let line = self.statusline.as_ref().map(|(line, _)| line);
        if let Some(agy) = line.and_then(|line| line.agy.as_ref()) {
            let helpers = agy.subagents.iter().filter(|s| s.running).count();
            return Some(Background {
                shells: 0,
                helpers: u32::try_from(helpers).unwrap_or(u32::MAX),
                other: agy.task_count,
            });
        }
        let events = self.recent_hook_events.iter().rev();
        events
            .map(|(event, ..)| event)
            .find(|event| event.hook_event_name != "Notification")?
            .background()
    }

    /// Time `new`, the state the walk at `now` settled on, from when it began.
    /// A done report that decays to idle ends nothing: the agent has been at
    /// rest since its turn finished. A new state ends a "later"
    /// ([`super::Later`]), and a second request or finish begins a state of its
    /// own, though no walk saw the agent leave the first. `guessed`: `new` was
    /// read from output alone, which a redraw makes too, so over a finish the
    /// user hasn't seen it begins nothing. Returns whether a state began.
    pub fn settle_state(&mut self, new: AgentActivity, guessed: bool, now: Instant) -> bool {
        use AgentActivity::{Blocked, Done, Error, Idle};
        let rests = matches!(self.state_since, Some((Done | Idle, _)));
        if guessed && rests && self.unseen_done.is_some() {
            return false;
        }
        let again = matches!(new, Blocked | Done | Error) && self.state_news != self.later.news();
        match self.state_since {
            Some((was, since)) if (was == new && !again) || (was, new) == (Done, Idle) => {
                self.state_since = Some((new, since));
                return false;
            }
            // The report that said so again has been counted as news.
            Some((was, _)) if was == new => {}
            _ => self.later.heard(),
        }
        self.state_since = Some((new, now));
        self.state_news = self.later.news();
        true
    }

    /// When the state last settled on began; `None` before the first walk.
    pub fn state_began(&self) -> Option<Instant> {
        self.state_since.map(|(_, since)| since)
    }

    /// The tab's label as the tab bar, a question or a flash shows it
    /// ([`shown_label`]).
    pub fn shown_label(&self) -> String {
        self.label.shown()
    }
}

/// What a `!` capture's title starts with, its command after it.
pub const CAPTURED: &str = "! ";

/// A `!` capture's or task's `title` as a message names it, and as the label
/// of a tab made of it: a command by its program alone, as a tab's own label
/// is, never its settings or arguments. A task made of a tab has that tab's
/// label.
pub fn task_name(title: &str) -> String {
    title.strip_prefix(CAPTURED).map_or_else(
        || title.to_string(),
        |command| CAPTURED.to_string() + &crate::shell::assignments::program_name(command),
    )
}

/// A tab's label as the tab bar, a question or a flash shows it (#1868):
/// cleaned and cut there, never where it is set, since the label is data
/// other code compares. One naming a path is cut at its front, so the
/// program's name at its end still shows. A `!` command, a capture's label or
/// one that a session an earlier spyc saved has, is [`shown_command`].
pub fn shown_label(label: &str) -> String {
    if let Some(command) = label.strip_prefix(CAPTURED) {
        return shown_command(command);
    }
    if label.contains('/') {
        spyc_jar::clean::shown_path(label, spyc_jar::clean::NAME_AT_MOST)
    } else {
        spyc_jar::clean::shown_name(label)
    }
}

/// The label of a tab or capture of `command`, with no value of its settings.
/// It is cut at its end, whatever path it names, but a program's path alone at
/// its front, as a tab's is. The mark of an exit stays whole.
fn shown_command(command: &str) -> String {
    use spyc_jar::clean::{AT_LEAST, NAME_AT_MOST, shown, shown_path};
    use unicode_width::UnicodeWidthStr as _;

    let program = strip_exit_suffix(command);
    let mark = shown(&command[program.len()..], NAME_AT_MOST);
    let marked = if mark.is_empty() { 0 } else { 1 + mark.width() };
    // Text too wide for a mark is the command's own.
    let (program, mark, room) = match NAME_AT_MOST.checked_sub(marked) {
        Some(room) if room >= CAPTURED.len() + AT_LEAST => (program.as_str(), mark, room),
        _ => (command, String::new(), NAME_AT_MOST),
    };
    let program = crate::shell::assignments::without_values(program);
    let one_word = !program.trim().contains(char::is_whitespace);
    let label = if one_word && program.contains('/') {
        CAPTURED.to_string() + &shown_path(&program, room - CAPTURED.len())
    } else {
        shown(&(CAPTURED.to_string() + &program), room)
    };
    if mark.is_empty() {
        label
    } else {
        format!("{label} {mark}")
    }
}

/// Strip the ` [exited <N>]` suffix that [`super::PaneTabs::mark_exited`]
/// appends to dead-tab labels for display purposes. Returns the
/// label unchanged if no suffix is present.
///
/// Why this exists: the exit-status display is *runtime UI state*,
/// not persistent identity. Session save serializes
/// `TabEntry::info.label`, so without stripping, a tab that exited
/// at any point during the session ends up with a `[exited N]`
/// suffix glued onto its name in the JSON. On `spyc -r` the tab
/// respawns alive but the saved label is reapplied verbatim — the
/// user sees their freshly-running `htop` tagged "exited 0" until
/// they manually rename it (reported: "htop is actually still
/// running - the status is stale from resuming the session").
///
/// Callers apply this at both save and restore boundaries: save
/// strips so new sessions land clean; restore strips defensively
/// so older session files heal automatically the next time they
/// load.
pub fn strip_exit_suffix(label: &str) -> String {
    // mark_exited writes ` [exited N]`, where N is a decimal code,
    // `signal` and its number, a signal's name, or `?` (`exit_suffix`). The
    // marker substring " [exited " is reserved (any user-set label
    // containing it is recovering display behaviour they likely
    // didn't intend anyway), and the suffix is always at the *end*
    // of the label.
    if let Some((base, _)) = label.rsplit_once(" [exited ")
        && label.ends_with(']')
    {
        return base.to_string();
    }
    let words = crate::pane::jar::Lost::ALL.map(crate::pane::jar::Lost::label);
    for word in words.into_iter().chain([crate::pane::jar::EXIT_UNKNOWN]) {
        if let Some(base) = label.strip_suffix(&format!(" [{word}]")) {
            return base.to_string();
        }
    }
    label.to_string()
}

/// A saved tab's `label` as the tab restored from it has it, and as a message
/// names it: with no exit mark ([`strip_exit_suffix`]), and with no value of
/// its `command`'s settings where the label is that command or its first word,
/// which an earlier spyc labelled a tab with.
pub fn restored_label(label: &str, command: &str) -> String {
    use crate::shell::assignments::{program_name, program_word, without_values};
    let label = strip_exit_suffix(label);
    if program_word(command) == Some(label.as_str()) {
        program_name(command)
    } else if label == command {
        without_values(command)
    } else {
        label
    }
}

/// The number in an exit status's signal text: a jar's `signal N`, or
/// macOS's `strsignal` text, `Terminated: 15`. Linux's has none.
pub(in crate::pane) fn signal_number(text: &str) -> Option<i32> {
    text.strip_prefix("signal ")
        .or_else(|| text.rsplit_once(": ").map(|(_, n)| n))?
        .trim()
        .parse()
        .ok()
}

/// What a closed tab's label adds: `exited N`; for a program a signal ended,
/// `exited signal N`, or its name where the number isn't known, `exited
/// Killed`; or for a jarred program
/// whose jar went or ended its lease, or couldn't learn how it ended, why
/// there's no exit to show.
pub(super) fn exit_suffix(status: Option<&portable_pty::ExitStatus>) -> String {
    let signal = status.and_then(portable_pty::ExitStatus::signal);
    let lost = crate::pane::jar::Lost::ALL
        .into_iter()
        .find(|l| signal == Some(l.label()));
    match (lost, status) {
        (Some(l), _) => l.label().to_string(),
        (None, _) if signal == Some(crate::pane::jar::EXIT_UNKNOWN) => {
            crate::pane::jar::EXIT_UNKNOWN.to_string()
        }
        (None, Some(s)) => match (signal, signal.and_then(signal_number)) {
            (_, Some(n)) => format!("exited signal {n}"),
            (Some(name), None) => format!("exited {name}"),
            (None, None) => format!("exited {}", s.exit_code()),
        },
        (None, None) => "exited ?".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// A `!` command is known by how it begins, whatever path it names further
    /// on.
    #[test]
    fn a_command_that_names_a_path_is_cut_at_its_end() {
        let command = "! echo $$ $(pwd -P) >> /private/tmp/a-folder-of-a-test/starts; exec cat";
        let shown = shown_label(command);
        assert!(shown.starts_with("! echo $$ $(pwd -P) >> /"), "{shown}");
        assert!(shown.ends_with(" more chars)"), "{shown}");
        assert!(!shown.contains("exec cat"), "{shown}");
    }

    #[test]
    fn a_long_command_shows_no_setting() {
        let command = "! TOKEN=hunter2 make KEY=hunter2 -C /private/tmp/a-folder-of-a-test/src all";
        let shown = shown_label(command);
        assert!(shown.starts_with("! TOKEN=… make KEY=… -C /"), "{shown}");
        assert!(shown.ends_with(" more chars)"), "{shown}");
        assert!(!shown.contains("hunter2"), "{shown}");
    }

    /// A program's path is known by its end.
    #[test]
    fn a_path_is_cut_at_its_front() {
        let shown =
            shown_label("/private/tmp/a-folder-of-a-test/with/another/one/in/it/bin/claude");
        assert!(shown.starts_with("(+"), "{shown}");
        assert!(shown.ends_with("/bin/claude"), "{shown}");
    }

    /// An ended tab says so however long its command is: `mark_exited` adds the
    /// mark behind the whole label.
    #[test]
    fn a_long_command_that_ended_still_says_so() {
        let long = "make -C /private/tmp/a-folder-of-a-test/with/more/in/it/src all";
        for (command, begins) in [
            (long.to_string(), "! make -C /private"),
            (format!("TOKEN='hunter2 {long}"), "! TOKEN=…"),
            ("cargo test ".repeat(8), "! cargo test"),
        ] {
            for mark in ["[exited 2]", "[exited signal 15]"] {
                let shown = shown_label(&format!("! {command} {mark}"));
                assert!(shown.starts_with(begins), "{shown}");
                assert!(shown.ends_with(mark), "{shown}");
                assert!(!shown.contains("hunter2"), "{shown}");
            }
        }
    }

    /// The label a task's tab has: its program alone, known by its end.
    #[test]
    fn a_program_named_by_a_long_path_shows_its_name() {
        let title =
            "! /private/tmp/a-folder-of-a-test/with/more/in/it/target/debug/server --port 1";
        let label = task_name(title);
        for mark in ["", " [exited 1]"] {
            let shown = shown_label(&format!("{label}{mark}"));
            assert!(shown.starts_with("! (+"), "{shown}");
            assert!(shown.ends_with(&format!("/server{mark}")), "{shown}");
        }
    }

    /// Whatever a `! ` label holds, a user's own name for a tab among them, it
    /// fits, and cleaned again it is the same.
    #[test]
    fn any_command_label_fits_and_reads_the_same_twice() {
        use unicode_width::UnicodeWidthStr as _;
        let wide = "\u{6f22}".repeat(30);
        for label in [
            "! ".to_string(),
            "!  ".to_string(),
            "! notes".to_string(),
            "!  [exited 0]".to_string(),
            "! ~/src/a/long/name/a/user/gave/a/tab/of/their/own/with/many/parts".to_string(),
            format!("! {wide}"),
            format!("! /{wide}/{wide}"),
            format!("! A=\"{wide}"),
            format!("! {} [exited 0]", "/x".repeat(40)),
            format!("! x [exited {wide}]"),
            format!("! /{wide} [exited \u{1b}[31m]"),
        ] {
            let shown = shown_label(&label);
            assert!(shown.width() <= spyc_jar::clean::NAME_AT_MOST, "{shown}");
            assert_eq!(spyc_jar::clean::shown_name(&shown), shown);
        }
        assert_eq!(shown_label("! notes"), "! notes");
        assert_eq!(shown_label("! notes [exited 0]"), "! notes [exited 0]");
    }

    /// A state is timed from when it began, not from each walk that sees it.
    /// A done's decay to idle keeps its time; a turn after that starts anew,
    /// though it ends as the one before did.
    #[test]
    fn a_state_is_timed_from_when_it_began() {
        use AgentActivity::{Done, Idle, Working};
        let mut info = TabInfo::new("claude", "/tmp");
        let start = info.spawn_at;
        let at = |secs| start + Duration::from_secs(secs);
        assert_eq!(info.state_began(), None);
        for (secs, state, began) in [
            (0, Working, 0),
            (5, Working, 0),
            (6, Done, 6),
            (9, Idle, 6),
            (12, Idle, 6),
            (20, Done, 20),
            (30, Idle, 20),
            (31, Working, 31),
        ] {
            info.settle_state(state, false, at(secs));
            assert_eq!(info.state_began(), Some(at(began)), "{state:?} at {secs}");
        }
    }
}
