//! `L` and the file type in a column on another host (#2182): the host tells of
//! its files (`remote::far_tell`), and what it told shows as it does of files here.
//!
//! The table and the types are an opening of the list's (`opening`), as a file there
//! is, so `Esc` gives them up; the tree of sizes is a pager that fills in
//! (`app::disk_tree`), and closing it does. Neither connects a host.

use std::path::{Path, PathBuf};
use std::sync::Weak;

use anyhow::{Result, bail};

use super::far_folder::How;
use super::{FarFile, Seek, Want};
use crate::app::pager_handler::FarLook;
use crate::app::{App, Effect, PagerView};
use crate::keymap::Action;
use crate::remote::far_tell::{self, Question, Said, Sizes, What};
use crate::remote::{Link, Ready, ssh};
use crate::ui::pager::OnHost;

/// `path` on `host`, as the user is told of it.
pub(in crate::app) fn shown_on(host: &str, path: &Path) -> String {
    let named = format!("{host}:{}", path.to_string_lossy());
    spyc_jar::clean::shown_path(&named, spyc_jar::client::SHOWN_AT_MOST)
}

/// The link there is to `host`, for a look the user named no host for: none is
/// made.
pub(in crate::app) fn standing(host: &str) -> Result<(Link, Ready)> {
    let hosts = ssh::hosts();
    // Its connection may be there for a while yet, and isn't used.
    if hosts.is_cut_off(host) {
        return disconnected(host);
    }
    let Some(standing) = hosts.connected(host) else {
        bail!("not connected to {host}; :remote connect {host} first");
    };
    Ok(standing)
}

/// Why nothing there is looked at once the user has disconnected `host`.
pub(in crate::app) fn disconnected<T>(host: &str) -> Result<T> {
    bail!("{host} is disconnected; :remote connect {host} first")
}

/// What a look on `host` came to, unless the user has disconnected it meanwhile. Its
/// connection is there for a while yet, so a whole answer may still come, which opens
/// nothing; and one lost by that isn't one the link lost.
pub(super) fn unless_disconnected<T>(host: &str, led: Result<T>) -> Result<T> {
    if ssh::hosts().is_cut_off(host) {
        return disconnected(host);
    }
    led
}

/// What `host` tells of the names in `question`, to be shown. Blocks.
pub(super) fn told(
    (host, link, ready): (&str, &Link, &Ready),
    question: &Question,
    look: &FarLook,
    wanted: &Weak<()>,
) -> Result<FarFile> {
    let folder = shown_on(host, &question.folder);
    let said = far_tell::ask(link, ready, host, question, wanted, &mut |_| ())?;
    let (title, lines, fits) = match said {
        Said::Rows(rows) => {
            let lines = far_tell::lines(host, question, rows);
            (format!("long listing — {folder}"), lines, true)
        }
        Said::Types(types) => {
            if let ([name], [label]) = (&question.names[..], &types[..]) {
                let of = question.folder.join(name);
                let said = format!("{}: {label}", shown_on(host, &of));
                return Ok(FarFile::Word { of, said });
            }
            let names = question.names.iter().map(|name| far_tell::name_shown(name));
            let lines = names
                .zip(types)
                .map(|(name, label)| format!("{name}: {label}"));
            (format!("file types — {folder}"), lines.collect(), false)
        }
        // `App::open_far_tree` asks for them.
        Said::Sizes(_) => bail!("{host} told of sizes, which weren't asked for"),
    };
    let mut view = PagerView::new_plain(title, lines);
    view.fit_to_content = fits;
    view.show_line_numbers = !fits;
    view.far = Some(OnHost {
        production: look.production,
        host: host.to_string(),
        path: question.folder.clone(),
    });
    Ok(FarFile::Listing(Box::new(view)))
}

/// The sizes in the folder `path` of `host`. `hear` is told how many files were
/// counted so far. Blocks.
pub(in crate::app) fn sizes_there(
    host: &str,
    path: &Path,
    wanted: &Weak<()>,
    hear: &mut dyn FnMut(u64),
) -> Result<Sizes> {
    let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
        bail!("{} is in no folder", shown_on(host, path));
    };
    let question = Question {
        what: What::Sizes,
        folder: folder.to_path_buf(),
        names: vec![name.to_owned()],
    };
    let (link, ready) = standing(host)?;
    let said = far_tell::ask(&link, &ready, host, &question, wanted, hear);
    match unless_disconnected(host, said)? {
        Said::Sizes(sizes) => Ok(*sizes),
        _ => bail!("{host} told of something else than sizes"),
    }
}

impl App {
    /// `L` or the file type where the column is on another host; `None` where it is
    /// here. As here, `L` on nothing is of all the folder lists.
    pub(in crate::app) fn told_there(&mut self, action: &Action) -> Option<Vec<Effect>> {
        let (host, folder) = self.state.far_folder()?;
        let what = match action {
            Action::LongList => What::Rows,
            Action::FileType => What::Types,
            _ => return None,
        };
        let selected = self.state.selection_pane_paths();
        if let [one] = &selected[..]
            && one.is_dir
            && what == What::Rows
            && let Some(name) = one.path.file_name()
        {
            let path = folder.join(name);
            return Some(vec![Effect::OpenFarTree { host, path }]);
        }
        let mut paths: Vec<PathBuf> = selected.into_iter().map(|one| one.path).collect();
        if paths.is_empty() {
            if what == What::Types {
                return Some(Vec::new());
            }
            let entries = &self.state.cur().listing.entries;
            paths = entries.iter().map(|entry| entry.path.clone()).collect();
        }
        let names = paths.iter().filter_map(|path| path.file_name());
        let question = Question {
            what,
            names: names.map(ToOwned::to_owned).collect(),
            folder: folder.clone(),
        };
        let of = match &question.names[..] {
            [one] => folder.join(one),
            _ => folder,
        };
        let mut want = Want::new(PathBuf::new(), Seek::Folder, "");
        self.asks_far(&mut want, host, of, How::Told(question), None);
        let op = self.ask_for_folder(want);
        Some(op.map(Effect::FileOp).into_iter().collect())
    }
}
