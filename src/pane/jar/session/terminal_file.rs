//! What the terminal attached to a session is (#1864). `spyc attach` writes
//! the variables that name its own (`terminal::named`) to
//! `<state>/session-terminals/<ADDRESS>` just before it attaches, under its
//! pid, and the session's spyc reads them as it hears the terminal attach. It
//! takes them only from the client its jar names as its owner, so what an
//! earlier terminal's client left, or one still taking the session over, is
//! never taken for the one attached. Under spyc's state, as the session's
//! name is, since the runtime directory's cleanup would reach it (#1572) and
//! a spyc that upgrades in place reads it again.

use std::path::{Path, PathBuf};

use anyhow::Context;

use crate::terminal::Named;

fn dir() -> Option<PathBuf> {
    Some(crate::state::state_root()?.join("session-terminals"))
}

fn path(socket: &Path) -> Option<PathBuf> {
    Some(dir()?.join(socket.file_stem()?))
}

/// `spyc attach`, about to attach to the session at `socket`: say what
/// terminal this process is in.
pub fn name_terminal(socket: &Path, named: &Named) -> anyhow::Result<()> {
    let file = path(socket).context("no state directory for it")?;
    let text = format!("{}\n{}", std::process::id(), named.to_text());
    crate::state::private::write(&file, text.as_bytes())
        .with_context(|| format!("write {}", file.display()))
}

/// The terminal `client`, the pid attached to the session at `socket`, said
/// it is in. `None` when it said nothing, as an older `spyc attach`.
pub(super) fn terminal_named(socket: &Path, client: i32) -> Option<Named> {
    let text = crate::state::private::read_to_string(&path(socket)?).ok()?;
    let (pid, vars) = text.split_once('\n')?;
    (pid.parse::<i32>() == Ok(client)).then(|| Named::from_text(vars))
}

/// Forget what terminal was attached to the session at `socket`, which has
/// ended.
pub(super) fn forget_terminal(socket: &Path) {
    if let Some(file) = path(socket) {
        let _ = crate::state::private::remove(&file);
    }
}

/// Forget it for each session gone on evidence, as its name is
/// (`sweep_names`).
pub(in crate::pane::jar) fn sweep_terminals(sessions: &Path) {
    let Some(entries) = dir().and_then(|dir| crate::state::private::list(&dir).ok()) else {
        return;
    };
    let sockets = entries
        .into_iter()
        .filter_map(|e| e.name.to_str().map(String::from))
        .filter(|address| !address.starts_with('.'))
        .map(|address| sessions.join(format!("{address}.sock")));
    for socket in sockets.filter(|socket| super::gone_on_evidence(socket)) {
        forget_terminal(&socket);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A terminal is taken from the client that named it alone, and forgotten
    /// with its session.
    #[test]
    fn a_terminal_is_taken_only_from_the_client_attached() {
        let state = tempfile::tempdir().unwrap();
        crate::state::with_state_root(state.path(), || {
            let socket = Path::new("/nowhere/SAGE_TERMINAL.sock");
            let me = i32::try_from(std::process::id()).unwrap();
            assert_eq!(terminal_named(socket, me), None);
            let named = Named::from_text("TERM_PROGRAM=ghostty\n");
            name_terminal(socket, &named).unwrap();
            assert_eq!(terminal_named(socket, me), Some(named));
            assert_eq!(terminal_named(socket, me + 1), None);
            forget_terminal(socket);
            assert_eq!(terminal_named(socket, me), None);
        });
    }

    /// What a session's terminal was goes with its token, as it ends.
    #[test]
    fn a_session_that_ends_forgets_its_terminal() {
        let state = tempfile::tempdir().unwrap();
        crate::state::with_state_root(state.path(), || {
            let socket = Path::new("/nowhere/SAGE_TERMINAL.sock");
            name_terminal(socket, &Named::default()).unwrap();
            assert!(path(socket).unwrap().exists(), "premise");
            super::super::forget_token(socket);
            assert!(!path(socket).unwrap().exists());
        });
    }
}
