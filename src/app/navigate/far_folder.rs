//! `:cd <host>:<folder>`, and moving on from there: a column shows a folder on
//! another host, read only (#2182).
//!
//! It is an opening of the list's like any other (`opening`): the host is asked
//! on a worker, the column stays where it is until the answer is in, and `Esc`
//! gives it up, its `ssh` with it. The answer is a whole folder or a reason
//! (`remote::far_list`), never an empty folder for a lost link.
//!
//! Only a `:cd` that names the host connects it, as `:remote connect` does.
//! Moving about in a column that is there goes by the link there is, or says
//! how to have one.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};

use anyhow::{Result, bail};

use super::{After, FarFile, FarWant, Seek, Want};
use crate::app::App;
use crate::app::pager_handler::{FarLook, build_far_view};
use crate::app::state::Side;
use crate::fs::Listing;
use crate::remote::far_list::{self, Said};
use crate::remote::files::{self, Answer, Ask};
use crate::remote::{Link, Ready, far_path, ssh};

/// What may be at the path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum How {
    Folder,
    /// A file is the answer too, shown in the pager.
    OrFile,
    /// A file is looked for in the list of its folder.
    LeadsTo,
}

/// How to connect a host the user named.
#[derive(Debug)]
struct Way {
    alias: String,
    compression: bool,
}

/// What `:cd <host>:<path>` was given.
#[derive(Debug)]
struct Typed {
    /// The whole of it, which may be the name of a folder here.
    whole: String,
    /// `None` for a host spyc doesn't know.
    way: Option<Way>,
}

/// A look at a path on a host, for a worker.
#[derive(Debug)]
pub(in crate::app) struct FarOpen {
    host: String,
    /// The path there: whole, or as typed after `<host>:`, which starts from
    /// the home there.
    path: PathBuf,
    how: How,
    typed: Option<Typed>,
    look: FarLook,
    wanted: Weak<()>,
}

/// Where a [`FarOpen`] led.
pub(in crate::app) enum FarOpened {
    /// To a folder there, `row` what to put the cursor on.
    Folder {
        listing: Box<Listing>,
        row: Option<PathBuf>,
    },
    File(Box<FarFile>),
    /// To what the user has here by the name they typed.
    Here,
}

/// The host and the path of a `:cd` argument that may name a folder there:
/// `box:/srv`, `box:`. A path here that holds a colon says that it is one with
/// its first name (`./box:`, `/tmp/box:`).
fn host_and_path(typed: &str) -> Option<(&str, &str)> {
    let (host, path) = typed.split_once(':')?;
    let may_be_a_host = !host.is_empty()
        && !host.contains(|c: char| c == '/' || c.is_whitespace())
        && !host.starts_with(['.', '~', '$']);
    may_be_a_host.then_some((host, path))
}

/// `path` as the host is to have it, whose home is `home`.
fn whole(path: &Path, home: &str) -> PathBuf {
    let path = path.strip_prefix("~").unwrap_or(path);
    let whole = Path::new(home).join(path);
    // An empty one leaves a `/` at the end.
    whole.components().collect()
}

impl FarOpen {
    /// Look there. Blocks for as long as the host takes, up to the limit of
    /// each step.
    pub(in crate::app) fn follow(self, here: &Path) -> Result<FarOpened> {
        let on_disk = |_: &Typed| here.symlink_metadata().is_ok();
        if self.typed.as_ref().is_some_and(on_disk) {
            return Ok(FarOpened::Here);
        }
        let led = self.look_there();
        // An answer lost by the user's own disconnect isn't one the link lost.
        if led.is_err() && self.is_cut_off() {
            return self.disconnected();
        }
        led
    }

    /// [`Self::follow`], on the host.
    fn look_there(&self) -> Result<FarOpened> {
        let (link, ready) = self.reach()?;
        let path = whole(&self.path, &ready.home);
        // A file is the likelier, and an answer to that names a folder too.
        if self.how == How::OrFile && files::askable(&path) {
            let ask = files::ask(&link, &self.host, &[&path], Ask::Bytes, &self.wanted)?;
            return match ask.answer {
                Answer::File { bytes, more, .. } => self.paged(&path, bytes, more),
                Answer::Folder(_) => self.list(&link, &ready, &path),
                Answer::Other(_) => self.no(
                    &path,
                    "is a device, a pipe or a socket, so spyc doesn't read it",
                ),
                Answer::BrokenLink(_) => self.no(&path, "is a link that leads nowhere"),
                Answer::Unreadable(_) => self.no(&path, REFUSED),
                Answer::Nothing => self.no(&path, GONE),
            };
        }
        self.list(&link, &ready, &path)
    }

    fn paged(&self, path: &Path, bytes: Vec<u8>, more: bool) -> Result<FarOpened> {
        let named = (&*self.host, path);
        let (view, left) = build_far_view(named, bytes, more, &self.look, &self.wanted)?;
        let line = None;
        Ok(FarOpened::File(Box::new(FarFile { view, line, left })))
    }

    /// The link to the host, made if the user named it.
    fn reach(&self) -> Result<(Link, Ready)> {
        let (hosts, host) = (ssh::hosts(), &self.host);
        let Some(typed) = &self.typed else {
            // Its connection may be there for a while yet, and isn't used.
            if self.is_cut_off() {
                return self.disconnected();
            }
            let Some(standing) = hosts.connected(host) else {
                bail!(
                    "spyc has no link to {host} now: :remote connect {host} makes one, and the \
                     list stays as it is"
                );
            };
            return Ok(standing);
        };
        let Some(way) = &typed.way else {
            let said = |text: &str| spyc_jar::clean::shown_name(text);
            bail!(
                "{} isn't here, and spyc knows no host named {host}: :remote add {host} <ssh \
                 alias> adds one",
                said(&typed.whole),
                host = said(host),
            );
        };
        hosts.ask_for(host);
        super::super::remote_tabs::note_way(host, &way.alias, way.compression);
        // `Esc` ends a login under way.
        let wanted = self.wanted.clone();
        let _asking = spyc_jar::client::rest::while_wanted(move || wanted.strong_count() > 0);
        match hosts.reach(host) {
            Ok(standing) => Ok(standing),
            Err(why) if why.would_ask() => bail!(
                "{host}: {why}. Log in once with `ssh {}` in a terminal, then try again",
                spyc_jar::clean::shown_name(&way.alias)
            ),
            Err(why) => bail!("{host}: {why}"),
        }
    }

    /// Whether the user has disconnected the host.
    fn is_cut_off(&self) -> bool {
        ssh::hosts().is_cut_off(&self.host)
    }

    fn disconnected<T>(&self) -> Result<T> {
        let host = &self.host;
        bail!("you disconnected {host}: :remote connect {host} first, to look at its files")
    }

    fn list(&self, link: &Link, ready: &Ready, path: &Path) -> Result<FarOpened> {
        let ask = |path: &Path| far_list::ask(link, ready, &self.host, path, &self.wanted);
        let (said, row) = match (ask(path)?, path.parent(), path.file_name()) {
            (Said::NotAFolder, Some(parent), Some(name)) if self.how == How::LeadsTo => {
                (ask(parent)?, Some(name))
            }
            (said, ..) => (said, None),
        };
        let folder = match said {
            Said::Folder(folder) => folder,
            // `follow` asks for the folder where it can't ask for a file.
            Said::NotAFolder if self.how == How::OrFile && !files::askable(path) => {
                return self.no(
                    path,
                    "has a name that doesn't show as it is, so spyc doesn't ask for the file",
                );
            }
            Said::NotAFolder => return self.no(path, "isn't a folder"),
            Said::Gone => return self.no(path, GONE),
            Said::Refused => return self.no(path, REFUSED),
            Said::Circle => return self.no(path, "is a link that leads round in a circle"),
            Said::Failed(why) => {
                let why = spyc_jar::clean::shown(&why, spyc_jar::client::SHOWN_AT_MOST);
                return self.no(path, &format!("can't be listed: {why}"));
            }
        };
        let Some(listing) = far_list::listing(&self.host, folder) else {
            bail!(
                "{} can't be shown: its name is no name of a folder",
                self.host
            );
        };
        let row = row.map(|name| listing.dir.join(name));
        Ok(FarOpened::Folder {
            listing: Box::new(listing),
            row,
        })
    }

    fn no(&self, path: &Path, why: &str) -> Result<FarOpened> {
        bail!("{} {why}", shown_on(&self.host, path))
    }
}

const GONE: &str = "isn't there";
const REFUSED: &str = "can't be read by your user there";

/// `path` on `host`, as the user is told of it.
fn shown_on(host: &str, path: &Path) -> String {
    let named = format!("{host}:{}", path.to_string_lossy());
    spyc_jar::clean::shown_path(&named, spyc_jar::client::SHOWN_AT_MOST)
}

impl App {
    /// `want` made one for the host, if its `path` as the column has it is on
    /// one. A seek of another kind is of a path here.
    pub(super) fn wants_far(&self, path: &Path, want: &mut Want) {
        let how = match want.seek {
            Seek::Folder => How::Folder,
            Seek::OrFile => How::OrFile,
            Seek::LeadsTo | Seek::Lists => How::LeadsTo,
            _ => return,
        };
        let Some((host, there)) = far_path::split(path) else {
            return;
        };
        self.asks_far(want, host.to_string(), there, how, None);
    }

    fn asks_far(
        &self,
        want: &mut Want,
        host: String,
        path: PathBuf,
        how: How,
        typed: Option<Typed>,
    ) {
        let wanted = Arc::new(());
        want.far = Some(FarWant::new(shown_on(&host, &path), wanted.clone()));
        want.seek = Seek::FarFolder(Box::new(FarOpen {
            look: self.far_look(&host),
            host,
            path,
            how,
            typed,
            wanted: Arc::downgrade(&wanted),
        }));
    }

    /// `:cd` to `typed`, if it may name a folder on a host. A name the column
    /// lists is of what is here, and so is any the worker finds here; it is
    /// asked before the host is.
    pub(in crate::app) fn cd_to_a_host(&self, typed: &str) -> Option<Want> {
        let (host, path) = host_and_path(typed)?;
        let first = typed.split('/').next().unwrap_or(typed);
        let col = self.state.col(self.state.asked_side());
        if col.listing.entries.iter().any(|entry| entry.name == first) {
            return None;
        }
        let remote = &self.state.active_project().config.remote;
        let way = self.alias_of(host).map(|alias| Way {
            alias,
            compression: remote.compresses(host),
        });
        let typed = Typed {
            whole: typed.to_string(),
            way,
        };
        // Joined to the column's folder where the worker looks for it.
        let mut want = Want::new(PathBuf::from(&typed.whole), Seek::Folder, "cd");
        let (host, path) = (host.to_string(), PathBuf::from(path));
        self.asks_far(&mut want, host, path, How::Folder, Some(typed));
        Some(want)
    }

    /// Whether `side` shows a folder on another host.
    pub(in crate::app) fn is_far(&self, side: Side) -> bool {
        self.state.col(side).is_far()
    }

    /// `Enter` or `e` on what isn't a folder in a column on another host: its
    /// file in the pager, or the folder a link leads to.
    pub(super) fn far_entry(path: PathBuf) -> Want {
        Want {
            after: After::Stay,
            ..Want::new(path, Seek::OrFile, "")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_may_name_a_host_is_told_from_a_path_here() {
        for (typed, is) in [
            ("box:/srv", Some(("box", "/srv"))),
            ("box:", Some(("box", ""))),
            ("box:src/a:b", Some(("box", "src/a:b"))),
            ("./box:", None),
            ("/tmp/box:/a", None),
            ("~/box:", None),
            ("$DIR:/a", None),
            ("sub/box:", None),
            (":", None),
            ("box", None),
            ("two words:/a", None),
        ] {
            assert_eq!(host_and_path(typed), is, "{typed}");
        }
    }

    #[test]
    fn a_path_there_starts_from_the_home_there() {
        for (path, is) in [
            ("", "/home/me"),
            ("~", "/home/me"),
            ("~/src", "/home/me/src"),
            ("src", "/home/me/src"),
            ("/srv/", "/srv"),
            ("/", "/"),
            ("/srv/..", "/srv/.."),
        ] {
            assert_eq!(
                whole(Path::new(path), "/home/me"),
                Path::new(is),
                "{path:?}"
            );
        }
    }
}
