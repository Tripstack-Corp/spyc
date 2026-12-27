//! A thread had before the work that needs it begins: a pane's reader and its
//! parser. With none to be had nothing has started yet, so nothing has to be
//! ended for it, a program taken back from its jar least of all (#2688).

use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;

use super::{PaneEngine, RxReturn, Wake, WorkerOpts, parser_worker};
use crate::threads;

/// A thread waiting for its `W`. Dropped ungiven, it ends.
pub struct InHand<W> {
    give: mpsc::Sender<W>,
    thread: JoinHandle<()>,
}

impl<W: Send + 'static> InHand<W> {
    /// A thread that will `run` what it is given.
    pub fn start(run: fn(W)) -> anyhow::Result<Self> {
        let (give, given) = mpsc::channel();
        let thread = threads::refusable(std::thread::Builder::new())
            .spawn(move || {
                if let Ok(work) = given.recv() {
                    run(work);
                }
            })
            .map_err(|e| anyhow::anyhow!(threads::refused(&e)))?;
        Ok(Self { give, thread })
    }

    pub fn give(self, work: W) -> JoinHandle<()> {
        // It waits for just this, so it is there to take it.
        let _ = self.give.send(work);
        self.thread
    }
}

/// What [`parser_worker`] works on.
pub(super) type Parsing = (
    RxReturn,
    Arc<AtomicBool>,
    Arc<Mutex<PaneEngine>>,
    Arc<AtomicU64>,
    Wake,
    WorkerOpts,
);

/// The thread a pane's parser will run on.
pub struct ParserThread(pub(super) InHand<Parsing>);

impl ParserThread {
    pub fn start() -> anyhow::Result<Self> {
        InHand::start(|(rx, stop, parser, parser_gen, wake, opts)| {
            parser_worker(rx, stop, parser, parser_gen, wake, opts);
        })
        .map(Self)
    }
}

#[cfg(test)]
impl super::Pane {
    /// [`Self::adopt_on`] a thread had just now.
    pub fn adopt(
        host: super::pty_host::PtyHost,
        parser: PaneEngine,
        wake: super::PaneWake,
    ) -> Self {
        let thread = ParserThread::start().expect("a thread for the parser");
        Self::adopt_on(thread, host, parser, wake)
    }
}
