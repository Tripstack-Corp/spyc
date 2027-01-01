//! Opening a folder off the loop (#60): asking for it, landing it, and what
//! the user types in between.
//!
//! The read runs on a file-op worker, so a dead or slow folder holds nothing
//! up: frames, panes, `^a` chords and other projects go on. Only the list
//! waits. `Enter` then `dd` has to delete in the folder `Enter` opens, so the
//! list's keys and pastes are held ([`App::held_for_folder`]) and given to it
//! in order once the folder is open ([`App::settle_typed_ahead`]). They are
//! dropped, never run in the folder being left, when the opening fails, is
//! given up or is replaced, and when the user is no longer at that list.
//!
//! The user didn't ask for a folder an agent opens ([`Want::agents`]), so the
//! list's keys stay with the rows they see until it lands, and one they ask for
//! themselves is not the agent's to replace.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crossterm::event::{Event, KeyCode};

use super::FarFile;
use crate::Tui;
use crate::app::file_ops::FileOp;
use crate::app::file_ops::PagerDest;
use crate::app::graveyard_ops::GraveyardOp;
use crate::app::pager_handler::{Beside, FoundFile, waits_for};
use crate::app::route::{InputKind, InputSink, route_input};
use crate::app::scheduler::Deadline;
use crate::app::state::folder::{
    After, DROPPED, FolderRead, Found, Opening, Seek, TypedAhead, Want,
};
use crate::app::state::{Focus, Side};
use crate::app::{ActivateIntent, App, Effect, ForegroundExec, RunCtx};
use crate::fs::ops::format_size;
use crate::mcp_cmd::McpResponse;
use crate::pane::pathref::PathRef;

/// How long a folder may take before the prompt row says it is opening
/// (DESIGN.md → "No spinners on the hot path").
const NOTICE_AFTER: Duration = Duration::from_millis(50);

const fn runs_a_program(effect: &Effect) -> bool {
    matches!(effect, Effect::ForegroundExec { .. })
}

/// Whether `effect` has the graveyard's worker remove files or bring some back.
const fn changes_files(effect: &Effect) -> bool {
    matches!(effect, Effect::Graveyard(op) if !matches!(op, GraveyardOp::Count { .. }))
}

/// What the prompt row says as the keys after such an effect wait for it.
const WAIT_FOR_FILES: &str = "working on files: what you typed next waits for that (Esc drops it)";

/// What it says once the user has gone on from there.
const LEFT_FILES: &str = "what you typed while spyc worked on files was dropped";

/// The folder an [`Effect::ChangeDir`] asks for; `None` for any other.
fn folder_wanted(effect: Effect) -> Option<Want> {
    let Effect::ChangeDir {
        path,
        focus,
        on_ok,
        err_prefix,
    } = effect
    else {
        return None;
    };
    Some(Want {
        focus,
        on_ok,
        ..Want::new(path, Seek::Folder, err_prefix)
    })
}

/// `why` a folder didn't open, after what the asker wants said first.
fn failure(prefix: &str, why: &str) -> String {
    if prefix.is_empty() {
        return why.to_owned();
    }
    format!("{prefix}: {why}")
}

/// What an agent is told whose call has to wait for `opening`.
fn refused_for(opening: &Opening) -> McpResponse {
    let (what, shown) = (opening.what(), opening.shown_as());
    McpResponse::Error {
        message: format!("{what} is opening, {shown}: try again once it has"),
    }
}

impl App {
    /// Move the focused column to a folder, or the one the prompt being answered
    /// was opened on: the read to run on a worker, or `None` for a folder of a
    /// mounted archive, which is open at once.
    pub(in crate::app) fn ask_for_folder(&mut self, want: Want) -> Option<FileOp> {
        self.ask_for_folder_in(self.state.asked_side(), want)
    }

    /// Run a `:` command line on what its prompt was opened on. A folder it
    /// goes to opens in that column, though another has the focus by now. An
    /// archive is mounted for the user at the list only, as for `J`.
    pub(in crate::app) fn run_typed_command(&mut self, line: &str) -> Vec<Effect> {
        let effects = self.dispatch_command(line);
        if self.state.asked_side() == self.state.focused_side() {
            return effects;
        }
        let there = |effect| match effect {
            Effect::ChangeDir { ref path, .. } => {
                let path = self.state.asked_dir().join(path);
                if self.unmounted_archive_of(&path).is_some() {
                    self.say_not_opened(&path);
                    return None;
                }
                let op = self.ask_for_folder(folder_wanted(effect)?)?;
                Some(Effect::FileOp(op))
            }
            effect => Some(effect),
        };
        effects.into_iter().filter_map(there).collect()
    }

    /// [`Self::ask_for_folder`], in `side`.
    pub(in crate::app) fn ask_for_folder_in(
        &mut self,
        side: Side,
        mut want: Want,
    ) -> Option<FileOp> {
        let path = self.state.col(side).listing.dir.join(&want.path);
        self.wants_far(&path, &mut want);
        // Any other seek is of a path on disk.
        let plain = matches!(want.seek, Seek::Folder | Seek::OrFile);
        if plain && self.state.enter_mounted(side, &path) {
            // An opening of its own, though it has ended already.
            self.state.folders.asked += 1;
            self.settle_in(side, want.agents);
            let gone = self.slot_not_in_its_archive(side, &want);
            self.arrive(side, want.focus, want.on_ok);
            if let Some(gone) = gone {
                self.state.flash_error(gone);
            }
            if let After::Remember(typed) = want.after {
                self.state.jump_history.push(&typed);
            }
            return None;
        }
        let from_lua = self.runtime.lua_events.applying_requests;
        // A half-typed `dd` ends here, or its other key would finish it on the
        // rows being left. As an agent's folder opens they are still the
        // user's, and it ends once the folder lands.
        if !want.agents {
            self.end_chord_of(side);
        }
        let open = self
            .state
            .begin_opening(side, want, Instant::now(), from_lua);
        Some(FileOp::OpenFolder(Box::new(open)))
    }

    /// End a chord half typed at the rows of `side`, which are giving way or
    /// which an agent picks or filters. A `^a` chord isn't the list's, and one
    /// typed in another project isn't this one's.
    pub(in crate::app) fn end_chord_of(&mut self, side: Side) {
        let chord = self.state.resolver.pending_display();
        if self.is_at(side) && chord.is_some_and(|chord| !chord.contains('^')) {
            self.state.resolver.cancel();
            self.clear_chord_hint();
        }
    }

    /// Open a folder from here on, rather than return its read as an effect.
    pub(in crate::app) fn open_folder(&mut self, want: Want) {
        self.open_folder_in(self.state.focused_side(), want);
    }

    /// [`Self::open_folder`], in `side`.
    pub(in crate::app) fn open_folder_in(&mut self, side: Side, want: Want) {
        if let Some(op) = self.ask_for_folder_in(side, want) {
            self.spawn_file_op(op);
        }
    }

    /// Open what the pane printed in the list. The list has the keys from now,
    /// since those typed next are for the folder, and the pane gets them back
    /// if nothing opens.
    pub(in crate::app) fn open_from_pane(&mut self, want: Want) {
        let from_pane = self.state.pane_focused();
        self.state.active_project_mut().focus = Focus::FileList;
        self.view.needs_full_repaint = true;
        self.open_folder(want);
        if let Some(opening) = self.state.cur_mut().opening.as_mut() {
            opening.from_pane = from_pane;
        }
    }

    /// Execute an [`Effect::ChangeDir`]. Whether the folder is still opening,
    /// so that the effects after it are to wait ([`Self::after_folder`]).
    pub(in crate::app) fn change_folder(&mut self, effect: Effect) -> bool {
        let Some(want) = folder_wanted(effect) else {
            return false;
        };
        let Some(op) = self.ask_for_folder(want) else {
            return false;
        };
        self.spawn_file_op(op);
        true
    }

    /// Run `effects` once the folder the focused column is opening is open:
    /// they were asked for as if it already were.
    pub(in crate::app) fn after_folder(&mut self, effects: impl Iterator<Item = Effect>) {
        if let Some(opening) = self.state.cur_mut().opening.as_mut() {
            opening.effects.extend(effects);
        }
    }

    /// `side` is in the folder asked for.
    fn arrive(&mut self, side: Side, focus: Option<PathBuf>, on_ok: Option<String>) {
        if let Some(path) = focus {
            self.state.focus_on_path_in(side, &path);
        }
        if let Some(said) = on_ok {
            self.state.flash_info(said);
        }
        // A selection is of places on the screen, which now show other files and another path.
        if !self.state.in_background {
            self.view.list_selection = None;
            self.view.chrome_selection = None;
        }
        self.reconcile_harpoon();
        self.view.project_mut().context_dirty = true;
    }

    /// Land the read of opening `number`, in the project that asked, and return
    /// what is to follow. An opening that has ended is dropped.
    pub(in crate::app) fn land_folder(
        &mut self,
        number: u64,
        read: Result<Found, String>,
    ) -> Vec<Effect> {
        let Some((side, opening)) = self.state.end_opening(number) else {
            return self.land_beside(number, read);
        };
        if let After::Project(focus, sink) = opening.want.after {
            return self.land_project(side, opening, (focus, sink), read);
        }
        // An agent out of the user's view says nothing in it.
        let users = opening.users;
        let kept = (!users && self.state.in_background).then(|| self.state.flash.clone());
        let landed = read.and_then(|mut found| {
            let read = std::mem::replace(&mut found.read, FolderRead::Same);
            self.install_found(side, &opening, read)
                .map(|folder| (folder, found))
        });
        let result = landed.as_ref().map(|_| ()).map_err(Clone::clone);
        let then = match landed {
            Ok((folder, found)) => self.folder_opened(side, opening, folder, found),
            Err(why) => self.folder_failed(side, opening, &why),
        };
        self.answer_folder(number, result);
        if let Some(kept) = kept {
            self.state.flash = kept;
        }
        then
    }

    /// Put `side` in the folder `opening` read. Whether it is one: a link may
    /// lead to a file. The error says why the column stays.
    fn install_found(
        &mut self,
        side: Side,
        opening: &Opening,
        mut read: FolderRead,
    ) -> Result<bool, String> {
        if matches!(read, FolderRead::NotAFolder) {
            return Ok(false);
        }
        if opening.relisted {
            read = self.state.keeping_newer_listing(side, read);
        }
        self.state
            .land_read(side, read, opening.users)
            .map_err(|e| format!("{e:#}"))?;
        self.settle_in(side, opening.want.agents);
        // A project the user comes to is listed again as they do.
        self.state.folders.relist |=
            (opening.unheard || opening.relisted) && !self.state.in_background;
        Ok(true)
    }

    /// Whether the user is still at `side`, where a folder has landed. One who
    /// went on to a split that is still to open has left the list.
    pub(super) fn is_at(&self, side: Side) -> bool {
        !self.state.in_background
            && self.state.focused_side() == side
            && !(side == Side::Left && self.coming_split_has_the_keys())
    }

    pub(super) fn folder_failed(&mut self, side: Side, opening: Opening, why: &str) -> Vec<Effect> {
        let why = if opening.from_lua {
            // It names what the script passed.
            spyc_jar::clean::shown_joined(why, spyc_jar::client::SHOWN_AT_MOST)
        } else {
            why.to_owned()
        };
        self.state
            .flash_error(failure(&opening.want.err_prefix, &why));
        let typed_at_it = self.is_at(side) && opening.users && !opening.want.agents;
        self.back_from(side, &opening);
        if typed_at_it {
            self.note_failed_open();
        }
        // As after any effect that failed. What was typed, and the rest of a
        // script, are for a folder that isn't open.
        if self.is_at(side) {
            opening.effects
        } else {
            Vec::new()
        }
    }

    /// `opening` ended with `side` in no folder: put back what it was asked
    /// over, and give the pane the keys it had.
    pub(super) fn back_from(&mut self, side: Side, opening: &Opening) {
        // The folder it stays in may have gone since. A failure to send it home
        // waits for the next refresh.
        if !matches!(opening.want.after, After::SentHome) {
            self.state.check_columns();
        }
        // Else the user went elsewhere from the list it gave them.
        let project = self.state.active_project();
        let at_list = project.focus == Focus::FileList && self.state.focused_side() == side;
        if side == Side::Right {
            self.b_did_not_open(opening);
        }
        if opening.from_pane && at_list && self.runtime.project().pane_tabs.is_some() {
            self.state.active_project_mut().focus = Focus::Pane;
            self.view.needs_full_repaint = true;
        }
    }

    /// `side` is in a folder. If it is a `b` that opens, what it covers is its
    /// to give back, and an `agents` one is where its next calls go. A user who
    /// opens a folder in `a` stays there, with the keys typed for it, and the
    /// agent's next calls go there too.
    fn settle_in(&mut self, side: Side, agents: bool) {
        if side == Side::Right {
            let opened = self.b_is_theirs();
            let moves = opened && agents && !self.user_waits_in_a();
            let split = self.state.active_project_mut().vsplit.as_mut();
            if let Some(split) = split.filter(|_| moves) {
                split.focus = Side::Right;
            }
        }
        if agents {
            self.end_chord_of(side);
        }
    }

    /// Whether the user opens a folder in `a`, or the keys typed for one wait.
    fn user_waits_in_a(&self) -> bool {
        self.folder_is_opening(Side::Left) || self.state.folders.typed_ahead.is_some()
    }

    /// `opening` has landed in `side`, unless it led to a file (not a
    /// `folder`).
    fn folder_opened(
        &mut self,
        side: Side,
        opening: Opening,
        folder: bool,
        found: Found,
    ) -> Vec<Effect> {
        let here = self.is_at(side);
        let has_waiting = opening.has_waiting();
        let from_lua = opening.from_lua;
        let agents = opening.want.agents;
        if here && from_lua {
            self.runtime.lua_events.applying_requests = true;
        }
        let Found {
            row,
            printed,
            said,
            mut far,
            file,
            ..
        } = found;
        let Opening {
            mut want,
            mut typed,
            asked,
            effects,
            requests,
            ..
        } = opening;
        let of_the_path = said.clone();
        if folder {
            self.arrive(side, row.clone().or(want.focus), said.or(want.on_ok.take()));
        }
        if agents {
            typed.clear();
        }
        // A word on a file leaves the list the keys.
        let mut to = if folder || matches!(far, Some(FarFile::Word { .. })) {
            InputSink::Resolver
        } else {
            InputSink::PagerKey
        };
        let openings = self.state.folders.asked;
        let mut then = match want.after {
            _ if let Some(file) = far.take() => self.far_file_landed(file, here, &mut typed),
            After::IfAFile(intent) if !folder => {
                self.open_landed(&want.path, intent, here, from_lua)
            }
            After::OpenEntry(path, intent) => {
                to = InputSink::PagerKey;
                self.open_landed(&path, intent, here, from_lua)
            }
            After::Printed { open } => {
                if open && printed.is_some() {
                    to = InputSink::PagerKey;
                } else {
                    to = InputSink::Resolver;
                }
                self.printed_opened(printed, of_the_path, open, here)
            }
            After::Shows(dest) => {
                let file = file.filter(|_| here && self.may_show(dest, from_lua));
                let shown = self.file_landed(&want.path, file, dest, want.on_ok, &mut typed);
                to = shown.1;
                shown.0.into_iter().collect()
            }
            After::Remember(typed) => {
                self.state.jump_history.push(&typed);
                Vec::new()
            }
            After::Navigated => {
                self.say_navigated(side);
                Vec::new()
            }
            after @ (After::Restored(_) | After::Reopened(_)) => {
                self.b_is_back(side, after, row.as_deref(), &mut typed);
                Vec::new()
            }
            After::SentHome => {
                typed.clear();
                Vec::new()
            }
            // `land_project` has a project.
            After::Stay | After::IfAFile(_) | After::Project(..) => Vec::new(),
        };
        if !here {
            if has_waiting {
                self.say_dropped();
            }
            return then;
        }
        // It led to a file, which is opening now: what followed it follows that.
        if self.state.folders.asked != openings
            && let Some(file) = self.state.col_mut(side).opening.as_mut()
        {
            file.asked = asked;
            file.typed = typed;
            file.effects = effects;
            file.requests = requests;
            return then;
        }
        then.extend(effects);
        // What the script asked for after the folder is for the folder.
        then.extend(self.answering(None, |app| app.apply_lua_requests(requests)));
        self.type_ahead(side, typed, to);
        then
    }

    /// A session's `b`, or one that was closed, is open again, beside the
    /// `archive` it was in if that is so.
    fn b_is_back(
        &mut self,
        side: Side,
        after: After,
        archive: Option<&Path>,
        typed: &mut Vec<Event>,
    ) {
        match (after, archive) {
            (After::Reopened(was), archive) => {
                if !self.list_reopened(side, &was, archive, !typed.is_empty()) {
                    typed.clear();
                }
            }
            (After::Restored(saved), None) => self.state.restore_column(side, &saved),
            (_, Some(archive)) => self.say_beside(archive),
            _ => {}
        }
    }

    /// Hold what was `typed` until the list, or the view that has opened over
    /// it, is ready for it.
    pub(in crate::app) fn type_ahead(&mut self, side: Side, typed: Vec<Event>, to: InputSink) {
        if typed.is_empty() {
            return;
        }
        if self.state.in_background {
            self.say_dropped();
            return;
        }
        self.state.folders.typed_ahead = Some(TypedAhead {
            project: self.state.active,
            side,
            dir: self.state.col(side).listing.dir.clone(),
            events: typed,
            to,
            after_a_chord: false,
            after_a_removal: false,
        });
    }

    /// What takes a key typed now.
    pub(in crate::app) fn keys_go_to(&mut self) -> InputSink {
        self.snapshot_pane_routing();
        route_input(self.route_snapshot(), InputKind::Paste)
    }

    /// Open the file a landing found. A user who has gone from the list, to
    /// the pane, a prompt or the other column (not `here`), keeps the keys and
    /// the terminal, and is told. A script may ask from anywhere.
    fn open_landed(
        &mut self,
        path: &Path,
        intent: ActivateIntent,
        here: bool,
        from_lua: bool,
    ) -> Vec<Effect> {
        if here && (from_lua || self.keys_go_to() == InputSink::Resolver) {
            return self.activate_file(path, intent);
        }
        self.say_not_opened(path);
        Vec::new()
    }

    /// Whether a file that landed may take the screen for `dest`: not one of a
    /// user who has left the list ([`Self::open_landed`]), or who is leaving.
    fn may_show(&mut self, dest: PagerDest, from_lua: bool) -> bool {
        let from_anywhere = from_lua || matches!(dest, PagerDest::Back { .. });
        !self.is_leaving() && (from_anywhere || self.keys_go_to() == InputSink::Resolver)
    }

    /// Show the `file` that landed, and `said` of it, or say that it isn't opened
    /// if there is none to show: what is to follow, and what
    /// takes the keys `typed` meanwhile. An image takes none, since it shows
    /// later, and the list isn't what they were for.
    fn file_landed(
        &mut self,
        path: &Path,
        file: Option<Box<FoundFile>>,
        dest: PagerDest,
        said: Option<String>,
        typed: &mut Vec<Event>,
    ) -> (Option<Effect>, InputSink) {
        let Some(file) = file else {
            typed.clear();
            self.say_not_opened(path);
            return (None, InputSink::PagerKey);
        };
        let shown = self.show_file(path, *file, dest);
        if let Some(said) = said
            && let Some(pager) = self.view.project_mut().pager.as_mut()
        {
            pager.flash = Some(said);
        }
        if shown.is_some() && !typed.is_empty() {
            typed.clear();
            self.say_dropped();
        }
        let to = match self.keys_go_to() {
            // Nothing could show it: they aren't for the list.
            InputSink::Resolver if shown.is_none() => InputSink::PagerKey,
            sink => sink,
        };
        (shown, to)
    }

    /// `gf` and `gF` have landed: the pane leaves its scrollback, and the file
    /// `printed` opens at its line or the line is said. None is printed when it
    /// was a folder. What there is to say `of_the_path` is said where it shows.
    fn printed_opened(
        &mut self,
        printed: Option<PathRef>,
        of_the_path: Option<String>,
        open: bool,
        here: bool,
    ) -> Vec<Effect> {
        self.leave_scrollback(here);
        let Some(PathRef { path, line }) = printed else {
            return Vec::new();
        };
        if !open {
            if let Some(line) = line.filter(|_| of_the_path.is_none()) {
                let name = path.file_name().unwrap_or(path.as_os_str());
                let name = name.to_string_lossy();
                self.state.flash_info(format!("{name}:{line}"));
            }
            return Vec::new();
        }
        if !here || self.keys_go_to() != InputSink::Resolver {
            self.say_not_opened(&path);
            return Vec::new();
        }
        // Not `activate_file`: an archive or an image the pane names is shown
        // as text, at its line.
        let dest = PagerDest::Overlay {
            scroll: line.map(|line| line.saturating_sub(1)),
        };
        let seek = self.file_seek(&path, None);
        let read = self.open_file(&path, seek, dest, of_the_path);
        read.map(Effect::FileOp).into_iter().collect()
    }

    /// The pane leaves its scrollback, a path in it having been opened, if the
    /// user is still `here`.
    pub(super) fn leave_scrollback(&mut self, here: bool) {
        if here
            && let Some(tabs) = self.runtime.project_mut().pane_tabs.as_mut()
            && tabs.active().is_scrolling()
        {
            tabs.active_mut().exit_scroll_mode();
        }
    }

    pub(super) fn say_not_opened(&mut self, path: &Path) {
        let name = path.file_name().unwrap_or(path.as_os_str());
        let name = name.to_string_lossy();
        self.state
            .flash_info(format!("not opened, since you had left the list: {name}"));
    }

    pub(in crate::app) fn say_dropped(&mut self) {
        self.state.flash_info(DROPPED);
    }

    /// Whether a quit, a detach or a handover is asked for.
    pub(in crate::app) const fn is_leaving(&self) -> bool {
        self.state.should_quit
            || self.runtime.detach_pending
            || self.runtime.handover_state.asked
            || self.runtime.handover_state.held()
    }

    /// Why an agent or a script may not pick or filter now: it would be in the
    /// folder being left, and go as the other lands. A file leaves the list as it is.
    pub(in crate::app) fn no_picks_while_opening(&self) -> Option<McpResponse> {
        let opening = self.state.col(self.agents_column()).opening.as_ref()?;
        (!opening.is_file()).then(|| refused_for(opening))
    }

    /// The column an agent's calls are for: the `b` one is opening, which the
    /// user isn't in yet, or theirs.
    pub(super) fn agents_column(&self) -> Side {
        let b = self.state.get_col(Side::Right);
        let opening = b.and_then(|b| b.opening.as_ref());
        if opening.is_some_and(|opening| opening.want.agents) {
            return Side::Right;
        }
        self.state.focused_side()
    }

    /// Why an agent may not open a folder now: the user is opening one, in one
    /// of `sides`, and would lose it, and the keys typed for it, even to a path
    /// that isn't there.
    pub(super) fn no_agents_folder_in(
        &self,
        sides: impl Iterator<Item = Side>,
    ) -> Option<McpResponse> {
        let mut openings = sides.filter_map(|side| self.state.col(side).opening.as_ref());
        openings.find(|o| o.is_the_users()).map(refused_for)
    }

    /// Whether an action on the list's selection has to wait, and say so: the
    /// rows are about to be another folder's, and it isn't one of the list's
    /// own keys, which are held.
    pub(in crate::app) fn refused_while_opening(&mut self) -> bool {
        let opening = self.state.cur().opening.as_ref();
        let what = opening.filter(|o| !o.want.agents).map(Opening::what);
        if let Some(what) = what {
            self.state.flash_error(format!(
                "{what} is opening: try again once it has, or Esc in the list"
            ));
        }
        what.is_some()
    }

    /// Whether `side`'s rows are about to give way to another folder's, as the
    /// user knows. One an agent asked for leaves them theirs until it lands.
    pub(in crate::app) fn folder_is_opening(&self, side: Side) -> bool {
        let opening = self.state.col(side).opening.as_ref();
        opening.is_some_and(|opening| !opening.want.agents)
    }

    /// Whether the frame can wait for the folder the focused column is
    /// opening: the prompt row doesn't say so yet.
    pub(in crate::app) fn folder_may_be_quick(&self) -> bool {
        let opening = self.state.cur().opening.as_ref();
        opening.is_some_and(|opening| !opening.shown)
    }

    /// Hold a key or paste meant for the list while its folder opens, and until
    /// it has taken those typed before. `Esc` gives the folder up. A chord with
    /// `^a` isn't the list's, so it goes on.
    ///
    /// Nor is a key held for a folder an agent opens: it is for the rows the
    /// user sees. A `b` an agent opens has none, and a key typed there is
    /// dropped as it lands.
    pub(in crate::app) fn held_for_folder(&mut self, event: &Event) -> bool {
        let col = self.state.cur();
        let ahead = self.state.folders.typed_ahead.as_ref();
        let ahead = ahead.is_some_and(|ahead| self.is_where_typed(ahead));
        if self.coming_split_has_the_keys() || (col.opening.is_none() && !ahead) {
            return self.is_the_splits(event) || self.typed_for_a_failed_folder(event);
        }
        let agents = col.opening.as_ref().is_some_and(|o| o.want.agents);
        let acts_on_rows = agents && !ahead && !col.unread;
        if let Event::Key(key) = event {
            let chord = self.state.resolver.is_pending();
            if crate::app::util::is_spyc_meta_when_pane_focused(*key, chord, true) {
                return false;
            }
            let ends_chord = acts_on_rows && chord;
            if key.code == KeyCode::Esc && key.modifiers.is_empty() && !ends_chord {
                self.give_up_folder();
                return true;
            }
        }
        if acts_on_rows {
            return false;
        }
        crate::key_trace::log("  held: a folder is opening");
        let opening = self.state.cur_mut().opening.as_mut();
        if let Some(opening) = opening.filter(|_| !(agents && ahead)) {
            opening.typed.push(event.clone());
        } else if let Some(ahead) = self.state.folders.typed_ahead.as_mut() {
            ahead.events.push(event.clone());
        }
        true
    }

    /// Whether `event` is for the file the split waits for: the `Esc` that gives
    /// it up, and what is typed once the split is to have the keys. The list goes
    /// on until then.
    fn is_the_splits(&mut self, event: &Event) -> bool {
        if !self.split_waits() {
            return false;
        }
        if let Event::Key(key) = event {
            let chord = self.state.resolver.is_pending();
            if crate::app::util::is_spyc_meta_when_pane_focused(*key, chord, true) {
                return false;
            }
            if key.code == KeyCode::Esc && key.modifiers.is_empty() {
                self.give_up_beside();
                return true;
            }
        }
        self.held_for_split(event)
    }

    /// Stay in the folder the column is in. The read may never end: its worker
    /// is left to it, and what it lands is dropped, unless the folder is asked
    /// for again by then ([`Self::let_out`]).
    fn give_up_folder(&mut self) {
        self.state.folders.typed_ahead = None;
        let side = self.state.focused_side();
        let Some(opening) = self.state.cur_mut().opening.take() else {
            return;
        };
        let folder = opening.shown_as();
        self.back_from(side, &opening);
        let mut said = format!("gave up opening {folder}");
        // They were to run in it.
        let here = (self.state.active, side);
        if self.state.folders.startup_at == Some(here)
            && !std::mem::take(&mut self.state.startup_commands).is_empty()
        {
            said.push_str("; the `-c` commands after it were dropped");
        }
        self.state.flash_info(said);
    }

    /// Whether the user is still in the column and folder `ahead` was typed for.
    /// One who went on to a split that is still to open has left the list.
    fn is_where_typed(&self, ahead: &TypedAhead) -> bool {
        let left = ahead.to == InputSink::Resolver && self.coming_split_has_the_keys();
        !left
            && self.state.active == ahead.project
            && self.state.focused_side() == ahead.side
            && self.state.cur().listing.dir == ahead.dir
    }

    /// The mouse has moved `side`'s cursor: the keys that wait for a removal
    /// there would go on from a row they weren't typed for.
    pub(in crate::app) fn drop_keys_after_a_removal(&mut self, side: Side) {
        let project = self.state.active;
        let waits = |ahead: &mut TypedAhead| {
            ahead.after_a_removal && (ahead.project, ahead.side) == (project, side)
        };
        if self.state.folders.typed_ahead.take_if(waits).is_some() {
            self.state.flash_info(LEFT_FILES);
        }
    }

    /// Give the list what was typed while its folder opened, or `W l`'s what was
    /// typed before it was drawn, as if typed now,
    /// each key after a frame that nobody sees: `PageDown` moves by the pages,
    /// and a pager by the height, that a frame settles. A chord under way ends
    /// first, since a held key would end it instead.
    ///
    /// A key that removes files, or brings them back, holds those after it
    /// until that is done, as they are for the rows it leaves. A user who goes
    /// elsewhere meanwhile leaves them behind.
    pub(in crate::app) fn settle_typed_ahead(
        &mut self,
        ctx: &mut RunCtx,
        terminal: &mut Tui,
        fg: &ForegroundExec,
    ) {
        let Some(mut ahead) = self.state.folders.typed_ahead.take() else {
            return;
        };
        if self.state.resolver.is_pending() {
            ahead.after_a_chord = true;
            self.state.folders.typed_ahead = Some(ahead);
            return;
        }
        let sink = self.keys_go_to();
        let still_there = sink == ahead.to && self.is_where_typed(&ahead);
        let moves_on = still_there && self.folder_is_opening(ahead.side);
        // A chord, or a script during a removal, that opens something else isn't
        // what the keys before it were for. An effect that came with this one is.
        let left = !still_there || (moves_on && (ahead.after_a_chord || ahead.after_a_removal));
        if !left && ahead.after_a_removal && self.runtime.graveyard.changes_files() {
            self.state.folders.typed_ahead = Some(ahead);
            return;
        }
        ctx.draw.mark(2);
        if left {
            self.worktrees_have_been_typed_at();
            if ahead.after_a_removal {
                self.state.flash_info(LEFT_FILES);
            } else {
                self.say_dropped();
            }
            return;
        }
        let mut events = ahead.events.into_iter();
        loop {
            // A key may open a folder too: those after it are for that one. One
            // an agent opens meanwhile takes none.
            let opening = self.state.cur_mut().opening.as_mut();
            if let Some(opening) = opening.filter(|o| !o.want.agents) {
                let since = std::mem::take(&mut opening.typed);
                opening.typed = events.chain(since).collect();
                break;
            }
            let Some(event) = events.next() else { break };
            self.settle_unseen_frame(terminal);
            crate::key_trace::log(if ahead.to == InputSink::PagerKey {
                "  given to the pager"
            } else {
                "  given to the list"
            });
            let effects = match self.give_held(event) {
                Ok(effects) => effects,
                Err(e) => {
                    self.state.flash_error(format!("{e:#}"));
                    break;
                }
            };
            let ends_here = effects.iter().any(runs_a_program);
            let removes = effects.iter().any(changes_files);
            self.run_effects(effects, terminal, fg);
            // As `take_input` ends a key.
            if std::mem::take(&mut self.view.input_went_to_pager) {
                self.relocate_flash_into_pager();
            }
            // What was typed before a program took the terminal, or after a quit
            // or a detach was asked for, is dropped, as in `dispatch_effective`,
            // and so is what follows a worktree not opened.
            if ends_here || self.is_leaving() || self.worktrees_refused() {
                break;
            }
            self.snapshot_pane_routing();
            if removes && self.runtime.graveyard.changes_files() && events.len() > 0 {
                self.state.folders.typed_ahead = Some(TypedAhead {
                    project: ahead.project,
                    side: ahead.side,
                    dir: ahead.dir,
                    events: events.collect(),
                    // A `q` before the removal has closed the view they began in.
                    to: self.keys_go_to(),
                    after_a_chord: false,
                    after_a_removal: true,
                });
                break;
            }
        }
        self.worktrees_have_been_typed_at();
        // A question a key raised takes what was typed ahead, as ever.
        ctx.question_up = self.question_up();
    }

    /// Say in the prompt row that a folder is still opening, once, when it has
    /// taken [`NOTICE_AFTER`]. One wake, and none after it. Whether the frame
    /// changed.
    pub(in crate::app) fn settle_folder_notice(&mut self, now: Instant, ctx: &mut RunCtx) -> bool {
        let opening = self.state.cur_mut().opening.as_mut();
        let opening = opening.map(|opening| (opening.asked, &mut opening.shown));
        let project = self.view.project_mut();
        let beside = project.beside.iter_mut().chain(&mut project.turning);
        let beside = beside.map(|beside| (beside.asked, &mut beside.shown));
        let waiting = opening.into_iter().chain(beside);
        let first = waiting
            .filter(|(_, shown)| !**shown)
            .min_by_key(|(asked, _)| *asked);
        let Some((asked, shown)) = first else {
            ctx.scheduler.disarm(Deadline::FolderNotice);
            return false;
        };
        let due = asked + NOTICE_AFTER;
        if now < due {
            ctx.scheduler.arm(Deadline::FolderNotice, due);
            return false;
        }
        *shown = true;
        ctx.scheduler.disarm(Deadline::FolderNotice);
        self.say_turning();
        ctx.draw.mark(3);
        true
    }

    /// The prompt row's line for a folder slow to open, or a `W l` slow to list.
    /// How to leave comes first, where a long path can't push it off.
    pub(in crate::app) fn folder_notice(&self) -> Option<String> {
        if let Some(notice) = self.worktrees_notice() {
            return Some(notice);
        }
        let ahead = self.state.folders.typed_ahead.as_ref();
        if ahead.is_some_and(|ahead| ahead.after_a_removal && self.is_where_typed(ahead)) {
            return Some(WAIT_FOR_FILES.to_owned());
        }
        let Some(opening) = self.opening_with_the_keys() else {
            let beside = self.view.project().beside.as_ref();
            return beside.and_then(Beside::notice);
        };
        opening.shown.then(|| {
            if opening.is_file() {
                return waits_for(&opening.want.path, opening.to_download);
            }
            let folder = opening.shown_as();
            let so_far = opening.coming.map_or_else(String::new, |of| {
                let (came, size) = (format_size(of.came), format_size(of.size));
                format!(", {came} of {size} so far")
            });
            format!("opening{so_far} (Esc gives up): {folder}")
        })
    }

    /// What the focused column is opening, unless a split on its way has the keys:
    /// `Esc` gives that up.
    fn opening_with_the_keys(&self) -> Option<&Opening> {
        let opening = self.state.cur().opening.as_ref();
        opening.filter(|_| !self.coming_split_has_the_keys())
    }

    /// What tells whether a notice, the prompt row's or a table's, has changed.
    pub(in crate::app) fn notice_shown(&self) -> [Option<(bool, Option<u64>)>; 2] {
        let opening = self.opening_with_the_keys();
        let project = self.view.project();
        let of = |beside: &Beside| (beside.shown, beside.to_download);
        let row = opening
            .map(|o| (o.shown, o.to_download.or(o.coming.map(|of| of.came))))
            .or_else(|| project.beside.as_ref().map(of));
        [row, project.turning.as_ref().map(of)].map(|notice| notice.filter(|(shown, _)| *shown))
    }
}
