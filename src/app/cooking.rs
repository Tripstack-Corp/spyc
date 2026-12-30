//! Whether spyc is cooking: work the user asked for, running off the UI
//! thread, that they may be waiting on. A worker holds a [`CookingGuard`]
//! while it runs; the status bar's 🌶️ simmers while any is held, once the
//! oldest has run [`COOKING_GRACE`], so quick work never flickers it.
//!
//! The count is shared with the workers, and only the loop reads the clock:
//! [`App::settle_cooking`] notes when cooking started and advances the frame
//! the draw pass reads, arming [`Deadline::Cooking`] only while cooking, so an
//! idle spyc still wakes 0 times a second. A worker's guard may drop just
//! after its wake; the next frame's tick notices.
//!
//! Work on the user's files ends with spyc's process, half done. Its guard says
//! what it is ([`App::start_file_work`]), so that every way out with someone to ask
//! asks first, as it does for a Lua script under way ([`App::work_cut_short`]).

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use super::App;
use super::run::RunCtx;
use super::scheduler::Deadline;

/// How long work runs before the pepper simmers.
pub const COOKING_GRACE: Duration = Duration::from_millis(250);

/// One frame of the simmer, the agent dots' 100 ms.
pub const COOKING_FRAME: Duration = Duration::from_millis(100);

/// How much of a script's command a question shows.
const COMMAND_AT_MOST: usize = 60;

/// How many workers are cooking, shared with each one's guard.
#[derive(Default)]
pub struct Cooking {
    held: Arc<AtomicUsize>,
    files: FileWork,
    /// The copies and moves that look at what they would replace, or wait to ask.
    pub(super) replacing: super::file_ops::Replacing,
    /// When the loop saw cooking start; `None` while nothing cooks.
    since: Option<Instant>,
}

/// What each worker on the user's files does, by a number of its own, the first
/// started first.
#[derive(Debug, Default, Clone)]
struct FileWork(Arc<Mutex<Vec<(usize, String)>>>);

impl FileWork {
    fn lock(&self) -> MutexGuard<'_, Vec<(usize, String)>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// One worker's share of [`Cooking`]: counted from [`Cooking::start`] until
/// it drops, a panic's unwind included.
#[derive(Debug)]
#[must_use = "the work counts only while the guard is held"]
pub struct CookingGuard {
    held: Arc<AtomicUsize>,
    files: Option<(FileWork, usize)>,
}

impl Cooking {
    /// Count a worker as cooking until the guard drops. Taken on the loop,
    /// before the spawn, so the loop sees the work at once.
    pub fn start(&self) -> CookingGuard {
        self.held.fetch_add(1, Ordering::Relaxed);
        CookingGuard {
            held: Arc::clone(&self.held),
            files: None,
        }
    }

    /// [`Self::start`] for work on the user's files, `what` in words.
    fn start_on_files(&self, what: String) -> CookingGuard {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        self.files.lock().push((id, what));
        let mut guard = self.start();
        guard.files = Some((self.files.clone(), id));
        guard
    }

    /// The same count, for what starts workers away from the [`App`].
    pub fn share(&self) -> Self {
        Self {
            held: Arc::clone(&self.held),
            files: self.files.clone(),
            replacing: super::file_ops::Replacing::default(),
            since: None,
        }
    }

    /// How many workers are cooking.
    #[cfg(test)]
    pub fn count(&self) -> usize {
        self.held.load(Ordering::Relaxed)
    }

    /// Whether any worker is cooking.
    pub fn any(&self) -> bool {
        self.held.load(Ordering::Relaxed) > 0
    }
}

impl Drop for CookingGuard {
    fn drop(&mut self) {
        if let Some((files, id)) = &self.files {
            files.lock().retain(|(other, _)| other != id);
        }
        self.held.fetch_sub(1, Ordering::Relaxed);
    }
}

/// The simmer's frame at `now` for cooking that began at `since`: `None`
/// within the grace, then a frame count from where the grace ran out.
pub fn cooking_frame(since: Instant, now: Instant) -> Option<u64> {
    let simmering = now.checked_duration_since(since + COOKING_GRACE)?;
    Some(u64::try_from(simmering.as_millis() / COOKING_FRAME.as_millis()).unwrap_or(u64::MAX))
}

/// When the frame after `frame` begins, for cooking that began at `since`.
fn next_frame_at(since: Instant, frame: Option<u64>) -> Instant {
    let shown = since + COOKING_GRACE;
    frame.map_or(shown, |frame| {
        let next = u32::try_from(frame.saturating_add(1)).unwrap_or(u32::MAX);
        shown + COOKING_FRAME.saturating_mul(next)
    })
}

/// What is said of the `commands` a script started, the first by name.
fn runs_on(commands: &[String]) -> Option<String> {
    let (first, rest) = commands.split_first()?;
    let more = match rest.len() {
        0 => String::new(),
        more => format!(" and {more} more"),
    };
    let first = crate::shell::assignments::without_values(first);
    let first = spyc_jar::clean::shown(&first, COMMAND_AT_MOST);
    Some(format!("what it started may run on: `{first}`{more}"))
}

impl App {
    /// A guard counting one worker as cooking; move it into the worker.
    pub(super) fn start_cooking(&self) -> CookingGuard {
        self.runtime.cooking.start()
    }

    /// [`Self::start_cooking`] for work on the user's files that ends with spyc,
    /// `what` in words: "the copy to dest".
    pub(super) fn start_file_work(&self, what: String) -> CookingGuard {
        self.runtime.cooking.start_on_files(what)
    }

    /// The work on the user's files that would end half done if spyc's process
    /// went now. A project that closes or leaves has its work go on here.
    fn files_cut_short(&self) -> Option<String> {
        let files = self.runtime.cooking.files.lock();
        match &files[..] {
            [] => None,
            [(_, one)] => Some(format!("{one} is still running and would be cut short")),
            [(_, first), rest @ ..] => Some(format!(
                "{first} and {} more are still running and would be cut short",
                rest.len()
            )),
        }
    }

    /// A Lua script that would end half done with spyc's process, in the words of
    /// [`Self::files_cut_short`]: `init.lua` and a script an event started too, and the
    /// commands it started, which run on without it. One the user has stopped is on its
    /// way out, and is said only if it waits for a command.
    fn script_cut_short(&self) -> Option<String> {
        let lua = self.runtime.lua.as_ref().filter(|lua| lua.is_busy());
        let commands = lua.map_or_default(crate::lua::LuaWorker::commands);
        let runs_on = runs_on(&commands);
        let script = if let Some(inflight) = &self.runtime.lua_inflight {
            let name = spyc_jar::clean::shown_name(&inflight.name);
            format!("the Lua script {name}")
        } else if lua.is_some_and(|lua| !lua.is_aborting()) {
            // The next of several that one event started.
            "a Lua script".to_string()
        } else {
            return runs_on.map(|runs_on| format!("a Lua script that was stopped: {runs_on}"));
        };
        let runs_on = runs_on.map_or_else(String::new, |runs_on| format!(", but {runs_on}"));
        Some(format!(
            "{script} is still running and would be cut short{runs_on}"
        ))
    }

    /// All that would end half done if spyc's process went now, for a question or a
    /// refusal to say.
    pub(super) fn work_cut_short(&self) -> Option<String> {
        let what = [self.files_cut_short(), self.script_cut_short()];
        let what: Vec<String> = what.into_iter().flatten().collect();
        (!what.is_empty()).then(|| what.join("; "))
    }

    /// Where file work goes, as [`Self::files_cut_short`] names it.
    pub(super) fn named_dest(&self, dest: &Path) -> String {
        let dest = crate::paths::display_tilde(&self.shown_dest(dest));
        spyc_jar::clean::shown_path(&dest, 40)
    }

    /// Advance the simmer while anything cooks and stop it when nothing does.
    /// Whether the frame changed.
    pub(super) fn settle_cooking(&mut self, now: Instant, ctx: &mut RunCtx) -> bool {
        if !self.runtime.cooking.any() {
            self.runtime.cooking.since = None;
            ctx.scheduler.disarm(Deadline::Cooking);
            return self.view.cooking_frame.take().is_some();
        }
        let since = *self.runtime.cooking.since.get_or_insert(now);
        let frame = cooking_frame(since, now);
        ctx.scheduler
            .arm(Deadline::Cooking, next_frame_at(since, frame));
        let changed = frame != self.view.cooking_frame;
        self.view.cooking_frame = frame;
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_guard_counts_until_it_drops() {
        let cooking = Cooking::default();
        assert!(!cooking.any());
        let first = cooking.start();
        let second = cooking.start();
        drop(first);
        assert!(cooking.any(), "one worker is still cooking");
        drop(second);
        assert!(!cooking.any());
    }

    /// A worker that panics still stops cooking: its guard drops in the unwind.
    #[test]
    fn a_panicking_worker_stops_cooking() {
        let cooking = Cooking::default();
        let guard = cooking.start();
        let _ = std::thread::spawn(move || {
            let _guard = guard;
            panic!("the worker failed");
        })
        .join();
        assert!(!cooking.any());
    }

    #[test]
    fn the_pepper_waits_out_the_grace_then_counts_frames() {
        let since = Instant::now();
        assert_eq!(cooking_frame(since, since), None);
        assert_eq!(cooking_frame(since, since + COOKING_GRACE / 2), None);
        assert_eq!(cooking_frame(since, since + COOKING_GRACE), Some(0));
        let later = since + COOKING_GRACE + COOKING_FRAME * 3 + COOKING_FRAME / 2;
        assert_eq!(cooking_frame(since, later), Some(3));
        assert_eq!(next_frame_at(since, None), since + COOKING_GRACE);
        assert_eq!(
            next_frame_at(since, Some(3)),
            since + COOKING_GRACE + COOKING_FRAME * 4
        );
    }

    /// Work on files is named while it runs, the first started first; other work,
    /// which only reads, isn't.
    #[test]
    fn work_on_files_is_named_while_it_runs() {
        let app = App::test_app(std::path::PathBuf::from("/tmp/proj"));
        let _reads = app.start_cooking();
        assert_eq!(app.files_cut_short(), None);
        let copy = app.start_file_work("the copy to dest".into());
        let is = "the copy to dest is still running and would be cut short";
        assert_eq!(app.files_cut_short().as_deref(), Some(is));
        let put = app.start_file_work("the put to lib".into());
        let are = "the copy to dest and 1 more are still running and would be cut short";
        assert_eq!(app.files_cut_short().as_deref(), Some(are));
        drop(copy);
        let is = "the put to lib is still running and would be cut short";
        assert_eq!(app.files_cut_short().as_deref(), Some(is));
        drop(put);
        assert_eq!(app.files_cut_short(), None);
    }

    /// What a question or a refusal says may reach a log or another spyc.
    #[test]
    fn a_scripts_command_is_said_without_the_values_it_sets() {
        let said = runs_on(&["API_TOKEN=private curl example.org".to_string()]);
        let said = said.unwrap_or_default();
        assert!(!said.contains("private"), "{said}");
        assert!(said.contains("curl example.org"), "{said}");
    }

    /// The loop simmers the pepper only while a worker cooks past the grace,
    /// arms a wake only then, and stops both once the work is done.
    #[test]
    fn the_loop_simmers_only_while_a_worker_cooks() {
        let mut app = App::test_app(std::path::PathBuf::from("/tmp/proj"));
        let mut ctx = RunCtx::for_test();
        let start = Instant::now();
        assert!(!app.settle_cooking(start, &mut ctx));
        assert!(ctx.scheduler.next().is_none(), "idle arms nothing");

        let guard = app.start_cooking();
        assert!(!app.settle_cooking(start, &mut ctx), "still in the grace");
        assert_eq!(app.view.cooking_frame, None);
        assert_eq!(ctx.scheduler.next(), Some(start + COOKING_GRACE));

        let shown = start + COOKING_GRACE;
        assert!(app.settle_cooking(shown, &mut ctx));
        assert_eq!(app.view.cooking_frame, Some(0));
        assert_eq!(ctx.scheduler.next(), Some(shown + COOKING_FRAME));
        assert!(app.settle_cooking(shown + COOKING_FRAME, &mut ctx));
        assert_eq!(app.view.cooking_frame, Some(1));

        drop(guard);
        assert!(app.settle_cooking(shown + COOKING_FRAME * 2, &mut ctx));
        assert_eq!(app.view.cooking_frame, None);
        assert!(ctx.scheduler.next().is_none(), "done cooking disarms");
        assert_eq!(app.runtime.cooking.since, None);
    }
}
