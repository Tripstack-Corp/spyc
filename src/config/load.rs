//! Reading the config files: which ones, at what trust, and how each one
//! merges into the accumulated [`Config`].
//!
//! A key this spyc doesn't know is skipped and named in a warning, not an
//! error (`unknown_keys_warning`): a file written for a newer spyc still loads,
//! and so does the user's own file beside a repo rc that has one. Nor does a
//! mistake in a setting, a list's entry or a `keymap` line cost more than that
//! one, or one in the startup tabs more than the tabs (`lenient`). A file fails
//! when it can't be read or isn't TOML, and the user's own when `pane.agent_hud`
//! is wrong: the strip would show for someone who mistyped `off`.
//!
//! A setting that the user's own file for a project has a mistake in was to win over the
//! repo's, so the repo's doesn't count either: what is in force is what the user's
//! `~/.spycrc.toml` says, or the default. One of the user's own that isn't TOML has every
//! setting in doubt. So nothing is loaded where it is this project's, and where that can't
//! be told the repo's may not turn the question before a delete off (`project_file::Found`), and no
//! agent reads the board (`board`).
//! A project that keeps its config over such a file asks that question again too
//! ([`Config::is_to_ask_again`]).

use std::path::{Path, PathBuf};

use self::lenient::{Mistake, Parsed};
use super::{
    AgentHudKnown, AgentHudMode, Config, FileClipboard, FileConfig, FileMouse, FileNotify,
    FilePane, FilePaneTab, PaneTabConfig, ProjectTabs, ScanPatternFile, home_dir,
};
use crate::keymap::user::UserBinding;
use spyc_jar::clean::{shown, shown_name};

mod lenient;

/// The most columns of why something in a file is wrong, which quotes the file.
pub(super) const WHY_AT_MOST: usize = 160;

/// Trust level of a config file. A `Project` (`<cwd>/.spycrc.toml`) file is
/// attacker-controllable, so its executing keymap bindings, `[prompts]` and
/// `[clipboard] command` are dropped and its startup tabs await consent;
/// `Trusted` (`$HOME/.spycrc.toml`, a file under `projects/` in spyc's config
/// directory, or explicit caller-supplied paths) is honoured in full.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Trust {
    Trusted,
    Project,
}

/// Whether a scan pattern's `url` template opens a web page. `{}` is filled
/// after the scheme, so the match can't change what kind of target it is.
fn opens_a_web_page(template: &str) -> bool {
    let lower = template.to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://")
}

/// Whether `a` and `b` name one file, through symlinks.
fn same_file(a: &Path, b: &Path) -> bool {
    a == b
        || matches!(
            (std::fs::canonicalize(a), std::fs::canonicalize(b)),
            (Ok(x), Ok(y)) if x == y
        )
}

fn read(path: &Path) -> anyhow::Result<String> {
    std::fs::read_to_string(path).map_err(|e| anyhow::anyhow!("reading {}: {e}", path.display()))
}

/// Where a project's config is looked for besides its own directory. The loop
/// says, and a worker reads.
#[derive(Debug)]
pub struct ConfigPlaces {
    home: Option<PathBuf>,
    projects: Option<PathBuf>,
}

impl ConfigPlaces {
    /// This spyc's, finding them without a look at the disk.
    pub fn here() -> Self {
        Self {
            home: home_dir(),
            projects: super::project_file::dir(),
        }
    }

    /// [`Config::load_for_project`], with the project files listed first.
    pub fn load_for_project(&self, start_dir: &Path, anchor: &Path) -> anyhow::Result<Config> {
        let scan = super::project_file::scan_dir;
        let files = self.projects.as_deref().map_or_default(scan);
        Config::load_for_project_of(self.home.as_deref(), start_dir, anchor, &files)
    }

    /// The files the project started at `start_dir` is read from, its own and the
    /// user's `~/.spycrc.toml`, whether they exist or not, and every file of the
    /// user's for a project.
    pub fn files_for(
        &self,
        start_dir: &Path,
        anchor: &Path,
    ) -> (Vec<PathBuf>, Vec<super::project_file::Entry>) {
        let files = (self.projects.as_deref()).map_or_default(super::project_file::scan_dir);
        let label = super::project_file::find(&files, anchor).0.map(|f| f.label);
        let label = label.unwrap_or_else(|| crate::state::sessions::label_of(anchor));
        let named = self
            .projects
            .iter()
            .map(|d| d.join(format!("{label}.toml")));
        let rc = |dir: &Path| dir.join(".spycrc.toml");
        let own = std::iter::once(rc(start_dir)).chain(named);
        (own.chain(self.home.as_deref().map(rc)).collect(), files)
    }

    /// [`Config::stand_in`], with the project files listed first.
    pub fn stand_in(&self, anchor: &Path) -> Config {
        let scan = super::project_file::scan_dir;
        let files = self.projects.as_deref().map_or_default(scan);
        let own = super::project_file::find(&files, anchor).0;
        Config::stand_in_of(self.home.as_deref(), own.as_ref())
    }

    /// [`Self::stand_in`] while the disk of `anchor` hasn't answered: only the
    /// user's own files are read, no project's folder looked at.
    pub fn stand_in_unanswered(&self, anchor: &Path) -> Config {
        let find = super::project_file::find_as_written;
        let own = (self.projects.as_deref()).and_then(|dir| find(dir, anchor));
        Config::stand_in_of(self.home.as_deref(), own.as_ref())
    }
}

impl Config {
    /// Load and merge the standard config file locations. A missing file is
    /// skipped silently, and a project file that can't load is skipped whole,
    /// with a warning; a user file that can't load is an `Err`.
    ///
    /// The user file (`$HOME/.spycrc.toml`) is **trusted**; the project file
    /// (`<cwd>/.spycrc.toml`) is **not** — spyc is routinely pointed at
    /// hostile content (cloned repos, extracted tarballs), so a project rc
    /// must not be able to bind a key to a shell command (`unix`) or an
    /// arbitrary `jump`, put words in `[prompts]`, or name the
    /// `[clipboard] command` a yank runs. Those are dropped from the project
    /// file, and its startup tabs, which spawn at launch, are held in
    /// `pane.project_tabs` until the user approves them. Cosmetic/behavioural
    /// settings (`[colors]`, `[layout]`, …) and plain rebindings are still
    /// honoured. Started in `$HOME`, the two are one file, the user's, read
    /// once and trusted.
    pub fn load_default(cwd: &Path) -> anyhow::Result<Self> {
        let user = home_dir().map(|h| h.join(".spycrc.toml"));
        Self::load_layered(user.as_deref(), &cwd.join(".spycrc.toml"))
    }

    /// A project's config: `load_default`'s two files from `start_dir`, then
    /// the user's own file for the project, the one of `files` whose `home`
    /// is `anchor` (`project_file`), trusted and winning over both. What
    /// `files` says about this project is in `warnings`.
    pub fn load_for_project(
        start_dir: &Path,
        anchor: &Path,
        files: &[super::project_file::Entry],
    ) -> anyhow::Result<Self> {
        Self::load_for_project_of(home_dir().as_deref(), start_dir, anchor, files)
    }

    /// [`Self::load_for_project`], for the user whose `$HOME` is `home`.
    fn load_for_project_of(
        home: Option<&Path>,
        start_dir: &Path,
        anchor: &Path,
        files: &[super::project_file::Entry],
    ) -> anyhow::Result<Self> {
        let found = super::project_file::look(files, anchor);
        if let Some((_, why)) = found.broken {
            anyhow::bail!("{why}");
        }
        let file = found.file;
        let user = home.map(|h| h.join(".spycrc.toml"));
        // Read once, before the repo's: one that has gone since it was listed fails the load,
        // and what is mistyped is of the text that counts.
        let own = file.map(|f| read(&f.path).map(|text| (f, text)));
        let own = own.transpose()?;
        let mistyped = own
            .as_ref()
            .map_or_default(|(_, text)| lenient::left_out_of(text));
        let repo = start_dir.join(".spycrc.toml");
        let mut cfg = Self::load_layered_but(user.as_deref(), &repo, &mistyped, found.in_doubt)?;
        cfg.warnings.extend(found.warnings);
        if let Some((file, text)) = own {
            cfg.load_text(&text, &file.path, Trust::Trusted, true, &[])?;
            if cfg.board.agents_read {
                // This file has the last word.
                cfg.warnings.retain(|w| w != super::board::KEPT_OFF);
            }
            cfg.project = Some(file);
        }
        Ok(cfg)
    }

    /// What stands in for the config of the project at `anchor` when a file of
    /// the user's own can't be loaded: the defaults, with the `agent_hud` those
    /// files name where it can still be read, so a strip turned off stays off.
    pub fn stand_in(anchor: &Path, files: &[super::project_file::Entry]) -> Self {
        let own = super::project_file::find(files, anchor).0;
        Self::stand_in_of(home_dir().as_deref(), own.as_ref())
    }

    fn stand_in_of(home: Option<&Path>, own: Option<&super::project_file::ProjectFile>) -> Self {
        let named = super::agent_hud::named_in;
        let mut cfg = Self::default();
        cfg.board.agents_read = false;
        let of_home = home.map_or(Ok(None), |h| named(&h.join(".spycrc.toml")));
        let doubt = &mut cfg.pane.agent_hud_doubt;
        (doubt.files, doubt.home) = match (&of_home, home) {
            (Err(_), _) => (AgentHudKnown::Untold, AgentHudKnown::Untold),
            (Ok(_), Some(h)) if Self::load_home(h).is_err() => {
                (AgentHudKnown::Unread, AgentHudKnown::Unread)
            }
            (Ok(_), _) => (AgentHudKnown::Unread, AgentHudKnown::Read),
        };
        cfg.pane.agent_hud_home = of_home.ok().flatten();
        let of_own = own.and_then(|f| named(&f.path).ok().flatten());
        cfg.pane.agent_hud = of_own.or(cfg.pane.agent_hud_home);
        cfg
    }

    /// Whether the question before a delete is to be on again in the project at `anchor`,
    /// which keeps this config as its files can't be loaded. It is when the repo's file turned
    /// it off, and when one of the user's own that is or may be this project's is wrong,
    /// unless one of theirs that can still be loaded turns it off.
    pub fn is_to_ask_again(&self, anchor: &Path, files: &[super::project_file::Entry]) -> bool {
        let mut users = Self::default();
        let mut loads = |path: &Path| users.load_file(path, Trust::Trusted, true, &[]).is_ok();
        if let Some(home) = home_dir() {
            loads(&home.join(".spycrc.toml"));
        }
        let found = super::project_file::look(files, anchor);
        let wrong = found.file.is_some_and(|own| !loads(&own.path));
        // The one this config came from may no longer say whose it is.
        let kept = self.project.as_ref();
        let lost = |path: &Path| super::project_file::lost(files, path, anchor).is_some();
        let kept = kept.is_some_and(|own| lost(&own.path));
        users.delete.confirm && (self.delete.off_by_repo || found.in_doubt || wrong || kept)
    }

    /// `home`'s `.spycrc.toml` alone, for a setting whose effect reaches every
    /// project, which a project's rc must not decide.
    pub fn load_home(home: &Path) -> anyhow::Result<Self> {
        let mut cfg = Self::default();
        cfg.load_one(&home.join(".spycrc.toml"), Trust::Trusted)?;
        Ok(cfg)
    }

    /// The `agent_hud` the user's `~/.spycrc.toml` names, if any, unless it
    /// can't be loaded.
    pub fn agent_hud_of_home() -> anyhow::Result<Option<AgentHudMode>> {
        let of = |home: PathBuf| Self::load_home(&home).map(|c| c.pane.agent_hud);
        home_dir().map_or(Ok(None), of)
    }

    /// `load_default`'s trust assignment, over explicit paths, so tests
    /// exercise the production layering without reading the real `$HOME`.
    pub(super) fn load_layered(user: Option<&Path>, project: &Path) -> anyhow::Result<Self> {
        Self::load_layered_but(user, project, &[], false)
    }

    /// [`Self::load_layered`], without the settings of the repo's file at the paths `but`.
    /// `in_doubt`, that file can't turn the question before a delete off either, nor can it
    /// where `user` is out of reach.
    fn load_layered_but(
        user: Option<&Path>,
        project: &Path,
        but: &[Vec<String>],
        mut in_doubt: bool,
    ) -> anyhow::Result<Self> {
        use super::project_file::{KEPT_ON, out_of_reach};
        let mut cfg = Self::default();
        if let Some(u) = user {
            cfg.load_one(u, Trust::Trusted)?;
            cfg.pane.agent_hud_home = cfg.pane.agent_hud;
            if let Some(why) = out_of_reach(u) {
                in_doubt = true;
                let at = crate::paths::display_tilde(u);
                let said = format!("{at} is skipped: {KEPT_ON}: reading it: {why}");
                cfg.warnings.push(said);
            }
        }
        let asks = cfg.delete.confirm;
        if !user.is_some_and(|u| same_file(u, project)) {
            // One that fails has set nothing: it is merged once all of it is read.
            let unread = match (
                cfg.load_file(project, Trust::Project, false, but),
                out_of_reach(project),
            ) {
                (Err(e), _) => Some(format!("skipped: {e:#}")),
                (Ok(()), Some(why)) => {
                    let at = crate::paths::display_tilde(project);
                    Some(format!("{at} is skipped: reading it: {why}"))
                }
                (Ok(()), None) => None,
            };
            if let Some(why) = unread {
                cfg.warnings.push(why);
                // It may have said that they don't.
                cfg.board.agents_read = false;
                cfg.warnings.push(super::board::KEPT_OFF.to_owned());
            }
        }
        cfg.delete.confirm |= in_doubt && asks;
        cfg.board.agents_read &= !in_doubt;
        Ok(cfg)
    }

    /// Whether this config's files are told that `jars = false` does nothing.
    pub fn tells_of_jars(&self) -> bool {
        (self.warnings.iter()).any(|w| w == super::JARS_OFF_DOES_NOTHING)
    }

    /// What to say of this config's files, if anything, but not of `jars` when
    /// that has been said (`told`): every project reads the same line.
    pub fn problems(&self, told: bool) -> Option<String> {
        let says = |w: &&String| !(told && *w == super::JARS_OFF_DOES_NOTHING);
        let said: Vec<_> = (self.warnings.iter().filter(says))
            .map(String::as_str)
            .collect();
        (!said.is_empty()).then(|| format!("config: {}", said.join("; ")))
    }

    /// Load from an explicit list of candidate paths, all **trusted**. Later
    /// paths override earlier ones for settings; keymap bindings and ignore
    /// masks are **appended** in order so both files can contribute. Test-only
    /// since production loads via `load_default` (which assigns per-file
    /// trust); kept as the harness for the merge/precedence test matrix. A key
    /// this spyc doesn't know fails it, so a fixture's typo can't pass for a
    /// setting that keeps its default, and what is skipped is an `Err`.
    #[cfg(test)]
    pub fn load_from(paths: &[Option<&Path>]) -> anyhow::Result<Self> {
        let cfg = Self::load_from_allowing_unknown(paths)?;
        assert!(
            !cfg.warnings.iter().any(|w| w.contains("unknown key")),
            "a key this spyc doesn't know: {:?}",
            cfg.warnings
        );
        let skipped = cfg.warnings.iter().any(|w| w.contains("skipped"));
        anyhow::ensure!(!skipped, "{}", cfg.warnings.join("; "));
        Ok(cfg)
    }

    /// [`Self::load_from`], for a test whose files hold keys this spyc doesn't
    /// know on purpose.
    #[cfg(test)]
    pub fn load_from_allowing_unknown(paths: &[Option<&Path>]) -> anyhow::Result<Self> {
        let mut cfg = Self::default();
        for path in paths.iter().flatten() {
            cfg.load_one(path, Trust::Trusted)?;
        }
        Ok(cfg)
    }

    /// Read + parse + merge one config file at the given trust level.
    /// Missing files are a no-op.
    pub(super) fn load_one(&mut self, path: &Path, trust: Trust) -> anyhow::Result<()> {
        self.load_file(path, trust, false, &[])
    }

    /// [`Self::load_one`], for a file that may name the project it configures
    /// (`home`) when `names_home`: only one under `projects/` does. Its settings
    /// at the paths `but` are left out.
    fn load_file(
        &mut self,
        path: &Path,
        trust: Trust,
        names_home: bool,
        but: &[Vec<String>],
    ) -> anyhow::Result<()> {
        if !path.is_file() {
            return Ok(());
        }
        self.load_text(&read(path)?, path, trust, names_home, but)
    }

    /// [`Self::load_file`], for the one at `path` whose text is `text`.
    fn load_text(
        &mut self,
        text: &str,
        path: &Path,
        trust: Trust,
        names_home: bool,
        but: &[Vec<String>],
    ) -> anyhow::Result<()> {
        let Parsed {
            mut file,
            bindings,
            unknown,
            mistakes,
        } = lenient::parse(text, but)
            .map_err(|e| anyhow::anyhow!("parsing {}: {e}", path.display()))?;
        if trust == Trust::Trusted
            && let Some(wrong) = mistakes.iter().find(|m| m.at == "pane.agent_hud")
        {
            let (line, why) = (wrong.line, wrong.why());
            anyhow::bail!("{}:{line}: `pane.agent_hud`: {why}", path.display());
        }
        self.warnings.extend(mistakes_warnings(path, &mistakes));
        if !unknown.is_empty() {
            self.warnings.push(unknown_keys_warning(path, &unknown));
        }
        if file.home.take().is_some() && !names_home {
            self.warnings.push(format!(
                "{}: `home` ignored — only a file under projects/ in spyc's config directory \
                 names a project",
                path.display()
            ));
        }
        self.merge_file(file, bindings, path, trust);
        // It may have said that they don't.
        if (mistakes.iter()).any(|m| matches!(m.at.as_str(), "board" | "board.agents_read")) {
            self.board.agents_read = false;
            self.warnings.push(super::board::KEPT_OFF.to_owned());
        }
        Ok(())
    }

    /// `[clipboard]`, per field. The command runs on every yank, so a project
    /// rc may not name one: it would run the repo's command on a keypress.
    /// `[notify]`, key by key. `blocked_detail` sends tool input to desktop
    /// notifications, so only the user's own config files may turn it on; a
    /// project's may turn it off.
    fn merge_notify(&mut self, file: FileNotify, source: &Path, trust: Trust) {
        if let Some(b) = file.desktop {
            self.notify.desktop = b;
        }
        if let Some(v) = file.desktop_via {
            self.notify.desktop_via = v;
        }
        if let Some(b) = file.desktop_done {
            self.notify.desktop_done = b;
        }
        if let Some(b) = file.bell {
            self.notify.bell = b;
        }
        if let Some(b) = file.bell_done {
            self.notify.bell_done = b;
        }
        if let Some(b) = file.visual {
            self.notify.visual = b;
        }
        if let Some(b) = file.visual_done {
            self.notify.visual_done = b;
        }
        if let Some(b) = file.suppress_focused_tab {
            self.notify.suppress_focused_tab = b;
        }
        match file.blocked_detail {
            Some(true) if trust != Trust::Trusted => self.warnings.push(format!(
                "{}: [notify] blocked_detail ignored — only your own config files may turn it on",
                source.display()
            )),
            Some(on) => self.notify.blocked_detail = on,
            None => {}
        }
    }

    fn merge_clipboard(&mut self, file: FileClipboard, source: &Path, trust: Trust) {
        if let Some(v) = file.via {
            self.clipboard.via = v;
        }
        if let Some(c) = file.command {
            if trust == Trust::Trusted {
                self.clipboard.command = Some(c);
            } else {
                self.warnings.push(format!(
                    "{}: [clipboard] command ignored — only your own config files may name one",
                    source.display()
                ));
            }
        }
    }

    /// `[pager]`, per field. `tab_width` is clamped to at least 1 so a 0 in
    /// the config can't make tabs render as zero-width (invisible).
    fn merge_pager(&mut self, file: &super::pager::FilePager) {
        if let Some(w) = file.tab_width {
            self.pager.tab_width = w.max(1);
        }
        if let Some(b) = file.scrollback_line_numbers {
            self.pager.scrollback_line_numbers = b;
        }
        if let Some(b) = file.outline {
            self.pager.outline = b;
        }
        if let Some(w) = file.outline_width {
            self.pager.outline_width = w.clamp(5, 60);
        }
    }

    /// `[[scan.patterns]]`, appended. A bad regex is logged and skipped rather
    /// than failing the whole config — one user-typed typo shouldn't lock them
    /// out of starting spyc. An uppercase label hands the filled `url` to the
    /// system opener, so a project rc's template is kept only when it opens a
    /// web page: one naming a local file would launch a program from the repo
    /// on a keypress.
    fn merge_scan_patterns(&mut self, patterns: Vec<ScanPatternFile>, source: &Path, trust: Trust) {
        for p in patterns {
            let regex = match regex::Regex::new(&p.regex) {
                Ok(re) => re,
                Err(e) => {
                    crate::spyc_debug!(
                        "{}: scan pattern {:?}: bad regex — {e}",
                        source.display(),
                        p.name
                    );
                    // Also surface it to the user (flash), not only under
                    // --debug: a silently-dropped pattern just looks broken.
                    self.warnings.push(format!(
                        "{}: scan pattern \"{}\": bad regex — {}",
                        source.display(),
                        shown_name(&p.name),
                        shown(&e.to_string(), WHY_AT_MOST)
                    ));
                    continue;
                }
            };
            let url_template = match p.url {
                Some(url) if trust == Trust::Project && !opens_a_web_page(&url) => {
                    self.warnings.push(format!(
                        "{}: scan pattern \"{}\": url ignored — a project file's may open only http(s) pages",
                        source.display(),
                        shown_name(&p.name)
                    ));
                    None
                }
                url => url,
            };
            self.scan_patterns
                .push(crate::pane::quick_select::CustomPattern {
                    name: p.name,
                    regex,
                    url_template,
                });
        }
    }

    /// `[mouse]`, per field. `scroll_lines` and `pane_scroll_lines` are clamped
    /// to at least 1 so a 0 can't make the wheel a no-op on spyc-owned surfaces.
    fn merge_mouse(&mut self, file: &FileMouse) {
        if let Some(b) = file.capture {
            self.mouse.capture = b;
        }
        if let Some(n) = file.pane_scroll_lines {
            self.mouse.pane_scroll_lines = n.max(1);
        }
        if let Some(v) = file.pane_scroll_view {
            self.mouse.pane_scroll_view = v;
        }
        if let Some(n) = file.scroll_lines {
            self.mouse.scroll_lines = n.max(1);
        }
        if let Some(b) = file.invert_scroll {
            self.mouse.invert_scroll = b;
        }
    }

    fn merge_pane_preferences(&mut self, file: &mut FilePane, trust: Trust) {
        if let Some(cmd) = file.default_command.take() {
            self.pane.default_command = Some(cmd);
        }
        if let Some(v) = file.new_tab_cwd {
            self.pane.new_tab_cwd = v;
        }
        if let Some(b) = file.claude_transcript_scrollback {
            self.pane.claude_transcript_scrollback = b;
        }
        if let Some(b) = file.agy_transcript_scrollback {
            self.pane.agy_transcript_scrollback = b;
        }
        if let Some(b) = file.preview_pasted_images {
            self.pane.preview_pasted_images = b;
        }
        if let Some(b) = file.claude_esc_guard {
            self.pane.claude_esc_guard = b;
        }
        if let Some(b) = file.ctrl_w_prefix {
            self.pane.ctrl_w_prefix = b;
        }
        if let Some(b) = file.codex_mcp {
            self.pane.codex_mcp = b;
        }
        if let Some(b) = file.codex_daemon {
            self.pane.codex_daemon = b;
        }
        if let Some(resets) = file.agent_hud_resets {
            self.pane.agent_hud_resets = resets;
        }
        if trust == Trust::Trusted
            && let Some(mode) = file.agent_hud
        {
            self.pane.agent_hud = Some(mode);
        }
        if trust == Trust::Trusted && file.jars == Some(false) && !self.tells_of_jars() {
            self.warnings.push(super::JARS_OFF_DOES_NOTHING.into());
        }
    }

    /// Startup tabs. The two forms are mutually exclusive within one file —
    /// merging them would hide an ambiguity, so a file with both lists none, as
    /// one with any other mistake in them, and a warning says so. Whichever form
    /// is present REPLACES any earlier file's tab list wholesale, a repo's held
    /// for consent included, so the last file to list tabs wins.
    ///
    /// They spawn their commands at launch, so an untrusted rc's list is held
    /// apart in `project_tabs` and runs only once the user approves it
    /// (`app::startup_tabs`).
    fn merge_startup_tabs(
        &mut self,
        tabs: Option<Vec<String>>,
        tab: Option<Vec<FilePaneTab>>,
        source: &Path,
        trust: Trust,
    ) {
        let declared = startup_tabs_from(tabs, tab, source);
        match trust {
            Trust::Trusted => match declared {
                Ok(Some(tabs)) => {
                    self.pane.tabs = tabs;
                    self.pane.project_tabs = None;
                }
                Ok(None) => {}
                Err(e) => self.warnings.push(format!("{e:#} — startup tabs skipped")),
            },
            Trust::Project => match declared {
                // A repository may not send a command to the user's hosts.
                Ok(Some(tabs)) if tabs.iter().any(|t| t.host.is_some()) => {
                    self.warnings.push(format!(
                        "{}: a [[pane.tab]] names a `host`, which only your own config files \
                         may — project startup tabs ignored",
                        source.display()
                    ));
                }
                Ok(Some(tabs)) => {
                    self.pane.project_tabs = Some(ProjectTabs {
                        source: source.to_path_buf(),
                        tabs,
                    });
                }
                Ok(None) => {}
                Err(e) => self
                    .warnings
                    .push(format!("{e:#} — project startup tabs ignored")),
            },
        }
    }

    fn merge_file(
        &mut self,
        mut file: FileConfig,
        bindings: Vec<UserBinding>,
        source: &Path,
        trust: Trust,
    ) {
        self.sources.push(source.to_path_buf());

        // Colours: any Some() in this file overrides the accumulated value.
        // Field list lives once in the `color_overrides!` macro, so a new
        // colour can't be merged-by-omission (which dropped delete_warning).
        let unread = file.colors.drop_unread();
        if !unread.is_empty() {
            let names: Vec<_> = unread.iter().map(|name| format!("`{name}`")).collect();
            self.warnings.push(format!(
                "{}: [colors] {} skipped: no colour spyc can read. \
                 Write `#rrggbb`, `#rgb` or a name such as `light_blue`",
                super::project_file::tilde(source),
                names.join(", ")
            ));
        }
        self.colors.merge(file.colors);

        // Layout: per-field merge — only overwrite when the file
        // explicitly set the value (Some). Otherwise a project file
        // with no `[layout]` would clobber a value the user file set.
        if let Some(pos) = file.layout.status_position {
            self.layout.status_position = pos;
        }
        if let Some(ms) = file.layout.chord_hint_delay_ms {
            self.layout.chord_hint_delay_ms = ms;
        }
        if let Some(cd) = file.layout.color_depth {
            self.layout.color_depth = cd;
        }
        if let Some(m) = file.layout.vsplit_mode {
            self.layout.vsplit_mode = m;
        }
        if let Some(f) = file.layout.status_flags {
            self.layout.status_flags = f;
        }

        self.merge_pane_preferences(&mut file.pane, trust);
        self.merge_startup_tabs(file.pane.tabs.take(), file.pane.tab.take(), source, trust);

        // Yank: per-field merge.
        if let Some(b) = file.yank.include_pager_title {
            self.yank.include_pager_title = b;
        }

        self.merge_pager(&file.pager);
        self.merge_mouse(&file.mouse);
        self.ui.merge(&file.ui);

        // Markdown: per-field merge.
        if let Some(b) = file.markdown.open_as_rendered {
            self.markdown.open_as_rendered = b;
        }

        // Diff: per-field merge.
        if let Some(g) = file.diff.intraline {
            self.diff.intraline = g;
        }

        self.delete.merge(&file.delete, trust == Trust::Project);
        let ignored = self.board.merge(&file.board, source, trust);
        self.warnings.extend(ignored);

        // Archive: per-field merge.
        if let Some(b) = file.archive.enable {
            self.archive.enable = b;
        }
        if let Some(v) = file.archive.extract_budget_mb {
            self.archive.extract_budget_mb = v;
        }
        if let Some(v) = file.archive.warn_over_mb {
            self.archive.warn_over_mb = v;
        }
        if let Some(v) = file.archive.max_entries {
            self.archive.max_entries = v;
        }
        if let Some(v) = file.archive.max_depth {
            self.archive.max_depth = v;
        }
        if let Some(v) = file.archive.write_back {
            self.archive.write_back = v;
        }
        if let Some(v) = file.archive.snapshot_max_mb {
            self.archive.snapshot_max_mb = v;
        }

        self.merge_clipboard(file.clipboard, source, trust);
        self.merge_notify(file.notify, source, trust);

        // Ignore masks: append.
        self.ignore_masks.extend(file.ignore_masks);

        self.merge_scan_patterns(file.scan.patterns, source, trust);

        // Prompt templates are text typed at an agent, so a project rc may not
        // define one: it would put the repo's words behind a key the user bound.
        if trust == Trust::Trusted {
            self.prompts.extend(file.prompts);
        } else if !file.prompts.is_empty() {
            self.warnings.push(format!(
                "{}: [prompts] ignored — only your own config files may define prompt templates",
                source.display()
            ));
        }

        self.remote
            .merge(file.remote, source, trust, &mut self.warnings);

        // Keymap: append. An untrusted (project-local) rc may not introduce a
        // binding that runs a shell command or jumps to an arbitrary path on a
        // keypress — that's the `.spycrc` keypress-RCE vector. Such bindings
        // must live in the user's own files, and the warning names their keys.
        // Plain prompt-openers (copy/move/remove) carry no payload and are left alone.
        let (kept, refused): (Vec<_>, Vec<_>) = bindings
            .into_iter()
            .partition(|b| trust == Trust::Trusted || !b.action.is_executing());
        self.bindings.extend(kept);
        if !refused.is_empty() {
            self.warnings.push(refused_keys_warning(source, &refused));
        }
    }
}

/// The agent `[[pane.tab]] agent = "…"` names. An unknown name is an error
/// rather than a tab silently treated as no agent.
fn agent_named(name: &str, source: &Path) -> anyhow::Result<crate::state::sessions::AgentKind> {
    crate::agent::REGISTRY
        .iter()
        .find(|profile| profile.name() == name)
        .map(|profile| profile.kind())
        .ok_or_else(|| {
            let known: Vec<&str> = crate::agent::REGISTRY.iter().map(|p| p.name()).collect();
            anyhow::anyhow!(
                "{}: [[pane.tab]] agent = \"{}\" is not an agent spyc knows ({})",
                source.display(),
                shown_name(name),
                known.join(", ")
            )
        })
}

/// The startup-tab list one file declares, validated: `None` when it sets
/// neither form. Both forms at once, more than 9 tabs (the `^a 1..9` reach) or
/// an empty command is an error.
fn startup_tabs_from(
    tabs: Option<Vec<String>>,
    tab: Option<Vec<FilePaneTab>>,
    source: &Path,
) -> anyhow::Result<Option<Vec<PaneTabConfig>>> {
    let list: Vec<PaneTabConfig> = match (tabs, tab) {
        (Some(_), Some(_)) => anyhow::bail!(
            "{}: [pane] sets both `tabs = [...]` and `[[pane.tab]]` — use one form",
            source.display()
        ),
        (Some(cmds), None) => cmds
            .into_iter()
            .map(|command| PaneTabConfig {
                host: None,
                command,
                cwd: None,
                label: None,
                agent: None,
            })
            .collect(),
        (None, Some(entries)) => entries
            .into_iter()
            .map(|e| {
                Ok(PaneTabConfig {
                    agent: e.agent.map(|name| agent_named(&name, source)).transpose()?,
                    command: e.command,
                    host: e.host,
                    cwd: e.cwd,
                    label: e.label,
                })
            })
            .collect::<anyhow::Result<_>>()?,
        (None, None) => return Ok(None),
    };
    if list.len() > 9 {
        anyhow::bail!(
            "{}: [pane] declares {} startup tabs; the maximum is 9 (the `^a 1..9` jump reach)",
            source.display(),
            list.len()
        );
    }
    if list.iter().any(|t| t.command.trim().is_empty()) {
        anyhow::bail!(
            "{}: [pane] startup tab with an empty command",
            source.display()
        );
    }
    Ok(Some(list))
}

/// A key's path as the file spells it, `pane.tab[0].lable`: an `Option`
/// or newtype around a value is no step in the file.
fn key_path(path: &serde_ignored::Path<'_>) -> String {
    use serde_ignored::Path;
    match path {
        Path::Root => String::new(),
        Path::Seq { parent, index } => format!("{}[{index}]", key_path(parent)),
        Path::Map { parent, key } => {
            let parent = key_path(parent);
            if parent.is_empty() {
                key.clone()
            } else {
                format!("{parent}.{key}")
            }
        }
        Path::Some { parent }
        | Path::NewtypeStruct { parent }
        | Path::NewtypeVariant { parent } => key_path(parent),
    }
}

/// The warnings for what is wrong in a file and left out of it: the first few,
/// and how many more, as in [`unknown_keys_warning`].
fn mistakes_warnings(path: &Path, mistakes: &[Mistake]) -> Vec<String> {
    const NAMED: usize = 3;
    let path = super::project_file::tilde(path);
    let mut said: Vec<String> = (mistakes.iter().take(NAMED))
        .map(|mistake| format!("{path}:{}: {}", mistake.line, mistake.said()))
        .collect();
    let more = mistakes.len().saturating_sub(NAMED);
    if more > 0 {
        said.push(format!("{path}: {more} more skipped"));
    }
    said
}

/// The warning for a repo's file at `path` whose `refused` bindings would run
/// something: the first few keys, then how many more.
fn refused_keys_warning(path: &Path, refused: &[UserBinding]) -> String {
    const NAMED: usize = 3;
    let named = refused.iter().take(NAMED);
    let keys: Vec<String> = named
        .map(|b| format!("`{}`", shown_name(&b.chord.display())))
        .collect();
    let more = match refused.len().saturating_sub(NAMED) {
        0 => String::new(),
        n => format!(" and {n} more"),
    };
    format!(
        "{}: keymap lines for {}{more} ignored — a repo's file may not bind a key to a \
         command, a script, a prompt, a path or an action that types into the pane. \
         Put them in ~/.spycrc.toml",
        super::project_file::tilde(path),
        keys.join(", ")
    )
}

/// The warning for a file's unknown keys. It names the first few, so a long
/// list, or a repo rc's thousands, can't fill the flash.
fn unknown_keys_warning(path: &Path, keys: &[String]) -> String {
    const NAMED: usize = 3;
    let named = keys.iter().take(NAMED);
    let names: Vec<String> = named.map(|k| format!("`{}`", shown_name(k))).collect();
    let more = match keys.len().saturating_sub(NAMED) {
        0 => String::new(),
        n => format!(" and {n} more"),
    };
    let (noun, why) = if keys.len() == 1 {
        ("key", "a newer spyc's setting, or a typo")
    } else {
        ("keys", "a newer spyc's settings, or typos")
    };
    format!(
        "{}: unknown {noun} {}{more} ignored ({why})",
        super::project_file::tilde(path),
        names.join(", ")
    )
}

#[cfg(test)]
mod broken_check_tests;
#[cfg(test)]
mod broken_tests;
#[cfg(test)]
mod mistake_tests;
#[cfg(test)]
mod reach_tests;
#[cfg(test)]
mod template_tests;
#[cfg(test)]
mod tests;
