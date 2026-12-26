use std::sync::mpsc::{Receiver, channel};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent};

use super::super::{DispatchFlow, RunCtx};
use super::{MOST, MouseEventKind};
use crate::app::{Message, Wake};

const LEFT: MouseButton = MouseButton::Left;

fn mouse(kind: MouseEventKind, column: u16) -> Event {
    Event::Mouse(MouseEvent {
        kind,
        column,
        row: 5,
        modifiers: KeyModifiers::NONE,
    })
}

fn key(c: char) -> Event {
    Event::Key(KeyEvent::from(KeyCode::Char(c)))
}

fn channel_of(messages: impl IntoIterator<Item = Message>) -> Receiver<Message> {
    let (tx, rx) = channel();
    for message in messages {
        tx.send(message).unwrap();
    }
    rx
}

/// What each pass of the loop takes until the channel is empty.
fn passes(rx: &Receiver<Message>) -> Vec<Vec<Event>> {
    let mut ctx = RunCtx::for_test();
    let mut passes = Vec::new();
    loop {
        let first = ctx.receive(rx, Some(std::time::Duration::ZERO));
        if first.is_err() {
            return passes;
        }
        let mut taken = Vec::new();
        ctx.take_burst(first, rx, |_, message, follows| {
            assert_eq!(follows, !taken.is_empty());
            if let Ok(Message::Input(ev)) = message {
                taken.push(ev);
            }
            Ok(DispatchFlow::Proceed)
        })
        .unwrap();
        passes.push(taken);
    }
}

/// `inputs` queued up: how many each pass takes. None is lost or moved.
fn taken(inputs: &[Event]) -> Vec<usize> {
    let rx = channel_of(inputs.iter().cloned().map(Message::Input));
    let passes = passes(&rx);
    assert_eq!(passes.concat(), inputs);
    passes.iter().map(Vec::len).collect()
}

#[test]
fn a_drag_a_wheel_and_a_resize_that_queued_up_take_a_pass_each() {
    let drags = (10..40).map(|x| mouse(MouseEventKind::Drag(LEFT), x));
    let wheel = (0..20).map(|n| {
        let (up, down) = (MouseEventKind::ScrollUp, MouseEventKind::ScrollDown);
        mouse(if n % 3 == 0 { up } else { down }, 7)
    });
    let sizes = (80..90).map(|cols| Event::Resize(cols, 40));
    let all: Vec<Event> = drags.chain(wheel).chain(sizes).collect();
    assert_eq!(taken(&all), [30, 20, 10]);
}

#[test]
fn a_click_a_release_and_a_key_keep_their_place_and_a_pass_of_their_own() {
    let drag = |x| mouse(MouseEventKind::Drag(LEFT), x);
    let all = [
        mouse(MouseEventKind::Down(LEFT), 1),
        drag(2),
        drag(3),
        mouse(MouseEventKind::Up(LEFT), 3),
        mouse(MouseEventKind::Down(LEFT), 3),
        mouse(MouseEventKind::Up(LEFT), 3),
        drag(4),
        mouse(MouseEventKind::Drag(MouseButton::Right), 5),
        mouse(MouseEventKind::ScrollUp, 5),
        key('j'),
        key('j'),
        mouse(MouseEventKind::ScrollUp, 5),
        Event::Paste("text".into()),
        Event::FocusLost,
    ];
    assert_eq!(taken(&all), [1, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1]);
}

/// A burst that never ends still shows frames.
#[test]
fn a_burst_has_an_end() {
    let all = vec![mouse(MouseEventKind::ScrollUp, 7); MOST + 3];
    assert_eq!(taken(&all), [MOST, 3]);
}

/// A program's output and the watcher's news come between a wheel's ticks.
#[test]
fn what_comes_between_a_bursts_inputs_is_kept() {
    let tick = || Message::Input(mouse(MouseEventKind::ScrollUp, 7));
    let rx = channel_of([
        tick(),
        Message::Wake(Wake::Terminal),
        tick(),
        Message::FsEvent(notify::Event::default()),
        tick(),
    ]);
    let mut ctx = RunCtx::for_test();
    let first = rx.recv().map_err(Into::into);
    let mut ticks = 0;
    ctx.take_burst(first, &rx, |_, _, _| {
        ticks += 1;
        Ok(DispatchFlow::Proceed)
    })
    .unwrap();
    assert_eq!((ticks, ctx.fs_pending.len()), (3, 1));
}

/// An input whose handling ends the pass, or the loop, ends the burst.
#[test]
fn a_burst_stops_where_the_loop_would() {
    let tick = || Message::Input(mouse(MouseEventKind::ScrollUp, 7));
    let rx = channel_of([tick(), tick(), tick()]);
    let mut ctx = RunCtx::for_test();
    let first = rx.recv().map_err(Into::into);
    let mut ticks = 0;
    let flow = ctx.take_burst(first, &rx, |_, _, _| {
        ticks += 1;
        Ok(DispatchFlow::Exit(Ok(())))
    });
    assert!(matches!(flow, Ok(DispatchFlow::Exit(Ok(())))));
    assert_eq!((ticks, rx.try_iter().count()), (1, 2));
}
