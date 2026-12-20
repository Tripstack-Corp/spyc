//! What a hung case has on disk, for its hang guard's message (#2225): a
//! guard that names only what it waited for leaves a restore's verdict to
//! guesswork.

use std::fmt::Write as _;

use super::*;

/// What the case this thread runs has on disk: its saved sessions, what each
/// jar says of its owner, and the last lines of each spyc's event log,
/// standard error and debug log.
pub fn case() -> String {
    let Some(state) = CHECKED.with(|c| c.borrow().clone()) else {
        return String::new();
    };
    let root = state
        .parent()
        .map_or_else(|| state.clone(), Path::to_path_buf);
    let mut out = String::from("\n== saved sessions");
    for path in files_under(&state.join("spyc/sessions")) {
        if path.extension().is_some_and(|x| x == "json") {
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            let _ = write!(out, "\n{}: {text}", path.display());
        }
    }
    out.push_str("\n== jars");
    let jars = sockets_in(&root.join("r/spyc/jars"));
    let sessions = sockets_in(&root.join("r/spyc/sessions"));
    for socket in jars.iter().chain(&sessions) {
        let said = spyc_jar::client::describe(socket).map_or_else(
            |e| format!("no answer: {e:#}"),
            |fields| {
                fields
                    .into_iter()
                    .filter(|(k, _)| {
                        [
                            "owner",
                            "owner_pid",
                            "owner_left",
                            "owner_spyc",
                            "is",
                            "program_pid",
                            "exit",
                        ]
                        .contains(&k.as_str())
                    })
                    .map(|(k, v)| format!("{k}={v}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            },
        );
        let _ = write!(out, "\n{}: {said}", socket.display());
    }
    for path in files_under(&state) {
        let name = path.to_string_lossy();
        let logs = name.contains("/spyc/events/")
            || name.contains("/spyc/stderr/")
            || name.contains("spyc-debug-");
        if logs {
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            let lines: Vec<&str> = text.lines().collect();
            let tail = lines[lines.len().saturating_sub(80)..].join("\n");
            let _ = write!(out, "\n== {name}\n{tail}");
        }
    }
    out
}

/// Every file under `dir`, however deep.
fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut dirs = vec![dir.to_path_buf()];
    while let Some(d) = dirs.pop() {
        for entry in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let path = entry.path();
            match entry.file_type() {
                Ok(t) if t.is_dir() => dirs.push(path),
                Ok(t) if t.is_file() => out.push(path),
                _ => {}
            }
        }
    }
    out.sort();
    out
}
