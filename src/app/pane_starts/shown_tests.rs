//! How a start is shown, by the clock: what each kind of wait says, when the next
//! frame is due and that none is once it has nothing to show.

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::widgets::Paragraph;

use super::*;
use crate::pane::jar::remote::words::unreached;
use crate::remote::Failure;
use crate::ui::start_steps::render;
use crate::ui::theme::Theme;

const SECOND: Duration = Duration::from_secs(1);

fn step(what: &str, began: Instant, state: State) -> Step {
    Step {
        what: what.into(),
        found: None,
        began,
        at_most: None,
        state,
        tries: 1,
        sent: None,
    }
}

fn start(began: Instant, steps: Vec<Step>, answered: Option<Instant>) -> Start {
    Start {
        began,
        said: "Taking this tab's program back from its jar on shop…".into(),
        look: Look {
            steps,
            answered,
            next_try: None,
        },
        waits: Waits::Answer,
        keys: String::new(),
    }
}

/// A start that ends within the grace shows nothing, and the loop is woken as the
/// grace ends.
#[test]
fn a_short_start_shows_nothing() {
    let began = RunCtx::some_time();
    let (shown, next) = start(began, vec![], None).at(began + GRACE / 2);
    assert_eq!((shown, next), (None, Some(began + GRACE)));
}

/// While it is answered it moves, a frame each tenth of a second.
#[test]
fn one_that_is_answered_moves() {
    let began = RunCtx::some_time();
    let asked = began + 2 * SECOND;
    let now = asked + SECOND;
    let steps = vec![step("asking what it is", asked, State::Runs)];
    let (shown, next) = start(began, steps, Some(asked)).at(now);
    let shown = shown.unwrap();
    assert_eq!((shown.bar, shown.frame), (Bar::Moves, 25));
    assert_eq!(shown.going, "Last answer 1 s ago");
    assert_eq!(next, Some(now + FRAME));
}

/// One with no answer for some time stands still, says for how long, and is
/// looked at once a second.
#[test]
fn one_that_hangs_says_since_when_and_stands_still() {
    let began = RunCtx::some_time();
    let now = began + 12 * SECOND;
    let steps = vec![step("asking what it is", began, State::Runs)];
    let (shown, next) = start(began, steps, None).at(now);
    let shown = shown.unwrap();
    assert_eq!((shown.bar, shown.frame), (Bar::Still, 0));
    assert_eq!(shown.going, "No answer for 12 s");
    assert_eq!(next, Some(now + SECOND));
}

/// A copy says its bytes, and how full its bar is comes from them alone.
#[test]
fn a_copy_shows_its_bytes() {
    let began = RunCtx::some_time();
    let now = began + SECOND;
    let mut copy = step("sending spyc", began, State::Runs);
    copy.sent = Some((10_100_000, 40_400_000));
    let (shown, _) = start(began, vec![copy], Some(now)).at(now);
    let shown = shown.unwrap();
    assert_eq!(shown.bar, Bar::Sent(0.25));
    assert_eq!(shown.going, "10.1 of 40.4 MB sent · Last answer 0 s ago");
}

/// Between two tries only the seconds change; and what waits for the user
/// changes by no clock.
#[test]
fn a_pause_counts_down_and_the_user_is_waited_for_with_no_timer() {
    let began = RunCtx::some_time();
    let now = began + 20 * SECOND;
    let mut waits = start(began, vec![], None);
    waits.waits = Waits::Until(now + 9 * SECOND);
    let (shown, next) = waits.at(now);
    let shown = shown.unwrap();
    assert_eq!(
        (shown.bar, shown.going.as_str()),
        (Bar::None, "Next try in 10 s")
    );
    assert_eq!(next, Some(now + SECOND));
    let mut user = start(began, vec![], None);
    user.waits = Waits::User;
    let (shown, next) = user.at(now);
    assert_eq!(shown.unwrap().bar, Bar::None);
    assert_eq!(next, None);
}

/// A step says the longest it can last, for as long as it hasn't lasted longer, and
/// a host's words reach the screen without control bytes.
#[test]
fn a_row_says_the_longest_it_lasts_and_is_clean() {
    let began = RunCtx::some_time();
    let mut held = step("still held by \u{1b}[31mspyc 42 on mac", began, State::Runs);
    held.at_most = Some(10 * SECOND);
    let at = row(&held, began + 3 * SECOND);
    assert_eq!(at.time, "3 s of at most 10 s");
    assert!(!at.text.contains('\u{1b}'), "{:?}", at.text);
    assert_eq!(row(&held, began + 11 * SECOND).time, "11 s");
}

/// What the connection to a host did before this start is no step of it.
#[test]
fn an_earlier_connections_steps_are_not_this_starts() {
    let made = RunCtx::some_time();
    let began = made + 60 * SECOND;
    let host = Look {
        steps: vec![
            step("logging in", made, State::Done(SECOND)),
            step("sending spyc", made + 59 * SECOND, State::Runs),
        ],
        answered: Some(made + SECOND),
        next_try: None,
    };
    let own = Look {
        steps: vec![step("asking for this tab's jar", began, State::Runs)],
        ..Look::default()
    };
    let look = joined(own, Some(host), began);
    let steps: Vec<_> = look.steps.iter().map(|s| s.what.as_str()).collect();
    assert_eq!(steps, ["sending spyc", "asking for this tab's jar"]);
    assert_eq!(look.answered, None);
}

/// The panes a start is drawn in below.
const PANES: [(u16, u16); 2] = [(100, 24), (50, 10)];

/// `start` as it stands `after` it began, in each of [`PANES`].
fn drawn(name: &str, make: impl Fn(Instant) -> Start, after: Duration) {
    for (width, height) in PANES {
        let began = RunCtx::some_time();
        let (shown, _) = make(began).at(began + after);
        let shown = shown.expect("past the grace");
        let theme = Theme::default().toggled();
        let lines = render(&shown, width.into(), height.into(), &theme);
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| frame.render_widget(Paragraph::new(lines), frame.area()))
            .unwrap();
        insta::assert_snapshot!(format!("{name}_{width}x{height}"), terminal.backend());
    }
}

/// The steps that readied the host, up to the copies, from `began` on.
fn readied(began: Instant) -> Vec<Step> {
    let tenths = |n: u32| Duration::from_millis(100) * n;
    let done = |what: &str, at: u32, took: u32, found: Option<&str>| Step {
        found: found.map(Into::into),
        ..step(what, began + tenths(at), State::Done(tenths(took)))
    };
    let build = "looking for spyc's build 3.1.0-CURRENT-0123456789ab";
    vec![
        done("logging in with ssh", 0, 9, None),
        done("asking what it is", 9, 3, Some("Linux x86_64")),
        done("reading this build's programs here", 12, 2, None),
        done(build, 14, 3, Some("not there")),
    ]
}

fn refused(said: &str) -> Failure {
    Failure::CantConnect(said.into())
}

fn far(mut start: Start, waits: Waits, copies: bool) -> Start {
    (start.waits, start.keys) = (waits, far_keys(waits, true, copies));
    start
}

#[test]
fn snapshot_a_login_that_doesnt_answer() {
    let login = |began| {
        let mut login = step("logging in with ssh", began, State::Runs);
        login.at_most = Some(60 * SECOND);
        far(start(began, vec![login], None), Waits::Answer, false)
    };
    drawn("login", login, 12 * SECOND);
}

#[test]
fn snapshot_a_copy() {
    let copy = |began| {
        let mut steps = readied(began);
        let size = 40_289_696;
        let mut jar = step(
            "sending spyc-jar, 1.3 MB before compression",
            began + 2 * SECOND,
            State::Done(SECOND),
        );
        jar.sent = Some((1_304_040, 1_304_040));
        let mut spyc = step(
            "sending spyc, 40.3 MB before compression",
            began + 3 * SECOND,
            State::Runs,
        );
        spyc.sent = Some((13_200_000, size));
        steps.extend([jar, spyc]);
        far(
            start(began, steps, Some(began + 11 * SECOND)),
            Waits::Answer,
            true,
        )
    };
    drawn("copy", copy, 11 * SECOND);
}

#[test]
fn snapshot_a_jar_that_is_still_held() {
    let held = |began| {
        let mut steps = readied(began);
        let mut asked = step(
            "asking for this tab's jar",
            began + 2 * SECOND,
            State::Done(FRAME),
        );
        asked.found = Some("it runs".into());
        let what = "still held by spyc 4242 on laptop (the jar is pid 977)";
        let mut held = step(what, began + 3 * SECOND, State::Runs);
        held.at_most = Some(10 * SECOND);
        steps.extend([asked, held]);
        far(
            start(began, steps, Some(began + 7 * SECOND)),
            Waits::Answer,
            false,
        )
    };
    drawn("held", held, 7 * SECOND);
}

#[test]
fn snapshot_a_screen_being_read() {
    let reads = |began| {
        let mut steps = readied(began);
        steps[3].found = Some("there".into());
        steps.push(step(
            "connecting to its jar",
            began + 2 * SECOND,
            State::Done(FRAME),
        ));
        steps.push(step("reading its screen", began + 3 * SECOND, State::Runs));
        far(
            start(began, steps, Some(began + 3 * SECOND)),
            Waits::Answer,
            false,
        )
    };
    drawn("reading", reads, 4 * SECOND);
}

#[test]
fn snapshot_a_pause_before_the_next_try() {
    let away = |began: Instant| {
        let login = step("logging in with ssh", began, State::Failed(30 * SECOND));
        let mut start = start(began, vec![login], None);
        let said = "ssh: connect to host shop.example.com port 22: Operation timed out";
        start.said = unreached("shop", &refused(said), true, true, "This Mac");
        far(start, Waits::Until(began + 46 * SECOND), false)
    };
    drawn("next_try", away, 34 * SECOND);
}

/// The VPN is down, as the owner met it: each thing said has a line of its own.
#[test]
fn snapshot_a_host_whose_address_isnt_found() {
    let away = |began: Instant| {
        let login = step("logging in with ssh", began, State::Failed(SECOND / 10));
        let mut start = start(began, vec![login], None);
        let said = "ssh: Could not resolve hostname shop.example.com: nodename nor servname \
                    provided, or not known";
        start.said = unreached("shop", &refused(said), false, true, "This Mac");
        far(start, Waits::Until(began + 46 * SECOND), false)
    };
    drawn("no_address", away, 34 * SECOND);
}

#[test]
fn snapshot_a_host_that_waits_for_the_user() {
    let asks = |began: Instant| {
        let login = step("logging in with ssh", began, State::Failed(SECOND));
        let mut start = start(began, vec![login], None);
        let said = "me@shop.example.com: Permission denied (publickey).";
        start.said = unreached("shop", &refused(said), false, true, "This Mac");
        far(start, Waits::User, false)
    };
    drawn("user", asks, 34 * SECOND);
}

#[test]
fn snapshot_a_tab_here_whose_jar_is_held() {
    let held = |began| {
        let mut held = step("still held by spyc 4242", began, State::Runs);
        held.at_most = Some(10 * SECOND);
        let mut start = start(began, vec![held], Some(began + 2 * SECOND));
        start.said = "Its jar is still held by the spyc this session came from (pid 4242); \
                      taking it back once that lets it go."
            .into();
        start.keys = LOCAL_KEYS.into();
        start
    };
    drawn("here", held, 2 * SECOND);
}

/// The words of `start` that aren't drawn whole in a pane `width` × `height`: the
/// pepper, the bar and the marks are none.
fn broken(start: &StartSteps, width: usize, height: usize) -> Vec<String> {
    let steps = (start.steps.iter()).map(|s| format!("{} {}", s.text, s.time));
    let all = [&start.said, &start.going, &start.keys].map(String::clone);
    let all: Vec<String> = all.into_iter().chain(steps).collect();
    let words: Vec<&str> = all.iter().flat_map(|t| t.split_whitespace()).collect();
    let lines = render(start, width, height, &Theme::default().toggled());
    let lines: Vec<String> = lines.iter().map(ToString::to_string).collect();
    (lines.iter().flat_map(|line| line.split_whitespace()))
        .map(|word| word.trim_end_matches('\u{2026}'))
        .filter(|word| word.contains(|c: char| c.is_ascii_alphanumeric()))
        .filter(|word| !words.contains(word))
        .map(ToString::to_string)
        .collect()
}

/// Every word on the screen is whole, whatever else of its line is cut.
#[test]
fn no_word_is_broken_at_any_size() {
    let build = "looking for spyc's build 3.1.0-CURRENT-0123456789ab";
    let held = "still held by spyc 4242 on laptop (the jar is pid 977)";
    let began = RunCtx::some_time();
    for said in [
        "ssh: Could not resolve hostname shop.example.com: nodename nor servname provided, or not \
         known",
        "me@shop.example.com: Permission denied (publickey).",
        "Host key verification failed.",
        "ssh: connect to host shop.example.com port 22: Operation timed out",
        "ssh: connect to host shop.example.com port 22: No route to host",
    ] {
        let mut lasting = step(held, began, State::Runs);
        lasting.at_most = Some(10 * SECOND);
        let steps = vec![step(build, began, State::Done(SECOND)), lasting];
        let mut start = start(began, steps, None);
        start.said = unreached("shop", &refused(said), true, true, "This Mac");
        let (shown, _) = far(start, Waits::Answer, true).at(began + 4 * SECOND);
        let shown = shown.expect("past the grace");
        for width in [50, 80, 100, 240] {
            for height in 5..=60 {
                let broken = broken(&shown, width, height);
                assert!(broken.is_empty(), "{width}x{height}: {broken:?}");
            }
        }
    }
}
