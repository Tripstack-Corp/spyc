//! What a handover would end, or must wait for: a tab, `!` capture or
//! background task running outside a jar, or a tab whose jar is still
//! starting (its stand-in, `Pane::starting`), which runs in that jar a moment
//! later. `^d`, `:upgrade` and `spyc/release` each refuse for it, in words
//! that say which.

use super::super::App;
use super::super::tasks::TaskStatus;

/// Where a tab's program runs, as a handover sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TabJar {
    /// In a jar: a handover keeps it.
    Jarred,
    /// Its jar is starting, its pane a stand-in until the start lands.
    Starting,
    /// Outside a jar: it would end with spyc.
    Outside,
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
}

/// The tab a handover refuses for, of `tabs`, and how it runs: the first
/// outside a jar, else the first whose jar is still starting. One outside a
/// jar goes first, since asking again won't change it.
fn refused_for<T>(tabs: impl IntoIterator<Item = (T, TabJar)>) -> Option<(T, TabJar)> {
    let mut starting = None;
    for (tab, jar) in tabs {
        match jar {
            TabJar::Outside => return Some((tab, jar)),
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

    /// It, said with `outside` after one that runs outside a jar and
    /// `starting` after a tab whose jar is still starting.
    pub(in crate::app) fn said(&self, outside: &str, starting: &str) -> String {
        match self {
            Self::Outside(what) => format!("{what} runs outside a jar{outside}"),
            Self::Starting(what) => format!("{what}'s jar is still starting{starting}"),
        }
    }
}

impl App {
    /// What a handover would end, or must wait for: a tab, a `!` capture or
    /// a background task outside a jar, or a tab whose jar is still starting.
    pub(in crate::app) fn unjarred(&self) -> Option<Unjarred> {
        let tabs = self
            .runtime
            .every_tab_set()
            .flat_map(|(_, tabs)| tabs.tabs().iter())
            .filter(|e| !e.pane.is_closed())
            .map(|e| (e, TabJar::of(e.pane.host.jarred(), e.pane.starting())));
        if let Some((entry, jar)) = refused_for(tabs) {
            let what = format!("the tab {}", entry.info.shown_label());
            return Some(if jar == TabJar::Starting {
                Unjarred::Starting(what)
            } else {
                Unjarred::Outside(what)
            });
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
    }
}
