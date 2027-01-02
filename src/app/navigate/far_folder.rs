//! `:cd <host>:<folder>`, and moving on from there: a column shows a folder on
//! another host, read only (#2182).
//!
//! It is an opening of the list's like any other (`opening`): the host is asked
//! on a worker, the column stays where it is until the answer is in, and `Esc`
//! gives it up, its `ssh` with it. The answer is a whole folder or a reason
//! (`remote::far_list`), never an empty folder for a lost link.
//!
//! Only the user's own naming of the host connects it, as `:remote connect`
//! does: a `:cd`, or the key of a mark there. Moving about in a column that is
//! there, by a path typed in it too, and `''`, go by the link there is, or say
//! how to have one.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};

use anyhow::{Result, anyhow, bail};

use super::far_told::{shown_on, standing, unless_disconnected};
use super::{After, FarFile, FarWant, Seek, Want};
use crate::app::pager_handler::FarLook;
use crate::app::state::Side;
use crate::app::state::typed::{TypedPath, after_the_colon, unexpandable};
use crate::app::{App, Effect};
use crate::fs::Listing;
use crate::remote::far_list::{self, Said};
use crate::remote::far_tell::Question;
use crate::remote::files::{self, Answer, Ask, Tell};
use crate::remote::{Link, Ready, far_path, ssh};

/// What may be at the path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum How {
    Folder,
    /// A file is the answer too, to be shown.
    OrFile,
    /// A file is looked for in the list of its folder.
    LeadsTo,
    /// Names there, of which the host is to tell.
    Told(Question),
}

/// How to connect a host the user named.
#[derive(Debug)]
struct Way {
    alias: String,
    compression: bool,
}

/// How the user named the host: by a `:cd <host>:<path>`, or by the key of a
/// mark there.
#[derive(Debug)]
pub(super) struct Named {
    /// The whole of what was typed, which may be the name of a folder here. A
    /// mark on a host is never one here.
    typed: Option<String>,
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
    /// `None` where the user didn't name the host: it isn't connected then.
    named: Option<Named>,
    /// The host was disconnected as the user took it off, so spyc doesn't know it. A
    /// list of it may still be open.
    taken_off: bool,
    look: FarLook,
    wanted: Weak<()>,
    tell: Tell,
}

/// Where a [`FarOpen`] led.
pub(in crate::app) enum FarOpened {
    /// To a folder there, `row` what to put the cursor on.
    Folder {
        listing: Box<Listing>,
        row: Option<PathBuf>,
    },
    File(FarFile),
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
    /// The folder at `path` on `host`, which isn't connected for it.
    pub(super) fn folder(host: String, path: PathBuf, look: FarLook, wanted: Weak<()>) -> Self {
        Self {
            host,
            path,
            how: How::Folder,
            named: None,
            taken_off: false,
            look,
            wanted,
            tell: Tell::default(),
        }
    }

    /// Have the read `tell` how far it is.
    pub(in crate::app) fn tells(&mut self, tell: Tell) {
        self.tell = tell;
    }

    /// Look there. Blocks for as long as the host takes, up to the limit of
    /// each step.
    pub(in crate::app) fn follow(self, here: &Path) -> Result<FarOpened> {
        let typed = self.named.as_ref().and_then(|named| named.typed.as_ref());
        if typed.is_some() && here.symlink_metadata().is_ok() {
            return Ok(FarOpened::Here);
        }
        // A whole path may be one that was copied there, with a `$` in a name: only
        // the host can tell, and `list` says this once it has.
        if let Some(why) = self.unexpandable().filter(|_| !self.path.is_absolute()) {
            bail!(why);
        }
        let led = self.look_there();
        if self.taken_off {
            return led;
        }
        unless_disconnected(&self.host, led)
    }

    /// Why the host isn't to be asked for what the user typed after its name.
    fn unexpandable(&self) -> Option<String> {
        self.named.as_ref()?.typed.as_ref()?;
        unexpandable(&self.host, &self.path.to_string_lossy())
    }

    /// [`Self::follow`], on the host.
    fn look_there(&self) -> Result<FarOpened> {
        let (link, ready) = self.reach()?;
        if let How::Told(question) = &self.how {
            let on = (&*self.host, &link, &ready);
            return super::far_told::told(on, question, &self.look, &self.wanted)
                .map(FarOpened::File);
        }
        let path = whole(&self.path, &ready.home);
        // A file is the likelier, and an answer to that names a folder too.
        if self.how == How::OrFile && files::askable(&path) {
            let (host, paths) = (&self.host, [&*path]);
            let at = (&link, ready.target);
            let ask = files::ask(at, host, &paths, Ask::Bytes, &self.wanted, &self.tell)?;
            return match ask.answer {
                Answer::File { bytes, more, .. } => {
                    let (look, wanted) = (&self.look, &self.wanted);
                    let named = (&**host, &*path);
                    FarFile::page(named, (bytes, more), look, wanted, (None, None))
                        .map(FarOpened::File)
                }
                Answer::Picture { bytes, .. } => {
                    let shown = FarFile::picture((host, &path), bytes, &self.look, None);
                    Ok(FarOpened::File(shown))
                }
                Answer::Folder(_) => self.list(&link, &ready, &path),
                Answer::Other(_) => self.no(&path, "isn't a file or a folder"),
                Answer::BrokenLink(_) => self.no(&path, "is a link that leads nowhere"),
                Answer::Unreadable(_) => self.no(&path, REFUSED),
                Answer::Nothing => self.no(&path, GONE),
            };
        }
        self.list(&link, &ready, &path)
    }

    /// The link to the host, made if the user named it.
    fn reach(&self) -> Result<(Link, Ready)> {
        let (hosts, host) = (ssh::hosts(), &self.host);
        let unknown = |typed: Option<&str>| {
            let said = |text: &str| spyc_jar::clean::shown_name(text);
            let not_here = |typed| format!("{} isn't here, and ", said(typed));
            anyhow!(
                "{}spyc knows no host named {host}: :remote add {host} <ssh alias> adds one",
                typed.map_or_else(String::new, not_here),
                host = said(host),
            )
        };
        let Some(named) = &self.named else {
            return if self.taken_off {
                Err(unknown(None))
            } else {
                standing(host)
            };
        };
        let Some(way) = &named.way else {
            return Err(unknown(named.typed.as_deref()));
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
                return self.no(path, "has hidden characters in its name");
            }
            Said::NotAFolder => return self.no(path, "isn't a folder"),
            Said::Gone => match self.unexpandable() {
                Some(why) => bail!(why),
                None => return self.no(path, GONE),
            },
            Said::Refused => return self.no(path, REFUSED),
            Said::Circle => return self.no(path, "is a link that leads back to itself"),
            Said::Failed(why) => {
                let why = spyc_jar::clean::shown(&why, spyc_jar::client::SHOWN_AT_MOST);
                return self.no(path, &format!("can't be listed: {why}"));
            }
        };
        let Some(listing) = far_list::listing(&self.host, folder) else {
            bail!("{} isn't a folder's name", self.host);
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

    pub(super) fn asks_far(
        &self,
        want: &mut Want,
        host: String,
        path: PathBuf,
        how: How,
        named: Option<Named>,
    ) {
        let wanted = Arc::new(());
        want.far = Some(FarWant::new(
            host.clone(),
            shown_on(&host, &path),
            wanted.clone(),
        ));
        // What spyc knows is read from the disk, so only where it is in doubt.
        let taken_off = ssh::hosts().is_cut_off(&host) && self.alias_of(&host).is_none();
        want.seek = Seek::FarFolder(Box::new(FarOpen {
            look: self.far_look(&host),
            taken_off,
            host,
            path,
            how,
            named,
            wanted: Arc::downgrade(&wanted),
            tell: Tell::default(),
        }));
    }

    /// `:cd` to `typed`, or home for nothing, where that is on a host; `None`
    /// where it is a path here. A script's path is one here unless it names a
    /// host.
    pub(in crate::app) fn cd_there(&mut self, typed: &str) -> Option<Vec<Effect>> {
        let far = far_path::is_far(self.state.asked_dir())
            && !typed.starts_with(':')
            && !self.runtime.lua_events.applying_requests;
        let want = if far {
            self.folder_typed(if typed.is_empty() { "~" } else { typed })
        } else {
            Ok(self.cd_to_a_host(typed)?)
        };
        Some(self.ask_as_typed(want))
    }

    /// The folder `typed` names, on this machine or on a host. The error is to
    /// be said as it is.
    pub(in crate::app) fn folder_typed(&self, typed: &str) -> Result<Want, String> {
        let named = self.cd_to_a_host(typed);
        named.map_or_else(|| self.typed_want(typed, Seek::Folder, "cd"), Ok)
    }

    /// The path `typed` names, on the machine the column is on, or on this one
    /// with a colon in front. The host isn't named by that, so it isn't
    /// connected for it.
    pub(in crate::app) fn typed_want(
        &self,
        typed: &str,
        seek: Seek,
        err_prefix: &'static str,
    ) -> Result<Want, String> {
        let at = self.state.path_typed(typed);
        match at.map_err(|why| format!("{err_prefix}: {why}"))? {
            TypedPath::Here(path) => Ok(Want::new(path, seek, err_prefix)),
            TypedPath::There { host, path } => {
                let how = match seek {
                    Seek::LeadsTo => How::LeadsTo,
                    _ => How::Folder,
                };
                let mut want = Want::new(PathBuf::new(), seek, err_prefix);
                self.asks_far(&mut want, host, path, how, None);
                Ok(want)
            }
        }
    }

    /// The home on `host`, which isn't connected for it.
    pub(super) fn home_on(&self, host: &str, err_prefix: &'static str) -> Want {
        let mut want = Want::new(PathBuf::new(), Seek::Folder, err_prefix);
        self.asks_far(&mut want, host.to_string(), "~".into(), How::Folder, None);
        want
    }

    /// `:cd` to `typed`, if it may name a folder on a host. A name the column
    /// lists is of what is here, and so is any the worker finds here; it is
    /// asked before the host is.
    fn cd_to_a_host(&self, typed: &str) -> Option<Want> {
        let (host, path) = self.host_typed(typed)?;
        let named = Named {
            typed: Some(typed.to_string()),
            way: self.way_to(host),
        };
        // Joined to the column's folder where the worker looks for it.
        let here = self.state.as_typed(PathBuf::from(typed));
        let mut want = Want::new(here, Seek::Folder, "cd");
        let (host, path) = (host.to_string(), PathBuf::from(path));
        self.asks_far(&mut want, host, path, How::Folder, Some(named));
        Some(want)
    }

    /// The host and the path of `typed`, if it may name a folder on a host and
    /// the folder the user works in lists nothing by that name.
    pub(in crate::app) fn host_typed<'a>(&self, typed: &'a str) -> Option<(&'a str, &'a str)> {
        let named = host_and_path(typed)?;
        (!self.state.lists_first_of(Path::new(typed))).then_some(named)
    }

    /// `typed` at a prompt that makes `what`, a path of this machine's: what
    /// follows a leading colon, else all of it. `None` and a word on it for one
    /// that names a host, unless the name is here.
    pub(in crate::app) fn typed_to_make(&mut self, typed: &str, what: &str) -> Option<String> {
        let first = typed.split('/').next().unwrap_or(typed);
        let is_here = || self.state.asked_dir().join(first).symlink_metadata();
        if let Some((host, _)) = self.host_typed(typed)
            && self.is_a_host(host)
            && is_here().is_err()
            && let Some(top) = far_path::held(host, Path::new("/"))
            && let Some(why) = crate::app::state::far::refusal(&top, what)
        {
            let name = spyc_jar::clean::seen(typed);
            self.state
                .flash_error(format!("{why}. ./{name} is a name here"));
            return None;
        }
        let far = far_path::is_far(self.state.asked_dir());
        let path = match after_the_colon(typed, far) {
            Some("") => "~",
            Some(rest) => rest,
            None => typed,
        };
        Some(path.to_string())
    }

    /// How to connect `host`, by what its name means now.
    fn way_to(&self, host: &str) -> Option<Way> {
        let remote = &self.state.active_project().config.remote;
        self.alias_of(host).map(|alias| Way {
            alias,
            compression: remote.compresses(host),
        })
    }

    /// `'<letter>` for a mark on a host, which the user names by it. `None` for
    /// one here, or none.
    pub(in crate::app) fn jump_to_far_mark(&mut self, letter: char) -> Option<Vec<Effect>> {
        let mark = self.state.marks.get(letter)?;
        if !far_path::is_far(&mark.dir) {
            return None;
        }
        // `marks.toml` may have been written by hand. Such a path isn't tried
        // here: its `..` can lead to a folder of this machine.
        let Some((host, there)) = far_path::split(&mark.dir) else {
            self.state.flash_error(format!(
                "mark '{letter}' names no folder on a host; m{letter} sets it"
            ));
            return Some(Vec::new());
        };
        let mut want = Want {
            focus: mark.focus.clone(),
            on_ok: Some(format!("jumped to mark '{letter}'")),
            ..Want::new(mark.dir.clone(), Seek::Folder, "couldn't jump there")
        };
        let named = Named {
            typed: None,
            way: self.way_to(host),
        };
        self.asks_far(&mut want, host.to_string(), there, How::Folder, Some(named));
        let op = self.ask_for_folder(want);
        Some(op.map(Effect::FileOp).into_iter().collect())
    }

    /// Whether `side` shows a folder on another host.
    pub(in crate::app) fn is_far(&self, side: Side) -> bool {
        self.state.col(side).is_far()
    }

    /// `Enter` or `e` on what isn't a folder in a column on another host: its
    /// file shown, or the folder a link leads to.
    pub(in crate::app) fn far_entry(path: PathBuf) -> Want {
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
