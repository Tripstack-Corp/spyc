//! The terminal's output, written on a thread of its own (#2188).
//!
//! What spyc writes to its terminal while the TUI is up goes through
//! [`TermOut`]: each frame, each mode it sets, the title, OSC 9 and OSC 52. A
//! write is held until `flush`, which hands it to the writer thread whole and
//! returns at once, so the loop never waits on the terminal. A terminal that
//! stops reading (an SSH client stopped or asleep, or spyc's own jar holding
//! back while its client falls a window behind) holds only the writer, and
//! every agent's MCP call is still answered.
//!
//! The loop draws no frame while the writer still has bytes
//! ([`frame_waits`]); it is woken when the terminal has taken them, and draws
//! the screen as it is then. Frames coalesce; nothing handed over is dropped or
//! reordered, so ratatui's last frame stays what the terminal was sent.
//!
//! [`drain`] waits for the writer, where spyc writes to or reads from its
//! terminal some other way: a probe, a foreground program, the way out. A panic
//! that ends spyc puts the terminal back through the writer too ([`last`]). A signal's
//! handler can't wait for it as they do: it has the last word (`spyc_jar::last_word`),
//! after which the writer writes nothing.

use std::io::{self, Write};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock, PoisonError};

/// A handle to the terminal: what it is given is held until `flush`, then
/// written by the writer thread.
#[derive(Default)]
pub struct TermOut {
    held: Vec<u8>,
}

impl Write for TermOut {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.held.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    /// Hand what is held to the writer, without waiting for it. A write the
    /// writer failed since the last flush is this flush's error, as a write
    /// of its own would have been.
    /// While the thread draws a [`frame`], nothing is handed over.
    fn flush(&mut self) -> io::Result<()> {
        if IN_FRAME.get() {
            return Ok(());
        }
        self.hand_over()
    }
}

/// Maximum capacity retained across frames by reused terminal output buffers.
const RETAINED_CAP: usize = 512 * 1024;

impl TermOut {
    fn hand_over(&mut self) -> io::Result<()> {
        #[cfg(test)]
        if watched(&self.held) {
            self.held.clear();
            return Ok(());
        }
        let has_bytes = !self.held.is_empty();
        let w = writer();
        let failed = {
            let mut queue = w.lock();
            if has_bytes && !queue.over {
                if queue.bytes.is_empty() {
                    std::mem::swap(&mut queue.bytes, &mut self.held);
                } else {
                    queue.bytes.extend_from_slice(&self.held);
                    self.held.clear();
                }
            } else {
                self.held.clear();
            }
            if self.held.capacity() > RETAINED_CAP {
                self.held.shrink_to(RETAINED_CAP);
            }
            queue.failed.take()
        };
        if has_bytes {
            w.more.notify_all();
        }
        match failed {
            Some(kind) => Err(io::Error::new(kind, "the terminal refused a write")),
            None => Ok(()),
        }
    }
}

impl Drop for TermOut {
    fn drop(&mut self) {
        let _ = self.hand_over();
    }
}

thread_local! {
    /// Whether this thread draws a [`frame`].
    static IN_FRAME: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// A frame being drawn on this thread ([`frame`]), until it is dropped.
pub struct Frame(std::marker::PhantomData<*const ()>);

/// Until what it returns is dropped, a flush on this thread hands nothing
/// over. ratatui's backend flushes after each cursor command and each clear,
/// so a frame left to it reaches the terminal in pieces; the caller flushes
/// once it is whole.
pub fn frame() -> Frame {
    IN_FRAME.set(true);
    Frame(std::marker::PhantomData)
}

impl Drop for Frame {
    fn drop(&mut self) {
        IN_FRAME.set(false);
    }
}

/// What waits for the writer thread.
#[derive(Default)]
struct Queue {
    /// Bytes handed over and not yet taken by the writer.
    bytes: Vec<u8>,
    /// Whether the writer is writing a batch it took.
    writing: bool,
    /// What runs once the writer has written everything ([`frame_waits`]).
    then: Option<Box<dyn FnOnce() + Send>>,
    /// A write the terminal refused, for the next flush to report.
    failed: Option<io::ErrorKind>,
    /// [`last`] was handed over: nothing goes after it.
    over: bool,
}

impl Queue {
    const fn idle(&self) -> bool {
        self.bytes.is_empty() && !self.writing
    }
}

struct Writer {
    queue: Mutex<Queue>,
    /// Signalled when bytes are handed over.
    more: Condvar,
    /// Signalled when the writer has written everything.
    drained: Condvar,
}

impl Writer {
    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The one writer, its thread started with the first write.
fn writer() -> &'static Writer {
    static WRITER: OnceLock<Writer> = OnceLock::new();
    WRITER.get_or_init(|| {
        let spawned = std::thread::Builder::new()
            .name("spyc-terminal-writer".into())
            .spawn(|| write_on(writer()));
        if let Err(e) = spawned {
            crate::spyc_debug!("no thread for the terminal's output: {e:#}");
        }
        Writer {
            queue: Mutex::new(Queue::default()),
            more: Condvar::new(),
            drained: Condvar::new(),
        }
    })
}

/// The writer thread: each batch handed over, written whole to standard
/// output, for as long as spyc runs.
fn write_on(w: &Writer) {
    spyc_jar::last_word::keep_the_signals_off();
    let mut batch = Vec::new();
    loop {
        {
            let mut queue = w.lock();
            while queue.bytes.is_empty() {
                queue = w.more.wait(queue).unwrap_or_else(PoisonError::into_inner);
            }
            queue.writing = true;
            batch.clear();
            if batch.capacity() > RETAINED_CAP {
                batch.shrink_to(RETAINED_CAP);
            }
            std::mem::swap(&mut batch, &mut queue.bytes);
        }
        crate::pause::at_once_made("terminal.writes");
        let wrote = spyc_jar::last_word::write(io::stdout(), &batch);
        let then = {
            let mut queue = w.lock();
            queue.writing = false;
            if let Err(e) = wrote {
                queue.failed = Some(e.kind());
            }
            if !queue.idle() {
                continue;
            }
            w.drained.notify_all();
            queue.then.take()
        };
        if let Some(then) = then {
            then();
        }
    }
}

/// Whether the next frame waits for the terminal: true when the writer still
/// has bytes, and then `then` runs, on the writer's thread, once it has
/// written them all. A frame that waits is drawn after: the loop asks again
/// when `then` wakes it.
pub fn frame_waits(then: impl FnOnce() + Send + 'static) -> bool {
    #[cfg(test)]
    if watched(&[]) {
        return false;
    }
    let mut queue = writer().lock();
    if queue.idle() {
        return false;
    }
    queue.then = Some(Box::new(then));
    true
}

#[cfg(test)]
thread_local! {
    /// What this thread hands over, a flush each, while [`handed_over`] watches.
    static HANDED: std::cell::RefCell<Option<Vec<Vec<u8>>>> =
        const { std::cell::RefCell::new(None) };
}

/// Whether [`handed_over`] watches this thread, which then keeps `bytes` from
/// the writer.
#[cfg(test)]
fn watched(bytes: &[u8]) -> bool {
    HANDED.with_borrow_mut(|handed| {
        let Some(handed) = handed else { return false };
        if !bytes.is_empty() {
            handed.push(bytes.to_vec());
        }
        true
    })
}

/// What `f` hands to the writer on this thread, one entry a flush that had
/// something to hand over. None of it reaches the terminal.
#[cfg(test)]
pub fn handed_over(f: impl FnOnce()) -> Vec<Vec<u8>> {
    HANDED.set(Some(Vec::new()));
    f();
    HANDED.take().expect("nothing else ends the watch")
}

/// Whether the writer has written everything handed to it.
#[cfg(test)]
fn written() -> bool {
    writer().lock().idle()
}

/// Wait until the writer has written everything handed to it: before spyc
/// writes to or reads from its terminal by another way, and before it lets
/// the terminal go. Waits as long as the terminal does, as a write would.
pub fn drain() {
    let w = writer();
    drop(
        w.drained
            .wait_while(w.lock(), |queue| !queue.idle())
            .unwrap_or_else(PoisonError::into_inner),
    );
}

/// Wait up to `most` for the writer to have written everything handed to it;
/// whether it has.
pub fn drained_within(most: std::time::Duration) -> bool {
    let w = writer();
    let (queue, _) = w
        .drained
        .wait_timeout_while(w.lock(), most, |queue| !queue.idle())
        .unwrap_or_else(PoisonError::into_inner);
    queue.idle()
}

/// Drop what the writer hasn't begun to write, and all that is handed over
/// after: the terminal is let go without waiting for it (`terminal::taken`).
pub fn abandon() {
    let mut queue = writer().lock();
    queue.bytes.clear();
    queue.over = true;
}

/// spyc's last write, for a panic that ends it (#2209): `bytes` behind all the
/// writer holds, and nothing after them, as a frame the unwinding still
/// flushes would draw on the terminal just put back. Waits as [`drain`] does.
pub fn last(bytes: &[u8]) {
    let w = writer();
    {
        let mut queue = w.lock();
        queue.bytes.extend_from_slice(bytes);
        queue.over = true;
    }
    w.more.notify_all();
    drain();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Nothing reaches the writer before a flush, and a flush returns with
    /// the writer free to take it: a write never waits on the terminal.
    #[test]
    fn a_write_is_held_until_its_flush_hands_it_over() {
        let mut out = TermOut::default();
        out.write_all(b"").unwrap();
        assert_eq!(out.held, b"");
        out.write_all(b"x").unwrap();
        assert_eq!(out.held, b"x");
        out.flush().unwrap();
        assert_eq!(out.held, b"", "the flush handed it over");
        drain();
        assert!(written());
    }

    /// A frame's flushes hand nothing over; the one after it hands over all of
    /// it, and a frame that ended early leaves later flushes as they were.
    #[test]
    fn a_frame_is_held_through_its_own_flushes() {
        let mut out = TermOut::default();
        let handed = handed_over(|| {
            let drawing = frame();
            for part in [b"a", b"b"] {
                out.write_all(part).unwrap();
                out.flush().unwrap();
            }
            drop(drawing);
            out.flush().unwrap();
            out.write_all(b"c").unwrap();
            out.flush().unwrap();
        });
        assert_eq!(handed, [b"ab".to_vec(), b"c".to_vec()]);
    }

    /// With nothing left to write, a frame is drawn at once and `then` is
    /// never kept.
    #[test]
    fn a_frame_waits_only_while_the_writer_has_bytes() {
        drain();
        assert!(!frame_waits(|| {}));
    }
}
