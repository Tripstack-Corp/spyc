//! The versions `:pane-info` shows (#2889): spyc's own, the jar's, and those of
//! the program spyc started and the one in front, each of the process that
//! runs. Read on the view's worker, from what a process or its agent recorded
//! of itself; no program is started to say one.
//!
//! An agent's is told by [`running_version::of`], and said to be unknown when
//! nothing tells it. An ordinary program's is shown only where the path of the
//! file it runs names one. A tab on another host has its processes and its
//! agent's files there, so only its jar's version is known here.

use std::path::{Path, PathBuf};

use super::Found;
use crate::agent::claude_home::Lookup;
use crate::agent::running_version::{self, AgentProcess};
use crate::app::jar_upgrades;
use crate::app::shell_agents::identify;
use crate::proc_group::Member;
use crate::state::sessions::AgentKind;

/// What a worker needs, beside the tab's processes, to tell their versions.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Asks {
    /// The tab is on another host: a pid of its is none of this machine's.
    pub far: bool,
    /// The program's pid as spyc knows it, for a tab whose jar doesn't say.
    pub program: Option<u32>,
    /// The agent spyc started the tab as.
    pub launched: AgentKind,
    pub claude_home: Lookup,
    /// The tab's Codex home, and its conversation there.
    pub codex: Option<(PathBuf, String)>,
    /// The version the tab's status line last gave, and when it came, in
    /// seconds since the epoch.
    pub statusline: Option<(String, u64)>,
    /// The tab's jar, and the store's `spyc-jar` that this spyc's jars run.
    pub jar: Option<PathBuf>,
    pub entry: Option<PathBuf>,
}

/// What is said of one process's version.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Version {
    /// Nothing: no agent, and its path names none.
    #[default]
    Unsaid,
    /// The version, after the name of whose it is when that isn't the process
    /// shown.
    Known(String),
    /// What tells it hasn't been read in time.
    NotYet,
    /// An agent's that nothing tells, named as in [`Self::Known`].
    Unknown(Option<&'static str>),
}

impl Version {
    /// What its line says, if it has one.
    pub fn words(&self) -> Option<String> {
        match self {
            Self::Unsaid => None,
            Self::Known(version) => Some(version.clone()),
            Self::NotYet => Some("not known yet".to_owned()),
            Self::Unknown(None) => Some("unknown".to_owned()),
            Self::Unknown(Some(whose)) => Some(format!("unknown ({whose})")),
        }
    }
}

/// This spyc's version and build, as `:version` says them; the version alone
/// for one built outside a repository.
pub fn ours() -> &'static str {
    crate::VERSION.trim_end_matches(" ()")
}

/// A jar's version and build as [`ours`] says spyc's, from the `jar` and
/// `commit` of its describe; empty when they hold no version.
pub fn of_jar(jar: &str, commit: &str) -> String {
    let version = jar.split(' ').next().and_then(running_version::plain);
    let build = commit.len() <= 40 && commit.bytes().all(|b| b.is_ascii_alphanumeric());
    match version {
        Some(version) if build && !commit.is_empty() => format!("{version} ({commit})"),
        Some(version) => version.to_owned(),
        None => String::new(),
    }
}

/// Whether the jar in `found` is of another build than this spyc: another
/// version or commit, or for a jar of this machine, another file than the one
/// this spyc's jars run.
fn another_build(asks: &Asks, found: &Found) -> bool {
    if found.jar_version.is_empty() {
        return false;
    }
    if found.jar_version != ours() {
        return true;
    }
    let (Some(jar), Some(entry), false) = (&asks.jar, &asks.entry, asks.far) else {
        return false;
    };
    let ours = entry.parent().and_then(Path::file_name);
    // One outside any store names no build.
    !found.jar_build.is_empty()
        && ours.is_some_and(|ours| ours != found.jar_build.as_str())
        && !jar_upgrades::own_copy(&found.jar_build, jar, entry)
}

/// Fill in the versions of what `found` names. Blocking: run off the loop.
pub fn fill(asks: &Asks, found: &mut Found) {
    found.jar_other = another_build(asks, found);
    let said = found.program_pid.parse().ok();
    let program = said.or(asks.program).filter(|_| !found.ended);
    let front = found.fg_pid.parse::<u32>().ok().filter(|pid| *pid != 0);
    if asks.far {
        let agent = |is: bool| {
            if is {
                Version::Unknown(None)
            } else {
                Version::Unsaid
            }
        };
        let launched = asks.launched != AgentKind::Other;
        found.program_version = agent(launched && program.is_some());
        let in_front = crate::agent::detect(&found.fg_command).kind() != AgentKind::Other;
        found.fg_version = agent(in_front || launched && front.is_some() && front == program);
        return;
    }
    let told = |pid: u32| version_in(asks, pid, program == Some(pid));
    found.fg_version = front.map_or_default(told);
    found.program_version = if program == front {
        found.fg_version.clone()
    } else {
        program.map_or_default(told)
    };
    // An agent behind a wrapper, in front in a group of its own.
    if found.program_version == Version::Unknown(None)
        && front.is_some_and(|pid| identify(&crate::proc_group::members(pid)).is_some())
        && program != front
    {
        found.program_version = Version::Unsaid;
    }
}

/// What is said of the version of the process `pid`, which leads a group,
/// `program` being whether spyc started it: that of the agent in the group, else
/// its own.
fn version_in(asks: &Asks, pid: u32, program: bool) -> Version {
    let members = crate::proc_group::members(pid);
    let (kind, member) = match identify(&members) {
        Some(found) => found,
        None if program && asks.launched != AgentKind::Other => {
            match members.iter().find(|m| m.pid == pid) {
                Some(member) => (asks.launched, member),
                None => return Version::Unknown(None),
            }
        }
        None => return ordinary(pid),
    };
    let profile = crate::agent::profile_for(kind);
    let whose = (member.pid != pid).then(|| profile.name());
    let Some(version) = of_agent(asks, kind, member) else {
        return Version::Unknown(whose);
    };
    Version::Known(whose.map_or_else(|| version.clone(), |name| format!("{name} {version}")))
}

fn of_agent(asks: &Asks, kind: AgentKind, member: &Member) -> Option<String> {
    // A start that can't be read tells this process from no earlier one.
    if member.started_epoch_secs == 0 {
        return None;
    }
    let exe = crate::pane::jar::image::path_of(member.pid);
    let claude_home = asks.claude_home.resolve();
    let process = AgentProcess {
        pid: member.pid,
        started: member.started_epoch_secs,
        argv: &member.argv,
        exe: exe.as_deref(),
        claude_home: claude_home.as_deref(),
        codex: (asks.codex.as_ref()).map(|(home, id)| (home.as_path(), id.as_str())),
        statusline: (asks.statusline.as_ref()).map(|(version, at)| (version.as_str(), *at)),
    };
    running_version::of(crate::agent::profile_for(kind), &process)
}

/// An ordinary program's version, with its name, since the command may be a
/// script's: where the path of the file it runs names one.
fn ordinary(pid: u32) -> Version {
    let named = || {
        let exe = crate::pane::jar::image::path_of(pid)?;
        let program = exe.file_name()?.to_str()?;
        let version = running_version::in_path(&exe, program)?;
        Some(format!("{} {version}", spyc_jar::clean::seen(program)))
    };
    named().map_or(Version::Unsaid, Version::Known)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_jars_version_is_said_as_spycs_and_only_if_it_is_one() {
        for (jar, commit, want) in [
            ("3.0.1 /opt/jars/a b/spyc-jar", "0123abc", "3.0.1 (0123abc)"),
            ("3.0.1 /opt/jars/spyc-jar", "", "3.0.1"),
            ("3.0.1 /opt/jars/spyc-jar", "01\u{1b}[2J", "3.0.1"),
            ("3.0\u{1b}[2J /opt/jars/spyc-jar", "0123abc", ""),
            ("", "0123abc", ""),
        ] {
            assert_eq!(of_jar(jar, commit), want, "{jar:?} {commit:?}");
        }
        assert_eq!(of_jar(&"3".repeat(5000), "0123abc"), "", "a very long one");
    }

    /// Another version or commit is another build, and so is another file of the
    /// same commit; the jar's own copy of spyc's file isn't asked for here.
    #[test]
    fn a_jar_of_another_build_is_told_from_spycs_own() {
        let found = |version: &str, build: &str| Found {
            jar_version: version.into(),
            jar_build: build.into(),
            ..Found::default()
        };
        let here = Asks {
            jar: Some("/nowhere/jars/a.sock".into()),
            entry: Some("/nowhere/store/new-build/spyc-jar".into()),
            ..Asks::default()
        };
        let far = Asks {
            far: true,
            ..here.clone()
        };
        for (asks, version, build, want) in [
            (&here, ours(), "new-build", false),
            (&here, ours(), "", false),
            (&here, ours(), "old-build", true),
            (&here, "3.0.1 (0123abc)", "new-build", true),
            (&here, "", "", false),
            (&far, ours(), "another-machines", false),
            (&far, "3.0.1 (0123abc)", "", true),
        ] {
            assert_eq!(
                another_build(asks, &found(version, build)),
                want,
                "{version} {build}"
            );
        }
    }

    /// A pid of another host's names some other process here, so none is read:
    /// this test's own would be.
    #[test]
    fn a_tab_on_another_host_has_no_process_read_here() {
        let own = std::process::id().to_string();
        let version_of = |launched, command: &str, program: &str| {
            let asks = Asks {
                far: true,
                launched,
                ..Asks::default()
            };
            let mut found = Found {
                program_pid: program.into(),
                fg_pid: own.clone(),
                fg_command: command.into(),
                ..Found::default()
            };
            fill(&asks, &mut found);
            (found.program_version, found.fg_version)
        };
        let unknown = || Version::Unknown(None);
        let agent = version_of(AgentKind::Claude, "claude --resume", &own);
        assert_eq!(agent, (unknown(), unknown()));
        let in_a_shell = version_of(AgentKind::Other, "claude", "1");
        assert_eq!(in_a_shell, (Version::Unsaid, unknown()));
        let shell = version_of(AgentKind::Other, "zsh", &own);
        assert_eq!(shell, (Version::Unsaid, Version::Unsaid));
    }

    /// An ended program's pid may be another process's by now: none is read
    /// for it, nor is its version said to be unknown.
    #[test]
    fn an_ended_program_has_no_version() {
        let asks = Asks {
            launched: AgentKind::Claude,
            ..Asks::default()
        };
        for (ended, want) in [(false, Version::Unknown(None)), (true, Version::Unsaid)] {
            let mut found = Found {
                program_pid: std::process::id().to_string(),
                ended,
                ..Found::default()
            };
            fill(&asks, &mut found);
            assert_eq!(found.program_version, want, "ended: {ended}");
        }
    }

    /// No agent, and the path of its file names no version: nothing is said.
    #[test]
    fn an_ordinary_program_has_no_line() {
        assert_eq!(
            version_in(&Asks::default(), std::process::id(), true),
            Version::Unsaid
        );
        assert_eq!(Version::Unsaid.words(), None);
    }
}
