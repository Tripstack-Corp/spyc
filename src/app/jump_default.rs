//! `J`'s default: the newest path the active pane printed, offered dimmed in
//! the empty `jump to:` prompt so a bare Enter goes there. The pane text is
//! read on the loop (`Effect::ReadPaneText`), but picking the path `stat`s
//! every candidate, and one on a dead mount — or under macOS's `/net`
//! automounter — can block for seconds. So that half runs on a worker, and
//! the prompt opens without waiting for it.

use std::path::{Path, PathBuf};

use super::landing::spawn_worker;
use super::navigate::Sought;
use super::{App, Mode, PromptKind, Wake};

/// What one `J` default request found.
pub(super) struct JumpDefaultAnswer {
    /// Which request this answers (`Latest::jump_default`).
    seq: u64,
    /// The path to offer, `~`-abbreviated, or `<host>:<path>` for one on
    /// another host; `None` when the pane named none that exists. In a column
    /// that is on a host one of this machine's has a colon in front, which is
    /// how it is typed there. An error when the worker stopped, or none could
    /// be started.
    path: Result<Option<String>, String>,
}

impl App {
    /// Resolve the default off-thread from `lines`, already cut to what the
    /// agent printed. Each request supersedes any still in flight, so a slow
    /// one can't land in a later prompt.
    pub(super) fn spawn_jump_default(&mut self, lines: Vec<String>, pane_cwd: PathBuf) {
        self.runtime.latest.jump_default += 1;
        let seq = self.runtime.latest.jump_default;
        let col = self.state.cur();
        let col_is_far = col.is_far();
        let column_dir = col.listing.dir.clone();
        let column_root = col.git_cache.current_repo_root.clone();
        let project_home = self.state.active_project().home.clone();
        let results = self
            .runtime
            .jump_default_results
            .sender(self.runtime.pane_wake_tx.clone(), Wake::JumpDefault);
        // In a tab on another host the path is that host's, and so is the look.
        let (far, wanted, lines) = if self.active_far_host().is_some() {
            let (seek, wanted) = self.far_seek(Sought::Newest(lines)).unzip();
            (seek, wanted, Vec::new())
        } else {
            (None, None, lines)
        };
        self.runtime.latest.jump_wanted = wanted;
        let colon = if col_is_far { ":" } else { "" };
        let here = move |path: &Path| format!("{colon}{}", crate::paths::display_tilde(path));
        let work = move || {
            if let Some(seek) = far {
                let path = Ok(seek.offer(here));
                return JumpDefaultAnswer { seq, path };
            }
            let bases = super::navigate::path_ref_bases(
                &pane_cwd,
                &column_dir,
                column_root.as_deref(),
                project_home.as_deref(),
            );
            let path = super::navigate::find_path_ref(&lines, &bases).map(|r| here(&r.path));
            JumpDefaultAnswer {
                seq,
                path: Ok(path),
            }
        };
        spawn_worker(results, work, move |why| JumpDefaultAnswer {
            seq,
            path: Err(why),
        });
    }

    /// Hand the newest request's answer to the `J` prompt, if one is still
    /// open. Drained every pre-recv scan, so the landing never holds a stale
    /// answer for a later prompt. Returns whether the frame changed.
    pub(crate) fn apply_jump_defaults(&mut self) -> bool {
        if !matches!(&self.state.mode, Mode::Prompting(p) if matches!(p.kind, PromptKind::Jump)) {
            self.runtime.latest.jump_wanted = None;
        }
        let landed = self.runtime.jump_default_results.drain();
        let latest = self.runtime.latest.jump_default;
        let Some(answer) = landed.into_iter().find(|a| a.seq == latest) else {
            return false;
        };
        let found = match answer.path {
            Ok(Some(found)) => found,
            Ok(None) => return false,
            Err(why) => {
                self.state.flash_error(format!("J: {why}"));
                return true;
            }
        };
        match &mut self.state.mode {
            Mode::Prompting(p) if matches!(p.kind, PromptKind::Jump) => {
                p.suggestion = Some(found);
                true
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Prompt;

    fn app_in_jump_prompt() -> App {
        let mut app = App::test_app(std::env::temp_dir());
        app.state.mode = Mode::Prompting(Prompt::shell(PromptKind::Jump, "jump to: "));
        app
    }

    fn land(app: &App, seq: u64, found: Option<&str>) {
        app.runtime.jump_default_results.land(JumpDefaultAnswer {
            seq,
            path: Ok(found.map(String::from)),
        });
    }

    fn suggestion(app: &App) -> Option<&str> {
        match &app.state.mode {
            Mode::Prompting(p) => p.suggestion.as_deref(),
            Mode::Normal => None,
        }
    }

    #[test]
    fn the_newest_answer_reaches_the_open_prompt() {
        let mut app = app_in_jump_prompt();
        app.runtime.latest.jump_default = 2;
        land(&app, 2, Some("~/src/spyc/Cargo.toml"));
        land(&app, 1, Some("/tmp/old"));
        assert!(app.apply_jump_defaults());
        assert_eq!(suggestion(&app), Some("~/src/spyc/Cargo.toml"));
    }

    /// `J`, `Esc`, `J`: the first request's answer belongs to a prompt that's
    /// gone, even when it lands after the second.
    #[test]
    fn a_superseded_answer_is_dropped() {
        let mut app = app_in_jump_prompt();
        app.runtime.latest.jump_default = 2;
        land(&app, 1, Some("/tmp/old"));
        assert!(!app.apply_jump_defaults());
        assert_eq!(suggestion(&app), None);
        assert!(app.runtime.jump_default_results.is_empty());
    }

    #[test]
    fn an_answer_after_the_prompt_closed_is_dropped() {
        let mut app = App::test_app(std::env::temp_dir());
        app.runtime.latest.jump_default = 1;
        land(&app, 1, Some("/tmp/x"));
        assert!(!app.apply_jump_defaults());
        assert!(matches!(app.state.mode, Mode::Normal));
    }

    #[test]
    fn no_path_found_leaves_the_prompt_bare() {
        let mut app = app_in_jump_prompt();
        app.runtime.latest.jump_default = 1;
        land(&app, 1, None);
        assert!(!app.apply_jump_defaults());
        assert_eq!(suggestion(&app), None);
    }
}
