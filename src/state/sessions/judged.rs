//! What a judge of a saved session says (#2037): whether another spyc has
//! it, and what it found of each jar the session names. `Manifest::judge`
//! and its kin give the verdict; the `-r` picker's row and the restore act
//! on it.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::Manifest;

/// Why a session is another spyc's, so a restore of it here is a copy that
/// takes none of its jars (#2037).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Taken {
    /// The spyc that saved it runs ([`Manifest::running`]).
    Running,
    /// Saved as no running spyc's, the session jar going by its name runs
    /// its spyc.
    SessionJar,
    /// Saved as no running spyc's, a live spyc holds its handover lock: a
    /// `:detach` whose moved session's jar hasn't run yet, or the `:attach`
    /// of a spyc that hasn't taken its jars yet (#2102).
    HandingOver,
    /// Saved as no running spyc's, a live process other than this spyc owns
    /// a jar it names, and no running spyc's saved session names that jar.
    JarsHeld,
    /// Another spyc claimed it first, to restore it as its own (#1882,
    /// `state::sessions::claim`).
    Claimed,
    /// No claim on it could be made, as in a state folder spyc can't write to
    /// (#2476): another spyc may be restoring it too, or none.
    Unclaimed,
}

/// What a judge of a saved session reads besides its jars (#2037).
#[derive(Debug, Clone, Copy)]
pub struct Around<'a> {
    /// The session jars' directory.
    pub sessions: &'a Path,
    /// This spyc's own session jar, when it runs in one.
    pub own: Option<&'a Path>,
    /// The saved sessions' directory, where a handover's lock is.
    pub saved: Option<&'a Path>,
    /// Every saved session.
    pub all: &'a [Manifest],
}

/// What a saved session's jars said when they were asked, once, for the
/// `-r` picker's row and the restore of it, off spyc's loop (#2037).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Judged {
    pub taken: Option<Taken>,
    /// The jars it names that a running spyc owns and its saved session
    /// names: that spyc's, so a restore leaves them to it.
    pub held: HashSet<PathBuf>,
    /// The jars it names that may be live and didn't answer in time: nothing
    /// is concluded of them, so a restore neither takes nor starts them, and
    /// keeps their tabs in the file for a later restore to ask again. A session jar
    /// by its name that didn't answer is here with every jar it names: its
    /// spyc may be taking them (#2225).
    pub unanswered: HashSet<PathBuf>,
    /// The jars it names that answered with no owner, or naming a spyc this
    /// process table shows gone (#2225): no spyc's as they were asked, so
    /// another may end one before a restore acts on this (#2380).
    pub answered: HashSet<PathBuf>,
    /// The jars it names that a live process other than this spyc owns and
    /// no running spyc's saved session names: on their way to another
    /// spyc, so they hold the session (`Taken::JarsHeld`).
    pub on_its_way: HashSet<PathBuf>,
    /// For a verdict given without asking the jars one by one, those already
    /// gone then, or never looked at ([`Manifest::jars_not_there`]).
    pub not_there: HashSet<PathBuf>,
}

impl Judged {
    /// The jars of `manifest` this verdict found there as it was given: held,
    /// on their way, unanswered or answered; or, where the session's spyc or
    /// its session jar's spyc runs and no jar was asked, every one that was
    /// still there. A jar already gone isn't here, whatever the verdict: a
    /// spyc keeps a tab whose program has ended, and its saves go on naming
    /// that tab's jar (#2380).
    pub fn asked(&self, manifest: &Manifest) -> HashSet<PathBuf> {
        let mut found: HashSet<PathBuf> =
            if matches!(self.taken, Some(Taken::Running | Taken::SessionJar)) {
                manifest.jar_sockets().map(Path::to_path_buf).collect()
            } else {
                (self.held.iter())
                    .chain(&self.on_its_way)
                    .chain(&self.unanswered)
                    .chain(&self.answered)
                    .cloned()
                    .collect()
            };
        found.retain(|s| !self.not_there.contains(s));
        found
    }

    /// `manifest`, a session whose spyc runs.
    pub fn running(manifest: &Manifest) -> Self {
        Self {
            taken: Some(Taken::Running),
            not_there: manifest.jars_not_there(),
            ..Self::default()
        }
    }

    /// `manifest`, none of whose jars could be asked: each is unanswered.
    pub fn none_asked(manifest: &Manifest) -> Self {
        Self {
            unanswered: manifest.jar_sockets().map(Path::to_path_buf).collect(),
            not_there: manifest.jars_not_there(),
            ..Self::default()
        }
    }

    /// What a restore leaves out: what a running spyc's session holds and
    /// what didn't answer. A copy, of a session another spyc has, takes no
    /// jar and starts every tab fresh, so it leaves out nothing.
    pub fn left_out(&self) -> HashSet<PathBuf> {
        if self.taken.is_some() {
            return HashSet::new();
        }
        self.held.union(&self.unanswered).cloned().collect()
    }
}
