//! What a tab says while its jar can't be taken back, or not yet: each of these
//! screens names the jar, and what `^a R` and `^a x` do there. A detached one
//! begins with "This tab's ", which is how a task's or capture's output is told
//! from it (`say_let_go`).

use std::path::Path;

use super::super::{JarProcess, Jarred, Spec, link};
use super::{Holder, UnknownKind, Watch, by_pid};

/// What a tab whose jar `held`, a spyc on its way out, still holds says.
pub(super) fn letting_go(held: &Holder) -> String {
    if let Holder::Gone(pid) = held {
        return format!("Waiting for the spyc that had this tab (pid {pid}) to let go…");
    }
    let pid = match held {
        Holder::Predecessor(pid) => by_pid(Some(*pid)),
        _ => String::new(),
    };
    format!("Waiting for the spyc this session came from{pid} to let go…")
}

/// A detached tab's screen when the ownership check refused its jar at `socket`.
pub(super) fn untrusted(socket: &Path, why: &str) -> String {
    format!(
        "This tab's jar at {} can't be trusted ({why}). Nothing was started.\n^a x closes this \
         tab.",
        socket.display()
    )
}

/// A detached tab's screen when its jar at `socket` refused this spyc.
pub(super) fn refused(socket: &Path, why: &str) -> String {
    format!(
        "This tab's jar at {} refused spyc ({why}). Its program is still running.\n^a x closes \
         this tab.",
        socket.display()
    )
}

/// A detached tab whose jar at `socket` sent a critical kind spyc doesn't
/// know, so the client rule closed the connection (SPYC-TRAP
/// `jar-client-rule`): its program runs on in the jar, and nothing takes it
/// back on spyc's own.
pub(super) fn met_tab(socket: &Path, met: UnknownKind, size: (u16, u16)) -> Jarred {
    link::detached(socket, &link::met_screen(met), size)
}

/// A detached tab whose jar `process` runs but can't be reached at `socket`:
/// nothing started, and `^a R` takes it back once it can be. `None` for a jar
/// that has gone.
pub(super) fn unreached_tab(
    socket: &Path,
    process: Option<JarProcess>,
    size: (u16, u16),
) -> Option<Jarred> {
    let jar = super::super::unreached(socket, process)?;
    Some(Jarred {
        process: Some(jar),
        unreached: true,
        ..link::detached(socket, &unreached(socket, jar.pid), size)
    })
}

/// [`unreached_tab`]'s screen, its jar's pid `pid`.
fn unreached(socket: &Path, pid: u32) -> String {
    format!(
        "This tab's jar (pid {pid}) is running but can't be reached at {}. It should be back \
         within a minute.\n^a R tries again; ^a x closes this tab.",
        socket.display()
    )
}

/// A detached tab's screen when another spyc owns its jar.
pub(super) fn owned_elsewhere(pid: Option<u32>) -> String {
    format!(
        "This tab's program is running in another spyc{}.\n^a x closes this tab and leaves it \
         running.",
        by_pid(pid)
    )
}

/// A detached tab whose jar this spyc has no token for, as the start `spec`
/// asks for it: its screen says whether a kill went to its program.
pub(super) fn no_token(socket: &Path, spec: &Spec, size: (u16, u16)) -> Jarred {
    let told = spec.watch.as_ref().is_some_and(Watch::told);
    link::detached(socket, &no_token_told(socket, told), size)
}

/// [`no_token`]'s screen; `told` once a kill went to the program, its end
/// unseen.
pub(in crate::pane::jar) fn no_token_told(socket: &Path, told: bool) -> String {
    format!(
        "{}, but spyc has lost its token for that jar and can't connect.\n`spyc --jars` shows its \
         pid; ^a x closes this tab.",
        held_says(socket, told)
    )
}

/// What a tab says of its program in the jar at `socket`, which still holds
/// it: once a kill has gone to it (`told`), never that it still runs, but
/// what is known, that the kill went, its end wasn't seen, and the jar is
/// held (#1792).
fn held_says(socket: &Path, told: bool) -> String {
    if told {
        format!(
            "This tab's program was told to end in its jar at {}, but spyc didn't see it end",
            socket.display()
        )
    } else {
        format!(
            "This tab's program still runs in its jar at {}",
            socket.display()
        )
    }
}

/// A detached tab's screen when nothing can tell whether its jar runs.
pub(super) fn cant_tell(socket: &Path) -> String {
    format!(
        "This tab's jar at {} may still be running, so its program wasn't restarted.\n^a x \
         closes this tab.",
        socket.display()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A task or capture finds the reason it is detached by these words, and
    /// says no reason without them.
    #[test]
    fn a_detached_screen_begins_with_the_words_a_task_looks_for() {
        let at = Path::new("/jars/sage.sock");
        for says in [
            untrusted(at, "another user owns it"),
            refused(at, "its token is another's"),
            unreached(at, 7),
            owned_elsewhere(None),
            owned_elsewhere(Some(7)),
            no_token_told(at, false),
            no_token_told(at, true),
            cant_tell(at),
        ] {
            assert!(says.starts_with("This tab's "), "{says:?}");
        }
    }
}
