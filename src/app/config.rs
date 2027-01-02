//! Config + filesystem-watch path classification: reload `.spycrc.toml`,
//! enumerate the watched config paths, and decide whether a `notify` event
//! path is a config file or a listing-dir change. Extracted verbatim from
//! `app/mod.rs` (the impl-extraction sweep), same child-module `impl App`
//! pattern. All four are `pub` — `reload_config`/`is_config_path`/
//! `listings_of` are called from `actions`/`sources`, and
//! `candidate_config_paths` from `run_setup` in the parent module.

use std::path::{Path, PathBuf};

use super::state::{ProjectId, Side};
use super::{App, Config, FlashKind, IgnoreMasks, Theme, UserKeymap};
use crate::config::{AgentHudKnown, ConfigPlaces};

mod owed;
mod settle;
pub(super) use owed::OwedConfig;
pub(super) use settle::{ConfigReads, Look};

/// What a reload read for each open project, the one in view last.
type Reads = Vec<(ProjectId, Result<Config, Unread>)>;

/// A project's config that couldn't be read, so that it keeps the one it has.
struct Unread {
    why: anyhow::Error,
    /// The question before a delete is on all the same ([`Config::is_to_ask_again`]).
    asks_again: bool,
}

impl App {
    /// Reload every open project's config from its own rc and rebuild its
    /// keymap, the project in view last, so its theme is the one in force;
    /// then re-run `init.lua` once. A project whose `~/.spycrc.toml` or
    /// `projects/` file fails keeps its old config, even where that file no
    /// longer tells whose it is, but for the question before a delete, which
    /// may be on again; a repo rc that fails is skipped, as a launch
    /// skips it. A problem in another project's rc is the flash, named for it,
    /// over the "reloaded" note of the one in view; one in the project in view
    /// wins over both.
    pub fn reload_config(&mut self) {
        let look = self.look_at_config();
        let reads = self.read_configs();
        self.adopt_reads(reads, look);
    }

    /// Every open project's config as the files have it now, nothing of it in
    /// force yet, but for one whose disk hasn't answered.
    fn read_configs(&self) -> Reads {
        let files = crate::config::project_file::scan();
        let in_view = |p: &&super::state::Project| p.id == self.state.active;
        let others = self.state.open_projects().filter(|p| !in_view(p));
        others
            .chain(self.state.open_projects().filter(in_view))
            .filter(|p| !p.waits_for_config())
            .map(|p| (p.id, read_config(p, &files)))
            .collect()
    }

    /// Put `reads` in force, made of the files as `look` found them.
    fn adopt_reads(&mut self, reads: Reads, look: settle::Look) {
        self.view.config_reads.read = Some(look);
        let mut problem = None;
        self.keeps_marks(|app| {
            for (id, read) in reads {
                if id == app.state.active {
                    app.adopt_read(read, true);
                } else if let Some(flash) = app.adopt_read_elsewhere(id, read, true)
                    && problem.is_none()
                {
                    problem = Some(flash);
                }
            }
        });
        let users_problem = self
            .state
            .flash
            .as_ref()
            .is_some_and(|f| matches!(f.kind, FlashKind::Error));
        if let Some(problem) = problem.filter(|_| !users_problem) {
            self.state.raise(problem);
        }
        // The rebuilt keymaps dropped the synthetic `@map:` entries, so re-run
        // `init.lua` to re-register them (silent when there's no `init.lua` —
        // a configless `^R` shouldn't flash about Lua).
        self.reload_init_lua(false);
        self.say_moved_hosts();
    }

    /// Say where the tabs on the hosts that the reads just put in force moved run,
    /// beside what is said of the reads. One project's read moves a host for all,
    /// so it may be the read of a project out of view, whose own flashes no one
    /// sees.
    fn say_moved_hosts(&mut self) {
        let moved = std::mem::take(&mut self.view.config_reads.moved);
        if !moved.is_empty() {
            self.state.flash_info_too(moved.join("; "));
        }
    }

    /// Take what was read for project `id`, out of view, as
    /// [`Self::adopt_read`] does, and return its problem as an error flash
    /// named for it. The flash the user was reading stays theirs.
    fn adopt_read_elsewhere(
        &mut self,
        id: ProjectId,
        read: Result<Config, Unread>,
        announce: bool,
    ) -> Option<super::FlashMessage> {
        let flash = self.in_project(id, |app| {
            app.adopt_read(read, announce);
            app.state.flash.take()
        });
        let mut flash = flash.filter(|f| matches!(f.kind, FlashKind::Error))?;
        let label = self.state.label_of(id).unwrap_or_default();
        flash.text = format!("{label}: {}", flash.text);
        Some(flash)
    }

    /// Take what [`read_config`] read for the active project: a config is put
    /// in force, a failure keeps the one it has. `announce` says "reloaded N";
    /// a problem is said either way.
    fn adopt_read(&mut self, read: Result<Config, Unread>, announce: bool) {
        let project = self.state.active_project_mut();
        project.config_key = Some(project.config_inputs());
        match read {
            Ok(new_config) if announce => self.adopt_config(new_config),
            Ok(new_config) => {
                let problems = self.install_config(new_config, true);
                let mut keymap = std::mem::take(&mut self.state.active_project_mut().user_keymap);
                self.install_lua_maps(&mut keymap);
                self.state.active_project_mut().user_keymap = keymap;
                if let Some(problems) = problems {
                    self.state.flash_error(problems);
                }
            }
            Err(Unread { why, asks_again }) => {
                let turned_on = asks_again && !project.config.delete.confirm;
                project.config.delete.confirm |= asks_again;
                // The file may say that they don't.
                project.config.board.agents_read = false;
                let home = Config::agent_hud_of_home();
                if project.config.pane.agent_hud_unread(home) {
                    self.home_agent_hud_edited();
                }
                let changed = if turned_on { "deletes ask again: " } else { "" };
                self.state
                    .flash_error(format!("config error: {changed}{why:#}"));
            }
        }
    }

    /// Read again, quietly, the config of each project whose start directory
    /// or anchor moved since its config was read (`Project::config_key`):
    /// `Space P`, `:project`, `gS` and `-r` re-homing a project bring in the
    /// files that name its new place, unless the same files would be read
    /// (`Space P` with the start dir unchanged and no other file naming the
    /// new home), when only the key moves. A problem flashes, named for a
    /// project out of view. Whether anything was read, for a redraw.
    pub(super) fn settle_project_configs(&mut self) -> bool {
        let moved: Vec<ProjectId> = self
            .state
            .open_projects()
            .filter(|p| !p.waits_for_config())
            .filter(|p| {
                p.config_key
                    .as_ref()
                    .is_some_and(|k| *k != p.config_inputs())
            })
            .map(|p| p.id)
            .collect();
        if moved.is_empty() {
            return false;
        }
        let files = crate::config::project_file::scan();
        let mut read = false;
        for id in moved {
            let Some(project) = self.state.project(id) else {
                continue;
            };
            let ((start_dir, anchor), key) = (project.config_inputs(), project.config_key.clone());
            // The same files would be read: only the key moves. A broken one that is or
            // may be the new home's counts, though it gives no config.
            let found = crate::config::project_file::look(&files, &anchor);
            if key
                .as_ref()
                .is_some_and(|(read_at, _)| *read_at == start_dir)
                && !found.in_doubt
                && found.file.map(|f| f.path)
                    == project.config.project.as_ref().map(|f| f.path.clone())
            {
                if let Some(project) = self.state.open_projects_mut().find(|p| p.id == id) {
                    project.config_key = Some((start_dir, anchor));
                }
                continue;
            }
            let look = Look::at_opening(&start_dir, &anchor, &ConfigPlaces::here());
            let found = read_config(project, &files);
            self.view.config_reads.note_opened(&start_dir, look);
            read = true;
            if id == self.state.active {
                self.adopt_read(found, false);
            } else if let Some(flash) = self.adopt_read_elsewhere(id, found, false) {
                self.state.raise(flash);
            }
        }
        self.say_moved_hosts();
        read
    }

    /// Put a freshly loaded config in force, saying how many files it read,
    /// or what was wrong in them.
    pub(super) fn adopt_config(&mut self, new_config: Config) {
        let count = new_config.sources.len();
        let problems = self.install_config(new_config, false);
        // Non-fatal problems (bad scan-pattern regex, etc.) win over
        // the success note so a typo is visible the moment the rc is
        // saved, not only under --debug.
        match problems {
            None => {
                let text = format!("reloaded {}", crate::words::counted(count, "config file"));
                self.state.flash_info(text);
            }
            Some(problems) => self.state.flash_error(problems),
        }
    }

    /// Whether an open project's config has said that `jars = false` does
    /// nothing. Said once, it goes over no later reload's own note.
    pub(super) fn told_of_jars(&self) -> bool {
        (self.state.open_projects()).any(|p| p.config.tells_of_jars())
    }

    /// Put `new_config` in force: keymap, theme, masks, and what `:agent hud`
    /// chose unless the file changed `agent_hud` itself. Returns what is wrong in them.
    /// A `moved` project's read, which no edit asked for, keeps the user's
    /// `:agent hud` choice whatever the files say, and the columns' mask
    /// toggles while the masks the files set are the same.
    fn install_config(&mut self, new_config: Config, moved: bool) -> Option<String> {
        self.state.active_project_mut().user_keymap =
            UserKeymap::from_bindings(new_config.bindings.clone());
        // The theme is the project in view's; another project's colours take
        // effect when the user switches to it (`switch_project`).
        if !self.state.in_background {
            let mono = self.view.theme.mono;
            self.view.theme = Theme::default().with_overrides(&new_config.colors);
            self.view.theme.mono = mono;
        }
        // Reset to built-in mask defaults first, then apply config
        // overrides — so removing `[[ignore_masks]]` entries from
        // the rc file reverts the group to defaults on reload.
        let mut masks = IgnoreMasks::default();
        masks.apply_config(&new_config.ignore_masks);
        let problems = new_config.problems(self.told_of_jars());
        let before = &self.state.active_project().config;
        let (before_hud, same_masks) = (
            before.pane.agent_hud,
            before.ignore_masks == new_config.ignore_masks,
        );
        let doubt = before.pane.agent_hud_doubt;
        let users_hud_edited = doubt.home != AgentHudKnown::Untold
            && before.pane.agent_hud_home != new_config.pane.agent_hud_home;
        if !moved {
            if users_hud_edited {
                self.home_agent_hud_edited();
            }
            let hud = &mut self.state.active_project_mut().pane.agent_hud;
            if doubt.files != AgentHudKnown::Untold {
                hud.config_reloaded(before_hud, new_config.pane.agent_hud);
            }
            // The edit is the newer word too where a file of the project's own
            // was broken as the mode was said, or as the home file was edited.
            if hud.choice.is_some()
                && (users_hud_edited || doubt.home_edited)
                && !self.own_file_may_name_agent_hud()
            {
                self.state.active_project_mut().pane.agent_hud.choice = None;
            }
        }
        // A tab that waits for its host connects by the way noted when it was asked for.
        for (name, alias) in &new_config.remote.hosts {
            let compresses = new_config.remote.compresses(name);
            crate::remote::ssh::hosts().set_compression(name, alias, compresses);
        }
        let before = &self.state.active_project().config.remote.hosts;
        let changed = super::remote_hosts::changed_hosts(before, &new_config.remote.hosts);
        self.state.active_project_mut().config = new_config;
        let told = self.moved_hosts(changed);
        self.view.config_reads.moved.extend(told);
        self.start_tabs_named_now();
        if !(moved && same_masks) {
            let sides: Vec<_> = self.state.active_sides().collect();
            for side in sides {
                self.state.col_mut(side).masks = masks.clone();
                self.state.rebuild_rows_keeping_cursor_for(side);
            }
        }
        problems
    }

    fn own_file_may_name_agent_hud(&self) -> bool {
        let project = self.state.active_project();
        let files = crate::config::project_file::scan();
        let anchor = project.config_inputs().1;
        crate::config::project_file::may_name_agent_hud(&files, &anchor, &project.label())
    }

    /// `~/.spycrc.toml`'s own `agent_hud` was edited, a newer word than what
    /// `:agent hud` said, for the projects opened after and the closed ones
    /// opened again. One whose own file names a mode, or is broken and can't
    /// say, keeps what was said, as an open one does.
    fn home_agent_hud_edited(&mut self) {
        self.state.agent_hud_said = None;
        let mut said: Vec<_> = (self.state.closed_projects.iter_mut())
            .map(|closed| &mut closed.project)
            .filter(|project| project.agent_hud.is_some())
            .collect();
        if said.is_empty() {
            return;
        }
        let files = crate::config::project_file::scan();
        for project in &mut said {
            let (home, label) = (project.anchor(), &project.label);
            if !crate::config::project_file::may_name_agent_hud(&files, home, label) {
                project.agent_hud = None;
            }
        }
    }

    /// Candidate config paths — used by the file watcher. We watch the
    /// directories holding these even when the files don't exist yet so
    /// that `touch ~/.spycrc.toml` picks up immediately.
    pub fn candidate_config_paths(&self) -> Vec<PathBuf> {
        let open = self.state.open_projects();
        config_paths_of(open.map(|p| (p.start_dir.clone(), p.label())))
    }

    /// The boards' folder, where another spyc's posts land, and
    /// the parent dirs of [`Self::candidate_config_paths`], each once: what
    /// the watch worker watches, since an editor that replaces a file on save
    /// removes the inode a file watch would follow. One that doesn't exist yet
    /// is watched once it does: the worker retries it on every resend.
    pub(super) fn config_parents(&self) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = Vec::new();
        for parent in self
            .candidate_config_paths()
            .iter()
            .filter_map(|p| p.parent())
        {
            if !out.iter().any(|o| o == parent) {
                out.push(parent.to_path_buf());
            }
        }
        out.extend(
            self.runtime
                .pickers
                .boards
                .files
                .folder()
                .map(Path::to_path_buf),
        );
        out
    }

    pub fn is_config_path(&self, path: &Path) -> bool {
        self.candidate_config_paths().iter().any(|c| c == path)
            || self
                .state
                .open_projects()
                .any(|p| p.config.sources.iter().any(|c| c == path))
            || is_project_file(path)
    }

    /// Whether `path` is a listing path of any open column.
    #[cfg(test)]
    pub fn is_listing_path(&self, path: &Path) -> bool {
        self.listings_of(path).next().is_some()
    }

    /// The open columns for which `path` is the listing directory or anything
    /// beneath it that we care about for refresh purposes. `notify` events sometimes
    /// include just the directory and sometimes the affected child;
    /// recursive listing watches (since v1.21.7) also send events for
    /// arbitrary depths, so we accept the whole subtree -- with
    /// `.git/` carved out for tighter filtering since rebase/gc/pack
    /// activity inside there would otherwise spam refresh.
    pub fn listings_of(&self, path: &Path) -> impl Iterator<Item = Side> {
        // Ignore OUR OWN context-file writes -- the ~150ms snapshot churn lands
        // in the listing dir and would otherwise spin refresh_listing →
        // git-status → redraw. Only *our* pid's files (every project's, and
        // their write-temps) are filtered: other instances' context files
        // appearing / vanishing (e.g. another spyc's startup orphan sweep) are
        // real listing changes the user must see, so they pass through (the
        // refresh debounce bounds any residual churn from a second active
        // instance).
        let ours = path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(crate::context::context_file_pid)
            == Some(std::process::id());
        // Both columns' trees are watched (dual fs-watch). `current_gitdir` is
        // per-column.
        self.state.active_sides().filter(move |side| {
            let c = self.state.col(*side);
            let gitdir = c.git_cache.current_gitdir.as_deref();
            !ours && listing_path_in(path, &c.listing.dir, gitdir)
        })
    }

    /// True iff `path` is the file currently shown in the vertical-split
    /// preview (`view.right_pager.source_path`). Drives the live reload: a
    /// watcher event on this exact path re-renders the right column. Exact
    /// match — the preview tracks one file, and the watched parent dir delivers
    /// events for all its siblings, so anything looser would over-trigger.
    pub fn is_preview_path(&self, path: &Path) -> bool {
        self.view
            .project()
            .right_pager
            .as_ref()
            .and_then(|v| v.source_path.as_deref())
            .is_some_and(|src| src == path)
    }

    /// True for a watched-gitdir change that signals a discrete git
    /// operation — `index` (stage/commit/checkout) or `HEAD` (branch
    /// switch / commit), or the gitdir itself (macOS FSEvents sometimes
    /// coalesces intra-dir changes onto the dir path). Unlike a
    /// working-tree edit, these aren't bursty churn the trailing debounce
    /// exists to coalesce — they're one-shot events whose markers should
    /// refresh immediately. Subset of `is_listing_path`'s gitdir arm; kept
    /// separate so the caller can give git-state events a no-debounce path.
    pub fn is_gitdir_status_path(&self, path: &Path) -> bool {
        // Either column's gitdir (per-column; both are watched).
        self.state.active_sides().any(|side| {
            gitdir_status_in(
                path,
                self.state.col(side).git_cache.current_gitdir.as_deref(),
            )
        })
    }
}

/// The config files of the projects `open`, each its start directory and its
/// label, whether they exist or not ([`App::candidate_config_paths`]).
fn config_paths_of(open: impl Iterator<Item = (PathBuf, String)>) -> Vec<PathBuf> {
    let (starts, labels): (Vec<_>, Vec<_>) = open.unzip();
    let mut out = Vec::new();
    if let Some(home) = crate::config::home_dir() {
        out.push(home.join(".spycrc.toml"));
    }
    // Anchor on each open project's start dir, not a browsed
    // `listing.dir`, so the project rcs we watch (and reload on change)
    // match what `reload_config` actually loads — and browsing into a
    // hostile directory never causes us to watch/react to its
    // `.spycrc.toml`.
    out.extend(starts.iter().map(|dir| dir.join(".spycrc.toml")));
    // The Lua entry point: a watch event on it routes through
    // `reload_config` (which re-runs init.lua), so editing init.lua takes
    // effect without `^R` / `:lua reload`. Watching its parent
    // (`~/.config/spyc/`) also covers edits to `lua/<name>.lua` scripts
    // that a `map KEY lua <name>` binding re-reads on each run anyway.
    if let Some(init) = crate::state::config_root().map(|r| r.join("init.lua")) {
        out.push(init);
    }
    // Each project's own file, or the one `:project config` would make:
    // a new file may name any project, so the directory is watched.
    if let Some(dir) = crate::config::project_file::dir() {
        out.extend(labels.iter().map(|label| dir.join(format!("{label}.toml"))));
    }
    out
}

/// `project`'s config as the files have it now, `files` the user's own for
/// projects. The one its config came from, broken since or with no usable `home`,
/// can't say whose it is: it is still this project's, and fails the read, unless
/// another names it.
///
/// The project rc is read from its **start dir**, not the directory the user
/// has browsed into (`listing.dir`): otherwise `^R` while sitting in a hostile
/// directory would load that directory's `.spycrc.toml`, re-opening the very
/// keypress-RCE vector that `load_default`'s project-trust gating closes.
/// (Executing project bindings are dropped regardless; pinning the dir keeps
/// even the cosmetic settings anchored to the project.)
fn read_config(
    project: &super::state::Project,
    files: &[crate::config::project_file::Entry],
) -> Result<Config, Unread> {
    use crate::config::project_file::{find, lost};
    let inputs = project.config_inputs();
    let moved = project.config_key.as_ref().is_some_and(|k| *k != inputs);
    let (start_dir, anchor) = inputs;
    let own = project.config.project.as_ref().filter(|_| !moved);
    let read = match own.and_then(|own| lost(files, &own.path, &anchor)) {
        Some(why) if find(files, &anchor).0.is_none() => Err(anyhow::anyhow!("{why}")),
        _ => Config::load_for_project(&start_dir, &anchor, files),
    };
    read.map_err(|why| Unread {
        why,
        asks_again: project.config.is_to_ask_again(&anchor, files),
    })
}

/// Per-column `is_listing_path` test: is `path` a listing-relevant event for a
/// column rooted at `dir` with resolved `gitdir`? Accepts anything at/below the
/// listing dir (recursive watch) — the 500 ms debounce + git-status index-cache
/// bound noisy subtrees — but inside the gitdir only the discrete signals
/// (`index`/`HEAD`, or the gitdir itself for FSEvents coalescing), rejecting
/// `.git/objects` / pack / lockfile / refs churn.
fn listing_path_in(path: &Path, dir: &Path, gitdir: Option<&Path>) -> bool {
    if let Some(git_dir) = gitdir {
        if path == git_dir {
            return true;
        }
        if path.starts_with(git_dir) {
            if path.parent() == Some(git_dir)
                && let Some(name) = path.file_name().and_then(|n| n.to_str())
            {
                return matches!(name, "index" | "HEAD");
            }
            return false;
        }
    }
    path.starts_with(dir)
}

/// Per-column `is_gitdir_status_path` test: a discrete git-state signal in this
/// column's `gitdir` — `index`/`HEAD`, or the gitdir itself (FSEvents coalesces
/// intra-dir changes onto the dir path).
fn gitdir_status_in(path: &Path, gitdir: Option<&Path>) -> bool {
    let Some(git_dir) = gitdir else {
        return false;
    };
    if path == git_dir {
        return true;
    }
    path.parent() == Some(git_dir)
        && path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|name| matches!(name, "index" | "HEAD"))
}

impl App {
    /// `:project config`: open the user's own config file for the project
    /// anchored at `anchor` in the editor, in the top overlay. With none,
    /// `file`, one is made first (`project_file::create`), read so the project
    /// goes by it, and its directory watched. Refused while an editor, or
    /// anything else, is open over the project's list, whose unsaved work a
    /// second one would end. A failure
    /// flashes with its cause.
    pub(super) fn edit_project_config(
        &mut self,
        anchor: &Path,
        label: &str,
        file: Option<PathBuf>,
    ) {
        if let Some(close) = self.open_here() {
            self.state.flash_info(format!("project config: {close}"));
            return;
        }
        let file = file.filter(|path| path.is_file());
        let Some(path) = file.or_else(|| self.make_project_config(anchor, label)) else {
            return;
        };
        self.edit_path_in_pane(&path);
    }

    /// Make the user's file for the project anchored at `anchor`, named
    /// `label`, read it so the project goes by it, and have its directory
    /// watched. `None`, flashed with its cause, when it can't be made.
    fn make_project_config(&mut self, anchor: &Path, label: &str) -> Option<PathBuf> {
        let Some(dir) = crate::config::project_file::dir() else {
            self.state
                .flash_error("project config: neither $XDG_CONFIG_HOME nor $HOME is set");
            return None;
        };
        // One made since the project's config was read is the project's, and so is a broken
        // one, which is there to be mended.
        let files = crate::config::project_file::scan_dir(&dir);
        let found = crate::config::project_file::look(&files, anchor);
        let whole = found.file.map(|file| file.path);
        let made = whole.or(found.broken.map(|(path, _)| path)).map_or_else(
            || crate::config::project_file::create(&dir, anchor, label),
            Ok,
        );
        match made {
            Ok(path) => {
                self.adopt_project_file(format!(
                    "project config: {}",
                    crate::paths::display_tilde(&path)
                ));
                Some(path)
            }
            Err(e) => {
                self.state.flash_error(format!("project config: {e:#}"));
                None
            }
        }
    }
}

impl App {
    /// The effects on the user's own file for a project: `:project config`
    /// and `:project name`.
    pub(super) fn run_project_file_effect(&mut self, effect: super::Effect) {
        match effect {
            super::Effect::EditProjectConfig {
                anchor,
                label,
                file,
            } => self.edit_project_config(&anchor, &label, file),
            super::Effect::NameProject { anchor, name } => self.name_project(&anchor, &name),
            _ => {}
        }
    }

    /// `:project name NEW`: call the project anchored at `anchor` `name`, by
    /// renaming its own config file, or making one under that name
    /// (`project_file::rename`), then read it so the project goes by it.
    /// Refused while an editor, or anything else, is open in a project with a
    /// file: it may hold that file and would write it back under its old name.
    pub(super) fn name_project(&mut self, anchor: &Path, name: &str) {
        if self.state.active_project().config.project.is_some()
            && let Some(close) = self.open_here()
        {
            self.state.flash_info(format!("project name: {close}"));
            return;
        }
        let Some(dir) = crate::config::project_file::dir() else {
            self.state
                .flash_error("project name: neither $XDG_CONFIG_HOME nor $HOME is set");
            return;
        };
        match crate::config::project_file::rename(&dir, anchor, name) {
            Ok(_) => self.adopt_project_file(format!("project name: {name}")),
            Err(e) => self.state.flash_error(format!("project name: {e:#}")),
        }
    }

    /// What to close first while an editor, a pager or a command runs over the
    /// project's list, by the name it was opened under.
    fn open_here(&self) -> Option<String> {
        let project = self.runtime.project();
        let runs = [&project.top_overlay, &project.top_overlay_right]
            .into_iter()
            .flatten()
            .any(|pane| !pane.is_closed() && pane.exit_status().is_none());
        runs.then(|| self.open_in_front_of(self.state.active))?
    }

    /// Read again a project file just made or renamed, with its directory
    /// watched, and say `done` unless reading it went wrong.
    fn adopt_project_file(&mut self, done: String) {
        self.view.config_watch_gen += 1;
        self.reload_config();
        let erred = self
            .state
            .flash
            .as_ref()
            .is_some_and(|f| matches!(f.kind, FlashKind::Error));
        if !erred {
            self.state.flash_info(done);
        }
    }
}

/// Whether `path` is a `*.toml` directly in the project files' directory,
/// through a symlink to either: any one may name an open project.
fn is_project_file(path: &Path) -> bool {
    let Some(dir) = crate::config::project_file::dir() else {
        return false;
    };
    let canonical = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    path.extension().is_some_and(|x| x == "toml")
        && path
            .parent()
            .is_some_and(|p| p == dir || canonical(p) == canonical(&dir))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `is_gitdir_status_path` accepts exactly the discrete git-state
    /// signals (`index`/`HEAD`, or the gitdir itself) and rejects gitdir
    /// housekeeping + working-tree paths — so the caller can give those a
    /// no-debounce refresh without firing on every `.git/objects` write.
    #[test]
    fn gitdir_status_path_matches_index_head_and_dir_only() {
        let mut app = App::test_app(PathBuf::from("/repo"));
        app.state.active_project_mut().left.git_cache.current_gitdir =
            Some(PathBuf::from("/repo/.git"));

        // The discrete-operation signals.
        assert!(app.is_gitdir_status_path(Path::new("/repo/.git/index")));
        assert!(app.is_gitdir_status_path(Path::new("/repo/.git/HEAD")));
        // macOS FSEvents sometimes coalesces onto the dir path itself.
        assert!(app.is_gitdir_status_path(Path::new("/repo/.git")));

        // Housekeeping under the gitdir — must NOT trigger an immediate refresh.
        assert!(!app.is_gitdir_status_path(Path::new("/repo/.git/objects/ab/cd")));
        assert!(!app.is_gitdir_status_path(Path::new("/repo/.git/refs/heads/main")));
        assert!(!app.is_gitdir_status_path(Path::new("/repo/.git/index.lock")));
        // Working-tree paths go through the normal debounced listing refresh.
        assert!(!app.is_gitdir_status_path(Path::new("/repo/src/main.rs")));
    }

    /// Outside a repo (no cached gitdir) nothing is a git-status path.
    #[test]
    fn gitdir_status_path_false_without_gitdir() {
        let app = App::test_app(PathBuf::from("/repo"));
        assert!(
            app.state
                .active_project()
                .left
                .git_cache
                .current_gitdir
                .is_none()
        );
        assert!(!app.is_gitdir_status_path(Path::new("/repo/.git/index")));
    }

    /// Only OUR OWN context file (and its write-temp) is filtered from the
    /// listing refresh — another instance's context file appearing/vanishing
    /// in the cwd is a real change the user must see, and an ordinary file is
    /// always relevant. (The cwd is an always-current class.)
    #[test]
    fn listing_path_filters_only_our_own_context_file() {
        let app = App::test_app(PathBuf::from("/repo"));
        let our = std::process::id();
        let ours_json = format!("/repo/.spyc-context-{our}.json");
        let ours_tmp = format!("/repo/.spyc-context-{our}.tmp");
        let other = format!("/repo/.spyc-context-{}.json", our.wrapping_add(1));

        assert!(
            !app.is_listing_path(Path::new(&ours_json)),
            "our own write churn → suppressed"
        );
        assert!(
            !app.is_listing_path(Path::new(&ours_tmp)),
            "our write-temp → suppressed"
        );
        assert!(
            app.is_listing_path(Path::new(&other)),
            "another instance's file → visible"
        );
        assert!(
            app.is_listing_path(Path::new("/repo/notes.txt")),
            "ordinary cwd file → relevant"
        );
        // #99: each project has its own file, and its write-temp.
        let project = "0192f0e4-7c3a-7b2e-9a51-3c1d2e4f5a6b";
        for ours in ["json", "tmp"].map(|ext| format!("/repo/.spyc-context-{our}-{project}.{ext}"))
        {
            assert!(
                !app.is_listing_path(Path::new(&ours)),
                "{ours} → suppressed"
            );
        }
        let other = format!("/repo/.spyc-context-{}-{project}.json", our.wrapping_add(1));
        assert!(app.is_listing_path(Path::new(&other)), "{other} → visible");
    }

    /// `is_listing_path`'s gitdir carve-out: ACCEPT `.git/index` / `.git/HEAD`
    /// (and the gitdir itself, for FSEvents coalescing) plus the working tree,
    /// but REJECT `.git/objects` / `refs` / lockfile churn. That rejection is
    /// the whole reason the predicate filters `.git/` (rebase/gc/pack spam →
    /// refresh spin), yet it was only tested via the SEPARATE
    /// `is_gitdir_status_path` — and `is_listing_path` ALSO accepts the working
    /// tree, so the two diverge and need independent coverage.
    #[test]
    fn listing_path_accepts_index_head_rejects_object_churn() {
        let mut app = App::test_app(PathBuf::from("/repo"));
        app.state.active_project_mut().left.git_cache.current_gitdir =
            Some(PathBuf::from("/repo/.git"));

        // Accepted: the two refresh-worthy gitdir files + the gitdir itself.
        assert!(app.is_listing_path(Path::new("/repo/.git/index")));
        assert!(app.is_listing_path(Path::new("/repo/.git/HEAD")));
        assert!(app.is_listing_path(Path::new("/repo/.git")));
        // Accepted: ordinary working-tree files (the arm gitdir_status lacks).
        assert!(app.is_listing_path(Path::new("/repo/src/main.rs")));
        // Rejected: object/pack/ref/lockfile churn under .git — else every
        // rebase/gc/pack write would spin refresh_listing → git-status → redraw.
        assert!(!app.is_listing_path(Path::new("/repo/.git/objects/ab/cd")));
        assert!(!app.is_listing_path(Path::new("/repo/.git/refs/heads/main")));
        assert!(!app.is_listing_path(Path::new("/repo/.git/index.lock")));
    }

    /// `is_preview_path` matches exactly the open vertical-split preview's
    /// source file — nothing when no preview is open, and not a sibling.
    #[test]
    fn preview_path_matches_only_the_open_preview_source() {
        let mut app = App::test_app(PathBuf::from("/repo"));
        // No split open → nothing is a preview path.
        assert!(!app.is_preview_path(Path::new("/repo/doc.md")));

        let mut view = crate::ui::pager::PagerView::new_plain("doc.md".to_string(), Vec::new());
        view.source_path = Some(PathBuf::from("/repo/doc.md"));
        app.view.project_mut().right_pager = Some(view);
        assert!(app.is_preview_path(Path::new("/repo/doc.md")));
        assert!(
            !app.is_preview_path(Path::new("/repo/other.md")),
            "a sibling in the same (watched) dir is not the preview"
        );
    }
}
