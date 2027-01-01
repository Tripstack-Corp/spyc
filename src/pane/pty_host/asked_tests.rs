//! Programs in jars on other hosts seen out side by side at a quit
//! ([`end_asked`]): what each jar is sent, and in which order, where one
//! answers and others say nothing.

use spyc_jar::proto::JarSignal::{Continue, Hangup, Kill, Stop, Terminate};
use spyc_jar::proto::Msg;

use super::*;
use crate::pane::jar::fake::{FakeJar, Reading, host_in_far_jar};
use crate::patience::HANG_GUARD;

/// Each program's pid, as its jar reports it, and so its group.
const PROGRAM: u32 = 4242;

/// A program of which spyc doesn't know what it is, as a `!` command's.
const ANYTHING: &str = "";

/// A program on another host, a shell at its prompt or not.
fn far(shell: bool) -> (FakeJar, PtyHost) {
    let (mut jar, mut host) = host_in_far_jar(PROGRAM);
    if shell {
        host.asks = Asks::of("bash");
    }
    jar.send(&Msg::Foreground { pgid: PROGRAM });
    (jar, host)
}

/// [`far`], its host standing still.
fn stalled(shell: bool) -> (FakeJar, PtyHost, Reading) {
    let (jar, host) = far(shell);
    let reading = jar.hold();
    // The jar reads one frame more before it stops: this ask's first.
    let signals = host.jar_signals().expect("premise: the host is jarred");
    assert_eq!(signals.itself_in_front(Duration::from_millis(50)), None);
    (jar, host, reading)
}

fn asked<'a>(name: &str, host: &'a mut PtyHost) -> Asked<'a> {
    let asking = host.ask_to_end().expect("premise: there is one to ask");
    Asked {
        name: name.into(),
        host,
        asking,
    }
}

/// A shell is hung up on while others' jars still say nothing, however long those
/// may take. Left then, the other shells were told nothing.
#[test]
fn a_shell_waits_for_no_other_shells_jar() {
    let (_one, mut one, _held_one) = stalled(true);
    let (_two, mut two, _held_two) = stalled(true);
    let (_agent, mut agent, _held_agent) = stalled(false);
    let (_jar, mut shell) = far(true);
    for host in [&mut one, &mut two, &mut agent, &mut shell] {
        host.end_grace = Some(HANG_GUARD);
    }
    take_asked();
    let mut all = [
        asked("one", &mut one),
        asked("two", &mut two),
        asked("agent", &mut agent),
        asked("shell", &mut shell),
    ];
    let hung_up = || ASKED.with_borrow(|asked| asked.contains(&Hangup));
    end_asked(&mut all, HANG_GUARD, &hung_up, |_| {});
    assert_eq!(
        all.each_ref().map(Asked::was_told),
        [false, false, true, true]
    );
    assert_eq!(take_asked(), [Terminate, Terminate, Hangup]);
}

/// Shells whose jars say nothing are asked with a `SIGTERM` together, and killed
/// together: none waits for another's jar to be given up on.
#[test]
fn shells_whose_jars_say_nothing_are_given_up_on_together() {
    let (_agent, mut agent, _held_agent) = stalled(false);
    let (_one, mut one, _held_one) = stalled(true);
    let (_two, mut two, _held_two) = stalled(true);
    take_asked();
    let mut all = [
        asked("agent", &mut agent),
        asked("one", &mut one),
        asked("two", &mut two),
    ];
    end_asked(&mut all, HANG_GUARD, &|| false, |_| {});
    let sent = [[Terminate; 3], [Kill; 3]].concat();
    assert_eq!(take_asked(), sent);
}

/// With another group in front, or no time left to ask, a shell isn't hung up on.
#[test]
fn a_shell_not_known_to_be_in_front_is_not_hung_up_on() {
    let (mut jar, mut behind) = far(true);
    jar.send(&Msg::Foreground { pgid: 977 });
    take_asked();
    let mut all = [asked("behind", &mut behind)];
    end_asked(&mut all, HANG_GUARD, &|| false, |_| {});
    assert_eq!(take_asked().first(), Some(&Terminate));

    let (_jar, mut late, _held) = stalled(true);
    let mut all = [asked("late", &mut late)];
    end_asked(&mut all, Duration::ZERO, &|| false, |_| {});
    assert_eq!(take_asked(), [Terminate, Kill]);
}

/// Among tabs asked side by side, the shell of a line of several is stopped, and
/// what it runs asked, only where its jar says that another group is in front.
#[test]
fn a_lines_shell_is_stopped_only_where_its_jar_says_another_group_is_in_front() {
    let line = |(jar, mut host): (FakeJar, PtyHost)| {
        host.asks = Asks::of("a; b");
        (jar, host)
    };
    for (front, sent) in [
        (977, &[Stop, Terminate][..]),
        (PROGRAM, &[Terminate][..]),
        (0, &[Terminate][..]),
    ] {
        let (mut jar, mut host) = line(far(false));
        host.end_grace = Some(HANG_GUARD);
        jar.send(&Msg::Foreground { pgid: front });
        take_asked();
        let mut all = [asked("line", &mut host)];
        end_asked(&mut all, HANG_GUARD, &|| false, |_| {});
        assert_eq!(take_asked(), sent, "{front} in front");
    }
    let (jar, host, _held) = stalled(false);
    let (_jar, mut host) = line((jar, host));
    let mut all = [asked("line", &mut host)];
    end_asked(&mut all, HANG_GUARD, &|| false, |_| {});
    assert_eq!(take_asked(), [Terminate, Kill], "a jar that says nothing");
}

/// Where the whole wait is shorter than a jar's time to say who is in front, those that
/// say nothing are still told to end with time left before their kill.
#[test]
fn a_short_wait_leaves_time_between_the_terminate_and_the_kill() {
    let (_one, mut line, _held_one) = stalled(false);
    let (_two, mut shell, _held_two) = stalled(true);
    line.asks = Asks::of("a; b");
    for host in [&mut line, &mut shell] {
        host.end_grace = Some(HANG_GUARD);
    }
    take_asked();
    let mut all = [asked("line", &mut line), asked("shell", &mut shell)];
    // What had been sent at each look, which comes before what is then due is done.
    let seen = std::cell::RefCell::new(Vec::new());
    let look = || {
        ASKED.with_borrow(|sent| seen.borrow_mut().push(sent.clone()));
        false
    };
    end_asked(&mut all, Duration::from_secs(6), &look, |_| {});
    assert_eq!(take_asked(), [Terminate, Terminate, Kill, Kill]);
    let told = vec![Terminate; 2];
    assert!(seen.borrow().contains(&told), "killed as they were told");
}

/// #2865: a stopped program is continued behind what asks it, where that reaches it: not
/// a shell with another group in front, or maybe so, which would go on to its next command.
#[test]
fn only_a_stopped_program_that_is_asked_itself_is_continued() {
    for (command, front, sent) in [
        ("prog", 0, &[Terminate, Continue][..]),
        ("prog", 977, &[Terminate, Continue][..]),
        ("bash", PROGRAM, &[Terminate, Hangup, Continue][..]),
        ("fish", PROGRAM, &[Hangup, Continue][..]),
        ("bash", 977, &[Terminate][..]),
        ("bash", 0, &[Terminate][..]),
        ("a; b", PROGRAM, &[Terminate, Continue][..]),
        ("a; b", 977, &[Stop, Terminate][..]),
        ("a; b", 0, &[Terminate][..]),
        ("zsh -ic 'a; b'", PROGRAM, &[Terminate, Continue][..]),
        ("zsh -ic 'a; b'", 977, &[Terminate][..]),
        ("env FOO=1 bash -ic 'a; b'", 977, &[Terminate][..]),
        (ANYTHING, PROGRAM, &[Terminate, Continue][..]),
        (ANYTHING, 977, &[Terminate][..]),
        (ANYTHING, 0, &[Terminate][..]),
    ] {
        for side_by_side in [true, false] {
            let (mut jar, mut host) = far(false);
            host.asks = if command == ANYTHING {
                Asks::ANY
            } else {
                Asks::of(command)
            };
            host.end_grace = Some(Duration::from_secs(3));
            jar.send(&Msg::Foreground { pgid: front });
            host.suspend(false).expect("stop it");
            take_asked();
            if side_by_side {
                let mut all = [asked("tab", &mut host)];
                end_asked(&mut all, HANG_GUARD, &|| false, |_| {});
            } else {
                host.shutdown(HANG_GUARD);
            }
            let told = take_asked();
            let told = told.strip_suffix(&[Kill]).unwrap_or(&told);
            assert_eq!(told, sent, "{command}, {front} in front, {side_by_side}");
        }
    }
}

/// The `SIGCONT` comes right behind the ask, nothing between them that a spyc that goes
/// could stop at.
#[test]
fn a_stopped_programs_continue_comes_right_behind_its_ask() {
    let (jar, mut host) = far(false);
    host.asks = Asks::of("prog");
    host.suspend(false).expect("stop it");
    let signal = |signal| Msg::Signal {
        signal: signal as i32,
    };
    while jar.next() != signal(Stop) {}
    let _asking = host.ask_to_end().expect("one to ask");
    while jar.next() != signal(Terminate) {}
    assert_eq!(jar.next(), signal(Continue));
}
