//! A closed view shown again. One whose text was let go of
//! (`app::pager_history`) is read again from its file, at its place and as it
//! was shown.
//!
//! A worker does all of that, the look at the file included, since the disk
//! may not answer: the view shows at once, empty, and is left as any other.
//! Its keys act from the old place, once that is in (`ui::pager::held_keys`).
//! While there is no text the view stays the row it was
//! ([`PagerView::let_go`]), so a file that can't be read is tried again the
//! next time the row is shown.

use std::path::Path;

use crate::app::App;
use crate::fs::file_parts::Stamp;
use crate::ui::pager::PagerView;

impl App {
    /// Show `view`, from the pager's history, in the shared slot, `said` in its
    /// title.
    pub(in crate::app) fn show_closed(&mut self, view: PagerView, said: String) {
        let mut view = self.read_again(view, None);
        view.flash = Some(said);
        self.view.project_mut().pager = Some(view);
        self.view.needs_full_repaint = true;
    }

    /// `row`, its text on its way if it was let go of, markdown laid out for
    /// `wrap_width`.
    pub(in crate::app) fn read_again(
        &mut self,
        mut row: PagerView,
        wrap_width: Option<u16>,
    ) -> PagerView {
        let (Some(let_go), Some(path)) = (row.let_go, &row.source_path) else {
            return row;
        };
        if row.loading.is_some() {
            return row;
        }
        let mut view = self.view_loading(path, wrap_width, let_go.other_side, true);
        view.look_like(&row);
        view.let_go = row.let_go;
        view.kept = row.kept.take();
        view.no_history = row.no_history;
        view.position_key.clone_from(&row.position_key);
        view.file = row.file;
        view.open_at_place(let_go.place);
        view.hold_keys();
        view
    }
}

/// The file at `path` as it is now, to be read again.
pub(in crate::app) fn look_again(path: &Path) -> Result<Option<Stamp>, String> {
    let read = crate::state::private::member_path(path).map_err(|e| format!("{e:#}"))?;
    #[cfg(test)]
    crate::fs::read_watch::on_read(&read);
    let file = std::fs::metadata(read).map_err(|e| e.to_string())?;
    if !file.is_file() {
        return Err("it is no longer a file".to_owned());
    }
    Ok(Stamp::of(&file))
}

/// The file is there, to be read again into `view`: it says so if it isn't as
/// it was. `view.file` stays as it was until the text is in, so a file that
/// can't be read this time says so the next time too.
pub(super) fn found_again(view: &mut PagerView, file: Option<&Stamp>) {
    if file != view.file.as_ref() {
        view.say_too("the file has changed since it was closed");
    }
}

/// None of the file could be read again, and `why`: `view` is a row once more.
pub(super) fn back_to_a_row(view: &mut PagerView, why: &str) {
    let lost = view.wait_no_more();
    view.no_other_side();
    view.no_more_below();
    view.line_count_hint = None;
    view.loading = None;
    view.show_only(format!(
        "[its text is gone, and can't be read again: {why}]"
    ));
    view.say_too("it can't be read again");
    if lost {
        view.say_too("nothing was copied");
    }
}
