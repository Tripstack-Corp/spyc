//! Merge/scope coordination (`docs/archive/AGENT_AWARENESS_PLAN.md`): the in-memory,
//! session-persisted registry an agent uses to declare what it's touching before
//! a merge, so a concurrent agent can see the overlap and `wait_for_scope_clear`
//! instead of colliding. Lives flat on `AppState` (`Vec<ScopeClaim>`, the same
//! shape as `graveyard`/`marks`) — no daemon, no files, no locking: every agent
//! pane in one spyc shares that spyc's socket, so one registry coordinates them
//! all. **Advisory only** — nothing here blocks a merge; it's data a `list_scopes`
//! read or a `wait_for_scope_clear` call can act on.

use serde::{Deserialize, Serialize};

/// What a claim is for. `Merging` is the state another agent's
/// `wait_for_scope_clear` blocks on; `Editing` is informational (visible on
/// `list_scopes` / the orchestration screen, doesn't block anyone).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ScopeIntent {
    Editing,
    Merging,
    /// An intent a later spyc saved that this one doesn't know, as it was
    /// read: it works as `Editing`, blocking no one, and says `unknown`
    /// wherever it shows and in the answer to an agent. A session saves it
    /// again as read, so the later spyc gets its own intent back. No agent
    /// registers it.
    Unknown(String),
}

/// Hand-written so an intent a later spyc added reads as
/// [`ScopeIntent::Unknown`] rather than failing the parse: a claim reaches the
/// session manifest, and one value no reader knows would lose the whole
/// session (#1438). It keeps the claim on show and blocks no one, so no waiter
/// waits on an intent this spyc can't judge. A non-string is a corrupt file
/// and still errors.
impl<'de> Deserialize<'de> for ScopeIntent {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let read = String::deserialize(d)?;
        Ok(Self::parse(&read).unwrap_or(Self::Unknown(read)))
    }
}

/// Written as `editing` or `merging`, and an unknown intent as it was read.
impl Serialize for ScopeIntent {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Unknown(read) => s.serialize_str(read),
            known => s.serialize_str(known.as_str()),
        }
    }
}

impl ScopeIntent {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "editing" => Some(Self::Editing),
            "merging" => Some(Self::Merging),
            _ => None,
        }
    }

    /// The intent as it shows and as an agent is told it.
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Editing => "editing",
            Self::Merging => "merging",
            Self::Unknown(_) => "unknown",
        }
    }
}

/// One agent's declared scope. `owner` is the claiming tab's stable
/// [`crate::pane::tabs::TabInfo::claim_owner`] key (survives `-r`, unlike the
/// pane's ephemeral `id`), so a restored session's claims re-bind to the right
/// respawned tab. `owner_label` is denormalized (the tab's label at claim time)
/// so the registry still reads sensibly if the owning tab has since closed.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ScopeClaim {
    pub id: u64,
    pub owner: String,
    pub owner_label: String,
    /// Glob patterns (`glob::Pattern` syntax) or literal paths — see
    /// [`paths_conflict`] for the (deliberately approximate) overlap rule.
    pub paths: Vec<String>,
    pub intent: ScopeIntent,
    pub pr: Option<String>,
    pub note: Option<String>,
    pub claimed_at_secs: u64,
}

/// The most paths one path's braces stand for. Past it the path is read as it
/// is, and the agent is told (#2679).
const ALTERNATIVES: usize = 64;

/// The paths `path`'s braces stand for, `{a,b}` and nested ones, as a shell
/// has them; `path` alone where it has none, and braces with no comma in them
/// kept. `None` where a brace is left open or closes none, or past
/// [`ALTERNATIVES`].
pub fn alternatives(path: &str) -> Option<Vec<String>> {
    let Some(open) = path.find('{') else {
        return (!path.contains('}')).then(|| vec![path.to_owned()]);
    };
    let (mut depth, mut close, mut cuts) = (0_usize, None, vec![open]);
    for (at, c) in path.char_indices().skip_while(|(at, _)| *at < open) {
        match c {
            '{' => depth += 1,
            '}' if depth == 1 => {
                close = Some(at);
                break;
            }
            '}' => depth -= 1,
            ',' if depth == 1 => cuts.push(at),
            _ => {}
        }
    }
    let close = close?;
    cuts.push(close);
    let (before, after) = (&path[..open], &path[close + 1..]);
    if before.contains('}') {
        return None;
    }
    // A shell keeps braces with no comma between them as typed: `{id}`.
    if cuts.len() == 2 {
        let kept = &path[..=close];
        let rest = alternatives(after)?;
        return Some(
            rest.into_iter()
                .map(|rest| format!("{kept}{rest}"))
                .collect(),
        );
    }
    let mut out = Vec::new();
    for pair in cuts.windows(2) {
        let one = format!("{before}{}{after}", &path[pair[0] + 1..pair[1]]);
        out.extend(alternatives(&one)?);
        if out.len() > ALTERNATIVES {
            return None;
        }
    }
    Some(out)
}

/// `glob` with its brackets taken as the characters they are, as a folder of a
/// web project is named `[id]`.
pub fn brackets_as_named(glob: &str) -> String {
    glob.replace('[', "\u{0}")
        .replace(']', "[]]")
        .replace('\u{0}', "[[]")
}

/// The patterns `path` is read as: each its braces stand for, and where one has
/// brackets, that one with them taken as named too. Those that aren't patterns
/// are left out.
fn patterns(path: &str) -> Vec<glob::Pattern> {
    let read = alternatives(path).unwrap_or_else(|| vec![path.to_owned()]);
    let named = read.iter().filter(|one| one.contains('['));
    let named: Vec<String> = named.map(|one| brackets_as_named(one)).collect();
    let all = read.iter().chain(&named);
    all.filter_map(|one| glob::Pattern::new(one).ok()).collect()
}

/// Those of `paths` that aren't read as a pattern: a glob that doesn't parse, or
/// braces left open or past the bound. Each covers itself alone, which the
/// agent is told.
pub fn not_patterns(paths: &[String]) -> Vec<String> {
    let unread = |path: &&str| match alternatives(path) {
        None => true,
        Some(read) => read.iter().any(|one| glob::Pattern::new(one).is_err()),
    };
    let paths = paths.iter().map(|path| path.trim());
    paths.filter(unread).map(str::to_owned).collect()
}

/// Whether two path/glob sets overlap. Exact-string equality always counts;
/// beyond that, a pattern in one side matching a literal string on the other
/// (via `glob::Pattern`, either direction) counts too. Braces are read as the
/// paths they stand for, and brackets also as the names they are, so
/// `app/[id]/*.tsx` is on `app/[id]/page.tsx` (#2679). This is a deliberate
/// approximation — true glob-vs-glob intersection is a much heavier problem —
/// appropriate for an **advisory** coordination signal, not a correctness gate.
/// An unparseable pattern (e.g. malformed glob syntax) never matches anything.
pub fn paths_conflict(a: &[String], b: &[String]) -> bool {
    let read = |path: &String| {
        let texts = alternatives(path).unwrap_or_else(|| vec![path.clone()]);
        (texts, patterns(path))
    };
    let b: Vec<_> = b.iter().map(read).collect();
    a.iter().map(read).any(|(texts_a, globs_a)| {
        b.iter().any(|(texts_b, globs_b)| {
            let on = |globs: &[glob::Pattern], texts: &[String]| {
                globs
                    .iter()
                    .any(|glob| texts.iter().any(|text| glob.matches(text)))
            };
            texts_a.iter().any(|text| texts_b.contains(text))
                || on(&globs_a, texts_b)
                || on(globs_b, &texts_a)
        })
    })
}

/// An id for a new claim: past every one in `claims` and the highest `given`
/// before, which it raises. An id is never given again: an agent releases its
/// claim by it once done, and the user's question names claims by it, both
/// perhaps after the claim has gone and another agent has made one (#2818).
pub fn next_id(claims: &[ScopeClaim], given: &mut u64) -> u64 {
    *given = claims.iter().map(|c| c.id).fold(*given, u64::max) + 1;
    *given
}

/// The claim `owner` made earlier of the same paths with the same `intent`,
/// which a claim made again renews (#2679).
pub fn renewed(
    claims: &[ScopeClaim],
    owner: &str,
    paths: &[String],
    intent: &ScopeIntent,
) -> Option<usize> {
    fn set(paths: &[String]) -> Vec<&str> {
        let mut set: Vec<&str> = paths.iter().map(|path| path.trim()).collect();
        set.sort_unstable();
        set.dedup();
        set
    }
    let wanted = set(paths);
    claims
        .iter()
        .position(|c| c.owner == owner && c.intent == *intent && set(&c.paths) == wanted)
}

/// How many of a claim's paths, and how many claims, the line of what an agent
/// still holds names.
const HELD_PATHS: usize = 2;
const HELD_CLAIMS: usize = 3;

/// One line saying which claims `owner` still holds, `but` left out; `None`
/// for none (#2818).
pub fn still_holds(claims: &[ScopeClaim], owner: &str, but: Option<u64>) -> Option<String> {
    let held: Vec<&ScopeClaim> = claims
        .iter()
        .filter(|c| c.owner == owner && Some(c.id) != but)
        .collect();
    if held.is_empty() {
        return None;
    }
    let one = |c: &&ScopeClaim| {
        let mut paths: Vec<&str> = c
            .paths
            .iter()
            .map(String::as_str)
            .take(HELD_PATHS)
            .collect();
        let more = c.paths.len().saturating_sub(HELD_PATHS);
        let more = format!("{more} more");
        paths.extend((c.paths.len() > HELD_PATHS).then_some(more.as_str()));
        format!(
            "claim {} ({}: {})",
            c.id,
            c.intent.as_str(),
            paths.join(", ")
        )
    };
    let mut named: Vec<String> = held.iter().take(HELD_CLAIMS).map(one).collect();
    if held.len() > HELD_CLAIMS {
        named.push(format!("{} more", held.len() - HELD_CLAIMS));
    }
    Some(format!(
        "you still hold {}: release_scope each once you are done with it",
        named.join(", ")
    ))
}

/// The claims that would block `owner` from proceeding on `paths` — every
/// `Merging` claim from a **different** owner whose paths overlap. `owner`'s
/// own claims never conflict with themselves (re-registering / widening your
/// own scope isn't a collision).
pub fn conflicts<'a>(
    claims: &'a [ScopeClaim],
    owner: &str,
    paths: &[String],
) -> Vec<&'a ScopeClaim> {
    claims
        .iter()
        .filter(|c| c.owner != owner && c.intent == ScopeIntent::Merging)
        .filter(|c| paths_conflict(&c.paths, paths))
        .collect()
}

/// The outcome of a `wait_for_scope_clear` check at one instant — the pure core
/// of `settle_scope_waiters`, kept over `bool`s so it's trivially testable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitOutcome {
    /// No blocking conflict remains — resume the caller.
    Cleared,
    /// The deadline passed while a conflict still stood.
    TimedOut,
}

/// Resolve a parked waiter: `Cleared` once its scope has no blocking conflict,
/// `TimedOut` if the deadline passed first, else `None` (keep waiting). A scope
/// that clears exactly as the deadline hits reports `Cleared` — the good outcome
/// wins the tie (conflict is checked first).
pub const fn wait_outcome(has_conflict: bool, past_deadline: bool) -> Option<WaitOutcome> {
    if !has_conflict {
        Some(WaitOutcome::Cleared)
    } else if past_deadline {
        Some(WaitOutcome::TimedOut)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn claim(owner: &str, paths: &[&str], intent: ScopeIntent) -> ScopeClaim {
        ScopeClaim {
            id: 1,
            owner: owner.to_string(),
            owner_label: owner.to_string(),
            paths: paths.iter().copied().map(String::from).collect(),
            intent,
            pr: None,
            note: None,
            claimed_at_secs: 0,
        }
    }

    fn strs(v: &[&str]) -> Vec<String> {
        v.iter().copied().map(String::from).collect()
    }

    #[test]
    fn scope_intent_parses_known_strings_and_rejects_unknown() {
        assert_eq!(ScopeIntent::parse("editing"), Some(ScopeIntent::Editing));
        assert_eq!(ScopeIntent::parse("merging"), Some(ScopeIntent::Merging));
        assert_eq!(ScopeIntent::parse("MERGING"), None);
        assert_eq!(ScopeIntent::parse(""), None);
    }

    #[test]
    fn paths_conflict_on_exact_match() {
        assert!(paths_conflict(
            &strs(&["src/app/session.rs"]),
            &strs(&["src/app/session.rs", "Cargo.toml"])
        ));
        assert!(!paths_conflict(
            &strs(&["src/app/session.rs"]),
            &strs(&["src/app/mcp.rs"])
        ));
    }

    #[test]
    fn paths_conflict_on_glob_either_direction() {
        // A's glob matches one of B's literals.
        assert!(paths_conflict(
            &strs(&["src/app/*.rs"]),
            &strs(&["src/app/session.rs"])
        ));
        // B's glob matches one of A's literals (symmetric).
        assert!(paths_conflict(
            &strs(&["src/app/session.rs"]),
            &strs(&["src/app/*.rs"])
        ));
        assert!(!paths_conflict(
            &strs(&["src/app/*.rs"]),
            &strs(&["src/state/marks.rs"])
        ));
    }

    /// Braces are alternatives, and a folder's name in brackets is also that
    /// name, as in `app/[id]` (#2679).
    #[test]
    fn paths_conflict_reads_braces_and_a_bracketed_folder() {
        for (a, b, is) in [
            ("src/{a,b}.rs", "src/b.rs", true),
            ("src/{a,b}.rs", "src/c.rs", false),
            ("{src,lib}/*.rs", "lib/x.rs", true),
            ("src/{a,{b,c}}.rs", "src/c.rs", true),
            ("app/[id]/*.tsx", "app/[id]/page.tsx", true),
            ("app/[id]/page.tsx", "app/[id]/*.tsx", true),
            ("app/[id]/*.tsx", "app/i/page.tsx", true),
            ("app/[id]/*.tsx", "app/x/page.tsx", false),
        ] {
            assert_eq!(paths_conflict(&strs(&[a]), &strs(&[b])), is, "{a} {b}");
        }
    }

    /// Braces with no comma are kept as typed, as a shell keeps them; braces
    /// left open, or past the bound, are no pattern.
    #[test]
    fn braces_are_read_as_a_shell_reads_them() {
        let read = |path: &str| alternatives(path);
        assert_eq!(read("src/{id}.rs").unwrap(), ["src/{id}.rs"]);
        assert_eq!(read("{{x}}/{a,b}").unwrap(), ["{{x}}/a", "{{x}}/b"]);
        assert_eq!(read("a{b,c{d,e}}").unwrap(), ["ab", "acd", "ace"]);
        assert_eq!(read("{a,b"), None);
        assert_eq!(read("a}b"), None);
        assert_eq!(read(&"{a,b,c,d}".repeat(4)), None);
        let unread = not_patterns(&strs(&["src/[", "src/{a,b}.rs", "{a,b", " ok "]));
        assert_eq!(unread, ["src/[", "{a,b"]);
    }

    #[test]
    fn paths_conflict_empty_sets_never_conflict() {
        assert!(!paths_conflict(&[], &strs(&["anything"])));
        assert!(!paths_conflict(&strs(&["anything"]), &[]));
    }

    #[test]
    fn conflicts_ignores_own_claims_and_editing_intent() {
        let claims = vec![
            // Same owner, overlapping, Merging — not a conflict (it's yours).
            claim("agent-a", &["src/app/session.rs"], ScopeIntent::Merging),
            // Different owner, overlapping, but only Editing — not blocking.
            claim("agent-b", &["src/app/session.rs"], ScopeIntent::Editing),
            // Different owner, overlapping, Merging — THE conflict.
            claim("agent-c", &["src/app/session.rs"], ScopeIntent::Merging),
            // Different owner, Merging, no overlap — not a conflict.
            claim("agent-d", &["src/state/marks.rs"], ScopeIntent::Merging),
        ];
        let hits = conflicts(&claims, "agent-a", &strs(&["src/app/session.rs"]));
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].owner, "agent-c");
    }

    #[test]
    fn conflicts_empty_registry_is_empty() {
        assert_eq!(
            conflicts(&[], "agent-a", &strs(&["x"])),
            [] as [&crate::state::scope_registry::ScopeClaim; 0]
        );
    }

    #[test]
    fn wait_outcome_cleared_beats_timeout_and_keeps_waiting_otherwise() {
        // No conflict → cleared, regardless of the deadline.
        assert_eq!(wait_outcome(false, false), Some(WaitOutcome::Cleared));
        assert_eq!(wait_outcome(false, true), Some(WaitOutcome::Cleared));
        // Conflict persists past the deadline → timed out.
        assert_eq!(wait_outcome(true, true), Some(WaitOutcome::TimedOut));
        // Conflict, still within the window → keep waiting.
        assert_eq!(wait_outcome(true, false), None);
    }
}
