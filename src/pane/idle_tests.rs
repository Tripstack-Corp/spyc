//! #2610: a quiet tab's parser worker waits for output alone. It woke 20
//! times a second to look for its stop and for a snapshot that might be due.

use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use super::engine::Engine as _;
use super::jar::fake::host_in_fake_jar;
use super::{
    PaneEngine, PtyEvent, RxReturn, SYNC_TIMEOUT, Waits, Wake, WorkerOpts, jar, parser_worker,
};
use spyc_jar::proto::Msg;

/// A worker fed by the sender returned, with the waits it makes.
fn worker(
    snapshots: Option<jar::Snapshotter>,
) -> (
    mpsc::Sender<PtyEvent>,
    Waits,
    std::thread::JoinHandle<()>,
) {
    let (tx, rx) = mpsc::channel();
    let waits = Waits::default();
    let opts = WorkerOpts {
        debug_dump: false,
        sync_timeout: SYNC_TIMEOUT,
        replies: None,
        snapshots,
        program: None,
        waits: Arc::clone(&waits),
    };
    let guard = RxReturn {
        rx: Some(rx),
        home: mpsc::channel().0,
    };
    let wake = Wake {
        pending: Arc::new(AtomicBool::new(false)),
        fire: Arc::new(|| {}),
    };
    let handle = std::thread::spawn(move || {
        parser_worker(
            guard,
            Arc::new(AtomicBool::new(false)),
            Arc::new(Mutex::new(PaneEngine::new(24, 80, 100))),
            Arc::new(AtomicU64::new(0)),
            wake,
            opts,
        );
    });
    (tx, waits, handle)
}

/// Three events, three waits, and none of them a clock can end.
#[test]
fn a_quiet_tabs_worker_wakes_for_output_alone() {
    let (tx, waits, handle) = worker(None);
    for text in [b"a", b"b"] {
        tx.send(PtyEvent::Bytes(text.to_vec())).unwrap();
    }
    tx.send(PtyEvent::Closed).unwrap();
    handle.join().unwrap();
    assert_eq!(*waits.lock().unwrap(), [None, None, None]);
}

/// A jarred tab's worker has a snapshot to take once its output is quiet, and
/// with that stored it too waits for output alone.
#[test]
fn a_jarred_tabs_worker_wakes_for_output_alone_once_its_snapshot_is_stored() {
    let (jar, host) = host_in_fake_jar(std::process::id());
    let snapshots = jar::Snapshotter::new(host.snapshot_sink().unwrap());
    let (tx, waits, handle) = worker(Some(snapshots));
    tx.send(PtyEvent::Bytes(b"hello".to_vec())).unwrap();
    for _form in ["binary", "portable"] {
        let next = jar.next();
        assert!(matches!(next, Msg::StoreSnapshot(_)), "{next:?}");
    }
    // Both forms are sent before the next wait, the one this ends.
    tx.send(PtyEvent::Closed).unwrap();
    handle.join().unwrap();
    let last: Option<Duration> = *waits.lock().unwrap().last().unwrap();
    assert_eq!(last, None, "a wait with nothing to do that a clock ends");
}
