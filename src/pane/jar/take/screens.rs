//! What a tab says while its jar can't be taken back, or not yet: each of these
//! screens names the jar, and what `^a R` and `^a x` do there.

use std::path::Path;

use super::super::{JarProcess, Jarred, Spec, link};
use super::{Holder, UnknownKind, Watch, by_pid};

/// What a tab whose jar `held`, a spyc on its way out, still holds says.
pub(super) fn letting_go(held: &Holder) -> String {
    if let Holder::Gone(pid) = held {
        return format!(
            "Its jar still names a spyc that has ended (pid {pid}) as its owner; taking it back \
             once the jar sees it gone."
        );
    }
    let pid = match held {
        Holder::Predecessor(pid) => by_pid(Some(*pid)),
        _ => String::new(),
    };
    format!(
        "Its jar is still held by the spyc this session came from{pid}; taking it back once \
         that lets it go."
    )
}

/// A detached tab whose jar at `socket` the ownership check refused.
pub(super) fn untrusted_tab(socket: &Path, why: &str, size: (u16, u16)) -> Jarred {
    let why = format!(
        "This tab's jar at {} isn't trusted ({why}). Nothing was taken back or started \
         here.\n^a x closes this tab.",
        socket.display()
    );
    link::detached(socket, &why, size)
}

/// A detached tab whose jar at `socket` refused this spyc.
pub(super) fn refused_tab(socket: &Path, why: &str, size: (u16, u16)) -> Jarred {
    let why = format!(
        "This tab's jar at {} refused this spyc ({why}). Its program runs on, and nothing was \
         started here.\n^a x closes this tab.",
        socket.display()
    );
    link::detached(socket, &why, size)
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
    let why = format!(
        "This tab's jar still runs (pid {}), but can't be reached: its socket at {} and its \
         lock file are gone, as a logout and a login within a minute leave them. Its program \
         wasn't started again.\nThe jar puts them back when it next looks, within a minute; \
         ^a R takes the tab back once it can be reached. ^a x closes this tab.",
        jar.pid,
        socket.display()
    );
    Some(Jarred {
        process: Some(jar),
        unreached: true,
        ..link::detached(socket, &why, size)
    })
}

/// A detached tab's screen when another spyc owns its jar.
pub(super) fn owned_elsewhere(pid: Option<u32>) -> String {
    format!(
        "This tab's program runs in its jar for another spyc{}, so nothing runs here.\n^a R \
         won't start it here while that spyc has it; ^a x closes this tab and leaves the \
         program running there.",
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
        "{}, but this spyc has no token for that jar, so it can't take it back or end it. \
         Nothing was started here, and ^a R won't start it beside it.\n`spyc --jars` lists the \
         jar and its pid; ^a x closes this tab.",
        held_says(socket, told)
    )
}

/// What a tab says of its program in the jar at `socket`, which still holds
/// it: once a kill has gone to it (`told`), never that it still runs, but
/// what is known, that the kill went, its end wasn't seen, and the jar is
/// held (#1792).
pub fn held_says(socket: &Path, told: bool) -> String {
    if told {
        format!(
            "This tab's program was told to end in its jar at {}, and its end wasn't seen; the \
             jar is held",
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
        "Can't tell whether this tab's jar at {} still runs, so its program wasn't started \
         again, and ^a R won't start it while that can't be told.\n^a x closes this tab.",
        socket.display()
    )
}
