//! What a jar's description says once a program is taken back from it, asked
//! on a thread of its own (`take::ask_jar`), so a busy jar never holds the
//! tab's return: which process group turned the kitty keyboard flags on, and
//! whether the program is stopped. `None` from a jar with none on, or too old
//! to say, leaves the pane to take the group in front.
//!
//! The spyc that stops the program (`^z`, `:pause`) writes [`SUSPENDED`] in
//! its jar (`Signals::send`), which keeps it when that spyc goes; the jar
//! itself reads no key of its owner's.

/// Where the jar's answer lands. Closed with nothing sent: no answer.
pub type KittyOwnerAnswer = std::sync::mpsc::Receiver<Option<u32>>;

/// The key an owner sets, to `yes`, while it has the jar's program stopped.
pub(super) const SUSPENDED: &str = "suspended";

/// How long a stop its jar has sent may take to show in the program.
const STOP_SHOWS: std::time::Duration = std::time::Duration::from_millis(500);

/// How often a take-back looks whether its program has stopped.
const STOP_POLL: std::time::Duration = std::time::Duration::from_millis(10);

/// Where the answer lands on whether the program is stopped. Closed with
/// nothing sent: no answer.
pub type SuspendedAnswer = std::sync::mpsc::Receiver<bool>;

/// Whether the program of the jar `fields` describes is stopped. The jar has
/// that from the spyc that sent the stop, told first, and the stop may have
/// been lost with that spyc's connection: where the program runs here, its
/// group led by `program`, a `yes` is what a look at it finds.
pub(super) fn stopped(fields: &[(String, String)], program: Option<u32>) -> bool {
    if !fields.iter().any(|(k, v)| k == SUSPENDED && v == "yes") {
        return false;
    }
    let Some(group) = program else { return true };
    let until = std::time::Instant::now() + STOP_SHOWS;
    loop {
        if crate::proc_group::any_stopped(group) {
            return true;
        }
        if std::time::Instant::now() >= until {
            return false;
        }
        std::thread::sleep(STOP_POLL);
    }
}

/// The wake of the pane or task, for the thread that asks its jar.
pub type KittyWake = std::sync::Arc<std::sync::OnceLock<crate::pane::PaneWake>>;

/// The group `fields`, a jar's description, names as the kitty keyboard
/// flags' owner.
pub(super) fn kitty_owner_of(fields: &[(String, String)]) -> Option<u32> {
    fields
        .iter()
        .find(|(k, _)| k == spyc_jar::state::KITTY_OWNER)
        .and_then(|(_, v)| v.parse().ok())
}
