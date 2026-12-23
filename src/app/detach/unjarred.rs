//! What a handover would end, or must wait for: a tab, `!` capture or
//! background task running outside a jar, or a tab whose jar is still
//! starting (its stand-in, `Pane::starting`), which runs in that jar a moment
//! later. `^d`, `:upgrade` and `spyc/release` each refuse for it, in words
//! that say which, and `:detach project` for a project's tab outside a jar.
//!
//! A tab outside a jar whose terminal has closed (`[exited ?]`) counts while
//! its program runs on, since a handover ends that program too; once its end
//! was seen the tab holds nothing (`Pane::outlived_its_terminal`).

use super::super::App;
use super::super::tasks::TaskStatus;
use crate::pane::Pane;
use crate::pane::tabs::{TabEntry, strip_exit_suffix};

/// Where a tab's program runs, as a handover sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TabJar {
    /// In a jar: a handover keeps it.
    Jarred,
    /// Its jar is starting, its pane a stand-in until the start lands.
    Starting,
    /// Outside a jar: it would end with spyc.
    Outside,
    /// The same, its terminal closed and its end not seen.
    Unseen,
}

impl TabJar {
    /// A pane's: `jarred` and `starting` as `PtyHost::jarred` and
    /// `Pane::starting` say.
    const fn of(jarred: bool, starting: bool) -> Self {
        match (jarred, starting) {
            (true, _) => Self::Jarred,
            (false, true) => Self::Starting,
            (false, false) => Self::Outside,
        }
    }

    /// `pane`'s, `None` once its program has ended.
    fn of_pane(pane: &mut Pane) -> Option<Self> {
        if pane.is_closed() {
            return pane.outlived_its_terminal().then_some(Self::Unseen);
        }
        Some(Self::of(pane.host.jarred(), pane.starting()))
    }
}

/// The tab a handover refuses for, of `tabs`, and how it runs: the first
/// outside a jar, else the first whose jar is still starting. One outside a
/// jar goes first, since asking again won't change it.
fn refused_for<T>(tabs: impl IntoIterator<Item = (T, TabJar)>) -> Option<(T, TabJar)> {
    let mut starting = None;
    for (tab, jar) in tabs {
        match jar {
            TabJar::Outside | TabJar::Unseen => return Some((tab, jar)),
            TabJar::Starting if starting.is_none() => starting = Some((tab, jar)),
            _ => {}
        }
    }
    starting
}

/// What a handover would end, or must wait for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) enum Unjarred {
    /// It runs outside a jar and would end with spyc: `the tab X`, `the
    /// capture X` or `task N`.
    Outside(String),
    /// `the tab X`, `the capture X` or `task N`, whose jar is still
    /// starting.
    Starting(String),
    /// `the tab X`, outside a jar, whose terminal has closed and whose
    /// program may still run.
    Unseen(String),
}

impl Unjarred {
    /// A capture or task with no jar yet: one on its way when `starting`.
    const fn of_task(what: String, starting: bool) -> Self {
        if starting {
            Self::Starting(what)
        } else {
            Self::Outside(what)
        }
    }

    /// It, said with `outside` after one that runs outside a jar, or may, and
    /// `starting` after a tab whose jar is still starting. What to do about a
    /// tab comes first: the status line is one row, and cuts what is longer.
    pub(in crate::app) fn said(&self, outside: &str, starting: &str) -> String {
        match self {
            Self::Outside(what) => format!("{what} runs outside a jar{outside}"),
            Self::Starting(what) => format!("{what}'s jar is still starting{starting}"),
            Self::Unseen(what) => format!("close {what} first, as it may still run{outside}"),
        }
    }

    /// The first of `tabs` a handover refuses for ([`refused_for`]).
    pub(in crate::app) fn tab_of<'a>(tabs: impl Iterator<Item = &'a mut TabEntry>) -> Option<Self> {
        let tabs = tabs.filter_map(|e| {
            let jar = TabJar::of_pane(&mut e.pane)?;
            Some((e, jar))
        });
        let (entry, jar) = refused_for(tabs)?;
        let what = format!("the tab {}", strip_exit_suffix(&entry.info.shown_label()));
        Some(match jar {
            TabJar::Starting => Self::Starting(what),
            TabJar::Unseen => Self::Unseen(what),
            _ => Self::Outside(what),
        })
    }
}

impl App {
    /// What a handover would end, or must wait for: a tab, a `!` capture or
    /// a background task outside a jar, or a tab whose jar is still starting.
    pub(in crate::app) fn unjarred(&mut self) -> Option<Unjarred> {
        let tabs = self
            .runtime
            .every_tab_set_mut()
            .flat_map(|(_, tabs)| tabs.tabs_mut().iter_mut());
        if let Some(tab) = Unjarred::tab_of(tabs) {
            return Some(tab);
        }
        if let Some(capture) = &self.runtime.pending_capture
            && !capture.finished
            && !capture.host.jarred()
        {
            let what = format!(
                "the capture {}",
                spyc_jar::clean::shown_name(&capture.title)
            );
            return Some(Unjarred::of_task(what, capture.jar_start.is_some()));
        }
        self.runtime
            .background_tasks
            .tasks
            .iter()
            .find(|t| matches!(t.status, TaskStatus::Running) && !t.host.jarred())
            .map(|t| Unjarred::of_task(format!("task {}", t.id), t.jar_start.is_some()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ruling 89: a tab whose jar is still starting is refused for only
    /// when no tab runs outside a jar, whichever comes first; a jarred tab
    /// never is.
    #[test]
    fn a_tab_outside_a_jar_is_refused_for_before_one_whose_jar_starts() {
        use TabJar::{Jarred, Outside, Starting};
        assert_eq!(refused_for([("a", Jarred), ("b", Jarred)]), None);
        assert_eq!(
            refused_for([("a", Jarred), ("b", Starting), ("c", Starting)]),
            Some(("b", Starting))
        );
        assert_eq!(
            refused_for([("a", Starting), ("b", Jarred), ("c", Outside)]),
            Some(("c", Outside))
        );
        assert_eq!(
            refused_for([("a", Outside), ("b", Starting)]),
            Some(("a", Outside))
        );
        assert_eq!(refused_for::<&str>([]), None);
    }

    /// One whose program may still run is refused for as one that runs is.
    #[test]
    fn a_tab_whose_program_may_still_run_is_refused_for_as_one_outside_a_jar() {
        use TabJar::{Jarred, Outside, Starting, Unseen};
        assert_eq!(
            refused_for([("a", Starting), ("b", Jarred), ("c", Unseen)]),
            Some(("c", Unseen))
        );
        assert_eq!(
            refused_for([("a", Unseen), ("b", Outside)]),
            Some(("a", Unseen))
        );
    }

    /// A pane in a jar is jarred whatever else it says; a stand-in, not yet
    /// jarred, is starting; any other pane runs outside a jar.
    #[test]
    fn a_pane_is_jarred_starting_or_outside() {
        assert_eq!(TabJar::of(true, false), TabJar::Jarred);
        assert_eq!(TabJar::of(true, true), TabJar::Jarred);
        assert_eq!(TabJar::of(false, true), TabJar::Starting);
        assert_eq!(TabJar::of(false, false), TabJar::Outside);
    }

    /// Ruling 89's words: a tab whose jar is still starting is never said
    /// to run outside a jar.
    #[test]
    fn a_starting_tab_is_said_to_be_starting() {
        let tab = || "the tab sh".to_string();
        let (outside, starting) = (" and would end with spyc", "; press ^d again in a moment");
        assert_eq!(
            Unjarred::Starting(tab()).said(outside, starting),
            "the tab sh's jar is still starting; press ^d again in a moment"
        );
        assert_eq!(
            Unjarred::Outside(tab()).said(outside, starting),
            "the tab sh runs outside a jar and would end with spyc"
        );
        assert_eq!(
            Unjarred::Unseen(tab()).said(outside, starting),
            "close the tab sh first, as it may still run and would end with spyc"
        );
    }
}
