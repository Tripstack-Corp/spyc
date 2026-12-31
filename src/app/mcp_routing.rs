//! Which project an MCP call acts on (#99, `docs/archive/PROJECTS_PLAN.md` §2).
//!
//! A connection is bound to a project at its `initialize`: the project of the
//! tab its proxy named, else the one whose root holds its cwd, else the active
//! one. Each request carries that project, and the drain serves it inside
//! [`App::in_project`], so every handle (`cur()`, `runtime.project()`,
//! `view.project()`) resolves to the caller's project and the handlers never
//! ask which project they are in. An agent in a project the user isn't looking
//! at reads and moves its own, never the user's view.

use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;

use serde_json::json;

use super::App;
use super::state::ProjectId;
use crate::agent::board_posts::Post;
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
        let label = spyc_jar::clean::shown_name_joined(&self.state.project(origin)?.label());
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
            self.state.raise(flash);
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
        let raised = std::mem::replace(&mut self.state.flash, users);
        if let Some(mut flash) = raised {
            if let Some(label) = self.state.label_of(origin)
                && !self.flash_names_its_tab()
            {
                let label = spyc_jar::clean::shown_name_joined(&label);
                flash.text = format!("{label}: {}", flash.text);
            }
            self.state.raise(flash);
        }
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
            let label = spyc_jar::clean::shown_name_joined(&project.label());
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
        if let McpCommand::GetPaneInfo {
            pane_id: named,
            all,
        } = command
        {
            return self.route_pane_info(project, pane_id.as_deref(), named.as_deref(), all, reply);
        }
        if let McpCommand::PostToBoard {
            pane_id,
            kind,
            text,
            body,
            answers,
        } = command
        {
            let said = Post {
                kind,
                text,
                body,
                answers,
                ..Post::default()
            };
            return self.post_to_board(project, &pane_id, conn, said, reply);
        }
        if let McpCommand::ReadBoard { pane_id, asked } = command {
            return self.read_board(project, &pane_id, conn, asked, reply);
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

    /// `get_pane_info` from a connection bound to `caller` and to its tab
    /// `own`: answered for the tab [`pane_info_scope`] picks, in its project,
    /// or refused with why.
    fn route_pane_info(
        &mut self,
        caller: Option<ProjectId>,
        own: Option<&str>,
        named: Option<&str>,
        all: bool,
        reply: Sender<McpResponse>,
    ) {
        let asked = PaneInfoAsk { own, named, all };
        let open = caller.is_some_and(|id| self.state.has_project(id));
        match pane_info_scope(caller, open, &asked, |id| self.runtime.project_of_pane(id)) {
            Ok((project, scope)) => {
                self.in_project(project, |app| app.answer_pane_info(scope, reply));
            }
            Err(message) => {
                let _ = reply.send(McpResponse::Error { message });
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
            McpCommand::Statusline { pane_id, .. } | McpCommand::Far { pane_id, .. } => {
                Some(holding(pane_id).unwrap_or(active))
            }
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
    /// Another spyc's request that this one let its session go or upgrade
    /// waits for a tab that is starting (`detach::start_wait`).
    /// Everything else is served synchronously, replying inline.
    pub(super) fn serve_mcp(&mut self, command: McpCommand, reply: Sender<McpResponse>) {
        if let Some(refused) = self.mcp_refused_mid_handover(&command) {
            let _ = reply.send(refused);
        } else if let McpCommand::WaitForScopeClear {
            pane_id,
            pane,
            paths,
            timeout_ms,
            call,
        } = command
        {
            self.handle_scope_wait(pane_id, pane, paths, timeout_ms, reply, call);
        } else if let McpCommand::NavigateTo { path } = command {
            self.navigate_for(&path, reply);
        } else if let McpCommand::OpenWorktree { path } = command {
            self.open_b_for(&path, reply);
        } else if let McpCommand::CallerContext { pane_id, project } = command {
            self.answer_caller(pane_id.as_deref(), project, reply);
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
        } else if let Some((command, reply)) = self.hold_for_starts(command, reply) {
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
                match self.caller_context(pane_id.as_deref(), project) {
                    Ok((about, _)) => about.answer(),
                    Err(closed) => closed,
                }
            }
            _ => unreachable!("answer_binding is handed only Bind and CallerContext"),
        }
    }

    fn bind_connection(&mut self, pane_id: Option<&str>, cwd: Option<&Path>) -> McpResponse {
        let pane_project = pane_id.and_then(|id| self.runtime.project_of_pane(id));
        let tab = pane_id.and_then(|id| self.runtime.tab_of_pane(id));
        let owner = tab.map(|(_, tab)| tab.info.claim_owner.clone());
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
                "owner": owner,
                "project": project.to_string(),
                "context_file": context_file,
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

    /// Answer `CallerContext` once the disk its tab is on has: a thread looks,
    /// one for each tab, and whoever asked bounds the wait.
    fn answer_caller(&self, pane_id: Option<&str>, project: ProjectId, reply: Sender<McpResponse>) {
        match self.caller_context(pane_id, project) {
            Ok((about, Some(tab))) => tab.repo_looks.run(move || {
                let _ = reply.send(about.answer());
            }),
            Ok((about, None)) => {
                let _ = reply.send(about.answer());
            }
            Err(closed) => {
                let _ = reply.send(closed);
            }
        }
    }

    /// What the loop knows of a caller, and its tab if that is live, whichever
    /// project holds it.
    fn caller_context(
        &self,
        pane_id: Option<&str>,
        project: ProjectId,
    ) -> Result<(AboutCaller, Option<&crate::pane::TabEntry>), McpResponse> {
        let Some(p) = self.state.project(project) else {
            return Err(McpResponse::Error {
                message: "the project this connection belongs to has closed".into(),
            });
        };
        let tab = pane_id.and_then(|id| self.runtime.tab_of_pane(id));
        let about = AboutCaller {
            project: json!({
                "id": project.to_string(),
                "label": p.label(),
                "home": p.home,
                "active": project == self.state.active,
            }),
            pane: tab.map(|(number, entry)| CallerTab {
                id: entry.info.id.clone(),
                number,
                label: entry
                    .info
                    .label
                    .as_given(AsGiven::PaneContextAnswer)
                    .to_string(),
                ended: entry.info.end_words(),
                cwd: entry.live_cwd(),
            }),
        };
        Ok((about, tab.map(|(_, entry)| entry)))
    }
}

/// What `CallerContext` is answered from.
struct AboutCaller {
    project: serde_json::Value,
    pane: Option<CallerTab>,
}

/// The caller's own tab: where it runs, not the column the user is browsing.
struct CallerTab {
    id: String,
    number: usize,
    label: String,
    /// How its program ended, in words: a call can come from what it left.
    ended: Option<String>,
    cwd: PathBuf,
}

impl AboutCaller {
    /// The answer, with the worktree root and branch of the tab's live cwd.
    /// Reads its repository, so the loop leaves it to a thread.
    fn answer(self) -> McpResponse {
        let mut about = json!({ "project": self.project });
        if let Some(tab) = self.pane {
            let worktree_root = super::state::find_repo_root(&tab.cwd);
            let git_branch = worktree_root
                .as_deref()
                .and_then(crate::git::discovery::head_branch);
            about["pane"] = json!({
                "id": tab.id,
                "tab": tab.number,
                "label": tab.label,
                "cwd": tab.cwd,
                "worktree_root": worktree_root,
                "git_branch": git_branch,
            });
            if let Some(end) = tab.ended {
                about["pane"]["ended"] = end.into();
            }
        }
        McpResponse::Ok {
            message: about.to_string(),
        }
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

/// What a `get_pane_info` call asks for: the caller's own tab, the tab it
/// names, and whether it wants every tab.
#[derive(Debug, Clone, Copy)]
pub(super) struct PaneInfoAsk<'a> {
    /// The tab of the connection that asked; `None` when it has none.
    pub own: Option<&'a str>,
    /// The `pane_id` it passed.
    pub named: Option<&'a str>,
    pub all: bool,
}

/// Which tabs a `get_pane_info` answer describes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) enum PaneInfoScope {
    Tab(String),
    All,
}

/// The project and tabs a `get_pane_info` call reads, or why it is refused.
/// `caller` is the connection's project and `open` whether it still is;
/// `holding` finds the project a live tab is in. A call names its tab or has
/// one of its own: one with neither is refused, never answered for the tab
/// the user has focused (#2190). A named tab must be in the caller's project,
/// so a connection bound to no project reads none.
pub(super) fn pane_info_scope(
    caller: Option<ProjectId>,
    open: bool,
    asked: &PaneInfoAsk<'_>,
    holding: impl Fn(&str) -> Option<ProjectId>,
) -> Result<(ProjectId, PaneInfoScope), String> {
    if asked.all && asked.named.is_some() {
        return Err("give `pane_id` or `all`, not both".into());
    }
    if caller.is_some() && !open {
        return Err("the project this agent belongs to has closed".into());
    }
    if let Some(named) = asked.named {
        if caller.is_none() {
            return Err(
                "this connection belongs to no project, so it reads no tab: \
                 get_pane_info reads only your own project's tabs"
                    .into(),
            );
        }
        let project = holding(named).ok_or_else(|| format!("no pane with id {named} (closed?)"))?;
        if caller.is_some_and(|caller| caller != project) {
            return Err(format!(
                "pane {named} is in another project: get_pane_info reads your own project's tabs"
            ));
        }
        return Ok((project, PaneInfoScope::Tab(named.to_string())));
    }
    if asked.all {
        return caller
            .map(|project| (project, PaneInfoScope::All))
            .ok_or_else(|| {
                "this connection belongs to no project: name a tab with `pane_id`".to_string()
            });
    }
    let Some(own) = asked.own else {
        return Err(
            "this connection has no tab of its own: name one with `pane_id`, or pass `all: true`"
                .into(),
        );
    };
    holding(own)
        .map(|project| (project, PaneInfoScope::Tab(own.to_string())))
        .ok_or_else(|| format!("your tab {own} is no longer open"))
}

#[cfg(test)]
mod tests {
    use super::*;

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
            call: None,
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

    const MINE: &str = "p-mine";
    const SIBLING: &str = "p-sibling";
    const ELSEWHERE: &str = "p-elsewhere";

    /// Two projects: the caller's with its own tab and a sibling, and another
    /// with one tab.
    struct World {
        caller: ProjectId,
        other: ProjectId,
    }

    impl World {
        fn new() -> Self {
            Self {
                caller: ProjectId::new(),
                other: ProjectId::new(),
            }
        }

        fn holding(&self) -> impl Fn(&str) -> Option<ProjectId> + '_ {
            |id| match id {
                MINE | SIBLING => Some(self.caller),
                ELSEWHERE => Some(self.other),
                _ => None,
            }
        }

        fn scope(
            &self,
            caller: Option<ProjectId>,
            own: Option<&str>,
            named: Option<&str>,
            all: bool,
        ) -> Result<(ProjectId, PaneInfoScope), String> {
            let asked = PaneInfoAsk { own, named, all };
            pane_info_scope(caller, true, &asked, self.holding())
        }
    }

    fn tab(id: &str) -> PaneInfoScope {
        PaneInfoScope::Tab(id.to_string())
    }

    #[test]
    fn with_no_argument_it_reads_the_callers_own_tab() {
        let w = World::new();
        assert_eq!(
            w.scope(Some(w.caller), Some(MINE), None, false),
            Ok((w.caller, tab(MINE)))
        );
    }

    #[test]
    fn a_named_tab_of_the_callers_project_is_read_in_place_of_its_own() {
        let w = World::new();
        assert_eq!(
            w.scope(Some(w.caller), Some(MINE), Some(SIBLING), false),
            Ok((w.caller, tab(SIBLING)))
        );
    }

    #[test]
    fn all_reads_every_tab_of_the_callers_project() {
        let w = World::new();
        assert_eq!(
            w.scope(Some(w.caller), Some(MINE), None, true),
            Ok((w.caller, PaneInfoScope::All))
        );
        // A connection bound by its cwd has a project and no tab.
        assert_eq!(
            w.scope(Some(w.caller), None, None, true),
            Ok((w.caller, PaneInfoScope::All))
        );
    }

    /// #2190: a connection with no tab that names none is refused, never
    /// answered for whichever tab the user has focused.
    #[test]
    fn a_call_with_no_tab_and_none_named_is_refused() {
        let w = World::new();
        let refused = w.scope(Some(w.caller), None, None, false).unwrap_err();
        assert!(refused.contains("no tab of its own"), "{refused}");
        let unbound = w.scope(None, None, None, false).unwrap_err();
        assert!(unbound.contains("no tab of its own"), "{unbound}");
        let all = w.scope(None, None, None, true).unwrap_err();
        assert!(all.contains("no project"), "{all}");
    }

    #[test]
    fn a_tab_of_another_project_is_refused() {
        let w = World::new();
        let refused = w
            .scope(Some(w.caller), Some(MINE), Some(ELSEWHERE), false)
            .unwrap_err();
        assert!(refused.contains("another project"), "{refused}");
    }

    #[test]
    fn a_tab_that_isnt_open_is_refused_by_its_id() {
        let w = World::new();
        let named = w
            .scope(Some(w.caller), Some(MINE), Some("p-gone"), false)
            .unwrap_err();
        assert!(named.contains("no pane with id p-gone"), "{named}");
        let own = w
            .scope(Some(w.caller), Some("p-gone"), None, false)
            .unwrap_err();
        assert!(own.contains("no longer open"), "{own}");
    }

    #[test]
    fn a_closed_project_and_a_mixed_ask_are_refused() {
        let w = World::new();
        let asked = PaneInfoAsk {
            own: Some(MINE),
            named: None,
            all: false,
        };
        let closed = pane_info_scope(Some(w.caller), false, &asked, w.holding()).unwrap_err();
        assert!(closed.contains("has closed"), "{closed}");
        let both = w
            .scope(Some(w.caller), Some(MINE), Some(SIBLING), true)
            .unwrap_err();
        assert!(both.contains("not both"), "{both}");
    }

    /// A connection bound to no project (an older proxy, or anything else on
    /// the socket) reads no tab, even one it names: it has no project for the
    /// tab to be in, and is told so.
    #[test]
    fn an_unbound_connection_is_refused_the_tab_it_names() {
        let w = World::new();
        for named in [ELSEWHERE, MINE] {
            let refused = w.scope(None, None, Some(named), false).unwrap_err();
            assert!(refused.contains("belongs to no project"), "{refused}");
            assert!(
                !refused.contains(named),
                "nothing said of the tab: {refused}"
            );
        }
    }
}
