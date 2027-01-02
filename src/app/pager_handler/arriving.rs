//! A file on its way to a view (#2837). A worker looks at it and reads it, as
//! it does a folder ([`crate::app::navigate`]'s `opening`), since a file still
//! in iCloud, or on a disk that doesn't answer, can take minutes. The loop
//! shows what it found, once and whole: nothing is drawn of a file before then.
//! One too long to read whole has its first bytes read here, which is what
//! brings it, and its view is then filled by another worker (`loading`).

use std::path::{Path, PathBuf};

use super::file_view::{build_view, name_of};
use super::loading::{self, Limits, Request};
use crate::app::file_ops::{FileOp, PagerDest};
use crate::app::state::folder::{After, Seek, Want};
use crate::app::{App, Effect, state, vsplit};
use crate::fs::file_parts::Stamp;
use crate::fs::ops::{format_size, is_decodable_image, read_head};
use crate::state::pager_positions::PagerPositions;
use crate::ui::pager::PagerView;
use crate::ui::pager::panel::Look;
use crate::ui::theme::Theme;

/// What a worker is to make of a file, all of it settled by the loop.
pub struct FileSeek {
    asked: FileAsked,
    theme: Theme,
    outline: Look,
    limits: Limits,
    /// What is said of a folder in the file's place.
    a_folder: Option<&'static str>,
    tell: Option<Tell>,
}

/// Told the size of a file that has to be downloaded, before it is.
pub(in crate::app) type Tell = Box<dyn Fn(u64) + Send>;

/// What tells two reads of one file apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileAsked {
    /// An image is to be shown as one.
    picture: bool,
    /// One too large for the pager is `$PAGER`'s.
    for_pager: bool,
    /// It opens on its other side, if it has one.
    other_side: bool,
    /// The columns markdown is wrapped to.
    width: u16,
}

impl std::fmt::Debug for FileSeek {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.asked.fmt(f)
    }
}

/// A file as the worker found it.
pub struct FoundFile {
    /// The place kept for it, unless it is a device, which has none.
    key: Option<PathBuf>,
    what: What,
    asked: FileAsked,
}

enum What {
    Picture,
    /// Too long to be read before it is shown.
    Long(Option<Stamp>),
    /// Too large for the pager.
    ForPager(Option<Stamp>),
    Page(Box<PagerView>),
}

impl FileSeek {
    /// An image is shown as one rather than as its bytes.
    pub(in crate::app) const fn or_picture(mut self) -> Self {
        self.asked.picture = true;
        self
    }

    /// The side of the file to open on.
    pub(super) const fn on_side(mut self, other: bool) -> Self {
        self.asked.other_side = other;
        self
    }

    pub(in crate::app) const fn asked(&self) -> FileAsked {
        self.asked
    }

    pub(in crate::app) fn tells(&mut self, tell: Tell) {
        self.tell = Some(tell);
    }

    /// Look at the file at `path` and read it. Blocks for as long as the disk,
    /// or a download, takes.
    pub(in crate::app) fn read(self, path: &Path) -> Result<FoundFile, String> {
        let named = |e: std::io::Error| format!("read {}: {e}", path.display());
        let read = crate::state::private::member_path(path)
            .map_err(|e| format!("{}: {e:#}", path.display()))?;
        #[cfg(test)]
        crate::fs::read_watch::on_read(&read);
        let md = std::fs::metadata(&read).map_err(named)?;
        if md.is_dir() {
            let why = || format!("{} is a folder", name_of(path));
            return Err(self.a_folder.map_or_else(why, str::to_owned));
        }
        let to_download = crate::fs::not_here::size_to_download(&read, &md);
        if let (Some(size), Some(tell)) = (to_download, &self.tell) {
            tell(size);
        }
        let asked = self.asked;
        let found = |what| FoundFile {
            key: md.is_file().then(|| PagerPositions::key(path)),
            what,
            asked,
        };
        if asked.picture && is_decodable_image(&read) {
            return Ok(found(What::Picture));
        }
        if asked.for_pager && !loading::has_room_for(&read, md.len(), self.limits) {
            return Ok(found(What::ForPager(Stamp::of(&md))));
        }
        if md.is_file() && md.len() > loading::READ_BEHIND {
            // A download brings a file whole before its first byte.
            read_head(&read, 1).map_err(named)?;
            return Ok(found(What::Long(Stamp::of(&md))));
        }
        let view = build_view(&Request {
            path: path.to_path_buf(),
            theme: self.theme,
            other_side: asked.other_side,
            width: asked.width,
            outline: self.outline,
            limits: self.limits,
        })?;
        Ok(found(What::Page(Box::new(view))))
    }
}

/// The prompt row's words for the file at `path`, which is slow to come:
/// `to_download` its size, if it isn't on this Mac. How to leave comes first,
/// where a long path can't push it off.
pub(in crate::app) fn waits_for(path: &Path, to_download: Option<u64>) -> String {
    let shown = crate::paths::display_tilde(path);
    let Some(size) = to_download else {
        return format!("reading (Esc gives up): {shown}");
    };
    // Dropbox, OneDrive and others keep theirs there.
    let others = path
        .components()
        .any(|part| part.as_os_str() == "CloudStorage");
    let from = if others { "" } else { " from iCloud" };
    let size = format_size(size);
    format!("downloading {size}{from} (Esc gives up): {shown}")
}

impl App {
    /// What a worker needs to read the file at `path` for a view whose markdown
    /// is wrapped to `width` columns, or to an overlay's.
    pub(in crate::app) fn file_seek(&self, path: &Path, width: Option<u16>) -> FileSeek {
        let rendered = self.state.active_project().config.markdown.open_as_rendered;
        FileSeek {
            asked: FileAsked {
                picture: false,
                for_pager: false,
                other_side: loading::opens_on_its_other_side(path, rendered),
                width: width.unwrap_or_else(|| {
                    crate::ui::pager::centered_body_width(self.view.term_size.0)
                }),
            },
            theme: self.view.theme.clone(),
            outline: self.outline_look(),
            limits: Limits::current(),
            a_folder: None,
            tell: None,
        }
    }

    /// Open the file at `path` at `dest`: the read to run on a worker. The list
    /// waits for it as it does for a folder, `Esc` and typed keys included.
    /// Where it opens with a word `said` of it, its view says it.
    pub(in crate::app) fn open_file(
        &mut self,
        path: &Path,
        seek: FileSeek,
        dest: PagerDest,
        said: Option<String>,
    ) -> Option<FileOp> {
        self.ask_for_folder(Want {
            after: After::Shows(dest),
            on_ok: said,
            ..Want::new(path.to_path_buf(), Seek::File(Box::new(seek)), "")
        })
    }

    /// Have the extracted member at `path`, or a file whose name was an
    /// archive's, read and shown at `dest`, wherever the user is by then.
    pub(in crate::app) fn page_file(&self, path: &Path, dest: PagerDest) -> FileOp {
        FileOp::PageFile {
            path: path.to_path_buf(),
            seek: Box::new(self.seek_for(path, dest)),
            dest,
        }
    }

    /// [`Self::open_file`] with the read that `dest` takes.
    pub(in crate::app) fn open_where_asked(&mut self, path: &Path, dest: PagerDest) -> Vec<Effect> {
        let seek = self.seek_for(path, dest);
        let read = self.open_file(path, seek, dest, None);
        read.map(Effect::FileOp).into_iter().collect()
    }

    fn seek_for(&self, path: &Path, dest: PagerDest) -> FileSeek {
        match dest {
            PagerDest::TopPane => self.seek_for_top_pane(path),
            _ => self.file_seek(path, None),
        }
    }

    /// `D`'s read: `$PAGER` streams from disk what the in-app pager would have
    /// to hold in memory, but takes a terminal, which in a project out of view
    /// would wait unseen. Markdown wraps to the column the pager opens in.
    pub(super) fn seek_for_top_pane(&self, path: &Path) -> FileSeek {
        let (term_w, _) = self.view.term_size;
        let column = self.state.active_project().vsplit.and_then(|v| {
            let (left, right) = vsplit::vsplit_column_widths(term_w, v.width_pct)?;
            Some(match v.focus {
                state::Side::Left => left,
                state::Side::Right => right,
            })
        });
        let mut seek = self.file_seek(path, column.or(Some(term_w)));
        seek.asked.for_pager = true;
        seek.a_folder = Some("D: can't show a folder in the pager");
        seek
    }

    /// The split's read of `path`, for a right column `width` columns wide.
    pub(in crate::app) fn seek_for_split(&self, path: &Path, width: u16) -> FileSeek {
        let mut seek = self.file_seek(path, Some(width));
        seek.a_folder = Some("not a valid file for the pager");
        seek
    }

    /// Show at `dest` what was `found` at `path`.
    pub(in crate::app) fn show_file(
        &mut self,
        path: &Path,
        found: FoundFile,
        dest: PagerDest,
    ) -> Option<Effect> {
        match found.what {
            What::Picture => {
                let (cols, rows) = self.view.term_size;
                return Some(Effect::OpenImage(crate::app::image_ops::ImageOpenOp {
                    path: path.to_path_buf(),
                    cols,
                    // Leave the footer row to the overlay's verb hints.
                    rows: rows.saturating_sub(1),
                }));
            }
            What::ForPager(_) if !self.state.in_background => {
                self.spawn_pager_overlay_for_path(path);
            }
            _ => {
                if let Some(view) = self.view_of_found(path, found) {
                    self.install_pager_at_dest(view, dest);
                }
            }
        }
        None
    }

    /// The view of what was `found` at `path`, where the reader left it. A long
    /// file's is filled by a worker. An image has none.
    pub(in crate::app) fn view_of_found(
        &mut self,
        path: &Path,
        found: FoundFile,
    ) -> Option<PagerView> {
        let mut view = match found.what {
            What::Picture => return None,
            What::Long(file) | What::ForPager(file) => {
                let FileAsked {
                    width, other_side, ..
                } = found.asked;
                let mut view = self.view_loading(path, Some(width), other_side, false);
                view.file = file;
                view
            }
            What::Page(view) => *view,
        };
        view.tab_width = self.state.active_project().config.pager.tab_width;
        let Some(key) = found.key else {
            return Some(view);
        };
        let saved = self.view.pager_positions.get_by(&key);
        view.position_key = Some(key);
        let Some(line) = saved.map(|line| usize::try_from(line).unwrap_or(usize::MAX)) else {
            return Some(view);
        };
        if view.loading.is_some() || view.table.is_some() {
            view.open_at(line);
        } else {
            view.scroll = line.min(view.lines.len().saturating_sub(1));
            // A place kept from a taller or wider column would leave the rows
            // below the file's end blank.
            view.clamp_scroll_auto();
        }
        Some(view)
    }
}

#[cfg(test)]
impl App {
    /// [`Self::page_file`]'s work done here and now, for a test about the view:
    /// an error is flashed.
    pub(crate) fn open_file_now(&mut self, path: &Path, width: Option<u16>, dest: PagerDest) {
        match self.file_seek(path, width).read(path) {
            Ok(found) => assert!(self.show_file(path, found, dest).is_none()),
            Err(why) => self.state.flash_error(why),
        }
    }

    /// The view that [`Self::open_file_now`] would show.
    pub(crate) fn view_of_file_now(&mut self, path: &Path, width: Option<u16>) -> PagerView {
        let found = self.file_seek(path, width).read(path).expect("it is read");
        self.view_of_found(path, found).expect("it has a view")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words_say_what_is_waited_for() {
        let doc = Path::new("/Volumes/x/doc.pdf");
        assert_eq!(
            waits_for(doc, None),
            "reading (Esc gives up): /Volumes/x/doc.pdf"
        );
        assert_eq!(
            waits_for(doc, Some(12 * 1024 * 1024)),
            format!(
                "downloading {} from iCloud (Esc gives up): /Volumes/x/doc.pdf",
                format_size(12 * 1024 * 1024)
            )
        );
        let box_ = Path::new("/U/me/Library/CloudStorage/Dropbox/doc.pdf");
        assert!(!waits_for(box_, Some(1)).contains("iCloud"));
        assert!(waits_for(box_, Some(1)).starts_with("downloading "));
    }

    /// A reused read has to have been asked for the same thing.
    #[test]
    fn reads_of_one_file_for_two_ends_differ() {
        let app = App::test_app(PathBuf::from("/"));
        let path = Path::new("/a.txt");
        let page = app.file_seek(path, Some(80)).asked();
        assert_eq!(page, app.file_seek(path, Some(80)).asked());
        assert_ne!(page, app.file_seek(path, Some(40)).asked());
        assert_ne!(page, app.file_seek(path, Some(80)).or_picture().asked());
        assert_ne!(page, app.seek_for_top_pane(path).asked());
    }
}
