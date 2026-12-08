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
//! made, which the linked file's link count tells.
//!
//! A claim is on one generation of a record: its id, when it was saved, and
//! the spyc that saved it. The taker saves the record again at once, as its
//! own, so the next take is a claim on the next generation, and a question
//! still holding an earlier one finds that one claimed.

use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::{Deserialize, Serialize};

use super::Manifest;
use crate::proc_group::table::Table;

/// The spyc a claim names, as its claim says.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Claimant {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_started: Option<u64>,
    #[serde(flatten)]
    pub table: Table,
}

impl Claimant {
    /// This spyc.
    pub fn this_spyc() -> Self {
        Self {
            pid: Some(std::process::id()),
            process_started: crate::proc_group::own_start_secs(),
            table: crate::proc_group::table::here(),
        }
    }

    /// How a person is told which spyc it is.
    pub fn named(&self) -> String {
        let host = self
            .table
            .host
            .as_deref()
            .unwrap_or("a machine it didn't name");
        match self.pid {
            Some(pid) => format!("the spyc in pid {pid} on {host}"),
            None => format!("a spyc on {host}"),
        }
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

/// Claim `record`, as this spyc read it: `Ok(None)` when this spyc won it,
/// `Ok(Some(who))` when another claimed it first.
pub fn claim_session(record: &Manifest) -> anyhow::Result<Option<Claimant>> {
    claim_in(&claims_dir()?, record, &Claimant::this_spyc())
}

/// [`claim_session`] in `dir`, for `me`.
fn claim_in(dir: &Path, record: &Manifest, me: &Claimant) -> anyhow::Result<Option<Claimant>> {
    crate::state::private::make_dir(dir).with_context(|| format!("create {}", dir.display()))?;
    let path = dir.join(generation(record));
    // Hidden, and this attempt's own: a random name, since pids repeat
    // across the machines that share the directory.
    let mine = dir.join(format!(".{}.{}", generation(record), uuid::Uuid::now_v7()));
    crate::state::private::write(&mine, &serde_json::to_vec(me)?)
        .with_context(|| format!("write {}", mine.display()))?;
    let won = match crate::state::private::link_new(&mine, &path) {
        Ok((Ok(()), _)) => true,
        Ok((Err(e), links)) if e.kind() == std::io::ErrorKind::AlreadyExists => links == Some(2),
        Ok((Err(e), _)) | Err(e) => {
            let _ = crate::state::private::remove(&mine);
            return Err(e).with_context(|| format!("claim {}", path.display()));
        }
    };
    let _ = crate::state::private::remove(&mine);
    if won {
        return Ok(None);
    }
    let who = crate::state::private::read_linked(&path)
        .ok()
        .and_then(|text| serde_json::from_slice(&text).ok())
        .unwrap_or_default();
    Ok(Some(who))
}

/// Give up this spyc's claim on `record`, when the take it was for failed
/// before it saved the record: it may be tried again.
pub fn release_session_claim(record: &Manifest) {
    if let Ok(dir) = claims_dir() {
        release_in(&dir, record);
    }
}

/// [`release_session_claim`] in `dir`.
fn release_in(dir: &Path, record: &Manifest) {
    let _ = crate::state::private::remove(&dir.join(generation(record)));
}

#[cfg(test)]
mod tests {
    use super::{Claimant, claim_in, release_in};

    fn record() -> super::Manifest {
        super::Manifest::one_project(7, 1, "CLAIMED", std::path::Path::new("/"), Vec::new())
    }

    fn spyc(pid: u32) -> Claimant {
        Claimant {
            pid: Some(pid),
            ..Claimant::default()
        }
    }

    /// Of two claims on one generation, the first wins and the second is
    /// told who has it; after a release it can be claimed again.
    #[test]
    fn one_claim_wins_a_generation() {
        let tmp = tempfile::tempdir().unwrap();
        let record = record();
        assert!(claim_in(tmp.path(), &record, &spyc(11)).unwrap().is_none());
        let who = claim_in(tmp.path(), &record, &spyc(22)).unwrap();
        assert_eq!(who.and_then(|c| c.pid), Some(11));
        release_in(tmp.path(), &record);
        assert!(claim_in(tmp.path(), &record, &spyc(22)).unwrap().is_none());
    }

    /// A record saved again is a new generation, with a claim of its own.
    #[test]
    fn a_record_saved_again_is_claimed_afresh() {
        let tmp = tempfile::tempdir().unwrap();
        let mut record = record();
        assert!(claim_in(tmp.path(), &record, &spyc(11)).unwrap().is_none());
        record.pid = Some(11);
        assert!(claim_in(tmp.path(), &record, &spyc(22)).unwrap().is_none());
    }
}
