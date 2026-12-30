//! What the terminal attached to a session is (#1864). `spyc attach` writes
//! the variables that name its own (`terminal::named`) to
//! `<state>/session-terminals/<ADDRESS>` just before it attaches, under its
//! pid, and the session's spyc reads them as it hears the terminal attach. It
//! takes them only from the client its jar names as its owner, so what an
//! earlier terminal's client left, or one still taking the session over, is
//! never taken for the one attached. Under spyc's state, as the session's
//! name is, since the runtime directory's cleanup would reach it (#1572) and
//! a spyc that upgrades in place reads it again. With it goes the line `spyc
//! attach` has for its person, if any, which that spyc shows once as the
//! terminal attaches: what `spyc attach` prints itself is hidden by then. A client
//! that attaches again after its jar dropped it leaves another, how much of what
//! was typed was lost with the last connection (#2602). And
//! the file the terminal's shell reads the last directory from (`--cwd-file`),
//! which that spyc writes as it quits. An older spyc passes both over.

use std::path::{Path, PathBuf};

use anyhow::Context;

use crate::terminal::Named;

/// What the line for the person at the terminal starts with. No variable that
/// names a terminal is called so.
const SAYS: &str = "SAYS=";

/// What the line for the terminal's cwd file starts with, nothing after it when the
/// terminal has none: an older `spyc attach` leaves no such line.
const CWD_FILE: &str = "CWD_FILE=";

/// What `spyc attach` says as it attaches.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Said {
    /// The terminal it is in.
    pub named: Named,
    /// The line to show on it.
    pub line: Option<String>,
    /// Where a quit writes the directory it leaves, empty for none; `None`
    /// from an older `spyc attach`, which doesn't say.
    pub cwd_file: Option<PathBuf>,
}

fn dir() -> Option<PathBuf> {
    Some(crate::state::state_root()?.join("session-terminals"))
}

fn path(socket: &Path) -> Option<PathBuf> {
    Some(dir()?.join(socket.file_stem()?))
}

/// `spyc attach`, about to attach to the session at `socket`: leave what it has
/// to say there. A cwd file that can't be told is an error once the rest is left, and
/// none is said: the session's spyc would write its own terminal's.
pub fn name_terminal(socket: &Path, said: &Said) -> anyhow::Result<()> {
    let file = path(socket).context("no state directory for it")?;
    let mut text = format!("{}\n{}", std::process::id(), said.named.to_text());
    if let Some(line) = &said.line {
        text.extend([SAYS, line, "\n"]);
    }
    let cwd_file = said.cwd_file.as_deref().map(tellable).transpose();
    if let Some(cwd_file) = cwd_file.as_ref().unwrap_or(&Some("")) {
        text.extend([CWD_FILE, cwd_file, "\n"]);
    }
    crate::state::private::write(&file, text.as_bytes())
        .with_context(|| format!("write {}", file.display()))?;
    cwd_file.map(|_| ())
}

/// `cwd_file` as a line can say it to a spyc that runs in another folder.
fn tellable(cwd_file: &Path) -> anyhow::Result<&str> {
    let text = cwd_file.to_str().context("a cwd file no text can name")?;
    anyhow::ensure!(
        !text.contains('\n'),
        "a cwd file whose name has a line break"
    );
    anyhow::ensure!(
        text.is_empty() || cwd_file.is_absolute(),
        "the folder of the cwd file {text} has gone"
    );
    Ok(text)
}

/// What `client`, the pid attached to the session at `socket`, said as it
/// attached. `None` when it said nothing, as an older `spyc attach`.
pub(super) fn said_by(socket: &Path, client: i32) -> Option<Said> {
    let text = crate::state::private::read_to_string(&path(socket)?).ok()?;
    let (pid, vars) = text.split_once('\n')?;
    // Not by `lines`, which takes a path's own `\r` for the line's end.
    let left = |what| vars.split('\n').find_map(|line| line.strip_prefix(what));
    (pid.parse::<i32>() == Ok(client)).then(|| Said {
        named: Named::from_text(vars),
        line: left(SAYS).map(|line| spyc_jar::clean::shown(line, usize::MAX)),
        cwd_file: left(CWD_FILE).map(PathBuf::from),
    })
}

impl super::OwnJar {
    /// Where the terminal attached now would have a quit write the directory it
    /// leaves ([`Said::cwd_file`]). Asked before the session's end, which forgets it.
    pub fn cwd_file(&self) -> Option<PathBuf> {
        said_by(&self.socket, self.client()?)?.cwd_file
    }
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
            assert_eq!(said_by(socket, me), None);
            for (line, cwd_file) in [
                (Some("SAGE is open"), None),
                (None, Some("/tmp/a b=c")),
                (None, Some("/tmp/cwd\r")),
            ] {
                let said = Said {
                    named: Named::from_text("TERM_PROGRAM=ghostty\n"),
                    line: line.map(String::from),
                    cwd_file: cwd_file.map(PathBuf::from),
                };
                name_terminal(socket, &said).unwrap();
                assert_eq!(said_by(socket, me), Some(said));
                assert_eq!(said_by(socket, me + 1), None);
            }
            forget_terminal(socket);
            assert_eq!(said_by(socket, me), None);
        });
    }

    /// What a session's terminal was goes with its token, as it ends.
    #[test]
    fn a_session_that_ends_forgets_its_terminal() {
        let state = tempfile::tempdir().unwrap();
        crate::state::with_state_root(state.path(), || {
            let socket = Path::new("/nowhere/SAGE_TERMINAL.sock");
            name_terminal(socket, &Said::default()).unwrap();
            assert!(path(socket).unwrap().exists(), "premise");
            super::super::forget_token(socket);
            assert!(!path(socket).unwrap().exists());
        });
    }

    /// One that can't be told is said to be, and the terminal has no other's: the rest
    /// is told all the same.
    #[test]
    fn a_cwd_file_that_cant_be_told_keeps_nothing_else_back() {
        let state = tempfile::tempdir().unwrap();
        crate::state::with_state_root(state.path(), || {
            let socket = Path::new("/nowhere/SAGE_TERMINAL.sock");
            let me = i32::try_from(std::process::id()).unwrap();
            // A line break in its name, and a relative one, whose folder has gone.
            for untold in ["/tmp/a\nb", "cwd"] {
                let said = Said {
                    named: Named::from_text("TERM_PROGRAM=ghostty\n"),
                    line: Some("SAGE is open".into()),
                    cwd_file: Some(untold.into()),
                };
                assert!(name_terminal(socket, &said).is_err(), "{untold:?}");
                let left = Said {
                    cwd_file: Some(PathBuf::new()),
                    ..said
                };
                assert_eq!(said_by(socket, me), Some(left), "{untold:?}");
                forget_terminal(socket);
            }
        });
    }
}
