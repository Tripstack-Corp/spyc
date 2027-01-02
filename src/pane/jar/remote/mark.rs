//! What a remote tab last named on its host, on disk before anything is sent
//! there: a spyc that dies between a start and its next save leaves a session
//! that names no jar, or the one before, and a restore that went by it would
//! start a second program beside the first (SPYC-TRAP `remote-start-once`).
//!
//! One file for each tab, in `remote-tabs/` beside the jars' tokens, named by
//! the tab's id, which a restart and a restore of a remote tab keep. It goes
//! with the jar it names, once that has gone.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::Context as _;
use serde::{Deserialize, Serialize};

use super::{FarTab, forwards};
use crate::pane::jar::{Place, not_started, place};
use crate::state::sessions::SavedRemote;

/// The marks' directory, in the state directory.
const DIR: &str = "remote-tabs";

fn path(place: &Place, tab: &str) -> Option<PathBuf> {
    path_beside(&place.tokens, tab)
}

fn path_beside(tokens: &Path, tab: &str) -> Option<PathBuf> {
    let state = tokens.parent()?;
    Some(state.join(DIR).join(place::short_name(tab)))
}

/// One tab's mark: the jar its last start named, and what was sent to run in it.
/// A program is opened from its host's list by these, never by the host's word for
/// them, since `^a R` runs them later.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Mark {
    #[serde(flatten)]
    pub(super) named: SavedRemote,
    #[serde(default)]
    pub(super) tab: String,
    #[serde(default)]
    pub(super) command: String,
    #[serde(default)]
    pub(super) cwd: String,
}

impl Mark {
    /// The mark of a start of `tab` that runs `command` in the jar at `socket`.
    pub(super) fn of_start(tab: &FarTab, socket: &str, command: &str) -> Self {
        Self {
            named: SavedRemote {
                host: tab.host.clone(),
                instance: String::new(),
                socket: socket.to_string(),
            },
            tab: tab.id.clone(),
            command: command.to_string(),
            cwd: tab.starts_in().to_string_lossy().into_owned(),
        }
    }

    fn read(path: &Path, host: &str) -> Option<Self> {
        let said = crate::state::private::read(path).ok()?;
        let mark = serde_json::from_slice::<Self>(&said).ok()?;
        let named = &mark.named;
        (named.is_whole() && named.host == host && !named.socket.is_empty()).then_some(mark)
    }
}

/// Keep `mark` as what its tab last started.
pub(super) fn keep(place: &Place, mark: &Mark) -> anyhow::Result<()> {
    let path = path(place, &mark.tab).context("no state directory for a remote tab's start")?;
    let said = serde_json::to_vec(mark)?;
    crate::state::private::write(&path, &said).with_context(|| format!("write {}", path.display()))
}

/// Refused, naming the folder, where nothing could be kept of a start on
/// another host, its token, who keeps that or its mark, or where its forwards
/// can't listen. Asked in the tab's `place`, or this user's when `None`, before
/// a restart takes the tab's connection, which ends the program there: unlike a
/// tab's on this machine, its worker may look again only after that.
pub fn takes_a_far_start(place: Option<&Place>) -> anyhow::Result<()> {
    let forwards = match place {
        Some(place) => forwards::made(&place.dirs)?,
        None => forwards::made(&place::this_users_dirs())?,
    };
    not_started::bindable_in(&forwards, "")?;
    not_started::writable(&forwards)?;
    not_started::takes_a_token(place)?;
    let tokens = place::tokens_of(place).context("no state directory for a remote tab's start")?;
    let dir = tokens.with_file_name(DIR);
    crate::state::private::takes_a_file(&dir)
        .map_err(|e| not_started::takes_nothing(&dir, &e.into()))
}

/// What the tab `tab` last started on `host`, if anything is kept of it.
pub(super) fn of(place: &Place, tab: &str, host: &str) -> Option<SavedRemote> {
    beside(&place.tokens, tab, host)
}

/// The folder there that start was put in.
pub(super) fn folder_of(place: &Place, tab: &str, host: &str) -> Option<String> {
    Mark::read(&path(place, tab)?, host).map(|mark| mark.cwd)
}

/// What `tab` was last sent to run, where that is in the jar at `socket`.
pub(super) fn command_of(place: &Place, tab: &FarTab, socket: &str) -> Option<String> {
    let mark = Mark::read(&path(place, &tab.id)?, &tab.host)?;
    (mark.named.socket == socket).then_some(mark.command)
}

/// [`of`], the jars' tokens being in `tokens`.
pub(super) fn beside(tokens: &Path, tab: &str, host: &str) -> Option<SavedRemote> {
    Mark::read(&path_beside(tokens, tab)?, host).map(|mark| mark.named)
}

/// The mark of every tab whose last start was on `host`, by its jar's socket there.
pub(super) fn all_on(place: &Place, host: &str) -> HashMap<String, Mark> {
    let dir = place.tokens.parent().map(|state| state.join(DIR));
    let files = dir.and_then(|dir| crate::state::private::list(&dir).ok());
    (files.iter().flatten().filter(|file| file.is_file()))
        .filter_map(|file| Mark::read(&file.path, host))
        .map(|mark| (mark.named.socket.clone(), mark))
        .collect()
}

/// The jar at `socket` has gone: so does what names it.
pub(super) fn forget(place: &Place, tab: &str, host: &str, socket: &str) {
    if of(place, tab, host).is_some_and(|named| named.socket == socket)
        && let Some(path) = path(place, tab)
    {
        let _ = crate::state::private::remove(&path);
    }
}
