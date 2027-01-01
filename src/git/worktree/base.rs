//! The commit a new worktree's branch starts at, by the name it is given.

use std::path::Path;

/// The commit `rev` names in `repo`, a tag's own commit for a tag. A short name
/// that a tag and a branch have for two commits is ambiguous, as it is to git
/// when it starts a branch: gix would take the tag's.
pub(super) fn commit_at(repo: &gix::Repository, rev: &str) -> anyhow::Result<gix::ObjectId> {
    let named = |rev: &str| -> anyhow::Result<gix::ObjectId> {
        let id = repo.rev_parse_single(gix::bstr::BStr::new(rev.as_bytes()))?;
        Ok(id.object()?.peel_to_commit()?.id)
    };
    let commit = named(rev)?;
    let mut refs = Vec::new();
    for full in ["tags", "heads", "remotes"].map(|kind| format!("refs/{kind}/{rev}")) {
        if repo.find_reference(&full).is_ok() {
            refs.push((named(&full)?, full));
        }
    }
    if let [(first, _), rest @ ..] = &refs[..]
        && rest.iter().any(|(commit, _)| commit != first)
    {
        let refs: Vec<_> = refs.into_iter().map(|(_, full)| full).collect();
        anyhow::bail!("it is ambiguous, give one of {}", refs.join(", "));
    }
    Ok(commit)
}

/// Whether `rev` names a commit in the repository `dir` is in, so that
/// [`super::create`] takes it for a base.
pub fn names_a_commit(dir: &Path, rev: &str) -> bool {
    gix::discover(dir).is_ok_and(|repo| commit_at(&repo, rev).is_ok())
}
