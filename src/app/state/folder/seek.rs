//! What a path asked for leads to, found where the folder is read: on a
//! worker, since each look at the disk can take as long as the folder.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};

use super::{ProjectFound, ProjectSeek};
use crate::app::navigate::{FarFile, FarOpen, FarOpened, FarPlace, FarSeek};
use crate::app::pager_handler::{FileSeek, FoundFile};
use crate::fs::Listing;
use crate::pane::pathref::PathRef;
use crate::spyc_debug;

/// How the path asked for leads to the folder to open.
#[derive(Debug, Default)]
pub(in crate::app) enum Seek {
    /// It is the folder.
    #[default]
    Folder,
    /// It may lead to a file, which is then the answer.
    OrFile,
    /// It is the folder, or a file in it once every link is followed: `J`, and
    /// `navigate_to`.
    LeadsTo,
    /// It is the folder, or a file in it as it is listed there: a harpoon slot.
    Lists,
    /// A session's column was in it, or in an archive in it.
    Saved,
    /// It has gone, and this is PROJECT_HOME.
    Home(Option<PathBuf>),
    /// The pane printed this path: a quick select. The names it may have, the
    /// first to try first.
    Named(Vec<PathBuf>, Bases),
    /// It is the newest one in these lines that exists: `gf`.
    Printed(Vec<String>, Bases),
    /// It is on another host: a tab there printed it, or it was typed as one.
    Far(Box<FarSeek>),
    /// It is a file, to be read for a view.
    File(Box<FileSeek>),
    /// It is on another host, for the column to show.
    FarFolder(Box<FarOpen>),
    /// It is to be a project: `Space n`, and a closed one in `Space j`.
    Project(ProjectSeek),
}

/// What a path printed in the pane is resolved against.
#[derive(Debug)]
pub(in crate::app) struct Bases {
    pub pane_cwd: PathBuf,
    pub column_dir: PathBuf,
    /// Whether the column shows it: one never read shows nothing.
    pub column_shows: bool,
    pub column_root: Option<PathBuf>,
    pub home: Option<PathBuf>,
}

/// Where a [`Seek`] led.
pub(super) enum Place {
    /// `row` is what to put the cursor on, and `said` what to say. `printed` is
    /// that row's file as the pane names it: `row` has every link in its
    /// folder's path followed.
    Folder {
        path: PathBuf,
        row: Option<PathBuf>,
        printed: Option<PathRef>,
        said: Option<String>,
    },
    /// The column stands in it already, and it isn't to be read again.
    Same {
        row: PathBuf,
        printed: PathRef,
        said: Option<String>,
    },
    NotAFolder,
    /// A file on another host.
    Far(FarFile),
    File(Box<FoundFile>),
    /// A folder on another host, listed, and what to put the cursor on.
    FarFolder {
        listing: Box<Listing>,
        row: Option<PathBuf>,
    },
    Project(Box<ProjectFound>),
}

impl Place {
    const fn folder(path: PathBuf) -> Self {
        Self::Folder {
            path,
            row: None,
            printed: None,
            said: None,
        }
    }

    /// `path`, or the folder that lists it, by the name the listing gives it.
    fn listing(path: &Path) -> Result<Self> {
        if path.is_dir() {
            return Ok(Self::folder(path.to_path_buf()));
        }
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
            bail!("{} is in no folder", path.display());
        };
        let folder = std::fs::canonicalize(parent)
            .with_context(|| format!("resolving {}", parent.display()))?;
        Ok(Self::Folder {
            row: Some(folder.join(name)),
            path: folder,
            printed: None,
            said: None,
        })
    }
}

impl Bases {
    /// Blocks: finding the pane's root `stat`s up the tree.
    fn list(&self) -> Vec<PathBuf> {
        crate::app::navigate::path_ref_bases(
            &self.pane_cwd,
            &self.column_dir,
            self.column_root.as_deref(),
            self.home.as_deref(),
        )
    }

    /// The first of `names`, of one path, that is there, under the first base
    /// that holds it.
    fn holding(&self, names: &[PathBuf]) -> Option<PathBuf> {
        // A whole path needs no base.
        let whole = names.iter().all(|name| name.is_absolute());
        let bases = if whole {
            vec![PathBuf::new()]
        } else {
            self.list()
        };
        let mut there = (names.iter()).flat_map(|name| bases.iter().map(move |b| b.join(name)));
        there.find(|path| path.exists())
    }
}

impl Seek {
    /// Follow it from `path`: absolute, but as the user gave it. Blocks for as
    /// long as the disk takes.
    pub(super) fn follow(self, path: &Path) -> Result<Place> {
        match self {
            Self::Folder => Ok(Place::folder(path.to_path_buf())),
            Self::OrFile if crate::fs::target_is_dir(path) => Ok(Place::folder(path.to_path_buf())),
            Self::OrFile => Ok(Place::NotAFolder),
            // The path is named: "No such file or directory" alone would say
            // nothing about which.
            Self::LeadsTo => {
                let real = std::fs::canonicalize(path)
                    .with_context(|| format!("resolving {}", path.display()))?;
                Place::listing(&real)
            }
            Self::Lists => {
                if !path.exists() {
                    let name = path.file_name().unwrap_or(path.as_os_str());
                    bail!("gone — {}", name.to_string_lossy());
                }
                Place::listing(path)
            }
            Self::Home(home) => Ok(homeward(path, home)),
            Self::Saved if path.is_dir() => Ok(Place::folder(path.to_path_buf())),
            // One `Enter` from where the column was, with the cursor on it.
            Self::Saved => match crate::app::archive::archive_ancestor_of(path) {
                Some((archive, _)) => Place::listing(&archive),
                None => bail!("{} is not a folder", path.display()),
            },
            Self::Named(names, bases) => {
                let Some(found) = bases.holding(&names) else {
                    let name = names.last().map_or(path, PathBuf::as_path);
                    bail!("path not found: {}", bases.column_dir.join(name).display());
                };
                Place::listing(&found)
            }
            Self::Printed(lines, bases) => bases.newest_in(&lines),
            Self::Far(seek) => match seek.follow()? {
                FarPlace::Here { at, bases, passed } => bases.showing(at, passed),
                FarPlace::There(file) => Ok(Place::Far(file)),
                FarPlace::Into(open) => Self::FarFolder(open).follow(path),
            },
            Self::File(seek) => match seek.read(path) {
                Ok(found) => Ok(Place::File(Box::new(found))),
                Err(why) => bail!(why),
            },
            Self::FarFolder(open) => Ok(match open.follow(path)? {
                FarOpened::Folder { listing, row } => Place::FarFolder { listing, row },
                FarOpened::File(file) => Place::Far(file),
                FarOpened::Here => Place::folder(path.to_path_buf()),
            }),
            Self::Project(seek) => Ok(Place::Project(Box::new(seek.find(path)?))),
        }
    }
}

impl Bases {
    fn newest_in(&self, lines: &[String]) -> Result<Place> {
        let bases = self.list();
        spyc_debug!("gf: {} lines from pane, bases={bases:?}", lines.len());
        for (i, line) in lines.iter().enumerate() {
            if !line.trim().is_empty() {
                spyc_debug!("gf line[{i}]: {:?}", line);
            }
        }
        let Some(found) = crate::app::navigate::find_path_ref(lines, &bases) else {
            bail!("no path reference found in pane output");
        };
        spyc_debug!("gf: found path={:?}, line={:?}", found.path, found.line);
        self.showing(found, None)
    }

    /// Show `found`, a file or folder here that the pane printed, and say
    /// `said` of it.
    fn showing(&self, found: PathRef, said: Option<String>) -> Result<Place> {
        Ok(match Place::listing(&found.path)? {
            Place::Folder {
                path,
                row: Some(row),
                ..
            } => {
                // Its picks and filter stay.
                if self.column_shows && path == self.column_dir {
                    Place::Same {
                        row,
                        printed: found,
                        said,
                    }
                } else {
                    Place::Folder {
                        path,
                        row: Some(row),
                        printed: Some(found),
                        said,
                    }
                }
            }
            place => place,
        })
    }
}

/// Where a column goes whose folder, at `gone`, isn't there: home, or the
/// nearest folder above it that is.
fn homeward(gone: &Path, home: Option<PathBuf>) -> Place {
    // It is there again.
    if gone.is_dir() {
        return Place::folder(gone.to_path_buf());
    }
    let (path, said) = if let Some(home) = home.filter(|home| home.is_dir()) {
        let said = "directory not found, returning to project home".to_owned();
        (home, said)
    } else {
        let above = gone.ancestors().find(|above| above.is_dir());
        let above = above.unwrap_or_else(|| Path::new("/")).to_path_buf();
        let shown = crate::paths::display_tilde(&above);
        (above, format!("directory not found, moved to {shown}"))
    };
    Place::Folder {
        path,
        row: None,
        printed: None,
        said: Some(said),
    }
}
