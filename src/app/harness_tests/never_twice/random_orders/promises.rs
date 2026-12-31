//! What must always hold, a function each, with the page that says it.

use super::super::*;
use super::world::{Kind, Owed, Slot, World, entry_slot, roll, slot_of};
use crate::app::tasks::TaskStatus;
use crate::pane::pty_host::Verdict;
use crate::patience::Patience;
use rustix::process::Pid;

/// A promise that doesn't hold, and what was seen.
#[derive(Debug, Clone)]
pub(super) struct Broken {
    pub promise: String,
    pub why: String,
}

fn broken(promise: &str, why: String) -> Result<(), Broken> {
    Err(Broken {
        promise: promise.to_string(),
        why,
    })
}

/// What holds at every moment, whatever spyc has yet to see.
pub(super) fn at_any_time(world: &World) -> Result<(), Broken> {
    one_program(world)?;
    no_other_conversation(world)?;
    ended_stays_ended(world)?;
    starts_what_was_asked(world)
}

/// What holds once spyc has seen all that happened.
pub(super) fn once_settled(world: &mut World) -> Result<(), Broken> {
    at_any_time(world)?;
    same_tabs(world)?;
    words_agree(world)?;
    every_program_is_named(world)?;
    typed_once(world)?;
    loss_said_is_one(world)?;
    back_in_conversation(world)
}

/// At most one program of a tab runs, however often it was started
/// (docs/architecture/jarred-tabs.md, SPYC-TRAP `jar-never-twice`).
fn one_program(world: &World) -> Result<(), Broken> {
    for (n, slot) in world.slots.iter().enumerate() {
        let run = slot.running();
        if run.len() > 1 {
            return broken("one program", format!("slot {n} runs {run:?}"));
        }
    }
    Ok(())
}

/// A tab the user closed, and one whose program had ended as its session was
/// handed over, starts no program (docs/architecture/handover.md, SPYC-TRAP
/// `handover-starts-no-ended-tab`).
fn ended_stays_ended(world: &World) -> Result<(), Broken> {
    for (n, slot) in world.slots.iter().enumerate() {
        let starts = slot.starts().len();
        if slot.over.is_some_and(|over| starts > over) {
            let why = format!(
                "slot {n} was over at {:?} starts, and has {starts}",
                slot.over
            );
            return broken("ended stays ended", why);
        }
    }
    Ok(())
}

/// A program starts when the user opens or restarts its tab, and when a saved
/// session whose program has ended is restored: a tab taken back, moved or
/// handed over starts none (docs/architecture/sessions.md).
fn starts_what_was_asked(world: &World) -> Result<(), Broken> {
    for (n, slot) in world.slots.iter().enumerate() {
        let starts = slot.starts();
        if starts.len() > slot.may {
            let why = format!("slot {n} has started {starts:?}, {} asked for", slot.may);
            return broken("no start unasked", why);
        }
    }
    Ok(())
}

/// A handover, a move and a restore bring back the tabs and tasks there were,
/// in their order (docs/features/pane.md, "Sessions").
fn same_tabs(world: &mut World) -> Result<(), Broken> {
    let Some(before) = world.same.take() else {
        return Ok(());
    };
    let after = roll(world.app());
    if before == after {
        return Ok(());
    }
    broken(
        "the same tabs",
        format!("{before:?} came back as {after:?}"),
    )
}

/// A tab's words, how it ended and 💤 included, and a task's, are what its
/// program and its jar do (docs/features/pane.md).
fn words_agree(world: &World) -> Result<(), Broken> {
    let asleep = |pid: Option<i32>| pid.is_some_and(|p| stopped(Pid::from_raw(p).unwrap()));
    for app in world.app.iter().chain(&world.other) {
        for e in app.runtime.every_tab_set().flat_map(|(_, t)| t.tabs()) {
            let Some(n) = entry_slot(e).filter(|_| !e.pane.starting()) else {
                continue;
            };
            let pid = world.slots[n].runs();
            let said = e.info.shown_with_end();
            let ended = (e.info.ended.as_ref())
                .is_some_and(|end| matches!(end.verdict(), Verdict::Succeeded | Verdict::Failed));
            let lost = said.ends_with("(jar lost)") && pid != world.slots[n].outlived;
            // A program that ignores the hangup outlives its jar.
            let gone = said.ends_with("(detached)")
                && world.slots[n].kind != Kind::Stubborn
                && (pid.is_none() || pid != world.slots[n].outlived)
                && (e.pane.jar_socket()).is_some_and(|s| jar_says(s, "pid").is_none());
            let why = if ended && pid.is_some() {
                "has ended, and its program runs"
            } else if lost && pid.is_some() {
                "has lost its jar, and its program runs in it"
            } else if gone {
                "is detached, and its jar has gone"
            } else if e.info.suspended && !asleep(pid) && (ended || !e.pane.is_closed()) {
                "is shown stopped, and its program isn't"
            } else if !e.info.suspended && !e.pane.is_closed() && asleep(pid) {
                "is shown running, and its program is stopped"
            } else {
                continue;
            };
            let promise = format!("a tab's words: it {why}");
            let shows = e.pane.recent_lines(12).join(" / ");
            return broken(&promise, format!("slot {n}: {said:?}, showing {shows}"));
        }
        for t in &app.runtime.background_tasks.tasks {
            let Some(n) = slot_of(&t.cmd_display).filter(|_| t.jar_start.is_none()) else {
                continue;
            };
            let pid = world.slots[n].runs();
            let running = matches!(t.status, TaskStatus::Running);
            if running && t.paused != asleep(pid) {
                let why = format!(
                    "slot {n}: paused is {}, and stopped {}",
                    t.paused,
                    asleep(pid)
                );
                return broken("a task's words", why);
            }
            // One that outlived its jar is said to have lost it.
            let outlived = pid.is_some() && pid == world.slots[n].outlived;
            if !running && !t.status.let_go() && pid.is_some() && !outlived {
                return broken("a task's words", format!("slot {n}: ended, and it runs"));
            }
        }
    }
    Ok(())
}

/// Every program that runs is a tab's or a task's: what the user closed ends
/// (docs/features/pane.md), but for one that outlived its jar, which a close
/// keeps. While starts are held, what one is to end runs on.
fn every_program_is_named(world: &World) -> Result<(), Broken> {
    let mut named = Vec::new();
    for app in world.app.iter().chain(&world.other) {
        let roll = roll(app);
        named.extend(roll.projects.concat());
        named.extend(roll.tasks);
    }
    let unnamed = |(n, slot): (usize, &Slot)| {
        let mut run = slot.running();
        run.retain(|&pid| slot.outlived != Some(pid));
        (!named.contains(&n) && !run.is_empty()).then(|| format!("slot {n} runs {run:?}"))
    };
    let mut patience = Patience::new("what no tab or task names to end");
    loop {
        // Once no close is under way nothing more ends one.
        let ending = (world.app.iter().chain(&world.other)).any(|a| !a.closes().going().is_empty());
        let Some(runs) = world.slots.iter().enumerate().find_map(unnamed) else {
            break;
        };
        if !ending && world.held {
            break;
        }
        if !ending {
            return broken("every program is named", runs);
        }
        patience.tick(|| runs);
        std::thread::sleep(Duration::from_millis(3));
    }
    Ok(())
}

/// What is typed at a tab reaches its program once and in its order, or the
/// user is told (docs/features/pane.md). A line that is missing is told by a
/// later one read.
fn typed_once(world: &mut World) -> Result<(), Broken> {
    for (n, slot) in world.slots.iter().enumerate() {
        let all: Vec<String> = slot
            .starts()
            .iter()
            .flat_map(|&p| slot.read_by(p))
            .collect();
        for t in &slot.typed {
            let read = all.iter().filter(|l| **l == t.word).count();
            if read > 1 {
                return broken(
                    "typed once",
                    format!("slot {n} read {} {read} times", t.word),
                );
            }
        }
    }
    let mut awake = Vec::new();
    for app in world.app.iter().chain(&world.other) {
        for e in app.runtime.every_tab_set().flat_map(|(_, t)| t.tabs()) {
            if !e.pane.starting() && !e.pane.is_closed() && !e.info.suspended {
                awake.extend(entry_slot(e));
            }
        }
    }
    awake.into_iter().try_for_each(|n| read_in_order(world, n))
}

/// What was typed at slot `n`'s program since it started, and is owed it, it has
/// read, in order.
fn read_in_order(world: &mut World, n: usize) -> Result<(), Broken> {
    let mut patience = Patience::new("a program to read what was typed");
    let mut fence = None;
    for look in 0.. {
        let slot = &world.slots[n];
        let Some(pid) = slot.runs() else {
            return Ok(());
        };
        let start = slot.starts().len();
        let owed = (slot.typed.iter())
            .filter(|t| t.owed == Owed::Read && t.start == start)
            .map(|t| t.word.clone());
        let owed: Vec<String> = owed.collect();
        let read = slot.read_by(pid);
        let maybe: String = (slot.typed.iter())
            .filter(|t| t.owed == Owed::AtMostOnce && t.start == start)
            .map(|t| t.word.as_str())
            .collect();
        let got: Vec<String> = (read.iter())
            .filter_map(|l| owed.iter().find(|o| reads_as(l, o, &maybe)).cloned())
            .collect();
        if got == owed {
            return Ok(());
        }
        let through = (read.last().zip(owed.last())).is_some_and(|(r, o)| r.ends_with(o));
        if through {
            let why = format!("slot {n} was typed {owed:?} and read {got:?}, of {read:?}");
            return broken("typed once", why);
        }
        // Not read yet, or never: a line typed now comes after it.
        if look == 100 && fence.is_none() {
            fence = Some(());
            world.fence(n);
        }
        world.turn();
        patience.tick(|| {
            let shown = world.shown(n);
            format!("slot {n} was typed {owed:?} and read {read:?}: {shown}")
        });
        std::thread::sleep(Duration::from_millis(2));
    }
    unreachable!("the patience ends it")
}

/// Whether `line` is `word`, maybe after what came of the lines `maybe`, which the
/// user was told may be lost: one of those may lack its end. Never `word` twice.
fn reads_as(line: &str, word: &str, maybe: &str) -> bool {
    let mut rest = maybe.chars();
    line.strip_suffix(word).is_some_and(|before| {
        !before.contains(word) && before.chars().all(|c| rest.any(|r| r == c))
    })
}

/// Input said to be lost was on its way (docs/features/pane.md): a notice about
/// nothing teaches the user to pass over the true one.
fn loss_said_is_one(world: &mut World) -> Result<(), Broken> {
    let Some(said) = world.false_loss.take() else {
        return Ok(());
    };
    broken("a loss said is one there may be", said)
}

/// Whether slot `n`'s claude is in its conversation: its first start began it, a
/// later one was given it.
pub(super) fn in_its_conversation(slot: &Slot, n: usize) -> bool {
    let starts = slot.starts();
    let sid = Slot::conversation(n);
    starts.len() == 1
        || (starts.last()).is_some_and(|&pid| {
            slot.args_of(pid).contains(&sid)
                || slot
                    .read_by(pid)
                    .iter()
                    .any(|l| *l == format!("/resume {sid}"))
        })
}

/// No claude is given another's conversation, one spyc said it leaves without its
/// own included.
fn no_other_conversation(world: &World) -> Result<(), Broken> {
    for (n, slot) in world.slots.iter().enumerate() {
        let own = Slot::conversation(n);
        for pid in slot.starts() {
            let mut given = slot.read_by(pid);
            given.push(slot.args_of(pid));
            if let Some(other) = (given.iter()).find(|g| g.contains("resume ") && !g.contains(&own))
            {
                let why = format!("slot {n}'s claude was given {other:?}");
                return broken("no other conversation", why);
            }
        }
    }
    Ok(())
}

/// A claude started again is given back the conversation spyc knew, or is still to be
/// (docs/features/pane.md, "Restart").
fn back_in_conversation(world: &World) -> Result<(), Broken> {
    for app in world.app.iter().chain(&world.other) {
        for e in app.runtime.every_tab_set().flat_map(|(_, t)| t.tabs()) {
            let Some(n) = entry_slot(e) else { continue };
            let slot = &world.slots[n];
            if slot.told
                && !e.pane.starting()
                && !e.pane.is_closed()
                && !e.info.suspended
                && e.info.pending_resume_send.is_none()
                && slot.adrift != Some(slot.starts().len())
                && !in_its_conversation(slot, n)
            {
                let read = slot.runs().map(|pid| slot.read_by(pid));
                let why = format!("slot {n}'s claude isn't in it, and read {read:?}");
                return broken("back in its conversation", why);
            }
        }
    }
    Ok(())
}
