//! What a start reads of the folder it is in, on a worker (#2675). The start
//! waits [`QUICK`] for it, nothing being drawn yet. A disk that hasn't answered
//! by then holds up no more: spyc draws with the defaults, its column `opening`
//! the folder, and the project's config (`Project::config_owed`), its colours
//! and its startup tabs come once the disk has.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use super::read_at_launch;
use crate::app::config::{ConfigReads, Look, OwedConfig};
use crate::app::landing::{Landing, spawn_worker};
use crate::app::state::ProjectId;
use crate::app::state::folder::{NewProject, RepoRead};
use crate::app::{App, Mode, Wake};
use crate::config::{ColorMode, Config, ConfigPlaces};
use crate::ui::color_depth::Hints;

/// How long a start waits for its folder's disk before it draws.
const QUICK: Duration = Duration::from_millis(500);

/// A start's config, as [`read_at_launch`] reads it.
pub(in crate::app) struct LaunchRead {
    pub(in crate::app) reads: ConfigReads,
    pub(in crate::app) config: Config,
    pub(in crate::app) note: Option<String>,
    /// The folder's canonical path, where it has one.
    pub(in crate::app) real: Option<PathBuf>,
}

/// What the start still waits for, when it went on without its config.
#[derive(Default)]
pub(in crate::app) struct Launch {
    /// `None` when its worker stopped.
    landed: Landing<Option<Box<LaunchRead>>>,
    cwd: PathBuf,
    colour: (ColorMode, Hints),
    /// The project whose startup tabs are to open, once its config is in force
    /// and it is in view with nothing asked.
    tabs_of: Option<ProjectId>,
}

/// Read the config of a start in `cwd` on a thread of its own, and wait
/// [`QUICK`] for it. When its disk hasn't answered: what to go by until then,
/// and where the read lands.
pub(super) fn begin(cwd: &Path) -> (LaunchRead, Option<Receiver<Box<LaunchRead>>>) {
    let (tx, rx) = channel();
    let dir = cwd.to_path_buf();
    let read = crate::state::on_this_root(move || {
        // The in-tree markers spyc wrote before #523 moved the context into the
        // state directory.
        crate::context::sweep_orphan_context_files(&dir, std::process::id());
        Box::new(read_at_launch(&dir))
    });
    let work = move || {
        let _ = tx.send(read());
    };
    if let Err(e) = crate::threads::refusable(std::thread::Builder::new()).spawn(work) {
        // Nothing runs beside a start that has no thread to spare.
        crate::spyc_debug!("no thread to read the launch folder's config: {e}");
        return (read_at_launch(cwd), None);
    }
    let until = Instant::now() + QUICK;
    loop {
        let left = until.saturating_duration_since(Instant::now());
        // A test's disk answers when the test says so, however busy the machine
        // is.
        #[cfg(test)]
        let left = if crate::fs::read_watch::holds(1) {
            Duration::ZERO
        } else {
            left.max(Duration::from_millis(5))
        };
        match rx.recv_timeout(left) {
            Ok(read) => return (*read, None),
            Err(RecvTimeoutError::Timeout) if !left.is_zero() => {}
            // One whose worker stopped lands as that.
            Err(_) => break,
        }
    }
    let stand_in = LaunchRead {
        reads: ConfigReads::default(),
        config: ConfigPlaces::here().stand_in_unanswered(cwd),
        note: None,
        real: None,
    };
    (stand_in, Some(rx))
}

impl App {
    /// The start in `cwd` went on without its config, which lands from `read`.
    /// `opens_tabs` unless a session is restored.
    pub(super) fn wait_for_launch_read(
        &mut self,
        cwd: &Path,
        read: Receiver<Box<LaunchRead>>,
        colour: (ColorMode, Hints),
        opens_tabs: bool,
    ) {
        let at = (cwd.to_path_buf(), cwd.to_path_buf());
        self.state.active_project_mut().config_owed = Some(OwedConfig { of: at.clone(), at });
        self.runtime.disks.launch.cwd = cwd.to_path_buf();
        self.runtime.disks.launch.colour = colour;
        self.runtime.disks.launch.tabs_of = opens_tabs.then_some(self.state.active);
        let results = self
            .runtime
            .disks
            .launch
            .landed
            .sender_waking(self.loop_waker(Wake::Launch));
        spawn_worker(results, move || read.recv().ok(), |_| None);
    }

    /// Take in the config a start went on without, and open the startup tabs it
    /// names. Whether the frame changed.
    pub(in crate::app) fn apply_launch_read(&mut self) -> bool {
        let mut changed = false;
        for read in self.runtime.disks.launch.landed.drain() {
            changed |= self.adopt_launch_read(read.map(|read| *read));
        }
        changed | self.start_owed_tabs()
    }

    fn adopt_launch_read(&mut self, read: Option<LaunchRead>) -> bool {
        let dir = self.runtime.disks.launch.cwd.clone();
        let of = (dir.clone(), dir.clone());
        let Some(LaunchRead {
            reads,
            config,
            note,
            real,
        }) = read
        else {
            return self.adopt_owed_config(&of, None);
        };
        self.view.config_reads.begin_with(reads);
        if let Some(real) = real {
            self.state.note_real_dir(&dir, real);
        }
        let new = NewProject {
            anchor: dir.clone(),
            dir,
            config,
            problem: None,
            files: Look::nothing(),
            repo: RepoRead::default(),
        };
        let flash = self.state.flash.take();
        if !self.adopt_owed_config(&of, Some(new)) {
            self.state.flash = flash;
            return false;
        }
        if self.state.active_project().start_dir == of.0 {
            let (cli, hints) = &self.runtime.disks.launch.colour;
            let depth = self.state.active_project().config.layout.color_depth;
            self.view.set_colours(hints.colours(*cli, depth));
            self.view.needs_full_repaint = true;
        }
        if self.state.flash.is_none() {
            match note {
                Some(note) => self.state.flash_info(note),
                None => self.state.flash = flash,
            }
        }
        true
    }

    /// Open the startup tabs of the start's project once it has its config, is
    /// in view and nothing is asked: beside any tab opened since, which stays
    /// the one in view, with the keyboard where it is. Whether it did.
    fn start_owed_tabs(&mut self) -> bool {
        let Some(id) = self.runtime.disks.launch.tabs_of else {
            return false;
        };
        let Some(project) = self.state.project(id) else {
            self.runtime.disks.launch.tabs_of = None;
            return false;
        };
        if project.config_owed.is_some()
            || id != self.state.active
            || !matches!(self.state.mode, Mode::Normal)
        {
            return false;
        }
        self.runtime.disks.launch.tabs_of = None;
        let focus = self.state.active_project().focus;
        let tabs = self.runtime.project().pane_tabs.as_ref();
        let shown = tabs.map(crate::pane::PaneTabs::active_index);
        self.start_startup_tabs(false);
        self.state.active_project_mut().focus = focus;
        if let (Some(shown), Some(tabs)) = (shown, self.runtime.project_mut().pane_tabs.as_mut()) {
            tabs.switch_to(shown);
        }
        true
    }
}
