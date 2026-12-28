//! Orders played, and what broke in one cut down to the moves it needs.

use std::collections::BTreeMap;
use std::ops::RangeInclusive;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use super::moves::{Dice, Move};
use super::promises::Broken;
use super::world::World;

/// An order as it was played, up to what broke.
pub(super) struct Played {
    pub order: Vec<Move>,
    pub broke: Option<Broken>,
    /// What spyc said at each move.
    pub said: Vec<String>,
    /// How many stopped programs outlived their killed jars.
    pub slept_on: u64,
}

/// Play what `next` gives until it gives no more or a promise breaks. A panic, a
/// wait's guard included, is a promise broken.
pub(super) fn play(mut next: impl FnMut(&World, usize) -> Option<Move>) -> Played {
    let dir = super::short_dir();
    let state = dir.path().join("state");
    crate::state::with_state_root(&state, || {
        crate::config::with_home_root(&dir.path().join("home"), || {
            let mut world = World::new(dir.path());
            let mut order = Vec::new();
            let result = catch_unwind(AssertUnwindSafe(|| {
                while let Some(mv) = next(&world, order.len()) {
                    order.push(mv);
                    let held = world.step(mv);
                    world.listen(mv);
                    held?;
                }
                world.step(Move::Release)
            }));
            let broke = match result {
                Ok(held) => held.err(),
                Err(panic) => {
                    let why = (panic.downcast_ref::<String>().cloned())
                        .or_else(|| panic.downcast_ref::<&str>().map(ToString::to_string))
                        .unwrap_or_default();
                    let head = why.split(|c: char| c.is_ascii_digit() || c == '/').next();
                    let head = head.unwrap_or_default().chars().take(60);
                    Some(Broken {
                        promise: format!("no panic: {}", head.collect::<String>()),
                        why,
                    })
                }
            };
            Played {
                order,
                broke,
                said: std::mem::take(&mut world.said),
                slept_on: world.slept_on,
            }
        })
    })
}

/// Play the order `seed` draws, `long` moves of it.
pub(super) fn seeded(seed: u64, long: usize) -> Played {
    let mut dice = Dice::new(seed);
    play(|world, made| (made < long).then(|| dice.draw(world)))
}

/// Play `order`, passing over a move that can't be made.
pub(super) fn played(order: &[Move]) -> Played {
    play(|_, made| order.get(made).copied())
}

/// `order` breaks no promise.
#[allow(
    dead_code,
    reason = "what a hunt found is pasted into a test as a call of it"
)]
pub(super) fn holds(order: &[Move]) {
    let played = played(order);
    if let Some(broke) = played.broke {
        panic!("{}: {}\n{:#?}", broke.promise, broke.why, played.said);
    }
}

/// The least of `order` for which `still` holds: parts of it left out, halves
/// first, then one move at a time until none can go.
pub(super) fn shortest(mut order: Vec<Move>, still: impl Fn(&[Move]) -> bool) -> Vec<Move> {
    let mut part = order.len().div_ceil(2);
    while part > 0 {
        let (mut at, mut cut) = (0, false);
        while at < order.len() {
            let mut less = order.clone();
            less.drain(at..(at + part).min(order.len()));
            if still(&less) {
                (order, cut) = (less, true);
            } else {
                at += part;
            }
        }
        if part > 1 {
            part = part.div_ceil(2);
        } else if !cut {
            part = 0;
        }
    }
    order
}

/// One promise broken: by how many orders, and the first of them.
pub(super) struct Kind {
    pub orders: usize,
    pub seed: u64,
    pub why: String,
    pub shortest: Vec<Move>,
    pub said: Vec<String>,
}

/// What a hunt found.
#[derive(Default)]
pub(super) struct Found {
    pub orders: u64,
    pub slept_on: u64,
    pub moves: BTreeMap<String, u64>,
    pub broke: BTreeMap<String, Kind>,
}

impl std::fmt::Display for Found {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let made: u64 = self.moves.values().sum();
        writeln!(f, "{} orders, {made} moves: {:?}", self.orders, self.moves)?;
        if self.slept_on > 0 {
            writeln!(
                f,
                "{} programs stopped as their jar was killed run on: macOS wakes none for its \
                 terminal's hangup",
                self.slept_on
            )?;
        }
        for (promise, kind) in &self.broke {
            writeln!(f, "BROKEN {promise}: {} orders", kind.orders)?;
            writeln!(f, "  seed {}: {}", kind.seed, kind.why)?;
            writeln!(f, "  holds(&{:?});", kind.shortest)?;
            for said in &kind.said {
                writeln!(f, "    {said}")?;
            }
        }
        Ok(())
    }
}

/// Play the orders of `seeds`, `at_once` side by side, and cut down the first
/// that broke each promise.
pub(super) fn hunt(seeds: RangeInclusive<u64>, long: usize, at_once: usize) -> Found {
    let next = AtomicU64::new(*seeds.start());
    let found = Mutex::new(Found::default());
    let lock = || {
        found
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    };
    std::thread::scope(|s| {
        for _ in 0..at_once {
            s.spawn(|| {
                loop {
                    let seed = next.fetch_add(1, Ordering::Relaxed);
                    if seed > *seeds.end() {
                        return;
                    }
                    let one = seeded(seed, long);
                    let mut all = lock();
                    all.orders += 1;
                    all.slept_on += one.slept_on;
                    for mv in &one.order {
                        *all.moves.entry(format!("{mv:?}")).or_default() += 1;
                    }
                    let Some(broke) = one.broke else { continue };
                    if let Some(kind) = all.broke.get_mut(&broke.promise) {
                        kind.orders += 1;
                        continue;
                    }
                    println!("seed {seed}: {}: {}", broke.promise, broke.why);
                    let kind = Kind {
                        orders: 1,
                        seed,
                        why: broke.why,
                        shortest: one.order.clone(),
                        said: one.said,
                    };
                    all.broke.insert(broke.promise.clone(), kind);
                    drop(all);
                    let same = |order: &[Move]| {
                        let less = played(order).broke;
                        less.is_some_and(|b| b.promise == broke.promise)
                    };
                    let least = shortest(one.order, same);
                    let again = played(&least);
                    println!("seed {seed}: {}: holds(&{least:?});", broke.promise);
                    if let Some(kind) = lock().broke.get_mut(&broke.promise) {
                        kind.shortest = least;
                        kind.said = again.said;
                    }
                }
            });
        }
    });
    found.into_inner().unwrap()
}

#[test]
fn an_order_is_cut_to_the_moves_it_needs() {
    use Move::*;
    let order = vec![Open, Type, Hold, Lapse, NextTab, Upgrade, Close, Release];
    let needs = |order: &[Move]| {
        let at = |m| order.iter().position(|&o| o == m);
        at(Hold).is_some() && at(Hold) < at(Upgrade)
    };
    assert_eq!(shortest(order, needs), vec![Hold, Upgrade]);
}
