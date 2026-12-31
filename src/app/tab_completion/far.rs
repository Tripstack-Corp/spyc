//! `Tab` where the column is on a host (#2182): in a path at `J`, `:cd` or
//! `^a C`, and in the command of a new tab there. The host isn't asked for it:
//! the names are those the list has, so only one in the folder in view is
//! completed, however the path to that is written. This machine's names are for
//! a path that a leading colon says is here.

use std::path::Path;

use super::{Offer, bare_tilde, complete, implied_names, shell_dir_part, shell_escape};
use super::{split_shell_word, typed_dir};
use crate::app::command_table::split_name_args;
use crate::app::state::typed::after_the_colon;
use crate::app::{App, PromptKind};
use crate::remote::{far_path, ssh};

/// What `Tab` may complete on a host, after what is `before` it in the line.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct There<'a> {
    before: &'a str,
    /// As it is typed.
    raw: &'a str,
    /// As it is read: other than `raw` for a quoted word of a command.
    word: String,
    /// It is a word of a command, which a shell there reads.
    command: bool,
}

/// The path being typed at `J`, `:cd` or `^a C`, after what is before it.
pub(super) fn typed_path<'a>(kind: &PromptKind, line: &'a str) -> Option<(&'a str, &'a str)> {
    match kind {
        PromptKind::Jump | PromptKind::PaneNewTabCwd => Some(("", line)),
        PromptKind::Command => {
            let path = line.trim_start().strip_prefix("cd ")?.trim_start();
            Some(line.split_at(line.len() - path.len()))
        }
        _ => None,
    }
}

/// What is typed at `kind`'s `line` for the host of the column.
pub(super) fn typed_there<'a>(kind: &PromptKind, line: &'a str) -> Option<There<'a>> {
    let command = match kind {
        PromptKind::PaneNewTabCmd { .. } => true,
        PromptKind::Command => split_name_args(line.trim_start()).0 == "tab",
        _ => false,
    };
    if command {
        let (before, raw, word) = split_shell_word(line);
        return Some(There {
            before,
            raw,
            word,
            command,
        });
    }
    let (before, raw) = typed_path(kind, line).filter(|(_, path)| !path.starts_with(':'))?;
    Some(There {
        before,
        raw,
        word: raw.to_string(),
        command,
    })
}

/// The path being typed where a leading colon says that it is here, after what
/// is before it: at [`typed_path`]'s prompts, at those that make something and
/// for a project's folder.
pub(super) fn path_with_a_colon<'a>(
    kind: &PromptKind,
    line: &'a str,
) -> Option<(&'a str, &'a str)> {
    match kind {
        PromptKind::MakeDir
        | PromptKind::NewFile
        | PromptKind::CopyTo
        | PromptKind::MoveTo
        | PromptKind::ProjectOpen => Some(("", line)),
        PromptKind::Command => typed_path(kind, line).or_else(|| {
            let line_from = line.trim_start();
            let mut args = ["project ", "startdir "].iter();
            let path = args.find_map(|name| line_from.strip_prefix(name))?;
            Some(line.split_at(line.len() - path.trim_start().len()))
        }),
        _ => typed_path(kind, line),
    }
}

/// `name`, of the folder in view, as it is typed. One that would be read as a
/// host's, a home's or this machine's has `./` in front.
fn as_typed(name: &str) -> String {
    if name.starts_with('~') || name.contains(':') {
        format!("./{name}")
    } else {
        name.to_string()
    }
}

/// `line`, which ends in `path`, as far as the colon that names this machine,
/// and what follows that, completed from this disk. `far` is whether the column
/// is on a host.
pub(super) fn after_a_colon<'a>(
    path: &str,
    line: &'a str,
    far: bool,
) -> Option<(&'a str, &'a str)> {
    let rest = after_the_colon(path, far)?;
    Some(line.split_at(line.len() - rest.len()))
}

impl App {
    /// Complete what is typed on the host of the column, if that is on one, from
    /// the names the list has. Whether it is.
    pub(super) fn tab_completes_there(&mut self, typed: Option<There>, line: &str) -> bool {
        let Some((host, folder)) = far_path::split(self.state.asked_dir()) else {
            return false;
        };
        let Some(There {
            before,
            raw,
            word,
            command,
        }) = typed
        else {
            return false;
        };
        // The host the word is about: another one that it names, or the column's.
        let named = self.host_typed(&word).filter(|_| !command);
        let about = spyc_jar::clean::seen(named.map_or(host, |(named, _)| named));
        let dir = typed_dir(&word);
        let start = &word[dir.len()..];
        let in_view = matches!(dir, "" | "./") || {
            // A quoted `~` is a name to the shell there.
            let of_home = bare_tilde(raw, dir);
            let home = of_home.and_then(|_| ssh::hosts().connected(host));
            let whole = match (of_home, home) {
                (Some(rest), Some((_, ready))) => {
                    Path::new(&ready.home).join(rest.trim_start_matches('/'))
                }
                _ => folder.join(dir),
            };
            whole == folder
        };
        let implied = implied_names(&word, start);
        let mut names = implied.clone();
        if in_view {
            names.extend(self.state.names_in_view().filter_map(|(name, folder)| {
                let name = name.to_str().filter(|name| name.starts_with(start))?;
                // One that doesn't show as it is can't be typed.
                let shows = spyc_jar::clean::seen(name) == name;
                let names_it = || self.state.path_typed(&format!("{dir}{name}")).is_ok();
                let typable = command || !name.starts_with('$') || names_it();
                (shows && typable).then(|| format!("{name}{}", if folder { "/" } else { "" }))
            }));
        }
        if names.is_empty() && !in_view {
            self.state.flash_info(format!(
                "Tab knows only the names in this folder: {about} isn't asked for others"
            ));
        }
        let written = |name: &str| {
            if implied.iter().any(|i| i == name) {
                name.to_string()
            } else if command {
                shell_escape(name)
            } else if dir.is_empty() {
                as_typed(name)
            } else {
                name.to_string()
            }
        };
        let base = if command {
            shell_dir_part(raw, &word)
        } else {
            dir.to_string()
        };
        if let Some(found) = complete(start, names) {
            let narrows = in_view && self.state.asked_side() == self.state.focused_side();
            self.offer(
                found,
                &Offer {
                    line,
                    before,
                    base: &base,
                    written: &written,
                    narrows: narrows.then_some(start),
                },
            );
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_path_is_all_that_follows_cd_or_j() {
        let command = PromptKind::Command;
        for (kind, line, is) in [
            (&PromptKind::Jump, "a b", Some(("", "a b"))),
            (&command, "cd a b", Some(("cd ", "a b"))),
            (&command, " cd  a", Some((" cd  ", "a"))),
            (&command, "cd ", Some(("cd ", ""))),
            (&command, "cdr a", None),
            (&command, "project a", None),
            (&PromptKind::PaneNewTabCwd, "a b", Some(("", "a b"))),
            (&PromptKind::ProjectOpen, "a", None),
        ] {
            assert_eq!(typed_path(kind, line), is, "{line}");
        }
    }

    /// A word of a command there is read as a shell reads it, and its colon is
    /// no sign.
    #[test]
    fn a_new_tabs_command_is_completed_by_its_last_word() {
        let ask_cwd = false;
        let command = PromptKind::PaneNewTabCmd { ask_cwd };
        for (kind, line, is) in [
            (&command, "vim 'a b", Some(("vim ", "'a b", "a b", true))),
            (&command, "vim :a", Some(("vim ", ":a", ":a", true))),
            (
                &PromptKind::Command,
                "tab vim a",
                Some(("tab vim ", "a", "a", true)),
            ),
            (
                &PromptKind::Command,
                "cd a b",
                Some(("cd ", "a b", "a b", false)),
            ),
            (&PromptKind::Command, "cd :a", None),
            (&PromptKind::Command, "tabs a", None),
        ] {
            let is = is.map(|(before, raw, word, command)| There {
                before,
                raw,
                word: word.to_string(),
                command,
            });
            assert_eq!(typed_there(kind, line), is, "{line}");
        }
    }

    #[test]
    fn a_name_is_written_so_that_it_is_read_as_one() {
        for (name, is) in [
            ("a.rs", "a.rs"),
            ("$data", "$data"),
            ("~bob/", "./~bob/"),
            (":x", "./:x"),
            ("box:", "./box:"),
        ] {
            assert_eq!(as_typed(name), is);
        }
    }
}
