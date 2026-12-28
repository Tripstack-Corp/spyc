//! The name of a tab's jar on another host, and how a program finds its own
//! tab's jar by name.
//!
//! A jar here is named by its tab's id alone. On another host each start of a
//! tab has a name of its own (SPYC-TRAP `remote-start-once`), so it can't be:
//! it holds the first digits of that name, which an agent there knows its tab's
//! jar by while the jar is slow, or hasn't been told its tab (`mcp::pane_spyc`).
//! Five digits: a jar of something run in the tab passes for the tab's own once
//! in a million, and only while it doesn't say whose it is. The name is as long
//! as any jar's, which a saved session's record of it has to be.

use super::place::short_name;

/// How many digits of a far jar's name say which boot of its host its start
/// was sent to (`Ready::here`): the first ones.
pub const HERE_DIGITS: usize = 6;

/// How many after those say its tab ([`far_name`]).
const TAB_DIGITS: usize = 5;

/// The name of the jar of the tab `tab` on another host, 16 hex digits: `here`,
/// the boot there it is sent to, the first digits of the tab's own
/// [`short_name`], and as many of `random` as are left, as each start of a tab
/// there has a name of its own.
pub fn far_name(here: &str, tab: &str, random: &str) -> String {
    let named = format!("{here}{}{random}", &short_name(tab)[..TAB_DIGITS]);
    named.chars().take(16).collect()
}

/// Whether `name`, a jar's socket's without its `.sock`, is one given to the
/// jar of the tab `tab`: here, or on the host this runs on ([`far_name`]).
pub fn named_for(name: &str, tab: &str) -> bool {
    let own = short_name(tab);
    name == own
        || name.len() == own.len()
            && (name.get(HERE_DIGITS..)).is_some_and(|rest| rest.starts_with(&own[..TAB_DIGITS]))
}
