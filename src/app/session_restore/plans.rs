//! How a restore brings each tab of a saved project back: the plan its agent
//! rebuilds, or a fresh start for one whose conversation another spyc runs.

use super::places::{At, Places};
use super::shell_tab::CopyOf;
use super::unsent::BackFrom;
use crate::agent::ResumeAction;
use crate::state::sessions::{Held, SavedProgramState, SavedProject, SavedRemote, SavedTab};

/// A project's tabs as the restore opens them, each with how it comes back.
#[derive(Default)]
pub(super) struct TabPlans {
    pub(super) tabs: Vec<SavedTab>,
    pub(super) plans: Vec<crate::agent::RestorePlan>,
    /// The saved claim owner of each tab that starts fresh because another
    /// spyc's agent is in its conversation; empty for one saved without.
    pub(super) held: Vec<String>,
}

/// `project`'s tabs as the restore opens them, each by the plan its agent
/// rebuilds for it in the directory it spawns in. A tab the plan refuses stays
/// refused, its record whole but in a copy ([`copys_tab`]). Any other tab
/// starts fresh, with nothing resumed
/// ([`crate::agent::resume::fresh_command`]), when the session is still
/// running, or when its plan would resume into something `held`: a second
/// process in a conversation. One of the latter whose jar runs is that jar's:
/// it keeps its record, so its start takes the jar back, its agent still in
/// its own conversation, and starts fresh only if the jar has gone by then
/// (#2482). A copy's tab isn't started, so it isn't one of `held`, and keeps
/// naming the original's program, beside which `^a R` starts nothing. A tab
/// that comes back ended (`from`) resumes nothing until `^a R`.
///
/// SPYC-TRAP(restore-skips-held-conversations): a resumed tab whose
/// conversation another spyc runs splits it silently, so the check reads the
/// plan, not the id alone: a zot's command may name its session.
/// `claude_home` is spyc's own, where a claude tab's conversation is looked for,
/// and `places` what the disks said of the tabs' folders.
pub(super) fn restore_plans(
    project: &SavedProject,
    from: BackFrom<'_>,
    held: &Held,
    claude_home: Option<&std::path::Path>,
    places: &Places,
) -> TabPlans {
    let running = from.copy().is_some();
    let mut out = TabPlans::default();
    for tab in &project.tabs {
        if places.keeps_back(tab, project.anchor()) {
            out.plans.push(unlooked(tab));
            out.tabs.push(match from.copy() {
                Some(copy) => copys_kept_tab(tab, copy),
                None => tab.clone(),
            });
            continue;
        }
        let cwd = if matches!(places.at(&tab.cwd), At::Folder(_)) {
            &tab.cwd
        } else {
            project.anchor()
        };
        let plan = crate::agent::resume::reconstruct_saved_tab(tab, cwd, claude_home);
        let refused = matches!(plan.resume, ResumeAction::Refuse { .. });
        let is_held = !running
            && !refused
            && !from.keeps_ended(tab)
            && resumes(&plan, tab)
            && held.holds(tab, cwd);
        let in_its_jar =
            is_held && crate::pane::jar::held(tab.jar_socket.as_deref(), tab.jar_process).is_some();
        let a_copys = is_held && !in_its_jar && is_a_copys(tab);
        if is_held && !in_its_jar && !a_copys {
            out.held.push(tab.claim_owner.clone());
        }
        let fresh = (running || is_held) && !refused;
        out.tabs.push(if let Some(copy) = from.copy() {
            copys_tab(tab, copy, refused)
        } else if a_copys {
            fresh_but_for_its_program(tab)
        } else if !fresh || in_its_jar {
            tab.clone()
        } else {
            fresh_tab(tab)
        });
        out.plans.push(if fresh {
            crate::agent::RestorePlan {
                command: crate::agent::resume::fresh_command(tab),
                resume: ResumeAction::None,
            }
        } else {
            plan
        });
    }
    out
}

/// The plan of a tab whose folder's disk hasn't answered. It is taken back from
/// its jar, with its conversation, or not opened: this starts nothing.
fn unlooked(tab: &SavedTab) -> crate::agent::RestorePlan {
    let claude = tab.effective_kind() == crate::state::sessions::AgentKind::Claude;
    let session = tab.agent_session_id.clone().filter(|_| claude);
    crate::agent::RestorePlan {
        command: tab.command.clone(),
        resume: session.map_or(ResumeAction::None, |session_id| ResumeAction::ClaudeStdin {
            session_id,
        }),
    }
}

/// Whether `tab` is one an earlier copy left unstarted. A tab on another host
/// names that one there (`remote_tabs::saved_copy_of`).
fn is_a_copys(tab: &SavedTab) -> bool {
    let far = tab.remote.as_ref().map(|far| &far.host);
    tab.copy_of.as_ref().is_some_and(|by| Some(by) != far)
}

/// Whether `plan` resumes a conversation: claude's by typing `/resume`, the
/// others' by a resume its rebuilt command has that a fresh start's doesn't.
fn resumes(plan: &crate::agent::RestorePlan, tab: &SavedTab) -> bool {
    match &plan.resume {
        ResumeAction::ClaudeStdin { .. } => true,
        ResumeAction::None => plan.command != crate::agent::resume::fresh_command(tab),
        ResumeAction::Refuse { .. } | ResumeAction::Unlearned => false,
    }
}

/// Whether `plan`, by which `^a R` or `:start-held` would start `tab`, resumes a
/// conversation that another running spyc's agent is in by now
/// (SPYC-TRAP `restore-skips-held-conversations`).
pub(in crate::app) fn splits_anothers(plan: &crate::agent::RestorePlan, tab: &SavedTab) -> bool {
    resumes(plan, tab)
        && Held::by_running(&crate::state::sessions::load_manifests()).holds(tab, &tab.cwd)
}

/// `tab` as `copy` keeps it, whatever becomes of it there: every record a copy
/// has of the original's tabs is one of these.
///
/// SPYC-TRAP(jar-never-twice): it names no jar, nor the tab id a jar goes by.
/// The copy reads its own record later as any session's, and would take the
/// original's program from a jar named there, running or silent, here or on
/// another host. One the plan `refused`, or on another host, is marked a
/// copy's here, as a held tab is as it opens; the refused one names its
/// conversation still, for when it can be opened.
fn copys_tab(tab: &SavedTab, copy: &CopyOf, refused: bool) -> SavedTab {
    let mut own = if copy.unclaimed {
        fresh_but_for_its_program(tab)
    } else {
        fresh_tab(tab)
    };
    // A tab on another host names that one there (`remote_tabs::saved_copy_of`).
    let far = own.remote.take().map(|far| far.host);
    let held = own.copy_of.take().filter(|by| Some(by) != far.as_ref());
    if refused {
        (own.agent_session_id).clone_from(&tab.agent_session_id);
        (own.agent_session_name).clone_from(&tab.agent_session_name);
    }
    let marked = refused || far.is_some();
    own.copy_of = held.or_else(|| marked.then(|| copy.host.clone()));
    own.remote = far.map(|host| SavedRemote {
        host,
        ..SavedRemote::default()
    });
    own
}

/// [`copys_tab`] for one kept unopened, as its folder hasn't answered: marked a
/// copy's here, no start of its own marking it, so the copy's next restore holds
/// it and starts nothing beside the original's.
fn copys_kept_tab(tab: &SavedTab, copy: &CopyOf) -> SavedTab {
    let own = copys_tab(tab, copy, false);
    SavedTab {
        copy_of: own.copy_of.or_else(|| Some(copy.host.clone())),
        ..own
    }
}

/// `tab` as a restore that starts it fresh keeps it, a copy of a running
/// session's or one whose conversation another spyc's agent is in: without
/// the conversation, tab id and claim owner that agent still has.
fn fresh_tab(tab: &SavedTab) -> SavedTab {
    SavedTab {
        agent_session_id: None,
        agent_session_name: None,
        pane_id: String::new(),
        claim_owner: String::new(),
        jar_socket: None,
        jar_process: None,
        jar_program: None,
        program_state: SavedProgramState::Fresh,
        ..tab.clone()
    }
}

/// [`fresh_tab`], naming the program the original ran, whose end nobody may
/// have seen: a start of the copy's looks for it, and is refused beside it
/// (#2476). One that ran in a jar its save doesn't name can't be told of.
fn fresh_but_for_its_program(tab: &SavedTab) -> SavedTab {
    let unnamed = tab.program_state == SavedProgramState::WrittenBefore
        && tab.jar_program.is_none()
        && tab.jar_socket.is_some();
    SavedTab {
        program_state: if unnamed {
            SavedProgramState::Running
        } else {
            tab.program_state
        },
        jar_program: tab.jar_program,
        ..fresh_tab(tab)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{UUID, tab};
    use super::*;
    use crate::state::sessions::Manifest;

    /// A tab whose conversation another spyc's agent may be in is judged by
    /// its jar (#2482): one that runs keeps the tab's whole record, so its
    /// start takes the jar back, under a fresh command should the jar go
    /// first. One whose jar has gone starts fresh, with no jar and no id.
    #[test]
    fn a_held_tab_whose_jar_runs_is_taken_back_by_its_jar() {
        let dir = tempfile::tempdir().expect("a directory for the jars");
        let live = dir.path().join("live.sock");
        let _jar = std::os::unix::net::UnixListener::bind(&live).expect("bind a jar");
        let gone = dir.path().join("gone.sock");
        let in_jar = |socket: &std::path::Path, id: Option<&str>| SavedTab {
            agent_session_id: id.map(str::to_owned),
            jar_socket: Some(socket.to_path_buf()),
            pane_id: "its-pane".into(),
            claim_owner: "its-owner".into(),
            ..tab("codex --model o3", None)
        };
        let tabs = vec![
            in_jar(&live, None),
            in_jar(&live, Some(UUID)),
            in_jar(&gone, Some(UUID)),
        ];
        let mut held = Held::default();
        let home = std::path::Path::new("/tmp/codex-home");
        held.add_running(
            crate::state::sessions::AgentKind::Codex,
            [UUID],
            std::path::Path::new("/tmp"),
            Some(home),
        );
        let manifest = Manifest::one_project(1, 0, "SAGE", "/tmp", tabs.clone());
        let plans = restore_plans(
            &manifest.projects[0],
            BackFrom::Save,
            &held,
            None,
            &Places::default(),
        );
        let json = |tabs: &[SavedTab]| serde_json::to_value(tabs).expect("tabs are JSON");
        let running = json(&plans.tabs[..2]);
        assert_eq!(running, json(&tabs[..2]), "a running jar's record changed");
        let fresh: Vec<SavedTab> = tabs.iter().map(fresh_tab).collect();
        assert_eq!(json(&plans.tabs[2..]), json(&fresh[2..]));
        for plan in &plans.plans {
            assert_eq!(plan.command, "codex --model o3", "it may resume");
        }
        assert_eq!(plans.held, ["its-owner"], "only the last starts fresh");
        let copy_of = super::super::shell_tab::CopyOf {
            host: "here".into(),
            elsewhere: false,
            unclaimed: false,
        };
        let copy = BackFrom::Copy(&copy_of);
        let copy = restore_plans(&manifest.projects[0], copy, &held, None, &Places::default());
        assert_eq!(
            json(&copy.tabs),
            json(&fresh),
            "a copy took a running session's jar"
        );
    }

    /// A tab an earlier copy left unstarted, the original's codex running again
    /// in its directory, keeps the program it is held beside and starts nothing
    /// fresh. One in a jar that runs keeps its whole record.
    #[test]
    fn a_copys_held_tab_keeps_the_program_it_is_beside() {
        let dir = tempfile::tempdir().expect("a directory for the jars");
        let live = dir.path().join("live.sock");
        let _jar = std::os::unix::net::UnixListener::bind(&live).expect("bind a jar");
        let beside = crate::pane::jar::process_of(std::process::id());
        assert!(beside.is_some(), "premise: this test's own start is read");
        let copys = |jar_socket| SavedTab {
            jar_socket,
            jar_program: beside,
            copy_of: Some("here".into()),
            claim_owner: "its-owner".into(),
            ..tab("codex", None)
        };
        let mut held = Held::default();
        held.add_running(
            crate::state::sessions::AgentKind::Codex,
            [UUID],
            std::path::Path::new("/tmp"),
            Some(std::path::Path::new("/tmp/codex-home")),
        );
        let tabs = vec![copys(None), copys(Some(live))];
        let manifest = Manifest::one_project(1, 0, "SAGE", "/tmp", tabs.clone());
        let plans = restore_plans(
            &manifest.projects[0],
            BackFrom::Save,
            &held,
            None,
            &Places::default(),
        );
        assert_eq!(plans.tabs[0].jar_program, beside);
        assert_eq!(plans.tabs[0].copy_of.as_deref(), Some("here"));
        assert_eq!(plans.plans[0].command, "codex", "it may resume");
        assert!(plans.held.is_empty(), "counted as starting fresh");
        let json = |tab: &SavedTab| serde_json::to_value(tab).expect("a tab is JSON");
        assert_eq!(json(&plans.tabs[1]), json(&tabs[1]));
    }

    /// A copy's tab on another host names that host and no jar there, started
    /// or refused, and is a copy's: its own record, read later, takes back
    /// none of the original's.
    #[test]
    fn a_copys_tab_on_another_host_names_no_jar_there() {
        let far = SavedRemote {
            host: "devbox".into(),
            instance: "i".into(),
            socket: "/run/0123456789abcdef.sock".into(),
        };
        let tabs = ["cat", "codex 'fix it'"].map(|command| SavedTab {
            remote: Some(far.clone()),
            // As every tab of no copy there is saved.
            copy_of: Some(far.host.clone()),
            ..tab(command, None)
        });
        let manifest = Manifest::one_project(1, 0, "SAGE", "/tmp", tabs.to_vec());
        for unclaimed in [false, true] {
            let copy = super::super::shell_tab::CopyOf {
                host: "here".into(),
                elsewhere: false,
                unclaimed,
            };
            let from = BackFrom::Copy(&copy);
            let (held, places) = (Held::default(), Places::default());
            let plans = restore_plans(&manifest.projects[0], from, &held, None, &places);
            assert_eq!(plans.tabs.len(), 2);
            for tab in &plans.tabs {
                let there = tab.remote.as_ref().expect("still on the other host");
                assert_eq!(there.host, "devbox");
                assert_eq!((&*there.socket, &*there.instance), ("", ""));
                assert_eq!(tab.copy_of.as_deref(), Some("here"), "{}", tab.command);
            }
        }
    }

    /// A tab whose program had ended when it was handed over keeps its record,
    /// though another spyc's agent is in its conversation: it isn't started, so
    /// it isn't started fresh. After a quit one that may have run nothing is.
    #[test]
    fn an_ended_tab_handed_over_is_not_started_fresh() {
        let ended = SavedTab {
            program_state: crate::state::sessions::SavedProgramState::Ended,
            agent_session_id: Some(UUID.into()),
            ..tab("codex --model o3", None)
        };
        let mut held = Held::default();
        held.add_running(
            crate::state::sessions::AgentKind::Codex,
            [UUID],
            std::path::Path::new("/tmp"),
            Some(std::path::Path::new("/tmp/codex-home")),
        );
        let manifest = Manifest::one_project(1, 0, "SAGE", "/tmp", vec![ended.clone()]);
        let json = |tab: &SavedTab| serde_json::to_value(tab).expect("a tab is JSON");
        for (from, kept) in [(BackFrom::Handover, true), (BackFrom::Save, false)] {
            let plans = restore_plans(&manifest.projects[0], from, &held, None, &Places::default());
            assert_eq!(json(&plans.tabs[0]) == json(&ended), kept);
            assert_eq!(plans.held.is_empty(), kept);
        }
    }

    /// So does one whose save names what ran, after a quit too: it stays ended.
    #[test]
    fn a_tab_saved_as_ended_is_not_started_fresh_after_a_quit() {
        let ended = SavedTab {
            program_state: crate::state::sessions::SavedProgramState::Ended,
            jar_program: crate::pane::jar::process_of(std::process::id()),
            agent_session_id: Some(UUID.into()),
            ..tab("codex --model o3", None)
        };
        assert!(ended.says_it_ran(), "premise");
        let mut held = Held::default();
        held.add_running(
            crate::state::sessions::AgentKind::Codex,
            [UUID],
            std::path::Path::new("/tmp"),
            Some(std::path::Path::new("/tmp/codex-home")),
        );
        let manifest = Manifest::one_project(1, 0, "SAGE", "/tmp", vec![ended.clone()]);
        let json = |tab: &SavedTab| serde_json::to_value(tab).expect("a tab is JSON");
        for from in [BackFrom::Save, BackFrom::SaveOfEarlierBoot] {
            let plans = restore_plans(&manifest.projects[0], from, &held, None, &Places::default());
            assert_eq!(json(&plans.tabs[0]), json(&ended));
            assert!(plans.held.is_empty(), "started fresh");
        }
    }

    /// A plan resumes when it adds a resume to the fresh start, never one an
    /// older save kept in its command, nor a wrapper's.
    #[test]
    fn a_plan_resumes_when_it_adds_a_resume_to_the_fresh_start() {
        let at = std::path::Path::new("/tmp");
        for command in ["codex", "codex resume --last"] {
            for id in [Some(UUID.to_owned()), None] {
                let saved = SavedTab {
                    agent_session_id: id.clone(),
                    ..tab(command, None)
                };
                let plan = crate::agent::resume::reconstruct_saved_tab(&saved, at, None);
                assert_eq!(resumes(&plan, &saved), id.is_some(), "{}", plan.command);
            }
        }
        let wrapper = tab("my-codex", Some("codex"));
        let plan = crate::agent::resume::reconstruct_saved_tab(&wrapper, at, None);
        assert!(!resumes(&plan, &wrapper), "{}", plan.command);
    }
}
