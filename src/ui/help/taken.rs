//! What the `?` screen says of a row whose key a binding of the user's took.

use crate::keymap::live_key::first_key;
use crate::keymap::{Action, BoundAction, Resolver, ResolverOutcome, UserKeymap};

/// What a row for `keys` adds when a binding of the user's took one of them,
/// or the first key of a chord: which, so the row isn't read as still true.
pub(super) fn taken_note(keys: &str, user: &UserKeymap) -> String {
    let (mut rebound, mut unbound) = (Vec::new(), Vec::new());
    // Alternatives are two spaces apart, some with a slash between, which is
    // the search key where it stands alone.
    let alternatives: Vec<&str> = keys.split("  ").collect();
    for one in &alternatives {
        if *one == "/" && alternatives.len() > 1 {
            continue;
        }
        let Some((written, press)) = first_key(one) else {
            continue;
        };
        let Some(bound) = user.find(&press) else {
            continue;
        };
        let default = Resolver::new().feed(press, &UserKeymap::default());
        match bound {
            BoundAction::Plain(a) if default == ResolverOutcome::Action(a.clone()) => {}
            BoundAction::Plain(Action::Noop) => unbound.push(written),
            _ => rebound.push(written),
        }
    }
    // One chord key can begin several of them.
    unbound.dedup();
    rebound.dedup();
    let note = |verb: &str, keys: &[&str]| {
        if keys.is_empty() {
            String::new()
        } else {
            format!(" (you {verb} {})", keys.join(", "))
        }
    };
    note("rebound", &rebound) + &note("unbound", &unbound)
}
