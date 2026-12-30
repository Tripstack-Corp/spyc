//! Opening a project off the loop (#60): `Space n`, and a closed one in
//! `Space j`. It is an opening of the column the user asked from, so the notice,
//! `Esc`, and the keys typed meanwhile go as they do for a folder
//! ([`super::opening`]). The column stays where it is. The project is made only
//! as its read lands, whole, so one given up leaves nothing half open.

use std::path::PathBuf;

use crossterm::event::Event;

use crate::app::route::InputSink;
use crate::app::state::folder::{After, FolderRead, Found, Opening, Seek, TypedAhead, Want};
use crate::app::state::{Focus, Side};
use crate::app::{App, Effect};
use crate::state::sessions::SavedProject;

impl App {
    /// Have a worker look for the project at `path`, or the closed one `saved`,
    /// and go to it once it has.
    pub(in crate::app) fn ask_for_project(
        &mut self,
        path: PathBuf,
        saved: Option<Box<SavedProject>>,
        err_prefix: String,
    ) {
        // The folder under way is the user's, and so are the keys typed for it.
        if self.refused_while_opening() {
            return;
        }
        let seek = Seek::Project(self.state.project_seek(saved));
        let want = Want::new(path, seek, err_prefix);
        if self.state.pane_focused() {
            self.open_from_pane(want);
        } else {
            self.open_folder(want);
        }
        let sink = self.keys_go_to();
        let focus = self.state.active_project().focus;
        if let Some(opening) = self.state.cur_mut().opening.as_mut() {
            opening.want.after = After::Project(focus, sink);
        }
    }

    /// Land the read of a project that `opening` asked for. A user who has gone
    /// elsewhere since, `from` where they asked, isn't taken away from there,
    /// and is told.
    pub(super) fn land_project(
        &mut self,
        side: Side,
        opening: Opening,
        from: (Focus, InputSink),
        read: Result<Found, String>,
    ) -> Vec<Effect> {
        let found = match read {
            Ok(Found {
                read: FolderRead::Project(found),
                ..
            }) => *found,
            Ok(_) => return self.folder_failed(side, opening, "not a project"),
            Err(why) => return self.folder_failed(side, opening, &why),
        };
        let still_there = self.is_at(side)
            && (self.state.active_project().focus, self.keys_go_to()) == from
            // A chord half typed would end in the other project.
            && !self.state.resolver.is_pending();
        self.back_from(side, &opening);
        if !still_there {
            let project = opening.shown_as();
            self.state.flash_info(format!(
                "not opened, since you had left the list: {project}"
            ));
            return Vec::new();
        }
        self.open_found(found);
        self.type_ahead_here(opening.typed);
        let mut then = opening.effects;
        then.extend(self.apply_lua_requests(opening.requests));
        then
    }

    /// `typed` is for the list of the project just come to: with the folder it
    /// is opening, or at the next settle.
    fn type_ahead_here(&mut self, typed: Vec<Event>) {
        if typed.is_empty() {
            return;
        }
        let opening = self.state.cur_mut().opening.as_mut();
        if let Some(opening) = opening.filter(|opening| !opening.want.agents) {
            let since = std::mem::take(&mut opening.typed);
            opening.typed = typed.into_iter().chain(since).collect();
            return;
        }
        self.state.folders.typed_ahead = Some(TypedAhead {
            project: self.state.active,
            side: self.state.focused_side(),
            dir: self.state.cur().listing.dir.clone(),
            events: typed,
            to: InputSink::Resolver,
            after_a_chord: false,
            after_a_removal: false,
        });
    }
}
