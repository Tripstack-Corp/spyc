//! One read of an archive at a time. A request for an archive whose read is
//! running joins that read, and is served once it lands. A compressed tar is
//! extracted as it is read, into a staging tree every read of it shares, so a
//! second read landing after the first would rewrite every member, an edit
//! the user saved in between included.

use std::path::{Path, PathBuf};

use super::display_name;
use crate::app::archive_ops::ArchiveOutcome;
use crate::app::archive_route::shown_kind;
use crate::app::state::ProjectId;
use crate::app::{App, Effect, Mode, Prompt, PromptKind};
use crate::fs::EntryKind;

/// A request that joined a read in flight (`Runtime::archive_reads`): the
/// project it came from, and the effect it held back for the mount, `None`
/// to enter it.
#[derive(Debug)]
pub(in crate::app) struct Joined {
    project: ProjectId,
    then: Option<Box<Effect>>,
}

/// An archive's question before it opens, until it is asked. It waits for the list to have the
/// keys, as `Enter` is a yes and what is typed in a pane may hold one.
#[derive(Debug)]
pub(in crate::app) struct WaitsToAsk {
    project: ProjectId,
    path: PathBuf,
    question: String,
    /// What waits on the mount.
    then: Option<Box<Effect>>,
}

fn waits_to_ask(archive: &Path) -> String {
    format!("{} waits to ask before it opens", display_name(archive))
}

impl App {
    /// The archive at `path` asks `question` before it opens, in the project in view, once
    /// its turn comes ([`Self::offer_waiting_mount`]). One opened again meanwhile asks once,
    /// for what was wanted of it last, and so does one whose question is up.
    pub(super) fn hold_mount_question(
        &mut self,
        path: PathBuf,
        question: String,
        then: Option<Box<Effect>>,
    ) {
        if let Mode::Prompting(up) = &self.state.mode
            && matches!(&up.kind, PromptKind::ArchiveMountConfirm { path: asked } if *asked == path)
        {
            self.runtime.archive_mount_then = then.map(|effect| (path, effect));
            return;
        }
        let project = self.state.active;
        if !self.list_has_the_keys() {
            self.state.flash_info(waits_to_ask(&path));
        }
        let asks = WaitsToAsk {
            project,
            path,
            question,
            then,
        };
        let waiting = &mut self.runtime.archive_asks;
        match (waiting.iter_mut()).find(|w| w.project == project && w.path == asks.path) {
            Some(same) => *same = asks,
            None => waiting.push(asks),
        }
    }

    /// The prompt row's line for a question that waits in this project.
    pub(in crate::app) fn mount_notice(&self) -> Option<String> {
        let mut waiting = self.runtime.archive_asks.iter();
        let asks = waiting.find(|asks| asks.project == self.state.active)?;
        Some(waits_to_ask(&asks.path))
    }

    /// Ask the first question that waits in this project, once the list has the keys.
    /// Whether it asked. Those of a project that closed are dropped, and said to be.
    pub(super) fn offer_waiting_mount(&mut self) -> bool {
        let closed = |app: &Self| {
            let mut waiting = app.runtime.archive_asks.iter();
            waiting.position(|asks| !app.state.has_project(asks.project))
        };
        while let Some(n) = closed(self) {
            let WaitsToAsk { project, path, .. } = self.runtime.archive_asks.remove(n);
            let name = display_name(&path);
            self.land_closed(project, |app| {
                app.state
                    .flash_error(format!("{name} wasn't opened: its project closed"));
            });
        }
        if self.state.in_background || !self.list_has_the_keys() {
            return false;
        }
        let active = self.state.active;
        let waiting = &mut self.runtime.archive_asks;
        let Some(n) = waiting.iter().position(|asks| asks.project == active) else {
            return false;
        };
        let WaitsToAsk {
            path,
            question,
            then,
            ..
        } = waiting.remove(n);
        // A `PromptKind` is plain data, so what waits on the mount waits here until the
        // answer comes back.
        self.runtime.archive_mount_then = then.map(|effect| (path.clone(), effect));
        let question = format!("{}: {question} [Y/n] ", display_name(&path));
        let kind = PromptKind::ArchiveMountConfirm { path };
        self.state.mode = Mode::Prompting(Prompt::simple(kind, question));
        true
    }

    /// Whether a read of `read`, the path an archive's bytes come from, is in
    /// flight.
    pub(super) fn is_reading(&self, read: &Path) -> bool {
        self.runtime.archive_reads.contains_key(read)
    }

    /// Whether an archive in the staging tree `staging` is being read.
    pub(super) fn is_reading_in(&self, staging: &Path) -> bool {
        let mut reads = self.runtime.archive_reads.keys();
        reads.any(|read| read.starts_with(staging))
    }

    /// Whether one of `dirs` is in an archive that isn't open, saying so when it is:
    /// one being read again after its write, or that couldn't be. A column stays in it
    /// meanwhile, and its paths name the archive outside it, if that is open, so what
    /// the user asks for there would be done to that one.
    pub(super) fn refuse_in_closed(&mut self, dirs: &[PathBuf]) -> bool {
        let mounts = &self.state.mounts;
        let why = dirs.iter().find_map(|dir| {
            if let Some(at) = mounts.read_again_at(dir) {
                let name = display_name(at);
                return Some(format!(
                    "archive: {name} is being read after its write — try again in a moment"
                ));
            }
            let (mount, inner) = mounts.resolve(dir)?;
            let ends = inner.match_indices('/').map(|(at, _)| at);
            let file = ends.chain([inner.len()]).map(|end| &inner[..end]);
            let is_file = |at: &&str| {
                let kind = shown_kind(mount, at);
                matches!(kind, Some(EntryKind::File | EntryKind::Executable))
            };
            let name = file.into_iter().find(is_file)?;
            let name = display_name(&mount.index.mount_path(name));
            Some(format!(
                "archive: {name} isn't open — leave it (u) and open it again"
            ))
        });
        let refused = why.is_some();
        if let Some(why) = why {
            self.state.flash_error(why);
        }
        refused
    }

    /// Record that a read of `read` starts.
    pub(super) fn start_read(&mut self, read: &Path) {
        self.runtime
            .archive_reads
            .entry(read.to_path_buf())
            .or_default();
    }

    /// Join the read of `read` in flight from the active project, saying the
    /// archive is being read.
    pub(super) fn join_read(&mut self, read: &Path, then: Option<Box<Effect>>) {
        let project = self.state.active;
        if let Some(joined) = self.runtime.archive_reads.get_mut(read) {
            joined.push(Joined { project, then });
        }
        self.state
            .flash_progress(format!("reading {}…", display_name(read)));
    }

    /// The requests that joined the read `outcome` ends, if it ends one.
    pub(super) fn finish_read(&mut self, outcome: &ArchiveOutcome) -> Option<Vec<Joined>> {
        let read: &PathBuf = match outcome {
            ArchiveOutcome::Mounted { index, .. } => {
                index.source.as_ref().unwrap_or(&index.archive)
            }
            ArchiveOutcome::NeedsConfirm { path, .. }
            | ArchiveOutcome::NotAnArchive { path, .. }
            | ArchiveOutcome::Failed { path, .. } => path,
            _ => return None,
        };
        self.runtime.archive_reads.remove(read.as_path())
    }

    /// Serve what joined a read that has landed, each in its own project:
    /// `mounted` is the archive it mounted, `None` when it ended otherwise.
    /// A mount is entered, and work held back for it runs in the project in
    /// view; in another, that work would act on the view in front of the
    /// user, so it is dropped and said so, as a landing there drops it. A read
    /// that ended without a mount says why through the request that started it
    /// (an error, a question, or the file opened as itself), and its joiners
    /// are let go.
    pub(super) fn serve_joined(
        &mut self,
        joined: Vec<Joined>,
        mounted: Option<&Path>,
    ) -> Vec<Effect> {
        let mut effects = Vec::new();
        for Joined { project, then } in joined {
            self.state.clear_progress_flash_of(project);
            let Some(archive) = mounted else {
                continue;
            };
            match then {
                None => {
                    self.land_in(project, |app| app.enter_mount(archive));
                }
                Some(effect) if project == self.state.active => effects.push(*effect),
                Some(_) => {
                    self.land_in(project, |app| {
                        app.state.flash_error(
                            "what was waiting on the archive was dropped; run it again there",
                        );
                    });
                }
            }
        }
        effects
    }
}
