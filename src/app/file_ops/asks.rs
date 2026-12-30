//! The question before a copy or a move replaces a file: one for the whole of it, with
//! nothing written yet (#2771).
//!
//! Its worker looks first at what would be replaced ([`crate::fs::ops::Look`]). Where
//! nothing is, it goes straight on. Otherwise it ends there, and the loop asks. A yes
//! starts the copy again, now [`Allowed`] those files as they were: one that came or
//! changed since is skipped. A copy into an archive writes no file of the user's, and
//! what it replaces is known on the loop, so that one is asked about before it starts.
//!
//! A yes, and a move's prompt, are for the sources as they were then. When another file or a
//! folder has come to the path of one, nothing is moved or replaced (#2702).
//!
//! A move of an open archive closes it, which a no mustn't have done. So its look always
//! comes back to the loop, and only the move that follows passes the archive screen as one
//! that closes it.
//!
//! The question comes up only where the list has the keys, in the project it was asked
//! in. Until then it waits, and nothing is copied. A chord half typed there doesn't keep it
//! waiting: it is dropped, as nothing but the user's next key would end it. A key may be
//! typed for the list as the question comes up, so a yes is taken only from hands that were
//! still, and a key that is for something else is a no and goes there, with the first key of
//! its chord ([`super::still`]). None of it is saved: a question that is open or waits as spyc
//! ends is a no.

use std::collections::VecDeque;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::still::is_yes;
use super::{FileOp, FileOutcome, copying, run_file_op};
use crate::app::archive_route::PendingChange;
use crate::app::cooking::CookingGuard;
use crate::app::route::{InputKind, InputSink, route_input};
use crate::app::state::ProjectId;
use crate::app::state::worked_on::WorkedOn;
use crate::app::unseen_ends::AnsweredBy;
use crate::app::{App, Effect, Mode, Prompt, PromptKind, View};
use crate::fs::entry::{AsSeen, Seen};
use crate::fs::ops::{Copies, Look, May, Stopped, is_new_form};
use crate::keymap::Resolver;

/// A copy or a move, and the files the user said it may replace.
#[derive(Debug)]
pub struct Allowed {
    pub(super) op: FileOp,
    may: May,
}

impl Allowed {
    pub(in crate::app) const fn op(&self) -> &FileOp {
        &self.op
    }
}

/// A copy or a move that isn't begun, as it would replace files.
#[derive(Debug)]
pub struct Asks {
    /// As the user asked for it.
    op: FileOp,
    may: May,
    pub(super) picks: Option<WorkedOn>,
    /// The place the question names, tidied by the worker.
    place: Option<PathBuf>,
}

/// How far a worker's look has come. The loop and the worker each move it on once, and
/// the first does: a look that is stopped never goes on to the copy.
#[derive(Debug, Default, Clone)]
pub struct Count {
    phase: Arc<AtomicU8>,
    /// The look is all this worker does: the loop starts the copy or the move, asked about
    /// or not.
    comes_back: bool,
    /// Let go as it is stopped, though its worker waits on a disk that doesn't answer.
    cooking: Arc<Mutex<Option<CookingGuard>>>,
}

const LOOKING: u8 = 0;
const DONE: u8 = 1;
const STOPPED: u8 = 2;

impl Count {
    pub(super) fn new(cooking: Option<CookingGuard>, comes_back: bool) -> Self {
        Self {
            phase: Arc::default(),
            comes_back,
            cooking: Arc::new(Mutex::new(cooking)),
        }
    }

    fn is(&self, phase: u8) -> bool {
        self.phase.load(Ordering::Acquire) == phase
    }

    fn moves_to(&self, phase: u8) -> bool {
        (self.phase)
            .compare_exchange(LOOKING, phase, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    fn let_go(&self) {
        let mut cooking = self.cooking.lock().unwrap_or_else(PoisonError::into_inner);
        drop(cooking.take());
    }

    fn stop(&self) -> bool {
        let stopped = self.moves_to(STOPPED);
        if stopped {
            self.let_go();
        }
        stopped
    }

    /// The worker's end of it: whatever becomes of that, it no longer looks or cooks.
    pub(super) fn held(&self) -> Held {
        Held(self.clone())
    }
}

/// See [`Count::held`].
pub struct Held(pub(super) Count);

impl Drop for Held {
    fn drop(&mut self) {
        self.0.moves_to(DONE);
        self.0.let_go();
    }
}

/// The looks under way, and the questions that wait to be asked, oldest first.
#[derive(Default)]
pub struct Replacing {
    looks: Vec<Looking>,
    waiting: VecDeque<(ProjectId, Asks)>,
    /// The chord half typed in the list that ended as the last came to wait, in this pass of
    /// the loop.
    ended: Option<Resolver>,
}

struct Looking {
    project: ProjectId,
    count: Count,
    /// The copy or the move, in words.
    what: String,
    is_move: bool,
    picks: Option<WorkedOn>,
}

impl Replacing {
    /// Stop every look: spyc ends, which is a no.
    pub(in crate::app) fn stop_all(&self) {
        for look in &self.looks {
            look.count.stop();
        }
    }
}

impl FileOp {
    /// Whether it brings the user's files somewhere, and moves them.
    fn brings(&self) -> Option<bool> {
        match self {
            Self::Copy { .. } | Self::CopyOut(_) => Some(false),
            Self::Move { .. } => Some(true),
            Self::RenameEach { is_move, .. } => Some(*is_move),
            Self::Allowed(yes) => yes.op.brings(),
            _ => None,
        }
    }

    /// The copy or the move as the user asked for it, again.
    pub(in crate::app) fn as_asked(&self) -> Option<Self> {
        match self {
            Self::Copy { paths, dest } => Some(Self::Copy {
                paths: paths.clone(),
                dest: dest.clone(),
            }),
            Self::Move { paths, dest } => Some(Self::Move {
                paths: paths.clone(),
                dest: dest.clone(),
            }),
            Self::RenameEach { pairs, is_move } => Some(Self::RenameEach {
                pairs: pairs.clone(),
                is_move: *is_move,
            }),
            Self::CopyOut(copy) => copy.op().as_asked(),
            Self::Allowed(yes) => yes.op.as_asked(),
            _ => None,
        }
    }
}

/// `effect` without the user's yes, and what that was for.
pub(in crate::app) fn without_yes(effect: Effect) -> (Effect, Option<May>) {
    match effect {
        Effect::FileOp(FileOp::Allowed(yes)) => (Effect::FileOp(yes.op), Some(yes.may)),
        effect => (effect, None),
    }
}

/// `effect` with the user's yes for `may`.
pub(in crate::app) fn with_yes(effect: Effect, may: Option<May>) -> Effect {
    match (effect, may) {
        (Effect::FileOp(op), Some(may)) if op.brings().is_some() => {
            Effect::FileOp(FileOp::Allowed(Box::new(Allowed { op, may })))
        }
        (effect, _) => effect,
    }
}

/// Run `op`, a copy or a move, up to the question if it would replace files the user
/// hasn't said yes to. Not begun once `count` was stopped. Where it loses something, a move
/// or one that replaces a file, each source has to be what the user was asked about: what
/// was `seen` as a move's prompt was opened, and what was there as the question was asked.
pub(super) fn run(op: FileOp, count: &Count, seen: Seen) -> FileOutcome {
    let (op, may) = match op {
        FileOp::Allowed(yes) => {
            if let Some(refused) = refused_for_another(&yes.op, &yes.may) {
                return refused;
            }
            (yes.op, yes.may)
        }
        op => {
            let sources = sources_of(&op, seen);
            let Ok(may) = replaced_by(&op, count) else {
                return FileOutcome::NotBegun;
            };
            let may = may.with_sources(sources);
            if let Some(refused) = refused_for_another(&op, &may) {
                return refused;
            }
            // One that is refused says why, and has nothing to ask. To know it takes
            // another look, which ends as the first does.
            let asks = (count.comes_back || !may.is_empty()) && begins(&op);
            let asks = asks.then(|| op.as_asked());
            let place = asks.as_ref().and_then(|_| place_of(&op, &may)).map(tidy);
            if !count.moves_to(DONE) {
                return FileOutcome::NotBegun;
            }
            if let Some(op) = asks.flatten() {
                let picks = None;
                return FileOutcome::Asks(Box::new(Asks {
                    op,
                    may,
                    picks,
                    place,
                }));
            }
            (op, May::default())
        }
    };
    match op {
        FileOp::Copy { paths, dest } => copying::copy(&paths, dest, &[], may),
        FileOp::Move { paths, dest } => copying::move_all(&paths, dest, may),
        FileOp::RenameEach { pairs, is_move } => copying::rename_each(&pairs, is_move, &[], may),
        FileOp::CopyOut(copy) => return copy.copy_it_out(may),
        op => return run_file_op(op),
    }
    .with_skips_said()
}

/// The sources of `op` as they were `seen`, and one that wasn't as it is now.
fn sources_of(op: &FileOp, mut seen: Seen) -> Seen {
    for path in op.reads().unwrap_or_default() {
        if !seen.contains_key(path)
            && let Some(now) = AsSeen::now(path)
        {
            seen.insert(path.to_path_buf(), now);
        }
    }
    seen
}

/// `op` refused, all of it: it would lose something, by a move or by replacing a file, and
/// one of its sources isn't what `may` was asked of.
fn refused_for_another(op: &FileOp, may: &May) -> Option<FileOutcome> {
    if op.brings() == Some(false) && may.is_empty() {
        return None;
    }
    let (at, why) = may.another_source()?;
    let at = spyc_jar::clean::shown_path(&at.to_string_lossy(), 40);
    let refused = |done: &str| Err(format!("nothing {done}: {at}: {why}"));
    let (arrived, moved, skips) = (Vec::new(), Vec::new(), super::Skips::default());
    let op = match op {
        FileOp::CopyOut(copy) => copy.op(),
        op => op,
    };
    match op {
        FileOp::Copy { paths, dest } => Some(FileOutcome::Copied {
            count: paths.len(),
            dest: dest.clone(),
            arrived,
            skips,
            result: refused("copied"),
        }),
        FileOp::Move { paths, dest } => Some(FileOutcome::Moved {
            count: paths.len(),
            dest: dest.clone(),
            moved,
            skips,
            result: refused("moved"),
        }),
        FileOp::RenameEach { pairs, is_move } => Some(FileOutcome::RenamedEach {
            count: pairs.len(),
            is_move: *is_move,
            arrived,
            moved,
            skips,
            result: refused(if *is_move { "moved" } else { "copied" }),
        }),
        _ => None,
    }
}

/// The files `op` would replace.
fn replaced_by(op: &FileOp, count: &Count) -> Result<May, Stopped> {
    let goes_on = || count.is(LOOKING);
    let mut look = Look::new(&goes_on);
    match op {
        FileOp::Copy { paths, dest } => {
            for path in paths {
                look.at(path, dest, false)?;
            }
        }
        // One to a new form of its own name is that file still.
        FileOp::Move { paths, dest } if matches!(&paths[..], [one] if is_new_form(one, dest)) => {}
        FileOp::Move { paths, dest } => {
            for path in paths {
                look.at(path, dest, true)?;
            }
        }
        FileOp::RenameEach { pairs, is_move } => {
            for (path, dest) in pairs {
                if !(*is_move && is_new_form(path, dest)) {
                    look.at(path, dest, *is_move)?;
                }
            }
        }
        FileOp::CopyOut(copy) => copy.look_over(&mut look)?,
        _ => {}
    }
    Ok(look.found())
}

/// Whether `op` isn't refused before it writes, as one onto its own source is.
fn begins(op: &FileOp) -> bool {
    let (pairs, verb): (Vec<(&Path, &Path)>, _) = match op {
        FileOp::Copy { paths, dest } => (paths.iter().map(|at| (&**at, &**dest)).collect(), "copy"),
        FileOp::Move { paths, dest } => (paths.iter().map(|at| (&**at, &**dest)).collect(), "move"),
        FileOp::RenameEach { pairs, is_move } => (
            pairs.iter().map(|(at, dest)| (&**at, &**dest)).collect(),
            if *is_move { "move" } else { "copy" },
        ),
        _ => return true,
    };
    Copies::begin(&pairs, &[], verb).is_ok()
}

/// Where the question says that `op` goes, which would replace `may`. `None` for several
/// that go to places of their own.
fn place_of<'a>(op: &'a FileOp, may: &'a May) -> Option<&'a Path> {
    match op {
        FileOp::Copy { paths, dest } | FileOp::Move { paths, dest } => {
            let folder = may.one_folder().filter(|_| paths.len() == 1);
            Some(folder.unwrap_or(dest))
        }
        FileOp::RenameEach { .. } => may.only().and_then(Path::parent),
        FileOp::CopyOut(copy) => place_of(copy.op(), may),
        _ => None,
    }
}

/// `at` without its `.` and `..`. The one after a link is the folder above where the link
/// leads, which only the disk knows.
fn tidy(at: &Path) -> PathBuf {
    if at.is_relative() {
        return at.to_path_buf();
    }
    let mut tidied = PathBuf::new();
    for part in at.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                if std::fs::symlink_metadata(&tidied).is_ok_and(|there| there.is_symlink()) {
                    let Ok(led) = std::fs::canonicalize(&tidied) else {
                        return at.to_path_buf();
                    };
                    tidied = led;
                }
                tidied.pop();
            }
            part => tidied.push(part),
        }
    }
    tidied
}

const fn verb(is_move: bool) -> &'static str {
    if is_move { "move" } else { "copy" }
}

impl App {
    /// Follow the look `op` starts with, if it does, so that the user sees it and can
    /// stop it.
    pub(super) fn follow_look(&mut self, op: &FileOp, count: &Count, picks: Option<&WorkedOn>) {
        let looks = &mut self.runtime.cooking.replacing.looks;
        looks.retain(|look| look.count.is(LOOKING));
        if matches!(op, FileOp::Allowed(_)) {
            return;
        }
        if let (Some(is_move), Some(what)) = (op.brings(), self.named_file_op(op)) {
            self.runtime.cooking.replacing.looks.push(Looking {
                project: self.state.active,
                count: count.clone(),
                what,
                is_move,
                picks: picks.cloned(),
            });
        }
    }

    /// The prompt row's line for a look that takes long, or for a question that waits.
    /// How to stop it comes first, where a long path can't push it off.
    pub(in crate::app) fn replacing_notice(&self) -> Option<String> {
        let Replacing { looks, waiting, .. } = &self.runtime.cooking.replacing;
        let mut looks = looks.iter().rev();
        let look = looks.find(|look| look.project == self.state.active && look.count.is(LOOKING));
        if let Some(look) = look.filter(|_| self.view.cooking_frame.is_some()) {
            return Some(format!(
                "counting (Esc stops it): what {} would replace",
                look.what
            ));
        }
        let (_, asks) = (waiting.iter()).find(|(project, _)| *project == self.state.active)?;
        let what = self.named_file_op(&asks.op)?;
        Some(format!("{what} waits to ask: it would replace files"))
    }

    /// Whether a key typed now is the list's, but for a chord half typed: one begun in the
    /// pane has the next key come here, and the pane keeps the screen.
    pub(in crate::app) fn list_has_the_keys(&self) -> bool {
        let key = KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE);
        let mut route = self.route_snapshot();
        route.resolver_pending = false;
        let sink = route_input(route, InputKind::Key(key));
        matches!(self.state.mode, Mode::Normal)
            && matches!(sink, InputSink::Resolver)
            && self.state.cur().opening.is_none()
    }

    /// Drop the chord or the count half typed in the list, with its popup and its timer. It
    /// is given back.
    fn drop_a_half_typed_chord(&mut self) -> Resolver {
        // The graveyard's `dd` and `gg` are its own.
        self.view.graveyard_pending_d = None;
        self.view.graveyard_pending_g = false;
        self.clear_chord_hint();
        std::mem::take(&mut self.state.resolver)
    }

    /// `Esc` or `^c` stops the last look started in this project: nothing is copied.
    /// Whether `key` did.
    pub(in crate::app) fn stops_a_look(&mut self, key: KeyEvent) -> bool {
        let stops = match key.code {
            KeyCode::Esc => key.modifiers.is_empty(),
            KeyCode::Char('c') => key.modifiers == KeyModifiers::CONTROL,
            _ => false,
        };
        let looks = &self.runtime.cooking.replacing.looks;
        // An `Esc` that ends a chord is the chord's.
        let chord = self.state.resolver.is_pending();
        if !stops || looks.is_empty() || chord || !self.list_has_the_keys() {
            return false;
        }
        let active = self.state.active;
        let looks = &mut self.runtime.cooking.replacing.looks;
        let stopped = |look: &Looking| look.project == active && look.count.stop();
        let Some(n) = looks.iter().rposition(stopped) else {
            return false;
        };
        let look = looks.remove(n);
        if let Some(picks) = &look.picks {
            self.pick_again(picks);
        }
        let done = if look.is_move { "moved" } else { "copied" };
        self.state.flash_info(format!("stopped: nothing {done}"));
        true
    }

    /// Whether the look of `op` comes back though it finds nothing: it moves an open
    /// archive, which closes once the move goes on.
    pub(super) fn look_comes_back(&self, op: &FileOp) -> bool {
        let is_open = |path: &&Path| self.state.mounts.get(path).is_some();
        !matches!(op, FileOp::Allowed(_))
            && op.brings() == Some(true)
            && op.reads().is_some_and(|of| of.iter().any(is_open))
    }

    /// What a look came back with: it waits to ask, or has nothing to and goes on by the
    /// effect given back.
    pub(super) fn land_asks(&mut self, asks: Asks) -> Option<Effect> {
        if !asks.may.is_empty() {
            self.hold_question(asks);
            return None;
        }
        let Asks { op, may, picks, .. } = asks;
        if let (Some(reads), Some(picks)) = (op.reads(), picks) {
            let work = &mut self.state.folders.work;
            work.take(&reads);
            work.expect(&reads, picks);
        }
        Some(with_yes(Effect::FileOp(op), Some(may)))
    }

    /// [`Self::land_asks`], in `origin`, which the user isn't in: what goes on starts there.
    pub(super) fn land_asks_elsewhere(&mut self, origin: ProjectId, asks: Asks) {
        self.land_in(origin, |app| {
            let goes_on = app.land_asks(asks);
            let goes_on = goes_on.and_then(|effect| app.screen_archive_effect(effect));
            if let Some(Effect::FileOp(op)) = goes_on {
                app.spawn_file_op(op);
            }
        });
    }

    /// `asks`, of the project it lands in, waits for its turn. What it is of is picked
    /// again: nothing was done with it.
    fn hold_question(&mut self, asks: Asks) {
        if let Some(picks) = &asks.picks {
            let chord = self.state.resolver.clone();
            self.pick_again(picks);
            if chord != self.state.resolver {
                self.runtime.cooking.replacing.ended = Some(chord);
            }
        }
        if (self.state.in_background || !self.list_has_the_keys())
            && let Some(what) = self.named_file_op(&asks.op)
        {
            self.state
                .flash_info(format!("{what} waits to ask: it would replace files"));
        }
        let waiting = &mut self.runtime.cooking.replacing.waiting;
        waiting.push_back((self.state.active, asks));
    }

    /// Ask the first question that waits in this project, where the list has the keys.
    /// Whether it asked.
    pub(in crate::app) fn offer_to_replace(&mut self) -> bool {
        let ended = self.runtime.cooking.replacing.ended.take();
        if self.runtime.cooking.replacing.waiting.is_empty() {
            return false;
        }
        let waiting = std::mem::take(&mut self.runtime.cooking.replacing.waiting);
        for (project, asks) in waiting {
            if self.state.has_project(project) {
                let waiting = &mut self.runtime.cooking.replacing.waiting;
                waiting.push_back((project, asks));
                continue;
            }
            let why = self.why_not_begun(&asks);
            self.land_closed(project, |app| app.state.flash_error(why));
        }
        if self.state.in_background || !self.list_has_the_keys() {
            return false;
        }
        let active = self.state.active;
        let waiting = &mut self.runtime.cooking.replacing.waiting;
        let n = waiting.iter().position(|(project, _)| *project == active);
        let Some((_, asks)) = n.and_then(|n| waiting.remove(n)) else {
            return false;
        };
        let text = self.replace_question(&asks);
        let kind = PromptKind::ReplaceConfirm(active, Box::new(asks));
        let dropped = self.drop_a_half_typed_chord();
        let chord = ended.unwrap_or(dropped);
        self.state.mode = Mode::Prompting(Prompt::simple(kind, text).answered_once_still(chord));
        true
    }

    /// `key` was left out by the question up now. If that is one that replaces files, it says
    /// from then on that it is open: the user may think that they answered it or left it.
    pub(in crate::app) fn say_a_key_was_left_out(&mut self, key: KeyEvent) {
        let mut mode = std::mem::replace(&mut self.state.mode, Mode::Normal);
        if let Mode::Prompting(Prompt {
            suggestion,
            answered_by: AnsweredBy::OnceStill(still),
            ..
        }) = &mut mode
        {
            *suggestion = Some("still open: pause, then y".to_owned());
            // The graveyard reads its keys itself, and no chord of the list's begins there.
            if self.state.cur().view != View::Graveyard {
                still.leave_out(&key, &self.state.active_project().user_keymap);
            }
        }
        self.state.mode = mode;
    }

    /// `key` was a no, and `done` says to what. What it does in the list, after `chord`.
    fn go_on_from_a_no(&mut self, key: KeyEvent, chord: Resolver, done: &str) -> Vec<Effect> {
        self.state.resolver = chord;
        let effects = self.dispatch_key(key).unwrap_or_else(|e| {
            self.state.flash_error(format!("{e:#}"));
            Vec::new()
        });
        // A key clears what was said before it.
        match &mut self.state.flash {
            Some(flash) => flash.text = format!("nothing {done}; {}", flash.text),
            None => self.state.flash_hint(format!("nothing {done}")),
        }
        effects
    }

    /// What is said of one whose project closed before it could ask.
    pub(super) fn why_not_begun(&self, asks: &Asks) -> String {
        let what = self.named_file_op(&asks.op).unwrap_or_default();
        let asks = if asks.may.is_empty() {
            ""
        } else {
            "it would replace files, and "
        };
        format!("{what} wasn't begun: {asks}its project closed")
    }

    /// The question: where to, and the one file or how many.
    fn replace_question(&self, asks: &Asks) -> String {
        let Asks { op, may, .. } = asks;
        let verb = verb(op.brings().unwrap_or_default());
        let count = op.reads().map_or(0, |of| of.len());
        let place = place_of(op, may);
        let what = match (may.only(), place) {
            (Some(at), Some(place)) => {
                let at = at.strip_prefix(place).unwrap_or(at);
                spyc_jar::clean::shown_path(&at.to_string_lossy(), 40)
            }
            _ => format!("{} files", may.count()),
        };
        place.map_or_else(
            || format!("{verb} {count} items? {what} would be replaced [y/N] "),
            |place| {
                let place = self.named_dest(asks.place.as_deref().unwrap_or(place));
                format!("{verb} to {place}? {what} there would be replaced [y/N] ")
            },
        )
    }

    /// The answer: `y` replaces them, anything else leaves everything as it is, and may then
    /// do its own work ([`super::still`]).
    pub(in crate::app) fn handle_replace_confirm_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let prev = std::mem::replace(&mut self.state.mode, Mode::Normal);
        let Mode::Prompting(Prompt {
            kind: PromptKind::ReplaceConfirm(project, asks),
            answered_by,
            ..
        }) = prev
        else {
            return Vec::new();
        };
        if !is_yes(&key) {
            let is_move = asks.op.brings().unwrap_or_default();
            let done = if is_move { "moved" } else { "copied" };
            self.state.flash_info(format!("nothing {done}"));
            let AnsweredBy::OnceStill(still) = answered_by else {
                return Vec::new();
            };
            let (handled, before) = (self.runtime.inputs_handled, self.view.last_keys.before);
            let keymap = &self.state.active_project().user_keymap;
            let view = self.state.cur().view;
            return match still.goes_on(&key, handled, before, view, keymap) {
                Some(chord) => self.go_on_from_a_no(key, chord, done),
                None => Vec::new(),
            };
        }
        // The user is in another project now: it asks again in its own.
        if project != self.state.active {
            let waiting = &mut self.runtime.cooking.replacing.waiting;
            waiting.push_front((project, *asks));
            return Vec::new();
        }
        let Asks { op, may, picks, .. } = *asks;
        if let (Some(reads), Some(picks)) = (op.reads(), picks) {
            let work = &mut self.state.folders.work;
            work.take(&reads);
            work.expect(&reads, picks.begun_anew());
        }
        vec![with_yes(Effect::FileOp(op), Some(may))]
    }

    /// Ask before `changes`, of the copy `op` into an archive, replace what is there,
    /// unless they are all in `may`, the user's yes. Whether it asks.
    pub(in crate::app) fn asks_of_members(
        &mut self,
        op: Option<FileOp>,
        may: Option<&May>,
        changes: &[PendingChange],
    ) -> bool {
        let replaced = self.members_replaced(changes);
        if replaced.is_empty() || may.is_some_and(|may| may.covers(&replaced)) {
            return false;
        }
        let Some(op) = op else {
            return false;
        };
        let picks = self.state.folders.screened.take();
        self.hold_question(Asks {
            op,
            may: replaced,
            picks,
            // A place in the archive, not on the disk.
            place: None,
        });
        true
    }

    /// The members, and the files brought in before, that `changes` replace.
    fn members_replaced(&self, changes: &[PendingChange]) -> May {
        let mut may = May::default();
        for change in changes {
            let (PendingChange::Replace { archive, inner }
            | PendingChange::Add { archive, inner, .. }) = change
            else {
                continue;
            };
            let Some(mount) = self.state.mounts.get(archive) else {
                continue;
            };
            let brought_in = mount.journal.is_addition(inner);
            if matches!(change, PendingChange::Add { .. }) && !brought_in {
                continue;
            }
            let at = mount.index.mount_path(inner);
            // One brought in or changed is as its file in the staging tree is.
            let staged = (brought_in || mount.journal.is_replaced(inner)).then_some(&at);
            let staged = staged.and_then(|at| mount.bytes_at(at));
            let (time, len) = staged.and_then(time_and_length).unwrap_or_else(|| {
                let stored = mount.index.get(inner);
                ((0, 0), stored.map_or(0, |entry| entry.size))
            });
            may.add(at, time, len);
        }
        may
    }
}

/// Run `op`, and with a yes if it asks.
#[cfg(test)]
pub(super) fn run_agreed(op: FileOp) -> FileOutcome {
    match run_file_op(op) {
        FileOutcome::Asks(asks) => {
            let Asks { op, may, .. } = *asks;
            run_file_op(FileOp::Allowed(Box::new(Allowed { op, may })))
        }
        done => done,
    }
}

#[cfg(test)]
impl App {
    /// The questions that wait, answered `y`: what to run. For a test of what comes after.
    pub(in crate::app) fn say_yes_to_replacing(&mut self) -> Vec<Effect> {
        let mut effects = Vec::new();
        while let Some((project, asks)) = self.runtime.cooking.replacing.waiting.pop_front() {
            let kind = PromptKind::ReplaceConfirm(project, Box::new(asks));
            self.state.mode = Mode::Prompting(Prompt::simple(kind, ""));
            let yes = KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE);
            effects.extend(self.handle_replace_confirm_key(yes));
        }
        effects
    }
}

fn time_and_length(at: PathBuf) -> Option<((i64, i64), u64)> {
    use std::os::unix::fs::MetadataExt as _;
    let there = std::fs::metadata(at).ok()?;
    Some(((there.mtime(), there.mtime_nsec()), there.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Another file at the source keeps a move, and a copy that would replace one, from
    /// beginning. A copy that replaces nothing loses nothing.
    #[test]
    fn only_what_would_lose_something_is_refused_for_another_source() {
        for (is_move, replaces, refused) in [
            (false, false, false),
            (false, true, true),
            (true, false, true),
            (true, true, true),
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let (from, dest) = (tmp.path().join("y"), tmp.path().join("to"));
            std::fs::write(&from, "theirs").unwrap();
            if replaces {
                std::fs::write(&dest, "old").unwrap();
            }
            let paths = vec![from.clone()];
            let op = if is_move {
                FileOp::Move { paths, dest }
            } else {
                FileOp::Copy { paths, dest }
            };
            let seen = Seen::from([(from, AsSeen::NOTHING)]);
            let done = run(op, &Count::default(), seen);
            let (FileOutcome::Copied { result, .. } | FileOutcome::Moved { result, .. }) = done
            else {
                panic!("a move: {is_move}, replaces: {replaces}: it asked");
            };
            assert_eq!(
                result.is_err(),
                refused,
                "{is_move}, {replaces}: {result:?}"
            );
        }
    }
}
