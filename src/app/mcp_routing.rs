//! Which project an MCP call acts on (#99, `docs/archive/PROJECTS_PLAN.md` §2).
//!
//! A connection is bound to a project at its `initialize`: the project of the
//! tab its proxy named, else the one whose root holds its cwd, else the active
//! one. Each request carries that project, and the drain serves it inside
//! [`App::in_project`], so every handle (`cur()`, `runtime.project()`,
//! `view.project()`) resolves to the caller's project and the handlers never
//! ask which project they are in. An agent in a project the user isn't looking
//! at reads and moves its own, never the user's view.

use std::path::Path;
use std::sync::mpsc::Sender;

use serde_json::json;

use super::App;
use super::state::ProjectId;
use crate::mcp_cmd::{McpCommand, McpRequest, McpResponse};
use crate::pane::tabs::AsGiven;

impl App {
    /// Run `f` with `id` as the project every handle resolves to, then put the
    /// user's back. For a project other than the user's, `state.in_background`
    /// is set while `f` runs, and the flash the user was reading is kept: the
    /// MCP reply carries what happened. Callers resolve an open project first.
    pub(super) fn in_project<R>(&mut self, id: ProjectId, f: impl FnOnce(&mut Self) -> R) -> R {
        let users = self.state.active;
        if id == users {
            return f(self);
        }
        assert!(
            self.state.has_project(id),
            "in_project is handed an open project: its callers resolve one first"
        );
        let flash = self.state.flash.take();
        self.set_active(id);
        let background = std::mem::replace(&mut self.state.in_background, true);
        let out = f(self);
        self.state.in_background = background;
        self.set_active(users);
        self.state.flash = flash;
        out
    }

    /// Apply a worker's result in `origin`, the project that started the work:
    /// `f` runs as [`Self::in_project`] runs it, and a flash it raises in a
    /// project the user isn't in is shown to them named for that project —
    /// the user started the work, so its end is news. Nothing runs, and `None`
    /// returns, once `origin` has closed.
    pub(super) fn land_in<R>(
        &mut self,
        origin: ProjectId,
        f: impl FnOnce(&mut Self) -> R,
    ) -> Option<R> {
        if origin == self.state.active {
            return Some(f(self));
        }
        let label = self.state.project(origin)?.label();
        let mut raised = None;
        let out = self.in_project(origin, |app| {
            let out = f(app);
            raised = app.state.flash.take();
            out
        });
        if let Some(mut flash) = raised {
            if !self.flash_names_its_tab() {
                flash.text = format!("{label}: {}", flash.text);
            }
            self.state.flash = Some(flash);
        }
        Some(out)
    }

    /// Apply a worker's result for `origin` after it has closed. `f` runs in
    /// the user's project with `state.in_background` set, since what it does
    /// is for no project in view, and a flash it raises is named for `origin`
    /// as [`Self::land_in`] names one; the user's flash stays otherwise.
    pub(super) fn land_closed<R>(
        &mut self,
        origin: ProjectId,
        f: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let users = self.state.flash.take();
        self.state.in_background = true;
        let out = f(self);
        self.state.in_background = false;
        self.state.flash = match self.state.flash.take() {
            Some(mut flash) => {
                if let Some(label) = self.state.label_of(origin)
                    && !self.flash_names_its_tab()
                {
                    flash.text = format!("{label}: {}", flash.text);
                }
                Some(flash)
            }
            None => users,
        };
        out
    }

    /// Whether a flash raised now already leads with its tab's place, project
    /// and all ([`super::state::Origin::leads_flash`]).
    fn flash_names_its_tab(&self) -> bool {
        self.state
            .events
            .source
            .as_ref()
            .is_some_and(super::state::Origin::leads_flash)
    }

    /// Tell the user a result from `origin` was dropped because it would have
    /// acted on the project in view; `what` says which (`"pipe dropped"`).
    pub(super) fn drop_landing(&mut self, origin: ProjectId, what: &str) {
        if let Some(project) = self.state.project(origin) {
            let label = project.label();
            self.state.flash_error(format!("{label}: {what}"));
        }
    }

    /// The three records of which project is active, moved together.
    pub(super) fn set_active(&mut self, id: ProjectId) {
        self.state.active = id;
        self.runtime.active = id;
        self.view.active = id;
        self.settle_env();
    }

    /// Serve one MCP request in the project it acts on ([`Self::mcp_target`]).
    /// A request from a project that has since closed gets an error and is
    /// never served in the user's, and a call for the caller's own tab that
    /// names no tab is refused ([`names_no_tab`]).
    pub(super) fn route_mcp_request(&mut self, req: McpRequest) {
        let McpRequest {
            command,
            reply,
            project,
            pane_id,
            conn,
        } = req;
        if names_no_tab(&command) {
            let _ = reply.send(McpResponse::Error {
                message: NAMES_NO_TAB.into(),
            });
            return;
        }
        match self.mcp_target(&command, project) {
            Some(target) => self.in_project(target, |app| {
                let origin = app.asker_origin(pane_id.as_deref(), conn);
                app.noting_from(origin, |app| app.serve_mcp(command, reply));
            }),
            None => {
                let _ = reply.send(McpResponse::Error {
                    message: "the project this agent belongs to has closed".into(),
                });
            }
        }
    }

    /// The project `command` acts on, from a connection bound to `caller`:
    /// - a driving tool acts on the caller's project, else the active one, and
    ///   on none once the caller's has closed;
    /// - a report about a tab acts on the project holding that tab, else the
    ///   caller's, else the active one (a tab number, too, counts in that
    ///   project);
    /// - anything else is global, and is served from the active project.
    fn mcp_target(&self, command: &McpCommand, caller: Option<ProjectId>) -> Option<ProjectId> {
        let active = self.state.active;
        let open = caller.filter(|id| self.state.has_project(*id));
        let holding = |pane_id: &str| self.runtime.project_of_pane(pane_id);
        match command {
            McpCommand::NavigateTo { .. }
            | McpCommand::SetFilter { .. }
            | McpCommand::PickFiles { .. }
            | McpCommand::ClearPicks
            | McpCommand::OpenWorktree { .. }
            | McpCommand::CreateWorktree { .. }
            | McpCommand::RemoveWorktree { .. }
            | McpCommand::CleanWorktree { .. } => caller.map_or(Some(active), |_| open),
            McpCommand::ReportStatus { pane_id, .. }
            | McpCommand::RegisterScope { pane_id, .. }
            | McpCommand::WaitForScopeClear { pane_id, .. } => Some(
                pane_id
                    .as_deref()
                    .and_then(holding)
                    .or(open)
                    .unwrap_or(active),
            ),
            McpCommand::Statusline { pane_id, .. } => Some(holding(pane_id).unwrap_or(active)),
            _ => Some(active),
        }
    }

    /// One request, in whichever project [`Self::in_project`] made active.
    /// `wait_for_scope_clear` blocks: it doesn't reply inline — the loop parks
    /// its reply sender (or answers at once if already clear) and
    /// `settle_scope_waiters` fires it later. Heavy worktree ops
    /// (create/remove/clean) run off the loop: validate synchronously (cheap,
    /// reads App state incl. the occupied guard), then hand the gix/copy IO to
    /// a worker that replies once the main loop has re-applied refresh+context.
    /// Everything else is served synchronously, replying inline.
    fn serve_mcp(&mut self, command: McpCommand, reply: Sender<McpResponse>) {
        if let Some(refused) = self.mcp_refused_mid_handover(&command) {
            let _ = reply.send(refused);
        } else if let McpCommand::WaitForScopeClear {
            pane_id,
            pane,
            paths,
            timeout_ms,
        } = command
        {
            self.handle_scope_wait(pane_id, pane, paths, timeout_ms, reply);
        } else if let Some(planned) = self.plan_worktree_job(&command) {
            match planned {
                Ok(job) => {
                    self.spawn_worktree_job(
                        job,
                        super::worktree_ops::WorktreeCompletion::Mcp(reply),
                    );
                }
                Err(resp) => {
                    let _ = reply.send(resp);
                }
            }
        } else {
            let resp = self.execute_mcp_command(command);
            let _ = reply.send(resp);
        }
    }

    /// `list_scopes`: every claim, as JSON, an intent this spyc doesn't know
    /// as `unknown`.
    pub(super) fn mcp_list_scopes(&self) -> crate::mcp_cmd::McpResponse {
        let listed: Vec<serde_json::Value> = self
            .state
            .scope_registry
            .iter()
            .map(|claim| {
                let mut listed = serde_json::to_value(claim).unwrap_or_default();
                listed["intent"] = claim.intent.as_str().into();
                listed
            })
            .collect();
        let json = serde_json::to_string(&listed).unwrap_or_else(|_| "[]".to_string());
        crate::mcp_cmd::McpResponse::Ok { message: json }
    }

    /// `release_scope`: drop the claim `id`, whoever holds it.
    pub(super) fn mcp_release_scope(&mut self, id: u64) -> crate::mcp_cmd::McpResponse {
        let before = self.state.scope_registry.len();
        self.state.scope_registry.retain(|c| c.id != id);
        let dropped = before - self.state.scope_registry.len();
        crate::mcp_cmd::McpResponse::Ok {
            message: format!("released {dropped} claim(s) with id {id}"),
        }
    }

    /// `Bind` and `CallerContext`: what a connection's thread asks about the
    /// agent on the other end.
    pub(super) fn answer_binding(&mut self, command: McpCommand) -> McpResponse {
        match command {
            McpCommand::Bind { pane_id, cwd } => {
                self.bind_connection(pane_id.as_deref(), cwd.as_deref())
            }
            McpCommand::CallerContext { pane_id, project } => {
                self.caller_context(pane_id.as_deref(), project)
            }
            _ => unreachable!("answer_binding is handed only Bind and CallerContext"),
        }
    }

    fn bind_connection(&mut self, pane_id: Option<&str>, cwd: Option<&Path>) -> McpResponse {
        let pane_project = pane_id.and_then(|id| self.runtime.project_of_pane(id));
        let project = pane_project
            .or_else(|| cwd.and_then(|cwd| self.project_holding(cwd)))
            .unwrap_or(self.state.active);
        // The connection's reads answer from this file, so write it now: a
        // project the user isn't in has one, and a current one.
        let context_file = self.in_project(project, |app| {
            app.write_context();
            app.view.project().context_path.clone()
        });
        McpResponse::Ok {
            message: json!({
                "pane": pane_project.is_some(),
                "project": project.to_string(),
                "context_file": context_file,
                "remote": pane_id.and_then(|id| self.remote_of_pane(id, project)),
            })
            .to_string(),
        }
    }

    /// The open project whose root holds `cwd`, the nearest when roots nest. A
    /// root is a project's `start_dir`: the path its context file names and the
    /// sidecar lists, so binding agrees with discovery.
    fn project_holding(&self, cwd: &Path) -> Option<ProjectId> {
        let cwd = std::fs::canonicalize(cwd).ok()?;
        self.state
            .open_projects()
            .filter_map(|p| Some((std::fs::canonicalize(&p.start_dir).ok()?, p.id)))
            .filter(|(root, _)| cwd.starts_with(root))
            .max_by_key(|(root, _)| root.components().count())
            .map(|(_, id)| id)
    }

    fn caller_context(&self, pane_id: Option<&str>, project: ProjectId) -> McpResponse {
        let Some(p) = self.state.project(project) else {
            return McpResponse::Error {
                message: "the project this connection belongs to has closed".into(),
            };
        };
        let mut about = serde_json::Map::new();
        about.insert(
            "project".into(),
            json!({
                "id": project.to_string(),
                "label": p.label(),
                "home": p.home,
                "active": project == self.state.active,
            }),
        );
        if let Some(pane) = pane_id.and_then(|id| self.pane_context(id)) {
            about.insert("pane".into(), pane);
        }
        McpResponse::Ok {
            message: serde_json::Value::Object(about).to_string(),
        }
    }

    /// Where the tab with `pane_id` runs, in whichever project holds it: the
    /// tab's live cwd and that cwd's worktree root and branch, not the column
    /// the user is browsing. `None` when no live tab has the id.
    fn pane_context(&self, pane_id: &str) -> Option<serde_json::Value> {
        let (tab, entry) = self.runtime.tab_of_pane(pane_id)?;
        let label = entry.info.label.as_given(AsGiven::PaneContextAnswer);
        if let Some(jar) = entry.pane.remote_jar() {
            return Some(self.remote_pane_context((pane_id, tab, json!(&label)), entry, &jar.host));
        }
        let cwd = entry.live_cwd();
        let worktree_root = super::state::find_repo_root(&cwd);
        let git_branch = worktree_root
            .as_deref()
            .and_then(crate::git::discovery::head_branch);
        Some(json!({
            "id": pane_id,
            "tab": tab,
            "label": label,
            "cwd": cwd,
            "worktree_root": worktree_root,
            "git_branch": git_branch,
        }))
    }
}

impl App {
    /// The path map `[remote.hosts.<host>] map` gives in `project`'s config.
    fn remote_map(
        &self,
        project: ProjectId,
        host: &str,
    ) -> Option<&crate::config::remote_map::PathMap> {
        self.state.project(project)?.config.remote.maps.get(host)
    }

    /// A tab on another host's binding (#2182): its host, and its path map
    /// as pairs of a root there and a checkout here.
    fn remote_of_pane(&self, pane_id: &str, project: ProjectId) -> Option<serde_json::Value> {
        let (_, entry) = self.runtime.tab_of_pane(pane_id)?;
        let host = &entry.pane.remote_jar()?.host;
        let map: Vec<serde_json::Value> = self.remote_map(project, host).map_or_default(|m| {
            m.pairs()
                .iter()
                .map(|(there, here)| json!([there, here]))
                .collect()
        });
        Some(json!({"host": host, "map": map}))
    }

    /// A tab on another host's own context (#2182, owner ruling 63): its host
    /// and its cwd there, as its jar last said; that cwd's checkout here when
    /// the host's map has one, with its worktree root and branch; and a label
    /// saying the rest of the answer is this machine's.
    fn remote_pane_context(
        &self,
        (pane_id, tab, label): (&str, usize, serde_json::Value),
        entry: &crate::pane::tabs::TabEntry,
        host: &str,
    ) -> serde_json::Value {
        let cwd = entry.remote_facts().and_then(|f| f.cwd.clone());
        let local_cwd = self
            .runtime
            .project_of_pane(pane_id)
            .and_then(|project| self.remote_map(project, host))
            .zip(cwd.as_deref())
            .and_then(|(map, cwd)| map.to_local(cwd));
        let worktree_root = local_cwd.as_deref().and_then(super::state::find_repo_root);
        let git_branch = worktree_root
            .as_deref()
            .and_then(crate::git::discovery::head_branch);
        json!({
            "id": pane_id,
            "tab": tab,
            "label": label,
            "host": host,
            "cwd": cwd,
            "local_cwd": local_cwd,
            "worktree_root": worktree_root,
            "git_branch": git_branch,
            "local": format!(
                "this tab runs on {host}, and host and cwd are there; every other path in this \
                 answer, local_cwd, worktree_root and git_branch included, is this machine's (local)"
            ),
        })
    }
}

/// What a call [`names_no_tab`] is answered.
const NAMES_NO_TAB: &str = "this call acts on your own tab, and your connection names no tab: \
     spyc acts on no other tab in its place";

/// Whether `command` acts on its caller's own tab yet names no tab, by id or
/// by number: from a connection, that is one bound to no tab, whose tab is
/// unknown. The focused tab is someone else's, so the call is refused rather
/// than served there (#2190). spyc's own callers, a Lua script's
/// `spyc.report_status`, act on the focused tab, and never come through here.
const fn names_no_tab(command: &McpCommand) -> bool {
    match command {
        McpCommand::ReportStatus { pane_id, pane, .. }
        | McpCommand::RegisterScope { pane_id, pane, .. }
        | McpCommand::WaitForScopeClear { pane_id, pane, .. } => {
            pane_id.is_none() && pane.is_none()
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::names_no_tab;
    use crate::mcp_cmd::McpCommand;

    fn report(pane_id: Option<&str>, pane: Option<usize>) -> McpCommand {
        McpCommand::ReportStatus {
            pane_id: pane_id.map(String::from),
            pane,
            status: "done".into(),
            ttl_ms: None,
            note: None,
            session_id: None,
            claude_home: None,
            claude_credential: None,
            hook_event: None,
        }
    }

    fn claim(pane_id: Option<&str>, pane: Option<usize>) -> McpCommand {
        McpCommand::RegisterScope {
            pane_id: pane_id.map(String::from),
            pane,
            paths: vec!["src/a.rs".into()],
            intent: "editing".into(),
            pr: None,
            note: None,
        }
    }

    fn wait(pane_id: Option<&str>, pane: Option<usize>) -> McpCommand {
        McpCommand::WaitForScopeClear {
            pane_id: pane_id.map(String::from),
            pane,
            paths: vec!["src/a.rs".into()],
            timeout_ms: 10,
        }
    }

    #[test]
    fn a_call_for_its_own_tab_naming_none_is_refused() {
        for make in [report, claim, wait] {
            assert!(names_no_tab(&make(None, None)), "{:?}", make(None, None));
        }
    }

    #[test]
    fn a_call_naming_its_tab_by_id_or_number_is_served() {
        for make in [report, claim, wait] {
            assert!(!names_no_tab(&make(Some("pane-2"), None)));
            assert!(!names_no_tab(&make(None, Some(2))));
        }
    }

    #[test]
    fn a_call_about_no_tab_is_served() {
        assert!(!names_no_tab(&McpCommand::ListScopes));
        assert!(!names_no_tab(&McpCommand::ClearPicks));
    }
}
