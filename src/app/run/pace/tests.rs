use std::num::NonZeroU64;
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use crossterm::event::{Event, KeyCode, KeyEvent};

use super::RunCtx;
use crate::app::{Message, Wake};

const fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// One pass of the loop at `now`, given `marks` by its drains and then
/// `input` by the wait: whether it draws, and how long it would wait.
fn pass(ctx: &mut RunCtx, now: Instant, marks: &[u8], input: &[u8]) -> (bool, Option<Duration>) {
    for reason in marks {
        ctx.draw.mark(*reason);
    }
    let wait = ctx.wait(now);
    for reason in input {
        ctx.draw.mark(*reason);
    }
    (ctx.draw.take(now), wait)
}

const OUTPUT: &[u8] = &[1];

#[test]
fn output_alone_draws_a_frame_every_8_ms_and_the_last_of_it_always() {
    let mut ctx = RunCtx::for_test();
    let start = ctx.last_refresh;
    let mut drawn = Vec::new();
    for at in 0..=20 {
        if pass(&mut ctx, start + ms(at), OUTPUT, &[]).0 {
            drawn.push(at);
        }
    }
    assert_eq!(drawn, [0, 8, 16]);
    // Quiet now, with the output of 17 to 20 owed: the wait ends at 24.
    let held = pass(&mut ctx, start + ms(21), &[], &[]);
    assert_eq!(held, (false, Some(ms(3))));
    assert_eq!(
        pass(&mut ctx, start + ms(24), &[], &[]),
        (true, Some(ms(0)))
    );
    // And nothing is left to wake for.
    assert_eq!(pass(&mut ctx, start + ms(25), &[], &[]), (false, None));
}

#[test]
fn a_frame_for_anything_but_output_is_never_held() {
    let mut ctx = RunCtx::for_test();
    let start = ctx.last_refresh;
    assert!(pass(&mut ctx, start, OUTPUT, &[]).0);
    // Output is held, and an input comes during the wait.
    assert!(!pass(&mut ctx, start + ms(1), OUTPUT, &[]).0);
    assert!(pass(&mut ctx, start + ms(2), OUTPUT, &[2]).0);
    // Whatever else marks the frame, before the output or after it.
    for (at, marks) in [(3, [3, 1]), (4, [1, 3]), (5, [2, 1]), (6, [0, 1])] {
        let drawn = pass(&mut ctx, start + ms(at), &marks, &[]);
        assert_eq!(drawn, (true, Some(ms(0))), "{marks:?}");
    }
}

/// The activity overlay's frame of each second is drawn at once, even just
/// after output that would be held.
#[test]
fn the_activity_overlays_frame_is_never_held() {
    let mut ctx = RunCtx::for_test();
    let start = ctx.last_refresh;
    assert!(pass(&mut ctx, start, OUTPUT, &[]).0);
    ctx.draw.mark(OUTPUT[0]);
    ctx.draw.set_dirty();
    assert_eq!(pass(&mut ctx, start + ms(1), &[], &[]), (true, Some(ms(0))));
}

/// The echo comes as output like any other.
#[test]
fn output_after_an_input_a_program_took_is_not_held() {
    let mut ctx = RunCtx::for_test();
    let start = ctx.last_refresh;
    assert!(pass(&mut ctx, start, OUTPUT, &[]).0);
    ctx.draw.typed(start + ms(1));
    for at in [2, 3, 40, 41, 249, 250] {
        assert!(pass(&mut ctx, start + ms(at), OUTPUT, &[]).0, "{at}");
    }
    // The answer is long given: output is paced again.
    assert!(!pass(&mut ctx, start + ms(251), OUTPUT, &[]).0);
}

/// Random output and input against a loop that sleeps as it is told to.
#[test]
fn no_output_is_left_undrawn_and_no_input_waits() {
    let mut n = 0x2545_f491_u32;
    let mut next = move |below: u64| {
        n ^= n << 13;
        n ^= n >> 17;
        n ^= n << 5;
        u64::from(n) % below
    };
    let mut ctx = RunCtx::for_test();
    let mut now = ctx.last_refresh;
    let (mut owed_since, mut last, mut held) = (None, None, 0);
    for _ in 0..20_000 {
        let output = next(3) > 0;
        let input = next(20) == 0;
        if output {
            owed_since.get_or_insert(now);
        }
        let marks = if output { OUTPUT } else { &[] };
        let (drew, wait) = pass(&mut ctx, now, marks, if input { &[2] } else { &[] });
        assert!(drew || !input, "an input waits");
        if drew {
            if !input {
                assert!(last.is_none_or(|last| now >= last + ms(8)), "too soon");
            }
            (last, owed_since) = (Some(now), None);
        } else if let Some(since) = owed_since {
            held += 1;
            assert!(now < since + ms(8), "held too long");
            assert!(wait.is_some(), "owed, and nothing to wake for");
        } else {
            assert_eq!(wait, None, "a wake with nothing owed");
        }
        // Sleep as told, or less when something comes.
        let nap = Duration::from_micros(next(6_000));
        now += wait.filter(|w| !w.is_zero()).map_or(nap, |w| w.min(nap));
    }
    assert!(held > 1_000, "only {held} passes held a frame");
}

fn tab() -> Wake {
    Wake::Pane {
        tab: crate::app::pane_wake::SinkId::for_test(NonZeroU64::MIN),
    }
}

/// What the loop is woken by, with pane wakes and then `after` in the channel.
fn woken_by(ctx: &mut RunCtx, after: Option<Message>) -> Result<Message, RecvTimeoutError> {
    let (tx, rx): (_, Receiver<Message>) = channel();
    for _ in 0..3 {
        tx.send(Message::Wake(tab())).unwrap();
    }
    if let Some(after) = after {
        tx.send(after).unwrap();
    }
    ctx.receive(&rx, Some(ms(1)))
}

/// Each pass clears the panes' edges, so a pass for each wake would have a
/// program at full speed turn the loop over without a frame to show for it.
#[test]
fn a_panes_wake_waits_for_the_frame_held_and_a_key_does_not() {
    let key = || Message::Input(Event::Key(KeyEvent::from(KeyCode::Char('j'))));
    let mut ctx = RunCtx::for_test();
    let start = ctx.last_refresh;
    let woken = woken_by(&mut ctx, None);
    assert!(matches!(woken, Ok(Message::Wake(_))), "nothing is held");
    pass(&mut ctx, start, OUTPUT, &[]);
    assert!(!pass(&mut ctx, start + ms(1), OUTPUT, &[]).0, "one is held");
    assert!(matches!(
        woken_by(&mut ctx, None),
        Err(RecvTimeoutError::Timeout)
    ));
    let woken = woken_by(&mut ctx, Some(key()));
    assert!(matches!(woken, Ok(Message::Input(_))));
    let git = woken_by(&mut ctx, Some(Message::Wake(Wake::Terminal)));
    assert!(matches!(git, Ok(Message::Wake(Wake::Terminal))));
}
