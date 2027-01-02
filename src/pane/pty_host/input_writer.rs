//! Ordered, bounded input delivery; the child never owns the UI thread.
//!
//! A jarred program's replies to its queries go to a writer of their own, as
//! the jar's `Reply` frames (`JAR_PROTOCOL.md` R15), so a jar can tell them
//! from keystrokes.
//!
//! A jar answers each write before the next goes (`jar::link::input`), so a
//! jarred program's input queued meanwhile goes together, as the next write:
//! one key an answer would fall further behind with each key once keys come
//! faster than answers (#2349). A PTY's write answers at once, so there each
//! batch is a write of its own.
//!
//! Past [`FEW`] batches that wait, input that may go together is put together
//! as it is queued: a paste from a terminal that marks none comes as a key
//! for each letter, and a limit on keys would cut it (#2645). So the limit is
//! on bytes, and on keys that stand alone, each a batch however many wait.

use std::borrow::Cow;
use std::io::{self, Write};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::Duration;

use crate::pane::jar::JarFacts;
use crate::pane::unread;

/// Up to here each batch waits by itself.
const FEW: usize = 512;
/// The most batches that wait: what stands alone costs far more than its byte.
const MAX_BATCHES: usize = 1 << 17;
pub const MAX_BYTES: usize = 8 * 1_048_576;
/// The most input that goes together: well under one of a jar's frames, which
/// the jar takes whole or not at all.
const MAX_TOGETHER: usize = 64 << 10;

/// How long [`InputWriter::take_unsent`] waits for the worker to get any
/// further. Its jar's connection has ended, so no write waits for an answer, but
/// up to [`MAX_BATCHES`] of them are still to be tried.
const UNSENT_WAIT: Duration = Duration::from_secs(1);

pub(super) struct InputWriter {
    /// `None`: nothing reads what is typed ([`Self::nowhere`]).
    queue: Option<Queue>,
    outstanding: Arc<Outstanding>,
    /// Input none of which went, its jar's connection ended
    /// ([`never_went`]), in the order it was typed.
    unsent: Arc<Mutex<Vec<Vec<u8>>>>,
    /// What went to its jar since that was last known to hold none of it
    /// (`pane::unread`); 0 without a jar.
    given: Arc<AtomicUsize>,
    /// Bytes typed into the tab that no program had, before this writer or
    /// with no jar to write to (`PtyHost::note_lost_input`).
    pub(super) lost: AtomicUsize,
    /// Bytes [`Self::take_unsent`] gave up on, its worker stuck.
    pub(super) given_up: AtomicUsize,
    /// How many undelivered bytes the user was told of as the tab was to move
    /// (`Pane::undelivered_unsaid`).
    pub(super) told: AtomicUsize,
}

/// The error of a write to a jar whose connection had ended, none of it
/// taken: it can go to the jar again once the tab is taken back (#2535).
pub fn never_went(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::NotConnected, why)
}

/// The terminal's answers to the child's queries, queued behind the same limit
/// as input. A second producer: its batches interleave with input whole.
pub struct ReplyWriter {
    queue: Option<Queue>,
    outstanding: Arc<Outstanding>,
}

/// What was queued and isn't done with yet.
#[derive(Default)]
struct Outstanding {
    bytes: AtomicUsize,
    batches: AtomicUsize,
    /// The bytes of the write in hand.
    in_hand: AtomicUsize,
}

impl Outstanding {
    fn release(&self, bytes: usize) {
        self.bytes.fetch_sub(bytes, Ordering::AcqRel);
    }
}

/// Text that joins the last batch that waits: `None` once that has been taken.
type More = Arc<Mutex<Option<Vec<u8>>>>;

/// The producers' end of the queue.
#[derive(Clone)]
struct Queue {
    tx: mpsc::Sender<Batch>,
    /// The last batch's, if more may join it.
    last: Arc<Mutex<Option<More>>>,
}

impl Queue {
    /// Queue `batch` behind what waits, in one batch with the last of that when
    /// many wait and they may go together. Neither lock is held over a write.
    fn put(&self, mut batch: Batch) -> io::Result<()> {
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        if batch.joins()
            && let Some(more) = last.as_ref()
            && let Some(text) = more.lock().unwrap_or_else(PoisonError::into_inner).as_mut()
            && text.len() + batch.bytes.len() <= MAX_TOGETHER
        {
            // Released with the batch it is part of now.
            text.append(&mut batch.bytes);
            return Ok(());
        }
        let waiting = batch.outstanding.batches.load(Ordering::Acquire);
        if waiting > MAX_BATCHES {
            return Err(queue_full());
        }
        if batch.joins() && waiting > FEW {
            batch.more = Some(Arc::new(Mutex::new(Some(Vec::new()))));
        }
        last.clone_from(&batch.more);
        let sent = self.tx.send(batch);
        drop(last);
        sent.map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "child input writer closed"))
    }
}

impl ReplyWriter {
    pub fn send(&self, bytes: Vec<u8>) -> io::Result<()> {
        send(self.queue.as_ref(), &self.outstanding, bytes, false, true)
    }
}

struct Batch {
    bytes: Vec<u8>,
    /// What was queued behind it since, to go with it.
    more: Option<More>,
    /// An answer to one of the child's queries, not a keystroke.
    reply: bool,
    /// Closes once the batch is done with, for whoever waits for that.
    _done: Option<mpsc::Sender<()>>,
    /// A confirmed file pipe.
    confirmed: bool,
    outstanding: Arc<Outstanding>,
}

impl Batch {
    fn new(bytes: Vec<u8>, outstanding: &Arc<Outstanding>, done: Option<mpsc::Sender<()>>) -> Self {
        outstanding.batches.fetch_add(1, Ordering::AcqRel);
        Self {
            bytes,
            more: None,
            reply: false,
            _done: done,
            confirmed: false,
            outstanding: Arc::clone(outstanding),
        }
    }

    /// Taken from the queue: nothing joins it any more.
    fn taken(mut self) -> Self {
        self.close();
        self
    }

    fn close(&mut self) {
        if let Some(more) = self.more.take() {
            let more = more.lock().unwrap_or_else(PoisonError::into_inner).take();
            self.bytes.extend(more.unwrap_or_default());
        }
    }

    /// Whether this may go in one write with the input around it.
    fn joins(&self) -> bool {
        !self.reply && !self.confirmed && !stands_alone(&self.bytes)
    }
}

/// Whether `key` means something else read together with the keys around it,
/// so it keeps a write of its own: `Esc`, or an Alt key that opens an escape
/// sequence (Alt+[, Alt+O, …), would make one of the key after it; an agent
/// takes text and its Enter in one read for a paste; and a terminal drops
/// what its program hasn't read at an interrupt, quit or suspend key.
const fn stands_alone(key: &[u8]) -> bool {
    matches!(
        key,
        [0x1b | b'\r' | 0x03 | 0x1c | 0x1a]
            | [0x1b, b'[' | b']' | b'O' | b'N' | b'P' | b'X' | b'^' | b'_']
    )
}

/// What is queued behind `first` that goes in one write with it, whole
/// batches in order, up to [`MAX_TOGETHER`]. The batch it stops at is left in
/// `held`, to go next.
fn queued_with(first: &Batch, rx: &mpsc::Receiver<Batch>, held: &mut Option<Batch>) -> Vec<Batch> {
    let mut rest = Vec::new();
    let mut len = first.bytes.len();
    while first.joins()
        && let Ok(next) = rx.try_recv()
    {
        let next = next.taken();
        len += next.bytes.len();
        if !next.joins() || len > MAX_TOGETHER {
            *held = Some(next);
            break;
        }
        rest.push(next);
    }
    rest
}

impl Drop for Batch {
    fn drop(&mut self) {
        self.close();
        self.outstanding.release(self.bytes.len());
        self.outstanding.batches.fetch_sub(1, Ordering::AcqRel);
    }
}

/// A jarred program's input, as its worker counts it (`pane::unread`).
struct Given {
    bytes: Arc<AtomicUsize>,
    jar: JarFacts,
}

/// How long nothing is typed before the worker looks whether the jar holds
/// any of it.
const TYPED_LAST: Duration = Duration::from_millis(250);

impl Given {
    /// Count `n` more bytes, before they go. A terminal with input in it that
    /// isn't counted, as when the tab was taken back, may be full.
    fn add(&self, n: usize) {
        let others =
            self.bytes.load(Ordering::Acquire) == 0 && unread::Look::at(self.jar).may_hold();
        let n = if others { n + unread::SURE } else { n };
        self.bytes.fetch_add(n, Ordering::AcqRel);
    }

    /// The next batch to write; `None` once there will be none. Once much was
    /// given and nothing more comes, the count starts again if the program has
    /// read it all, so a day's typing never adds up to a paste. A key typed
    /// meanwhile goes at once, and a program that hasn't, or whose jar can't be
    /// said to hold nothing in a while, is looked at again after the next key.
    fn next(&self, rx: &mpsc::Receiver<Batch>) -> Option<Batch> {
        let mut wait = TYPED_LAST;
        let mut looks = unread::Looks::default();
        for _ in 0..unread::ENOUGH_LOOKS {
            if self.bytes.load(Ordering::Acquire) <= unread::SURE / 2 {
                break;
            }
            match rx.recv_timeout(wait) {
                Ok(batch) => return Some(batch),
                Err(mpsc::RecvTimeoutError::Disconnected) => return None,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            wait = unread::LOOK_EVERY;
            let look = unread::Look::at(self.jar);
            if looks.settled(look) {
                self.bytes.store(0, Ordering::Release);
            } else if look.may_hold() {
                break;
            }
        }
        rx.recv().ok()
    }
}

impl InputWriter {
    pub(super) fn new(writer: Box<dyn Write + Send>) -> io::Result<Self> {
        Self::with_replies(writer, None, JarFacts::NONE)
    }

    /// As [`Self::new`], with the replies to the child's queries written to
    /// `replies` when given, as a jar's are; input queued while the jar answers
    /// a write then goes together, and what `jar`'s program may not have
    /// been given is counted ([`Self::given`]).
    pub(super) fn with_replies(
        mut writer: Box<dyn Write + Send>,
        mut replies: Option<Box<dyn Write + Send>>,
        jar: JarFacts,
    ) -> io::Result<Self> {
        let (tx, rx) = mpsc::channel::<Batch>();
        let unsent = Arc::new(Mutex::new(Vec::new()));
        let kept = Arc::clone(&unsent);
        let given = Arc::new(AtomicUsize::new(0));
        let outstanding = Arc::<Outstanding>::default();
        let in_hand = Arc::clone(&outstanding);
        let counted = Given {
            bytes: Arc::clone(&given),
            jar,
        };
        // Only this worker owns the OS writer, including its destructor, which
        // may write EOF, as the native PTY's does. Dropping a host never joins
        // a worker waiting for a non-reading child. Descendants in other process
        // groups can retain the slave after host teardown; see the architecture.
        crate::threads::refusable(std::thread::Builder::new())
            .name("pty-input".into())
            .spawn(move || {
                let mut held = None;
                let next = |held: &mut Option<Batch>| {
                    held.take().or_else(|| counted.next(&rx).map(Batch::taken))
                };
                while let Some(batch) = next(&mut held) {
                    // Kept until the write is done, so the queue's limit
                    // counts them meanwhile.
                    let rest = if replies.is_some() {
                        queued_with(&batch, &rx, &mut held)
                    } else {
                        Vec::new()
                    };
                    let bytes: Cow<'_, [u8]> = if rest.is_empty() {
                        Cow::Borrowed(&batch.bytes)
                    } else {
                        let all = std::iter::once(&batch).chain(&rest);
                        Cow::Owned(all.flat_map(|b| &b.bytes).copied().collect())
                    };
                    in_hand.in_hand.store(bytes.len(), Ordering::Release);
                    if replies.is_some() {
                        counted.add(bytes.len());
                    }
                    let out = match replies.as_mut() {
                        Some(r) if batch.reply => r,
                        _ => &mut writer,
                    };
                    // One write refused ends nothing: the next is written, or
                    // fails on its own.
                    if let Err(error) = out.write_all(&bytes).and_then(|()| out.flush()) {
                        crate::spyc_debug!("pty input write failed: {error}");
                        if !batch.reply && error.kind() == io::ErrorKind::NotConnected {
                            kept.lock()
                                .unwrap_or_else(PoisonError::into_inner)
                                .push(bytes.into_owned());
                        }
                    }
                    in_hand.in_hand.store(0, Ordering::Release);
                }
            })?;
        Ok(Self {
            queue: Some(Queue {
                tx,
                last: Arc::default(),
            }),
            outstanding,
            unsent,
            given,
            ..Self::nowhere()
        })
    }

    /// The input of a tab with no program: taken and dropped, on no thread.
    pub(super) fn nowhere() -> Self {
        Self {
            queue: None,
            outstanding: Arc::default(),
            unsent: Arc::default(),
            given: Arc::default(),
            lost: AtomicUsize::new(0),
            given_up: AtomicUsize::new(0),
            told: AtomicUsize::new(0),
        }
    }

    /// A jar's writer whose worker gets no further, as on a machine too busy to
    /// run it, until what this returns with it is dropped.
    #[cfg(test)]
    pub(super) fn stalled() -> (Self, mpsc::Sender<()>) {
        tests::gone_after(Duration::ZERO)
    }

    /// How much a jar was given since it was last known to hold none of it.
    pub(super) fn given(&self) -> usize {
        self.given.load(Ordering::Acquire)
    }

    /// Whether what was queued here is still being written.
    pub(super) fn writing(&self) -> bool {
        self.queued() > 0
    }

    /// How much of what was queued here is still being written.
    pub(super) fn queued(&self) -> usize {
        self.outstanding.bytes.load(Ordering::Acquire)
    }

    /// How much of that waits behind the write in hand.
    pub(super) fn waiting(&self) -> usize {
        let in_hand = self.outstanding.in_hand.load(Ordering::Acquire);
        self.queued().saturating_sub(in_hand)
    }

    /// The input queued since its jar's connection ended, which never went,
    /// once the worker has tried it all: whole and in order, or, should the
    /// worker not get to its end, none, and [`Self::given_up`] says how much.
    pub(super) fn take_unsent(&self) -> Vec<Vec<u8>> {
        let Some(queue) = &self.queue else {
            return Vec::new();
        };
        let (done, tried) = mpsc::channel();
        let last = Batch::new(Vec::new(), &self.outstanding, Some(done));
        // It ends the tab's input, so no limit is asked of it.
        let _ = queue.tx.send(last);
        let batches = || self.outstanding.batches.load(Ordering::Acquire);
        let mut left = batches();
        while tried.recv_timeout(UNSENT_WAIT) == Err(mpsc::RecvTimeoutError::Timeout) {
            let now = batches();
            if now >= left {
                crate::spyc_debug!("input typed as the jar's connection ended was dropped");
                let kept = self.unsent.lock().unwrap_or_else(PoisonError::into_inner);
                let bytes = self.queued() + kept.iter().map(Vec::len).sum::<usize>();
                drop(kept);
                self.given_up.store(bytes, Ordering::Release);
                return Vec::new();
            }
            left = now;
        }
        std::mem::take(&mut self.unsent.lock().unwrap_or_else(PoisonError::into_inner))
    }

    // SPYC-TRAP(pty-input-never-waits): enqueue and drop must not wait for the child.
    // Exclusive producer access preserves input ordering.
    pub(super) fn enqueue(&mut self, bytes: &[u8]) -> io::Result<()> {
        if bytes.len() > MAX_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "this is over the 8 MiB a tab takes at once; use file piping with confirmation",
            ));
        }
        self.enqueue_owned(bytes.to_vec(), false)
    }

    pub(super) fn reply_writer(&self) -> ReplyWriter {
        ReplyWriter {
            queue: self.queue.clone(),
            outstanding: Arc::clone(&self.outstanding),
        }
    }

    /// A confirmed file pipe may exceed the ordinary limit, only while empty.
    /// Move its existing allocation; never copy another large payload into the queue.
    pub(super) fn enqueue_confirmed_pipe(&mut self, bytes: Vec<u8>) -> io::Result<()> {
        self.enqueue_owned(bytes, true)
    }

    #[allow(clippy::needless_pass_by_ref_mut)]
    fn enqueue_owned(&mut self, bytes: Vec<u8>, confirmed: bool) -> io::Result<()> {
        send(
            self.queue.as_ref(),
            &self.outstanding,
            bytes,
            confirmed,
            false,
        )
    }
}

fn send(
    queue: Option<&Queue>,
    outstanding: &Arc<Outstanding>,
    bytes: Vec<u8>,
    confirmed: bool,
    reply: bool,
) -> io::Result<()> {
    let Some(queue) = queue.filter(|_| !bytes.is_empty()) else {
        return Ok(());
    };
    // Include the in-flight batch. A confirmed oversized pipe must be the
    // only outstanding batch; it cannot accumulate behind a stuck child.
    outstanding
        .bytes
        .try_update(Ordering::AcqRel, Ordering::Acquire, |used| {
            if confirmed && bytes.len() > MAX_BYTES {
                (used == 0).then_some(bytes.len())
            } else {
                used.checked_add(bytes.len())
                    .filter(|total| *total <= MAX_BYTES)
            }
        })
        .map_err(|_| queue_full())?;
    let mut batch = Batch::new(bytes, outstanding, None);
    (batch.reply, batch.confirmed) = (reply, confirmed);
    queue.put(batch)
}

#[cfg(test)]
impl ReplyWriter {
    /// A reply writer whose writes arrive on the returned channel.
    pub fn capture() -> (Self, mpsc::Receiver<Vec<u8>>) {
        struct Capture(mpsc::Sender<Vec<u8>>);
        impl Write for Capture {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                let _ = self.0.send(bytes.to_vec());
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let (tx, rx) = mpsc::channel();
        let input = InputWriter::new(Box::new(Capture(tx))).expect("spawn the pty-input thread");
        (input.reply_writer(), rx)
    }
}

/// What a tab says of input it couldn't send: its queue full, or its jar's
/// inbox.
pub const NOT_SENT: &str = "child input queue full; input was not sent";

fn queue_full() -> io::Error {
    io::Error::new(io::ErrorKind::WouldBlock, NOT_SENT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    struct HeldWriter {
        entered: Option<mpsc::Sender<()>>,
        release: mpsc::Receiver<()>,
        written: mpsc::Sender<Vec<u8>>,
    }

    impl Write for HeldWriter {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if let Some(entered) = self.entered.take() {
                entered.send(()).unwrap();
                self.release
                    .recv_timeout(Duration::from_secs(2))
                    .map_err(|_| {
                        io::Error::new(io::ErrorKind::TimedOut, "test writer never released")
                    })?;
            }
            self.written.send(bytes.to_vec()).unwrap();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn held_writer() -> (
        InputWriter,
        mpsc::Receiver<()>,
        mpsc::Sender<()>,
        mpsc::Receiver<Vec<u8>>,
    ) {
        let (entered, started) = mpsc::channel();
        let (release, resume) = mpsc::channel();
        let (written, output) = mpsc::channel();
        (
            InputWriter::new(Box::new(HeldWriter {
                entered: Some(entered),
                release: resume,
                written,
            }))
            .unwrap(),
            started,
            release,
            output,
        )
    }

    #[test]
    fn blocked_child_preserves_order_without_blocking_input_or_teardown() {
        let (mut input, started, release, output) = held_writer();
        input.enqueue(b"first").unwrap();
        started.recv_timeout(Duration::from_secs(2)).unwrap();
        let start = Instant::now();
        input.enqueue(b"second").unwrap();
        input.enqueue(b"third").unwrap();
        drop(input);
        let elapsed = start.elapsed();
        release.send(()).unwrap();
        assert!(
            elapsed < Duration::from_millis(200),
            "input/teardown waited for the child: {elapsed:?}"
        );
        for expected in [b"first".as_slice(), b"second", b"third"] {
            assert_eq!(
                output.recv_timeout(Duration::from_secs(2)).unwrap(),
                expected
            );
        }
        assert!(
            matches!(
                output.recv_timeout(Duration::from_secs(2)),
                Err(mpsc::RecvTimeoutError::Disconnected)
            ),
            "writer outlived its input queue"
        );
    }

    #[test]
    fn in_flight_bytes_count_toward_the_limit_and_rejection_is_atomic() {
        let (mut input, started, release, output) = held_writer();
        let payload = vec![b'x'; MAX_BYTES];
        input.enqueue(&payload).unwrap();
        started.recv_timeout(Duration::from_secs(2)).unwrap();
        let error = input.enqueue(b"rejected").unwrap_err();
        release.send(()).unwrap();
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        assert_eq!(
            output.recv_timeout(Duration::from_secs(2)).unwrap(),
            payload
        );
        drop(input);
        assert!(matches!(
            output.recv_timeout(Duration::from_secs(2)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ));
    }

    /// Keys that wait are put together, so many of them are no reason to refuse
    /// one, and all go in order (#2645).
    #[test]
    fn many_small_inputs_wait_together_and_go_in_order() {
        let (mut input, started, release, output) = held_writer();
        input.enqueue(b"first").unwrap();
        started.recv_timeout(Duration::from_secs(2)).unwrap();
        let mut all = Vec::new();
        for n in 0..FEW * 20 {
            // Some stand alone: those keep a write of their own.
            let key = if n % 97 == 0 {
                b'\r'
            } else {
                b'a' + (n % 26) as u8
            };
            input.enqueue(&[key]).unwrap();
            all.push(key);
        }
        assert!(input.outstanding.batches.load(Ordering::Acquire) < FEW * 2);
        assert_eq!(input.waiting(), all.len());
        release.send(()).unwrap();
        drop(input);
        let writes: Vec<Vec<u8>> = output.iter().skip(1).collect();
        assert!(writes.iter().all(|w| w == b"\r" || !w.contains(&b'\r')));
        assert_eq!(writes.concat(), all);
    }

    /// Keys, mouse reports, pastes and replies in a random order, queued while the
    /// writer takes them now fast and now not at all: what is typed goes in its
    /// order, with and without a jar, and what stands alone has a write of its own.
    #[test]
    fn any_mix_of_input_goes_whole_and_in_order() {
        struct Gate(Arc<Mutex<()>>, mpsc::Sender<Vec<u8>>);
        impl Write for Gate {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                drop(self.0.lock().unwrap());
                let _ = self.1.send(bytes.to_vec());
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let paste = format!("\x1b[200~{}\x1b[201~", "p".repeat(40_000));
        let kinds: [&[u8]; 9] = [
            b"a",
            b"b",
            "\u{e9}".as_bytes(),
            b"\r",
            b"\x03",
            b"\x1b",
            b"\x1b[<0;3;4M",
            b"\x1b[A",
            paste.as_bytes(),
        ];
        for (seed, jar) in [(1_u64, true), (2, true), (3, false), (4, false)] {
            let mut state = seed;
            let mut next = |below: u64| {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1);
                (state >> 33) % below
            };
            let gate = Arc::new(Mutex::new(()));
            let (tx, output) = mpsc::channel();
            let (replies_tx, replies) = mpsc::channel();
            let answers = Gate(Arc::default(), replies_tx);
            let mut input = InputWriter::with_replies(
                Box::new(Gate(Arc::clone(&gate), tx)),
                jar.then(|| Box::new(answers) as Box<dyn Write + Send>),
                JarFacts::NONE,
            )
            .unwrap();
            let reply = input.reply_writer();
            let (mut all, mut many, mut answered) = (Vec::new(), 0, 0);
            for _ in 0..12 {
                let shut = gate.lock().unwrap();
                for _ in 0..next(3000) {
                    let kind = match next(1000) {
                        0 => 8,
                        n => usize::try_from(n % 8).unwrap(),
                    };
                    input.enqueue(kinds[kind]).unwrap();
                    all.extend_from_slice(kinds[kind]);
                    if jar && next(50) == 0 {
                        reply.send(b"reply".to_vec()).unwrap();
                        answered += 5;
                    }
                }
                many += usize::from(input.outstanding.batches.load(Ordering::Acquire) > FEW);
                drop(shut);
                for n in 0..next(200) {
                    let key = b'0' + (n % 10) as u8;
                    input.enqueue(&[key]).unwrap();
                    all.push(key);
                }
            }
            drop((input, reply));
            let writes: Vec<Vec<u8>> = output.iter().collect();
            assert!(many > 3, "premise: many waited");
            for key in [b'\r', 0x03] {
                let alone = |w: &Vec<u8>| w == &[key] || !w.contains(&key);
                assert!(writes.iter().all(alone), "{seed}: {key} went with others");
            }
            let open = |w: &Vec<u8>| w != b"\x1b" && w.ends_with(b"\x1b");
            assert!(!writes.iter().any(open), "{seed}: an Esc ends a write");
            assert!(writes.concat() == all, "{seed}: lost or out of order");
            assert_eq!(replies.iter().map(|r| r.len()).sum::<usize>(), answered);
        }
    }

    /// A jar's writer whose connection has ended, each write told so only once the
    /// sender given has gone, and after `each`.
    pub(super) fn gone_after(each: Duration) -> (InputWriter, mpsc::Sender<()>) {
        struct Gone(mpsc::Receiver<()>, Duration);
        impl Write for Gone {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                let _ = self.0.recv();
                std::thread::sleep(self.1);
                Err(never_went("its jar's connection ended"))
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let (go, wait) = mpsc::channel();
        let input = InputWriter::with_replies(
            Box::new(Gone(wait, each)),
            Some(Box::new(io::sink())),
            JarFacts::NONE,
        );
        (input.unwrap(), go)
    }

    /// What never went comes back though it takes the worker long to try it all: only
    /// one that gets no further is given up.
    #[test]
    fn what_never_went_comes_back_however_long_the_worker_takes() {
        let (mut input, go) = gone_after(Duration::from_millis(15));
        // Each is a write of its own.
        for _ in 0..100 {
            input.enqueue(b"\r").unwrap();
        }
        drop(go);
        assert_eq!(input.take_unsent().concat().len(), 100);
    }

    /// As many keys as wait at most, none of which went before the jar's
    /// connection ended, all come back.
    #[test]
    fn a_full_queue_that_never_went_all_comes_back() {
        let (mut input, go) = gone_after(Duration::ZERO);
        let mut all = Vec::new();
        for key in b"a\r".iter().copied().cycle() {
            if input.enqueue(&[key]).is_err() {
                break;
            }
            all.push(key);
        }
        assert!(all.len() >= MAX_BATCHES - 1, "premise: {}", all.len());
        drop(go);
        assert!(input.take_unsent().concat() == all);
    }

    /// Keys that stand alone can't be put together, so there is a most of them.
    #[test]
    fn keys_that_stand_alone_cannot_grow_the_queue_without_limit() {
        // However long the keys take to queue here, none goes meanwhile.
        let (mut input, _go) = gone_after(Duration::ZERO);
        input.enqueue(b"first").unwrap();
        crate::patience::until("the first in hand", Duration::from_millis(1), || {
            input.waiting() == 0
        });
        let taken = (0..MAX_BATCHES * 2)
            .take_while(|_| input.enqueue(b"\r").is_ok())
            .count();
        let error = input.enqueue(b"\r").unwrap_err();
        assert_eq!(input.waiting(), taken, "a refused key is still counted");
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        // The one in hand counts too.
        assert_eq!(taken, MAX_BATCHES - 1);
    }

    #[test]
    fn oversized_input_is_not_reported_as_a_retryable_full_queue() {
        let (mut input, _started, _release, output) = held_writer();
        let error = input.enqueue(&vec![b'x'; MAX_BYTES + 1]).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert!(
            error
                .to_string()
                .contains("this is over the 8 MiB a tab takes at once")
        );
        drop(input);
        assert!(matches!(
            output.recv_timeout(Duration::from_secs(2)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ));
    }

    #[test]
    fn a_confirmed_large_pipe_is_exclusive_and_does_not_bypass_backpressure() {
        let (mut input, started, release, output) = held_writer();
        let payload = vec![b'x'; MAX_BYTES + 1];
        input.enqueue_confirmed_pipe(payload.clone()).unwrap();
        started.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(
            input.enqueue(b"later key").unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        assert_eq!(
            input
                .enqueue_confirmed_pipe(payload.clone())
                .unwrap_err()
                .kind(),
            io::ErrorKind::WouldBlock
        );
        drop(input);
        release.send(()).unwrap();
        assert_eq!(
            output.recv_timeout(Duration::from_secs(2)).unwrap(),
            payload
        );
        assert!(matches!(
            output.recv_timeout(Duration::from_secs(2)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ));
    }

    #[test]
    fn a_large_pipe_cannot_follow_already_queued_input() {
        let (mut input, started, release, output) = held_writer();
        input.enqueue(b"first").unwrap();
        started.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(
            input
                .enqueue_confirmed_pipe(vec![b'x'; MAX_BYTES + 1])
                .unwrap_err()
                .kind(),
            io::ErrorKind::WouldBlock
        );
        drop(input);
        release.send(()).unwrap();
        assert_eq!(
            output.recv_timeout(Duration::from_secs(2)).unwrap(),
            b"first"
        );
        assert!(matches!(
            output.recv_timeout(Duration::from_secs(2)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ));
    }

    /// One batch the writer fails on ends nothing: the next reaches it.
    #[test]
    fn one_failed_batch_leaves_the_input_worker_running() {
        struct FailsOnce(bool, mpsc::Sender<Vec<u8>>);
        impl Write for FailsOnce {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                if std::mem::replace(&mut self.0, false) {
                    return Err(io::Error::new(io::ErrorKind::InvalidInput, "refused"));
                }
                let _ = self.1.send(bytes.to_vec());
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let (tx, written) = mpsc::channel();
        let mut input = InputWriter::new(Box::new(FailsOnce(true, tx))).unwrap();
        input.enqueue(b"refused").unwrap();
        let mut patience = crate::patience::Patience::new("room for the next batch");
        // The first batch may still be in flight: the second is queued once
        // there is room, and must not find the worker gone.
        loop {
            match input.enqueue(b"after") {
                Ok(()) => break,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    patience.tick(String::new);
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(e) => panic!("the input worker ended on one failed batch: {e}"),
            }
        }
        spyc_jar::patience::install_hang_sampler();
        assert_eq!(
            written
                .recv_timeout(crate::patience::HANG_GUARD)
                .expect("hang guard, not a verdict: the next batch was never written"),
            b"after"
        );
    }

    /// Only what was typed goes again to a jar taken back: an answer to the
    /// program's query, refused by the same ended connection, is the ended
    /// connection's.
    #[test]
    fn an_answer_that_never_went_is_no_input_to_send_again() {
        struct Gone;
        impl Write for Gone {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(never_went("its jar's connection ended"))
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let mut input =
            InputWriter::with_replies(Box::new(Gone), Some(Box::new(Gone)), JarFacts::NONE)
                .unwrap();
        input.enqueue(b"a").unwrap();
        input.reply_writer().send(b"\x1b[?62c".to_vec()).unwrap();
        input.enqueue(b"b").unwrap();
        assert_eq!(
            String::from_utf8(input.take_unsent().concat()).unwrap(),
            "ab"
        );
    }

    /// #2349: which keys keep a write of their own, and which go together.
    #[test]
    fn only_keys_read_differently_beside_others_stand_alone() {
        let alone: [&[u8]; 9] = [
            b"\x1b", b"\r", b"\x03", b"\x1c", b"\x1a", b"\x1b[", b"\x1bO", b"\x1b]", b"\x1bP",
        ];
        for key in alone {
            assert!(stands_alone(key), "{key:?} went with other keys");
        }
        let together: [&[u8]; 9] = [
            b"a",
            b"\x7f",
            b"\t",
            b"\x04",
            b"\x1bb",
            b"\x1b[A",
            b"\x1bOA",
            b"\x1b[<64;1;1M",
            "\u{e9}".as_bytes(),
        ];
        for key in together {
            assert!(
                !stands_alone(key),
                "{key:?} was held for a write of its own"
            );
        }
    }

    /// #2535 with #2349: keys that went together in a write the jar never took
    /// all come back, in order, not the first alone.
    #[test]
    fn keys_joined_in_a_write_that_never_went_all_come_back() {
        struct Gone(mpsc::Sender<()>, mpsc::Receiver<()>);
        impl Write for Gone {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                let _ = self.0.send(());
                // Closed once let go, so later writes don't wait.
                let _ = self.1.recv();
                Err(io::ErrorKind::NotConnected.into())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let (entered, writes) = mpsc::channel();
        let (go, wait) = mpsc::channel();
        let mut input = InputWriter::with_replies(
            Box::new(Gone(entered, wait)),
            Some(Box::new(io::sink())),
            JarFacts::NONE,
        )
        .unwrap();
        input.enqueue(b"a").unwrap();
        let written = || writes.try_recv().is_ok();
        crate::patience::until("the first key's write", Duration::from_millis(5), written);
        input.enqueue(b"b").unwrap();
        input.enqueue(b"c").unwrap();
        drop(go);
        let back = input.take_unsent();
        assert_eq!(back, [b"a".to_vec(), b"bc".to_vec()]);
    }

    /// A jarred pane's answers to its program's queries reach their own
    /// writer, its keystrokes the input's, each in order.
    #[test]
    fn replies_go_to_their_own_writer_when_given_one() {
        struct To(mpsc::Sender<Vec<u8>>);
        impl Write for To {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                let _ = self.0.send(bytes.to_vec());
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let (keys_tx, keys) = mpsc::channel();
        let (replies_tx, replies) = mpsc::channel();
        let mut input = InputWriter::with_replies(
            Box::new(To(keys_tx)),
            Some(Box::new(To(replies_tx))),
            JarFacts::NONE,
        )
        .unwrap();
        let reply = input.reply_writer();
        input.enqueue(b"a").unwrap();
        reply.send(b"\x1b[?62c".to_vec()).unwrap();
        input.enqueue(b"b").unwrap();
        reply.send(b"\x1b[1;1R".to_vec()).unwrap();
        let wait = Duration::from_secs(2);
        assert_eq!(keys.recv_timeout(wait).unwrap(), b"a");
        assert_eq!(keys.recv_timeout(wait).unwrap(), b"b");
        assert_eq!(replies.recv_timeout(wait).unwrap(), b"\x1b[?62c");
        assert_eq!(replies.recv_timeout(wait).unwrap(), b"\x1b[1;1R");
        drop((input, reply));
        assert!(
            keys.recv_timeout(wait).is_err(),
            "no reply reached the input's writer"
        );
    }
}
