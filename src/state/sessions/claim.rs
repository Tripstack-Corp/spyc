//! A claim on a saved session's record (#1848): the step of taking a
//! session that only one spyc can win. Spycs that read the same record each
//! write a file naming themselves, then `link(2)` it to the one path that
//! record's generation names. `link` makes that name or fails with
//! `EEXIST`, never both for two callers, so one wins, and the others read
//! from the claim which spyc did.
//!
//! `link(2)` is exclusive on a local filesystem, which containers sharing a
//! bind-mounted home share, and on NFS, where it is the long-standing lock
//! file method; there a lost reply can report `EEXIST` for a link that was
//! made, which the linked file's link count tells ([`linked`]).
//!
//! A claim is on one generation of a record: its id, when it was saved, and
//! the spyc that saved it. The taker saves the record again at once, as its
//! own, so the next take is a claim on the next generation, and a question
//! still holding an earlier one finds that one claimed.
//!
//! A generation's claims are numbered slots (`<generation>`, `.1`, `.2`,
//! …), and its holder is the highest: every slot is read, and a free one
//! below the highest counts for nothing. A take claims the slot one past the
//! highest, by the same `link`, never a free one below it, so of two takers
//! that read the same holder one wins, and the other reads the winner as the
//! new holder.
//!
//! A taker that stops between its claim and that save leaves the claim. When
//! this process table says its spyc is gone, by its pid and exact start as a
//! record's own is judged, the claim is stale, and the next take claims past
//! it. No take removes a claim another made.
//! A holder whose spyc this table can't judge, another table's, is never
//! stale: a take passes it only when the person asked was shown that very
//! claim ([`Shown`]), and with no person asked it is refused.
//!
//! A slot below the highest is free only when a take that failed gave its
//! claim up ([`Claim::give_up`]) after another table's spyc had claimed past
//! it; a give-up of the highest makes the claim below it the holder again.
//!
//! A claim goes once nothing can be told by it any more (#2477). It speaks to
//! a spyc that read the record as it was, and only while its own spyc runs:
//! after that a take passes it. So a spyc removes the claims of its own
//! restores as the last step of its quit, its programs ended ([`Kept`]), and
//! with each the ones below it whose spycs are gone. A take that comes after
//! wins, reads the record again, finds it saved since and starts nothing of
//! what it had read. Where that can't be shown the claim stays:
//! - the record is still the one claimed, or there is none: a take that wins
//!   takes the session;
//! - the record was saved on another table, or doesn't say where: spycs that
//!   can't judge the claimant read it too;
//! - another spyc has claimed past it, or its place holds another's claim;
//! - its spyc didn't quit: it crashed, or let the session go to another
//!   (`^d`, `:upgrade`), whose programs run on.

use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::{Deserialize, Serialize};

use super::Manifest;
use super::manifest::ProcessExact;
use crate::proc_group::table::{Table, Whereabouts};

/// The spyc a claim names, as its claim says.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Claimant {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_started: Option<u64>,
    #[serde(flatten)]
    pub exact: ProcessExact,
    #[serde(flatten)]
    pub table: Table,
    /// When it claimed, in seconds since the epoch: shown to a person, never
    /// judged.
    #[serde(
        rename = "claimed_at",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub at: Option<u64>,
}

impl Claimant {
    /// This spyc.
    pub fn this_spyc() -> Self {
        Self {
            pid: Some(std::process::id()),
            process_started: crate::proc_group::own_start_secs(),
            exact: crate::proc_group::own_exact().into(),
            table: crate::proc_group::table::here(),
            at: Some(crate::sysinfo::epoch_secs()),
        }
    }

    /// Whether it is this spyc: its pid and start.
    pub fn is_this_spyc(&self) -> bool {
        let me = Self::this_spyc();
        self.pid == me.pid && self.process_started == me.process_started
    }

    /// Whether this process table says the spyc is gone: one of an earlier
    /// boot, or one here whose pid and start name no live process. Another
    /// table's, or one that names no pid, is never gone as far as this
    /// spyc can tell.
    fn gone(&self) -> bool {
        self.gone_from(&crate::proc_group::table::here())
    }

    /// [`Self::gone`], seen from the table `here`.
    fn gone_from(&self, here: &Table) -> bool {
        match crate::proc_group::table::judge(&self.table, here) {
            Whereabouts::EarlierBoot => true,
            Whereabouts::Elsewhere => false,
            Whereabouts::Here => self.pid.is_some_and(|pid| {
                matches!(
                    super::manifest::judged(pid, self.process_started, self.exact.into()),
                    crate::proc_group::Saved::Gone
                )
            }),
        }
    }

    /// How a person is told which spyc it is.
    pub fn named(&self) -> String {
        let host = self.table.host.as_deref().map_or_else(
            || "a machine it didn't name".to_owned(),
            crate::proc_group::table::shown_host,
        );
        match self.pid {
            Some(pid) => format!("the spyc in pid {pid} on {host}"),
            None => format!("a spyc on {host}"),
        }
    }

    /// Whether it is another table's, a spyc this one can't judge.
    fn elsewhere(&self) -> bool {
        crate::proc_group::table::judge(&self.table, &crate::proc_group::table::here())
            == Whereabouts::Elsewhere
    }

    /// How another table's claim is told to a person: its host and when,
    /// never its pid, which names nothing here.
    pub fn described(&self) -> String {
        let host = self.table.host.as_deref().map_or_else(
            || "another machine".to_owned(),
            crate::proc_group::table::shown_host,
        );
        let when = self.at.map_or_else(
            || "at a time it didn't record".to_owned(),
            super::format_relative_time,
        );
        format!("{host} claimed it {when}")
    }
}

/// The name of `record`'s generation: its id, when it was saved, and the
/// spyc that saved it.
pub fn generation(record: &Manifest) -> String {
    use sha2::{Digest, Sha256};
    let key = format!(
        "{}:{}:{:?}:{:?}:{:?}:{:?}",
        record.id,
        record.epoch_secs,
        record.pid,
        record.process_started,
        record.process_table.boot,
        record.process_table.pid_ns,
    );
    let digest = Sha256::digest(key.as_bytes());
    let mut name = format!("{}-", record.id);
    for b in digest.iter().take(8) {
        use std::fmt::Write as _;
        let _ = write!(name, "{b:02x}");
    }
    name
}

/// Where claims are kept: `claims/` under the sessions directory.
fn claims_dir() -> anyhow::Result<PathBuf> {
    Ok(super::sessions_dir()
        .context("no state directory for sessions")?
        .join("claims"))
}

/// How many claims one generation of a record takes, by slot number: as many
/// takers as stopped mid-take on it, or took it from another table.
const SLOTS: u32 = 64;

/// A claim this spyc won: [`Claim::give_up`] lets it go.
#[derive(Debug)]
pub struct Claim {
    path: PathBuf,
}

impl Claim {
    /// Give up this claim, when the take it was for failed before it saved
    /// the record: the session may be taken again.
    pub fn give_up(self) {
        give_up_in(&self.path);
    }
}

/// A claim kept by the restore it was for, to go with this spyc's quit by the
/// rule above.
#[derive(Debug)]
pub struct Kept {
    claim: Claim,
    /// The session's id, and the generation claimed.
    record: u64,
    generation: String,
}

impl Claim {
    /// Keep this claim, on `record`. `None` when it is to stay for good: the
    /// record wasn't saved on this table, or doesn't say.
    pub fn keep(self, record: &Manifest) -> Option<Kept> {
        let here = matches!(
            record.whereabouts(),
            Some(Whereabouts::Here | Whereabouts::EarlierBoot)
        );
        here.then(|| Kept {
            claim: self,
            record: record.id,
            generation: generation(record),
        })
    }
}

impl Kept {
    /// This spyc has quit, its programs ended and its session saved: remove the
    /// claim and those of gone spycs below it, if nothing can be told by them.
    // SPYC-TRAP(claim-goes-last): removed while the record is still the one
    // claimed, or gone, it would let a spyc that read that record take the
    // session a second time.
    pub fn let_go(self) {
        let now = super::saved(self.record);
        if now.is_none_or(|now| generation(&now) == self.generation) {
            return;
        }
        let Some(dir) = self.claim.path.parent() else {
            return;
        };
        let Some((slot, path, text)) = holder(dir, &self.generation) else {
            return;
        };
        if path != self.claim.path || !claimant(&text).is_this_spyc() {
            return;
        }
        give_up_in(&path);
        for below in (0..slot).map(|slot| slot_path(dir, &self.generation, slot)) {
            let text = crate::state::private::read_linked(&below);
            if text.is_ok_and(|text| claimant(&text).gone()) {
                give_up_in(&below);
            }
        }
    }
}

/// Why a claim was refused: another spyc's claim.
#[derive(Debug)]
pub struct Refused {
    pub who: Claimant,
}

impl Refused {
    /// Whether it is another table's claim, which the person wasn't shown:
    /// a person is asked again, naming it.
    pub fn unseen(&self) -> bool {
        self.who.elsewhere()
    }

    /// What a person is told: who took the session and, when this table
    /// can't see that spyc, what to run to be asked.
    pub fn why(&self) -> String {
        if !self.who.elsewhere() {
            return format!("{} took it", self.who.named());
        }
        format!(
            "{}, and spyc can't see from here whether that spyc still runs. \
             Run `spyc -r` again to be asked whether to take it over anyway",
            self.who.described()
        )
    }
}

/// The holder of a record when a person was asked about it, when it was
/// another table's spyc, as it was read: a take passes that claim and no
/// other.
#[derive(Debug, Clone, Default)]
pub struct Shown {
    holder: Option<(PathBuf, Vec<u8>)>,
    who: Option<Claimant>,
}

impl Shown {
    /// The spyc whose claim a person is told of.
    pub const fn newest(&self) -> Option<&Claimant> {
        self.who.as_ref()
    }

    /// Whether the claim at `path`, reading `text`, is the one shown.
    fn has(&self, path: &Path, text: &[u8]) -> bool {
        self.holder
            .as_ref()
            .is_some_and(|(p, t)| p == path && t == text)
    }
}

/// The holder of `record` now, to show a person, when it is another
/// table's spyc: one gone, or of this table, a take judges without them.
pub fn shown_claims(record: &Manifest) -> Shown {
    let Ok(dir) = claims_dir() else {
        return Shown::default();
    };
    let Some((_, path, text)) = holder(&dir, &generation(record)) else {
        return Shown::default();
    };
    let who = claimant(&text);
    if who.gone() || !who.elsewhere() {
        return Shown::default();
    }
    Shown {
        holder: Some((path, text)),
        who: Some(who),
    }
}

/// The highest claim on `generation` in `dir`: its slot, path and text,
/// every slot read, a free one below it counting for nothing.
fn holder(dir: &Path, generation: &str) -> Option<(u32, PathBuf, Vec<u8>)> {
    (0..SLOTS).rev().find_map(|slot| {
        let path = slot_path(dir, generation, slot);
        crate::state::private::look(&path).ok()?;
        let text = crate::state::private::read_linked(&path).unwrap_or_default();
        Some((slot, path, text))
    })
}

/// The claimant a claim's text names: none it can judge when it doesn't read.
fn claimant(text: &[u8]) -> Claimant {
    serde_json::from_slice(text).unwrap_or_default()
}

/// The path of `generation`'s claim `slot` in `dir`.
fn slot_path(dir: &Path, generation: &str, slot: u32) -> PathBuf {
    match slot {
        0 => dir.join(generation),
        n => dir.join(format!("{generation}.{n}")),
    }
}

/// Claim `record`, as this spyc read it, past the claims a person was
/// `shown` (none with no person asked): the claim when this spyc won it, or
/// why it was refused.
pub fn claim_session(record: &Manifest, shown: &Shown) -> anyhow::Result<Result<Claim, Refused>> {
    claim_shown_in(&claims_dir()?, record, &Claimant::this_spyc(), shown)
}

/// [`claim_session`] in `dir`, for `me`, with no person asked.
#[cfg(test)]
fn claim_in(
    dir: &Path,
    record: &Manifest,
    me: &Claimant,
) -> anyhow::Result<Result<Claim, Refused>> {
    claim_shown_in(dir, record, me, &Shown::default())
}

/// [`claim_session`] in `dir`, for `me`.
fn claim_shown_in(
    dir: &Path,
    record: &Manifest,
    me: &Claimant,
    shown: &Shown,
) -> anyhow::Result<Result<Claim, Refused>> {
    crate::state::private::make_dir(dir).with_context(|| format!("create {}", dir.display()))?;
    let generation = generation(record);
    // Hidden, and this attempt's own: a random name, since pids repeat
    // across the machines that share the directory.
    let mine = dir.join(format!(".{generation}.{}", uuid::Uuid::now_v7()));
    crate::state::private::write(&mine, &serde_json::to_vec(me)?)
        .with_context(|| format!("write {}", mine.display()))?;
    let taken = take_a_slot(dir, &generation, (&mine, shown));
    let _ = crate::state::private::remove(&mine);
    taken
}

/// The slot one past the holder of `generation` in `dir`, linked to
/// `mine`, when the holder's spyc is gone or its claim was `shown`; else
/// the holder. A link that finds the slot taken reads the holder again: the
/// one that took it.
fn take_a_slot(
    dir: &Path,
    generation: &str,
    (mine, shown): (&Path, &Shown),
) -> anyhow::Result<Result<Claim, Refused>> {
    // Each lost link leaves a higher holder, so this ends by the last slot.
    for _ in 0..=SLOTS {
        let next = match holder(dir, generation) {
            None => 0,
            Some((slot, path, text)) => {
                let who = claimant(&text);
                if !who.gone() && !shown.has(&path, &text) {
                    return Ok(Err(Refused { who }));
                }
                slot + 1
            }
        };
        if next >= SLOTS {
            break;
        }
        let path = slot_path(dir, generation, next);
        let (answer, links) = crate::state::private::link_new(mine, &path)
            .with_context(|| format!("claim {}", path.display()))?;
        let won = linked(answer, || links).with_context(|| format!("claim {}", path.display()))?;
        if won {
            return Ok(Ok(Claim { path }));
        }
    }
    anyhow::bail!(
        "all {SLOTS} claims on it are taken, by spycs that stopped before they \
         finished or took it from another machine: remove the files named \
         {generation}* in {}, then run `spyc -r` again",
        dir.display()
    )
}

/// Whether a `link(2)` that answered `result` made the link: `EEXIST`
/// made it all the same when the linked file has two names (`links`), as
/// an NFS reply lost and the request sent again answers.
fn linked(
    result: std::io::Result<()>,
    links: impl FnOnce() -> Option<u64>,
) -> std::io::Result<bool> {
    match result {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(links() == Some(2)),
        Err(e) => Err(e),
    }
}

/// [`Claim::give_up`] of the claim at `path`.
fn give_up_in(path: &Path) {
    let _ = crate::state::private::remove(path);
}

#[cfg(test)]
mod tests {
    use super::{Claimant, claim_in, claim_shown_in, linked};
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Barrier};

    fn record() -> super::Manifest {
        super::Manifest::one_project(7, 1, "CLAIMED", std::path::Path::new("/"), Vec::new())
    }

    /// A spyc of another table, whose claims this one can't judge.
    fn spyc(pid: u32) -> Claimant {
        Claimant {
            pid: Some(pid),
            ..Claimant::default()
        }
    }

    /// A spyc of this table that has stopped.
    fn gone() -> Claimant {
        Claimant {
            pid: Some(super::super::elsewhere::ended_pid()),
            ..Claimant::this_spyc()
        }
    }

    /// Of two claims on one generation, the first wins and the second is
    /// told who has it; after the first gives up, it can be claimed again.
    #[test]
    fn one_claim_wins_a_generation() {
        let tmp = tempfile::tempdir().unwrap();
        let record = record();
        let first = claim_in(tmp.path(), &record, &spyc(11)).unwrap().unwrap();
        let who = claim_in(tmp.path(), &record, &spyc(22))
            .unwrap()
            .unwrap_err();
        assert_eq!(who.who.pid, Some(11));
        first.give_up();
        assert!(claim_in(tmp.path(), &record, &spyc(22)).unwrap().is_ok());
    }

    /// A record saved again is a new generation, with a claim of its own.
    #[test]
    fn a_record_saved_again_is_claimed_afresh() {
        let tmp = tempfile::tempdir().unwrap();
        let mut record = record();
        assert!(claim_in(tmp.path(), &record, &spyc(11)).unwrap().is_ok());
        record.pid = Some(11);
        assert!(claim_in(tmp.path(), &record, &spyc(22)).unwrap().is_ok());
    }

    /// A claim whose spyc this table says is gone is passed over, and of the
    /// two that claim after it one wins, the other told it lost to it.
    #[test]
    fn of_two_claims_past_a_gone_spyc_one_wins() {
        let tmp = tempfile::tempdir().unwrap();
        let record = record();
        claim_in(tmp.path(), &record, &gone()).unwrap().unwrap();
        let first = Claimant::this_spyc();
        assert!(claim_in(tmp.path(), &record, &first).unwrap().is_ok());
        let lost = claim_in(tmp.path(), &record, &spyc(22))
            .unwrap()
            .unwrap_err();
        assert_eq!(lost.who.pid, first.pid, "lost to another than the winner");
    }

    /// A claim of another table's spyc is never passed over with no person
    /// asked, and the refusal says what to run to be asked, naming nothing
    /// that is no longer on screen.
    #[test]
    fn a_claim_another_table_made_is_refused_with_the_way_out() {
        let tmp = tempfile::tempdir().unwrap();
        let record = record();
        claim_in(tmp.path(), &record, &spyc(11)).unwrap().unwrap();
        let refused = claim_in(tmp.path(), &record, &Claimant::this_spyc())
            .unwrap()
            .unwrap_err();
        let why = refused.why();
        assert!(why.contains("`spyc -r`"), "no way out: {why}");
        assert!(!why.contains("question"), "it points at a question: {why}");
    }

    /// A take past as many claims as there are slots, each of a spyc gone,
    /// fails saying the way out.
    #[test]
    fn a_claim_past_every_slot_says_the_way_out() {
        let tmp = tempfile::tempdir().unwrap();
        let record = record();
        for _ in 0..super::SLOTS {
            claim_in(tmp.path(), &record, &gone()).unwrap().unwrap();
        }
        let failed = claim_in(tmp.path(), &record, &Claimant::this_spyc())
            .expect_err("a take past every slot");
        let said = format!("{failed:#}");
        assert!(
            said.contains(&tmp.path().display().to_string()) && said.contains("`spyc -r`"),
            "no way out: {said}"
        );
    }

    /// A claim of this machine's spyc in an earlier boot is gone, though its
    /// pid names a process that runs now; one of this boot's isn't, and one
    /// of another machine's can't be judged.
    #[test]
    fn a_claim_from_an_earlier_boot_of_this_machine_is_gone() {
        use crate::proc_group::table::Table;
        let here = Table {
            boot: Some(uuid::Uuid::from_u128(0x1848)),
            place: Some("machine-1848".to_owned()),
            ..Table::default()
        };
        let as_of = |table: Table| Claimant {
            table,
            ..Claimant::this_spyc()
        };
        let earlier = Table {
            boot: Some(uuid::Uuid::from_u128(0x1847)),
            ..here.clone()
        };
        assert!(as_of(earlier.clone()).gone_from(&here), "an earlier boot's");
        assert!(
            !as_of(here.clone()).gone_from(&here),
            "premise: this spyc runs"
        );
        let another = Table {
            place: Some("machine-1849".to_owned()),
            ..earlier
        };
        assert!(!as_of(another).gone_from(&here), "another machine's");
    }

    /// A take passes another table's claim a person was shown, and refuses
    /// one made since, as unseen.
    #[test]
    fn a_take_passes_only_the_claims_a_person_was_shown() {
        let tmp = tempfile::tempdir().unwrap();
        let record = record();
        claim_in(tmp.path(), &record, &spyc(11)).unwrap().unwrap();
        let generation = super::generation(&record);
        let first = super::slot_path(tmp.path(), &generation, 0);
        let mut shown = super::Shown {
            holder: Some((first.clone(), std::fs::read(&first).unwrap())),
            ..super::Shown::default()
        };
        let me = Claimant::this_spyc();
        claim_shown_in(tmp.path(), &record, &spyc(22), &shown)
            .unwrap()
            .unwrap();
        let refused = claim_shown_in(tmp.path(), &record, &me, &shown)
            .unwrap()
            .unwrap_err();
        assert!(refused.unseen(), "a claim made since was taken as shown");
        assert_eq!(refused.who.pid, Some(22));
        shown.holder = Some({
            let second = super::slot_path(tmp.path(), &generation, 1);
            let text = std::fs::read(&second).unwrap();
            (second, text)
        });
        assert!(
            claim_shown_in(tmp.path(), &record, &me, &shown)
                .unwrap()
                .is_ok()
        );
    }

    /// A take claims the slot past the highest claim, never a free slot
    /// below it, whatever left the gap.
    #[test]
    fn a_take_claims_one_past_the_highest_slot() {
        let tmp = tempfile::tempdir().unwrap();
        let record = record();
        claim_in(tmp.path(), &record, &gone()).unwrap().unwrap();
        let generation = super::generation(&record);
        std::fs::write(
            tmp.path().join(format!("{generation}.2")),
            serde_json::to_vec(&gone()).unwrap(),
        )
        .unwrap();
        let won = claim_in(tmp.path(), &record, &Claimant::this_spyc())
            .unwrap()
            .unwrap();
        assert_eq!(won.path, tmp.path().join(format!("{generation}.3")));
    }

    /// A link the filesystem made though it answered `EEXIST` (an NFS reply
    /// lost and the request sent again) is a win, which the linked file's
    /// second name tells; one it didn't make, with one name, isn't.
    #[test]
    fn a_link_made_though_it_answered_that_it_exists_is_a_win() {
        let exists = || Err(std::io::ErrorKind::AlreadyExists.into());
        assert!(linked(exists(), || Some(2)).unwrap());
        assert!(!linked(exists(), || Some(1)).unwrap());
        assert!(linked(Ok(()), || None).unwrap());
        assert!(linked(Err(std::io::ErrorKind::PermissionDenied.into()), || Some(2)).is_err());
    }

    /// A racing claim's outcome: its slot when it won, else the pid it was
    /// told holds the generation.
    type Raced = Result<PathBuf, Option<u32>>;

    /// `body`, under the state root `root` when there is one.
    fn under<R>(root: Option<&Path>, body: impl FnOnce() -> R) -> R {
        match root {
            Some(root) => crate::state::with_state_root(root, body),
            None => body(),
        }
    }

    /// A claim on `record` in `dir` by each of `pids`, all at once, each
    /// under the state root `root` when there is one.
    fn race(dir: &Path, record: &super::Manifest, pids: &[u32], root: Option<&Path>) -> Vec<Raced> {
        let barrier = Arc::new(Barrier::new(pids.len()));
        // Every racer starts before any is joined: the barrier waits for all.
        let mut racers = Vec::with_capacity(pids.len());
        for &pid in pids {
            let barrier = Arc::clone(&barrier);
            let (dir, record) = (dir.to_path_buf(), record.clone());
            let root = root.map(Path::to_path_buf);
            racers.push(std::thread::spawn(move || {
                let claim = || {
                    barrier.wait();
                    claim_in(&dir, &record, &spyc(pid))
                };
                under(root.as_deref(), claim)
                    .expect("a racing claim errored")
                    .map(|claim| claim.path)
                    .map_err(|refused| refused.who.pid)
            }));
        }
        racers
            .into_iter()
            .map(|racer| racer.join().expect("a racer panicked"))
            .collect()
    }

    /// The permission bits of `path`.
    fn mode(path: &Path) -> u32 {
        let meta = std::fs::symlink_metadata(path).unwrap();
        meta.permissions().mode() & 0o777
    }

    /// Of `raced` exactly one claim won, at `want`, and every other was told
    /// the winner; no claimant's own file is left in `dir`; and the folder
    /// and the claim are private.
    fn one_won(round: u32, raced: &[Raced], dir: &Path, want: &Path) {
        let won: Vec<&PathBuf> = raced.iter().filter_map(|r| r.as_ref().ok()).collect();
        assert!(
            won.len() == 1,
            "round {round}: {} of {} racing claims won: {raced:?}",
            won.len(),
            raced.len()
        );
        assert_eq!(won[0].as_path(), want, "round {round}: won another slot");
        let text = std::fs::read(want).unwrap();
        let winner = serde_json::from_slice::<Claimant>(&text).unwrap().pid;
        for lost in raced.iter().filter_map(|r| r.as_ref().err()) {
            assert_eq!(*lost, winner, "round {round}: told another spyc");
        }
        let left: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            left.iter().all(|n| !n.starts_with('.')),
            "round {round}: a claimant's own file was left: {left:?}"
        );
        assert_eq!(mode(dir), 0o700, "round {round}: the folder's mode");
        assert_eq!(mode(want), 0o600, "round {round}: the claim's mode");
    }

    /// Of 2 to 8 claims racing on one generation exactly one wins and each
    /// other is told which, past a gone spyc's claim too, in a plain folder
    /// and under a state root; no claimant's own file is left, and the folder
    /// and the claim stay private.
    #[test]
    fn of_claims_racing_on_a_generation_exactly_one_wins() {
        let record = record();
        let generation = super::generation(&record);
        for round in 0..200_u32 {
            let tmp = tempfile::tempdir().unwrap();
            let (dir, root) = if round % 2 == 0 {
                (tmp.path().join("claims"), None)
            } else {
                let root = tmp.path().join("state");
                (root.join("sessions/claims"), Some(root))
            };
            let past_gone = round % 3 == 0;
            if past_gone {
                let held = || claim_in(&dir, &record, &gone()).unwrap().unwrap();
                under(root.as_deref(), held);
            }
            let pids: Vec<u32> = (1000..1002 + round % 7).collect();
            let raced = race(&dir, &record, &pids, root.as_deref());
            let want = super::slot_path(&dir, &generation, u32::from(past_gone));
            one_won(round, &raced, &dir, &want);
        }
    }
}
