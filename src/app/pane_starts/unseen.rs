//! What a start says when the program its tab had may still run: beside
//! what that program left (#1582), or with nothing to look for (#1792, D7),
//! and the stand-in that keeps what the tab knew of the program, so the next
//! start looks again.

use std::path::Path;

use crate::pane::earlier::Earlier;
use crate::pane::jar;

use super::super::Pane;
use super::{Survivors, not_started, refusal, say_survivors, survivors};

/// What a restart says when a kill went to its tab's program and the jar
/// has gone, the program's end unseen, with no program known to look for
/// (#1792, D7).
const UNSEEN_GONE: &str = "restart: nothing was started; this tab's program was told to end in its \
                           jar, which has gone, and its end wasn't seen, so this tab can't be \
                           restarted. ^a x closes the tab";

/// What a restart says when its tab's jar has gone before any kill went,
/// the program's end unseen, with no program known to look for (#1792).
const UNSEEN_LOST: &str = "restart: nothing was started; this tab's jar has gone and its \
                           program's end wasn't seen, so this tab can't be restarted. ^a x \
                           closes the tab";

/// What a restored tab says when its save named no program spyc can look
/// for, written while one ran or while a start was in flight (#1869).
const UNSEEN_SAVED: &str = "restart: nothing was started; this tab's save names no program spyc \
                            can look for, so this tab can't be restarted. Ending anything of it \
                            you know still runs doesn't make it startable; ^a x closes the tab";

/// What a restart says when its tab was still starting: what that start
/// began, if anything, nothing names yet (#1792, refuter round 4b).
const UNSEEN_STARTING: &str = "restart: nothing was started; this tab was still starting, and \
                               nothing can name what that start ran. ^a x closes the tab";

/// A restart that started nothing: its jar has gone, the program's end
/// unseen, while what the program left still runs, or nothing can tell;
/// `told` once a kill went to it (#1792).
#[derive(Debug)]
pub(super) struct UnseenEnd {
    why: String,
    pub(super) told: bool,
}

impl std::fmt::Display for UnseenEnd {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.why)
    }
}

impl std::error::Error for UnseenEnd {}

/// Why a start in the place of a tab whose jar has gone, the program's end
/// unseen, starts nothing: what `program` left still runs (#1582), or, no
/// program known, nothing can tell (#1792, D7). `None` to go ahead.
pub(super) fn unseen_refusal(
    program: Option<jar::JarProcess>,
    told: bool,
    jar: Option<&Path>,
) -> Option<String> {
    match program {
        Some(program) => survivors(program).map(|left| refusal(&left)),
        None if told => Some(naming(UNSEEN_GONE, jar)),
        None => Some(naming(UNSEEN_LOST, jar)),
    }
}

/// `why`, naming the jar the start asked for, if any (#1792, option 1).
fn naming(why: &str, jar: Option<&Path>) -> String {
    match jar {
        Some(jar) => format!("{why} (its jar: {})", jar.display()),
        None => why.to_string(),
    }
}

/// Whether a start may go ahead in the place of a tab whose jar has gone,
/// the program's end unseen (`told` once a kill went to it): only once
/// nothing `program` left runs, which needs it known ([`unseen_refusal`]).
pub(super) fn left_unseen(
    program: Option<jar::JarProcess>,
    told: bool,
    jar: Option<&Path>,
) -> anyhow::Result<()> {
    unseen_refusal(program, told, jar).map_or(Ok(()), |why| Err(UnseenEnd { why, told }.into()))
}

/// A start `start_program` refused, said as a restart says one: beside what
/// a program left (#1582), or with nothing to look for (#1792, D7). Any
/// other error as it is. `jar`, the jar the start asked for, is named.
pub(super) fn said(e: anyhow::Error, jar: Option<&Path>) -> anyhow::Error {
    let Some(refused) = crate::pane::earlier::refused(&e) else {
        return e;
    };
    let why = if refused.starting {
        naming(UNSEEN_STARTING, jar)
    } else if refused.saved {
        naming(UNSEEN_SAVED, jar)
    } else if refused.left.is_empty() {
        unseen_refusal(None, refused.told, jar).unwrap_or_default()
    } else if refused.jarred {
        refusal(&say_survivors(refused.left.clone()))
    } else {
        refusal_without_jar(&say_survivors(refused.left.clone()))
    };
    UnseenEnd {
        why,
        told: refused.told,
    }
    .into()
}

/// The refusal of a start beside what a program that ran without a jar
/// left: spyc's `kill` on a line of its own, what each pid runs after it,
/// said as [`say_survivors`] says it.
fn refusal_without_jar(left: &Survivors) -> String {
    let Survivors { named, pids } = left;
    format!(
        "restart: nothing was started; what this tab's program left still runs, and this tab \
         can't be restarted. This ends what still runs:\nkill {pids}\nbut doesn't make this tab \
         startable; ^a x closes the tab and leaves it running. It runs: {named}"
    )
}

/// The stand-in of a tab whose start was refused with `e`, `earlier` the
/// program it looked for: it keeps that program, and a kill gone to it, so
/// the next start looks again.
pub(super) fn refused_at(
    e: &anyhow::Error,
    socket: Option<&Path>,
    earlier: Earlier,
    forget: &crate::pane::earlier::Forget,
    size: (u16, u16),
    wake: crate::pane::PaneWake,
) -> anyhow::Result<Pane> {
    let jarred = not_started(e, socket, None, false, forget.forgot(), size);
    let mut pane = Pane::standing_in(jarred, false, size, wake)?;
    pane.host.forget = forget.clone();
    if let Earlier::Ran { told, .. } | Earlier::Unknown { told, .. } | Earlier::Starting { told } =
        earlier
    {
        pane.host.jar_facts.told_to_end = told;
    }
    Ok(pane)
}

/// The stand-in of a tab whose start in the place of one whose jar at
/// `socket` had gone was refused with `e`: it keeps that jar and a kill
/// gone to the program, and names no program.
pub(super) fn refused_beside(
    e: &anyhow::Error,
    socket: &Path,
    facts: jar::JarFacts,
    size: (u16, u16),
    wake: crate::pane::PaneWake,
) -> anyhow::Result<Pane> {
    let jarred = not_started(e, Some(socket), None, false, false, size);
    let mut pane = Pane::standing_in(jarred, false, size, wake)?;
    pane.host.jar_facts.told_to_end = facts.told_to_end;
    Ok(pane)
}

#[cfg(test)]
mod tests {
    /// A restored tab whose save names no program says how to get out of it
    /// (#1869): end what still runs, or close the tab.
    #[test]
    fn a_save_naming_no_program_says_the_way_out() {
        let refused = crate::pane::earlier::Refused {
            left: Vec::new(),
            told: false,
            jarred: true,
            saved: true,
            starting: false,
        };
        let why = super::said(refused.into(), None).to_string();
        assert!(why.starts_with("restart: nothing was started; "), "{why}");
        assert!(
            why.contains("Ending anything of it you know still runs"),
            "{why}"
        );
        assert!(why.contains("^a x closes the tab"), "{why}");
    }

    /// Every refusal a start says, and the refusal it carries, opens the
    /// same way: `restart: nothing was started;`, then why; beside what a
    /// program without a jar left, spyc's `kill` on a line of its own.
    #[test]
    fn every_refusal_opens_with_nothing_was_started() {
        let left = vec![(4242, Some("sh -c cat".to_string()))];
        for (left, told, jarred, saved, starting) in [
            (Vec::new(), false, true, false, false),
            (Vec::new(), true, true, false, false),
            (Vec::new(), false, true, true, false),
            (Vec::new(), true, false, false, true),
            (left.clone(), false, true, false, false),
            (left, false, false, false, false),
        ] {
            let refused = crate::pane::earlier::Refused {
                left,
                told,
                jarred,
                saved,
                starting,
            };
            let carried = refused.to_string();
            let beside = !refused.left.is_empty() && !jarred;
            let why = super::said(refused.into(), None).to_string();
            for text in [&carried, &why] {
                assert!(text.starts_with("restart: nothing was started; "), "{text}");
            }
            assert!(!beside || why.lines().any(|l| l == "kill 4242"), "{why}");
        }
    }
    /// A refusal of a tab nothing can make startable says so, and gives
    /// `^a x`; one that gives a kill for what still runs says the kill
    /// doesn't make the tab startable (#1792, the owner's ruling for rc.1).
    #[test]
    fn a_refusal_that_lasts_says_the_tab_cant_be_restarted() {
        let left = vec![(4242, Some("sh -c cat".to_string()))];
        for (left, told, jarred, saved) in [
            (Vec::new(), false, true, false),
            (Vec::new(), true, true, false),
            (Vec::new(), false, true, true),
            (left, false, false, false),
        ] {
            let kill = !left.is_empty();
            let refused = crate::pane::earlier::Refused {
                left,
                told,
                jarred,
                saved,
                starting: false,
            };
            let why = super::said(refused.into(), None).to_string();
            assert!(
                why.contains("can't be restarted") && why.contains("^a x"),
                "{why}"
            );
            assert!(
                !kill || why.contains("doesn't make this tab startable"),
                "{why}"
            );
        }
    }
}
