//! A live remote tab's jar (#2182, slice 3), its host stood in for as
//! `remote_tests` does: what a connection's end says of the far jar, the
//! host's word on a take-back, and a host connected again. Each test names
//! a host of its own, since the hosts spyc has connected are the process's.

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex, PoisonError};

use super::super::place::RemotePlace;
use super::super::test_dir::TestDir;
use super::super::{Lost, Spec, tokens};
use super::tests::{FarHere, a_far_jar, nothing_started_here, places, spec, started};
use super::{Far, Host, Probe, Ready, RemoteJar, set_host};

/// A host whose connection is lost: nothing reaches it.
#[derive(Debug)]
struct Cut;

impl Far for Cut {
    fn start(&self, _binary: &str, _input: &[u8]) -> anyhow::Result<Ready> {
        anyhow::bail!("the connection to the host is lost")
    }

    fn forward(&self, _local: &Path, _socket: &str) -> anyhow::Result<()> {
        anyhow::bail!("the connection to the host is lost")
    }

    fn probe(&self, _binary: &str, _socket: &str) -> anyhow::Result<Probe> {
        anyhow::bail!("the connection to the host is lost")
    }
}

/// A host's connection, lost until it has been made again `fails` times
/// over: then the place it gives is `good`.
struct Reconnects {
    good: RemotePlace,
    fails: usize,
    tries: AtomicUsize,
    now: Mutex<Option<RemotePlace>>,
}

impl Reconnects {
    fn new(good: &RemotePlace, fails: usize) -> Arc<Self> {
        let lost = RemotePlace {
            far: Arc::new(Cut),
            ..good.clone()
        };
        Arc::new(Self {
            now: Mutex::new(Some(lost)),
            good: good.clone(),
            fails,
            tries: AtomicUsize::new(0),
        })
    }
}

impl Host for Reconnects {
    fn place(&self) -> Option<RemotePlace> {
        self.now
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn reconnect(&self) -> anyhow::Result<RemotePlace> {
        let tried = self.tries.fetch_add(1, SeqCst);
        anyhow::ensure!(
            tried >= self.fails,
            "ssh: connect to host: connection refused"
        );
        *self.now.lock().unwrap_or_else(PoisonError::into_inner) = Some(self.good.clone());
        Ok(self.good.clone())
    }
}

/// `at` and its jar, named for the host `name`.
fn on(at: &RemotePlace, name: &str) -> RemotePlace {
    RemotePlace {
        host: name.into(),
        ..at.clone()
    }
}

/// `spec` taking back the live tab of `jar`, through `at` when given,
/// watched by a stand-in.
fn retaking(
    spec: Spec,
    jar: &RemoteJar,
    at: Option<RemotePlace>,
) -> (Spec, super::super::Jarred, super::super::Watch) {
    let (stand_in, watch) = super::super::starting_watched("taking it back", None, (24, 80));
    let mut spec = spec.retaking_far(jar).watched(Some(watch.clone()));
    if let Some(remote) = spec.remote.as_mut() {
        remote.place = at;
    }
    (spec, stand_in, watch)
}

/// A remote tab's connection that ends leaves it `[detached]`, whatever its
/// forward here shows: a forward whose file has gone is no fact about the far
/// jar (SPYC-TRAP `remote-gone-on-evidence`); a local socket whose file has
/// gone still is.
#[test]
fn a_forwards_end_says_nothing_of_the_far_jar() {
    let dir = TestDir::new("lf");
    let far = Arc::new(FarHere::default());
    let (place, at) = places(dir.path(), Arc::clone(&far));
    at.prepare().unwrap();
    let forward = at.forward_of(&at.socket("0123456789abcdef"));
    assert!(
        forward.symlink_metadata().is_err(),
        "premise: no file at the forward"
    );
    assert!(super::is_forward(&forward), "a forward isn't known as one");
    let local = place.socket("0123456789abcdef");
    assert!(
        !super::is_forward(&local),
        "a local jar's socket read as a forward"
    );
}

/// A take-back of a live remote tab whose host says its jar has gone (`free`)
/// ends the tab `[jar lost]`, starts nothing there or here, and forgets the
/// jar's token: the host's word, and only it, lets the token go.
#[test]
fn a_retake_the_host_says_is_free_ends_the_tab_and_forgets_its_token() {
    let dir = TestDir::new("lg");
    let far = Arc::new(FarHere::default());
    *far.probes.lock().unwrap() = vec![Probe::Held, Probe::Free];
    let (place, at) = places(dir.path(), Arc::clone(&far));
    let at = on(&at, "freebox");
    let gone = RemoteJar {
        host: "freebox".into(),
        socket: at.socket("0123456789abcdef"),
        instance: "00000000000000a1".into(),
    };
    let forward = at.forward_of(&gone.socket);
    tokens::save(&place, &forward, b"0123456789abcdef0123").unwrap();
    let (spec, _stand_in, _watch) = retaking(spec(place.clone(), None, None), &gone, Some(at));
    let mut jarred = started(&spec, "echo STARTED-AFRESH; exec cat", dir.path()).unwrap();
    assert_eq!(far.probed.load(SeqCst), 2, "held wasn't asked again");
    assert_eq!(
        far.starts.load(SeqCst),
        0,
        "a retake started its tab afresh on the host"
    );
    assert!(jarred.signals.is_none(), "the tab was given a jar");
    let label = jarred
        .child
        .try_wait()
        .unwrap()
        .and_then(|s| s.signal().map(str::to_string));
    assert_eq!(label.as_deref(), Some(Lost::Gone.label()), "the tab's end");
    assert!(
        tokens::load(&place, &forward).is_none(),
        "the gone jar's token stayed"
    );
    nothing_started_here(&place);
}

/// A live remote tab whose host's connection is lost is taken back once spyc
/// has connected to the host again, after a refused try: the same jar, by its
/// token and instance, its program untouched and nothing started; its
/// stand-in read `[reconnecting to <host>]` meanwhile.
#[test]
fn a_tab_whose_hosts_connection_is_lost_is_taken_back_once_it_is_made_again() {
    let dir = TestDir::new("lr");
    let far = Arc::new(FarHere::default());
    let (place, at) = places(dir.path(), Arc::clone(&far));
    let at = on(&at, "relinkbox");
    let mut jar = a_far_jar(&place, &at, "echo FAR-RUNS; exec cat");
    jar.host = "relinkbox".into();
    let host = Reconnects::new(&at, 1);
    set_host("relinkbox", Arc::clone(&host) as Arc<dyn Host>);
    let (spec, _stand_in, watch) = retaking(spec(place.clone(), None, None), &jar, None);
    let jarred = started(&spec, "echo STARTED-HERE", dir.path()).unwrap();
    assert!(jarred.adoption.is_some(), "the tab wasn't taken back");
    assert!(jarred.signals.is_some(), "the tab was left detached");
    assert_eq!(jarred.remote.as_ref(), Some(&jar), "the tab's record");
    assert_eq!(jarred.process, None, "a far jar named as a process here");
    assert_eq!(
        host.tries.load(SeqCst),
        2,
        "the host wasn't asked again after a refusal"
    );
    assert_eq!(
        far.starts.load(SeqCst),
        1,
        "a jar was started beside the one taken back"
    );
    assert_eq!(
        watch.reconnecting_to().as_deref(),
        Some("relinkbox"),
        "the stand-in didn't say it connects to the host again"
    );
    nothing_started_here(&place);
}

/// With no way to connect to the host again (slice 1 registers none), a tab
/// whose host can't be reached is left detached, keeping its record and its
/// token: no clock and no end concludes the far jar gone.
#[test]
fn a_host_spyc_cant_connect_to_again_leaves_the_tab_detached() {
    let dir = TestDir::new("ln");
    let far = Arc::new(FarHere::default());
    let (place, at) = places(dir.path(), Arc::clone(&far));
    let lost = RemotePlace {
        far: Arc::new(Cut),
        ..on(&at, "nohostbox")
    };
    let jar = RemoteJar {
        host: "nohostbox".into(),
        socket: lost.socket("0123456789abcdef"),
        instance: "00000000000000a2".into(),
    };
    let forward = lost.forward_of(&jar.socket);
    tokens::save(&place, &forward, b"0123456789abcdef0123").unwrap();
    let (spec, _stand_in, _watch) = retaking(spec(place.clone(), None, None), &jar, Some(lost));
    let jarred = started(&spec, "true", dir.path()).unwrap();
    assert!(jarred.signals.is_none(), "the tab was given a jar");
    assert_eq!(jarred.remote.as_ref(), Some(&jar), "the record was lost");
    assert!(tokens::load(&place, &forward).is_some(), "the token went");
    assert_eq!(far.starts.load(SeqCst), 0, "a jar was started");
    nothing_started_here(&place);
}

/// A far jar's owner is judged by its own word alone: the pid a jar gives
/// for an owner over a forward is the far sshd's, which names no spyc here,
/// not even this one.
#[test]
fn a_far_jars_owner_is_never_judged_by_its_pid() {
    use super::super::take::{Holder, holder_far_by};
    let pid = Some(std::process::id());
    assert_eq!(
        holder_far_by(None, pid),
        Holder::Unnamed,
        "a far sshd's pid read as a spyc's"
    );
    assert_eq!(holder_far_by(None, Some(1)), Holder::Unnamed);
}

/// Ruling 66: a far path beyond ASCII passes as one word, as slice 1's
/// `remote::word` passes it; a control character (C1 included), `%` and
/// what a shell reads as syntax don't.
#[test]
fn a_far_word_passes_beyond_ascii_and_refuses_controls_and_syntax() {
    assert_eq!(
        super::word("/home/josé/.local").unwrap(),
        "/home/josé/.local"
    );
    for bad in [
        "",
        "/a b",
        "/a\\b",
        "/a`b",
        "/a|b",
        "/a%b",
        "/a$b",
        "/a\u{85}b",
        "/a\nb",
    ] {
        let e = super::word(bad).expect_err(bad);
        assert!(
            format!("{e:#}").contains("won't put in a command"),
            "{bad:?}: {e:#}"
        );
    }
}
