//! A new tab in a column on another host (#2182): `^a c`, `^a C`, `F9` and `:tab`
//! with no host open it there, in the folder shown.
//!
//! The folder is the one the question named, wherever the column has gone since
//! (`state::folder::asked`). `[pane] new_tab_cwd` names folders of this machine, so
//! it has no say here. A script's start names its host or stays on this machine
//! ([`App::script_opens_no_tab_there`]).

use std::path::{Path, PathBuf};

use super::{App, Prompt, PromptKind, USAGE};
use crate::app::state::typed::{TypedPath, unexpandable};
use crate::keymap::Action;
use crate::remote::ssh;
use crate::ui::other_column::fitted;

/// The columns of the folder a question names, so that the answer has room beside
/// it in 80.
const NAMED_IN: usize = 40;

/// What `F9` opens.
pub(in crate::app) const RESUME: &str = "claude --resume";

/// `folder` on `host` for a question, from `~` where the `home` there is known.
fn named(host: &str, folder: &Path, home: Option<&str>) -> String {
    let home = home.map(Path::new).filter(|home| home.is_absolute());
    let from_home = home.and_then(|home| folder.strip_prefix(home).ok());
    let folder = match from_home {
        Some(rest) if rest.as_os_str().is_empty() => PathBuf::from("~"),
        Some(rest) => Path::new("~").join(rest),
        None => folder.to_path_buf(),
    };
    let seen = spyc_jar::clean::seen;
    let (host, path) = (seen(host), seen(&folder.to_string_lossy()));
    fitted(&host, &path, NAMED_IN).unwrap_or(host)
}

impl App {
    /// What `^a c` and `^a C` ask the command with: on another host it says where
    /// the tab goes.
    pub(in crate::app) fn new_tab_question(&self) -> String {
        self.state.far_folder().map_or_else(
            || "pane command: ".to_string(),
            |(host, folder)| {
                let ready = ssh::hosts().connected(&host).map(|(_, ready)| ready);
                let home = ready.as_ref().map(|ready| ready.home.as_str());
                format!("pane command on {}: ", named(&host, &folder, home))
            },
        )
    }

    /// Open a tab running `command`, your shell for an empty one, where the column
    /// is, when that is on another host. Whether it is.
    pub(in crate::app) fn opens_there(&mut self, command: &str) -> bool {
        let Some((host, folder)) = self.state.far_folder() else {
            return false;
        };
        self.open_in_far_folder(&host, &folder, command);
        true
    }

    /// `%` in `command` is the selection by its whole path there.
    fn open_in_far_folder(&mut self, host: &str, folder: &Path, command: &str) {
        match self.state.expand_percent_there(command) {
            Ok(command) => {
                self.open_remote_tab(host, &command, Some(folder));
            }
            Err(e) => self.state.flash_error(e.to_string()),
        }
    }

    /// The last step of `^a c` or `^a C` for `command`: `prompt`'s folder is read
    /// as `:cd` reads one (`state::typed`). Nothing typed is the folder shown on
    /// a host, and `[pane] new_tab_cwd` here.
    pub(in crate::app) fn open_answered_tab(&mut self, prompt: &Prompt, command: &str) {
        let there = self.state.far_folder();
        let asks = matches!(prompt.kind, PromptKind::PaneNewTabCwd);
        let typed = if asks { prompt.buffer.trim() } else { "" };
        // The folder offered is taken from the column, not from the text: that
        // can't hold each name, and one may look like a variable.
        let folder = there.as_ref().map_or_else(
            || {
                self.state
                    .pane_cwd_for(crate::config::NewTabCwd::WorktreeRoot)
            },
            |(_, folder)| folder.clone(),
        );
        let offered = asks && prompt.buffer == folder.to_string_lossy();
        if typed.is_empty() || offered {
            return match there {
                Some((host, _)) => self.open_in_far_folder(&host, &folder, command),
                None if offered => self.open_in_folder_here(&folder, command),
                None => self.open_in_folder_here(&self.state.default_pane_cwd(), command),
            };
        }
        if let Some((host, path)) = self.host_named(typed) {
            return self.open_on_named_host(host, path, command);
        }
        match self.state.path_typed(typed) {
            Ok(TypedPath::There { host, path }) => self.open_in_far_folder(&host, &path, command),
            Ok(TypedPath::Here(path)) => {
                let path = self.state.cur_real_dir().join(path);
                self.open_in_folder_here(&path, command);
            }
            Err(why) => self.state.flash_error(format!("tab: {why}")),
        }
    }

    /// The host and the path there of `typed`, unless a folder here has that
    /// name.
    fn host_named<'a>(&self, typed: &'a str) -> Option<(&'a str, &'a str)> {
        let named = self.host_typed(typed)?;
        let here = self.state.asked_dir().join(typed);
        here.symlink_metadata().is_err().then_some(named)
    }

    /// A tab in `path` of `host`, which the user named: from the home there, as
    /// at `:cd`.
    fn open_on_named_host(&mut self, host: &str, path: &str, command: &str) {
        if let Some(why) = unexpandable(host, path) {
            self.state.flash_error(format!("tab: {why}"));
            return;
        }
        let path = match path {
            "" => PathBuf::from("~"),
            _ if path.starts_with(['/', '~']) => PathBuf::from(path),
            _ => Path::new("~").join(path),
        };
        let on = self.state.far_folder();
        if on.as_ref().is_some_and(|(on, _)| on == host) {
            return self.open_in_far_folder(host, &path, command);
        }
        let shown = spyc_jar::clean::shown_name(host);
        if let Some(command) = self.without_a_file(command, &shown) {
            self.open_remote_tab(host, &command, Some(&path));
        }
    }

    /// A tab in `folder` of this machine.
    fn open_in_folder_here(&mut self, folder: &Path, command: &str) {
        let command = if self.state.far_folder().is_some() {
            self.without_a_file(command, "this machine")
        } else {
            match self.state.expand_selection_percent_in(command, folder) {
                Ok(command) => Some(command),
                Err(e) => {
                    self.state.flash_error(e.to_string());
                    None
                }
            }
        };
        if let Some(command) = command {
            self.open_pane_tab_in(&command, folder);
        }
    }

    /// `command` for a tab on `there`, another machine than the column's. `None`,
    /// and it is said, where a `%` names a file of the column's.
    fn without_a_file(&mut self, command: &str, there: &str) -> Option<String> {
        let plain = names_no_file(command);
        if plain.is_none() {
            let on = self.state.far_folder().map_or_else(
                || "this machine".to_string(),
                |(host, _)| spyc_jar::clean::shown_name(&host),
            );
            self.state.flash_error(format!(
                "% names a file on {on}, which a tab on {there} can't have"
            ));
        }
        plain
    }

    /// The active project's own directory on `host`, by the host's `map`.
    pub(super) fn project_on(&self, host: &str) -> Option<PathBuf> {
        let project = self.state.active_project();
        let here = project.home.as_deref().unwrap_or(&project.start_dir);
        let map = project.config.remote.maps.get(host)?;
        map.to_remote(here).map(PathBuf::from)
    }

    /// Have a script's `action` start on this machine what the user's key would
    /// start where the column is. Whether it did.
    pub(in crate::app) fn script_opens_here(&mut self, action: &Action) -> bool {
        let editing = self.state.active_project().focus == super::state::Focus::Overlay;
        let opens = *action == Action::ResumePane && !editing && self.state.far_folder().is_some();
        if opens {
            self.open_built_pane_tab(RESUME);
        }
        opens
    }

    /// Refuse a script's `:tab` that names no host, as in a column on this machine.
    /// Whether `line` is one.
    pub(in crate::app) fn script_opens_no_tab_there(&mut self, line: &str) -> bool {
        let (name, args) = crate::app::command_table::split_name_args(line.trim());
        let refused = name == "tab" && !args.trim().starts_with('@');
        if refused {
            self.state.flash_error(USAGE);
        }
        refused
    }
}

/// `command` with each `%%` a plain `%`; `None` when a `%` is left that stands for
/// the selection.
fn names_no_file(command: &str) -> Option<String> {
    let parts: Vec<&str> = command.split("%%").collect();
    (!parts.iter().any(|part| part.contains('%'))).then(|| parts.join("%"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_question_names_the_host_and_the_folder_in_forty_columns() {
        let named = |folder: &str| named("studio", Path::new(folder), Some("/home/me"));
        for (folder, says) in [
            ("/home/me/src/x", "studio:~/src/x"),
            ("/home/me", "studio:~"),
            ("/home/meg/x", "studio:/home/meg/x"),
            ("/", "studio:/"),
            (
                "/home/me/src/a-long-name/of-a-folder/that-goes-on",
                "studio:…/of-a-folder/that-goes-on",
            ),
        ] {
            assert_eq!(named(folder), says);
        }
        assert!(!named("/a\nb\u{1b}").contains(['\n', '\u{1b}']));
        let unknown = super::named("studio", Path::new("/home/me/x"), None);
        assert_eq!(unknown, "studio:/home/me/x");
    }

    #[test]
    fn a_percent_that_names_a_file_is_told_from_a_plain_one() {
        for (command, says) in [
            ("claude", Some("claude")),
            ("date +%%s", Some("date +%s")),
            ("vim %", None),
            ("vim %%%", None),
        ] {
            assert_eq!(names_no_file(command).as_deref(), says, "{command}");
        }
    }
}
