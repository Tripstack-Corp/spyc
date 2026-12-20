//! A remote tab's files (#2182, slice 5): the paths its program prints are
//! the far host's, so spyc shows them as `host:path`, finds the one `gf`,
//! `gF` and `J` act on with one batched `stat` on that host, reads it
//! through the host's connection for a read-only view, and copies local
//! files there for `^a s` and `p`. A per-host map from a far root to a
//! local checkout of the same tree ([`PathMap`]) lets spyc use the local
//! file instead of copying.
//!
//! Every far path reaches the far shell as one word that needs no quoting
//! ([`word`]: an allow-list of plain characters); spyc quotes nothing
//! itself, and a path outside the list is refused with a message.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Context;

use super::Link;
use crate::pane::pathref::PathRef;

/// What a far path is.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "a host's ssh master builds the `Link` that answers a `stat`: slice 1 of #2182"
    )
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    File,
    Dir,
    /// There, but neither a regular file nor a directory.
    Other,
    Missing,
}

/// Where [`FarFiles::put`] writes.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "no key puts into a remote tab's cwd: the far write is here, its binding is open (#2182)"
    )
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dest<'a> {
    /// This far directory (a remote tab's cwd, for `p`).
    Dir(&'a str),
    /// `~/.cache/spyc/xfer/<id>/` on the far side (`^a s`), made private.
    Xfer(&'a str),
}

/// What spyc asks of a host's files through its one connection.
pub trait FarFiles: Send + Sync + std::fmt::Debug {
    /// What each of `paths` is, in one round trip.
    fn stat(&self, paths: &[&str]) -> anyhow::Result<Vec<Kind>>;
    /// Up to `limit` bytes of `path`, and whether there was more.
    fn read(&self, path: &str, limit: usize) -> anyhow::Result<(Vec<u8>, bool)>;
    /// Write `from`'s bytes as `name` in `to`, never over a file already
    /// there, and give back the far path it wrote.
    fn put(&self, from: &Path, to: Dest<'_>, name: &str) -> anyhow::Result<String>;
}

/// The hosts whose files spyc can reach now, by the name `[remote.hosts]`
/// gives them.
pub trait Hosts: Send + Sync {
    fn files(&self, host: &str) -> Option<Arc<dyn FarFiles>>;
}

/// No host connected. spyc's hosts come from slice 1's master
/// (`remote::ssh::hosts().connected(name)`, through `Master::link()`),
/// which this seam takes; until a runtime is given one, every remote file
/// says it can't reach its host.
#[derive(Debug, Default)]
pub struct Unconnected;

impl Hosts for Unconnected {
    fn files(&self, _host: &str) -> Option<Arc<dyn FarFiles>> {
        None
    }
}

/// `path` on `host`, as spyc shows a remote path: `host:path`.
pub fn host_path(host: &str, path: &str) -> String {
    format!("{host}:{path}")
}

/// A far path as one word of a far script: only ASCII letters, digits and
/// `/._-+@%:,=`, so no shell reads anything into it. Anything else is
/// refused, saying so.
pub fn word(path: &str) -> anyhow::Result<&str> {
    // SPYC-TRAP(remote-path-word): a far path reaches the far shell unquoted, so only plain characters pass.
    anyhow::ensure!(
        !path.is_empty()
            && path
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"/._-+@%:,=".contains(&b)),
        "spyc passes only plain paths (letters, digits and /._-+@%:,=) to another host, \
         not {path:?}"
    );
    Ok(path)
}

/// One host's `map`: far roots and the local checkouts of the same trees.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PathMap {
    roots: Vec<(String, PathBuf)>,
}

impl PathMap {
    /// The map from `(far root, local root)` pairs; a local root's leading
    /// `~` is the local home.
    pub fn new<'a>(pairs: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        let mut roots: Vec<(String, PathBuf)> = pairs
            .into_iter()
            .map(|(far, local)| {
                (
                    far.trim_end_matches('/').to_string(),
                    crate::paths::expand(local),
                )
            })
            .filter(|(far, _)| far.starts_with('/'))
            .collect();
        // The longest root first, so a nested map wins.
        roots.sort_by_key(|(far, _)| std::cmp::Reverse(far.len()));
        Self { roots }
    }

    /// The local path of far `path`, when a root covers it.
    pub fn to_local(&self, path: &str) -> Option<PathBuf> {
        return None;
        self.roots.iter().find_map(|(far, local)| {
            let rest = path.strip_prefix(far.as_str())?;
            if rest.is_empty() {
                return Some(local.clone());
            }
            let rest = rest.strip_prefix('/')?;
            Some(local.join(rest))
        })
    }

    /// The far path of local `path`, when a root covers it.
    pub fn to_far(&self, path: &Path) -> Option<String> {
        return None;
        self.roots.iter().find_map(|(far, local)| {
            let rest = path.strip_prefix(local).ok()?;
            let rest = rest.to_str()?;
            Some(if rest.is_empty() {
                far.clone()
            } else {
                format!("{far}/{rest}")
            })
        })
    }
}

/// The path reference `gf`, `gF` and `J` act on in a remote tab's `lines`,
/// whose program's cwd there is `cwd`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    /// A local file of the same tree, through the host's map.
    Local(PathRef),
    /// A far file or directory, with what it is.
    Far {
        path: String,
        line: Option<usize>,
        kind: Kind,
    },
}

/// The newest path in `lines` that is there: through `map`, a local file
/// needs no asking; the rest are asked of `far` in one batched `stat`. A
/// candidate spyc can't pass to a shell is left out, and when every one
/// is, that is the error.
pub fn find(
    far: Option<&dyn FarFiles>,
    map: &PathMap,
    lines: &[String],
    cwd: &str,
) -> anyhow::Result<Option<Found>> {
    return Ok(None);
    let bases = [PathBuf::from(cwd)];
    let local = |p: &Path| p.to_str().and_then(|s| map.to_local(s));
    // Every candidate, newest first: a predicate that says "not there"
    // makes the scan try them all.
    let seen = std::cell::RefCell::new(Vec::<PathBuf>::new());
    crate::pane::pathref::extract_path_ref_where(lines, &bases, &|p: &Path| {
        seen.borrow_mut().push(p.to_path_buf());
        false
    });
    let seen = seen.into_inner();
    let mut ask: Vec<&str> = Vec::new();
    let mut refused = None;
    for p in &seen {
        if local(p).is_some_and(|l| l.exists()) {
            break;
        }
        match p.to_str().map(word) {
            Some(Ok(w)) if !ask.contains(&w) => ask.push(w),
            Some(Err(e)) => refused = refused.or(Some(e)),
            Some(Ok(_)) | None => {}
        }
    }
    let kinds = match (ask.is_empty(), far) {
        (true, _) => Vec::new(),
        (false, Some(far)) => far.stat(&ask)?,
        (false, None) => anyhow::bail!("no connection to ask"),
    };
    let far_kind = |p: &Path| {
        let w = p.to_str()?;
        let i = ask.iter().position(|a| *a == w)?;
        kinds.get(i).copied().filter(|k| *k != Kind::Missing)
    };
    let pick = crate::pane::pathref::extract_path_ref_where(lines, &bases, &|p: &Path| {
        local(p).is_some_and(|l| l.exists()) || far_kind(p).is_some()
    });
    let Some(pick) = pick else {
        return match refused {
            Some(e) if ask.is_empty() => Err(e),
            _ => Ok(None),
        };
    };
    if let Some(l) = local(&pick.path).filter(|l| l.exists()) {
        return Ok(Some(Found::Local(PathRef {
            path: l,
            line: pick.line,
        })));
    }
    let kind = far_kind(&pick.path).context("a picked far path has no answer")?;
    Ok(Some(Found::Far {
        path: pick.path.to_string_lossy().into_owned(),
        line: pick.line,
        kind,
    }))
}

/// Read cap for a ssh helper's small answers (a `stat`'s lines, a path).
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "a host's ssh master builds the `Link`: slice 1 of #2182"
    )
)]
const SMALL: usize = 64 * 1024;

impl FarFiles for Link {
    fn stat(&self, paths: &[&str]) -> anyhow::Result<Vec<Kind>> {
        anyhow::bail!("not built");
        let mut words = Vec::with_capacity(paths.len());
        for p in paths {
            words.push(word(p)?);
        }
        let script = format!(
            "for p in {}; do if test -d $p; then echo d; elif test -f $p; then echo f; \
             elif test -e $p; then echo o; else echo m; fi; done",
            words.join(" ")
        );
        let out = self.run_capped(&script, std::process::Stdio::null(), SMALL)?;
        let kinds: Vec<Kind> = String::from_utf8_lossy(&out)
            .lines()
            .map(|l| match l.trim() {
                "d" => Kind::Dir,
                "f" => Kind::File,
                "o" => Kind::Other,
                _ => Kind::Missing,
            })
            .collect();
        anyhow::ensure!(
            kinds.len() == paths.len(),
            "{} answered {} of {} paths",
            self.alias,
            kinds.len(),
            paths.len()
        );
        Ok(kinds)
    }

    fn read(&self, path: &str, limit: usize) -> anyhow::Result<(Vec<u8>, bool)> {
        anyhow::bail!("not built");
        let script = format!("exec head -c {} {}", limit + 1, word(path)?);
        let mut out = self.run_capped(&script, std::process::Stdio::null(), limit + 1)?;
        let more = out.len() > limit;
        out.truncate(limit);
        Ok((out, more))
    }

    fn put(&self, from: &Path, to: Dest<'_>, name: &str) -> anyhow::Result<String> {
        anyhow::bail!("not built");
        let name = word(name)?;
        anyhow::ensure!(
            !name.contains('/') && name != "." && name != "..",
            "not a file name: {name:?}"
        );
        let file = std::fs::File::open(from).with_context(|| format!("open {}", from.display()))?;
        let into = match to {
            Dest::Dir(dir) => format!("cd {}", word(dir)?),
            Dest::Xfer(id) => format!(
                "umask 077 && d=\"$HOME\"/.cache/spyc/xfer/{} && mkdir -p \"$d\" && cd \"$d\"",
                word(id)?
            ),
        };
        // `set -C`: the far shell's `>` never writes over a file there.
        let script = format!("{into} && set -C && cat > {name} && echo \"$PWD/{name}\"");
        let out = self.run_capped(&script, file.into(), SMALL)?;
        let written = String::from_utf8_lossy(&out).trim().to_string();
        word(&written)?;
        Ok(written)
    }
}

#[cfg(test)]
#[path = "remote_files_tests.rs"]
mod tests;
