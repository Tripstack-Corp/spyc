//! A walk of the working tree that a user asked for, which is whole or an
//! error: gix gives what it found first and what stopped it last, so a walk cut
//! short reads as a list with less in it.

use std::io::ErrorKind;
use std::path::Path;

use anyhow::Context;

use super::reach::Opened;

/// What `walk` finds in the working tree of `repo`. One that met a file gone
/// since it was listed is done once more, as the tree it looked at is no more;
/// any other failure is the answer, with the file that can't be opened named.
pub fn whole<T>(repo: &Opened, walk: impl FnMut() -> anyhow::Result<T>) -> anyhow::Result<T> {
    once_more_if_a_file_went(walk).map_err(|e| {
        let closed = has(&e, ErrorKind::PermissionDenied)
            .then(|| closed_file(repo))
            .flatten();
        match closed {
            Some(path) => e.context(format!("{path} can't be opened")),
            // The walk reads the index too, and says less of what is wrong.
            None => index(repo).err().unwrap_or(e),
        }
    })
}

fn once_more_if_a_file_went<T>(mut walk: impl FnMut() -> anyhow::Result<T>) -> anyhow::Result<T> {
    match walk() {
        Err(e) if has(&e, ErrorKind::NotFound) => walk(),
        answer => answer,
    }
}

/// Whether the system gave `kind` as a cause of `e`.
fn has(e: &anyhow::Error, kind: ErrorKind) -> bool {
    let is = |e: &(dyn std::error::Error + 'static)| {
        e.downcast_ref::<std::io::Error>()
            .is_some_and(|e| e.kind() == kind)
    };
    e.chain().any(is)
        || e.downcast_ref::<gix::Error>()
            .is_some_and(|e| e.iter_errors().any(is))
}

/// The first file of the index that this process may not open. gix says that
/// there is one, and not which.
fn closed_file(repo: &Opened) -> Option<String> {
    let workdir = repo.workdir()?;
    let index = index(repo).ok()?;
    let closed = |path: &Path| {
        path.symlink_metadata().is_ok_and(|meta| meta.is_file())
            && std::fs::File::open(path).is_err_and(|e| e.kind() == ErrorKind::PermissionDenied)
    };
    (index.entries().iter())
        .map(|entry| entry.path(&index).to_string())
        .find(|path| {
            !super::diff_model::beyond_a_link(workdir, path) && closed(&workdir.join(path))
        })
}

/// The index of `repo`, or `HEAD`'s files where it has none. A sparse one, with
/// a folder in place of the files in it, is an error, as gix compares none.
pub fn index(repo: &Opened) -> anyhow::Result<gix::worktree::IndexPersistedOrInMemory> {
    let index = (repo.index_or_load_from_head_or_empty()).context("reading the index")?;
    anyhow::ensure!(
        !index.is_sparse(),
        "spyc can't compare a sparse index: \
         `git sparse-checkout reapply --no-sparse-index` makes it whole"
    );
    Ok(index)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How often a walk that always fails with `kind` is done.
    fn walks(kind: ErrorKind) -> usize {
        let mut walks = 0;
        let answer = once_more_if_a_file_went(|| -> anyhow::Result<()> {
            walks += 1;
            Err(std::io::Error::from(kind)).context("walking")
        });
        assert!(answer.is_err());
        walks
    }

    #[test]
    fn only_a_file_that_went_is_worth_a_second_walk() {
        assert_eq!(walks(ErrorKind::NotFound), 2);
        for kind in [
            ErrorKind::PermissionDenied,
            ErrorKind::WouldBlock,
            ErrorKind::Other,
        ] {
            assert_eq!(walks(kind), 1, "{kind}");
        }
    }

    #[test]
    fn the_second_walk_is_the_answer() {
        let mut first = true;
        let answer = once_more_if_a_file_went(|| {
            if std::mem::take(&mut first) {
                let gone = std::io::Error::from(ErrorKind::NotFound);
                return Err(gix::Error::from_error(gone)).context("walking");
            }
            Ok("whole")
        });
        assert_eq!(answer.expect("the second is whole"), "whole");
    }
}
