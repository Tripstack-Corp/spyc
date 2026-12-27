//! A closed view shown again. One whose text was let go of
//! (`app::pager_history`) is read again from its file, at its place and as it
//! was shown.

use crate::app::App;
use crate::fs::file_parts::Stamp;
use crate::ui::pager::PagerView;

impl App {
    /// Show `view`, from the pager's history, in the shared slot, `said` in its
    /// title.
    pub(in crate::app) fn show_closed(&mut self, view: PagerView, said: String) {
        let (mut view, more) = self.read_again(view);
        view.flash = Some(match more {
            Some(more) => format!("{said} · {more}"),
            None => said,
        });
        self.view.project_mut().pager = Some(view);
        self.view.needs_full_repaint = true;
    }

    /// `row` with its text, read again if it was let go of, and what there is
    /// to say of that.
    fn read_again(&mut self, mut row: PagerView) -> (PagerView, Option<&'static str>) {
        let (Some(let_go), Some(path)) = (row.let_go, row.source_path.clone()) else {
            return (row, None);
        };
        let read = match std::fs::metadata(&path) {
            Ok(file) if file.is_file() => {
                let changed = Stamp::of(&file) != row.file;
                let view = self.view_of_file(&path, None, let_go.other_side);
                view.map(|view| (view, changed))
            }
            Ok(_) => Err("it is no longer a file".to_owned()),
            Err(e) => Err(e.to_string()),
        };
        match read {
            Ok((mut view, changed)) => {
                view.look_like(&row);
                view.open_at_place(let_go.place);
                let changed = changed.then_some("the file has changed since it was closed");
                (view, changed)
            }
            // The row stays one that can be read again, once the file is back.
            Err(why) => {
                row.show_only(format!(
                    "[its text is gone, and can't be read again: {why}]"
                ));
                (row, Some("it can't be read again"))
            }
        }
    }
}
