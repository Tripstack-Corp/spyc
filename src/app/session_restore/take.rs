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
                "{name} was {saved} and may still run there. t: take it over  c: open a copy  [N]o "
            ),
            Some(claimant) => format!(
                "{}{name} was {saved}, and {} to take it over. Either may still run. t: take it \
                 over anyway  c: open a copy  [N]o ",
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
                "{name} wasn't taken over: it has changed. `spyc -r` asks again"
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
    pub(super) fn save_and_settle_claim(
        &mut self,
        mut claim: Holding,
        (read, held): (&Manifest, &HashSet<PathBuf>),
        adopted: bool,
    ) {
        // A test holds a restore here, its tabs started and not yet saved.
        crate::pause::at("restore.started");
        let leaves_some = !adopted && claim.claim.is_some();
        // First, or this spyc's own save could prune what the restore left.
        if leaves_some && let Err(e) = crate::state::sessions::touch_session(read.id) {
            crate::spyc_debug!("restore: the session it left part of isn't touched: {e:#}");
        }
        let record = (claim.record.take().filter(|_| leaves_some))
            .map(|record| self.names_what_runs(*record, read));
        // Saved before the claim goes, so whoever wins it next reads the copy.
        let saved = self.save_what_a_restore_kept(leaves_some);
        if !(leaves_some && saved) {
            self.runtime
                .handover_state
                .kept_claims
                .extend(claim.keep(read));
            return;
        }
        // A test holds a restore here, its claim still held (#1882).
        crate::pause::at("restore.saved");
        let says_so = record.is_some_and(|record| self.leave_the_rest_of(read, record, held));
        if !says_so {
            self.runtime
                .handover_state
                .kept_claims
                .extend(claim.keep(read));
        }
    }

    /// The last of a quit: the claims this spyc's restores kept go, each where
    /// nothing can be told by it any more (`claim`).
    pub(in crate::app) fn let_kept_claims_go(&mut self) {
        for kept in self.runtime.handover_state.kept_claims.drain(..) {
            kept.let_go();
        }
    }

    /// `record`, the file `read` was read from, saved again with each start
    /// that a mark says may have run a program and it doesn't name; with the
    /// file as it is now, for `leave_the_rest_of` to write what couldn't be
    /// written here. This spyc's own save takes such a mark, or a later one
    /// does, and a restore of the record would then find the program before it
    /// ended, and start another beside the one that runs.
    ///
    /// SPYC-TRAP(marks-into-the-record-first): that a start began nothing is
    /// never written and stays in its mark: this restore's own start of the tab
    /// makes it untrue.
    fn names_what_runs(&mut self, record: Manifest, read: &Manifest) -> Record {
        let mut named = record.clone();
        let mut behind = false;
        let closed = named.closed_projects.iter_mut().map(|c| &mut c.project);
        let in_record = (named.projects.iter_mut().chain(closed)).flat_map(|p| &mut p.tabs);
        for (tab, followed) in in_record.zip(tabs(read)) {
            if followed.program_state != SavedProgramState::Ended && !same_start(tab, followed) {
                tab.clone_from(followed);
                behind = true;
            }
        }
        let on_disk = match behind.then(|| crate::state::sessions::save_session(&named)) {
            Some(Err(e)) => {
                self.state.note_error(&format!(
                    "{} doesn't name every program restored here: {e:#}",
                    shown_name(read)
                ));
                Some(record)
            }
            _ => None,
        };
        Record { named, on_disk }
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
    ///
    /// Whether the record names none of them now. One that still does would
    /// have the next restore start their programs again, so this one keeps its
    /// claim, and the next is a copy while this spyc runs (#2743).
    fn leave_the_rest_of(
        &mut self,
        read: &Manifest,
        record: Record,
        held: &HashSet<PathBuf>,
    ) -> bool {
        let mut taken = self.jars_taken_of(read);
        taken.extend(held.iter().cloned());
        let ids = self.ids_taken();
        let Record { named, on_disk } = record;
        // The record may have a tab in the jar it had before, or in none, and
        // by the id it had before.
        let ours = |tab: &SavedTab| match &tab.jar_socket {
            Some(jar) => taken.contains(jar),
            None => ids.contains(&tab.pane_id),
        };
        let (mut jars, mut jarless) = (taken.clone(), HashSet::new());
        for (tab, _) in (tabs(&named).zip(tabs(read))).filter(|(_, read)| ours(read)) {
            match &tab.jar_socket {
                Some(jar) => _ = jars.insert(jar.clone()),
                None => _ = jarless.insert(tab.pane_id.clone()),
            }
        }
        jarless.remove("");
        if jars.is_empty() && jarless.is_empty() && on_disk.is_none() {
            return true;
        }
        // One saved since, by a spyc that knows no claims, isn't this one's.
        let now = crate::state::sessions::saved(read.id);
        if !now.is_some_and(|now| same_save(&now, on_disk.as_ref().unwrap_or(&named))) {
            return false;
        }
        // A test holds a restore here, its claim still held.
        crate::pause::at("restore.cuts");
        let written = crate::state::sessions::save_session(&named.without(&jars, &jarless));
        if let Err(e) = &written {
            self.state.note_error(&format!(
                "{} still lists the tabs restored here: {e:#}",
                shown_name(read)
            ));
        }
        written.is_ok()
    }

    /// The ids of the tabs this spyc has now, for those the record names with
    /// no jar: a start that waited for `spyc-jar` as it was saved names none
    /// (#2743).
    fn ids_taken(&self) -> HashSet<String> {
        (self.runtime.every_tab_set())
            .flat_map(|(_, tabs)| tabs.tabs())
            .map(|entry| entry.info.id.clone())
            .collect()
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

/// The tabs of `session`'s projects, the closed ones last, in their order.
fn tabs(session: &Manifest) -> impl Iterator<Item = &SavedTab> {
    let closed = session.closed_projects.iter().map(|c| &c.project);
    (session.projects.iter().chain(closed)).flat_map(|p| &p.tabs)
}

/// Whether `a` and `b` name one start of a tab: its jar and its program.
fn same_start(a: &SavedTab, b: &SavedTab) -> bool {
    let named = |t: &SavedTab| (t.jar_process, t.jar_program);
    named(a) == named(b) && (&a.pane_id, &a.jar_socket) == (&b.pane_id, &b.jar_socket)
}

/// A restore's claim on the session it takes as its own, given up as it
/// drops unless [`Holding::keep`] keeps it: a restore that stops before it
/// acts leaves the session for another.
#[derive(Default)]
pub(super) struct Holding {
    claim: Option<claim::Claim>,
    /// The session's file as it was once claimed, with none of what the
    /// starts' marks say since: the marks may go before it is written.
    record: Option<Box<Manifest>>,
}

/// A session's record as a restore of part of it leaves it
/// (`App::names_what_runs`).
struct Record {
    /// With each program the starts' marks name.
    named: Manifest,
    /// The file, where that couldn't be written.
    on_disk: Option<Manifest>,
}

impl Holding {
    /// Keep the claim, on the session `read`: the restore acted on it. A
    /// spyc's own claim never refuses it (`claim`), and the next save of the
    /// session as this spyc's is a generation of its own. What is returned may
    /// go with this spyc's quit.
    fn keep(mut self, read: &Manifest) -> Option<claim::Kept> {
        self.claim.take()?.keep(read)
    }
}

impl Drop for Holding {
    fn drop(&mut self) {
        if let Some(claim) = self.claim.take() {
            claim.give_up();
        }
    }
}

/// What a restore of a session goes on with (#1882).
pub(super) struct Claimed {
    /// What its jars said, taken by another spyc when one claimed it first.
    pub(super) judged: Judged,
    /// The words that name that spyc, or say why no claim could be made.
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
    /// No claim could be made, for this reason, so nothing tells whether
    /// another spyc is restoring it (#2476).
    Failed(String),
    /// A spyc that has gone saved it again since it was read: the record it
    /// saved last, not claimed.
    SavedSince(Box<Manifest>),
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
/// `Taken::Claimed`, and so is one that could make no claim,
/// `Taken::Unclaimed`.
pub(super) fn claimed(read: &Manifest, judged: &Judged) -> Result<Claimed, Box<Manifest>> {
    let ours = !read.saved_elsewhere() && judged.taken.is_none();
    let (judged, by, claim) = match ours.then(|| claim_to_restore(read)) {
        None => (judged.clone(), None, Holding::default()),
        // Read after the claim is won, so no copy whose claim has gone,
        // saved before it went, is missed.
        Some(Claiming::Won(claim)) => (less_what_others_have(read, judged), None, claim),
        Some(Claiming::Lost(by)) => {
            let judged = taken_as(Taken::Claimed, judged);
            (judged, Some(by), Holding::default())
        }
        Some(Claiming::Failed(why)) => {
            let judged = taken_as(Taken::Unclaimed, judged);
            (judged, Some(why), Holding::default())
        }
        Some(Claiming::SavedSince(now)) => return Err(now),
    };
    Ok(Claimed { judged, by, claim })
}

/// `judged` of a session this restore copies, as `taken` says.
fn taken_as(taken: Taken, judged: &Judged) -> Judged {
    Judged {
        taken: Some(taken),
        ..judged.clone()
    }
}

/// `judged`, what the jars of `read` said, with the jars that running
/// spycs' saved sessions name now as theirs: a restore that left some of the
/// session, and gave its claim up, may have taken one since the jars were
/// asked, its jar still starting or not answering yet. A tab whose program
/// ended, or kept unopened, has no jar there. A session on its way to this
/// spyc in its own jar is still named by the spyc that hands it over, and is
/// this one's to take.
///
/// A tab goes by its id as well as by its jar's path: a running spyc whose jars
/// are in another folder has it at another one (#2571).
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
    let tabs: Vec<&SavedTab> = projects.flat_map(|p| &p.tabs).filter(runs).collect();
    let tasks = theirs.iter().flat_map(|m| &m.tasks);
    let ids: HashSet<&str> = (tabs.iter().copied().filter(|t| itself(t)))
        .map(|t| t.pane_id.as_str())
        .collect();
    let of_ids =
        (every_tab(read).filter(|t| itself(t))).filter(|t| ids.contains(t.pane_id.as_str()));
    let jars: HashSet<&Path> = (tabs.iter().copied().chain(of_ids))
        .filter_map(|t| t.jar_socket.as_deref())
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

/// Whether `tab` is the tab its id names, not a copy of it, which runs nothing or
/// a program of its own.
fn itself(tab: &SavedTab) -> bool {
    let copy = tab.copy_of.is_some() || tab.program_state == SavedProgramState::Fresh;
    !tab.pane_id.is_empty() && !copy
}

/// The tabs of `session`, its closed projects' too.
fn every_tab(session: &Manifest) -> impl Iterator<Item = &SavedTab> {
    let closed = session.closed_projects.iter().map(|c| &c.project);
    (session.projects.iter().chain(closed)).flat_map(|p| &p.tabs)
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
        (read.projects.iter().map(tabs).sum(), "tab", "tabs"),
        (
            read.closed_projects.iter().map(|c| tabs(&c.project)).sum(),
            "tab of a closed project",
            "tabs of closed projects",
        ),
        (tasks.count(), "task", "tasks"),
    ];
    let what: Vec<String> = (counts.iter())
        .filter(|(n, ..)| *n > 0)
        .map(|(n, one, many)| format!("{n} {}", crate::words::plural(*n, one, many)))
        .collect();
    let is_held = |t: &&SavedTab| t.jar_socket.as_ref().is_some_and(|s| held.contains(s));
    let ids: HashSet<&str> = (every_tab(read).filter(is_held).filter(|t| itself(t)))
        .map(|t| t.pane_id.as_str())
        .collect();
    let has_one = |m: &Manifest| {
        let mut tabs = every_tab(m).filter(|t| itself(t));
        tabs.any(|t| !t.unopened && ids.contains(t.pane_id.as_str()))
    };
    let whose: Vec<String> = (running_beside(read).iter())
        .filter(|m| theirs(m) || has_one(m))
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
        return Claiming::Won(Holding::default());
    }
    let claim = match claim::claim_session(read, &Shown::default()) {
        Ok(Ok(claim)) => claim,
        Ok(Err(refused)) if refused.who.is_this_spyc() => return Claiming::Won(Holding::default()),
        Ok(Err(refused)) => {
            return Claiming::Lost(format!("which {} took first", refused.who.named()));
        }
        Err(e) => return Claiming::Failed(format!("{e:#}")),
    };
    let record = crate::state::sessions::saved(read.id);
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
        _ => Claiming::Won(Holding {
            claim: Some(claim),
            record: record.map(Box::new),
        }),
    }
}

/// Whether `a` and `b`, two reads of one record, are of one save of it. A
/// record says when it was saved in seconds, and a spyc can save twice in
/// one, so what a restore brings back or writes again is compared too: the
/// projects' directories and tabs, the tasks and the closed projects (#2744).
/// Not an open project's id, made up at each read of a record of spyc 1's.
fn same_save(a: &Manifest, b: &Manifest) -> bool {
    let held = |m: &Manifest| {
        let open = |p: &SavedProject| {
            let dirs = [p.home.clone(), Some(p.start_dir.clone())];
            (dirs, serde_json::to_value(&p.tabs).ok())
        };
        let open: Vec<_> = m.projects.iter().map(open).collect();
        let rest = serde_json::to_value((&m.tasks, &m.closed_projects)).ok();
        (open, rest)
    };
    claim::generation(a) == claim::generation(b) && held(a) == held(b)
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
                let record = Record {
                    named: read.clone(),
                    on_disk: None,
                };
                App::test_app(dir.path().to_path_buf()).leave_the_rest_of(&read, record, &taken);
                let kept = crate::state::sessions::load_manifests();
                let tabs = kept.iter().flat_map(|m| &m.projects).flat_map(|p| &p.tabs);
                tabs.map(|t| t.label.clone()).collect()
            };
            assert_eq!(kept_after(&read), ["left"], "premise: the one read is");
            let since = ["taken", "left", "new"];
            assert_eq!(kept_after(&session(&since)), since);
        });
    }

    /// #2744: a spyc saves twice in one second, its closed project another one
    /// the second time, and crashes. A restore that read the first save doesn't
    /// take the second for it, or it would write the project it read over the
    /// one closed since, and that one's program would be named nowhere.
    #[test]
    fn a_record_whose_closed_project_changed_since_it_was_read_isnt_the_one_read() {
        let dir = tempfile::tempdir().expect("a directory for the state");
        let session = |closed: &str| {
            let tab = serde_json::json!({
                "command": "sh", "label": closed, "cwd": "/", "pane_id": closed,
                "jar_socket": dir.path().join(closed), "program_state": "running",
            });
            let tab: SavedTab = serde_json::from_value(tab).expect("fixture");
            let mut other = Manifest::one_project(2, 1, "SAGE", dir.path(), vec![tab]);
            let mut session = Manifest::one_project(1, 1, "SAGE", dir.path(), Vec::new());
            (session.closed_projects).push(crate::state::sessions::ClosedProject {
                closed_secs: 1,
                project: other.projects.remove(0),
            });
            session
        };
        crate::state::with_state_root(&dir.path().join("state"), || {
            let save = |closed: &str| {
                crate::state::sessions::save_session(&session(closed)).expect("save the session");
                crate::state::sessions::load_manifests().remove(0)
            };
            let read = save("first");
            save("second");
            let closed_since = match claim_to_restore(&read) {
                Claiming::Won(mut held) => {
                    let record = *held.record.take().expect("the file");
                    App::test_app(dir.path().to_path_buf()).names_what_runs(record, &read);
                    None
                }
                Claiming::SavedSince(now) => Some(*now),
                Claiming::Lost(why) | Claiming::Failed(why) => panic!("premise: {why}"),
            };
            let names = |m: &Manifest| tabs(m).map(|t| t.label.clone()).collect::<Vec<_>>();
            let left = crate::state::sessions::saved(1).expect("the record");
            assert_eq!(names(&left), ["second"], "one was written over the other");
            assert_eq!(
                closed_since.as_ref().map(names),
                Some(vec!["second".into()])
            );
        });
    }

    /// The same record read twice is one save of it, whatever its version: one
    /// of spyc 1's has its project's id made up at each read.
    #[test]
    fn two_reads_of_a_record_with_a_made_up_project_id_are_of_one_save() {
        let read = || {
            crate::state::sessions::parse_manifest(serde_json::json!({
                "id": 7, "epoch_secs": 100, "saved_at": "then", "cwd": "/w", "tabs": [],
                "active_tab": 0, "pane_height_pct": 45, "pane_focused": true,
            }))
            .expect("a session")
        };
        assert_ne!(read().projects[0].id, read().projects[0].id, "premise");
        assert!(same_save(&read(), &read()));
    }

    /// SPYC-TRAP `marks-into-the-record-first`: a restore of part of a session
    /// has the record name what a mark says runs before its own save takes that
    /// mark, and never that a start began nothing.
    #[test]
    fn a_part_restores_record_names_what_runs_and_never_that_nothing_began() {
        part_restores_record(false);
    }

    /// The same where the first of those writes fails: the next one names it.
    #[test]
    fn a_part_restores_record_names_what_runs_though_a_write_of_it_failed() {
        part_restores_record(true);
    }

    fn part_restores_record(first_write_fails: bool) {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().expect("a directory for the state");
        crate::state::with_state_root(&dir.path().join("state"), || {
            let tokens = crate::pane::jar::place::tokens_dir().expect("the tokens");
            let jar = |id: &str| dir.path().join(format!("{id}.sock"));
            let runs = crate::pane::jar::process_of(std::process::id());
            assert!(runs.is_some(), "premise: this test's own start is read");
            let tab = |id: &str, state: &str| {
                serde_json::json!({
                    "command": "sh", "label": id, "cwd": "/", "pane_id": id,
                    "program_state": state,
                })
            };
            let mut was = tab("was", "running");
            was["jar_socket"] = jar("was").to_str().into();
            was["jar_program"] = serde_json::json!({"pid": 4_000_000, "started": 5});
            let both = [was, tab("waits", "starting")]
                .map(|t| serde_json::from_value::<SavedTab>(t).expect("fixture"));
            let mut session = Manifest::one_project(1, 1, "SAGE", dir.path(), both.to_vec());
            let mut closed = Manifest::one_project(2, 1, "SAGE", dir.path(), Vec::new());
            let mut project = closed.projects.remove(0);
            project.tabs = [
                ("shut", "running"),
                ("asks", "running"),
                ("goes", "running"),
            ]
            .map(|(id, state)| serde_json::from_value(tab(id, state)).expect("fixture"))
            .to_vec();
            session
                .closed_projects
                .push(crate::state::sessions::ClosedProject {
                    closed_secs: 1,
                    project,
                });
            crate::state::sessions::save_session(&session).expect("save the session");
            let mark = |start: serde_json::Value| {
                let mut said = serde_json::to_value(crate::proc_group::table::here()).unwrap();
                said["pid"] = 4_000_000.into();
                said["started"] = 5.into();
                let path = tokens.join(format!(".{}.starting", start["tab"].as_str().unwrap()));
                said["start"] = start;
                crate::state::private::write(&path, said.to_string().as_bytes()).unwrap();
            };
            mark(serde_json::json!({
                "tab": "again", "replaces": ["was"], "socket": jar("again"), "program": runs,
            }));
            mark(serde_json::json!({"tab": "waits", "socket": jar("waits"), "unasked": true}));
            mark(serde_json::json!({
                "tab": "shut again", "replaces": ["shut"], "socket": jar("shut"), "program": runs,
            }));
            // Its jar was asked, and its spyc killed before the answer.
            mark(serde_json::json!({
                "tab": "asked", "replaces": ["asks"], "socket": jar("asked"),
            }));
            // Its jar went, and no spyc had asked it.
            mark(serde_json::json!({
                "tab": "went", "replaces": ["goes"], "socket": jar("went"), "unasked": true,
                "jar": {"pid": 4_000_000, "started": 5},
            }));

            let loaded = crate::state::sessions::load_manifests();
            let read = loaded.first().expect("the session");
            let states = |m: &Manifest| -> Vec<_> {
                (tabs(m).map(|t| (t.pane_id.clone(), t.program_state))).collect()
            };
            assert_eq!(
                states(read),
                [
                    ("again".to_string(), SavedProgramState::Running),
                    ("waits".to_string(), SavedProgramState::Ended),
                    ("shut again".to_string(), SavedProgramState::Running),
                    ("asked".to_string(), SavedProgramState::Starting),
                    ("went".to_string(), SavedProgramState::Ended),
                ],
                "premise: as the marks say"
            );
            let Claiming::Won(mut held) = claim_to_restore(read) else {
                panic!("premise: the claim is won");
            };
            let mut app = App::test_app(dir.path().to_path_buf());
            let sessions = dir.path().join("state/sessions");
            let mode = |mode| {
                let mode = std::fs::Permissions::from_mode(mode);
                std::fs::set_permissions(&sessions, mode).expect("the sessions' directory");
            };
            if first_write_fails {
                mode(0o500);
            }
            let record = app.names_what_runs(*held.record.take().expect("the file"), read);
            mode(0o700);
            assert_eq!(record.on_disk.is_some(), first_write_fails, "premise");
            let saved = || crate::state::sessions::saved(1).expect("the record");
            let named = [
                ("again".to_string(), SavedProgramState::Running),
                ("waits".to_string(), SavedProgramState::Starting),
                ("shut again".to_string(), SavedProgramState::Running),
                ("asked".to_string(), SavedProgramState::Starting),
                ("goes".to_string(), SavedProgramState::Running),
            ];
            if !first_write_fails {
                assert_eq!(states(&saved()), named, "before this spyc's own save");
            }
            for mark in std::fs::read_dir(&tokens).unwrap() {
                std::fs::remove_file(mark.unwrap().path()).unwrap();
            }
            let taken = if first_write_fails {
                HashSet::new()
            } else {
                HashSet::from([jar("again")])
            };
            app.leave_the_rest_of(read, record, &taken);
            let left = &named[usize::from(!first_write_fails)..];
            assert_eq!(states(&saved()), left, "once the marks have gone");
        });
    }
}
