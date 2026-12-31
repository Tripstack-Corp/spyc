//! `gf`, `gF`, `J` and `^a u` on a path of a remote host's (#2182): what a tab
//! there printed, or `<host>:<path>` typed at `J`.
//!
//! The path is made whole on the host, a relative one in the folder the tab's
//! program is in there, and looked for in two places. Where the host's `map`
//! names a file here that is there, that file opens as any here does. Else the
//! host is asked (`remote::files`) and its file is shown (`far_shown`), by the
//! host's name. A file here is never opened for having the same path.
//!
//! It is an opening of the list's like any other (`opening`), so the read is
//! on a worker, the prompt row says what it waits for and `Esc` gives it up.
//! Its `ssh` then ends too: the [`Opening`](crate::app::state::folder::Opening)
//! holds what it watches. A large file shows as soon as it has come, and gets
//! its colours and its other side behind, as one here does
//! (`pager_handler::loading`).

use std::cell::{LazyCell, RefCell};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};

use anyhow::{Result, anyhow, bail};

use super::{After, Bases, FarFile, Seek, Want};
use crate::app::App;
use crate::app::pager_handler::FarLook;
use crate::app::state::typed::unexpandable;
use crate::config::remote_map::PathMap;
use crate::pane::jar::remote::folder::{FarFolder, whole_there};
use crate::pane::pathref::{PathRef, every_path_ref, named_refs};
use crate::remote::files::{self, Answer, Ask, Tell};
use crate::remote::ssh;
use crate::shell::PanePath;

/// What is looked for.
#[derive(Debug)]
pub(in crate::app) enum Sought {
    /// The newest path in what the tab printed.
    Newest(Vec<String>),
    /// This one, as it was picked or typed.
    This(String),
}

/// Where a [`FarSeek`] leads.
struct Led {
    to: Leads,
    /// A newer file it passed by, to be said, since an older one opens.
    passed: Option<String>,
}

/// The paths there to look for, the first to try first.
struct Named {
    refs: Vec<PathRef>,
    /// The first that isn't among them.
    skipped: Option<Skipped>,
}

/// A path the tab printed that its host isn't asked for.
struct Skipped {
    raw: String,
    /// How many of [`Named::refs`] were printed after it.
    newer: usize,
    cause: Skip,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Skip {
    /// It is a relative one, and no folder is known for it.
    NoFolder,
    /// It holds characters that don't show.
    Unshown,
}

impl Skipped {
    fn shown(&self) -> String {
        spyc_jar::clean::shown_path(&self.raw, spyc_jar::client::SHOWN_AT_MOST)
    }

    /// Said when nothing opens.
    fn alone(&self, host: &str) -> String {
        match self.cause {
            Skip::NoFolder => format!(
                "spyc can't tell which folder on {host} {} starts from. A path from `/` or `~/` \
                 can be read",
                self.shown()
            ),
            Skip::Unshown => unshown(host),
        }
    }

    /// Said of the older path that opens on `host` or by its map.
    fn passed_by(&self, host: &str) -> String {
        let raw = self.shown();
        match self.cause {
            Skip::NoFolder => format!(
                "this is an older path: spyc can't tell which folder on {host} {raw} starts from"
            ),
            Skip::Unshown => format!(
                "this is an older path: {raw} holds characters that don't show, so {host} isn't \
                 asked for it"
            ),
        }
    }
}

/// Why nothing opens for a path there that can't be shown as itself.
fn unshown(host: &str) -> String {
    format!("that path holds characters that don't show, so {host} isn't asked for it")
}

/// A look for a path on a host, for a worker.
#[derive(Debug)]
pub(in crate::app) struct FarSeek {
    host: String,
    folder: FarFolder,
    map: PathMap,
    sought: Sought,
    bases: Bases,
    look: FarLook,
    wanted: Weak<()>,
    tell: Tell,
}

/// What a list's opening keeps of a [`FarSeek`].
pub(in crate::app) struct FarWant {
    /// What is opening, as the user is told of it.
    pub shown: String,
    /// The read, and the building of the view, end once nobody holds this.
    _wanted: Arc<()>,
}

impl FarWant {
    pub(super) const fn new(shown: String, wanted: Arc<()>) -> Self {
        Self {
            shown,
            _wanted: wanted,
        }
    }
}

/// Where a path of a host's leads.
pub(in crate::app) enum Leads {
    /// To a file or folder here, by the host's map.
    Here(PathRef),
    /// To this file there.
    There(PathRef, Answer),
}

/// `host:path`, with its line if it has one.
fn shown_at(host: &str, at: &PathRef) -> String {
    let path = at.path.display();
    at.line.map_or_else(
        || format!("{host}:{path}"),
        |line| format!("{host}:{path}:{line}"),
    )
}

impl FarSeek {
    /// Look for the path, `ask`ing for the file's bytes too or not. Blocks for
    /// as long as the host takes, up to the limit of each step.
    fn look_for(&self, ask: Ask) -> Result<Led> {
        let host = &self.host;
        // A host the user has disconnected may be connected for a while yet: it
        // isn't asked, and an answer lost by that isn't one the link lost.
        let cut_off = || ssh::hosts().is_cut_off(host);
        let led = (!cut_off()).then(|| self.look_there(ask));
        match led {
            Some(led) if led.is_ok() || !cut_off() => led,
            _ => bail!("you disconnected {host}: :remote connect {host} first, to read its files"),
        }
    }

    /// [`Self::look_for`], over the connection there is.
    fn look_there(&self, ask: Ask) -> Result<Led> {
        let host = &self.host;
        let Some((link, ready)) = ssh::hosts().connected(host) else {
            bail!(
                "spyc has no link to {host} now, so its files can't be read: try again once a tab \
                 there has one, or after :remote connect {host}"
            );
        };
        let Named { refs, skipped } = self.named_there(&ready.home)?;
        let here = |at: &PathRef| {
            let path = self.map.to_local(at.path.to_str()?)?;
            path.exists().then_some(PathRef {
                path,
                line: at.line,
            })
        };
        // A file before anything else, there as well: a shell's prompt names
        // the folder it is in, and a command `/dev/null`.
        let file_here = (refs.iter().enumerate())
            .find_map(|(i, at)| Some((i, here(at).filter(|at| !at.path.is_dir())?)));
        let newer = &refs[..file_here.as_ref().map_or(refs.len(), |(i, _)| *i)];
        let paths: Vec<&Path> = newer.iter().map(|at| at.path.as_path()).collect();
        let files::Reply { answer, unreadable } =
            files::ask(&link, host, &paths, ask, &self.wanted, &self.tell)?;
        // What was picked or typed names one file, so nothing is passed by.
        let shut = unreadable.filter(|_| matches!(self.sought, Sought::Newest(_)));
        let shut_path = shut.map(|at| newer[at].path.display());
        // Of the two it may have passed by, the newer one is said.
        let passed_before = |opened: usize| {
            let first = shut.unwrap_or(opened);
            let skipped = skipped.as_ref().filter(|skipped| skipped.newer <= first);
            skipped.map(|skipped| skipped.passed_by(host)).or_else(|| {
                let path = shut_path.as_ref()?;
                Some(format!(
                    "this is an older path: {host}:{path} can't be read by your user there"
                ))
            })
        };
        if let Answer::File { at, .. } | Answer::Picture { at, .. } = answer {
            let passed = passed_before(at);
            let to = Leads::There(newer[at].clone(), answer);
            return Ok(Led { to, passed });
        }
        if let Some((at, file)) = file_here {
            let passed = passed_before(at);
            let to = Leads::Here(file);
            return Ok(Led { to, passed });
        }
        // The file is what was looked for, whatever folder is newer.
        if let Some(path) = shut_path {
            bail!("{host}:{path} can't be read by your user there");
        }
        let folder_here = (refs.iter().enumerate()).find_map(|(i, at)| Some((i, here(at)?)));
        if let Some((at, folder)) = folder_here {
            let passed = passed_before(at);
            let to = Leads::Here(folder);
            return Ok(Led { to, passed });
        }
        Err(self.nothing_opens(&refs, skipped.as_ref(), &answer))
    }

    /// Why none of `refs` opens, with `answer` what is at the first there.
    fn nothing_opens(
        &self,
        refs: &[PathRef],
        skipped: Option<&Skipped>,
        answer: &Answer,
    ) -> anyhow::Error {
        let host = &self.host;
        let found = match *answer {
            Answer::Folder(at) => Some((at, "is a folder: `:cd` with that shows it in the list")),
            Answer::Other(at) => Some((
                at,
                "is a device, a pipe or a socket, so spyc doesn't read it",
            )),
            Answer::BrokenLink(at) => Some((at, "is a link that leads nowhere")),
            Answer::Unreadable(at) => Some((at, "can't be read by your user there")),
            Answer::File { .. } | Answer::Picture { .. } | Answer::Nothing => None,
        };
        // What it passed by may be the file, unless something newer is there.
        let before = found.map_or(refs.len(), |(at, _)| at);
        if let Some(skipped) = skipped.filter(|skipped| skipped.newer <= before) {
            return anyhow!(skipped.alone(host));
        }
        match (found, &self.sought, refs.last()) {
            (Some((at, what)), ..) => anyhow!("{host}:{} {what}", refs[at].path.display()),
            (None, Sought::This(_), Some(at)) => {
                anyhow!("{host}:{} isn't there", at.path.display())
            }
            _ => anyhow!("no path this tab printed is on {host}"),
        }
    }

    /// The paths there that were printed or typed.
    fn named_there(&self, home: &str) -> Result<Named> {
        let host = &self.host;
        // Asked of the tab's jar only once a relative path wants it.
        let folder = LazyCell::new(|| self.folder.now(home));
        let whole = |raw: &str| whole_there(raw, home, || folder.as_ref().ok().cloned());
        let lines = match &self.sought {
            Sought::Newest(lines) => lines,
            Sought::This(text) => {
                let refs = named_refs(text, whole);
                if refs.iter().any(|at| !files::askable(&at.path)) {
                    bail!(unshown(host));
                }
                if refs.is_empty() {
                    self.placed_by(&folder)?;
                }
                let skipped = None;
                return Ok(Named { refs, skipped });
            }
        };
        // Those to ask for before the first that can't be.
        let before = RefCell::new((HashSet::new(), None::<Skipped>));
        let refs = every_path_ref(lines, files::MOST_PATHS, |raw, guess| {
            let path = whole(raw);
            let cause = match &path {
                Some(path) if files::askable(path) => None,
                Some(_) => Some(Skip::Unshown),
                None => Some(Skip::NoFolder),
            };
            let (asked, skipped) = &mut *before.borrow_mut();
            if skipped.is_none() {
                match (&path, cause) {
                    (Some(path), None) => _ = asked.insert(path.clone()),
                    (_, Some(cause)) if !guess => {
                        *skipped = Some(Skipped {
                            raw: raw.to_string(),
                            newer: asked.len(),
                            cause,
                        });
                    }
                    _ => {}
                }
            }
            path.filter(|_| cause.is_none())
        });
        let (_, skipped) = before.into_inner();
        if refs.is_empty() {
            match skipped.as_ref().map(|skipped| skipped.cause) {
                Some(Skip::Unshown) => bail!(unshown(host)),
                _ => self.placed_by(&folder)?,
            }
        }
        Ok(Named { refs, skipped })
    }

    /// An error when no `folder` is known for a relative path.
    fn placed_by(&self, folder: &Result<PathBuf>) -> Result<()> {
        let Err(why) = folder else { return Ok(()) };
        bail!(
            "spyc can't tell which folder on {} this path starts from: {why:#}. One from `/` or \
             `~/` can be read",
            self.host
        )
    }

    /// Have the read `tell` how much of a picture has come.
    pub(in crate::app) fn tells(&mut self, tell: Tell) {
        self.tell = tell;
    }

    /// Where it leads, a file there read and made ready to show.
    pub(in crate::app) fn follow(self) -> Result<FarPlace> {
        let Led { to, passed } = self.look_for(Ask::Bytes)?;
        let named = |at| (&*self.host, at);
        Ok(match to {
            Leads::Here(at) => FarPlace::Here {
                at,
                bases: self.bases,
                passed,
            },
            Leads::There(at, Answer::File { bytes, more, .. }) => {
                let (look, wanted) = (&self.look, &self.wanted);
                let said = (at.line, passed);
                let named = named(&*at.path);
                FarPlace::There(FarFile::page(named, (bytes, more), look, wanted, said)?)
            }
            Leads::There(at, Answer::Picture { bytes, .. }) => {
                let named = named(&*at.path);
                FarPlace::There(FarFile::picture(named, bytes, &self.look, passed))
            }
            Leads::There(..) => bail!("{} sent no file", self.host),
        })
    }

    /// What `J` offers: the file here the host's `map` names, else the path by
    /// the host's name. `here` spells one that is here.
    pub(in crate::app) fn offer(&self, here: impl Fn(&Path) -> String) -> Option<String> {
        Some(match self.look_for(Ask::WhatIsThere).ok()?.to {
            Leads::Here(at) => here(&at.path),
            Leads::There(at, _) => shown_at(&self.host, &at),
        })
    }
}

/// Where a [`FarSeek`] led, a file there read.
pub(in crate::app) enum FarPlace {
    Here {
        at: PathRef,
        bases: Bases,
        /// A newer file there was passed by, to be said.
        passed: Option<String>,
    },
    There(FarFile),
}

impl App {
    /// The active tab's host and its program's folder there, when the tab is
    /// on another host.
    fn active_far_folder(&self) -> Option<(String, FarFolder)> {
        let tabs = self.runtime.project().pane_tabs.as_ref()?;
        let far = tabs.active_info().far.as_ref()?;
        Some((far.host.clone(), far.folder()))
    }

    fn far_map(&self, host: &str) -> PathMap {
        let maps = &self.state.active_project().config.remote.maps;
        maps.get(host).cloned().unwrap_or_default()
    }

    /// A look for `sought` in the active tab, on another host; `None` in a tab
    /// of this machine's. What it returns beside it keeps it going.
    pub(in crate::app) fn far_seek(&self, sought: Sought) -> Option<(FarSeek, Arc<()>)> {
        let (host, folder) = self.active_far_folder()?;
        Some(self.far_seek_on(host, folder, sought))
    }

    /// How a file of `host`'s is to look in the pager.
    pub(super) fn far_look(&self, host: &str) -> FarLook {
        FarLook {
            production: self.is_production(host),
            theme: self.view.theme.clone(),
            rendered: self.state.active_project().config.markdown.open_as_rendered,
            wrap: crate::ui::pager::centered_body_width(self.view.term_size.0),
        }
    }

    fn far_seek_on(&self, host: String, folder: FarFolder, sought: Sought) -> (FarSeek, Arc<()>) {
        let wanted = Arc::new(());
        let look = self.far_look(&host);
        let seek = FarSeek {
            map: self.far_map(&host),
            host,
            folder,
            sought,
            // Only a file here goes by them, whose path is whole.
            bases: self.printed_bases(PathBuf::new()),
            look,
            wanted: Arc::downgrade(&wanted),
            tell: Tell::default(),
        };
        (seek, wanted)
    }

    /// The opening that `seek` is.
    fn far_want(
        (seek, wanted): (FarSeek, Arc<()>),
        after: After,
        err_prefix: &'static str,
    ) -> Want {
        let host = &seek.host;
        let shown = match &seek.sought {
            Sought::Newest(_) => format!("the path the pane printed, on {host}"),
            Sought::This(path) => {
                format!(
                    "{} on {host}",
                    spyc_jar::clean::shown_path(path, spyc_jar::client::SHOWN_AT_MOST)
                )
            }
        };
        Want {
            after,
            far: Some(FarWant::new(shown, wanted)),
            ..Want::new(PathBuf::new(), Seek::Far(Box::new(seek)), err_prefix)
        }
    }

    /// Open a path the active tab shows, on another host. Whether it is one
    /// there.
    pub(super) fn opens_far(
        &mut self,
        sought: Sought,
        after: After,
        err_prefix: &'static str,
    ) -> bool {
        let Some(seek) = self.far_seek(sought) else {
            return false;
        };
        self.open_from_pane(Self::far_want(seek, after, err_prefix));
        true
    }

    /// `target` typed at `J` as a path on a host spyc knows, `<host>:<path>`: a
    /// relative one from the active tab's program's folder when the tab is on
    /// that host, else from the home there. A name that the list shows isn't one.
    ///
    /// The error says why the host isn't asked. A whole path is taken as it is:
    /// a tab there may have printed it, with a `$` in a name.
    pub(super) fn far_jump(&self, target: &str) -> Result<Option<Want>, String> {
        let Some((host, path)) = target.split_once(':') else {
            return Ok(None);
        };
        let folder = (self.active_far_folder())
            .filter(|(active, _)| active == host)
            .map(|(_, folder)| folder);
        let known = folder.is_some() || self.alias_of(host).is_some();
        if !known || self.state.lists_first_of(Path::new(target)) {
            return Ok(None);
        }
        // Nothing is the home there, as at `:cd`, by the link there is.
        if path.is_empty() {
            return Ok(Some(self.home_on(host, "jump")));
        }
        if let Some(why) = unexpandable(host, path).filter(|_| !path.starts_with('/')) {
            return Err(format!("jump: {why}"));
        }
        let folder = folder.unwrap_or(FarFolder::Home);
        let seek = self.far_seek_on(host.to_string(), folder, Sought::This(path.to_string()));
        Ok(Some(Self::far_want(seek, After::Stay, "jump")))
    }

    /// `paths`, this machine's, as the active tab's program has them: as they
    /// are in a tab of this machine's, and through its host's `map` in one on
    /// another. The error says which has no name there.
    pub(in crate::app) fn as_the_tab_has(
        &self,
        paths: Vec<PanePath>,
    ) -> Result<Vec<PanePath>, String> {
        let Some(host) = self.active_far_host() else {
            return Ok(paths);
        };
        let map = self.far_map(host);
        let there = |p: PanePath| match map.to_remote(&p.path) {
            Some(path) => Ok(PanePath {
                path: path.into(),
                is_dir: p.is_dir,
            }),
            None => Err(format!(
                "not typed: this tab is on {host}, and no `map` in [remote.hosts.{host}] says \
                 where {} is there",
                crate::paths::display_tilde(&p.path)
            )),
        };
        paths.into_iter().map(there).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Once a tab printed `lines`, `/srv/old.rs` among them, and its program's
    /// folder can't be told: the path that is said to be passed by when that
    /// file opens.
    fn passed_by(lines: &[&str]) -> Option<String> {
        let app = App::test_app(std::env::temp_dir());
        let lines = lines.iter().map(ToString::to_string).collect();
        let (seek, _wanted) = app.far_seek_on("host".into(), no_folder(), Sought::Newest(lines));
        let named = seek.named_there("/home/me").unwrap();
        let old = |at: &PathRef| at.path == Path::new("/srv/old.rs");
        let opened = named.refs.iter().position(old).expect("it is looked for");
        let skipped = named.skipped.filter(|skipped| skipped.newer <= opened);
        skipped.map(|skipped| skipped.raw)
    }

    fn no_folder() -> FarFolder {
        FarFolder::OfProgram {
            socket: "/run/user/1/gone.sock".into(),
            host: "host".into(),
            dirs: Some(vec!["/nowhere".into()]),
        }
    }

    /// The end of a row and the start of the next are tried as one path, in
    /// case it was wrapped there. That one was never printed as such, so it
    /// isn't said to be passed by.
    #[test]
    fn only_a_path_that_was_printed_is_said_to_be_passed_by() {
        for (lines, passed) in [
            (&["cat word", "/srv/old.rs:1"][..], None),
            (&["cat caf\u{fffd}.txt", "/srv/old.rs:1"], None),
            (&["new.rs", "/srv/old.rs:1"], None),
            (&["/srv/old.rs:1", "new.rs"], Some("new.rs")),
            (&["/srv/old.rs:1", "/a\u{202e}.rs"], Some("/a\u{202e}.rs")),
            (&["/srv/old.rs:1", "caf\u{fffd}", "new.rs"], Some("new.rs")),
        ] {
            assert_eq!(passed_by(lines).as_deref(), passed, "{lines:?}");
        }
    }
}
