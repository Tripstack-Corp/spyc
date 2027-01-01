//! When a change heard of a config file counts (#2727). An editor that moves
//! the old file away, empties it or writes it in pieces leaves a moment when
//! it lacks settings, and the watcher may tell of just that moment. So what
//! the loop hears of is looked at twice, [`MOMENT`] apart, and read once two
//! looks agree: a file still changing is waited for, and one that stays gone,
//! empty or broken counts. A look the last read had already seen reads
//! nothing, so a file told of again is not said again. The launch's read counts
//! as one, and a project's as it opens: macOS may tell a watcher that starts, or
//! starts again for one more folder, of what was written before.
//!
//! `^R` and spyc's own writes read at once ([`App::reload_config`]).

use std::io::{ErrorKind, Read as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use crate::app::{App, Deadline, RunCtx};
use crate::config::ConfigPlaces;
use crate::config::project_file::{self, Entry};

/// How long a file must stay as it is. Longer than an editor takes between
/// emptying a file, or moving it away, and writing the new one.
const MOMENT: Duration = Duration::from_millis(250);

/// The files a reload reads, as one look found them.
#[derive(PartialEq, Eq)]
pub(in crate::app) struct Look(Vec<(PathBuf, Found)>);

#[derive(PartialEq, Eq)]
enum Found {
    Gone,
    Unreadable(ErrorKind),
    /// Its text, and when it was last written: a `touch` asks for a read.
    Text(Option<SystemTime>, Vec<u8>),
}

/// What the loop keeps of the config files between passes.
#[derive(Default)]
pub(in crate::app) struct ConfigReads {
    /// The look that waits for a second one like it, and when that is due.
    waits: Option<(Look, Instant)>,
    /// What the last reload read, or the launch, and each project opened since.
    pub(super) read: Option<Look>,
    /// Where the tabs on the hosts a read moved run, still to be said
    /// ([`App::say_moved_hosts`]).
    pub(super) moved: Vec<String>,
}

fn found_at(path: &Path) -> Found {
    if !path.is_file() {
        return Found::Gone;
    }
    let read = || {
        let mut file = std::fs::File::open(path)?;
        let written = file.metadata()?.modified().ok();
        let mut text = Vec::new();
        file.read_to_end(&mut text)?;
        Ok::<_, std::io::Error>(Found::Text(written, text))
    };
    read().unwrap_or_else(|e| Found::Unreadable(e.kind()))
}

impl Look {
    /// No file looked at.
    pub(in crate::app) const fn nothing() -> Self {
        Self(Vec::new())
    }

    /// `paths` and the user's own files for projects, `files`, as they are.
    fn at(mut paths: Vec<PathBuf>, files: Vec<Entry>) -> Self {
        paths.extend(files.into_iter().map(|file| file.path));
        paths.sort();
        paths.dedup();
        let look = |path: PathBuf| {
            let found = found_at(&path);
            (path, found)
        };
        Self(paths.into_iter().map(look).collect())
    }

    /// The files that the project started at `dir` is about to be opened with.
    pub(in crate::app) fn at_opening(dir: &Path, anchor: &Path, places: &ConfigPlaces) -> Self {
        let (own, files) = places.files_for(dir, anchor);
        Self::at(own, files)
    }
}

impl ConfigReads {
    /// The files that a launch in `cwd` is about to read, looked at as
    /// [`App::look_at_config`] will once it has.
    pub(in crate::app) fn at_launch(cwd: &Path) -> Self {
        let files = project_file::scan();
        let label = project_file::find(&files, cwd).0.map(|file| file.label);
        let label = label.unwrap_or_else(|| crate::state::sessions::label_of(cwd));
        let paths = super::config_paths_of(std::iter::once((cwd.to_path_buf(), label)));
        Self {
            waits: None,
            read: Some(Look::at(paths, files)),
            moved: Vec::new(),
        }
    }

    /// Take the files that a start read late, unless a reload has read since.
    pub(in crate::app) fn begin_with(&mut self, launched: Self) {
        if self.read.is_none() {
            self.read = launched.read;
        }
    }

    /// A project that starts at `dir` was read with the files `opened` found.
    /// Its own rc was read just now, whatever an earlier project there read; any
    /// other file read before stays as it was, as the other projects have it. One
    /// that the new project found changed is forgotten: the projects differ in it,
    /// so the next look reads it for all.
    pub(in crate::app) fn note_opened(&mut self, dir: &Path, opened: Look) {
        let Some(Look(read)) = &mut self.read else {
            return;
        };
        let home = crate::config::home_dir();
        let own = dir.join(".spycrc.toml");
        for (path, found) in opened.0 {
            match read.binary_search_by(|(p, _)| p.cmp(&path)) {
                Err(at) => read.insert(at, (path, found)),
                Ok(at) if path == own && home.as_deref() != Some(dir) => read[at].1 = found,
                Ok(at) if read[at].1 != found => {
                    read.remove(at);
                }
                Ok(_) => {}
            }
        }
    }

    /// Whether what was read last is what `look` found.
    fn has_read(&self, look: &Look) -> bool {
        (self.read.as_ref()).is_some_and(|read| look.0.iter().all(|file| read.0.contains(file)))
    }
}

impl App {
    pub(super) fn look_at_config(&self) -> Look {
        let answered = self.state.open_projects();
        let answered = answered.filter(|p| !p.waits_for_config());
        let mut paths = super::config_paths_of(answered.map(|p| (p.start_dir.clone(), p.label())));
        let sources = self.state.open_projects().flat_map(|p| &p.config.sources);
        paths.extend(sources.cloned());
        // A project's file of the user's that has gone since is no longer listed.
        let read = self.view.config_reads.read.iter().flat_map(|look| &look.0);
        let dir = project_file::dir();
        let listed = |path: &&PathBuf| dir.is_some() && path.parent() == dir.as_deref();
        paths.extend(read.map(|(path, _)| path).filter(listed).cloned());
        Look::at(paths, project_file::scan())
    }

    /// Read the config files the watcher told of, `heard` in this pass or
    /// before, once they are whole. Whether they were read, for a redraw.
    pub(in crate::app) fn settle_config(
        &mut self,
        heard: bool,
        now: Instant,
        ctx: &mut RunCtx,
    ) -> bool {
        match &self.view.config_reads.waits {
            None if heard => {
                let look = self.look_at_config();
                self.look_again(look, now, ctx);
                return false;
            }
            Some((_, due)) if now >= *due => {}
            _ => return false,
        }
        let look = self.look_at_config();
        let waited = self.view.config_reads.waits.take();
        if waited.is_none_or(|(before, _)| before != look) {
            self.look_again(look, now, ctx);
            return false;
        }
        ctx.scheduler.disarm(Deadline::ConfigWhole);
        if self.view.config_reads.has_read(&look) {
            return false;
        }
        let read = self.read_configs();
        // A save that began under the read may have been read in part.
        let after = self.look_at_config();
        if after != look {
            self.look_again(after, now, ctx);
            return false;
        }
        self.adopt_reads(read, look);
        true
    }

    fn look_again(&mut self, look: Look, now: Instant, ctx: &mut RunCtx) {
        let due = now + MOMENT;
        self.view.config_reads.waits = Some((look, due));
        ctx.scheduler.arm(Deadline::ConfigWhole, due);
    }
}
