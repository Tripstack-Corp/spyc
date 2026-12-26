//! Taking over a session saved on another process table (#1848): the
//! question `-r` asks of it, the claim only one spyc wins
//! (`state::sessions::claim`), and making the record and its jars' tokens
//! this table's.
//!
//! A restore that takes a session saved here as its own takes the same
//! claim first (#1882, [`claimed`]): of two spycs restoring one session at
//! once, one wins and takes it; the other restores a copy, which starts no
//! tab's own program, and names the spyc that took it. A session saved again
//! since the restore read it, by a spyc that has gone since, is restored as
//! that spyc saved it last.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::app::{App, Effect, Mode, Prompt, PromptKind};
use crate::state::sessions::claim::{self, Shown};
use crate::state::sessions::{Judged, Manifest, SavedProgramState, SavedProject, SavedTab, Taken};

/// How a session is named to a person: its name came off disk, perhaps
/// another machine's, so through the one cleaner (#1868).
fn shown_name(session: &Manifest) -> String {
    if session.name.is_empty() {
        "(unnamed)".to_owned()
    } else {
        spyc_jar::clean::shown_name(&session.name)
    }
}

impl App {
    /// The `-r` picker's choice: a session saved on this process table comes
    /// back at once; one saved on another, where this spyc can't see whether
    /// it still runs, on a person's answer (#1848): take it over, a copy, or
    /// no, the default.
    pub(in crate::app) fn restore_or_ask(&mut self, session: Manifest) -> Vec<Effect> {
        if session.saved_where().is_none() {
            return self.restore_session(&session);
        }
        let shown = claim::shown_claims(&session);
        self.ask_to_take(session, shown, false);
        Vec::new()
    }

    /// Ask what to do with `session`, saved on another table, showing its
    /// holder when that is another table's spyc (`shown`), by its host and
    /// when: `again` when it claimed since the person was last asked.
    fn ask_to_take(&mut self, session: Manifest, shown: Shown, again: bool) {
        let name = shown_name(&session);
        let saved = session.saved_where().unwrap_or_default();
        let question = match shown.newest() {
            None => format!(
                "{name} was {saved}; spyc can't see whether it still runs there. \
                 t: take it over (it doesn't)  c: a copy (it may)  [N]o "
            ),
            Some(claimant) => format!(
                "{}{name} was {saved}, and {} to take it over; spyc can't see whether \
                 either still runs. t: take it over anyway  c: a copy  [N]o ",
                if again {
                    "Claimed since you were asked: "
                } else {
                    ""
                },
                claimant.described(),
            ),
        };
        self.state.mode = Mode::Prompting(Prompt::simple(
            PromptKind::RestoreElsewhere(Box::new(session), Box::new(shown)),
            question,
        ));
    }

    /// Take over a session saved on another process table, on a person's
    /// word that it no longer runs there (#1848), as `seen` was when they
    /// were asked, past the claims of other tables' spycs they were `shown`.
    /// The take is one step only one spyc wins (`claim`): a spyc that loses,
    /// or finds the record saved again since, is refused and told why; one
    /// that meets a claim of another table's the person wasn't shown takes
    /// nothing and asks again, naming it. The winner makes the record this
    /// spyc's, its pid and start written at once, and its jars' tokens this
    /// table's, then restores it as it was, in its own file, its
    /// conversations resumed, once its jars have answered off spyc's loop
    /// (#2037).
    pub(in crate::app) fn take_over_session(
        &mut self,
        seen: Manifest,
        shown: &Shown,
    ) -> Vec<Effect> {
        let name = shown_name(&seen);
        let taken = match claim::claim_session(&seen, shown) {
            Ok(Ok(taken)) => taken,
            Ok(Err(refused)) if refused.unseen() => {
                let shown = claim::shown_claims(&seen);
                self.ask_to_take(seen, shown, true);
                return Vec::new();
            }
            Ok(Err(refused)) => {
                self.refused_the_jars_of(&seen);
                self.state
                    .flash_error(format!("{name} wasn't taken over: {}", refused.why()));
                return Vec::new();
            }
            Err(e) => {
                self.state
                    .flash_error(format!("{name} wasn't taken over: {e:#}"));
                return Vec::new();
            }
        };
        let now = crate::state::sessions::load_manifests()
            .into_iter()
            .find(|m| m.id == seen.id);
        if now.as_ref().map(claim::generation) != Some(claim::generation(&seen)) {
            taken.give_up();
            self.state.flash_error(format!(
                "{name} wasn't taken over: it was saved again since you were asked. \
                 `spyc -r` asks again"
            ));
            return Vec::new();
        }
        match self.make_taken_session_ours(seen) {
            Ok(manifest) => {
                self.claimed_the_jars_of(&manifest);
                self.restore_taken_over(manifest)
            }
            Err(e) => {
                taken.give_up();
                self.state
                    .flash_error(format!("{name} wasn't taken over: {e:#}"));
                Vec::new()
            }
        }
    }

    /// Save what a restore here kept, and settle its claim. A restore that
    /// took the session as its own (`adopted`) keeps it. One that left
    /// something of the session for a later restore gives it up, but only
    /// once this spyc's own session is saved: that record tells a restore
    /// which read the session earlier what this one has. While it can't be
    /// saved the claim is all that does, so it stays. The session's record,
    /// as `read`, then loses what this spyc took and what running spycs
    /// `held` of it ([`Self::leave_the_rest_of`]), under the claim.
    ///
    /// One that brought back a tab whose start had begun nothing (`at_once`,
    /// [`Spent`]) saves here too, as the record says nothing of that tab now.
    pub(super) fn save_and_settle_claim(
        &mut self,
        claim: Holding,
        (read, held): (&Manifest, &HashSet<PathBuf>),
        adopted: bool,
        at_once: bool,
    ) {
        // A test holds a restore here, its tabs started and not yet saved.
        crate::pause::at("restore.started");
        let leaves_some = !adopted && claim.0.is_some();
        // First, or this spyc's own save could prune what the restore left.
        if leaves_some && let Err(e) = crate::state::sessions::touch_session(read.id) {
            crate::spyc_debug!("restore: the session it left part of isn't touched: {e:#}");
        }
        // Saved before the claim goes, so whoever wins it next reads the copy.
        let saved = self.save_what_a_restore_kept(leaves_some || at_once);
        if !(leaves_some && saved) {
            claim.keep();
            return;
        }
        // A test holds a restore here, its claim still held (#1882).
        crate::pause::at("restore.saved");
        self.leave_the_rest_of(read, held);
        drop(claim);
    }

    /// Save the session this spyc `read` and restored a part of again,
    /// without the jars of the tabs and tasks it took, and those running
    /// spycs `held`.
    ///
    /// SPYC-TRAP(part-restored-tabs-leave-the-record): a later restore of the
    /// record goes by its jars, and a tab started again since has another one:
    /// left in the record, its program would start a second time (#2481).
    /// Called only once this spyc's own session, which lists those tabs, is
    /// saved, so a crash between the two saves loses none.
    fn leave_the_rest_of(&mut self, read: &Manifest, held: &HashSet<PathBuf>) {
        let mut taken = self.jars_taken_of(read);
        taken.extend(held.iter().cloned());
        if taken.is_empty() {
            return;
        }
        // One saved since, by a spyc that knows no claims, isn't this one's.
        let now = crate::state::sessions::load_manifests()
            .into_iter()
            .find(|now| now.id == read.id && same_save(now, read));
        let Some(now) = now else {
            return;
        };
        if let Err(e) = crate::state::sessions::save_session(&now.without_jars(&taken)) {
            self.state.note_error(&format!(
                "{} still lists the tabs restored here: {e:#}",
                shown_name(read)
            ));
        }
    }

    /// The jars `read` names of the tabs and tasks this spyc has now: a tab
    /// by its jar, or by the id it took back, which it has with no jar too.
    /// Not those it keeps for a later restore, which the record keeps too.
    fn jars_taken_of(&self, read: &Manifest) -> HashSet<PathBuf> {
        let mut jars: HashSet<PathBuf> =
            (self.own_jarred_tasks().into_iter().map(|t| t.jar_socket)).collect();
        let mut ids = HashSet::new();
        for entry in (self.runtime.every_tab_set()).flat_map(|(_, tabs)| tabs.tabs()) {
            jars.extend(crate::app::session::listed_jar(entry).map(Path::to_path_buf));
            ids.insert(entry.info.id.as_str());
        }
        let tabs = read.projects.iter().flat_map(|p| &p.tabs);
        let by_id = tabs
            .filter(|t| ids.contains(t.pane_id.as_str()))
            .filter_map(|t| t.jar_socket.as_deref());
        (read.jar_sockets().filter(|s| jars.contains(*s)))
            .chain(by_id)
            .map(Path::to_path_buf)
            .collect()
    }

    /// Whether a running spyc's saved session names a task of `read`'s: that
    /// spyc keeps it for a later restore, or has it, and only the jar, asked
    /// now, tells which (`less_what_others_have`).
    pub(in crate::app) fn another_names_a_task_of(read: &Manifest) -> bool {
        let jars: HashSet<&Path> = (read.tasks.iter())
            .map(|t| t.jar_socket.as_path())
            .collect();
        !jars.is_empty()
            && (running_beside(read).iter().flat_map(|m| &m.tasks))
                .any(|t| jars.contains(t.jar_socket.as_path()))
    }

    /// Make the record of a session this spyc won the claim on its own: this
    /// table's, with this spyc's pid and start, saved at once, and its jars'
    /// tokens, those its spyc's table keeps (`take_over_token` leaves
    /// another's), this table's. A take that fails gives back the tokens it
    /// took, so the session and its tokens stay the other machine's.
    fn make_taken_session_ours(&self, mut manifest: Manifest) -> anyhow::Result<Manifest> {
        let from = std::mem::replace(
            &mut manifest.process_table,
            crate::proc_group::table::here(),
        );
        manifest.pid = Some(std::process::id());
        manifest.process_started = crate::proc_group::own_start_secs();
        manifest.process_exact = crate::proc_group::own_exact().into();
        // A spyc no one here can see may still begin what it had not.
        manifest = manifest.without_not_begun();
        let mut taken = Vec::new();
        if let Some(place) = self.runtime.jar_place.as_ref() {
            // Its own jar's token by every address that goes by its name.
            let session = if manifest.name.is_empty() {
                Vec::new()
            } else {
                crate::pane::jar::session::sockets_named(&place.tokens, &manifest.name)
            };
            let tabs = manifest.projects.iter().flat_map(|p| &p.tabs);
            let sockets = tabs
                .flat_map(|t| {
                    let by_id = (!t.pane_id.is_empty()).then(|| place.socket(&t.pane_id));
                    t.jar_socket.clone().into_iter().chain(by_id)
                })
                .chain(manifest.tasks.iter().map(|t| t.jar_socket.clone()))
                .chain(session);
            for socket in sockets {
                match crate::pane::jar::take_over_token(place, &socket, &from) {
                    Ok(token) => taken.extend(token),
                    Err(e) => return Err(crate::pane::jar::give_back_tokens(e, taken)),
                }
            }
        }
        if let Err(e) = crate::state::sessions::save_session(&manifest) {
            return Err(crate::pane::jar::give_back_tokens(e.into(), taken));
        }
        Ok(manifest)
    }
}

/// A restore's claim on the session it takes as its own, given up as it
/// drops unless [`Holding::keep`] keeps it: a restore that stops before it
/// acts leaves the session for another.
pub(super) struct Holding(Option<claim::Claim>);

impl Holding {
    /// Keep the claim: the restore acted on the session. A spyc's own claim
    /// never refuses it (`claim`), and the next save of the session as this
    /// spyc's is a generation of its own.
    pub(super) fn keep(mut self) {
        let _kept = self.0.take();
    }
}

impl Drop for Holding {
    fn drop(&mut self) {
        if let Some(claim) = self.0.take() {
            claim.give_up();
        }
    }
}

/// What a restore of a session goes on with (#1882).
pub(super) struct Claimed {
    /// What its jars said, taken by another spyc when one claimed it first.
    pub(super) judged: Judged,
    /// The words that name that spyc.
    pub(super) by: Option<String>,
    /// The claim this restore holds while it takes the session as its own.
    pub(super) claim: Holding,
}

/// What claiming a session came to.
enum Claiming {
    /// It is this restore's to take.
    Won(Holding),
    /// Another spyc has it: the words that name that spyc.
    Lost(String),
    /// A spyc that has gone saved it again since it was read: the record it
    /// saved last, not claimed.
    SavedSince(Box<Manifest>),
}

/// A session with a tab saved before its start had begun anything
/// (`SavedTab::not_begun`), as a restore of it goes on.
pub(super) struct Spent {
    /// As its record is now, which says so of no tab.
    pub(super) record: Manifest,
    /// As the restore brings it back.
    pub(super) back: Manifest,
}

/// `read` with that word spent, when a tab of it has it: taken off its record,
/// which this restore has claimed (`ours`), and only then gone by. A copy never
/// goes by it, nor does a restore that can't write the record: those tabs are
/// refused, as an older spyc's are.
///
/// SPYC-TRAP(not-begun-read-once): a save of this spyc's takes the mark of what
/// it starts, and a start with jars off may leave none, so a record that still
/// said so would have the next restore start the tab a second time.
pub(super) fn spend_not_begun(read: &Manifest, ours: bool) -> Option<Spent> {
    if !read.says_not_begun() {
        return None;
    }
    let record = read.clone().without_not_begun();
    // One gone since it was read may be a restore's that took it whole.
    let spent = ours
        && crate::state::sessions::session_exists(read.id)
        && crate::state::sessions::save_session(&record)
            .inspect_err(|e| crate::spyc_debug!("restore: the record can't be written: {e:#}"))
            .is_ok();
    let back = if spent {
        read.clone().with_not_begun_ended()
    } else {
        record.clone()
    };
    Some(Spent { record, back })
}

/// `judged`, the session `read` as its jars said, claimed when the restore
/// would take it as its own: one no other spyc has, saved on this table. Or,
/// when a spyc that has gone saved it again since it was read, the record it
/// saved last, for a restore of that instead: `judged` says nothing of it.
///
/// SPYC-TRAP(one-restore-adopts): two restores that read one session both
/// took it as their own, its file and every tab's program, and nothing said
/// so. The claim is the take-over's one-winner `link(2)` on the record's
/// generation, and the winner reads the record again: one saved since is
/// another spyc's while that spyc runs, or may. A loser's restore is a copy,
/// `Taken::Claimed`.
pub(super) fn claimed(read: &Manifest, judged: &Judged) -> Result<Claimed, Box<Manifest>> {
    let ours = !read.saved_elsewhere() && judged.taken.is_none();
    let (judged, by, claim) = match ours.then(|| claim_to_restore(read)) {
        None => (judged.clone(), None, Holding(None)),
        // Read after the claim is won, so no copy whose claim has gone,
        // saved before it went, is missed.
        Some(Claiming::Won(claim)) => (less_what_others_have(read, judged), None, claim),
        Some(Claiming::Lost(by)) => {
            let taken = Some(Taken::Claimed);
            let judged = Judged {
                taken,
                ..judged.clone()
            };
            (judged, Some(by), Holding(None))
        }
        Some(Claiming::SavedSince(now)) => return Err(now),
    };
    Ok(Claimed { judged, by, claim })
}

/// `judged`, what the jars of `read` said, with the jars that running
/// spycs' saved sessions name now as theirs: a restore that left some of the
/// session, and gave its claim up, may have taken one since the jars were
/// asked, its jar still starting or not answering yet. A tab whose program
/// ended, or kept unopened, has no jar there. A session on its way to this
/// spyc in its own jar is still named by the spyc that hands it over, and is
/// this one's to take.
///
/// A task one of them kept for a later restore has no mark there (#2339), so
/// a task is theirs only when its jar said a live spyc owns it: a restore
/// never starts a task again, and a jar with an owner refuses a second.
fn less_what_others_have(read: &Manifest, judged: &Judged) -> Judged {
    if read.is_own(crate::pane::jar::session::own_session().as_deref()) {
        return judged.clone();
    }
    let theirs = running_beside(read);
    let owned = |jar: &Path| judged.held.contains(jar) || judged.on_its_way.contains(jar);
    let runs = |t: &&SavedTab| !t.unopened && t.program_state != SavedProgramState::Ended;
    let projects = theirs.iter().flat_map(|m| &m.projects);
    let tabs = projects.flat_map(|p| &p.tabs).filter(runs);
    let tasks = theirs.iter().flat_map(|m| &m.tasks);
    let jars: HashSet<&Path> = (tabs.filter_map(|t| t.jar_socket.as_deref()))
        .chain(tasks.map(|t| t.jar_socket.as_path()).filter(|s| owned(s)))
        .collect();
    let held: HashSet<PathBuf> = (read.jar_sockets())
        .filter(|s| jars.contains(s))
        .map(Path::to_path_buf)
        .collect();
    Judged {
        unanswered: judged.unanswered.difference(&held).cloned().collect(),
        held,
        ..judged.clone()
    }
}

/// The saved sessions of the spycs that run, but `read`.
fn running_beside(read: &Manifest) -> Vec<Manifest> {
    let mut all = crate::state::sessions::load_manifests();
    all.retain(|m| m.id != read.id && m.running());
    all
}

/// How a restore of `read` says what it left to the running spycs that `held`
/// it, whose sessions they are named by (#2142); `None` when it left nothing.
pub(super) fn left_with(read: &Manifest, held: &HashSet<PathBuf>) -> Option<String> {
    let theirs = |m: &Manifest| m.jar_sockets().any(|s| held.contains(s));
    if !theirs(read) {
        return None;
    }
    let tabs = |p: &SavedProject| {
        let sockets = p.tabs.iter().filter_map(|t| t.jar_socket.as_ref());
        sockets.filter(|s| held.contains(*s)).count()
    };
    let tasks = read.tasks.iter().filter(|t| held.contains(&t.jar_socket));
    let counts = [
        (read.projects.iter().map(tabs).sum(), "tab(s)"),
        (
            read.closed_projects.iter().map(|c| tabs(&c.project)).sum(),
            "tab(s) of closed projects",
        ),
        (tasks.count(), "task(s)"),
    ];
    let what: Vec<String> = (counts.iter())
        .filter(|(n, _)| *n > 0)
        .map(|(n, what)| format!("{n} {what}"))
        .collect();
    let whose: Vec<String> = (running_beside(read).iter())
        .filter(|m| theirs(m))
        .map(|m| match m.pid {
            Some(pid) => format!("{} (pid {pid})", shown_name(m)),
            None => shown_name(m),
        })
        .collect();
    let whose = if whose.is_empty() {
        "another running spyc".to_owned()
    } else {
        whose.join(", ")
    };
    Some(format!(
        "{} left to {whose}, still running there",
        what.join(" and ")
    ))
}

/// Claim `read` for a restore that takes it as its own, then read it again.
/// A spyc with no sessions directory saves nothing another could read, and
/// claims nothing; a claim of its own doesn't refuse it, as one loop restores
/// one session at a time. A record saved since by a spyc that runs, or that
/// this one can't tell has gone (`Manifest::running`), is that spyc's; any
/// other is the session its spyc left, which a restore of it claims.
fn claim_to_restore(read: &Manifest) -> Claiming {
    if crate::state::sessions::sessions_dir().is_none() {
        return Claiming::Won(Holding(None));
    }
    let claim = match claim::claim_session(read, &Shown::default()) {
        Ok(Ok(claim)) => claim,
        Ok(Err(refused)) if is_this_spyc(&refused.who) => return Claiming::Won(Holding(None)),
        Ok(Err(refused)) => {
            return Claiming::Lost(format!("which {} took first", refused.who.named()));
        }
        Err(e) => return Claiming::Lost(format!("as no claim on it could be made: {e:#}")),
    };
    let now = crate::state::sessions::load_manifests()
        .into_iter()
        .find(|m| m.id == read.id);
    match now {
        Some(now) if !same_save(&now, read) => {
            claim.give_up();
            if !now.running() {
                return Claiming::SavedSince(Box::new(now));
            }
            Claiming::Lost(now.pid.map_or_else(
                || "which another spyc saved since it was read".to_owned(),
                |pid| format!("which the spyc in pid {pid} saved since it was read"),
            ))
        }
        _ => Claiming::Won(Holding(Some(claim))),
    }
}

/// Whether `a` and `b`, two reads of one record, are of one save of it. A
/// record says when it was saved in seconds, and a spyc can save twice in
/// one, so their tabs and tasks, what a restore brings back, are compared too.
fn same_save(a: &Manifest, b: &Manifest) -> bool {
    let held = |m: &Manifest| {
        let tabs: Vec<_> = m.projects.iter().map(|p| &p.tabs).collect();
        serde_json::to_value((tabs, &m.tasks)).ok()
    };
    claim::generation(a) == claim::generation(b) && held(a) == held(b)
}

/// Whether `who` is this spyc: its pid and start.
fn is_this_spyc(who: &claim::Claimant) -> bool {
    let me = claim::Claimant::this_spyc();
    who.pid == me.pid && who.process_started == me.process_started
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A spyc that knows no claims may save the session again while a restore
    /// of what it was holds the claim: that save is left as it is (#2481).
    #[test]
    fn a_record_saved_again_since_it_was_read_isnt_written() {
        let dir = tempfile::tempdir().expect("a directory for the state");
        let tab = |label: &str| -> SavedTab {
            serde_json::from_value(serde_json::json!({
                "command": "sh", "label": label, "cwd": "/",
                "jar_socket": dir.path().join(label)
            }))
            .expect("fixture")
        };
        let session = |labels: &[&str]| {
            let tabs = labels.iter().copied().map(tab).collect();
            Manifest::one_project(1, 1, "SAGE", dir.path(), tabs)
        };
        let read = session(&["taken", "left"]);
        crate::state::with_state_root(&dir.path().join("state"), || {
            let taken = std::iter::once(dir.path().join("taken")).collect();
            let kept_after = |now: &Manifest| -> Vec<String> {
                crate::state::sessions::save_session(now).expect("save the session");
                App::test_app(dir.path().to_path_buf()).leave_the_rest_of(&read, &taken);
                let kept = crate::state::sessions::load_manifests();
                let tabs = kept.iter().flat_map(|m| &m.projects).flat_map(|p| &p.tabs);
                tabs.map(|t| t.label.clone()).collect()
            };
            assert_eq!(kept_after(&read), ["left"], "premise: the one read is");
            let since = ["taken", "left", "new"];
            assert_eq!(kept_after(&session(&since)), since);
        });
    }

    /// #2563: only a restore that has the session as its own, and could take the
    /// word off its record, goes by a tab saved before its start had begun
    /// anything. For a copy, and with a record that can't be written, it is one
    /// saved as it started, which is refused.
    #[test]
    fn a_start_not_begun_is_gone_by_once_it_is_off_the_record() {
        let dir = tempfile::tempdir().expect("a directory for the state");
        crate::state::with_state_root(dir.path(), || {
            let tab = serde_json::from_value(serde_json::json!({
                "command": "sh", "label": "sh", "cwd": "/", "pane_id": "p",
                "program_state": "starting", "not_begun": true,
            }));
            let tabs = vec![tab.expect("fixture")];
            let read = Manifest::one_project(7, 7, "SAGE", dir.path(), tabs);
            crate::state::sessions::save_session(&read).expect("save the session");
            let on_disk = || crate::state::sessions::load_manifests()[0].says_not_begun();
            let goes_by = |ours| {
                let spent = spend_not_begun(&read, ours).expect("a tab says so");
                assert!(!spent.record.says_not_begun() && !spent.back.says_not_begun());
                spent.back.projects[0].tabs[0].program_state
            };
            assert_eq!(goes_by(false), SavedProgramState::Starting, "a copy");
            assert!(on_disk(), "a copy wrote another spyc's record");
            // One taken over from another machine, whose spyc no one sees here.
            let app = App::test_app(dir.path().to_path_buf());
            let ours = app.make_taken_session_ours(read.clone()).expect("taken");
            assert!(!ours.says_not_begun() && !on_disk(), "taken over");
            crate::state::sessions::save_session(&read).expect("save it again");
            assert_eq!(goes_by(true), SavedProgramState::Ended);
            assert!(!on_disk(), "the record still says so");
            let sessions = crate::state::sessions::sessions_dir().expect("a directory");
            let mode = |mode| {
                use std::os::unix::fs::PermissionsExt;
                let mode = std::fs::Permissions::from_mode(mode);
                std::fs::set_permissions(&sessions, mode).expect("set the mode");
            };
            mode(0o500);
            let failed = crate::state::sessions::save_session(&read).is_err();
            let state = goes_by(true);
            mode(0o700);
            assert!(failed, "premise: the record can't be written");
            assert_eq!(state, SavedProgramState::Starting, "not written");
            crate::state::sessions::remove_session(7).expect("remove the record");
            assert_eq!(goes_by(true), SavedProgramState::Starting, "gone");
            assert!(!crate::state::sessions::session_exists(7));
            let none = Manifest::one_project(8, 8, "SAGE", dir.path(), vec![]);
            assert!(spend_not_begun(&none, true).is_none());
        });
    }
}
