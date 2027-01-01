//! `F` in a list on another host (#2853): the names come from the host
//! (`remote::far_find`), below the folder shown, and `Enter` goes there.
//!
//! The look goes by the link there is and makes none. It ends with the picker,
//! which holds what it waits for, and its `ssh` with it.

use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

use super::FindPicker;
use crate::app::App;
use crate::app::navigate::{disconnected, standing};
use crate::app::state::folder::{Seek, Want};
use crate::remote::far_find::{self, End};
use crate::remote::{far_path, ssh};

/// The host a picker's names come from, and how its look ended.
pub struct FarFind {
    host: String,
    ends: Receiver<Result<End, String>>,
    ended: Option<Result<End, String>>,
    /// The look ends once nobody holds this.
    _wanted: Arc<()>,
}

impl FarFind {
    /// Take in how the look ended, once it has.
    pub(super) fn settle(&mut self) {
        let ended = self.ends.try_recv();
        self.ended = Some(ended.unwrap_or_else(|_| Err("the look broke off".into())));
    }

    /// Why there are no names, if the look failed.
    pub(super) fn failed(&self) -> Option<&str> {
        self.ended.as_ref()?.as_ref().err().map(String::as_str)
    }

    /// What the title says the names are of.
    pub(super) fn whose(&self) -> String {
        format!(" on {}", spyc_jar::clean::shown_name(&self.host))
    }

    /// What the title says of names that aren't all.
    pub(super) fn words(&self) -> Option<String> {
        match self.ended.as_ref()? {
            Ok(end) => end.words(),
            Err(why) => Some(format!("not all names: {why}")),
        }
    }
}

/// Whether the host said that `found` is a folder.
fn is_folder(found: &Path) -> bool {
    found.as_os_str().as_bytes().ends_with(b"/")
}

/// `found` as its row shows it, on one line whatever the host calls it.
pub(super) fn row(found: &Path) -> String {
    spyc_jar::clean::seen(&found.to_string_lossy())
}

impl App {
    /// Open the finder on the names below `folder` on `host`.
    pub(super) fn open_far_finder(&mut self, host: String, folder: PathBuf) {
        let Some(root) = far_path::held(&host, &folder) else {
            self.state.flash_error("find: this list names no host");
            return;
        };
        let held = Arc::new(());
        let wanted = Arc::downgrade(&held);
        let (ended, ends) = channel();
        let far = FarFind {
            host: host.clone(),
            ends,
            ended: None,
            _wanted: held,
        };
        let picker = FindPicker::new(root, crate::fs::Tally::default(), Some(far));
        self.start_finder(picker, move |tx| {
            let mut take = |names| {
                // The picker has closed, which ends the look too.
                let _ = tx.send(names);
            };
            let looked = standing(&host).and_then(|(link, ready)| {
                far_find::look(&link, &ready, &host, &folder, &wanted, &mut take)
            });
            // An answer lost by the user's own disconnect isn't one the link lost.
            let looked = match looked {
                Err(_) if ssh::hosts().is_cut_off(&host) => disconnected(&host),
                looked => looked,
            };
            let _ = ended.send(looked.map_err(|why| format!("{why:#}")));
        });
    }

    /// Go to what the finder found on a host: into a folder, and a file shows, as
    /// `Enter` on its row in the list does.
    pub(super) fn land_on_found_there(&mut self, found: &Path) {
        // Without the `/` that says it is a folder.
        let path: PathBuf = found.components().collect();
        let want = if is_folder(found) {
            Want::new(path, Seek::Folder, "chdir")
        } else {
            Self::far_entry(path)
        };
        self.open_folder(want);
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;

    use super::*;
    use crate::remote::far_find::Cut;

    fn picker(ended: Option<Result<End, String>>) -> FindPicker {
        let (_, ends) = channel();
        let far = FarFind {
            host: "box".into(),
            ends,
            ended,
            _wanted: Arc::default(),
        };
        let mut picker = FindPicker::new("/".into(), crate::fs::Tally::default(), Some(far));
        picker.walk_complete = picker.there.as_ref().is_some_and(|far| far.ended.is_some());
        picker
    }

    /// The title names the host, and says so when the names aren't all.
    #[test]
    fn the_title_says_whose_names_they_are_and_what_is_missing() {
        assert_eq!(
            picker(None).title(),
            "find on box — \"\" — 0/0 of 0 — scanning…"
        );
        let end = |cut, shut| End {
            names: 7,
            cut,
            shut,
        };
        for (ended, says) in [
            (Ok(end(None, 0)), ""),
            (Ok(end(Some(Cut::Names), 0)), " — only the first 7 names"),
            (Ok(end(None, 2)), " — 2 folders couldn't be read"),
            (Err("it went".into()), " — not all names: it went"),
        ] {
            let title = format!("find on box — \"\" — 0/0 of 0{says}");
            assert_eq!(picker(Some(ended)).title(), title);
        }
    }

    /// A look that failed closes its own list, and not a pager that landed over it.
    #[test]
    fn a_failed_look_closes_no_pager_but_its_own() {
        let dir = tempfile::tempdir().unwrap();
        for over in [false, true] {
            let mut app = App::test_app(dir.path().into());
            let mut looks = picker(None);
            looks.walk_rx = Some(channel().1);
            app.runtime.find_picker = Some(looks);
            app.render_find_picker();
            if over {
                app.set_pager(crate::ui::pager::PagerView::new_plain("a list", vec![]));
            }
            assert!(app.drain_find_picker());
            assert!(app.runtime.find_picker.is_none());
            assert_eq!(app.view.project().pager.is_some(), over);
            let said = app.state.flash.as_ref().map(|flash| flash.text.clone());
            assert_eq!(said.as_deref(), Some("find: the look broke off"));
        }
    }

    #[test]
    fn a_row_is_one_line_and_a_folders_ends_in_a_slash() {
        let odd = Path::new(OsStr::from_bytes(b"a\x1b[2J\nb\xff"));
        assert!(!row(odd).contains(['\u{1b}', '\n']), "{:?}", row(odd));
        assert!(is_folder(Path::new("sub/")) && !is_folder(Path::new("sub")));
    }
}
