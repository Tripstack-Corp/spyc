//! What a session's restore came to, in one flash: whether it was a copy and
//! why, then what it left out, kept unopened or couldn't open, or found ended.
//!
//! A `spyc -r` pick acts on what its picker asked as it opened, and another
//! spyc may have ended a jar that was silent then, or that answered with no
//! owner or naming a spyc that has gone (#2225), or that another spyc held
//! as the picker asked, before a pick asked again: a listing in an open picker
//! is not a claim (#2380). The restore looks at each such jar again first
//! ([`ended_since_asked`]); one gone is neither kept for a later restore nor
//! said to be, its tab is restored as one whose jar has gone, and the flash
//! says its program ended, not by this spyc, naming it as the offer of jars no
//! spyc owns names it. It says neither who ended it nor when: a jar with no
//! owner also goes once its program has ended, leaving the same evidence, and
//! it keeps that program's exit a while first, so the program may have ended
//! before its jar was asked. A jar already gone as the picker judged the row is
//! said as nothing.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::RestoreOutcome;
use crate::app::App;
use crate::state::sessions::{Judged, Manifest, SavedProject, SavedTab, Taken};

/// What `judged` said of `manifest`'s jars, without the tabs' and tasks'
/// jars that didn't answer then, or answered with no owner or naming a gone
/// spyc (`Judged::answered`), and have gone since, by the evidence a judge
/// takes as gone (`place::gone`: a free lock, or no socket and no lock
/// held; never a refused connection, SPYC-TRAP `jar-gone-on-evidence`).
/// With it, how each tab's and task's jar is named that was still there as
/// `judged` was given (`Judged::asked`), or as a picker's verdict before it
/// was, `asked_first` (#2225), and has gone since; one gone before isn't,
/// nor is one a running spyc has now (`Judged::held`, #1882). A copy of a
/// session another spyc has keeps no jar, so nothing is looked at.
pub(super) fn ended_since_asked(
    manifest: &Manifest,
    judged: &Judged,
    asked_first: &HashSet<PathBuf>,
) -> (Judged, Vec<String>) {
    use crate::pane::jar::place::gone;
    if judged.taken.is_some() {
        return (judged.clone(), Vec::new());
    }
    let there = judged.asked(manifest);
    let mut now = judged.clone();
    // Whether the program of the jar at `socket` ended since; its jar, gone
    // since or before, is no longer one to keep.
    let mut ended = |socket: &Path| {
        if !gone(socket) {
            return false;
        }
        now.unanswered.remove(socket);
        now.answered.remove(socket);
        // A running spyc's now: it may be starting there again.
        !judged.held.contains(socket) && (there.contains(socket) || asked_first.contains(socket))
    };
    let mut names = Vec::new();
    for project in &manifest.projects {
        for tab in &project.tabs {
            if tab.jar_socket.as_deref().is_some_and(&mut ended) {
                names.push(saved_tab_named(tab, project));
            }
        }
    }
    for task in &manifest.tasks {
        if !ended(&task.jar_socket) {
            continue;
        }
        let name = if task.title.is_empty() {
            crate::shell::assignments::without_values(&task.cmd_display)
        } else {
            crate::pane::tabs::task_name(&task.title)
        };
        names.push(format!("{} (task)", crate::pane::tabs::shown_label(&name)));
    }
    (now, names)
}

/// A saved tab of `project` named as the look names an orphan's jar: by its
/// label, else its command, else where it started, and the project it was
/// in.
fn saved_tab_named(tab: &SavedTab, project: &SavedProject) -> String {
    let project_label = if project.label.is_empty() {
        crate::state::sessions::label_of(project.anchor())
    } else {
        project.label.clone()
    };
    let label = if tab.label.is_empty() {
        crate::shell::assignments::without_values(&tab.command)
    } else {
        crate::pane::tabs::restored_label(&tab.label, &tab.command)
    };
    if label.is_empty() {
        return format!(
            "{} (in {})",
            spyc_jar::clean::shown_path(&tab.cwd.to_string_lossy(), spyc_jar::clean::NAME_AT_MOST),
            spyc_jar::clean::shown_name(&project_label)
        );
    }
    format!(
        "{} (in {})",
        crate::pane::tabs::shown_label(&label),
        spyc_jar::clean::shown_name(&project_label)
    )
}

/// What a restore says of its copy of `name`, which another spyc has, or may:
/// `taken` says how, `pid` is the one it was saved by, and `by` names the
/// spyc that claimed it, or says why no claim could be made.
fn copy_headline(name: &str, taken: Taken, pid: Option<u32>, by: Option<&str>) -> String {
    // Each says only what was found: a running pid, a session jar running
    // its spyc, or a jar another process owns.
    let whose = match (taken, pid) {
        (Taken::Running, Some(pid)) => format!("running in pid {pid}"),
        (Taken::Running, None) => "which another spyc runs".to_owned(),
        (Taken::SessionJar, _) => "which its own jar's spyc is taking".to_owned(),
        (Taken::HandingOver, _) => "which is on its way to another spyc".to_owned(),
        (Taken::JarsHeld, _) => "a jar of which another process owns".to_owned(),
        (Taken::Claimed, _) => by.unwrap_or("which another spyc took first").to_owned(),
        (Taken::Unclaimed, _) => "as no claim on it could be made".to_owned(),
    };
    // Nobody is known to have it, so what brings it back is said (#2476).
    let here = if taken == Taken::Unclaimed {
        format!(
            "some tabs weren't started, as the originals may still run. Once spyc can write to \
             its state folder, quit and run `spyc -r` ({})",
            by.unwrap_or("couldn't claim it")
        )
    } else {
        "its agents start fresh here".to_owned()
    };
    format!("restored a copy of {name}, {whose}; {here}")
}

impl App {
    /// What the restore came to, in one flash: whether it was a copy and why,
    /// then any tabs kept unopened and anything that went wrong opening a
    /// project, so none of them hides another.
    pub(super) fn flash_restored(
        &mut self,
        manifest: &Manifest,
        judged: &Judged,
        others: &RestoreOutcome,
    ) {
        // The name came off disk, perhaps another machine's (#1848).
        let name = if manifest.name.is_empty() {
            "(unnamed)".to_owned()
        } else {
            spyc_jar::clean::shown_name(&manifest.name)
        };
        let total = manifest.projects.len();
        // The save that lists what it kept has failed (#2100).
        let unsaved = self.say_unsaved();
        let kept = if unsaved.is_some() {
            "kept"
        } else {
            "kept saved"
        };
        // A copy of a session another spyc has takes no jar, so only a
        // restore that isn't one says what it left alone.
        let unanswered = (judged.taken.is_none() && !judged.unanswered.is_empty()).then(|| {
            format!(
                "{} didn't answer, {kept} for a later restore",
                crate::words::counted(judged.unanswered.len(), "jar")
            )
        });
        let headline = if let Some(saved) = manifest.saved_where() {
            format!("restored a copy of {name}, {saved}; its agents start fresh here")
        } else if let Some(taken) = judged.taken {
            copy_headline(&name, taken, manifest.pid, others.taken_by.as_deref())
        } else if !others.unopened.is_empty() {
            format!(
                "restored {} of {total} projects of {name} as a copy, without {}, which the session keeps",
                total - others.unopened.len(),
                others.unopened.join(", ")
            )
        } else if let Some(unanswered) = &unanswered {
            format!("restored {name} as a copy: {unanswered}")
        } else if let Some(saved_by) = saved_by_2x(others.saved_for_2x) {
            let projects = if total > 1 {
                format!(" ({total} projects)")
            } else {
                String::new()
            };
            format!("restored {name}{projects}, saved by {saved_by}: 2.x can no longer restore it")
        } else if total > 1 {
            format!("session restored: {total} projects")
        } else {
            "session restored".to_owned()
        };
        // A tab kept for a later restore is said with the jars that didn't
        // answer.
        let unopened = (self.state.open_projects())
            .flat_map(|p| &p.deferred_tabs)
            .filter(|d| !self.keeps_for_a_later_restore(&d.tab))
            .count();
        let mut parts = self.restored_parts(headline, &manifest.name);
        // Never said as kept: its jar has gone (#2380). Said right after
        // the headline, so the copy's name doesn't push it off the line.
        // Its program may have ended by itself as well as by another spyc,
        // and before its jar, which keeps the exit a while, was asked: the jar
        // leaves the same evidence each way, so no time is claimed.
        let ended = match others.ended.as_slice() {
            [] => None,
            [one] => Some(format!("{one} ended, not by this spyc")),
            many => Some(format!(
                "{} ended, not by this spyc",
                crate::app::orphan_jars::some_of(many)
            )),
        };
        if let Some(ended) = ended {
            parts.insert(1, ended);
        }
        if let Some(left) = &others.left_with {
            parts.insert(1, left.clone());
        }
        if let Some(unanswered) = unanswered.filter(|_| !others.unopened.is_empty()) {
            parts.push(unanswered);
        }
        if !others.held.is_empty() {
            parts.push(format!(
                "{} {}",
                crate::words::counted(others.held.len(), "tab"),
                crate::words::plural(
                    others.held.len(),
                    "starts fresh: another spyc has its conversation",
                    "start fresh: another spyc has their conversations"
                )
            ));
        }
        parts.extend(self.fresh_starts());
        let unstarted = self.unstarted_for_their_prompts();
        if unstarted > 0 {
            parts.push(format!(
                "{} not started: ^a R starts one and may send its prompt again",
                crate::words::counted(unstarted, "tab")
            ));
        }
        if unopened > 0 {
            parts.push(format!(
                "{} not opened, {kept} (session info says why)",
                crate::words::counted(unopened, "tab")
            ));
        }
        parts.extend(unsaved);
        parts.extend(others.problems.iter().cloned());
        let text = parts.join("; ");
        if parts.len() > 1 {
            self.state.flash_error(text);
        } else {
            self.state.flash_info(text);
        }
    }
}

/// Which spyc saved the file a restore adopted, from the version it was
/// saved at when spyc 2.x restores it: the restore's next save rewrites it as
/// this version, which 2.x skips. A copy adopts no file, so it says nothing of
/// 2.x.
fn saved_by_2x(version: Option<u32>) -> Option<&'static str> {
    match version? {
        1 => Some("spyc 2.2 or older"),
        _ => Some("spyc 2.x"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #2380: of the jars that didn't answer when the picker asked, one whose
    /// socket has gone since, with no lock held, has gone since it was asked:
    /// the restore doesn't keep it and names it as the offer would. One still
    /// answering at its socket stays unanswered.
    #[test]
    fn a_jar_gone_since_it_was_asked_is_named_ended_not_kept() {
        let dir = tempfile::tempdir().expect("a directory for the jars");
        let gone = dir.path().join("gone.sock");
        let live = dir.path().join("live.sock");
        let _listening = std::os::unix::net::UnixListener::bind(&live).expect("bind a jar");
        let tab = |socket: &Path, label: &str| -> SavedTab {
            serde_json::from_value(serde_json::json!({
                "command": "sh", "label": label, "cwd": "/", "jar_socket": socket
            }))
            .unwrap()
        };
        let manifest = Manifest::one_project(
            1,
            0,
            "SAGE",
            "/work/alpha",
            vec![tab(&gone, "sh"), tab(&live, "make")],
        );
        let judged = Judged {
            unanswered: [gone, live.clone()].into_iter().collect(),
            ..Judged::default()
        };
        let (now, ended) = ended_since_asked(&manifest, &judged, &HashSet::new());
        assert_eq!(ended, vec!["sh (in alpha)".to_owned()]);
        assert_eq!(now.unanswered, std::iter::once(live).collect());
    }

    /// #2380: of the jars that answered the picker with no owner, one whose
    /// socket has gone since is named as ended; one still there stays answered.
    /// A jar the judge found gone as it asked, in neither set, isn't named.
    #[test]
    fn a_jar_that_answered_and_has_gone_since_is_named_ended() {
        let dir = tempfile::tempdir().expect("a directory for the jars");
        let gone = dir.path().join("gone.sock");
        let live = dir.path().join("live.sock");
        let crashed = dir.path().join("crashed.sock");
        let _listening = std::os::unix::net::UnixListener::bind(&live).expect("bind a jar");
        let tab = |socket: &Path, label: &str| -> SavedTab {
            serde_json::from_value(serde_json::json!({
                "command": "sh", "label": label, "cwd": "/", "jar_socket": socket
            }))
            .unwrap()
        };
        let manifest = Manifest::one_project(
            1,
            0,
            "SAGE",
            "/work/alpha",
            vec![tab(&gone, "sh"), tab(&live, "make"), tab(&crashed, "vi")],
        );
        let judged = Judged {
            answered: [gone, live.clone()].into_iter().collect(),
            ..Judged::default()
        };
        let (now, ended) = ended_since_asked(&manifest, &judged, &HashSet::new());
        assert_eq!(ended, vec!["sh (in alpha)".to_owned()]);
        assert_eq!(now.answered, std::iter::once(live).collect());
    }

    /// #2380 with #2225: a picker found a session's jars held by its running
    /// spyc, and the pick, that spyc having gone, asked them again. A jar the
    /// picker found there and gone by the pick, in no set of the second ask, is
    /// named as ended. One the picker didn't find there isn't named.
    #[test]
    fn a_jar_a_held_back_picker_found_and_gone_by_the_pick_is_named_ended() {
        let dir = tempfile::tempdir().expect("a directory for the jars");
        let gone = dir.path().join("gone.sock");
        let live = dir.path().join("live.sock");
        let crashed = dir.path().join("crashed.sock");
        let _listening = std::os::unix::net::UnixListener::bind(&live).expect("bind a jar");
        let tab = |socket: &Path, label: &str| -> SavedTab {
            serde_json::from_value(serde_json::json!({
                "command": "sh", "label": label, "cwd": "/", "jar_socket": socket
            }))
            .unwrap()
        };
        let manifest = Manifest::one_project(
            1,
            0,
            "SAGE",
            "/work/alpha",
            vec![tab(&gone, "sh"), tab(&live, "make"), tab(&crashed, "vi")],
        );
        let running = Judged::running(&manifest).asked(&manifest);
        assert_eq!(
            running,
            std::iter::once(live.clone()).collect(),
            "a picker that found the session's spyc running found each jar still there"
        );
        let held = Judged {
            taken: Some(Taken::JarsHeld),
            held: std::iter::once(gone).collect(),
            on_its_way: std::iter::once(live).collect(),
            ..Judged::default()
        };
        let (_, ended) = ended_since_asked(&manifest, &Judged::default(), &held.asked(&manifest));
        assert_eq!(ended, vec!["sh (in alpha)".to_owned()]);
    }

    /// #2380 with #1882: a tab a running spyc has started again since the
    /// picker asked, its jar still starting, reads as gone by its files. The
    /// jar is that spyc's (`Judged::held`, read once the claim is won), so
    /// the program isn't named as ended.
    #[test]
    fn a_jar_a_running_spyc_has_now_is_never_named_ended() {
        let dir = tempfile::tempdir().expect("a directory for the jars");
        let [theirs, gone] = ["theirs", "gone"].map(|n| dir.path().join(format!("{n}.sock")));
        let tab = |socket: &Path, label: &str| -> SavedTab {
            serde_json::from_value(serde_json::json!({
                "command": "sh", "label": label, "cwd": "/", "jar_socket": socket
            }))
            .unwrap()
        };
        let tabs = vec![tab(&theirs, "sh"), tab(&gone, "make")];
        let manifest = Manifest::one_project(1, 0, "SAGE", "/work/alpha", tabs);
        let asked_first = HashSet::from([theirs.clone(), gone]);
        let judged = Judged {
            held: std::iter::once(theirs).collect(),
            ..Judged::default()
        };
        let (_, ended) = ended_since_asked(&manifest, &judged, &asked_first);
        assert_eq!(ended, vec!["make (in alpha)".to_owned()]);
    }

    /// #2380: a background task whose jar has gone since it was asked is named
    /// as ended, by its title, or by its command where it has none.
    #[test]
    fn a_task_whose_jar_has_gone_since_it_was_asked_is_named_ended() {
        let dir = tempfile::tempdir().expect("a directory for the jars");
        let [titled, bare, live] =
            ["titled", "bare", "live"].map(|n| dir.path().join(format!("{n}.sock")));
        let _listening = std::os::unix::net::UnixListener::bind(&live).expect("bind a jar");
        let task = |title: &str, command: &str, socket: &Path| crate::state::sessions::SavedTask {
            title: title.into(),
            cmd_display: command.into(),
            jar_socket: socket.to_path_buf(),
        };
        let mut manifest = Manifest::one_project(1, 0, "SAGE", "/work/alpha", Vec::new());
        manifest.tasks = vec![
            task("! KEY=hunter2 make", "KEY=hunter2 make", &titled),
            task("", "KEY=hunter2 cargo test", &bare),
            task("! top", "top", &live),
        ];
        let judged = Judged {
            answered: [titled, bare, live].into_iter().collect(),
            ..Judged::default()
        };
        let (_, ended) = ended_since_asked(&manifest, &judged, &HashSet::new());
        assert_eq!(ended, ["! make (task)", "KEY=… cargo test (task)"]);
    }

    /// #2380: a verdict that asked no jar leaves every one unanswered, those
    /// already gone too (`Judged::not_there`). Neither is kept once gone, and
    /// only the one that was still there is named as ended.
    #[test]
    fn a_jar_gone_before_an_unasked_verdict_is_neither_kept_nor_named() {
        let dir = tempfile::tempdir().expect("a directory for the jars");
        let [before, since] = ["before", "since"].map(|n| dir.path().join(format!("{n}.sock")));
        let tab = |socket: &Path, label: &str| -> SavedTab {
            serde_json::from_value(serde_json::json!({
                "command": "sh", "label": label, "cwd": "/", "jar_socket": socket
            }))
            .unwrap()
        };
        let tabs = vec![tab(&before, "sh"), tab(&since, "make")];
        let manifest = Manifest::one_project(1, 0, "SAGE", "/work/alpha", tabs);
        let listening = std::os::unix::net::UnixListener::bind(&since).expect("bind a jar");
        let judged = Judged::none_asked(&manifest);
        assert_eq!(judged.unanswered.len(), 2, "premise: {judged:?}");
        drop(listening);
        std::fs::remove_file(&since).expect("the jar's socket goes");
        let (now, ended) = ended_since_asked(&manifest, &judged, &HashSet::new());
        assert_eq!(ended, vec!["make (in alpha)".to_owned()]);
        assert_eq!(now.unanswered, HashSet::new());
    }

    /// #2380: a session's spyc has gone, another process has its pid, and a jar
    /// still names it as its owner. The picker found that jar on its way to the
    /// process, which holds back nothing, so the pick acts on that verdict. The
    /// jar gone by then is named as ended.
    #[test]
    fn a_jar_on_its_way_as_the_picker_asked_and_gone_by_the_pick_is_named_ended() {
        let dir = tempfile::tempdir().expect("a directory for the jars");
        let gone = dir.path().join("gone.sock");
        let tab: SavedTab = serde_json::from_value(serde_json::json!({
            "command": "sh", "label": "sh", "cwd": "/", "jar_socket": &gone
        }))
        .unwrap();
        let manifest = Manifest::one_project(1, 0, "SAGE", "/work/alpha", vec![tab]);
        let judged = Judged {
            on_its_way: std::iter::once(gone).collect(),
            ..Judged::default()
        };
        let (_, ended) = ended_since_asked(&manifest, &judged, &HashSet::new());
        assert_eq!(ended, vec!["sh (in alpha)".to_owned()]);
    }
}
