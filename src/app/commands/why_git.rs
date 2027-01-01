//! `:why-git`: a dump of each column's git-marker refresh state, for "why is
//! this column showing stale markers". The columns are noted on the loop, and a
//! worker reads the repositories' files, which a dead disk would hold (#60).

use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::{Arc, Weak};
use std::time::SystemTime;

use crate::app::file_ops::FileOp;
use crate::app::state::{Commander, Side};
use crate::app::{App, Effect};
use crate::ui::pager::PagerView;

/// What `:why-git` says of a file with no marker because git ignores it.
const IGNORED_SHOW_NOTHING: &str =
    "An ignored file shows no marker: `git check-ignore -v FILE` names the rule that ignores it.";

/// `:why-git`: each column's repo root and gitdir, the cached poll key beside
/// the one on disk (`git::status::poll_key`, so whether the 1 Hz poll will
/// short-circuit or walk again), the markers shown and the worker generation.
/// If the poll short-circuits yet the markers disagree with `git status`, the
/// cache was stamped stale.
///
/// One report at a time reads a repository: each keeps a thread for as long as
/// a dead disk holds it.
pub(in crate::app) fn cmd_why_git(app: &mut App, _args: &str) -> Vec<Effect> {
    let worker = app.state.git_worker_available;
    let columns: Vec<Column> = app
        .state
        .active_sides()
        .map(|side| Column::of(side, app.state.col(side), worker))
        .collect();
    let gitdirs = columns.iter().filter_map(|c| c.gitdir.clone()).collect();
    let Some(asking) = app.runtime.disks.git_reports.ask(gitdirs) else {
        app.state
            .flash_info("the last :why-git still waits: the repository's disk hasn't answered");
        return Vec::new();
    };
    let dump = Dump {
        columns,
        _asking: asking,
    };
    vec![Effect::FileOp(FileOp::WhyGit(Box::new(dump)))]
}

/// The gitdirs that the reports under way read.
#[derive(Default)]
pub(in crate::app) struct GitReports(Vec<(PathBuf, Weak<()>)>);

impl GitReports {
    /// Note a report of `gitdirs`, under way for as long as what this returns
    /// is held. `None` while another reads one of them.
    fn ask(&mut self, gitdirs: Vec<PathBuf>) -> Option<Arc<()>> {
        self.0.retain(|(_, report)| report.strong_count() > 0);
        if self.0.iter().any(|(asked, _)| gitdirs.contains(asked)) {
            return None;
        }
        let asking = Arc::new(());
        let noted = gitdirs
            .into_iter()
            .map(|gitdir| (gitdir, Arc::downgrade(&asking)));
        self.0.extend(noted);
        Some(asking)
    }
}

impl App {
    /// Open the report, which can be yanked and saved.
    pub(in crate::app) fn show_why_git(&mut self, lines: Vec<String>) {
        let mut view = PagerView::new_plain("why-git", lines);
        view.saveable = true;
        self.set_pager(view);
    }
}

/// The report, as far as the loop knows it.
#[derive(Debug)]
pub struct Dump {
    columns: Vec<Column>,
    /// The repositories may be asked again once it is gone.
    _asking: Arc<()>,
}

/// One column's part of it: the lines `before` and `after` those that need the
/// disk.
#[derive(Debug)]
struct Column {
    before: Vec<String>,
    after: Vec<String>,
    gitdir: Option<PathBuf>,
    config: Option<PathBuf>,
    cache_key: Option<(SystemTime, SystemTime)>,
    /// The exclude files as the git worker's last walk found them.
    excludes: Vec<(PathBuf, Option<SystemTime>)>,
    rewalk: bool,
}

impl Column {
    fn of(side: Side, c: &Commander, worker: bool) -> Self {
        let gc = &c.git_cache;
        let label = match side {
            Side::Left => "a (left)",
            Side::Right => "b (right)",
        };
        let mut names: Vec<&str> = c.git.files.keys().map(String::as_str).collect();
        names.sort_unstable();
        let mut markers = format!("    git.files: {} marker(s)", names.len());
        if !names.is_empty() {
            let sample = names.iter().take(6).copied().collect::<Vec<_>>().join(", ");
            let more = if names.len() > 6 { ", …" } else { "" };
            let _ = write!(markers, " [{sample}{more}]");
        }
        let status_cache = gc.git_status_cache.as_ref().map_or_else(
            || "    status_cache: (none)".to_string(),
            |sc| {
                format!(
                    "    status_cache: {} entr(y/ies) for {} (index={} head={})",
                    sc.entries.len(),
                    sc.repo_root.display(),
                    epoch_secs(Some(sc.index_mtime)),
                    epoch_secs(Some(sc.head_mtime)),
                )
            },
        );
        Self {
            before: vec![
                format!("[{label}]  cwd: {}", c.listing.dir.display()),
                format!(
                    "    repo_root: {}",
                    path_or_none(gc.current_repo_root.as_deref())
                ),
                format!(
                    "    gitdir:    {}",
                    path_or_none(gc.current_gitdir.as_deref())
                ),
                format!(
                    "    branch:    {}",
                    c.git.info.as_deref().unwrap_or("(no repo)")
                ),
                markers,
            ],
            after: vec![
                status_cache,
                format!(
                    "    generation: {}   pending_rewalk: {}   worker: {worker}",
                    gc.git_generation, gc.pending_worktree_rewalk,
                ),
                String::new(),
            ],
            gitdir: gc.current_gitdir.clone(),
            config: gc.current_config_path.clone(),
            cache_key: gc.git_poll_cache,
            excludes: gc.excludes.files().to_vec(),
            rewalk: gc.pending_worktree_rewalk,
        }
    }

    /// Its lines, once the disk has answered.
    fn lines(self) -> Vec<String> {
        let mut out = self.before;
        let config = self.config.as_deref();
        // Both sides come from `poll_key`: a `stat` of HEAD alone misses the
        // resolved ref and the config, and reads as a cache newer than the disk.
        let live = self
            .gitdir
            .as_deref()
            .and_then(|gitdir| crate::git::status::poll_key(gitdir, config));
        out.push(format!(
            "    poll_cache: index={} head={}",
            epoch_secs(self.cache_key.map(|(index, _)| index)),
            epoch_secs(self.cache_key.map(|(_, head)| head)),
        ));
        out.push(format!(
            "    on-disk:    index={} head={}  (head = latest of HEAD/ref + config)",
            epoch_secs(live.map(|(index, _)| index)),
            epoch_secs(live.map(|(_, head)| head)),
        ));
        let config_time = config.and_then(|p| std::fs::metadata(p).ok()?.modified().ok());
        out.push(format!(
            "    config:     {} mtime={}",
            path_or_none(config),
            epoch_secs(config_time),
        ));
        for (file, time) in &self.excludes {
            let time = epoch_secs(*time);
            out.push(format!("    excludes:   {} mtime={time}", file.display()));
        }
        // Mirrors `AppState::take_look`: no walk iff a full cached key equals
        // the one on disk and none is forced.
        let short_circuits = live.is_some() && self.cache_key == live && !self.rewalk;
        out.push(format!(
            "    → next poll: {}",
            if short_circuits {
                "SHORT-CIRCUITS (cache == on-disk → walk skipped; the markers above are what stick)"
            } else {
                "RE-WALKS (cache != on-disk, or rewalk forced → markers will refresh next poll)"
            }
        ));
        out.extend(self.after);
        out
    }
}

impl Dump {
    /// The report's lines. Reads the disk, so a worker calls it.
    pub fn lines(self) -> Vec<String> {
        let mut out = vec![
            format!(
                "spyc {} (pid {}) — git dump @ {}",
                crate::VERSION,
                std::process::id(),
                crate::sysinfo::format_now(),
            ),
            String::new(),
            IGNORED_SHOW_NOTHING.to_string(),
            String::new(),
        ];
        out.extend(self.columns.into_iter().flat_map(Column::lines));
        out
    }
}

/// A `SystemTime` as `secs.mmm` since the epoch, which compares across the
/// cache's and the disk's lines; `—` for `None`.
fn epoch_secs(t: Option<SystemTime>) -> String {
    match t.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()) {
        Some(d) => format!("{}.{:03}", d.as_secs(), d.subsec_millis()),
        None => "—".to_string(),
    }
}

fn path_or_none(p: Option<&std::path::Path>) -> String {
    p.map_or_else(|| "(none)".to_string(), |p| p.display().to_string())
}
