//! What a tab shows: the state its dot has, what a blocked one waits on, and
//! its label, cleaned, with the mark an exit adds to it.

use super::{AgentActivity, TabInfo};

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

    /// The tab's label as the tab bar, a question or a flash shows it
    /// ([`shown_label`]).
    pub fn shown_label(&self) -> String {
        self.label.shown()
    }
}

/// A tab's label as the tab bar, a question or a flash shows it (#1868):
/// cleaned and cut there, never where it is set, since the label is data
/// other code compares. One naming a path is cut at its front, so the
/// program's name at its end still shows.
pub fn shown_label(label: &str) -> String {
    if label.contains('/') {
        spyc_jar::clean::shown_path(label, spyc_jar::clean::NAME_AT_MOST)
    } else {
        spyc_jar::clean::shown_name(label)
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
