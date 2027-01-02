//! What the offer of jars no spyc owns asks, and what its discard says it does.

use super::originals::{all_with_sessions, with_session};
use super::{Chosen, Orphan, OrphanDiscard, described};

/// What the offer of `count` jars says while each is asked again for `chosen`.
pub(super) fn asking_text(chosen: Chosen, count: usize) -> String {
    let before = match chosen {
        Chosen::Restore => "before spyc takes it back",
        Chosen::Discard => "before spyc asks whether to end anything",
    };
    format!(
        "Asking {} again {before}. One that doesn't answer holds this up. Esc leaves them \
         as they are.",
        crate::words::counted(count, "jar")
    )
}

/// The offer of `found`, naming those `held` by a running spyc: it says
/// their programs still run only when none of them has ended (#2050), and
/// offers to end them only while one runs (#2131).
pub(super) fn offer_text(found: &[Orphan], held: &[Orphan]) -> String {
    let names: Vec<String> = found.iter().map(described).collect();
    let held: Vec<String> = held.iter().map(described).collect();
    let left = if held.is_empty() {
        String::new()
    } else {
        format!(" Left to their spyc: {}.", held.join(", "))
    };
    let (running, ending) = if found.iter().all(|o| o.ended) {
        ("", "")
    } else if found.iter().any(|o| o.ended) {
        ("", ", ending any program still running")
    } else if found.len() == 1 {
        (", its program still running", ", ending its program")
    } else {
        (", their programs still running", ", ending their programs")
    };
    let them = crate::words::plural(found.len(), "it", "them");
    format!(
        "{} left by another spyc{running}: {}. Restore {them} here, or discard \
         {them}{ending}?{left}",
        crate::words::counted(found.len(), "jar"),
        names.join(", ")
    )
}

/// The question whether to discard `found`, and what it asks, for its title:
/// it counts only the programs still running, which a discard ends, and
/// names apart the jars whose programs have ended, which hold nothing to end
/// (#2131).
pub(super) fn discard_text(found: &[Orphan]) -> (OrphanDiscard, String) {
    let (ended, running): (Vec<&Orphan>, Vec<&Orphan>) = found.iter().partition(|o| o.ended);
    if running.is_empty() {
        return match ended.as_slice() {
            [one] => (
                OrphanDiscard::Jar,
                format!(
                    "Discard the jar of an ended program: {}? Its output and exit status are \
                     lost. Y (shift-y) discards it; any other key doesn't.",
                    with_session(one)
                ),
            ),
            many => (
                OrphanDiscard::Jars,
                format!(
                    "Discard the jars of {} ended programs: {}? Their output and exit \
                     statuses are lost. Y (shift-y) discards them; any other key doesn't.",
                    many.len(),
                    all_with_sessions(many)
                ),
            ),
        };
    }
    let ended = match ended.as_slice() {
        [] => String::new(),
        [one] => format!(
            " The jar whose program has ended goes too: {}.",
            with_session(one)
        ),
        many => format!(
            " The {} jars whose programs have ended go too: {}.",
            many.len(),
            all_with_sessions(many)
        ),
    };
    (
        OrphanDiscard::Programs,
        format!(
            "End {} left by another spyc: {}? Unfinished work is lost.{ended} Y (shift-y) \
             ends {}; any other key doesn't.",
            crate::words::counted(running.len(), "program"),
            all_with_sessions(&running),
            crate::words::plural(running.len(), "it", "them")
        ),
    )
}

/// What `Y` says it does with `found`: it counts what the question counted,
/// the programs it ends, and the jars whose programs had ended apart.
pub(super) fn discard_flash(found: &[Orphan]) -> String {
    let ended = found.iter().filter(|o| o.ended).count();
    let running = found.len() - ended;
    let jars = match ended {
        1 => "the jar".to_string(),
        n => format!("the {n} jars"),
    };
    let whose = if ended == 1 {
        "whose program had ended"
    } else {
        "whose programs had ended"
    };
    let ending = crate::words::counted(running, "program");
    match (running, ended) {
        (0, _) => format!("jars: discarding {jars} no spyc owned {whose}"),
        (_, 0) => format!("jars: ending {ending} no spyc owned"),
        (_, _) => {
            format!("jars: ending {ending} no spyc owned, and discarding {jars} {whose}")
        }
    }
}
