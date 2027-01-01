//! Off-thread MCP worktree mutations (`create` / `remove` / `clean_worktree`).
//!
//! These three MCP commands do heavy filesystem IO — a `gix` worktree checkout
//! (create) or a recursive copy + `remove_dir_all` (clean) — that would stall
//! the event loop if run inline, and they're reachable by an external MCP
//! client. So the production drain (`drain_mcp_pending`) splits them:
//!   1. **Validation stays on the loop** (`plan_worktree_job`): cheap, reads
//!      `App` state — the empty-branch / missing-path checks and the
//!      occupied-column guard (`resolve_worktree_arg`). A failure replies
//!      immediately.
//!   2. **The heavy IO runs on a detached worker** (`spawn_worktree_job` →
//!      `run_worktree_job`): no `App` access, just the `git`/graveyard infra.
//!   3. **The main loop re-couples** (`apply_worktree_outcomes`, pre-recv scan):
//!      it runs `refresh_listing` + `write_context` and sends the MCP reply only
//!      once the columns have settled: `b` open, or one left in a removed tree
//!      home. That preserves the single-connection read-after-write the client
//!      relies on (`get_spyc_context` right after a mutation sees fresh state).
//!
//! The answers to `W n` and `W d` ([`WorktreeAnswer`]) run on this worker too,
//! every look at the repository included, since its disk may never answer
//! (#60). Their `WorktreeCompletion` moves the focused column as they land,
//! instead of an MCP reply. The synchronous
//! `App::execute_mcp_command` path (direct callers / tests) and this async path
//! share `plan_worktree_job` + `run_worktree_job` + `after_worktree_mutation`,
//! so the IO logic can't diverge — only the completion (`WorktreeCompletion`)
//! differs. Shape mirrors `preview_ops` / `mermaid_ops`: a landing
//! (`runtime.worktree_results`) drained on a `Message::Wake(Wake::WorktreeJob)` wake.

use std::sync::mpsc::Sender;

use crate::mcp_cmd::{McpCommand, McpResponse};

use super::navigate::{Asked, Reread};
use super::state::folder::{Seek, Want};
use super::{App, Wake};

/// A fully-resolved worktree mutation, ready for the worker (absolute paths,
/// validated). Built by [`App::plan_worktree_job`] on the main loop.
pub enum WorktreeJob {
    /// `create_worktree`: add a worktree for `branch`, discovering the repo from
    /// the first of `anchors` inside one ([`App::create_anchors`]). Never empty.
    Create {
        anchors: Vec<std::path::PathBuf>,
        branch: String,
        /// Start point for a NEW branch: the caller's, else (`None`) the default
        /// branch of the repo it lands in, resolved on the worker (POLA: not the
        /// focused column's HEAD), else HEAD in `add`.
        base: Option<String>,
        /// PROJECT_HOME, whose default branch comes before that of the repo the
        /// worktree lands in when no `base` is given.
        home: Option<std::path::PathBuf>,
        /// Also open the new worktree in column `b` (create→work in one call).
        open: bool,
    },
    /// `remove_worktree`: safe-by-default teardown of `target` — archive
    /// untracked + uncommitted content to the graveyard, force-remove, delete
    /// the branch iff merged. `anchor` is a dir inside the repo (the project's,
    /// as for `Create`), which is how a partially-removed `target` with no
    /// `.git` left is still found.
    Remove {
        target: std::path::PathBuf,
        anchor: std::path::PathBuf,
    },
    /// `clean_worktree`: an alias of `Remove` (kept for the MCP tool name).
    Clean {
        target: std::path::PathBuf,
        anchor: std::path::PathBuf,
    },
    /// `W d`: remove the tree unless it has uncommitted or untracked files. Its
    /// branch stays.
    RemoveClean(std::path::PathBuf),
}

/// What the user answered a worktree prompt.
#[derive(Debug)]
pub enum WorktreeAnswer {
    /// `W n`: a worktree for `branch`, in the repository around `dir`, from the
    /// default branch of `home` (PROJECT_HOME) if it has one, never from the
    /// HEAD of the column.
    New {
        dir: std::path::PathBuf,
        branch: String,
        home: Option<std::path::PathBuf>,
    },
    /// `W d`: the tree its question named.
    Remove(std::path::PathBuf),
}

/// The outcome of running a [`WorktreeJob`] — the MCP reply, the (success-only)
/// status flash, and whether the filesystem was mutated (so the apply step
/// knows to refresh). No `App` reference: built off-thread.
pub struct WorktreeJobResult {
    pub response: McpResponse,
    /// Footer/status flash to surface on success (`None` on error).
    pub flash: Option<String>,
    /// Whether the worktree was actually created/removed — gates the
    /// `refresh_listing` + `write_context` re-apply.
    pub mutated: bool,
    /// `Some(path)` when `create_worktree` was asked to also open it — the
    /// main-thread reconcile opens column `b` there. Off-main here (no `App`).
    pub open_path: Option<std::path::PathBuf>,
    /// The tree a removal took away, by the path a column in it was at.
    pub removed: Option<std::path::PathBuf>,
    /// Where `W d` leaves the column that was in `removed`.
    pub leave_for: Option<std::path::PathBuf>,
    /// `Some(path)` on any `Create` success — the new worktree. The interactive
    /// `W n` completion chdirs the focused column here (the MCP completion
    /// ignores it and uses `open_path` / the response JSON).
    pub created_path: Option<std::path::PathBuf>,
}

/// What to do on the loop once a [`WorktreeJob`] lands: answer the MCP client,
/// or (interactive `W n`) chdir the focused column into the new worktree.
#[derive(Clone)]
pub enum WorktreeCompletion {
    /// Reply to the MCP client after the loop re-applies listing/context.
    Mcp(Sender<McpResponse>),
    /// Interactive `W n`: chdir the focused column into the created worktree
    /// (+ flash + reconcile harpoon), instead of an MCP reply.
    InteractiveCreate,
    /// `W d`: take the focused column out of the removed tree, if it is still
    /// there.
    InteractiveRemove,
}

/// A landed worker result plus its completion (MCP reply or interactive chdir),
/// applied once the main loop has re-coupled.
pub struct WorktreeOutcome {
    pub result: WorktreeJobResult,
    pub completion: WorktreeCompletion,
    /// The project the job was started for: opening `b` or entering the new
    /// tree lands only there.
    pub project: super::state::ProjectId,
    /// The tab whose MCP call started it, which its flash is noted as.
    pub origin: Option<super::state::Origin>,
}

const fn err_result(message: String) -> WorktreeJobResult {
    WorktreeJobResult {
        response: McpResponse::Error { message },
        flash: None,
        mutated: false,
        open_path: None,
        removed: None,
        leave_for: None,
        created_path: None,
    }
}

/// Run the heavy IO for one worktree job and build its MCP reply. Pure infra
/// (no `App`): callable on the loop (`run_worktree_job_sync`) or off it
/// (`spawn_worktree_job`'s worker).
pub fn run_worktree_job(job: WorktreeJob) -> WorktreeJobResult {
    match job {
        WorktreeJob::Create {
            anchors,
            branch,
            base,
            home,
            open,
        } => {
            let anchor = create_anchor(&anchors);
            // A default branch with no local copy here, as `origin/HEAD` can
            // name, leaves the start to HEAD; the caller's own base is
            // `create`'s to refuse.
            let base = base.or_else(|| {
                (home.as_deref())
                    .and_then(crate::git::branch::default_base)
                    .or_else(|| {
                        crate::git::branch::default_base(&super::state::find_repo_root(anchor)?)
                    })
                    // In full: a tag can have the same short name.
                    .map(|default| format!("refs/heads/{default}"))
                    .filter(|default| crate::git::worktree::names_a_commit(anchor, default))
            });
            match crate::git::worktree::create(anchor, &branch, base.as_deref()) {
                Ok(crate::git::worktree::Created { path, commit }) => {
                    let json = serde_json::json!({
                        "branch": branch,
                        "path": path.display().to_string(),
                        "commit": commit,
                    });
                    WorktreeJobResult {
                        response: McpResponse::Ok {
                            message: serde_json::to_string_pretty(&json).unwrap_or_default(),
                        },
                        flash: Some(format!(
                            "[mcp] created worktree {} ({branch})",
                            path.display()
                        )),
                        mutated: true,
                        // The main-thread reconcile opens `b` here (off-main can't).
                        open_path: open.then(|| path.clone()),
                        removed: None,
                        leave_for: None,
                        created_path: Some(path),
                    }
                }
                Err(e) => err_result(format!("worktree add: {e}")),
            }
        }
        // `clean` is folded into `remove`: both archive untracked + uncommitted
        // content to the graveyard, force-remove the tree, and delete the branch
        // iff merged (safe-by-default).
        WorktreeJob::Remove { target, anchor } | WorktreeJob::Clean { target, anchor } => {
            let tree = std::fs::canonicalize(&target).unwrap_or_else(|_| target.clone());
            match crate::app::worktree_clean::safe_remove_worktree(&target, Some(&anchor)) {
                Ok(report) => {
                    let message = safe_remove_message(&target, &report);
                    WorktreeJobResult {
                        flash: Some(format!("[mcp] {message}")),
                        response: McpResponse::Ok { message },
                        mutated: true,
                        open_path: None,
                        removed: Some(tree),
                        leave_for: None,
                        created_path: None,
                    }
                }
                Err(e) => err_result(format!("worktree remove: {e}")),
            }
        }
        WorktreeJob::RemoveClean(tree) => remove_clean(tree),
    }
}

/// Remove `tree` for `W d`, whose column goes to the repository's main
/// checkout, or with none to the folder that held the tree.
fn remove_clean(tree: std::path::PathBuf) -> WorktreeJobResult {
    let leave_for = crate::git::worktree::main_checkout(&tree)
        .or_else(|| tree.parent().map(std::path::Path::to_path_buf));
    let removal = match crate::git::worktree::remove(&tree) {
        Ok(removal) => removal,
        Err(e) => return err_result(format!("worktree remove: {e:#}")),
    };
    let left = if removal.leftovers.is_empty() {
        String::new()
    } else {
        let left = crate::git::worktree::show_paths(&removal.leftovers);
        format!(" (not all of it could be deleted: {left} is left)")
    };
    let message = format!("removed worktree: {}{left}", tree.display());
    WorktreeJobResult {
        response: McpResponse::Ok {
            message: message.clone(),
        },
        flash: Some(message),
        mutated: true,
        open_path: None,
        removed: Some(tree),
        leave_for,
        created_path: None,
    }
}

/// The first of `anchors` inside a repo `worktree::create` can open, else the
/// first, whose discovery error is then the one the caller sees. A `.git` that
/// isn't a repo (a stub holding only `info/exclude`) doesn't count, as it
/// doesn't for `list_worktrees` (#890). Opens each anchor's repo, so it runs
/// on the worker rather than in `plan_worktree_job`.
fn create_anchor(anchors: &[std::path::PathBuf]) -> &std::path::Path {
    anchors
        .iter()
        .find(|dir| crate::git::worktree::in_repo(dir))
        .or_else(|| anchors.first())
        // Invariant: `create_anchors` always starts with the project's anchor.
        .expect("create_worktree has at least one anchor")
}

/// Build the human/agent-facing message for a safe-remove outcome: what was
/// archived, and whether the branch was deleted (merged) or kept (unmerged).
fn safe_remove_message(
    target: &std::path::Path,
    report: &crate::app::worktree_clean::SafeRemoveReport,
) -> String {
    let mut parts = vec![if report.resumed {
        format!(
            "finished removing worktree {} (an earlier removal had failed partway)",
            target.display()
        )
    } else {
        format!("removed worktree {}", target.display())
    }];
    if !report.leftovers.is_empty() {
        parts.push(format!(
            "not all of it could be deleted, as when a program still writes there: {} is left",
            crate::git::worktree::show_paths(&report.leftovers)
        ));
    }
    if let Some(label) = &report.label {
        parts.push(format!(
            "archived {} uncommitted/untracked entr{} to the graveyard as '{label}'",
            report.archived,
            if report.archived == 1 { "y" } else { "ies" }
        ));
    }
    match (
        &report.branch,
        report.branch_deleted,
        report.kept_unmerged_ahead,
    ) {
        (Some(b), true, _) => parts.push(format!("deleted merged branch '{b}'")),
        (Some(b), false, Some(ahead)) => parts.push(format!(
            "kept branch '{b}' ({ahead} commit{} not in base)",
            if ahead == 1 { "" } else { "s" }
        )),
        (Some(b), false, _) => parts.push(format!("kept branch '{b}'")),
        (None, _, _) => parts.push("detached HEAD (no branch)".to_string()),
    }
    parts.join("; ")
}

impl App {
    /// Classify + validate an MCP command as a heavy worktree job. `None` for
    /// any non-worktree command (the caller falls back to `execute_mcp_command`
    /// / `OpenWorktree`, which stay synchronous). `Some(Ok(job))` once validated
    /// (branch present / path resolved / occupied-column guard passed),
    /// `Some(Err(resp))` on a validation failure that should reply immediately.
    /// Pure read of `App` state — safe to run on the loop before off-threading.
    pub(crate) fn plan_worktree_job(
        &self,
        cmd: &McpCommand,
    ) -> Option<Result<WorktreeJob, McpResponse>> {
        Some(match cmd {
            McpCommand::CreateWorktree {
                branch,
                base,
                open,
                pane_id,
                cwd,
            } => {
                let branch = branch.trim();
                if branch.is_empty() {
                    Err(McpResponse::Error {
                        message: "missing required parameter: branch".into(),
                    })
                } else {
                    Ok(WorktreeJob::Create {
                        anchors: self.create_anchors(pane_id.as_deref(), cwd.as_deref()),
                        branch: branch.to_string(),
                        base: base.clone(),
                        home: None,
                        open: *open,
                    })
                }
            }
            McpCommand::RemoveWorktree { path } => match self.resolve_worktree_arg(path) {
                Ok(target) => Ok(WorktreeJob::Remove {
                    target,
                    anchor: self.state.active_project().anchor().to_path_buf(),
                }),
                Err(message) => Err(McpResponse::Error { message }),
            },
            McpCommand::CleanWorktree { path } => match self.resolve_worktree_arg(path) {
                Ok(target) => Ok(WorktreeJob::Clean {
                    target,
                    anchor: self.state.active_project().anchor().to_path_buf(),
                }),
                Err(message) => Err(McpResponse::Error { message }),
            },
            _ => return None,
        })
    }

    /// Where `create_worktree` looks for its repo, in order: the calling
    /// agent's project, at PROJECT_HOME else the start dir a project with no
    /// home is anchored at ([`Project::anchor`]); then, for a project outside
    /// any repo, the agent's own pane, then the cwd its proxy named at
    /// `initialize`, the fallback `list_worktrees` takes too. Never the
    /// directory the user is browsing, which could be anything on their system
    /// (`W n`, the user's own key, is the one that uses it). The worker takes
    /// the first that is inside a repo. Cached reads only: this runs on the
    /// loop.
    ///
    /// [`Project::anchor`]: crate::app::state::Project::anchor
    fn create_anchors(
        &self,
        pane_id: Option<&str>,
        cwd: Option<&std::path::Path>,
    ) -> Vec<std::path::PathBuf> {
        let pane_cwd = pane_id.and_then(|id| {
            let tabs = self.runtime.project().pane_tabs.as_ref()?;
            let tab = tabs.tabs().iter().find(|t| t.info.id == id)?;
            // A tab on another host is in no directory of this machine.
            tab.info.far.is_none().then(|| tab.live_cwd())
        });
        std::iter::once(self.state.active_project().anchor().to_path_buf())
            .chain(pane_cwd)
            .chain(cwd.map(std::path::Path::to_path_buf))
            .collect()
    }

    /// Run a validated worktree job synchronously on the loop (the direct /
    /// test path). The production drain uses `spawn_worktree_job` instead.
    pub(crate) fn run_worktree_job_sync(&mut self, job: WorktreeJob) -> McpResponse {
        let WorktreeJobResult {
            response,
            flash,
            mutated,
            open_path,
            removed,
            leave_for: _,
            created_path: _,
        } = run_worktree_job(job);
        if mutated {
            if let Some(tree) = &removed {
                self.drop_claims_in(tree);
            }
            self.after_worktree_mutation(flash, open_path);
        }
        response
    }

    /// Hand a validated worktree job to a detached worker. The worker does the
    /// heavy IO, lands the result + the MCP reply channel in
    /// `runtime.worktree_results`, and wakes the loop; `apply_worktree_outcomes`
    /// re-applies + answers the client.
    pub(crate) fn spawn_worktree_job(&self, job: WorktreeJob, completion: WorktreeCompletion) {
        let results = self
            .runtime
            .worktree_results
            .sender(self.runtime.pane_wake_tx.clone(), Wake::WorktreeJob);
        // Both callers spawn in the same pass as the key or MCP command that
        // asked, and an MCP command is served inside its caller's project
        // (`in_project`), so the active project is the one that asked.
        let project = self.state.active;
        let origin = self.state.events.source.clone();
        let cooking = self.start_file_work(match &job {
            WorktreeJob::Create { branch, .. } => {
                let branch = spyc_jar::clean::shown_name(branch);
                format!("the creation of worktree {branch}")
            }
            WorktreeJob::Remove { target, .. }
            | WorktreeJob::Clean { target, .. }
            | WorktreeJob::RemoveClean(target) => {
                format!("the removal of worktree {}", self.named_dest(target))
            }
        });
        let (asked, from) = (completion.clone(), origin.clone());
        super::landing::spawn_worker(
            results,
            move || {
                let _cooking = cooking;
                WorktreeOutcome {
                    result: run_worktree_job(job),
                    completion,
                    project,
                    origin,
                }
            },
            move |why| WorktreeOutcome {
                result: err_result(format!("worktree: {why}")),
                completion: asked,
                project,
                origin: from,
            },
        );
    }

    /// Carry out the answer to a worktree prompt.
    pub(super) fn spawn_worktree_answer(&self, answer: WorktreeAnswer) {
        let (job, completion) = match answer {
            WorktreeAnswer::New { dir, branch, home } => (
                WorktreeJob::Create {
                    anchors: vec![dir],
                    branch,
                    base: None,
                    home,
                    open: false,
                },
                WorktreeCompletion::InteractiveCreate,
            ),
            WorktreeAnswer::Remove(tree) => (
                WorktreeJob::RemoveClean(tree),
                WorktreeCompletion::InteractiveRemove,
            ),
        };
        self.spawn_worktree_job(job, completion);
    }

    /// Pre-recv drain: for each landed worker outcome, re-apply the
    /// listing/context update on the loop (success only) and THEN reply to the
    /// MCP client — preserving read-after-write. Returns whether a redraw is
    /// needed.
    pub(crate) fn apply_worktree_outcomes(&mut self) -> bool {
        let outcomes = self.runtime.worktree_results.drain();
        if outcomes.is_empty() {
            return false;
        }
        for WorktreeOutcome {
            result,
            completion,
            project,
            origin,
        } in outcomes
        {
            let WorktreeJobResult {
                response,
                flash,
                mutated,
                open_path,
                removed,
                leave_for,
                created_path,
            } = result;
            let still_active = project == self.state.active;
            // The registry is spyc's, whichever project asked.
            if let Some(tree) = removed.as_ref().filter(|_| mutated) {
                self.drop_claims_in(tree);
            }
            match completion {
                WorktreeCompletion::Mcp(reply) => {
                    // The client may have timed out (5 s) and dropped its
                    // receiver — a failed send is fine; the refresh/context
                    // update already happened.
                    if mutated {
                        self.noting_from(origin, |app| {
                            let answer = (response, reply);
                            app.land_worktree_mutation(project, flash, open_path, removed, answer);
                        });
                    } else {
                        let _ = reply.send(response);
                    }
                }
                WorktreeCompletion::InteractiveCreate => {
                    // Mirror the former synchronous `W n` completion, now that the
                    // checkout ran off-thread: open the new tree in the focused
                    // column, or surface the
                    // add error. Harpoon reconciles either way (as the inline
                    // handler did).
                    match created_path {
                        Some(path) => {
                            self.state
                                .flash_info(format!("created worktree: {}", path.display()));
                            if still_active {
                                self.open_folder(Want::new(path, Seek::Folder, "chdir"));
                            }
                        }
                        None => {
                            if let McpResponse::Error { message } = response {
                                self.state.flash_error(message);
                            }
                        }
                    }
                    self.reconcile_harpoon();
                }
                WorktreeCompletion::InteractiveRemove => {
                    match (response, removed) {
                        (McpResponse::Ok { message }, Some(tree)) => {
                            self.state.flash_info(message);
                            if still_active && let Some(to) = leave_for {
                                self.leave_removed_tree(&tree, to);
                            }
                        }
                        (McpResponse::Error { message }, _) => self.state.flash_error(message),
                        (McpResponse::Ok { .. }, None) => {}
                    }
                    self.reconcile_harpoon();
                }
            }
        }
        true
    }

    /// Take the focused column out of the removed `tree` to the folder `to`,
    /// unless the user has gone, or is going, elsewhere since asking for its
    /// removal. PROJECT_HOME stays: it anchors the project, not a worktree.
    fn leave_removed_tree(&mut self, tree: &std::path::Path, to: std::path::PathBuf) {
        let col = self.state.cur();
        if !col.is_leaving() && col.listing.dir.starts_with(tree) {
            self.open_folder(Want::new(to, Seek::Folder, "chdir"));
        }
    }

    /// An agent's worktree job, landed (#99). What it asked for happens in its
    /// own project (`b` opened, columns left in a removed tree sent home, the
    /// context rewritten), whichever project the user is in. The user's
    /// project, if that's another, gets the same reset and rewrite, since a
    /// removed tree can sit under either. A job whose project has since closed
    /// opens nothing.
    ///
    /// The agent gets its `answer` once `b` has opened, if it is to, or the
    /// columns left in the tree `removed` are home.
    fn land_worktree_mutation(
        &mut self,
        project: super::state::ProjectId,
        flash: Option<String>,
        open_path: Option<std::path::PathBuf>,
        removed: Option<std::path::PathBuf>,
        (response, reply): (McpResponse, Sender<McpResponse>),
    ) {
        let theirs = self.state.has_project(project);
        let open_path = open_path.filter(|_| theirs);
        let land = |app: &mut Self| {
            if app.after_worktree_mutation(flash, open_path) {
                app.answer_once_open(Asked::Worktree(response), reply);
            } else if let Some(tree) = removed {
                app.answer_once_home(tree, response, reply);
            } else {
                let _ = reply.send(response);
            }
        };
        if theirs && project != self.state.active {
            self.in_project(project, land);
            self.after_worktree_mutation(None, None);
        } else {
            land(self);
        }
    }

    /// Shared post-mutation step: optionally open the freshly-created worktree
    /// in column `b` (`create_worktree open=true`), surface the status flash,
    /// have the focused listing read again (the worktree lives in a sibling dir,
    /// so usually a no-op), and rewrite the context file synchronously (the client
    /// commonly reads it right after). Whether `b` is opening.
    fn after_worktree_mutation(
        &mut self,
        mut flash: Option<String>,
        open_path: Option<std::path::PathBuf>,
    ) -> bool {
        let opens = open_path.is_some_and(|path| {
            let created = flash.take().unwrap_or_default();
            self.open_made_worktree(path, &created)
        });
        if let Some(message) = flash {
            self.state.flash_info(message);
        }
        let side = self.state.focused_side();
        let dir = self.state.cur().listing.dir.clone();
        if self.state.mounts.contains(&dir) {
            // Listed from its index, with no read of a disk.
            self.state.refresh_listing();
        } else {
            // A column left in a removed tree is looked for, too.
            self.state.check_columns();
            if !self.state.cur().unread && !self.state.mounts.is_reading_again(&dir) {
                self.reread(side, Reread::Always);
            }
        }
        self.write_context();
        opens
    }
}
