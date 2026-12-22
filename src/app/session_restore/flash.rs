//! What a session's restore came to, in one flash: whether it was a copy and
//! why, then what it left out, kept unopened or couldn't open.

use super::RestoreOutcome;
use crate::app::App;
use crate::state::sessions::{Judged, Manifest, Taken};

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
        // A copy of a session another spyc has takes no jar, so only a
        // restore that isn't one says what it left alone.
        let unanswered = (judged.taken.is_none() && !judged.unanswered.is_empty()).then(|| {
            format!(
                "{} jar(s) didn't answer, left alone and kept saved for a later restore",
                judged.unanswered.len()
            )
        });
        let headline = if let Some(saved) = manifest.saved_where() {
            format!("restored a copy of {name}, {saved} — its agents start fresh here")
        } else if let Some(taken) = judged.taken {
            // Each says only what was found: a running pid, a session jar
            // running its spyc, or a jar another process owns.
            let whose = match (taken, manifest.pid) {
                (Taken::Running, Some(pid)) => format!("running in pid {pid}"),
                (Taken::Running, None) => "which another spyc runs".to_owned(),
                (Taken::SessionJar, _) => "which its own jar's spyc is taking".to_owned(),
                (Taken::HandingOver, _) => "which its spyc is handing to its own jar".to_owned(),
                (Taken::JarsHeld, _) => "a jar of which another process owns".to_owned(),
                (Taken::Claimed, _) => (others.taken_by.clone())
                    .unwrap_or_else(|| "which another spyc took first".to_owned()),
            };
            format!("restored a copy of {name}, {whose} — its agents start fresh here")
        } else if !others.unopened.is_empty() {
            format!(
                "restored {} of {total} projects of {name} as a copy, without {}: the session keeps them all",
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
        if let Some(unanswered) = unanswered.filter(|_| !others.unopened.is_empty()) {
            parts.push(unanswered);
        }
        if !judged.panes.is_empty() {
            parts.push(format!(
                "{} tab(s) stay with the running spyc that has them",
                judged.panes.len()
            ));
        }
        if !others.held.is_empty() {
            parts.push(format!(
                "{} tab(s) start fresh: another spyc has their conversations",
                others.held.len()
            ));
        }
        if unopened > 0 {
            parts.push(format!(
                "{unopened} tab(s) unopened, kept saved — session info shows reasons"
            ));
        }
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
/// saved at when spyc 2.x restores it: the restore's next save rewrites it
/// as this version, which 2.x skips (owner ruling 92). A copy adopts no
/// file, so it says nothing of 2.x.
fn saved_by_2x(version: Option<u32>) -> Option<&'static str> {
    match version? {
        1 => Some("spyc 2.2 or older"),
        _ => Some("spyc 2.x"),
    }
}
