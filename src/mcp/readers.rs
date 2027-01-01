//! Readers that pull picks / inventory / cwd / file content from the spyc
//! context file, for the MCP tool handlers. Split out of mcp.rs verbatim.
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::fs::not_here::PassedBy;
use crate::git::model::{DiffKind, DiffModel, FileStatus, Hunk, LineOrigin, NO_NEWLINE};

/// The context file's text: read only when it is this user's own file that no
/// one else can write, and not a link (`state::private::open_read`); a planted
/// context could otherwise point an agent's tools anywhere.
fn context_text(ctx_path: &Path) -> std::io::Result<String> {
    crate::state::private::read_to_string(ctx_path)
}

/// The effective root for a read tool: an explicit `root` argument when the
/// agent passes one (it's working in a different worktree than the user's
/// focused column — the scoping gap that otherwise forces a Bash fallback),
/// else the focused column's [`search_root`]. The override must be an existing
/// directory **inside one of [`allowed_roots`]**; `get_file_content`'s
/// traversal check anchors on whatever this returns, so an unvalidated
/// override would make that check decorative. Returns the reason string on a
/// bad override so the handler can surface it.
pub(super) fn effective_root(args: &Value, ctx_path: &Path) -> Result<PathBuf, String> {
    if let Some(root) = args["root"].as_str()
        && !root.is_empty()
    {
        let p = PathBuf::from(root);
        if !p.is_dir() {
            return Err(format!("root: not a directory: {root}"));
        }
        let allowed = allowed_roots(ctx_path);
        if !is_within_allowed(&p, &allowed) {
            let list = allowed
                .iter()
                .map(|r| r.display().to_string())
                .collect::<Vec<_>>()
                .join(", ");
            return Err(format!(
                "root: {root} is outside this spyc session's roots. Allowed (or any \
                 directory inside them): {list}"
            ));
        }
        return Ok(p);
    }
    if let Some(far) = on_another_host(ctx_path) {
        return Err(format!(
            "the user's list shows {far}, a folder on another host, which spyc's tools don't \
             read: pass `root`, a folder here, to read there"
        ));
    }
    Ok(search_root(ctx_path))
}

/// The folder on another host that the user's list shows, `<host>:<path>`.
fn on_another_host(ctx_path: &Path) -> Option<String> {
    let v: Value = serde_json::from_str(&context_text(ctx_path).ok()?).ok()?;
    v["on_another_host"].as_str().map(str::to_owned)
}

/// The roots an MCP read tool may be pointed at. Deliberately
/// **cursor-independent**: the agent's own worktree must stay reachable when
/// the user browses the focused column elsewhere, or a rejected call just
/// sends the agent to unscoped `Bash rg` — bypass, not safety
/// (ROADMAP.md decisions log).
///
/// Anchored on the root the context names (`SpycContext::root`), which is
/// the same root the `mcp-<pid>.root` sidecar records for discovery — one
/// root concept, not two. Where the file itself sits says nothing.
fn allowed_roots(ctx_path: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    let mut push = |p: PathBuf| {
        if !p.is_empty() && !out.contains(&p) {
            out.push(p);
        }
    };

    let ctx: Value = context_text(ctx_path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or(Value::Null);

    // The trusted root, and every worktree of the repo at it — a sibling
    // worktree the agent was handed by `create_worktree` is a legitimate target.
    if let Some(root) = ctx["root"].as_str().filter(|s| !s.is_empty()) {
        let root = PathBuf::from(root);
        let worktrees = crate::git::worktree::list(&root);
        push(root);
        for wt in worktrees.into_iter().flatten() {
            push(wt.path);
        }
    }

    // And every worktree of the project's repo, where `create_worktree` and
    // `list_worktrees` act: PROJECT_HOME can be in another repo than `root`.
    if let Some(home) = ctx["project_home"].as_str().filter(|s| !s.is_empty()) {
        for wt in crate::git::worktree::list(Path::new(home))
            .into_iter()
            .flatten()
        {
            push(wt.path);
        }
    }

    // The focused column's chain. Included, but never the whole set: these
    // move with the user's cursor.
    for key in ["search_root", "project_home", "cwd"] {
        if let Some(s) = ctx[key].as_str()
            && !s.is_empty()
        {
            push(PathBuf::from(s));
        }
    }

    out
}

/// True when `candidate` is one of `allowed` or sits inside one. Compared in
/// canonical form so a symlinked worktree path doesn't false-reject; falls
/// back to a literal compare when either side can't be canonicalized, as
/// discovery does. Narrowing to a subdirectory of an
/// allowed root stays legal — it scopes down, never out.
fn is_within_allowed(candidate: &Path, allowed: &[PathBuf]) -> bool {
    let cand = std::fs::canonicalize(candidate).unwrap_or_else(|_| candidate.to_path_buf());
    allowed.iter().any(|root| {
        let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.clone());
        cand == root || cand.starts_with(&root)
    })
}

/// Pick the search root: prefer `search_root` from the context file (the
/// focused commander's worktree root), then `project_home`, then `cwd`. The
/// MCP search tools scope themselves to it, matching the in-TUI `F` / `:grep`.
pub(super) fn search_root(ctx_path: &Path) -> PathBuf {
    if let Ok(text) = context_text(ctx_path)
        && let Ok(v) = serde_json::from_str::<Value>(&text)
    {
        // `search_root` is the focused column's worktree root (spyc resolves
        // it via `tool_root`), so MCP search follows the worktree the user is
        // working in. Older context files predate the field — fall back to
        // `project_home`, then `cwd`.
        if let Some(root) = v["search_root"].as_str()
            && !root.is_empty()
        {
            return PathBuf::from(root);
        }
        if let Some(home) = v["project_home"].as_str()
            && !home.is_empty()
        {
            return PathBuf::from(home);
        }
        if let Some(cwd) = v["cwd"].as_str() {
            return PathBuf::from(cwd);
        }
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"))
}

/// The archives spyc has mounted, as `(mount root, staging root)`.
///
/// Empty unless the user is browsing an archive, which is why every reader that
/// doesn't care can ignore mounts entirely.
pub(super) fn archive_mounts(ctx_path: &Path) -> Vec<ArchiveMountView> {
    let Ok(text) = context_text(ctx_path) else {
        return Vec::new();
    };
    let Ok(v) = serde_json::from_str::<Value>(&text) else {
        return Vec::new();
    };
    let Some(list) = v["archive_mounts"].as_array() else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|m| {
            let root = PathBuf::from(m["root"].as_str()?);
            let staging = PathBuf::from(m["staging"].as_str()?);
            // A nested archive is read from a staged copy; its own address is a
            // member of the archive above it and opens nothing.
            let source = m["source"]
                .as_str()
                .map_or_else(|| root.clone(), PathBuf::from);
            let apart = serde_json::from_value(m["apart"].clone()).unwrap_or_default();
            Some(ArchiveMountView {
                root,
                staging,
                source,
                apart,
            })
        })
        .collect()
}

/// A mounted archive as a reader sees it: where it's addressed, where its
/// extracted bytes go, and which file to actually open.
pub(super) struct ArchiveMountView {
    pub root: PathBuf,
    pub staging: PathBuf,
    pub source: PathBuf,
    /// Where under `staging` a member is that isn't at its own name.
    pub apart: Vec<(String, PathBuf)>,
}

/// Split `path` into the mount holding it and the member within, longest mount
/// first so a nested mount wins: the archive's file, its staging tree, where the
/// member's copy is there, and the member.
///
/// `None` for the mount root itself: the archive file is an ordinary file, and
/// reading it means reading the container's bytes.
fn member_in_mount(
    path: &Path,
    mounts: &[ArchiveMountView],
) -> Option<(PathBuf, PathBuf, PathBuf, String)> {
    mounts
        .iter()
        .filter_map(|m| {
            let rel = path.strip_prefix(&m.root).ok()?;
            // A member name that survives normalization is relative and has no
            // `..`, so neither the staging join below nor the index lookup can be
            // walked out of the mount by a crafted argument.
            let inner = crate::archive::index::normalize(&rel.to_string_lossy()).ok()?;
            Some((m, inner.inner))
        })
        // Longest root wins, so a nested archive answers for its own members
        // rather than for the one it sits inside.
        .max_by_key(|(m, _)| m.root.as_os_str().len())
        .map(|(m, inner)| {
            let apart = m.apart.iter().find(|(member, _)| *member == inner);
            let place = apart.map_or(Path::new(&inner), |(_, rel)| rel);
            (
                m.source.clone(),
                m.staging.clone(),
                m.staging.join(place),
                inner,
            )
        })
}

/// Whether `path` is at or inside a mounted archive — the guard for a tool that
/// walks a directory tree, since a mount has no tree to walk.
pub(super) fn is_in_mount(path: &Path, ctx_path: &Path) -> bool {
    archive_mounts(ctx_path)
        .iter()
        .any(|m| path == m.root || path.starts_with(&m.root))
}

/// Content for a path inside a mounted archive, or `None` when it isn't one (the
/// caller then treats it as an ordinary file).
///
/// Prefers the staged copy: that's what the user is looking at, edits and all.
/// Failing that the member is read straight out of the container, in memory —
/// staging it here would tell the mount it extracted something it didn't.
/// `root` scopes the read the same way it scopes every other read tool. A mount
/// is addressed at a path that is *not* a directory, so the caller's usual
/// canonicalize-and-contain check can't be applied to the member path — but the
/// container it comes out of is an ordinary file, and that is the thing that has
/// to be inside the root. Without this the archive branch was an unscoped read:
/// "spyc has this mounted" was the only bound, and a mount can be anywhere.
pub(super) fn read_member_content(
    path: &Path,
    ctx_path: &Path,
    root: &Path,
) -> Option<Result<String, String>> {
    let mounts = archive_mounts(ctx_path);
    let (archive, staging, staged, inner) = member_in_mount(path, &mounts)?;
    if crate::paths::canonical_contains(root, &archive) != Some(true) {
        return Some(Err(format!(
            "{}: archive is outside the project root",
            archive.display()
        )));
    }
    // `is_file` follows links, so confirm the staged copy is where it claims to
    // be before reading it. Extraction refuses to traverse a symlink, which makes
    // this belt-and-braces rather than the primary defence.
    if staged.is_file() && crate::paths::canonical_contains(&staging, &staged) == Some(true) {
        return Some(read_file_content(&staged));
    }
    Some(read_member_from_archive(&archive, &inner))
}

/// Read one member out of the container. Indexes it to find the member, which is
/// a central-directory read for a zip — cheap enough for a per-call read, and the
/// only way to get an offset for a tar.
fn read_member_from_archive(archive: &Path, inner: &str) -> Result<String, String> {
    let format = crate::archive::detect_at(archive)
        .ok_or_else(|| format!("{}: not an archive spyc can read", archive.display()))?;
    if !format.is_seekable() {
        // A compressed tar is extracted as it's mounted, so anything readable is
        // already staged; reaching here means it isn't there any more.
        return Err(format!(
            "{inner}: not extracted — open it in spyc to read it"
        ));
    }
    let indexed = crate::archive::read::index_seekable(archive, format, MEMBER_INDEX_CAP)
        .map_err(|e| format!("{}: {e:#}", archive.display()))?;
    let entry = indexed
        .index
        .get(inner)
        .ok_or_else(|| format!("{inner}: no such member of {}", archive.display()))?;
    if entry.kind == crate::archive::index::ArchiveEntryKind::Dir {
        return Err(format!("{inner}: is a directory"));
    }
    // A cheap short-circuit on the DECLARED size: an honestly-large member is
    // refused for the cost of an index lookup. It is NOT the enforcement — the
    // declaration is the archive's claim, and a zip understating it hands back
    // the real stream regardless (HIGH-2). `member_bytes_within` bounds the bytes.
    if entry.size > MAX_READ_BYTES {
        return Err(format!(
            "{inner}: file too large ({} KB, limit {} KB)",
            entry.size / 1024,
            MAX_READ_BYTES / 1024
        ));
    }
    let mut from = crate::archive::read::print::Origin::of(&indexed.index);
    let bytes = crate::archive::read::member_bytes_within(&mut from, entry, MAX_READ_BYTES)
        .map_err(|e| format!("{inner}: {e:#}"))?;
    let check_len = bytes.len().min(8192);
    if bytes[..check_len].contains(&0) {
        return Err(format!("{inner}: binary file"));
    }
    String::from_utf8(bytes).map_err(|_| format!("{inner}: not valid UTF-8"))
}

/// How much of a huge archive's index to read to find one member.
const MEMBER_INDEX_CAP: usize = 200_000;

/// Ceiling on a single read, whether it comes off disk or out of an archive.
const MAX_READ_BYTES: u64 = 100 * 1024;

/// Read picks from the context file as absolute paths (resolved
/// against `cwd`). Returns the picks plus the cwd to use as the
/// display-relative root for match formatting. Picks list may be
/// empty (no picks selected); that's a valid state -- search_picks
/// just returns no matches.
pub(super) fn read_picks_from_context(ctx_path: &Path) -> (Vec<PathBuf>, Option<PathBuf>) {
    let Ok(text) = context_text(ctx_path) else {
        return (Vec::new(), None);
    };
    let Ok(v) = serde_json::from_str::<Value>(&text) else {
        return (Vec::new(), None);
    };
    let cwd = v["cwd"].as_str().map(PathBuf::from);
    let picks = v["picks"].as_array().map_or_default(|arr| {
        arr.iter()
            .filter_map(|p| p.as_str())
            .map(|s| {
                let p = Path::new(s);
                if p.is_absolute() {
                    p.to_path_buf()
                } else if let Some(c) = &cwd {
                    c.join(p)
                } else {
                    p.to_path_buf()
                }
            })
            .collect()
    });
    (picks, cwd)
}

/// Read inventory paths from the context file. Inventory entries
/// are stored as absolute paths in the persistent state, so no
/// resolution against cwd is needed.
pub(super) fn read_inventory_from_context(ctx_path: &Path) -> Vec<PathBuf> {
    let Ok(text) = context_text(ctx_path) else {
        return Vec::new();
    };
    let Ok(v) = serde_json::from_str::<Value>(&text) else {
        return Vec::new();
    };
    v["inventory"].as_array().map_or_default(|arr| {
        arr.iter()
            .filter_map(|p| p.as_str())
            .map(PathBuf::from)
            .collect()
    })
}

/// Render a slice of grep matches as a JSON array of objects with
/// `{path, line, col, text, cut}` shape: `text` is the line and
/// `cut` says it was cut at 400 characters. Used by all three content-search
/// tools so the response shape is uniform.
pub(super) fn grep_matches_to_json(hits: &[crate::fs::grep::GrepMatch], passed: PassedBy) -> Value {
    let hits = hits.iter().map(|m| {
        json!({
            "path": m.path.to_string_lossy(),
            "line": m.line,
            "col": m.col,
            "text": m.text,
            "cut": m.cut,
        })
    });
    found_to_json(hits, passed)
}

/// A search's answer: what it found, then how much it passed by, as that isn't
/// on this Mac (#2837). That is an element of its own, and none where all was
/// searched.
pub(super) fn found_to_json(found: impl Iterator<Item = Value>, passed: PassedBy) -> Value {
    let PassedBy { files, folders } = passed;
    let last = json!({"not_on_this_mac": {"files": files, "folders": folders}});
    let last = (passed != PassedBy::default()).then_some(last);
    Value::Array(found.chain(last).collect())
}

/// Read the cwd from the context file (for resolving relative paths).
pub(super) fn read_cwd_from_context(ctx_path: &Path) -> PathBuf {
    if let Ok(text) = context_text(ctx_path)
        && let Ok(v) = serde_json::from_str::<Value>(&text)
        && let Some(cwd) = v["cwd"].as_str()
    {
        return PathBuf::from(cwd);
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"))
}

/// Read file content (up to 100KB, text only).
pub fn read_file_content(path: &Path) -> Result<String, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("{}: not a regular file", path.display()));
    }
    if meta.len() > MAX_READ_BYTES {
        return Err(format!(
            "{}: file too large ({} KB, limit {} KB)",
            path.display(),
            meta.len() / 1024,
            MAX_READ_BYTES / 1024
        ));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    // Reject binary files (null bytes in first 8KB).
    let check_len = bytes.len().min(8192);
    if bytes[..check_len].contains(&0) {
        return Err(format!("{}: binary file", path.display()));
    }
    String::from_utf8(bytes).map_err(|_| format!("{}: not valid UTF-8", path.display()))
}

pub(super) fn read_context_or_empty(ctx_path: &Path) -> String {
    context_text(ctx_path).unwrap_or_else(|_| {
        json!({
            "cwd": null,
            "cursor_file": null,
            "picks": [],
            "inventory": [],
            "filter": null,
            "git_branch": null,
            "project_home": null,
            "session_name": ""
        })
        .to_string()
    })
}

/// JSON inventory of the agent's project's worktrees, for the `list_worktrees`
/// MCP tool: one object per worktree — branch, short HEAD, a dirty-file
/// breakdown (`repo_status` counts), whether it's the worktree the user is
/// currently in, `ahead`/`behind`/`merged` against the repo's integration
/// base (the "is this safe to remove?" signal; `null` when the tip or base
/// can't be resolved — a bare/unborn entry, or a repo with no base branch),
/// and `locked`/`lock_reason` (the `claim_worktree` lease — a cooperating
/// session's `remove`/`clean` refuses a locked worktree).
/// Runs on the socket thread — pure git + the context file, no `App`.
/// Returns `[]` outside a repo. (Column-`b` flags still need context the
/// snapshot doesn't yet expose.)
///
/// The repo is the project's ([`project_anchor`]), else the calling agent's
/// own `agent_cwd` for a project outside any repo: never the directory the
/// user is browsing, which could be anything on their system. `is_current`
/// still marks the worktree the user's focused column is in (`search_root`).
pub(super) fn list_worktrees_json(ctx_path: &Path, agent_cwd: Option<&Path>) -> String {
    let project = project_anchor(ctx_path);
    let worktrees = std::iter::once(project.as_path())
        .chain(agent_cwd)
        .find_map(crate::git::worktree::list);
    worktrees_json(worktrees, &search_root(ctx_path))
}

/// The worktree inventory of the repo `cwd` is in, marking the one `cwd` is
/// in as current. The Lua worker holds the snapshot struct, not a ctx file, so
/// it calls this directly with the focused column's worktree root.
pub fn list_worktrees_json_at(cwd: &Path) -> String {
    worktrees_json(crate::git::worktree::list(cwd), cwd)
}

/// [`list_worktrees_json`]'s rows for `worktrees`, with the one `current` is in
/// marked.
fn worktrees_json(
    worktrees: Option<Vec<crate::git::worktree::Worktree>>,
    current: &Path,
) -> String {
    let cwd_canon = std::fs::canonicalize(current).ok();
    let Some(worktrees) = worktrees else {
        return "[]".to_string();
    };
    // Resolve the integration base once, from the MAIN worktree — always first
    // (`worktree::list` ordering) and a clean repo root, unlike the column's
    // possibly-subdir cwd. Each entry's ahead/behind/merged is computed against
    // it via the shared object DB.
    let repo_root = worktrees.first().map(|w| w.path.clone());
    let base = repo_root
        .as_deref()
        .and_then(crate::git::branch::default_base);
    let arr: Vec<Value> = worktrees
        .iter()
        .map(|wt| {
            let (staged, unstaged, untracked) =
                crate::git::status::repo_status(&wt.path).map_or((0, 0, 0), |entries| {
                    (
                        entries.iter().filter(|e| e.staged.is_some()).count(),
                        entries.iter().filter(|e| e.unstaged.is_some()).count(),
                        entries.iter().filter(|e| e.untracked).count(),
                    )
                });
            let is_current =
                cwd_canon.is_some() && std::fs::canonicalize(&wt.path).ok() == cwd_canon;
            let status = repo_root
                .as_deref()
                .zip(base.as_deref())
                .filter(|_| !wt.head.is_empty())
                .and_then(|(root, base)| crate::git::branch::branch_status(root, &wt.head, base));
            let lock_reason = crate::git::worktree::lock_reason(&wt.path);
            json!({
                "updated": updated_utc(&wt.path),
                "path": wt.path.display().to_string(),
                "branch": wt.branch,
                "head": wt.head,
                "is_current": is_current,
                "dirty": { "staged": staged, "unstaged": unstaged, "untracked": untracked },
                "ahead": status.map(|s| s.ahead),
                "behind": status.map(|s| s.behind),
                "merged": status.map(|s| s.merged),
                "locked": lock_reason.is_some(),
                "lock_reason": lock_reason,
            })
        })
        .collect();
    Value::Array(arr).to_string()
}

/// When the worktree at `path` was last updated
/// ([`crate::git::last_updated`]), RFC 3339 UTC to the second, or `None` for
/// one with no directory.
fn updated_utc(path: &Path) -> Option<String> {
    let at = crate::git::last_updated::last_updated(path)?;
    let ts = jiff::Timestamp::try_from(at).ok()?;
    jiff::Timestamp::from_second(ts.as_second())
        .ok()
        .map(|ts| ts.to_string())
}

/// Resolve a worktree path arg for the lease tools: absolute as-is, else
/// relative to the agent's project ([`project_anchor`]). The lease tools run on
/// the socket thread — pure fs on the worktree's admin dir, no `App`.
fn resolve_worktree_path(ctx_path: &Path, path_arg: &str) -> PathBuf {
    let raw = PathBuf::from(path_arg);
    if raw.is_absolute() {
        raw
    } else {
        project_anchor(ctx_path).join(raw)
    }
}

/// Where the context's project is anchored: its home, else the start dir
/// (`root`) a project with no home is anchored at. The worktree tools act
/// there, on the agent's project, never on the directory the user is
/// browsing. A context file naming neither, which spyc doesn't write, falls
/// back to `search_root`.
fn project_anchor(ctx_path: &Path) -> PathBuf {
    if let Ok(text) = context_text(ctx_path)
        && let Ok(v) = serde_json::from_str::<Value>(&text)
    {
        for key in ["project_home", "root"] {
            if let Some(dir) = v[key].as_str().filter(|d| !d.is_empty()) {
                return PathBuf::from(dir);
            }
        }
    }
    search_root(ctx_path)
}

/// `claim_worktree`: lock the worktree at `path_arg` with `reason` (git's
/// native lock) for `holder`, the caller ([`crate::git::claim::holder`]), so
/// a cooperating session's `remove_worktree`/`clean_worktree` refuses to tear
/// it down. A claim already there is never written over: its holder is told
/// it has it, anyone else is refused with its reason (#2858).
pub(super) fn claim_worktree_result(
    ctx_path: &Path,
    path_arg: &str,
    reason: &str,
    holder: Option<&str>,
) -> Result<String, String> {
    use crate::git::claim::Claimed;
    let target = resolve_worktree_path(ctx_path, path_arg);
    let shown = target.display();
    let reason = reason.trim();
    let reason = if reason.is_empty() {
        "in use by an MCP client"
    } else {
        reason
    };
    let held = match crate::git::claim::claim(&target, reason, holder) {
        Ok(Claimed::Made) => return Ok(format!("claimed worktree {shown} — locked: {reason}")),
        Ok(Claimed::Held(held)) => held,
        Err(e) => return Err(format!("claim {shown}: {e}")),
    };
    let why = said_reason(&held.reason);
    match (held.holder.as_deref(), holder) {
        (Some(theirs), Some(ours)) if theirs == ours => {
            Ok(format!("you already have worktree {shown} claimed: {why}"))
        }
        (Some(theirs), Some(_)) => Err(format!(
            "refused: worktree {shown} is claimed by another agent, {theirs}: {why}. \
             If that agent has ended and left its claim, release_worktree takes it away."
        )),
        (theirs, _) => {
            let unknown = if theirs.is_none() {
                "the claim doesn't say who made it, as one by git worktree lock doesn't"
            } else {
                "this connection isn't tied to a tab of spyc's"
            };
            Err(format!(
                "refused: worktree {shown} is claimed: {why}. spyc can't tell whether the \
                 claim is yours, as {unknown}. If it is yours, or its agent has ended, \
                 release_worktree takes it away; then claim it again."
            ))
        }
    }
}

/// A claim's reason as an answer quotes it.
fn said_reason(reason: &str) -> String {
    if reason.is_empty() {
        "no reason given".into()
    } else {
        format!("\"{reason}\"")
    }
}

/// `release_worktree`: take away the claim on the worktree at `path_arg`,
/// whoever holds it, as an agent that ended leaves its claim behind, and say
/// whose it was and why.
pub(super) fn release_worktree_result(
    ctx_path: &Path,
    path_arg: &str,
    holder: Option<&str>,
) -> Result<String, String> {
    let target = resolve_worktree_path(ctx_path, path_arg);
    let shown = target.display();
    let taken = crate::git::claim::release(&target).map_err(|e| format!("release {shown}: {e}"))?;
    let Some(taken) = taken else {
        return Ok(format!(
            "worktree {shown} wasn't claimed: nothing to release"
        ));
    };
    let whose = match taken.holder.as_deref() {
        Some(theirs) if Some(theirs) == holder => "your own claim".to_string(),
        Some(theirs) => format!("the claim of {theirs}"),
        None => "a claim that doesn't say who made it".to_string(),
    };
    let why = said_reason(&taken.reason);
    Ok(format!(
        "released worktree {shown}: took away {whose}: {why}"
    ))
}

/// One-word label for a `GitChange` (for the `git_status` JSON).
const fn change_label(c: crate::ui::list_view::GitChange) -> &'static str {
    use crate::ui::list_view::GitChange;
    match c {
        GitChange::Modified => "modified",
        GitChange::Added => "added",
        GitChange::Deleted => "deleted",
        GitChange::Renamed => "renamed",
        GitChange::Conflicted => "conflicted",
    }
}

/// `git_status`: the working-tree status of the repository at `top` as a JSON
/// array, one object per changed path — `{path, staged, unstaged, untracked}`
/// (staged / unstaged are the change kind or null); `[]` when clean.
pub(super) fn status_json(top: &Path) -> Result<String, String> {
    let entries = crate::git::status::repo_status_result(top)
        .map_err(|e| format!("the status of {}: {e:#}", top.display()))?;
    Ok(Value::Array(status_rows(&entries)).to_string())
}

/// The rows of [`status_json`], by path: the walk gives them in no fixed order.
pub(super) fn status_rows(entries: &[crate::git::status::StatusEntry]) -> Vec<Value> {
    let mut by_path: Vec<_> = entries.iter().collect();
    by_path.sort_unstable_by(|a, b| a.rela_path.cmp(&b.rela_path));
    by_path
        .into_iter()
        .map(|e| {
            json!({
                "path": e.rela_path,
                "staged": e.staged.map(change_label),
                "unstaged": e.unstaged.map(change_label),
                "untracked": e.untracked,
            })
        })
        .collect()
}

/// `git_log`: the most recent `limit` commits reachable from the HEAD of the
/// repository at `top`, newest first — `{short_id, author, time, subject}` per
/// entry; `[]` on an unborn HEAD.
pub(super) fn log_json(top: &Path, limit: usize) -> Result<String, String> {
    let commits = crate::git::log::recent(top, limit)
        .map_err(|e| format!("the log of {}: {e:#}", top.display()))?;
    Ok(commits_json(&commits))
}

/// [`log_json`]'s answer of `commits`.
pub(super) fn commits_json(commits: &[crate::git::model::CommitMeta]) -> String {
    let arr: Vec<Value> = commits
        .iter()
        .map(|c| {
            json!({
                "short_id": c.short_id,
                "author": c.author,
                "time": c.time,
                "subject": c.subject,
            })
        })
        .collect();
    Value::Array(arr).to_string()
}

/// Which two sides the `git_diff` tool compares (mirrors the TUI's `gd`/`gD`/`gu`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DiffMode {
    /// `git diff HEAD`: the working tree (staged + unstaged + untracked) vs `HEAD`.
    HeadToWorktree,
    /// `git diff --cached`: the index vs `HEAD` (staged only).
    Cached,
    /// `git diff`: the index vs the working tree (unstaged only — what changed
    /// since you staged).
    Unstaged,
}

/// `git_diff`: the changes of the repository at `top` at the requested
/// [`DiffMode`]. `paths` (repo-relative, forward-slash) optionally restricts the
/// result; empty means everything. In-process gix via the `diff_model` builders
/// (no `git` subprocess — the production guard forbids it).
pub(super) fn diff_at(top: &Path, mode: DiffMode, paths: &[String]) -> anyhow::Result<DiffModel> {
    match mode {
        DiffMode::Cached => crate::git::diff_model::diff_cached(top, paths),
        DiffMode::Unstaged => crate::git::diff_model::diff_index_to_worktree(top, paths),
        DiffMode::HeadToWorktree => crate::git::diff_model::diff_head_to_worktree(top, paths),
    }
}

/// What `git_diff` is asked to compare.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum DiffScope {
    Between(DiffMode),
    /// The branch since it left this base, the repo's default one for `None`.
    SinceBase(Option<String>),
}

/// The scope `git_diff`'s `args` name and the paths they keep to. `base` picks
/// the old side as `cached` and `unstaged` do, so it takes neither.
pub(super) fn scope_of(args: &Value) -> Result<(DiffScope, Vec<String>), String> {
    let flag = |name: &str| args[name].as_bool().unwrap_or(false);
    let paths: Vec<String> = args["paths"].as_array().map_or_default(|a| {
        a.iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect()
    });
    let Some(base) = args["base"].as_str() else {
        // `unstaged` (index↔worktree) wins over `cached` (index↔HEAD); with
        // neither set it's the working tree vs HEAD.
        let mode = if flag("unstaged") {
            DiffMode::Unstaged
        } else if flag("cached") {
            DiffMode::Cached
        } else {
            DiffMode::HeadToWorktree
        };
        return Ok((DiffScope::Between(mode), paths));
    };
    if let Some(scope) = ["cached", "unstaged"].into_iter().find(|s| flag(s)) {
        return Err(format!(
            "git_diff: `base` and `{scope}` each pick what to diff against; pass one"
        ));
    }
    let base = Some(base.trim()).filter(|b| !b.is_empty());
    Ok((DiffScope::SinceBase(base.map(str::to_string)), paths))
}

/// Serialize a [`DiffModel`] to `git diff`-style unified text: a `diff --git`
/// header + rename/copy/binary/submodule lines + `@@` hunks per file. The
/// `DiffModel` already carries 1-based hunk line numbers and marker-free line
/// text (the renderer's job is to add markers), so this is a faithful
/// reconstruction an agent can read or feed to `git apply`.
///
/// The hunks' lines are the file's bytes and stay as they are; each name spyc
/// writes around them, in the `diff --git`, `---`/`+++`, rename, copy,
/// binary and submodule lines and an error's, is cleaned
/// ([`super::answer::cleaned_text`]), so a file name can't move the
/// agent's terminal or hide in its view of the patch.
pub(super) fn diff_model_to_unified(model: &DiffModel) -> String {
    let mut out = String::new();
    for f in &model.files {
        let old_name = f.old_path.as_deref().map(super::answer::cleaned_text);
        let new_name = f.new_path.as_deref().map(super::answer::cleaned_text);
        let old = old_name.as_deref();
        let new = new_name.as_deref();
        // `diff --git a/X b/Y`: the new path on both sides for a modify/add, the
        // old path on both for a delete, the pair for a rename/copy.
        let a_name = old.or(new).unwrap_or("");
        let b_name = new.or(old).unwrap_or("");
        let _ = writeln!(out, "diff --git a/{a_name} b/{b_name}");
        match f.status {
            FileStatus::Renamed { similarity } => {
                let _ = writeln!(out, "similarity index {similarity}%");
                if let Some(o) = old {
                    let _ = writeln!(out, "rename from {o}");
                }
                if let Some(n) = new {
                    let _ = writeln!(out, "rename to {n}");
                }
            }
            FileStatus::Copied { similarity } => {
                let _ = writeln!(out, "similarity index {similarity}%");
                if let Some(o) = old {
                    let _ = writeln!(out, "copy from {o}");
                }
                if let Some(n) = new {
                    let _ = writeln!(out, "copy to {n}");
                }
            }
            _ => {}
        }
        match &f.kind {
            DiffKind::Binary => {
                let _ = writeln!(
                    out,
                    "Binary files a/{} and b/{} differ",
                    old.unwrap_or("/dev/null"),
                    new.unwrap_or("/dev/null")
                );
            }
            DiffKind::Submodule { old: o, new: n } => {
                let _ = writeln!(
                    out,
                    "Submodule {} {}..{}",
                    new.or(old).unwrap_or(""),
                    if o.is_empty() { "0000000" } else { o },
                    if n.is_empty() { "0000000" } else { n },
                );
            }
            DiffKind::SubmoduleConflict { ours, theirs } => {
                let _ = writeln!(
                    out,
                    "Submodule {} in conflict: ours {}, theirs {}",
                    new.unwrap_or(""),
                    if ours.is_empty() { "0000000" } else { ours },
                    if theirs.is_empty() { "0000000" } else { theirs },
                );
            }
            DiffKind::Error(msg) => {
                let _ = writeln!(out, "diff error: {}", super::answer::cleaned_text(msg));
            }
            // A pure rename / mode change carries no hunks — git emits only the
            // rename headers above, no `---`/`+++`. So skip the file headers and
            // body when there are no hunks.
            DiffKind::Text(hunks) if !hunks.is_empty() => {
                match f.status {
                    FileStatus::Added => {
                        let _ = writeln!(out, "--- /dev/null");
                        let _ = writeln!(out, "+++ b/{}", new.unwrap_or(""));
                    }
                    FileStatus::Deleted => {
                        let _ = writeln!(out, "--- a/{}", old.unwrap_or(""));
                        let _ = writeln!(out, "+++ /dev/null");
                    }
                    _ => {
                        let _ = writeln!(out, "--- a/{}", old.or(new).unwrap_or(""));
                        let _ = writeln!(out, "+++ b/{}", new.or(old).unwrap_or(""));
                    }
                }
                for h in hunks {
                    let _ = writeln!(out, "{}", hunk_header(h));
                    for line in &h.lines {
                        let marker = match line.origin {
                            LineOrigin::Context => ' ',
                            LineOrigin::Add => '+',
                            LineOrigin::Remove => '-',
                        };
                        let _ = writeln!(out, "{marker}{}", line.text);
                        if line.no_newline {
                            let _ = writeln!(out, "{NO_NEWLINE}");
                        }
                    }
                }
            }
            DiffKind::Text(_) => {}
        }
    }
    if model.truncated {
        let _ = writeln!(
            out,
            "(diff truncated — exceeded the line budget; narrow with `paths` or use the TUI `|` view)"
        );
    }
    out
}

/// The `@@ -old_start,old_lines +new_start,new_lines @@` header. git omits the
/// `,count` when a side spans exactly one line; match that for fidelity.
fn hunk_header(h: &Hunk) -> String {
    fn span(start: u32, lines: u32) -> String {
        if lines == 1 {
            format!("{start}")
        } else {
            format!("{start},{lines}")
        }
    }
    format!(
        "@@ -{} +{} @@",
        span(h.old_start, h.old_lines),
        span(h.new_start, h.new_lines)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::test_support::run_git;

    fn diff_text(top: &Path, mode: DiffMode, paths: &[String]) -> String {
        diff_model_to_unified(&diff_at(top, mode, paths).unwrap())
    }

    /// A line's end is part of it, as in git: a file whose only change is its
    /// line endings, or the newline at its end, is listed with the lines git
    /// lists, and a last line with no newline is followed by git's own words.
    #[test]
    fn line_ends_differ_as_in_gits_own_diff() {
        let long: Vec<_> = (0..20).map(|i| format!("line {i}\n")).collect();
        let long = long.concat();
        let cases: &[(&str, &str)] = &[
            ("a\r\nb\r\n", "a\nb\n"),
            ("a\nb\n", "a\r\nb\n"),
            ("a\nb\n", "a\nb"),
            ("a\nb", "a\nb\n"),
            ("a\nb", "a\nc"),
            ("a\nb", "a\nb\nc\n"),
            ("a\nb\nc", "x\nb\nc"),
            ("a\r\nb", "a\r\nb\r\n"),
            ("a", ""),
            ("", "a"),
            ("a\r\nb\r\nc\r\n", "a\r\nx\r\nc\r\n"),
            (&long, long.trim_end()),
        ];
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        run_git(&root, &["init", "-q", "--initial-branch=main"]);
        let write = |new: bool| {
            for (i, (old, changed)) in cases.iter().enumerate() {
                let text = if new { changed } else { old };
                std::fs::write(root.join(format!("f{i:02}.txt")), text).unwrap();
            }
        };
        write(false);
        run_git(&root, &["add", "."]);
        run_git(&root, &["commit", "-q", "-m", "one"]);
        write(true);
        // What spyc leaves out: the blobs' ids, and a hunk's enclosing line.
        let git = |args: &[&str]| {
            let said = run_git(&root, args);
            let lines = said.split_inclusive('\n');
            let lines = lines.filter(|l| !l.starts_with("index "));
            let lines =
                lines.map(
                    |l| match l.strip_prefix("@@ ").and_then(|r| r.split_once(" @@")) {
                        Some((at, _)) => format!("@@ {at} @@\n"),
                        None => l.to_owned(),
                    },
                );
            lines.collect::<String>()
        };
        let unstaged = git(&["diff"]);
        assert_eq!(diff_text(&root, DiffMode::Unstaged, &[]), unstaged);
        assert_eq!(diff_text(&root, DiffMode::HeadToWorktree, &[]), unstaged);
        run_git(&root, &["add", "."]);
        assert_eq!(
            diff_text(&root, DiffMode::Cached, &[]),
            git(&["diff", "--cached"])
        );
    }

    /// #1977: the `Binary files`, both `Submodule` and `diff error:` lines
    /// name their file cleaned, as every line spyc writes around a patch does.
    /// The model is built here, one file for each line.
    #[test]
    fn the_binary_submodule_and_error_lines_name_their_file_cleaned() {
        let hostile = "x \u{9b}31m\u{202e}\u{200b}\u{1b}[2Jevil";
        let file = |kind| crate::git::model::FileDiff {
            old_path: Some(hostile.to_owned()),
            new_path: Some(hostile.to_owned()),
            status: FileStatus::Modified,
            kind,
            lang_hint: String::new(),
        };
        let model = DiffModel {
            files: vec![
                file(DiffKind::Binary),
                file(DiffKind::Submodule {
                    old: "1111111".into(),
                    new: "2222222".into(),
                }),
                file(DiffKind::SubmoduleConflict {
                    ours: "3333333".into(),
                    theirs: String::new(),
                }),
                file(DiffKind::Error(format!("no blob for {hostile}"))),
            ],
            truncated: false,
        };
        let patch = diff_model_to_unified(&model);
        let name = r"x \u{9b}31m\u{202e}\u{200b}\u{1b}[2Jevil";
        for line in [
            format!("Binary files a/{name} and b/{name} differ"),
            format!("Submodule {name} 1111111..2222222"),
            format!("Submodule {name} in conflict: ours 3333333, theirs 0000000"),
            format!("diff error: no blob for {name}"),
        ] {
            assert!(patch.lines().any(|l| l == line), "no {line:?} in {patch:?}");
        }
        assert!(
            !patch
                .chars()
                .any(|c| c != '\n' && (c.is_control() || spyc_jar::clean::unseen(c))),
            "{patch:?}"
        );
    }

    /// While a column is inside an archive the context's `cwd` is the container
    /// *file's* path, which discovers no repo — so the worktree inventory came
    /// back as `[]`, reading as "this project has no worktrees" rather than as a
    /// failure. The inventory is the project's, so where the cursor rests,
    /// container or not, doesn't move it.
    #[test]
    fn the_inventory_survives_a_cwd_inside_an_archive() {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let repo = root.join("repo");
        std::fs::create_dir(&repo).unwrap();
        run_git(&repo, &["init", "-q", "--initial-branch=main"]);
        std::fs::write(repo.join("a.txt"), "a\n").unwrap();
        run_git(&repo, &["add", "."]);
        run_git(&repo, &["commit", "-q", "-m", "c1"]);

        // The cursor is inside a tarball that isn't even in the repo.
        let inside = root.join("pkg.tar.gz").join("sub");
        let ctx = tmp.path().join("ctx.json");
        std::fs::write(
            &ctx,
            json!({
                "root": repo.display().to_string(),
                "project_home": repo.display().to_string(),
                "cwd": inside.display().to_string(),
                "search_root": repo.display().to_string(),
            })
            .to_string(),
        )
        .unwrap();

        assert_eq!(
            list_worktrees_json_at(&inside),
            "[]",
            "the premise: nothing is discoverable from a path inside a container"
        );
        let v: Value = serde_json::from_str(&list_worktrees_json(&ctx, None)).unwrap();
        assert_eq!(
            v.as_array().map(Vec::len),
            Some(1),
            "but the project's own worktree is still listed: {v}"
        );
    }

    /// A repo with one commit at `dir`.
    fn one_commit_repo(dir: &Path) {
        std::fs::create_dir_all(dir).unwrap();
        run_git(dir, &["init", "-q", "--initial-branch=main"]);
        std::fs::write(dir.join("a.txt"), "a\n").unwrap();
        run_git(dir, &["add", "."]);
        run_git(dir, &["commit", "-q", "-m", "c1"]);
    }

    /// A project homed in repo `a` (with a linked worktree) while the user
    /// browses repo `b`, somewhere else on the system: the context file the
    /// loop writes for it, and `a`.
    fn home_in_a_browsing_b(root: &Path) -> (PathBuf, PathBuf) {
        let (a, b) = (root.join("a"), root.join("elsewhere").join("b"));
        one_commit_repo(&a);
        one_commit_repo(&b);
        crate::git::worktree::add(&a, "feature", None).unwrap();
        let ctx = root.join("ctx.json");
        std::fs::write(
            &ctx,
            json!({
                "root": a.display().to_string(),
                "project_home": a.display().to_string(),
                "cwd": b.display().to_string(),
                "search_root": b.display().to_string(),
            })
            .to_string(),
        )
        .unwrap();
        (ctx, a)
    }

    /// `list_worktrees` lists the agent's project's repo, never the repo of
    /// whatever directory the user is browsing.
    #[test]
    fn lists_the_projects_repo_not_the_browsed_columns() {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let (ctx, a) = home_in_a_browsing_b(&root);
        let v: Value = serde_json::from_str(&list_worktrees_json(&ctx, None)).unwrap();
        let mut paths: Vec<&str> = v
            .as_array()
            .expect("array")
            .iter()
            .filter_map(|e| e["path"].as_str())
            .collect();
        paths.sort_unstable();
        let feature = root.join("a.worktrees").join("feature");
        assert_eq!(paths, [a.to_str().unwrap(), feature.to_str().unwrap()]);
    }

    /// A worktree of PROJECT_HOME's repo, which `create_worktree` hands back, is
    /// a `root` the read tools accept, though the start dir is another repo.
    #[test]
    fn a_worktree_of_the_projects_repo_is_an_allowed_root() {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let (home, start) = (root.join("home"), root.join("start"));
        one_commit_repo(&home);
        one_commit_repo(&start);
        let feature = crate::git::worktree::add(&home, "feature", None).unwrap();
        let ctx = root.join("ctx.json");
        std::fs::write(
            &ctx,
            json!({
                "root": start.display().to_string(),
                "project_home": home.display().to_string(),
            })
            .to_string(),
        )
        .unwrap();
        let args = json!({ "root": feature.display().to_string() });
        assert_eq!(effective_root(&args, &ctx), Ok(feature));
    }

    /// PROJECT_HOME comes before the start dir (`root`) when both are repos.
    #[test]
    fn the_project_home_comes_before_the_start_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let (home, start) = (root.join("home"), root.join("start"));
        one_commit_repo(&home);
        one_commit_repo(&start);
        let ctx = root.join("ctx.json");
        std::fs::write(
            &ctx,
            json!({
                "root": start.display().to_string(),
                "project_home": home.display().to_string(),
                "search_root": start.display().to_string(),
            })
            .to_string(),
        )
        .unwrap();
        let v: Value = serde_json::from_str(&list_worktrees_json(&ctx, None)).unwrap();
        let paths: Vec<&str> = v
            .as_array()
            .expect("array")
            .iter()
            .filter_map(|e| e["path"].as_str())
            .collect();
        assert_eq!(paths, [home.to_str().unwrap()]);
    }

    /// A project outside any repo lists the calling agent's own repo, the one
    /// its `initialize` named; with no agent cwd it lists nothing.
    #[test]
    fn a_project_outside_any_repo_lists_the_agents_repo() {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let (outside, repo) = (root.join("outside"), root.join("repo"));
        std::fs::create_dir(&outside).unwrap();
        one_commit_repo(&repo);
        let ctx = root.join("ctx.json");
        std::fs::write(
            &ctx,
            json!({
                "root": outside.display().to_string(),
                "search_root": outside.display().to_string(),
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(list_worktrees_json(&ctx, None), "[]");
        let v: Value = serde_json::from_str(&list_worktrees_json(&ctx, Some(&repo))).unwrap();
        let paths: Vec<&str> = v
            .as_array()
            .expect("array")
            .iter()
            .filter_map(|e| e["path"].as_str())
            .collect();
        assert_eq!(paths, [repo.to_str().unwrap()]);
    }

    /// A relative path given to `claim_worktree` resolves against PROJECT_HOME,
    /// not the browsed column.
    #[test]
    fn claim_resolves_a_relative_path_against_project_home() {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let (ctx, _) = home_in_a_browsing_b(&root);
        let claimed = claim_worktree_result(&ctx, "../a.worktrees/feature", "test", None);
        assert!(claimed.is_ok(), "{claimed:?}");
    }

    #[test]
    fn reports_inventory_dirty_and_current() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = std::fs::canonicalize(tmp.path()).unwrap().join("repo");
        std::fs::create_dir(&repo).unwrap();
        run_git(&repo, &["init", "-q", "--initial-branch=main"]);
        std::fs::write(repo.join("a.txt"), "a\n").unwrap();
        run_git(&repo, &["add", "."]);
        run_git(&repo, &["commit", "-q", "-m", "c1"]);
        // A linked worktree on a new branch, with one untracked file.
        let wt = crate::git::worktree::add(&repo, "feature", None).unwrap();
        std::fs::write(wt.join("scratch.txt"), "x\n").unwrap();
        // Context file points cwd at the main repo (the focused column).
        let ctx = tmp.path().join("ctx.json");
        std::fs::write(
            &ctx,
            json!({ "cwd": repo.display().to_string() }).to_string(),
        )
        .unwrap();

        let v: Value = serde_json::from_str(&list_worktrees_json(&ctx, None)).unwrap();
        let arr = v.as_array().expect("array");
        assert_eq!(arr.len(), 2, "main + the linked worktree");
        let main = arr
            .iter()
            .find(|e| e["branch"] == "main")
            .expect("main entry");
        assert_eq!(main["is_current"], json!(true));
        let feat = arr
            .iter()
            .find(|e| e["branch"] == "feature")
            .expect("feature entry");
        assert_eq!(feat["is_current"], json!(false));
        assert_eq!(feat["dirty"]["untracked"], json!(1));
        // No commits past main → fully merged, nothing would be lost on removal.
        assert_eq!(feat["merged"], json!(true));
        assert_eq!(feat["ahead"], json!(0));
        assert_eq!(main["merged"], json!(true));
        // Both trees were written just now; RFC 3339 UTC to the second.
        for entry in [main, feat] {
            let updated = entry["updated"].as_str().expect("an updated time");
            let at: jiff::Timestamp = updated.parse().expect("RFC 3339");
            let age = jiff::Timestamp::now().as_second() - at.as_second();
            assert!((0..120).contains(&age), "{updated} is {age}s old");
            assert!(
                updated.ends_with('Z') && !updated.contains('.'),
                "{updated}"
            );
        }
    }

    #[test]
    fn reports_ahead_behind_for_unmerged_worktree() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = std::fs::canonicalize(tmp.path()).unwrap().join("repo");
        std::fs::create_dir(&repo).unwrap();
        run_git(&repo, &["init", "-q", "--initial-branch=main"]);
        std::fs::write(repo.join("a.txt"), "a\n").unwrap();
        run_git(&repo, &["add", "."]);
        run_git(&repo, &["commit", "-q", "-m", "c1"]);
        // A worktree on a branch one commit ahead of main.
        let wt = crate::git::worktree::add(&repo, "feature", None).unwrap();
        std::fs::write(wt.join("b.txt"), "b\n").unwrap();
        run_git(&wt, &["add", "."]);
        run_git(&wt, &["commit", "-q", "-m", "c2"]);
        let ctx = tmp.path().join("ctx.json");
        std::fs::write(
            &ctx,
            json!({ "cwd": repo.display().to_string() }).to_string(),
        )
        .unwrap();

        let v: Value = serde_json::from_str(&list_worktrees_json(&ctx, None)).unwrap();
        let arr = v.as_array().expect("array");
        let feat = arr
            .iter()
            .find(|e| e["branch"] == "feature")
            .expect("feature entry");
        assert_eq!(feat["ahead"], json!(1));
        assert_eq!(feat["behind"], json!(0));
        assert_eq!(feat["merged"], json!(false));
    }

    #[test]
    fn empty_outside_repo() {
        let tmp = tempfile::tempdir().unwrap();
        let ctx = tmp.path().join("ctx.json");
        std::fs::write(
            &ctx,
            json!({ "cwd": tmp.path().display().to_string() }).to_string(),
        )
        .unwrap();
        assert_eq!(list_worktrees_json(&ctx, None), "[]");
    }

    #[test]
    fn claim_release_round_trip_reflected_in_listing() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = std::fs::canonicalize(tmp.path()).unwrap().join("repo");
        std::fs::create_dir(&repo).unwrap();
        run_git(&repo, &["init", "-q", "--initial-branch=main"]);
        std::fs::write(repo.join("a.txt"), "a\n").unwrap();
        run_git(&repo, &["add", "."]);
        run_git(&repo, &["commit", "-q", "-m", "c1"]);
        let wt = crate::git::worktree::add(&repo, "feature", None).unwrap();
        let ctx = tmp.path().join("ctx.json");
        std::fs::write(
            &ctx,
            json!({ "cwd": repo.display().to_string() }).to_string(),
        )
        .unwrap();

        let feat = |ctx: &Path| -> Value {
            let v: Value = serde_json::from_str(&list_worktrees_json(ctx, None)).unwrap();
            v.as_array()
                .unwrap()
                .iter()
                .find(|e| e["branch"] == "feature")
                .expect("feature entry")
                .clone()
        };

        // Initially unlocked.
        let before = feat(&ctx);
        assert_eq!(before["locked"], json!(false));
        assert_eq!(before["lock_reason"], json!(null));

        // Claim → listing shows the lock + reason.
        claim_worktree_result(&ctx, &wt.display().to_string(), "agent A", None).expect("claim");
        let claimed = feat(&ctx);
        assert_eq!(claimed["locked"], json!(true));
        assert_eq!(claimed["lock_reason"], json!("agent A"));

        // Release → back to unlocked.
        release_worktree_result(&ctx, &wt.display().to_string(), None).expect("release");
        assert_eq!(feat(&ctx)["locked"], json!(false));
    }

    /// With no spyc to answer (#2755), a claim or a release changes nothing, as any
    /// other call that would.
    #[test]
    fn with_no_spyc_a_worktree_is_neither_claimed_nor_released() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = std::fs::canonicalize(tmp.path()).unwrap().join("repo");
        std::fs::create_dir(&repo).unwrap();
        run_git(&repo, &["init", "-q", "--initial-branch=main"]);
        run_git(&repo, &["commit", "-q", "--allow-empty", "-m", "c1"]);
        let wt = crate::git::worktree::add(&repo, "feature", None).unwrap();
        let ctx = tmp.path().join("ctx.json");
        std::fs::write(&ctx, json!({ "cwd": repo }).to_string()).unwrap();
        let call = |tool: &str| {
            let msg = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": {"name": tool, "arguments": {"path": wt}}});
            let answer = super::super::server::answer_in_place(
                &msg.to_string(),
                &ctx,
                crate::mcp::pane_spyc::Unfound::NoSpyc,
            );
            serde_json::from_str::<Value>(&answer.unwrap().unwrap()).unwrap()
        };
        let locked = || {
            let list: Value = serde_json::from_str(&list_worktrees_json(&ctx, None)).unwrap();
            let found = (list.as_array().unwrap().iter()).find(|e| e["branch"] == "feature");
            found.expect("the worktree is listed")["locked"] == json!(true)
        };
        let claimed = call("claim_worktree");
        assert!(!locked(), "claimed: {claimed}");
        claim_worktree_result(&ctx, &wt.display().to_string(), "agent A", None).unwrap();
        let released = call("release_worktree");
        assert!(locked(), "released: {released}");
        for reply in [claimed, released] {
            assert_eq!(reply["result"]["isError"], true, "{reply}");
            let said = reply["result"]["content"][0]["text"].as_str().unwrap();
            assert!(said.starts_with("not run"), "{said}");
        }
    }

    #[test]
    fn git_status_and_log_reflect_the_worktree() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = std::fs::canonicalize(tmp.path()).unwrap().join("repo");
        std::fs::create_dir(&repo).unwrap();
        run_git(&repo, &["init", "-q", "--initial-branch=main"]);
        std::fs::write(repo.join("a.txt"), "a\n").unwrap();
        run_git(&repo, &["add", "."]);
        run_git(&repo, &["commit", "-q", "-m", "first"]);
        // One tracked modification + one untracked file.
        std::fs::write(repo.join("a.txt"), "a\nb\n").unwrap();
        std::fs::write(repo.join("new.txt"), "x\n").unwrap();
        // search_root falls back to project_home → cwd; point cwd at the repo.
        let ctx = tmp.path().join("ctx.json");
        std::fs::write(
            &ctx,
            json!({ "cwd": repo.display().to_string() }).to_string(),
        )
        .unwrap();

        let status: Value =
            serde_json::from_str(&status_json(&search_root(&ctx)).unwrap()).unwrap();
        let arr = status.as_array().expect("status array");
        let a = arr
            .iter()
            .find(|e| e["path"] == "a.txt")
            .expect("a.txt entry");
        assert_eq!(a["unstaged"], json!("modified"));
        let n = arr
            .iter()
            .find(|e| e["path"] == "new.txt")
            .expect("new.txt entry");
        assert_eq!(n["untracked"], json!(true));

        let log = log_json(&search_root(&ctx), 10).expect("a log");
        let log: Value = serde_json::from_str(&log).unwrap();
        let log = log.as_array().expect("log array");
        assert_eq!(log.len(), 1, "one commit");
        assert_eq!(log[0]["subject"], json!("first"));
    }

    /// The trusted root is the one the context names, not the directory the
    /// file sits in. After a `spyc -r` elsewhere the root is the restored
    /// project, and the file hasn't moved.
    #[test]
    fn the_trusted_root_is_the_one_the_context_names() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let state = dir.join("state");
        let restored = dir.join("restored");
        let sub = restored.join("sub");
        std::fs::create_dir_all(&state).unwrap();
        std::fs::create_dir_all(&sub).unwrap();
        let ctx = state.join("ctx.json");
        std::fs::write(
            &ctx,
            json!({ "root": restored.display().to_string() }).to_string(),
        )
        .unwrap();

        assert_eq!(
            effective_root(&json!({ "root": sub.display().to_string() }), &ctx).unwrap(),
            sub
        );
        let err =
            effective_root(&json!({ "root": state.display().to_string() }), &ctx).unwrap_err();
        assert!(
            err.contains("outside this spyc session's roots"),
            "got {err}"
        );
    }

    #[test]
    fn effective_root_prefers_explicit_root_else_search_root() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_path_buf();
        let ctx = dir.join("ctx.json");
        std::fs::write(
            &ctx,
            json!({ "cwd": dir.display().to_string() }).to_string(),
        )
        .unwrap();

        // No `root` arg → the focused column's search_root (here, cwd).
        assert_eq!(effective_root(&json!({}), &ctx).unwrap(), dir);

        // Explicit existing dir → that dir (the agent's own worktree).
        let sub = dir.join("sub");
        std::fs::create_dir(&sub).unwrap();
        assert_eq!(
            effective_root(&json!({ "root": sub.display().to_string() }), &ctx).unwrap(),
            sub
        );

        // Explicit non-directory → a clear error, not a silent fallback.
        let bogus = dir.join("nope");
        let err =
            effective_root(&json!({ "root": bogus.display().to_string() }), &ctx).unwrap_err();
        assert!(err.contains("not a directory"), "got {err}");
    }

    /// With the user on another host a read names its own root: it doesn't fall
    /// back to a folder here the user isn't looking at.
    #[test]
    fn effective_root_is_the_callers_to_name_while_the_user_is_on_a_host() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().display().to_string();
        let ctx = tmp.path().join("ctx.json");
        let shown = json!({ "project_home": dir, "on_another_host": "box:/srv" });
        std::fs::write(&ctx, shown.to_string()).unwrap();
        let err = effective_root(&json!({}), &ctx).unwrap_err();
        assert!(err.contains("box:/srv") && err.contains("`root`"), "{err}");
        let own = effective_root(&json!({ "root": dir }), &ctx).unwrap();
        assert_eq!(own, tmp.path());
    }

    #[test]
    fn effective_root_rejects_an_override_outside_the_session_roots() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_path_buf();
        let ctx = dir.join("ctx.json");
        std::fs::write(
            &ctx,
            json!({ "cwd": dir.display().to_string() }).to_string(),
        )
        .unwrap();

        // `/` is the whole point of the finding: it made get_file_content's
        // canonicalize + starts_with check decorative.
        let err = effective_root(&json!({ "root": "/" }), &ctx).unwrap_err();
        assert!(
            err.contains("outside this spyc session's roots"),
            "got {err}"
        );
        // The error names the allowed set so the agent can self-correct
        // instead of silently falling back to unscoped shell tools.
        assert!(err.contains(&dir.display().to_string()), "got {err}");

        // A real directory that simply isn't ours is refused the same way.
        let elsewhere = tempfile::tempdir().unwrap();
        let err = effective_root(
            &json!({ "root": elsewhere.path().display().to_string() }),
            &ctx,
        )
        .unwrap_err();
        assert!(
            err.contains("outside this spyc session's roots"),
            "got {err}"
        );
    }

    #[test]
    fn allowed_root_survives_the_user_browsing_elsewhere() {
        // The cursor-independence invariant (ROADMAP decisions log): the
        // agent's own working root must stay reachable when the focused
        // column wanders. Anchoring validation on search_root alone would
        // reject the agent mid-task, and a rejected call sends it to
        // unscoped `Bash rg` — bypass, not safety.
        let tmp = tempfile::tempdir().unwrap();
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let agent_dir = dir.join("agent-worktree");
        std::fs::create_dir(&agent_dir).unwrap();
        let far_away = tempfile::tempdir().unwrap();

        // The context names `dir` as the trusted root, but every
        // cursor-tracking field points at an unrelated project.
        let ctx = dir.join("ctx.json");
        std::fs::write(
            &ctx,
            json!({
                "root": dir.display().to_string(),
                "cwd": far_away.path().display().to_string(),
                "project_home": far_away.path().display().to_string(),
                "search_root": far_away.path().display().to_string(),
            })
            .to_string(),
        )
        .unwrap();

        // Still accepted: it's inside the trusted root, which doesn't move.
        assert_eq!(
            effective_root(&json!({ "root": agent_dir.display().to_string() }), &ctx).unwrap(),
            agent_dir
        );
    }

    #[test]
    fn allowed_root_accepts_a_symlinked_path_to_the_same_place() {
        // Worktrees are commonly reached through a symlink (/tmp on macOS is
        // itself one). A literal compare would false-reject and push the agent
        // to the shell.
        let tmp = tempfile::tempdir().unwrap();
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let real = dir.join("real");
        std::fs::create_dir(&real).unwrap();
        let ctx = dir.join("ctx.json");
        std::fs::write(
            &ctx,
            json!({ "cwd": dir.display().to_string() }).to_string(),
        )
        .unwrap();

        let link = dir.join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();

        assert!(
            effective_root(&json!({ "root": link.display().to_string() }), &ctx).is_ok(),
            "a symlink to an allowed root must not be rejected"
        );
    }

    #[test]
    fn git_diff_shows_worktree_and_staged_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = std::fs::canonicalize(tmp.path()).unwrap().join("repo");
        std::fs::create_dir(&repo).unwrap();
        run_git(&repo, &["init", "-q", "--initial-branch=main"]);
        std::fs::write(repo.join("a.txt"), "one\ntwo\nthree\n").unwrap();
        run_git(&repo, &["add", "."]);
        run_git(&repo, &["commit", "-q", "-m", "first"]);
        // Unstaged modification + an untracked file.
        std::fs::write(repo.join("a.txt"), "one\nTWO\nthree\n").unwrap();
        std::fs::write(repo.join("new.txt"), "fresh\n").unwrap();

        let diff = diff_text(&repo, DiffMode::HeadToWorktree, &[]);
        assert!(
            diff.contains("diff --git a/a.txt b/a.txt"),
            "header:\n{diff}"
        );
        assert!(diff.contains("-two"), "removed line:\n{diff}");
        assert!(diff.contains("+TWO"), "added line:\n{diff}");
        // An untracked file comes through as an all-addition.
        assert!(
            diff.contains("diff --git a/new.txt b/new.txt") && diff.contains("+fresh"),
            "untracked addition:\n{diff}"
        );

        // `paths` restricts the diff.
        let only_a = diff_text(&repo, DiffMode::HeadToWorktree, &["a.txt".to_string()]);
        assert!(
            only_a.contains("a.txt") && !only_a.contains("new.txt"),
            "path filter:\n{only_a}"
        );

        // Cached is the staged-vs-HEAD view: nothing staged yet → empty.
        assert_eq!(
            diff_text(&repo, DiffMode::Cached, &[]),
            "",
            "nothing staged"
        );
        run_git(&repo, &["add", "a.txt"]);
        let staged = diff_text(&repo, DiffMode::Cached, &[]);
        assert!(
            staged.contains("a.txt") && staged.contains("+TWO"),
            "staged view:\n{staged}"
        );

        // Unstaged (index↔worktree) after staging a.txt: it now matches the
        // index, so plain `git diff` shows nothing for it — only the still-
        // untracked new.txt remains.
        let unstaged = diff_text(&repo, DiffMode::Unstaged, &[]);
        assert!(
            !unstaged.contains("a.txt") && unstaged.contains("new.txt"),
            "unstaged view should drop the now-staged a.txt:\n{unstaged}"
        );
    }

    #[test]
    fn unified_serializer_renders_each_status() {
        use crate::git::model::{DiffLine, FileDiff};
        let model = DiffModel {
            files: vec![
                FileDiff {
                    old_path: None,
                    new_path: Some("added.rs".into()),
                    status: FileStatus::Added,
                    kind: DiffKind::Text(vec![Hunk {
                        old_start: 0,
                        old_lines: 0,
                        new_start: 1,
                        new_lines: 1,
                        lines: vec![DiffLine {
                            origin: LineOrigin::Add,
                            text: "hello".into(),
                            no_newline: false,
                        }],
                    }]),
                    lang_hint: "rs".into(),
                },
                FileDiff {
                    old_path: Some("gone.txt".into()),
                    new_path: None,
                    status: FileStatus::Deleted,
                    kind: DiffKind::Text(vec![Hunk {
                        old_start: 1,
                        old_lines: 1,
                        new_start: 0,
                        new_lines: 0,
                        lines: vec![DiffLine {
                            origin: LineOrigin::Remove,
                            text: "bye".into(),
                            no_newline: false,
                        }],
                    }]),
                    lang_hint: String::new(),
                },
                // Pure rename (no content change) → rename headers only, no ---/+++.
                FileDiff {
                    old_path: Some("old.rs".into()),
                    new_path: Some("new.rs".into()),
                    status: FileStatus::Renamed { similarity: 95 },
                    kind: DiffKind::Text(vec![]),
                    lang_hint: "rs".into(),
                },
                FileDiff {
                    old_path: Some("img.png".into()),
                    new_path: Some("img.png".into()),
                    status: FileStatus::Modified,
                    kind: DiffKind::Binary,
                    lang_hint: "png".into(),
                },
            ],
            truncated: false,
        };
        let out = diff_model_to_unified(&model);
        // Addition: /dev/null old side, `@@ -0,0 +1 @@` (count-1 omitted on the new side).
        assert!(out.contains("diff --git a/added.rs b/added.rs"), "{out}");
        assert!(out.contains("--- /dev/null"), "{out}");
        assert!(out.contains("+++ b/added.rs"), "{out}");
        assert!(out.contains("@@ -0,0 +1 @@"), "{out}");
        assert!(out.contains("+hello"), "{out}");
        // Deletion: /dev/null new side.
        assert!(out.contains("--- a/gone.txt"), "{out}");
        assert!(out.contains("+++ /dev/null"), "{out}");
        assert!(out.contains("-bye"), "{out}");
        // Pure rename: headers only, no file-content markers.
        assert!(out.contains("rename from old.rs"), "{out}");
        assert!(out.contains("rename to new.rs"), "{out}");
        assert!(out.contains("similarity index 95%"), "{out}");
        // Binary marker.
        assert!(
            out.contains("Binary files a/img.png and b/img.png differ"),
            "{out}"
        );
    }
}

// ── Framing helpers ─────────────────────────────────────────────
