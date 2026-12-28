//! The tries at a host no `ssh` is run for: their pace, who makes each, and who
//! hears how it went.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::*;
use crate::patience::until;

/// A time to count from: when a host was connected.
fn a_time() -> Instant {
    let hosts = Hosts::default();
    hosts.away.connected("far");
    let made = hosts.away.lock().hosts["far"].made;
    made.expect("connected")
}

fn down() -> Failure {
    Failure::CantConnect("connect to host: Connection refused".into())
}

fn asks() -> Failure {
    Failure::CantConnect("me@build: Permission denied (publickey,password).".into())
}

/// Each pause is twice the last, up to the longest, and a host that is
/// connected only for a moment starts none of it over.
#[test]
fn each_pause_is_twice_the_last_up_to_the_longest() {
    let (mut host, mut told) = (Host::new(), 0);
    let mut now = a_time();
    let mut pauses = Vec::new();
    for _ in 0..8 {
        assert_eq!(host.turn(now, &mut told), Turn::Tries);
        host.tried(now, Some(down()), &mut told);
        let Turn::Waits(Some(next)) = host.turn(now, &mut told) else {
            panic!("no pause after a try");
        };
        pauses.push(next.duration_since(now).as_secs());
        now = next;
    }
    assert_eq!(pauses, [1, 2, 4, 8, 16, 30, 30, 30]);

    (host.failed, host.made) = (None, Some(now));
    host.paused(now);
    let soon = now + Duration::from_secs(5);
    assert_eq!(host.turn(soon, &mut told), Turn::Waits(Some(now + MOST)));
    let (mut lasted, made) = (host, now);
    assert_eq!(lasted.turn(made + MOST, &mut told), Turn::Tries);
    lasted.tried(made + MOST, Some(down()), &mut told);
    let then = made + MOST + FIRST;
    assert_eq!(lasted.turn(made + MOST, &mut told), Turn::Waits(Some(then)));
}

/// While one tries, the others wait, and each hears once how it went.
#[test]
fn one_tries_and_each_hears_of_it_once() {
    let (mut host, now) = (Host::new(), a_time());
    let (mut one, mut other, mut late) = (0, 0, 0);
    assert_eq!(host.turn(now, &mut one), Turn::Tries);
    assert_eq!(host.turn(now, &mut other), Turn::Waits(None));
    host.tried(now, Some(down()), &mut one);
    assert_eq!(host.turn(now, &mut other), Turn::Failed(down()));
    assert_eq!(host.turn(now, &mut late), Turn::Failed(down()));
    for told in [&mut one, &mut other, &mut late] {
        assert_eq!(host.turn(now, told), Turn::Waits(Some(now + FIRST)));
    }
}

/// Where `ssh` would ask, no time brings another try: only the user does, one
/// asked for during the failed try too.
#[test]
fn a_host_that_would_ask_is_tried_again_only_when_the_user_says() {
    let (mut host, now, mut told) = (Host::new(), a_time(), 0);
    let later = now + MOST * 100;
    assert_eq!(host.turn(now, &mut told), Turn::Tries);
    host.tried(now, Some(asks()), &mut told);
    assert_eq!(host.turn(later, &mut told), Turn::Waits(None));
    assert_eq!(host.turn(later, &mut 0), Turn::Failed(asks()));
    host.start_over();
    assert_eq!(host.turn(now, &mut told), Turn::Tries);
    host.hurried = true;
    host.tried(now, Some(asks()), &mut told);
    assert_eq!(host.turn(now, &mut told), Turn::Tries);
}

/// A wait for a host ends as its tab closes, whatever the host does.
#[test]
fn a_wait_ends_as_its_tab_closes() {
    let hosts = Arc::new(Hosts::default());
    hosts
        .away
        .change("far", |host| host.tried(a_time(), Some(asks()), &mut 0));
    assert!(hosts.waits_for_user("far"));
    hosts.away.change("far", Host::start_over);
    assert!(hosts.waits_for_user("far"), "a try under way settles it");
    hosts.away.change("far", |host| host.failed = Some(asks()));
    let open = Arc::new(AtomicBool::new(true));
    let waits = {
        let (hosts, open) = (Arc::clone(&hosts), Arc::clone(&open));
        std::thread::spawn(move || {
            let wanted = || open.load(Ordering::SeqCst);
            hosts.reach_again("far", &mut 1, wanted).is_none()
        })
    };
    open.store(false, Ordering::SeqCst);
    hosts.look_again();
    until("the wait to end", Duration::from_millis(5), || {
        waits.is_finished()
    });
    assert!(waits.join().expect("the wait"), "it tried the host");
}

/// What `ssh` says when it would ask, and what it says of a host that is away.
#[test]
fn only_what_the_user_can_answer_stops_the_tries() {
    for said in [
        "me@build: Permission denied (publickey).",
        "me@build: Permission denied (publickey,password,keyboard-interactive).",
        "Host key verification failed.",
        "Received disconnect from 10.0.0.2 port 22:2: Too many authentication failures",
        "no answer within 60 s; ssh last said: To log in, visit https://login.example/a/1",
    ] {
        let failure = Failure::CantConnect(said.into());
        assert!(failure.would_ask(), "{said}");
    }
    for said in [
        "ssh: connect to host build port 22: Connection refused",
        "ssh: Could not resolve hostname build: nodename nor servname provided",
        "Connection closed by 10.0.0.2 port 22",
        "no answer within 60 s",
        "no answer within 60 s; ssh last said: debug: https is up",
    ] {
        let failure = Failure::CantConnect(said.into());
        assert!(!failure.would_ask(), "{said}");
    }
    let lost = Failure::Lost {
        step: "looking",
        said: "Permission denied (publickey).".into(),
    };
    assert!(!lost.would_ask());
}
