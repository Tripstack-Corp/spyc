//! A file read on another host (#2182), and showing it: its text in the pager,
//! or its picture over the whole window, as a file here of the same bytes would
//! be. Neither has a file on this side: the bytes came through one with no name
//! (`child_io`) and are in memory from then on, so nothing is left of them when
//! the picture closes, at a quit or after a crash.

use std::path::{Path, PathBuf};
use std::sync::Weak;

use anyhow::Result;
use crossterm::event::Event;

use crate::app::file_ops::PagerDest;
use crate::app::image_ops::{ImageBytesOp, ImageOrigin};
use crate::app::pager_handler::{FarLook, ToLayOut, build_far_view};
use crate::app::route::InputSink;
use crate::app::{App, Effect, PagerView};
use crate::ui::pager::OnHost;

/// A file read on a host, for the view it is shown in.
pub(in crate::app) enum FarFile {
    Page(Box<FarPage>),
    Picture(Box<FarPicture>),
    /// What the host told of its files.
    Listing(Box<PagerView>),
    /// What it told of one, in a line.
    Word {
        of: PathBuf,
        said: String,
    },
}

/// One for the pager, to show at `line`.
pub(in crate::app) struct FarPage {
    view: PagerView,
    line: Option<usize>,
    /// What is still to be done for a large one, once it shows.
    left: Option<ToLayOut>,
}

/// One that is a picture, not decoded yet.
pub(in crate::app) struct FarPicture {
    bytes: Vec<u8>,
    on: OnHost,
    /// What to say of it.
    said: Option<String>,
}

impl FarFile {
    /// The view of `named` on its host, whose first `bytes` were read, with
    /// `said` of it.
    pub(super) fn page(
        named: (&str, &Path),
        (bytes, more): (Vec<u8>, bool),
        look: &FarLook,
        wanted: &Weak<()>,
        (line, said): (Option<usize>, Option<String>),
    ) -> Result<Self> {
        let (mut view, left) = build_far_view(named, bytes, more, look, wanted)?;
        view.flash = said;
        Ok(Self::Page(Box::new(FarPage { view, line, left })))
    }

    /// The picture at `path` on `host`, all its `bytes` read.
    pub(super) fn picture(
        (host, path): (&str, &Path),
        bytes: Vec<u8>,
        look: &FarLook,
        said: Option<String>,
    ) -> Self {
        let on = OnHost {
            production: look.production,
            host: host.to_string(),
            path: path.to_path_buf(),
        };
        Self::Picture(Box::new(FarPicture { bytes, on, said }))
    }

    /// Its name, for a word about it.
    fn name(&self) -> &Path {
        match self {
            Self::Page(page) => Path::new(&page.view.title),
            Self::Picture(picture) => &picture.on.path,
            Self::Listing(view) => Path::new(&view.title),
            Self::Word { of, .. } => of,
        }
    }
}

impl App {
    /// Show the file read on another host, on the terms of
    /// [`Self::open_landed`]: what is to follow. A picture takes none of the
    /// keys `typed` meanwhile, as one here takes none.
    pub(super) fn far_file_landed(
        &mut self,
        file: FarFile,
        here: bool,
        typed: &mut Vec<Event>,
    ) -> Vec<Effect> {
        // They are asked for from the list alone.
        if !matches!(file, FarFile::Listing(_) | FarFile::Word { .. }) {
            self.leave_scrollback(here);
        }
        if let FarFile::Word { said, .. } = file {
            self.state.flash_info(said);
            return Vec::new();
        }
        if !here || self.keys_go_to() != InputSink::Resolver {
            self.say_not_opened(file.name());
            return Vec::new();
        }
        let page = match file {
            FarFile::Page(page) => page,
            FarFile::Picture(picture) => {
                if !typed.is_empty() {
                    typed.clear();
                    self.say_dropped();
                }
                return vec![self.showing_far(*picture)];
            }
            FarFile::Listing(view) => {
                self.set_pager(*view);
                return Vec::new();
            }
            FarFile::Word { .. } => return Vec::new(),
        };
        let FarPage {
            mut view,
            line,
            left,
        } = *page;
        if let Some(left) = left {
            self.lay_out_behind(&mut view, left);
        }
        let scroll = line.map(|line| line.saturating_sub(1));
        self.install_pager_at_dest(view, PagerDest::Overlay { scroll });
        Vec::new()
    }

    /// What decodes `picture` on a worker and shows it.
    fn showing_far(&self, picture: FarPicture) -> Effect {
        let FarPicture { bytes, on, said } = picture;
        let (cols, rows) = self.view.term_size;
        Effect::ShowImageBytes(ImageBytesOp {
            bytes,
            origin: ImageOrigin::Far { on, said },
            cols,
            // The footer has the last row.
            rows: rows.saturating_sub(1),
        })
    }
}
