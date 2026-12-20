//! A remote tab's files (#2182): the paths its program prints are
//! the far host's, so spyc shows them as `host:path`, finds the one `gf`,
//! `gF` and `J` act on with one batched `stat` on that host, reads it
//! through the host's connection for a read-only view, and copies local
//! files there for `^a s` and `p`. A per-host map from a far root to a
//! local checkout of the same tree ([`PathMap`]) lets spyc use the local
//! file instead of copying.
//!
//! Every far path reaches the far shell through spyc's one rule for far
//! paths ([`word`], SPYC-TRAP `remote-path-word`), quoted all the same; a
//! path outside it is refused with a message.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Context;

use super::Link;
use crate::pane::pathref::PathRef;

/// What a far path is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    File,
    Dir,
    /// There, but neither a regular file nor a directory.
    Other,
    Missing,
}

/// What spyc asks of a host's files through its one connection.
pub trait FarFiles: Send + Sync + std::fmt::Debug {
    /// What each of `paths` is, in one round trip.
    fn stat(&self, paths: &[&str]) -> anyhow::Result<Vec<Kind>>;
    /// Up to `limit` bytes of `path`, and whether there was more.
    fn read(&self, path: &str, limit: usize) -> anyhow::Result<(Vec<u8>, bool)>;
    /// Write `from`'s bytes as `name` in transfer directory `id` there
    /// ([`write_script`]), and give back the far path it wrote.
    fn put(&self, from: &Path, id: &str, name: &str) -> anyhow::Result<String>;
    /// Far directory `dir`'s listing, by spyc's own build there.
    fn list(&self, dir: &str) -> anyhow::Result<FarListing> {
        anyhow::bail!("no listing of {dir} through this connection")
    }
    /// Write `from`'s bytes as `name` in far directory `dir`
    /// ([`put_script`]), `mode` its permissions when given: the far path it
    /// wrote, or `None` when `name` is there already.
    fn put_into(
        &self,
        from: &Path,
        dir: &str,
        name: &str,
        mode: Option<u32>,
    ) -> anyhow::Result<Option<String>> {
        let _ = (from, mode);
        anyhow::bail!("no write into {dir}/{name} through this connection")
    }
}

/// The hosts whose files spyc can reach now, by the name `[remote.hosts]`
/// gives them.
pub trait Hosts: Send + Sync {
    fn files(&self, host: &str) -> Option<Arc<dyn FarFiles>>;
    /// [`Self::files`], connecting `host` again first when its connection
    /// has gone, as a remote tab does. Blocks: a worker's.
    fn reconnect(&self, host: &str) -> Option<Arc<dyn FarFiles>> {
        self.files(host)
    }
}

/// The hosts spyc has connected (`:remote connect`), each reached through
/// its master; a host spyc isn't connected to now has no files to give.
#[derive(Debug, Default)]
pub struct Connected;

impl Hosts for Connected {
    fn files(&self, host: &str) -> Option<Arc<dyn FarFiles>> {
        let (link, ready) = crate::remote::ssh::hosts().connected(host)?;
        Some(Arc::new(FarHost {
            link,
            spyc: super::super::mcp_back::far_spyc(&ready.jar),
        }))
    }

    fn reconnect(&self, host: &str) -> Option<Arc<dyn FarFiles>> {
        self.files(host).or_else(|| {
            crate::remote::ssh::hosts().reconnect(host).ok()?;
            self.files(host)
        })
    }
}

/// A connected host's files: its link, and spyc's own build there, which
/// lists a far directory.
#[derive(Debug)]
pub struct FarHost {
    pub link: Link,
    pub spyc: String,
}

impl FarFiles for FarHost {
    fn stat(&self, paths: &[&str]) -> anyhow::Result<Vec<Kind>> {
        self.link.stat(paths)
    }

    fn read(&self, path: &str, limit: usize) -> anyhow::Result<(Vec<u8>, bool)> {
        self.link.read(path, limit)
    }

    fn put(&self, from: &Path, id: &str, name: &str) -> anyhow::Result<String> {
        self.link.put(from, id, name)
    }

    fn list(&self, dir: &str) -> anyhow::Result<FarListing> {
        let script = format!(
            "exec \"{}\" {} \"{}\"",
            word(&self.spyc)?,
            crate::remote::far_list::FLAG,
            word(dir)?
        );
        let out = self
            .link
            .run_capped(&script, std::process::Stdio::null(), LISTING)?;
        crate::remote::far_list::parse(&out)
    }

    fn put_into(
        &self,
        from: &Path,
        dir: &str,
        name: &str,
        mode: Option<u32>,
    ) -> anyhow::Result<Option<String>> {
        self.link.put_into(from, dir, name, mode)
    }
}

pub use crate::remote::far_list::FarListing;

/// `path` on `host`, as spyc shows a remote path: `host:path`.
pub fn host_path(host: &str, path: &str) -> String {
    format!("{host}:{path}")
}

pub use super::word;
pub use crate::config::remote_map::PathMap;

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

/// The far script that writes its standard input, `len` bytes, as `name`
/// in `~/.cache/spyc/xfer/<id>/` there (`0700`, the file `0600`), and
/// prints the path it wrote. spyc's one far write: it lands under a
/// temporary name, its size checked, then is linked in, so a cut-off write
/// leaves no file of that name, and a file already there is never written
/// over.
pub fn write_script(id: &str, name: &str, len: u64) -> anyhow::Result<String> {
    let (id, name) = (word(id)?, word(name)?);
    for part in [id, name] {
        anyhow::ensure!(
            !part.contains('/') && part != "." && part != "..",
            "not a file name: {part:?}"
        );
    }
    Ok(format!(
        "umask 077 && d=\"$HOME\"/.cache/spyc/xfer/\"{id}\" && mkdir -p \"$d\" && \
         chmod 700 \"$d\" && cd \"$d\" && t=.incoming.$$ && if cat > \"$t\" && \
         test $(($(wc -c < \"$t\"))) -eq {len} && ln \"$t\" \"{name}\"; then rm -f \"$t\" && \
         printf \"%s\\n\" \"$PWD/{name}\"; else rm -f \"$t\"; exit 1; fi"
    ))
}

/// The far script that writes its standard input, `len` bytes, as `name`
/// in far directory `dir`, `mode` its permissions when given, and prints
/// the path it wrote, or `taken` when `name` is there already. The far
/// write of [`write_script`], into a directory the user chose: under a
/// temporary name, its size checked, then linked in, so a cut-off write
/// leaves no file of that name and a file already there is never written
/// over.
pub fn put_script(dir: &str, name: &str, len: u64, mode: Option<u32>) -> anyhow::Result<String> {
    let (dir, name) = (word(dir)?, word(name)?);
    anyhow::ensure!(dir.starts_with('/'), "not a far directory: {dir:?}");
    anyhow::ensure!(
        !name.contains('/') && name != "." && name != "..",
        "not a file name: {name:?}"
    );
    let chmod = mode.map_or_else(String::new, |m| format!("chmod {:o} \"$t\" && ", m & 0o777));
    Ok(format!(
        "umask 077 && cd \"{dir}\" && if test -e \"{name}\" || test -h \"{name}\"; then \
         echo taken; exit 0; fi && t=.spyc-put.$$ && if cat > \"$t\" && \
         test $(($(wc -c < \"$t\"))) -eq {len} && {chmod}ln \"$t\" \"{name}\"; then \
         rm -f \"$t\" && printf \"%s\\n\" \"$PWD/{name}\"; else rm -f \"$t\"; exit 1; fi"
    ))
}

/// Read cap for a ssh helper's small answers (a `stat`'s lines, a path).
const SMALL: u64 = 64 * 1024;

/// Read cap for a far directory's listing.
const LISTING: u64 = 32 * 1024 * 1024;

impl FarFiles for Link {
    fn stat(&self, paths: &[&str]) -> anyhow::Result<Vec<Kind>> {
        let mut words = Vec::with_capacity(paths.len());
        for p in paths {
            words.push(format!("\"{}\"", word(p)?));
        }
        let script = format!(
            "for p in {}; do if test -d \"$p\"; then echo d; elif test -f \"$p\"; then echo f; \
             elif test -e \"$p\"; then echo o; else echo m; fi; done",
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
        let script = format!("exec head -c {} \"{}\"", limit + 1, word(path)?);
        let cap = u64::try_from(limit + 1).context("a read's limit")?;
        let mut out = self.run_capped(&script, std::process::Stdio::null(), cap)?;
        let more = out.len() > limit;
        out.truncate(limit);
        Ok((out, more))
    }

    fn put(&self, from: &Path, id: &str, name: &str) -> anyhow::Result<String> {
        let file = std::fs::File::open(from).with_context(|| format!("open {}", from.display()))?;
        let len = file
            .metadata()
            .with_context(|| format!("read {}'s size", from.display()))?
            .len();
        let script = write_script(id, name, len)?;
        let out = self.run_capped(&script, file.into(), SMALL)?;
        let written = String::from_utf8_lossy(&out).trim().to_string();
        word(&written).context("the far side named a path spyc won't type")?;
        Ok(written)
    }

    fn put_into(
        &self,
        from: &Path,
        dir: &str,
        name: &str,
        mode: Option<u32>,
    ) -> anyhow::Result<Option<String>> {
        let file = std::fs::File::open(from).with_context(|| format!("open {}", from.display()))?;
        let len = file
            .metadata()
            .with_context(|| format!("read {}'s size", from.display()))?
            .len();
        let script = put_script(dir, name, len, mode)?;
        let out = self.run_capped(&script, file.into(), SMALL)?;
        let written = String::from_utf8_lossy(&out).trim().to_string();
        if written == "taken" {
            return Ok(None);
        }
        word(&written).context("the far side named a path spyc won't type")?;
        Ok(Some(written))
    }
}

#[cfg(test)]
#[path = "remote_files_tests.rs"]
mod tests;
