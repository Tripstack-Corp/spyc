//! Scrape fallback (`docs/archive/AGENT_AWARENESS_PLAN.md`): a declarative,
//! data-driven detection ruleset for states agents cannot self-report over the
//! MCP/hook channel — the tunable fallback spyc's self-report path was always
//! meant to have, never the primary path (that's herdr's fragility class; see
//! the plan's "Explicitly OUT of scope").
//!
//! Kept deliberately small: one [`Region`] (the bottom of the pane's visible
//! text, where an interactive prompt renders) and [`Matcher`] variants anchored
//! to each agent's verified bottom-of-viewport prompt chrome
//! ([`Matcher::AllAtBottom`], [`Matcher::CodexAsyncQuestions`] and
//! [`Matcher::AgyApproval`]; `Matcher::All` exists only for tests).

use crate::pane::AgentActivity;

/// Which slice of a pane's visible text a [`DetectionRule`] inspects. Derived
/// from the same terminal screen text `gf`/quick-select already read
/// (`Pane::visible_lines`) — no new OSC-sequence tracking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Region {
    /// The last `n` non-empty lines of the pane's visible output, newest first
    /// collapsed into one block — where a confirmation prompt almost always
    /// renders.
    BottomNonEmptyLines(usize),
}

/// Text matcher for a [`DetectionRule`]. An enum (not a bare slice) so it's the
/// extension point for `Regex` / `Any` / `Not` when a real rule needs one.
#[derive(Debug, Clone, Copy)]
pub enum Matcher {
    /// Every needle must appear somewhere in the region — a conjunction of plain
    /// substring matches (case-sensitive; agent prompt text is stable enough
    /// that this beats a regex dependency). Order is not significant, so a
    /// single-element slice is a plain "contains".
    ///
    /// Requiring *several* phrases is what makes a rule safe to trust: an agent
    /// readily prints any one phrase from a permission prompt while merely
    /// discussing permissions, and a false red "needs me" square is worse than
    /// no detection at all.
    #[cfg(test)]
    All(&'static [&'static str]),
    /// Codex's verified collapsed summary or complete async-question footer.
    CodexAsyncQuestions,
    /// Require the full conjunction and an exact footer at the viewport bottom.
    /// Native word wrapping may split phrases or the footer across rows. A
    /// quoted dialogue above the normal composer is not an open modal.
    AllAtBottom {
        needles: &'static [&'static str],
        last_line: &'static str,
    },
    /// Antigravity (`agy`) live tool-approval menu anchored to the bottom rows:
    /// dialog header (`Command`, `File`, `Pending edit`, etc.), full-width `─`
    /// rule, `Requesting permission for:` (or the file-edit diff preview),
    /// recognized approval question, sequential numbered options (`1. Yes...`
    /// .. `N. No...`), `↑/↓ Navigate` hint row, and `<token> to cancel` footer;
    /// or the expanded permission editor `ctrl+g` opens over that menu.
    AgyApproval,
}

impl Matcher {
    fn matches(self, haystack: &str) -> bool {
        match self {
            #[cfg(test)]
            Self::All(needles) => needles.iter().all(|n| haystack.contains(n)),
            Self::CodexAsyncQuestions => super::codex_questions::matches(haystack),
            Self::AllAtBottom { needles, last_line } => {
                if !footer_matches(haystack, last_line) {
                    return false;
                }
                let text = normalize(haystack);
                needles.iter().all(|n| text.contains(n))
            }
            Self::AgyApproval => super::agy_approval::matches(haystack),
        }
    }
}

/// Collapse native row breaks and alignment spaces without joining split words.
fn normalize(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The complete footer must start at a row boundary and end the viewport.
/// Prefix text on the same row, a clipped footer, and a later composer fail.
fn footer_matches(text: &str, footer: &str) -> bool {
    let mut suffix = String::new();
    for row in text.lines().rev().filter(|row| !row.trim().is_empty()) {
        let row = normalize(row);
        suffix = if suffix.is_empty() {
            row
        } else {
            format!("{row} {suffix}")
        };
        if suffix == footer {
            return true;
        }
        if !footer.ends_with(&suffix) {
            return false;
        }
    }
    false
}

/// One priority-ordered rule in an [`crate::agent::AgentProfile::detection_rules`]
/// ruleset: scan `region`, and if `matcher` matches, the tab's scrape-inferred
/// status is `state`. `visible_blocker` is the human-readable reason surfaced
/// by `:why-status` / `:activity dump`; `waits_on` is the short label a
/// blocked tab's ping, HUD row and `Space !` show, in a hook label's words
/// (`command`, `file edit`). agy's one rule covers every dialog, so its label
/// comes from the dialog matched ([`waits_on`]).
#[derive(Debug, Clone, Copy)]
pub struct DetectionRule {
    pub region: Region,
    pub matcher: Matcher,
    pub state: AgentActivity,
    pub visible_blocker: Option<&'static str>,
    pub waits_on: Option<&'static str>,
}

#[cfg(test)]
thread_local! {
    static REGION_TEXT_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn region_text(lines: &[String], region: Region) -> String {
    #[cfg(test)]
    REGION_TEXT_BUILDS.with(|n| n.set(n.get() + 1));
    match region {
        Region::BottomNonEmptyLines(n) => {
            let mut chunk: Vec<&str> = lines
                .iter()
                .rev()
                .map(String::as_str)
                .filter(|l| !l.trim().is_empty())
                .take(n)
                .collect();
            chunk.reverse();
            chunk.join("\n")
        }
    }
}

/// Scan `lines` (a pane's visible text) against `rules` in priority order,
/// returning the first match's `(state, visible_blocker)`. Pure — no I/O and no
/// clock: WHEN to scan is the caller's problem, and
/// [`crate::app::agent_status`] debounces screen reads. Codex's complete-form
/// rules run with a bounded delay even while output continues.
pub fn scan(
    lines: &[String],
    rules: &[DetectionRule],
) -> Option<(AgentActivity, Option<&'static str>)> {
    first_match(lines, rules).map(|(rule, _)| (rule.state, rule.visible_blocker))
}

/// What the wait [`scan`] finds in `lines` is for: its rule's label, or for
/// agy the dialog's own.
pub fn waits_on(lines: &[String], rules: &[DetectionRule]) -> Option<&'static str> {
    let (rule, text) = first_match(lines, rules)?;
    match rule.matcher {
        Matcher::AgyApproval => super::agy_approval::waits_on(&text),
        _ => rule.waits_on,
    }
}

/// The first rule in `rules` that matches `lines`, with the text it matched.
/// Caches `region_text` per distinct [`Region`] across the ruleset so rules
/// inspecting the same bottom slice build it once.
fn first_match<'r>(
    lines: &[String],
    rules: &'r [DetectionRule],
) -> Option<(&'r DetectionRule, String)> {
    let mut cache: Vec<(Region, String)> = Vec::new();
    for rule in rules {
        let idx = if let Some(pos) = cache.iter().position(|(r, _)| *r == rule.region) {
            pos
        } else {
            cache.push((rule.region, region_text(lines, rule.region)));
            cache.len() - 1
        };
        if rule.matcher.matches(&cache[idx].1) {
            let (_, text) = cache.swap_remove(idx);
            return Some((rule, text));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(s: &[&str]) -> Vec<String> {
        s.iter().copied().map(String::from).collect()
    }

    #[test]
    fn bottom_non_empty_lines_skips_blanks_and_caps_count() {
        let l = lines(&["one", "", "two", "", "", "three", "four"]);
        assert_eq!(
            region_text(&l, Region::BottomNonEmptyLines(2)),
            "three\nfour"
        );
        // Fewer non-empty lines than requested ⇒ just what's there, in order.
        assert_eq!(
            region_text(&l, Region::BottomNonEmptyLines(100)),
            "one\ntwo\nthree\nfour"
        );
    }

    #[test]
    fn single_needle_matches_substring_anywhere_in_region() {
        let m = Matcher::All(&["Do you want to proceed?"]);
        assert!(m.matches("blah\nDo you want to proceed?\nblah"));
        assert!(!m.matches("nothing interesting here"));
    }

    #[test]
    fn all_requires_every_needle_in_any_order() {
        let m = Matcher::All(&["Requesting permission for:", "Do you want to proceed?"]);
        assert!(m.matches("Requesting permission for: ls\nDo you want to proceed?"));
        // Order doesn't matter — it's a conjunction, not a sequence.
        assert!(m.matches("Do you want to proceed?\nRequesting permission for: ls"));
        // The whole point: one phrase alone must NOT match. An agent that merely
        // *writes about* permissions trips a single needle, never the conjunction.
        assert!(!m.matches("Do you want to proceed?"));
        assert!(!m.matches("Requesting permission for: ls"));
    }

    #[test]
    fn all_with_no_needles_matches_vacuously() {
        // Degenerate but total: an empty conjunction is true. Documented so a
        // future empty ruleset entry is a visible mistake, not a silent always-on
        // `Blocked`.
        assert!(Matcher::All(&[]).matches("anything"));
    }

    #[test]
    fn scan_returns_first_matching_rule_in_priority_order() {
        let rules = &[
            DetectionRule {
                region: Region::BottomNonEmptyLines(5),
                matcher: Matcher::All(&["Do you want to proceed?"]),
                state: AgentActivity::Blocked,
                visible_blocker: Some("awaiting tool-execution approval"),
                waits_on: None,
            },
            DetectionRule {
                region: Region::BottomNonEmptyLines(5),
                matcher: Matcher::All(&["anything"]),
                state: AgentActivity::Working,
                visible_blocker: None,
                waits_on: None,
            },
        ];
        let l = lines(&["Do you want to proceed?", "anything else"]);
        // First rule wins even though the second would also match.
        assert_eq!(
            scan(&l, rules),
            Some((
                AgentActivity::Blocked,
                Some("awaiting tool-execution approval")
            ))
        );
    }

    #[test]
    fn scan_returns_none_when_no_rule_matches() {
        let rules = &[DetectionRule {
            region: Region::BottomNonEmptyLines(5),
            matcher: Matcher::All(&["Do you want to proceed?"]),
            state: AgentActivity::Blocked,
            visible_blocker: None,
            waits_on: None,
        }];
        assert_eq!(scan(&lines(&["nothing relevant"]), rules), None);
    }

    #[test]
    fn scan_empty_ruleset_is_none() {
        assert_eq!(scan(&lines(&["Do you want to proceed?"]), &[]), None);
    }

    #[test]
    fn scan_reuses_region_text_across_rules_sharing_one_region() {
        let rules = &[
            DetectionRule {
                region: Region::BottomNonEmptyLines(5),
                matcher: Matcher::All(&["alpha"]),
                state: AgentActivity::Blocked,
                visible_blocker: None,
                waits_on: None,
            },
            DetectionRule {
                region: Region::BottomNonEmptyLines(5),
                matcher: Matcher::All(&["beta"]),
                state: AgentActivity::Blocked,
                visible_blocker: None,
                waits_on: None,
            },
            DetectionRule {
                region: Region::BottomNonEmptyLines(5),
                matcher: Matcher::All(&["gamma"]),
                state: AgentActivity::Blocked,
                visible_blocker: None,
                waits_on: None,
            },
            DetectionRule {
                region: Region::BottomNonEmptyLines(5),
                matcher: Matcher::All(&["delta"]),
                state: AgentActivity::Blocked,
                visible_blocker: None,
                waits_on: None,
            },
        ];
        let l = lines(&["one", "two", "three", "four", "five"]);
        REGION_TEXT_BUILDS.with(|n| n.set(0));
        assert_eq!(scan(&l, rules), None);
        let builds = REGION_TEXT_BUILDS.with(std::cell::Cell::get);
        assert_eq!(
            builds, 1,
            "region_text was rebuilt {builds} times for 4 rules sharing one region"
        );
    }
}
