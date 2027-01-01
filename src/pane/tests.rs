//! Unit tests split out of `pane/mod.rs` (byte-debug preview, the parser
//! worker's stop/reclaim/Drop contract, and the lost-wakeup-safe wake
//! protocol), and a test's hold on a pane's parser. Relocated verbatim;
//! `super::` references became `super::super::` one level deeper (these
//! submodules now sit under `pane::tests`, so `super` is `tests` and
//! `super::super` is `pane`).

#[cfg(test)]
mod preview_tests {
    use super::super::preview_bytes;
    #[allow(unused_imports)]
    use crate::pane::PaneEngine;
    #[allow(unused_imports)]
    use crate::pane::engine::{Engine as EngineT, TerminalScreen as _};

    #[test]
    fn preview_renders_printable_and_controls() {
        assert_eq!(preview_bytes(b"hi"), "\"hi\"");
        assert_eq!(preview_bytes(b"\r"), "\"^M\"");
        assert_eq!(preview_bytes(b"\x01"), "\"^A\""); // ^a as a byte
        assert_eq!(preview_bytes(b"\x1b[A"), "\"^[[A\""); // ESC seq
        assert_eq!(preview_bytes(b"a\"b\\c"), "\"a\\\"b\\\\c\"");
    }

    #[test]
    fn preview_truncates_long_buffers() {
        let buf = vec![b'x'; 40];
        let s = preview_bytes(&buf);
        assert!(s.contains("xxx"));
        assert!(s.ends_with("+8"), "expected `+8` truncation suffix: {s}");
    }
}

#[cfg(test)]
mod worker_tests {
    use super::super::ParserWorker;
    #[allow(unused_imports)]
    use crate::pane::PaneEngine;
    #[allow(unused_imports)]
    use crate::pane::engine::{Engine as EngineT, TerminalScreen as _};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// `stop_and_reclaim_rx` signals the worker, joins it, hands back
    /// the receiver, and is idempotent — a second call returns `None`.
    /// The subsequent `Drop` must then be a no-op (no double-join).
    #[test]
    fn reclaim_stops_joins_and_is_idempotent() {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_cl = Arc::clone(&stop);
        let (_tx, rx) = std::sync::mpsc::channel::<super::super::PtyEvent>();
        let (home_tx, home_rx) = std::sync::mpsc::channel();
        let handle = std::thread::spawn(move || {
            while !stop_cl.load(Ordering::Acquire) {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            // Mimic the real worker's RxReturn guard: ship the receiver
            // home on exit rather than returning it through `join`.
            let _ = home_tx.send(rx);
        });
        let mut worker = ParserWorker {
            stop: Arc::clone(&stop),
            bell: super::super::Bell::default(),
            handle: Some(handle),
            rx_home_rx: home_rx,
            waits: super::super::Waits::default(),
        };
        assert!(worker.stop_and_reclaim_rx().is_some());
        assert!(stop.load(Ordering::Acquire), "stop flag must be set");
        assert!(
            worker.stop_and_reclaim_rx().is_none(),
            "second reclaim is a no-op"
        );
        drop(worker); // handle already taken → Drop joins nothing
    }

    /// Dropping a live worker without reclaiming must still stop and
    /// join it (the tab-close / app-exit path).
    #[test]
    fn drop_stops_and_joins() {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_cl = Arc::clone(&stop);
        let (_home_tx, home_rx) =
            std::sync::mpsc::channel::<std::sync::mpsc::Receiver<super::super::PtyEvent>>();
        let handle = std::thread::spawn(move || {
            while !stop_cl.load(Ordering::Acquire) {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        });
        let worker = ParserWorker {
            stop: Arc::clone(&stop),
            bell: super::super::Bell::default(),
            handle: Some(handle),
            rx_home_rx: home_rx,
            waits: super::super::Waits::default(),
        };
        drop(worker);
        assert!(stop.load(Ordering::Acquire), "Drop must set the stop flag");
    }
}

/// Worker options with no debug dump and no reply sink.
#[cfg(test)]
fn quiet(sync_timeout: std::time::Duration) -> super::WorkerOpts {
    super::WorkerOpts {
        debug_dump: false,
        sync_timeout,
        replies: None,
        snapshots: None,
        program: None,
        front: None,
        waits: super::Waits::default(),
    }
}

#[cfg(test)]
mod wake_tests {
    //! The parser worker's lost-wakeup-safe wake protocol.
    use super::super::{PtyEvent, RxReturn, SYNC_TIMEOUT, Wake, parser_worker};
    use super::quiet;
    #[allow(unused_imports)]
    use crate::pane::PaneEngine;
    #[allow(unused_imports)]
    use crate::pane::engine::{Engine as EngineT, TerminalScreen as _};
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    /// Poll until `cond` holds; a clock never decides that it won't
    /// ([`crate::patience`]).
    fn wait_until(label: &str, cond: impl FnMut() -> bool) {
        crate::patience::until(label, Duration::from_millis(1), cond);
    }

    /// Spawn a worker fed by the returned `tx`; hand back the shared
    /// generation counter, the consumer's `wake_pending` flag, a wake-fire
    /// counter, and the join handle.
    #[allow(clippy::type_complexity)]
    fn spawn_worker(
        stop: &Arc<AtomicBool>,
    ) -> (
        std::sync::mpsc::Sender<PtyEvent>,
        Arc<AtomicU64>,
        Arc<AtomicBool>,
        Arc<AtomicUsize>,
        std::thread::JoinHandle<()>,
    ) {
        let (tx, rx) = std::sync::mpsc::channel::<PtyEvent>();
        let parser = Arc::new(Mutex::new(<PaneEngine as EngineT>::new(24, 80, 100)));
        let gen_ctr = Arc::new(AtomicU64::new(0));
        let pending = Arc::new(AtomicBool::new(false));
        let count = Arc::new(AtomicUsize::new(0));
        let count_cl = Arc::clone(&count);
        let wake = Wake {
            pending: Arc::clone(&pending),
            fire: Arc::new(move || {
                count_cl.fetch_add(1, Ordering::Release);
            }),
        };
        let gen_cl = Arc::clone(&gen_ctr);
        let stop_cl = Arc::clone(stop);
        // These wake tests only observe the wake counter + generation, not
        // the reclaimed receiver, so the rx-return end is discarded.
        let (rx_home_tx, _rx_home_rx) = std::sync::mpsc::channel();
        let guard = RxReturn {
            rx: Some(rx),
            home: rx_home_tx,
        };
        let handle = std::thread::spawn(move || {
            parser_worker(guard, stop_cl, parser, gen_cl, wake, quiet(SYNC_TIMEOUT));
        });
        (tx, gen_ctr, pending, count, handle)
    }

    /// The worker wakes only on the `wake_pending` 0→1 edge: a chunk
    /// arriving while the flag is still set (consumer hasn't cleared)
    /// coalesces silently; clearing re-arms the edge for the next chunk.
    #[test]
    fn wakes_once_per_edge_and_recoalesces() {
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, gen_ctr, pending, count, handle) = spawn_worker(&stop);

        tx.send(PtyEvent::Bytes(b"a".to_vec())).unwrap();
        wait_until("first edge wakes", || count.load(Ordering::Acquire) == 1);

        // Second chunk, consumer has NOT cleared → CAS fails, no new wake.
        tx.send(PtyEvent::Bytes(b"b".to_vec())).unwrap();
        wait_until("second chunk parsed", || {
            gen_ctr.load(Ordering::Acquire) >= 2
        });
        assert_eq!(
            count.load(Ordering::Acquire),
            1,
            "coalesced while wake_pending still set"
        );

        // Consumer clears (clear-before-read) → the next chunk re-arms.
        pending.store(false, Ordering::Release);
        tx.send(PtyEvent::Bytes(b"c".to_vec())).unwrap();
        wait_until("re-armed after clear", || {
            count.load(Ordering::Acquire) == 2
        });

        stop.store(true, Ordering::Release);
        drop(tx);
        let _ = handle.join();
    }

    /// Spawn a worker with an explicit sync timeout, handing back its parser.
    #[allow(clippy::type_complexity)]
    fn spawn_sync_worker(
        sync_timeout: Duration,
    ) -> (
        std::sync::mpsc::Sender<PtyEvent>,
        Arc<AtomicU64>,
        Arc<Mutex<PaneEngine>>,
        std::thread::JoinHandle<()>,
    ) {
        let (tx, rx) = std::sync::mpsc::channel::<PtyEvent>();
        let parser = Arc::new(Mutex::new(<PaneEngine as EngineT>::new(24, 80, 100)));
        let gen_ctr = Arc::new(AtomicU64::new(0));
        let wake = Wake {
            pending: Arc::new(AtomicBool::new(false)),
            fire: Arc::new(|| {}),
        };
        let (rx_home_tx, _rx_home_rx) = std::sync::mpsc::channel();
        let guard = RxReturn {
            rx: Some(rx),
            home: rx_home_tx,
        };
        let (parser_cl, gen_cl) = (Arc::clone(&parser), Arc::clone(&gen_ctr));
        let handle = std::thread::spawn(move || {
            let stop = Arc::new(AtomicBool::new(false));
            parser_worker(guard, stop, parser_cl, gen_cl, wake, quiet(sync_timeout));
        });
        (tx, gen_ctr, parser, handle)
    }

    /// A child's synchronized update publishes once, when it closes: a
    /// generation per chunk would have the loop paint the half-drawn screen.
    /// `Closed` is the barrier — the worker has handled every chunk once it
    /// returns.
    #[test]
    fn an_open_update_publishes_only_when_it_closes() {
        let (tx, gen_ctr, _parser, handle) = spawn_sync_worker(Duration::from_secs(60));
        tx.send(PtyEvent::Bytes(b"\x1b[?2026ha 2\r\n\x1b[K".to_vec()))
            .unwrap();
        tx.send(PtyEvent::Bytes(b"b 2\x1b[K\x1b[?2026l".to_vec()))
            .unwrap();
        tx.send(PtyEvent::Closed).unwrap();
        handle.join().unwrap();
        assert_eq!(gen_ctr.load(Ordering::Acquire), 1);
    }

    /// A child that never closes its update is shown anyway once the timeout
    /// passes, and the update is ended so the next frame isn't held either.
    #[test]
    fn an_update_left_open_is_ended_after_the_timeout() {
        let (tx, gen_ctr, parser, handle) = spawn_sync_worker(Duration::from_millis(20));
        tx.send(PtyEvent::Bytes(b"\x1b[?2026hstuck".to_vec()))
            .unwrap();
        wait_until("the stuck update is published", || {
            gen_ctr.load(Ordering::Acquire) == 1
        });
        assert!(
            !parser
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .synchronized_update(),
            "the worker ended the update"
        );
        tx.send(PtyEvent::Closed).unwrap();
        handle.join().unwrap();
    }

    /// Spawn a worker that sends the terminal's replies to a capture.
    #[allow(clippy::type_complexity)]
    fn spawn_reply_worker() -> (
        std::sync::mpsc::Sender<PtyEvent>,
        Arc<AtomicU64>,
        std::sync::mpsc::Receiver<Vec<u8>>,
        std::thread::JoinHandle<()>,
    ) {
        let (tx, rx) = std::sync::mpsc::channel::<PtyEvent>();
        let parser = Arc::new(Mutex::new(<PaneEngine as EngineT>::new(24, 80, 100)));
        let gen_ctr = Arc::new(AtomicU64::new(0));
        let wake = Wake {
            pending: Arc::new(AtomicBool::new(false)),
            fire: Arc::new(|| {}),
        };
        let (rx_home_tx, _rx_home_rx) = std::sync::mpsc::channel();
        let guard = RxReturn {
            rx: Some(rx),
            home: rx_home_tx,
        };
        let (replies, written) = crate::pane::pty_host::ReplyWriter::capture();
        let opts = crate::pane::WorkerOpts {
            replies: Some(replies),
            ..quiet(Duration::from_secs(60))
        };
        let gen_cl = Arc::clone(&gen_ctr);
        let handle = std::thread::spawn(move || {
            let stop = Arc::new(AtomicBool::new(false));
            parser_worker(guard, stop, parser, gen_cl, wake, opts);
        });
        (tx, gen_ctr, written, handle)
    }

    /// #486: a child's query is answered through the pty writer.
    #[test]
    fn a_query_is_answered_through_the_pty_writer() {
        let (tx, _gen, written, handle) = spawn_reply_worker();
        tx.send(PtyEvent::Bytes(b"\x1b[?2027$p".to_vec())).unwrap();
        assert_eq!(
            written.recv_timeout(Duration::from_secs(2)).ok(),
            Some(b"\x1b[?2027;1$y".to_vec())
        );
        tx.send(PtyEvent::Closed).unwrap();
        handle.join().unwrap();
    }

    /// A query inside a held synchronized update is answered at once: a child
    /// waiting on the reply before it closes the update would otherwise stall
    /// until the timeout.
    #[test]
    fn a_query_inside_an_open_update_is_answered_while_output_is_held() {
        let (tx, gen_ctr, written, handle) = spawn_reply_worker();
        tx.send(PtyEvent::Bytes(b"\x1b[?2026h\x1b[6n".to_vec()))
            .unwrap();
        assert_eq!(
            written.recv_timeout(Duration::from_secs(2)).ok(),
            Some(b"\x1b[1;1R".to_vec())
        );
        tx.send(PtyEvent::Closed).unwrap();
        handle.join().unwrap();
        assert_eq!(gen_ctr.load(Ordering::Acquire), 0, "output stayed held");
    }

    /// A natural EOF (stop unset) fires exactly one final wake, so the loop
    /// runs `drain_output`, sees `closed`, and renders `exited` within one
    /// wakeup once the poll floor is gone.
    #[test]
    fn natural_eof_fires_one_final_wake() {
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, _gen, _pending, count, handle) = spawn_worker(&stop);
        tx.send(PtyEvent::Closed).unwrap();
        let _ = handle.join(); // worker returns on Closed
        assert_eq!(
            count.load(Ordering::Acquire),
            1,
            "natural EOF must fire exactly one final wake"
        );
    }

    /// A deliberate stop (close / demote / restart sets `stop` before the
    /// Closed lands) suppresses the final wake — it must NOT target a pane
    /// the app just removed.
    #[test]
    fn deliberate_stop_suppresses_final_wake() {
        let stop = Arc::new(AtomicBool::new(true));
        let (tx, _gen, _pending, count, handle) = spawn_worker(&stop);
        // `stop` is preset, so the worker returns at its loop-top check —
        // possibly before this send, dropping `rx`. That's the behaviour under
        // test (no wake fires either way), so the send is best-effort: a
        // `SendError` from the already-exited worker is not a failure.
        let _ = tx.send(PtyEvent::Closed);
        let _ = handle.join();
        assert_eq!(
            count.load(Ordering::Acquire),
            0,
            "deliberate stop must suppress the close wake"
        );
    }

    /// The wake closure is caller-supplied; if it ever panics the worker
    /// thread unwinds. The byte receiver must STILL come home via the
    /// `RxReturn` guard — otherwise `take_host` hands back a receiver-less
    /// host (silent dead task) and a later `adopt` panics on the missing rx.
    #[test]
    fn rx_returns_home_even_when_wake_closure_panics() {
        let (tx, rx) = std::sync::mpsc::channel::<PtyEvent>();
        let (home_tx, home_rx) = std::sync::mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let parser = Arc::new(Mutex::new(<PaneEngine as EngineT>::new(24, 80, 100)));
        let gen_ctr = Arc::new(AtomicU64::new(0));
        let wake = Wake {
            pending: Arc::new(AtomicBool::new(false)),
            fire: Arc::new(|| panic!("wake closure blew up")),
        };
        let guard = RxReturn {
            rx: Some(rx),
            home: home_tx,
        };
        let handle = std::thread::spawn(move || {
            parser_worker(guard, stop, parser, gen_ctr, wake, quiet(SYNC_TIMEOUT));
        });
        // First Bytes chunk parses, then fires the 0→1 wake edge → panic.
        tx.send(PtyEvent::Bytes(b"x".to_vec())).unwrap();
        assert!(
            handle.join().is_err(),
            "the panicking wake closure should unwind the worker"
        );
        // Despite the unwind, the guard shipped the receiver home.
        assert!(
            home_rx.recv_timeout(Duration::from_secs(2)).is_ok(),
            "byte receiver must survive a worker panic"
        );
    }
}

#[cfg(test)]
mod app_cursor_tests {
    //! DECCKM through the real output path: the child's `ESC[?1h` arrives as pty
    //! bytes on the reader channel, the parser worker parses it, and the mode the
    //! encoder is handed is the one the worker recorded. `Pane::send_key` reads it
    //! through `Pane::application_cursor` — the same `screen()` accessor asserted
    //! here (a pty spawn in a unit test is what `pty_host`'s own tests document as
    //! flaky, so the worker is the deepest deterministic seam).
    use super::super::{PtyEvent, RxReturn, SYNC_TIMEOUT, Wake, parser_worker};
    use super::quiet;
    #[allow(unused_imports)]
    use crate::pane::PaneEngine;
    #[allow(unused_imports)]
    use crate::pane::engine::{Engine as EngineT, TerminalScreen as _};
    use crate::pane::input::encode_key;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    #[test]
    fn a_childs_decckm_output_reaches_the_key_encoder() {
        let (tx, rx) = std::sync::mpsc::channel::<PtyEvent>();
        let parser = Arc::new(Mutex::new(<PaneEngine as EngineT>::new(24, 80, 100)));
        let stop = Arc::new(AtomicBool::new(false));
        let (rx_home_tx, _rx_home_rx) = std::sync::mpsc::channel();
        let worker = {
            let parser = Arc::clone(&parser);
            let stop = Arc::clone(&stop);
            let guard = RxReturn {
                rx: Some(rx),
                home: rx_home_tx,
            };
            let wake = Wake {
                pending: Arc::new(AtomicBool::new(false)),
                fire: Arc::new(|| {}),
            };
            std::thread::spawn(move || {
                parser_worker(
                    guard,
                    stop,
                    parser,
                    Arc::new(AtomicU64::new(0)),
                    wake,
                    quiet(SYNC_TIMEOUT),
                );
            })
        };

        let app_cursor = || {
            parser
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .screen()
                .application_cursor()
        };
        let up = |app_cursor| {
            encode_key(
                KeyEvent::new(KeyCode::Up, KeyModifiers::empty()),
                app_cursor,
            )
        };
        let settle = |label: &str, want: bool| {
            let deadline = Instant::now() + Duration::from_secs(2);
            while Instant::now() < deadline {
                if app_cursor() == want {
                    return;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            panic!("timed out waiting for {label}");
        };

        assert_eq!(
            up(app_cursor()),
            b"\x1b[A",
            "before the child says anything"
        );

        tx.send(PtyEvent::Bytes(b"\x1b[?1h".to_vec()))
            .expect("worker alive");
        settle("the worker to record DECCKM", true);
        assert_eq!(up(app_cursor()), b"\x1bOA", "child asked for SS3 arrows");

        tx.send(PtyEvent::Bytes(b"\x1b[?1l".to_vec()))
            .expect("worker alive");
        settle("the worker to record the DECCKM reset", false);
        assert_eq!(up(app_cursor()), b"\x1b[A", "child went back to normal");

        stop.store(true, Ordering::Release);
        drop(tx);
        let _ = worker.join();
    }
}

#[cfg(test)]
mod recovery_tests {
    use super::super::rebuild_parser_preserving_size;
    #[allow(unused_imports)]
    use crate::pane::PaneEngine;
    #[allow(unused_imports)]
    use crate::pane::engine::{Engine as EngineT, TerminalScreen as _};

    #[test]
    fn rebuild_preserves_current_size_not_initial() {
        // A pane adopted at 24×80, then resized to 30×100 (via the same
        // `set_size` `Pane::resize` uses). A panic-recovery rebuild must land at
        // the CURRENT size, not the adopt-time 24×80 — otherwise the coalescer
        // (`== last_size` early-return) never corrects it.
        let mut p = <PaneEngine as EngineT>::new(24, 80, 100);
        p.screen_mut().set_size(30, 100);
        let current = p.screen().size();
        assert_ne!(
            current,
            (24, 80),
            "set_size should change the reported size"
        );
        rebuild_parser_preserving_size(&mut p);
        assert_eq!(
            p.screen().size(),
            current,
            "rebuild must preserve the current size"
        );
    }
}

/// Who gets kitty-encoded keys (#1176): only the process group that pushed the
/// flags, and its flags go once it does.
#[cfg(test)]
mod kitty_route_tests {
    use super::super::kitty::{KittyRoute, group_alive, kitty_route};
    use crate::fork_lock::Fork;

    const ALIVE: fn(u32) -> bool = |_| true;
    const GONE: fn(u32) -> bool = |_| false;

    #[test]
    fn no_flags_no_kitty_and_no_owner() {
        assert_eq!(
            kitty_route(0, Some(7), Some(7), ALIVE),
            (KittyRoute::Legacy, None)
        );
    }

    #[test]
    fn the_foreground_group_that_pushed_owns_them() {
        assert_eq!(
            kitty_route(1, None, Some(7), ALIVE),
            (KittyRoute::Kitty, Some(7))
        );
        assert_eq!(
            kitty_route(1, Some(7), Some(7), ALIVE),
            (KittyRoute::Kitty, Some(7))
        );
    }

    #[test]
    fn a_stopped_owner_keeps_its_flags_but_the_shell_gets_legacy_keys() {
        assert_eq!(
            kitty_route(1, Some(7), Some(3), ALIVE),
            (KittyRoute::Legacy, Some(7))
        );
    }

    #[test]
    fn a_gone_owners_flags_are_popped() {
        assert_eq!(
            kitty_route(1, Some(7), Some(3), GONE),
            (KittyRoute::EndThenLegacy, None)
        );
    }

    #[test]
    fn with_the_foreground_unknown_the_program_that_asked_is_believed() {
        assert_eq!(kitty_route(1, None, None, GONE), (KittyRoute::Kitty, None));
        assert_eq!(
            kitty_route(1, Some(7), None, GONE),
            (KittyRoute::Kitty, Some(7))
        );
    }

    #[test]
    fn a_group_is_alive_until_its_last_process_is_reaped() {
        use std::os::unix::process::CommandExt;
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .process_group(0)
            .fork_spawn()
            .unwrap();
        let pgid = child.id();
        assert!(group_alive(pgid));
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(!group_alive(pgid));
    }
}

mod kitty_answer_tests {
    use crate::fork_lock::Fork;
    use std::time::Duration;

    use spyc_jar::proto::Msg;

    use crate::pane::engine::{Engine, TerminalScreen};
    use crate::pane::jar::fake::{
        FakeJar, Heard, fake_jar_with, host_from, host_in_fake_jar, host_in_fake_jar_at,
    };

    /// The length of the replay `awaiting` sends: the push and its marker.
    const PUSHED_LEN: u64 = 11;
    use crate::pane::{Pane, PaneEngine, PaneWake};

    fn shown(pane: &mut Pane, needle: &str) {
        let mut waiting = crate::patience::Patience::new(format!("the pane to show {needle:?}"));
        loop {
            pane.drain_output();
            if pane.with_screen(TerminalScreen::contents).contains(needle) {
                return;
            }
            waiting.tick(String::new);
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// #1448: a tab taken back whose jar hasn't said who turned the kitty
    /// keyboard flags on drops the question once the pane has replayed to
    /// where the jar was and finds the flags off there. A program that pushes
    /// them afterwards gets its keys by them at once, rather than the legacy
    /// way until a jar busy for seconds answers. Here the jar never answers.
    #[test]
    fn a_kitty_answer_pending_past_a_replay_with_the_flags_off_is_dropped() {
        let (mut jar, host) = host_in_fake_jar(std::process::id());
        let wake: PaneWake = std::sync::Arc::new(|| {});
        let mut pane = Pane::adopt(host, <PaneEngine as Engine>::new(24, 80, 100), wake);
        let (_jar_busy, answer) = std::sync::mpsc::channel();
        pane.kitty_owner_asked = Some(answer);
        // Nothing to replay, and the flags off: the pane is where the jar was.
        jar.send(&Msg::Output {
            offset: 0,
            bytes: b"replayed ".to_vec(),
        });
        shown(&mut pane, "replayed");
        jar.send(&Msg::Output {
            offset: 9,
            bytes: b"\x1b[>1upushed".to_vec(),
        });
        shown(&mut pane, "pushed");
        assert_ne!(
            pane.kitty_keyboard_flags(),
            0,
            "the program pushed its flags"
        );
        pane.send_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Enter,
            crossterm::event::KeyModifiers::SHIFT,
        ))
        .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&sent(&jar)),
            "\x1b[13;2u",
            "the program that pushed the flags got Shift+Enter the legacy way"
        );
    }

    /// A pane that starts from a snapshot of all its program printed gets no
    /// byte from its jar, and that output counts all the same: the loop reads
    /// the screen for an agent's question. Of a program that printed nothing
    /// there is none to count.
    #[test]
    fn a_take_back_with_nothing_to_replay_counts_only_what_was_printed() {
        for printed in [5, 0] {
            let (jar, host) = fake_jar_with(std::process::id(), printed, |socket| {
                host_from(socket, printed, printed, None)
            });
            let (tx, woken) = std::sync::mpsc::channel();
            let wake: PaneWake = std::sync::Arc::new(move || {
                let _ = tx.send(());
            });
            let engine = <PaneEngine as Engine>::new(24, 80, 100);
            let mut pane = Pane::adopt(host, engine, wake);
            crate::patience::until("the pane wakes the loop", Duration::from_millis(10), || {
                woken.try_recv().is_ok()
            });
            assert!(pane.host.replay_ended(), "premise: woken by its end");
            assert_eq!(pane.drain_output(), printed > 0, "{printed} bytes printed");
            jar.vanish();
        }
    }

    /// The replay's end noted late (#2029): the parser worker shows the
    /// replay's last bytes before it notes that the pane has replayed to
    /// where the jar was, so the pane may look between the two. Held there,
    /// the pane sees the replay with its end not yet noted, the program
    /// pushes its flags past it, and the pane looks again only once the push
    /// is parsed. The answer the replay made moot is dropped all the same,
    /// and Shift+Enter goes by the flags at once. Here the jar never answers.
    #[test]
    fn a_kitty_answer_is_dropped_when_the_replays_end_is_noted_after_the_pane_saw_it() {
        let replay = b"replayed ";
        let (mut jar, host) = host_in_fake_jar_at(std::process::id(), replay.len() as u64);
        let note = host
            .snapshot_sink()
            .expect("a host around a jar has a snapshot sink")
            .hold_replay_note();
        let wake: PaneWake = std::sync::Arc::new(|| {});
        let mut pane = Pane::adopt(host, <PaneEngine as Engine>::new(24, 80, 100), wake);
        let note = Release(note);
        let (_jar_busy, answer) = std::sync::mpsc::channel();
        pane.kitty_owner_asked = Some(answer);
        jar.send(&Msg::Output {
            offset: 0,
            bytes: replay.to_vec(),
        });
        shown(&mut pane, "replayed");
        assert!(
            !pane.host.replay_ended(),
            "premise: the pane saw the replay before its end was noted"
        );
        jar.send(&Msg::Output {
            offset: replay.len() as u64,
            bytes: b"\x1b[>1upushed".to_vec(),
        });
        note.0.go_on();
        crate::patience::until("the push to be parsed", Duration::from_millis(10), || {
            pane.kitty_keyboard_flags() != 0
        });
        shown(&mut pane, "pushed");
        pane.send_key(shift_enter()).unwrap();
        assert!(
            !pane.kitty_owner_pending(),
            "Shift+Enter was held for the jar's answer, though the replay ended with the flags \
             off: the replay's end noted {}, the flags now {}, {} input held",
            pane.host.replay_ended(),
            pane.kitty_keyboard_flags(),
            pane.held_input.held.len()
        );
        assert_eq!(
            String::from_utf8_lossy(&sent(&jar)),
            "\x1b[13;2u",
            "the program that pushed the flags got Shift+Enter the legacy way"
        );
    }

    /// A held replay note, let go however the test ends: a failure while it
    /// is held fails the test rather than hanging it on the parser worker's
    /// join.
    struct Release(crate::pane::jar::fake::Reading);

    impl Drop for Release {
        fn drop(&mut self) {
            self.0.go_on();
        }
    }

    /// The read order (#2029): the replay is parsed and its end noted between
    /// `take_kitty_answer`'s two reads, the replay's end and the flags. The
    /// replay pushed the flags, so the jar's answer is still needed. Read
    /// flags first, the look would find them off and the end noted, and drop
    /// it.
    #[test]
    fn a_replay_parsed_between_the_two_reads_keeps_the_answer() {
        let agent = own_group();
        let pushed: &'static [u8] = b"\x1b[>1upushed";
        let (mut jar, host) = host_in_fake_jar_at(std::process::id(), PUSHED_LEN);
        let sink = host
            .snapshot_sink()
            .expect("a host around a jar has a snapshot sink");
        let wake: PaneWake = std::sync::Arc::new(|| {});
        let mut pane = Pane::adopt(host, <PaneEngine as Engine>::new(24, 80, 100), wake);
        let (answer_tx, answer) = std::sync::mpsc::channel();
        pane.kitty_owner_asked = Some(answer);
        jar.send(&Msg::Foreground { pgid: agent });
        crate::patience::until("the jar's foreground", Duration::from_millis(10), || {
            pane.foreground_pgrp() == Some(agent)
        });
        assert!(!pane.host.replay_ended(), "premise: no replay parsed yet");
        assert_eq!(
            pane.kitty_keyboard_flags(),
            0,
            "premise: the flags off before the replay"
        );
        assert!(
            !pane.gets_esc_for_ctrl_bracket(),
            "a key waits for the jar's answer, and may then go by the kitty protocol"
        );
        let (back_tx, back) = std::sync::mpsc::channel();
        let hold: Box<dyn FnOnce()> = Box::new(move || {
            let mut jar = jar;
            jar.send(&Msg::Output {
                offset: 0,
                bytes: pushed.to_vec(),
            });
            crate::patience::until("the replay's end noted", Duration::from_millis(10), || {
                sink.replay_ended()
            });
            back_tx.send(jar).expect("the test holds the receiver");
        });
        crate::pane::kitty::BETWEEN_READS.with(|h| *h.borrow_mut() = Some(hold));
        pane.drain_output();
        let jar = back.try_recv().expect("the hold point ran inside the look");
        assert!(
            pane.kitty_answer_pending(),
            "the jar's answer was dropped though the replay ended with the flags on: \
             end noted {}, ended with the flags off {}, the flags now {}",
            pane.host.replay_ended(),
            pane.host.replay_ended_with_flags_off(),
            pane.kitty_keyboard_flags()
        );
        pane.send_key(shift_enter()).unwrap();
        answer_tx.send(Some(agent)).unwrap();
        pane.drain_output();
        assert_eq!(
            String::from_utf8_lossy(&sent(&jar)),
            "\x1b[13;2u",
            "the agent that pushed the flags got Shift+Enter the legacy way"
        );
    }

    /// #1833's case with the end noted late (#2029): the replay
    /// pushes the flags, the pane looks while the note is held, the program
    /// pops them live, and the end is noted before the pop is parsed, so with
    /// the flags on. The pop still drops the answer, and a key goes at once.
    #[test]
    fn flags_popped_past_a_late_noted_replay_hold_nothing() {
        let pushed = b"\x1b[>1upushed";
        let (mut jar, host) = host_in_fake_jar_at(std::process::id(), PUSHED_LEN);
        let note = host
            .snapshot_sink()
            .expect("a host around a jar has a snapshot sink")
            .hold_replay_note();
        let wake: PaneWake = std::sync::Arc::new(|| {});
        let mut pane = Pane::adopt(host, <PaneEngine as Engine>::new(24, 80, 100), wake);
        let note = Release(note);
        let (_jar_busy, answer) = std::sync::mpsc::channel();
        pane.kitty_owner_asked = Some(answer);
        jar.send(&Msg::Output {
            offset: 0,
            bytes: pushed.to_vec(),
        });
        shown(&mut pane, "pushed");
        assert!(!pane.host.replay_ended(), "premise: the end not yet noted");
        assert!(pane.kitty_owner_pending(), "premise: the answer awaited");
        jar.send(&Msg::Output {
            offset: PUSHED_LEN,
            bytes: b"\x1b[<upopped".to_vec(),
        });
        note.0.go_on();
        shown(&mut pane, "popped");
        assert_eq!(
            pane.kitty_keyboard_flags(),
            0,
            "the program popped its flags"
        );
        assert!(
            pane.host.replay_ended() && !pane.host.replay_ended_with_flags_off(),
            "premise: the end was noted with the flags on"
        );
        pane.send_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('a'),
            crossterm::event::KeyModifiers::NONE,
        ))
        .unwrap();
        assert!(!pane.kitty_owner_pending(), "the key was held past the pop");
        assert_eq!(sent(&jar), b"a", "the key reached the program");
    }

    /// A replay that pushes and pops the flags ends with them off (#2029).
    /// Seen before its end is noted, with a live push after it, the answer is
    /// dropped: the fact is the flags at the end, not whether they were ever
    /// on.
    #[test]
    fn a_replay_that_pushed_and_popped_ends_with_the_flags_off() {
        let replay = b"\x1b[>1u\x1b[<ureplayed ";
        let (mut jar, host) = host_in_fake_jar_at(std::process::id(), replay.len() as u64);
        let note = host
            .snapshot_sink()
            .expect("a host around a jar has a snapshot sink")
            .hold_replay_note();
        let wake: PaneWake = std::sync::Arc::new(|| {});
        let mut pane = Pane::adopt(host, <PaneEngine as Engine>::new(24, 80, 100), wake);
        let note = Release(note);
        let (_jar_busy, answer) = std::sync::mpsc::channel();
        pane.kitty_owner_asked = Some(answer);
        jar.send(&Msg::Output {
            offset: 0,
            bytes: replay.to_vec(),
        });
        shown(&mut pane, "replayed");
        assert!(!pane.host.replay_ended(), "premise: the end not yet noted");
        jar.send(&Msg::Output {
            offset: replay.len() as u64,
            bytes: b"\x1b[>1upushed".to_vec(),
        });
        note.0.go_on();
        crate::patience::until("the push to be parsed", Duration::from_millis(10), || {
            pane.kitty_keyboard_flags() != 0
        });
        shown(&mut pane, "pushed");
        assert!(
            pane.host.replay_ended_with_flags_off(),
            "premise: the end noted with the flags off"
        );
        pane.send_key(shift_enter()).unwrap();
        assert!(
            !pane.kitty_owner_pending(),
            "Shift+Enter held for a moot answer"
        );
        assert_eq!(String::from_utf8_lossy(&sent(&jar)), "\x1b[13;2u");
    }

    /// The loop's look (#2029): once the worker notes the replay's
    /// end it wakes the loop, so a pane that looked before the note looks
    /// again and drops the moot answer without new output or a key.
    #[test]
    fn the_replays_end_wakes_the_loop() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        let replay = b"replayed ";
        let (mut jar, host) = host_in_fake_jar_at(std::process::id(), replay.len() as u64);
        let sink = host
            .snapshot_sink()
            .expect("a host around a jar has a snapshot sink");
        let note = sink.hold_replay_note();
        let wakes = std::sync::Arc::new(AtomicUsize::new(0));
        let woke_after_end = std::sync::Arc::new(AtomicBool::new(false));
        let wake: PaneWake = {
            let (wakes, woke_after_end, sink) = (
                std::sync::Arc::clone(&wakes),
                std::sync::Arc::clone(&woke_after_end),
                sink,
            );
            std::sync::Arc::new(move || {
                wakes.fetch_add(1, Ordering::SeqCst);
                if sink.replay_ended() {
                    woke_after_end.store(true, Ordering::SeqCst);
                }
            })
        };
        let mut pane = Pane::adopt(host, <PaneEngine as Engine>::new(24, 80, 100), wake);
        let note = Release(note);
        let (_jar_busy, answer) = std::sync::mpsc::channel();
        pane.kitty_owner_asked = Some(answer);
        jar.send(&Msg::Output {
            offset: 0,
            bytes: replay.to_vec(),
        });
        crate::patience::until("the replay's wake", Duration::from_millis(10), || {
            wakes.load(Ordering::SeqCst) >= 1
        });
        pane.clear_wake();
        shown(&mut pane, "replayed");
        assert!(!pane.host.replay_ended(), "premise: the end not yet noted");
        assert!(pane.kitty_owner_pending(), "premise: the answer awaited");
        note.0.go_on();
        crate::patience::until(
            "a wake after the replay's end was noted",
            Duration::from_millis(10),
            || woke_after_end.load(Ordering::SeqCst),
        );
        pane.drain_output();
        assert!(
            !pane.kitty_answer_pending(),
            "the moot answer kept after the woken look"
        );
    }

    /// A program's tab moved to a task and back: the snapshots its second pane
    /// takes count what the first and the task read, so each is stored at the
    /// jar's offset of the last byte it reflects.
    #[test]
    fn a_pane_made_of_a_task_stores_its_snapshots_at_the_jars_offset() {
        const READ: [&[u8]; 3] = [b"one", b"second", b"third"];
        let (mut jar, host) = host_in_fake_jar_at(std::process::id(), 0);
        let mut offset = 0;
        let mut prints = |jar: &mut FakeJar, bytes: &[u8]| {
            jar.send(&Msg::Output {
                offset,
                bytes: bytes.to_vec(),
            });
            offset += bytes.len() as u64;
        };
        let adopted = |host| {
            let wake: PaneWake = std::sync::Arc::new(|| {});
            Pane::adopt(host, <PaneEngine as Engine>::new(24, 80, 100), wake)
        };
        let mut first = adopted(host);
        prints(&mut jar, READ[0]);
        shown(&mut first, "one");
        let mut task = first.take_host();
        prints(&mut jar, READ[1]);
        let mut read = Vec::new();
        crate::patience::until("the task to read", Duration::from_millis(10), || {
            task.drain(|bytes| read.extend_from_slice(bytes));
            read == READ[1]
        });
        let mut second = adopted(task);
        prints(&mut jar, READ[2]);
        shown(&mut second, "third");
        loop {
            match jar.heard_for("the second pane's snapshot") {
                Heard::Frame(Msg::StoreSnapshot(kept)) if kept.offset == 3 => {}
                Heard::Frame(Msg::StoreSnapshot(kept)) => {
                    assert_eq!(kept.offset, 14, "not where the jar is");
                    break;
                }
                Heard::Frame(_) => {}
                Heard::Closed => panic!("the connection closed before a snapshot"),
            }
        }
    }

    /// This process's group: one alive for as long as the test runs.
    fn own_group() -> u32 {
        u32::try_from(rustix::process::getpgrp().as_raw_nonzero().get()).unwrap()
    }

    /// A pane adopted from a fake jar that names `fg` as the group in front,
    /// whose program pushed the kitty keyboard flags, waiting on its jar's
    /// answer to who did: the answer's sender, which the test holds.
    fn awaiting(fg: u32) -> (FakeJar, Pane, std::sync::mpsc::Sender<Option<u32>>) {
        // The push is the replay: the jar's head is just past it.
        let pushed = b"\x1b[>1upushed";
        assert_eq!(pushed.len() as u64, PUSHED_LEN);
        let (mut jar, host) = host_in_fake_jar_at(std::process::id(), PUSHED_LEN);
        let wake: PaneWake = std::sync::Arc::new(|| {});
        let mut pane = Pane::adopt(host, <PaneEngine as Engine>::new(24, 80, 100), wake);
        let (tx, answer) = std::sync::mpsc::channel();
        pane.kitty_owner_asked = Some(answer);
        jar.send(&Msg::Foreground { pgid: fg });
        jar.send(&Msg::Output {
            offset: 0,
            bytes: pushed.to_vec(),
        });
        shown(&mut pane, "pushed");
        crate::patience::until("the jar's foreground", Duration::from_millis(10), || {
            pane.foreground_pgrp() == Some(fg)
        });
        (jar, pane, tx)
    }

    /// The bytes the jar is sent next, waited for through [`crate::patience`]:
    /// only the input or the connection's close decides.
    fn sent(jar: &FakeJar) -> Vec<u8> {
        loop {
            match jar.heard_for("an Input frame, what the program is sent") {
                Heard::Frame(Msg::Input { bytes }) => return bytes,
                Heard::Frame(_) => {}
                Heard::Closed => panic!("the owner's connection closed before it sent any input"),
            }
        }
    }

    fn shift_enter() -> crossterm::event::KeyEvent {
        crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Enter,
            crossterm::event::KeyModifiers::SHIFT,
        )
    }

    /// #1448: what is typed while a tab taken back awaits its jar's answer is
    /// held, and sent once the answer lands, each key encoded by it.
    /// Shift+Enter typed in that window reaches the agent in front that
    /// pushed the flags as `CSI 13;2u`, not as a plain Enter that would
    /// submit its prompt.
    #[test]
    fn shift_enter_typed_while_the_answer_is_awaited_reaches_the_agent_by_its_flags() {
        let agent = own_group();
        let (jar, mut pane, answer) = awaiting(agent);
        pane.send_key(shift_enter()).unwrap();
        answer.send(Some(agent)).unwrap();
        pane.drain_output();
        assert_eq!(
            String::from_utf8_lossy(&sent(&jar)),
            "\x1b[13;2u",
            "Shift+Enter typed while the answer was awaited went the legacy way"
        );
    }

    /// The same Shift+Enter, held while the answer is awaited, reaches a shell
    /// in front the legacy way once the answer names a group that has gone (a
    /// job that left the flags on).
    #[test]
    fn shift_enter_held_for_the_answer_reaches_a_shell_the_legacy_way() {
        let shell = own_group();
        let mut gone = std::process::Command::new("true").fork_spawn().unwrap();
        let job = gone.id();
        gone.wait().unwrap();
        let (jar, mut pane, answer) = awaiting(shell);
        pane.send_key(shift_enter()).unwrap();
        answer.send(Some(job)).unwrap();
        pane.drain_output();
        assert_eq!(
            sent(&jar),
            crate::pane::input::encode_key(shift_enter(), false),
            "the shell in front was sent a kitty-encoded key"
        );
    }

    /// A program that turns the flags off after the replay, before its jar
    /// answers, strands nothing: with the flags off, what is typed goes the
    /// legacy way at once, whatever the answer will say. Here it never comes.
    #[test]
    fn input_is_not_held_once_the_flags_go_off_past_the_replay() {
        let (mut jar, mut pane, _answer) = awaiting(own_group());
        jar.send(&Msg::Output {
            offset: PUSHED_LEN,
            bytes: b"\x1b[<upopped".to_vec(),
        });
        shown(&mut pane, "popped");
        assert_eq!(
            pane.kitty_keyboard_flags(),
            0,
            "the program popped its flags"
        );
        pane.send_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('a'),
            crossterm::event::KeyModifiers::NONE,
        ))
        .unwrap();
        pane.drain_output();
        assert_eq!(sent(&jar), b"a", "the key reached the program");
    }

    /// A confirmed file-pipe sent while the answer is awaited keeps its place
    /// among what was typed before it.
    #[test]
    fn a_confirmed_pipe_keeps_its_place_among_held_input() {
        let agent = own_group();
        let (jar, mut pane, answer) = awaiting(agent);
        pane.send_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('x'),
            crossterm::event::KeyModifiers::NONE,
        ))
        .unwrap();
        pane.send_confirmed_pipe(b"PIPE".to_vec()).unwrap();
        answer.send(Some(agent)).unwrap();
        pane.drain_output();
        let order = [sent(&jar), sent(&jar)];
        assert_eq!(
            order.map(|b| String::from_utf8_lossy(&b).into_owned()),
            ["x", "PIPE"],
            "the pipe went ahead of what was typed before it"
        );
    }

    /// A tab taken back again while it holds input for its jar's answer hands
    /// it on, through the stand-in, to the pane taken back, ahead of what
    /// that pane holds, and the stand-in sends none of it.
    #[test]
    fn input_held_when_a_tab_is_taken_back_again_reaches_the_next_pane_first() {
        let agent = own_group();
        let key = |c| {
            crossterm::event::KeyEvent::new(
                crossterm::event::KeyCode::Char(c),
                crossterm::event::KeyModifiers::NONE,
            )
        };
        let (_first_jar, mut first, _never) = awaiting(agent);
        first.send_key(key('a')).unwrap();
        let wake: PaneWake = std::sync::Arc::new(|| {});
        let mut stand_in = Pane::standing_in(
            crate::pane::jar::starting_watched("taking it back", None, (24, 80)).0,
            true,
            (24, 80),
            wake,
        )
        .unwrap();
        stand_in.carry_held_input(first.take_held_input());
        stand_in.drain_output();
        let (jar, mut next, answer) = awaiting(agent);
        next.send_key(key('b')).unwrap();
        next.carry_held_input(stand_in.take_held_input());
        answer.send(Some(agent)).unwrap();
        next.drain_output();
        // The two may go in one frame (#2349).
        let mut keys = sent(&jar);
        while keys.len() < 2 {
            keys.extend(sent(&jar));
        }
        assert_eq!(
            keys, b"ab",
            "what the first pane held reached the next one first"
        );
    }
}

/// The pane's parser, for a test that holds it as a parser thread that has
/// fallen behind does: what the pane was handed waits, unparsed, while it is
/// held (#2020).
impl super::Pane {
    pub(crate) fn parser_for_test(&self) -> std::sync::Arc<std::sync::Mutex<super::PaneEngine>> {
        std::sync::Arc::clone(&self.parser)
    }
}

/// A program that hears of a size may draw for it at once, and only once: its
/// screen has that size before any of it is read.
#[cfg(test)]
mod size_tests {
    use super::super::{Pane, PaneEngine, PaneWake};
    use portable_pty::{MasterPty, PtySize};
    use std::io::{Read, Write};
    use std::path::PathBuf;
    use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
    use std::sync::{Arc, Mutex};

    /// A terminal that notes, as its program is told a size, whether the
    /// program's output could be read onto a screen of another one.
    struct Told {
        parser: Arc<Mutex<PaneEngine>>,
        early: Arc<Mutex<Vec<(u16, u16)>>>,
        /// A reader told of each telling, and heard from once it is after the
        /// screen.
        reader: Option<(SyncSender<()>, Receiver<()>)>,
    }

    impl MasterPty for Told {
        fn resize(&self, size: PtySize) -> anyhow::Result<()> {
            if let Ok(engine) = self.parser.try_lock() {
                use crate::pane::engine::{Engine as _, TerminalScreen as _};
                let has = engine.screen().size();
                if has != (size.rows, size.cols) {
                    self.early.lock().unwrap().push(has);
                }
            }
            if let Some((telling, after_it)) = &self.reader {
                telling.send(())?;
                after_it.recv()?;
            }
            Ok(())
        }
        fn get_size(&self) -> anyhow::Result<PtySize> {
            Ok(PtySize::default())
        }
        fn try_clone_reader(&self) -> anyhow::Result<Box<dyn Read + Send>> {
            Ok(Box::new(std::io::empty()))
        }
        fn take_writer(&self) -> anyhow::Result<Box<dyn Write + Send>> {
            Ok(Box::new(std::io::sink()))
        }
        fn process_group_leader(&self) -> Option<libc::pid_t> {
            None
        }
        fn as_raw_fd(&self) -> Option<std::os::fd::RawFd> {
            None
        }
        fn tty_name(&self) -> Option<PathBuf> {
            None
        }
    }

    fn pane() -> Pane {
        let wake: PaneWake = Arc::new(|| {});
        let stand_in = crate::pane::jar::starting_watched("a screen", None, (24, 80)).0;
        Pane::standing_in(stand_in, true, (24, 80), wake).unwrap()
    }

    #[test]
    fn a_program_is_told_a_size_only_once_its_screen_will_have_it() {
        let mut pane = pane();
        let early = Arc::default();
        pane.host.master = Box::new(Told {
            parser: pane.parser_for_test(),
            early: Arc::clone(&early),
            reader: None,
        });
        for (rows, cols) in [(30, 120), (30, 59)] {
            pane.resize(rows, cols).unwrap();
        }
        assert_eq!(
            *early.lock().unwrap(),
            [],
            "sizes its screen still had as the program was told another"
        );
    }

    /// A reader after the screen from the moment the program is told a size
    /// gets it only at that size.
    #[test]
    fn a_reader_waiting_for_the_screen_gets_it_at_the_size_told() {
        use crate::pane::engine::{Engine as _, TerminalScreen as _};
        let mut pane = pane();
        let (telling, tellings) = sync_channel(0);
        let (after_it, heard) = sync_channel(0);
        let (got, read) = sync_channel(1);
        let parser = pane.parser_for_test();
        let reader = std::thread::spawn(move || {
            for () in tellings {
                after_it.send(()).unwrap();
                // Not `lock`, which sleeps: it would miss a screen let go for
                // a moment.
                let engine = loop {
                    if let Ok(engine) = parser.try_lock() {
                        break engine;
                    }
                    std::hint::spin_loop();
                };
                got.send(engine.screen().size()).unwrap();
            }
        });
        pane.host.master = Box::new(Told {
            parser: pane.parser_for_test(),
            early: Arc::default(),
            reader: Some((telling, heard)),
        });
        // Many: a reader misses a short gap now and then.
        for n in 0..500 {
            let cols = 60 + n % 50;
            pane.resize(30, cols).unwrap();
            assert_eq!(read.recv().unwrap(), (30, cols), "the size it was read at");
        }
        // The pane's end ends the reader's wait for a telling.
        drop(pane);
        reader.join().unwrap();
    }
}
