//! A tab's moves in random orders, over the real `App`, real jars and stand-in
//! programs, checked after each move against what must always hold
//! ([`promises`]). [`world`] makes the moves, [`moves`] names them and draws an
//! order from a seed, each move one that can be made as things stand, those
//! spyc refuses included, and [`shrink`] leaves moves out of an order that broke
//! a promise until none can go.
//!
//! What broke is said with its seed and as a line to paste into a test:
//! `holds(&[Open, Hold, Lapse])`. A move that can't be made as things stand is
//! passed over, so any part of an order is an order.
//!
//! `make random-orders` runs many (CONTRIBUTING.md, "Random orders").

use super::*;

mod found;
mod making;
mod moves;
mod promises;
mod shrink;
mod world;

use shrink::{Found, hunt, seeded};

/// How many moves an order has.
const LONG: usize = 14;

/// The fixed orders of every run of the tests.
#[test]
fn forty_random_orders_keep_every_promise() {
    let found = hunt(1..=40, LONG, 8);
    assert!(found.broke.is_empty(), "{found}");
}

/// Many: `SPYC_ORDERS` of them from the seed `SPYC_ORDERS_FROM`,
/// `SPYC_ORDERS_AT_ONCE` side by side, each `SPYC_ORDERS_LONG` moves.
#[test]
#[ignore = "long: `make random-orders`"]
fn many_random_orders_keep_every_promise() {
    let asked = |name: &str, or: u64| {
        std::env::var(name).map_or(or, |said| said.parse().expect("a number"))
    };
    let from = asked("SPYC_ORDERS_FROM", 1);
    let small = |n: u64| usize::try_from(n).unwrap();
    let found: Found = hunt(
        from..=from + asked("SPYC_ORDERS", 1000) - 1,
        small(asked("SPYC_ORDERS_LONG", LONG as u64)),
        small(asked("SPYC_ORDERS_AT_ONCE", 10)),
    );
    println!("{found}");
    assert!(found.broke.is_empty(), "{found}");
}

/// A seed gives one order.
#[test]
fn a_seed_draws_the_same_order_again() {
    let (first, second) = (seeded(7, LONG), seeded(7, LONG));
    assert_eq!(first.order.len(), LONG);
    assert_eq!(first.order, second.order);
}
