//! Why a program wasn't started in a jar, or beside one: no `spyc-jar` to
//! run it ([`NoUsableJar`]), or a jar that may still hold it ([`StillRuns`]).
//! Callers tell them apart by type.

use std::path::PathBuf;

/// No `spyc-jar` this session can start: none beside spyc, one that can't
/// run, or another build's. Jars on, a tab fails with it, and spyc offers to
/// run tabs without jars (`app::jarless`).
#[derive(Debug)]
pub struct NoUsableJar(pub String);

impl std::fmt::Display for NoUsableJar {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let hint = super::welcome::CHECK_INSTALL;
        write!(f, "no usable spyc-jar: {}. {hint}", self.0)
    }
}

impl std::error::Error for NoUsableJar {}

/// A start refused because the jar its record names may still hold its
/// program.
#[derive(Debug)]
pub struct StillRuns(pub PathBuf);

impl std::fmt::Display for StillRuns {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "its program may still run in its jar at {}; it wasn't started twice",
            self.0.display()
        )
    }
}

impl std::error::Error for StillRuns {}

/// Why a tab's start failed for no usable jar, when it did.
pub fn no_usable_jar(e: &anyhow::Error) -> Option<&str> {
    e.downcast_ref::<NoUsableJar>().map(|n| n.0.as_str())
}
