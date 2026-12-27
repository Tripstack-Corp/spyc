//! When a change heard of a config file counts (#2727). An editor that moves
//! the old file away, empties it or writes it in pieces leaves a moment when
//! it lacks settings, and the watcher may tell of just that moment. So what
//! the loop hears of is looked at twice, [`MOMENT`] apart, and read once two
//! looks agree: a file still changing is waited for, and one that stays gone,
//! empty or broken counts. A look the last read had already seen reads
//! nothing, so a file told of again is not said again.
//!
//! `^R` and spyc's own writes read at once ([`App::reload_config`]).

use std::io::{ErrorKind, Read as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use crate::app::{App, Deadline, RunCtx};

/// How long a file must stay as it is. Longer than an editor takes between
/// emptying a file, or moving it away, and writing the new one.
const MOMENT: Duration = Duration::from_millis(250);

/// The files a reload reads, as one look found them.
#[derive(PartialEq, Eq)]
pub(super) struct Look(Vec<(PathBuf, Found)>);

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
    /// What the last reload read.
    pub(super) read: Option<Look>,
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

impl App {
    pub(super) fn look_at_config(&self) -> Look {
        let mut paths = self.candidate_config_paths();
        let sources = self.state.open_projects().flat_map(|p| &p.config.sources);
        paths.extend(sources.cloned());
        let files = crate::config::project_file::scan();
        paths.extend(files.into_iter().map(|file| file.path));
        paths.sort();
        paths.dedup();
        let look = |path: PathBuf| {
            let found = found_at(&path);
            (path, found)
        };
        Look(paths.into_iter().map(look).collect())
    }

    /// Read the config files the watcher told of, `heard` in this pass or
    /// before, once they are whole. Whether they were read, for a redraw.
    pub(in crate::app) fn settle_config(
        &mut self,
        heard: bool,
        now: Instant,
        ctx: &mut RunCtx,
    ) -> bool {
        match &self.runtime.config_reads.waits {
            None if heard => {
                let look = self.look_at_config();
                self.look_again(look, now, ctx);
                return false;
            }
            Some((_, due)) if now >= *due => {}
            _ => return false,
        }
        let look = self.look_at_config();
        let waited = self.runtime.config_reads.waits.take();
        if waited.is_none_or(|(before, _)| before != look) {
            self.look_again(look, now, ctx);
            return false;
        }
        ctx.scheduler.disarm(Deadline::ConfigWhole);
        if self.runtime.config_reads.read.as_ref() == Some(&look) {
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
        self.runtime.config_reads.waits = Some((look, due));
        ctx.scheduler.arm(Deadline::ConfigWhole, due);
    }
}
