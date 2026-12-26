//! Where an off-thread worker's result lands: a channel whose receiver stays on
//! `Runtime` and whose senders go one to each worker.
//!
//! A worker sends its result, then wakes the loop with a payloadless
//! `Message::Wake`; the pre-recv drain takes everything that landed. Nothing is
//! shared but the channel, so there is no lock to poison, and workers running at
//! once each land their own result rather than racing for a slot. A flight's
//! worker runs through [`spawn_worker`], so one that panics still lands and its
//! in-flight flag clears.

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};

use super::{Message, Wake};
use crate::fs::WakingSender;

pub struct Landing<T> {
    tx: Sender<T>,
    rx: Receiver<T>,
    /// Values a test's `wait` took off the channel, which the next drain
    /// returns first.
    held: Vec<T>,
    /// Values the workers [`Self::sender_awaited`] handed a sender have yet
    /// to land: what a quit waits for (`App::end_starts_in_flight`,
    /// `App::end_tasks_at_quit`).
    awaited: std::cell::Cell<usize>,
}

impl<T> Default for Landing<T> {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            tx,
            rx,
            held: Vec::new(),
            awaited: std::cell::Cell::new(0),
        }
    }
}

impl<T> Drop for Landing<T> {
    /// A panic that ends spyc leaves what lands, as `App::end_loop` does.
    fn drop(&mut self) {
        if std::thread::panicking() && crate::terminal::a_panic_here_ends_spyc() {
            self.leave();
        }
    }
}

impl<T> Landing<T> {
    /// A sender for one worker: what it sends lands here, then `wake` carries
    /// `kind` to the loop. `wake` is `None` before `run()` and in the test
    /// harness, where the value still lands and nothing is woken.
    pub fn sender(&self, wake: Option<Sender<Message>>, kind: Wake) -> WakingSender<T> {
        WakingSender::new(
            self.tx.clone(),
            Arc::new(move || {
                if let Some(wake) = &wake {
                    let _ = wake.send(Message::Wake(kind));
                }
            }),
        )
    }

    /// A sender whose `wake` is fired after each send, for a worker started
    /// before `run()`, whose wake reaches the loop once it runs.
    pub fn sender_waking(&self, wake: Arc<dyn Fn() + Send + Sync>) -> WakingSender<T> {
        WakingSender::new(self.tx.clone(), wake)
    }

    /// [`Self::sender_waking`] for a worker that lands exactly one value,
    /// counted as awaited until a drain takes it. Only for a landing whose
    /// every value comes from such a worker.
    pub fn sender_awaited(&self, wake: Arc<dyn Fn() + Send + Sync>) -> WakingSender<T> {
        self.awaited.set(self.awaited.get() + 1);
        WakingSender::new(self.tx.clone(), wake)
    }

    /// How many awaited values have yet to be drained.
    pub const fn awaited(&self) -> usize {
        self.awaited.get()
    }

    /// Block until a value lands, leaving it for the next drain. No clock
    /// ends the wait: a worker run through [`spawn_worker`] lands its value
    /// whatever its work does, a panic included, so the wait is its work's.
    pub fn wait_for_one(&mut self) {
        // The receiver's own sender, `self.tx`, keeps the channel open.
        if let Ok(value) = self.rx.recv() {
            self.held.push(value);
        }
    }

    /// Keep what lands from now on, and what has landed undrained, from ever
    /// being dropped: a start's drop would end its program, and spyc is
    /// ending as a crash does (SPYC-TRAP `panic-severs-jars`).
    pub fn leave(&mut self) {
        let (tx, rx) = mpsc::channel();
        self.tx = tx;
        std::mem::forget(std::mem::replace(&mut self.rx, rx));
        std::mem::forget(std::mem::take(&mut self.held));
    }

    /// Land `value` from the loop itself, which needs no wake.
    pub fn land(&self, value: T) {
        // The receiver is `self.rx`, alive as long as this sender.
        let _ = self.tx.send(value);
    }

    /// Give back what a drain took and nothing used, awaited again: the next
    /// drain returns it first.
    pub fn put_back(&mut self, values: Vec<T>) {
        self.awaited.set(self.awaited.get() + values.len());
        self.held.splice(0..0, values);
    }

    /// Everything landed since the last drain, oldest first.
    pub fn drain(&mut self) -> Vec<T> {
        let mut landed = std::mem::take(&mut self.held);
        landed.extend(self.rx.try_iter());
        self.awaited
            .set(self.awaited.get().saturating_sub(landed.len()));
        landed
    }

    /// The newest value landed since the last drain; older ones are dropped.
    pub fn latest(&mut self) -> Option<T> {
        self.drain().pop()
    }

    /// Block until a value lands or `timeout` passes, leaving it for the next
    /// drain. Whether one did.
    pub fn wait(&mut self, timeout: std::time::Duration) -> bool {
        self.held.extend(self.rx.try_iter());
        if !self.held.is_empty() {
            return true;
        }
        match self.rx.recv_timeout(timeout) {
            Ok(value) => {
                self.held.push(value);
                true
            }
            Err(_) => false,
        }
    }

    /// How many values have landed since the last drain.
    #[cfg(test)]
    pub fn len(&mut self) -> usize {
        self.held.extend(self.rx.try_iter());
        self.held.len()
    }

    /// Whether nothing has landed since the last drain.
    #[cfg(test)]
    pub fn is_empty(&mut self) -> bool {
        self.len() == 0
    }

    /// Whether a value `is` holds of has landed since the last drain.
    #[cfg(test)]
    pub fn any(&mut self, is: impl Fn(&T) -> bool) -> bool {
        self.held.extend(self.rx.try_iter());
        self.held.iter().any(is)
    }
}

/// What a worker that may have to wait lands: that it waits, or that what
/// it waits on hasn't answered after the seconds given, which the loop shows
/// while it does, then what it returns.
pub enum Progress<T> {
    Waiting,
    Slow(u64),
    Done(T),
}

impl super::App {
    /// Flash the newest panic noted off the UI thread ([`crate::take_worker_panics`]),
    /// with a count of any older ones. Whether one was shown.
    pub(super) fn show_worker_panics(&mut self) -> bool {
        let mut noted = crate::take_worker_panics();
        let Some(newest) = noted.pop() else {
            return false;
        };
        let more = match noted.len() {
            0 => String::new(),
            n => format!(" (and {n} more; --debug logs each)"),
        };
        self.state.flash_error(format!(
            "a background task stopped unexpectedly: {newest}{more}"
        ));
        true
    }
}

/// Run `work` on a detached thread and send what it returns, or, if it panics,
/// what `stopped` makes of the panic's message. A flight the loop waits on then
/// always lands, so a bug in one worker fails that one task, visibly, rather
/// than leaving its feature busy for the rest of the session. So does one that
/// no thread could be had for, at the user's limit on processes: the start says
/// so to `stopped` here, and never panics on the loop.
#[track_caller]
pub fn spawn_worker<T: Send + 'static>(
    sender: WakingSender<T>,
    work: impl FnOnce() -> T + Send + 'static,
    stopped: impl FnOnce(String) -> T + Send + 'static,
) {
    // A worker a step of a handover starts runs in a step of its own, named
    // for the line that started it, so the run-time check sees its writes
    // (`handover_fault`).
    let in_step = crate::handover_fault::in_step();
    let caller = std::panic::Location::caller();
    #[cfg(test)]
    let work = crate::shell::in_this_test_shell(work);
    let thread = std::thread::Builder::new();
    #[cfg(test)]
    let thread = tests::to_be_had(thread);
    let mut flight = Flight {
        sender,
        stopped: Some(stopped),
    };
    let started = thread.spawn(move || {
        // The step closes inside the catch, so a write it ends with no point
        // after lands as the worker's failure, as any panic of its does.
        let value = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let _step = in_step.then(|| crate::handover_fault::step_at(caller));
            work()
        }));
        flight.land(value.map_err(|payload| panic_message(payload.as_ref())));
    });
    // A start that fails drops the flight, which lands it.
    if let Err(e) = started {
        crate::spyc_debug!("no thread for the worker started at {caller}: {e}");
    }
}

/// A worker's landing, which it makes once however it ends: dropped with its
/// work never begun, it lands as stopped.
struct Flight<T, S: FnOnce(String) -> T> {
    sender: WakingSender<T>,
    stopped: Option<S>,
}

impl<T, S: FnOnce(String) -> T> Flight<T, S> {
    /// Land what the work came to: its value, or why it stopped.
    fn land(&mut self, came_to: Result<T, String>) {
        if let Some(stopped) = self.stopped.take() {
            let _ = self.sender.send(came_to.unwrap_or_else(stopped));
        }
    }
}

impl<T, S: FnOnce(String) -> T> Drop for Flight<T, S> {
    fn drop(&mut self) {
        self.land(Err("no thread could be started for it".to_owned()));
    }
}

/// A panic's message, as `panic!` was given it.
fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|message| (*message).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "a panic with no message".to_owned())
}

#[cfg(test)]
pub mod tests {
    use std::cell::Cell;
    use std::time::Duration;

    use super::*;

    thread_local! {
        static NO_THREADS: Cell<bool> = const { Cell::new(false) };
    }

    /// Run `work` with no thread to be had for a worker it starts, as at the
    /// user's limit on processes.
    pub fn with_no_threads(work: impl FnOnce()) {
        NO_THREADS.set(true);
        work();
        NO_THREADS.set(false);
    }

    /// `thread`, asked for a stack no machine has inside [`with_no_threads`],
    /// so that starting it fails as it does with none to be had.
    pub(super) fn to_be_had(thread: std::thread::Builder) -> std::thread::Builder {
        if NO_THREADS.get() {
            thread.stack_size(1 << 50)
        } else {
            thread
        }
    }

    #[test]
    fn a_drain_returns_every_landing_in_order_once() {
        let mut landing = Landing::default();
        let a = landing.sender(None, Wake::FileOp);
        let b = landing.sender(None, Wake::FileOp);
        a.send(1).unwrap();
        b.send(2).unwrap();
        landing.land(3);
        assert_eq!(landing.drain(), vec![1, 2, 3]);
        assert_eq!(landing.drain(), [] as [i32; 0]);
    }

    #[test]
    fn a_sender_wakes_the_loop_after_its_value_lands() {
        let mut landing = Landing::default();
        let (wake_tx, wake_rx) = mpsc::channel();
        landing.sender(Some(wake_tx), Wake::FileOp).send(7).unwrap();
        assert!(matches!(
            wake_rx.try_recv(),
            Ok(Message::Wake(Wake::FileOp))
        ));
        assert_eq!(landing.drain(), vec![7]);
    }

    #[test]
    fn latest_keeps_only_the_newest() {
        let mut landing = Landing::default();
        landing.land("old");
        landing.land("new");
        assert_eq!(landing.latest(), Some("new"));
        assert_eq!(landing.latest(), None);
    }

    #[test]
    fn a_wait_leaves_what_landed_for_the_drain() {
        let mut landing = Landing::default();
        let tx = landing.sender(None, Wake::FileOp);
        let worker = std::thread::spawn(move || tx.send(5).unwrap());
        assert!(landing.wait(Duration::from_secs(10)));
        worker.join().unwrap();
        landing.land(6);
        assert!(!landing.is_empty());
        assert_eq!(landing.drain(), vec![5, 6]);
        assert!(landing.is_empty());
        assert!(!landing.wait(Duration::from_millis(1)));
    }

    #[test]
    fn a_worker_lands_what_it_returns() {
        let mut landing = Landing::default();
        spawn_worker(landing.sender(None, Wake::FileOp), || 5, |_| 0);
        assert!(landing.wait(Duration::from_secs(5)), "nothing landed");
        assert_eq!(landing.drain(), vec![5]);
    }

    /// A worker that panics still lands what `stopped` makes of its panic, and
    /// wakes the loop, so the flight the loop waits on ends.
    #[test]
    fn a_worker_that_panics_lands_what_stopped_makes_of_its_message() {
        let mut landing = Landing::default();
        let (wake_tx, wake_rx) = mpsc::channel();
        spawn_worker(
            landing.sender(Some(wake_tx), Wake::FileOp),
            || -> String { panic!("the read went wrong") },
            |message| format!("stopped: {message}"),
        );
        assert!(landing.wait(Duration::from_secs(5)), "nothing landed");
        assert_eq!(
            landing.drain(),
            vec!["stopped: the read went wrong".to_string()]
        );
        assert!(
            matches!(
                wake_rx.recv_timeout(Duration::from_secs(1)),
                Ok(Message::Wake(Wake::FileOp))
            ),
            "the loop was not woken"
        );
    }

    /// With no thread to be had, the flight the loop waits on ends all the
    /// same, as stopped, and spyc goes on.
    #[test]
    fn a_worker_with_no_thread_to_be_had_lands_as_stopped() {
        let mut landing = Landing::default();
        with_no_threads(|| {
            spawn_worker(
                landing.sender(None, Wake::FileOp),
                || "worked".to_owned(),
                |message| format!("stopped: {message}"),
            );
        });
        let landed = landing.drain();
        assert!(
            matches!(&landed[..], [said] if said.starts_with("stopped: ")),
            "{landed:?}"
        );
    }

    /// #1423: a worker a step of a handover starts runs in a step of its own,
    /// named for the line that started it: a write it makes with no fault
    /// point after it fails there, and says where the work came from.
    #[cfg(debug_assertions)]
    #[test]
    fn a_worker_a_handover_step_starts_is_checked_in_a_step_of_its_own() {
        use crate::handover_fault::{Wrote, step, wrote};
        let mut landing = Landing::default();
        let started = {
            let _step = step();
            let line = line!() + 1;
            spawn_worker(
                landing.sender(None, Wake::FileOp),
                || -> String {
                    wrote(Wrote::Session);
                    "no check fired".into()
                },
                |message| message,
            );
            line
        };
        assert!(landing.wait(Duration::from_secs(5)), "nothing landed");
        let said = landing.drain().join("");
        assert!(said.contains("with no fault point after it"), "{said}");
        assert!(
            said.contains(&format!("src/app/landing.rs:{started}:")),
            "the worker's step doesn't name the line that started it: {said}"
        );
    }

    /// A panic noted off the UI thread is flashed on the loop's next pass, the
    /// newest with a count of the rest, and the drain phase asks for it.
    #[test]
    fn the_loop_flashes_a_noted_worker_panic() {
        assert!(
            crate::guard_support::production_half(include_str!("pre_recv.rs"))
                .contains("self.show_worker_panics()"),
            "the drain phase doesn't show noted panics"
        );
        let dir = tempfile::tempdir().unwrap();
        let mut app = super::super::App::test_app(dir.path().to_path_buf());
        assert!(!app.show_worker_panics(), "nothing noted, nothing shown");
        crate::note_worker_panic(Some("one"), None, "first");
        crate::note_worker_panic(Some("two"), None, "second");
        assert!(app.show_worker_panics());
        let flash = app.flash_text().unwrap_or_default().to_owned();
        assert!(
            flash.contains("two panicked: second") && flash.contains("and 1 more"),
            "{flash}"
        );
        assert!(!app.show_worker_panics(), "shown once");
    }
}
