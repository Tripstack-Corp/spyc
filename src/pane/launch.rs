//! Starting a pane: its program on a PTY of spyc's own, or in a jar when the
//! tab asks for one, with the environment every pane's program gets.

use std::path::Path;

use super::in_hand::{ParserThread, Parses};
use super::pty_host::{PtyHost, PtySpec};

use super::{Pane, PaneEngine, PaneWake, engine, jar};

/// What a pane tab runs, where, and whether in a jar.
pub struct Launch<'a> {
    pub command: &'a str,
    pub rows: u16,
    pub cols: u16,
    pub cwd: &'a Path,
    pub context_path: &'a Path,
    pub extra_env: &'a [(&'a str, &'a str)],
    /// The project's `:setenv` variables.
    pub project_env: &'a [(String, String)],
    /// The shell that runs the command in place of the project's `$SHELL`:
    /// see `PtySpec::shell`.
    pub shell: Option<&'a str>,
    /// The tab's SSH agent link (`super::ssh_agent`), its `SSH_AUTH_SOCK`.
    pub ssh_agent: Option<&'a Path>,
    pub jar: Option<jar::Spec>,
    /// The jar the tab's record names: see `PtySpec::record`.
    pub record: Option<&'a Path>,
    /// That jar as a process, when the record names it.
    pub record_process: Option<jar::JarProcess>,
    /// The program the tab had before, which must have ended before this
    /// one starts (`super::earlier`).
    pub earlier: super::earlier::Earlier,
    /// What the tab knows of what this start starts (`super::earlier::Forget`).
    pub forget: super::earlier::Forget,
}

/// The engine a pane starts with: its jar's `snapshot` when it was taken
/// back, then whether its last pane knew pastes to be `marked`, which is newer
/// than the snapshot; what the replay says comes after it.
fn starting_engine(
    snapshot: Option<&spyc_jar::proto::Snapshot>,
    marked: Option<bool>,
    (rows, cols): (u16, u16),
) -> PaneEngine {
    let mut engine = match snapshot {
        Some(snapshot) => jar::snapshots::engine_from(snapshot, (rows, cols)),
        None => <PaneEngine as engine::Engine>::new(rows, cols, 10_000),
    };
    if let Some(on) = marked {
        engine::Engine::process(&mut engine, super::paste::mode(on));
    }
    engine
}

impl Pane {
    /// Spawn `command` in a fresh pty of `rows × cols`, with `cwd` as
    /// the working directory. `context_path` points at *App's* live
    /// context file (the one the main loop writes to) so the child's
    /// `SPYC_CONTEXT` always resolves to a real file regardless of
    /// where the pane itself spawns — App writes one canonical file
    /// (`context::process_context_path`), but a pane can spawn in any
    /// subdir, and recomputing from `cwd` would point at a path nobody
    /// writes. Tests' spawn: a project's tab or overlay goes through
    /// [`Self::launch`] with its `:setenv` variables.
    #[cfg(test)]
    pub fn spawn(
        command: &str,
        rows: u16,
        cols: u16,
        cwd: &Path,
        context_path: &Path,
        wake: PaneWake,
    ) -> anyhow::Result<Self> {
        Self::spawn_with_env(command, rows, cols, cwd, context_path, &[], wake)
    }

    #[cfg(test)]
    pub fn spawn_with_env(
        command: &str,
        rows: u16,
        cols: u16,
        cwd: &Path,
        context_path: &Path,
        extra_env: &[(&str, &str)],
        wake: PaneWake,
    ) -> anyhow::Result<Self> {
        Self::launch(
            Launch {
                command,
                rows,
                cols,
                cwd,
                context_path,
                extra_env,
                project_env: &[],
                shell: None,
                ssh_agent: None,
                jar: None,
                record: None,
                record_process: None,
                earlier: super::earlier::Earlier::None,
                forget: crate::pane::earlier::Forget::default(),
            },
            wake,
        )
    }

    /// Spawn a pane as `launch` describes: in a jar when it asks for one and
    /// one can be started.
    pub fn launch(launch: Launch, wake: PaneWake) -> anyhow::Result<Self> {
        let Launch {
            command,
            rows,
            cols,
            cwd,
            context_path,
            extra_env,
            project_env,
            shell,
            ssh_agent,
            jar,
            record,
            record_process,
            earlier,
            forget,
        } = launch;
        // Pane env: tell child processes (e.g. Claude CLI's MCP server)
        // where this spyc instance's context file lives, and advertise
        // truecolor support so apps that negotiate it (bat, fzf, delta,
        // …) don't silently downgrade to 256-colour. TERM=xterm-256color
        // alone doesn't signal 24-bit; COLORTERM=truecolor is the de
        // facto standard pair.
        let context_str = context_path.to_string_lossy().into_owned();
        let mut env: Vec<(&str, &str)> = Vec::with_capacity(extra_env.len() + 2);
        env.push((crate::context::CONTEXT_ENV_VAR, context_str.as_str()));
        env.push(("COLORTERM", "truecolor"));
        env.extend(extra_env.iter().copied());
        let agent = ssh_agent.map(|a| a.to_string_lossy().into_owned());
        if let Some(agent) = &agent {
            env.push(("SSH_AUTH_SOCK", agent.as_str()));
        }

        // Had before the program starts or is taken back, as is its reader's.
        let thread = ParserThread::start()?;
        let watch = jar.as_ref().and_then(|j| j.watch.as_ref());
        let marked = watch.and_then(jar::Watch::pastes_marked);
        let mut host = PtyHost::spawn(PtySpec {
            command,
            rows,
            cols,
            cwd,
            env: &env,
            project_env,
            shell,
            term: "xterm-256color",
            // Send SIGWINCH right after spawn so rc-file shells
            // (p10k / oh-my-zsh) re-query the pty size and render
            // their first prompt at the right geometry.
            nudge_winch: true,
            debug_dump: std::env::var("SPYC_PTY_DEBUG").is_ok(),
            // Interactive pane: exec the agent so it replaces the rc-sourcing
            // shell (no job-control wrapper to fight `^z` suspend/resume).
            exec_replace: true,
            capture_launch_env: !extra_env.is_empty(),
            jar,
            record,
            record_process,
            earlier,
            forget,
            keep_unfinished: true,
        })?;
        // #2050: the guard `PtyHost::spawn` armed on a jar this start started,
        // on until the pane is made: a start that fails or panics drops it,
        // which tells that jar to end.
        let unfinished = host.take_unfinished();
        if host.jarred() {
            spyc_jar::panic_at::reached(spyc_jar::panic_at::Point::TuiStart);
        }
        #[cfg(test)]
        stops::reached(command);
        // A program taken back from its jar: its pane starts from the jar's
        // snapshot, and the replay brings it up to date; the jar says, when it
        // answers, who turned the kitty keyboard flags in force on.
        let size = host.last_size;
        let (snapshot, kitty_owner) = host.take_adoption().map_or((None, None), |a| {
            let _ = a.kitty_wake.set(std::sync::Arc::clone(&wake));
            (a.snapshot, Some(a.kitty_owner))
        });
        let parser = starting_engine(snapshot.as_ref(), marked, size);
        let mut pane = Self::adopt_on(thread, host, parser, wake);
        pane.kitty_owner_asked = kitty_owner;
        pane.guard_pastes(command);
        pane.host.finish_start(unfinished);
        Ok(pane)
    }

    /// A pane around `jar`, a jar on another host this spyc has just become
    /// the owner of, or a stand-in for one, running `command`; `marked`, whether
    /// its program wants pastes marked, when the pane before it knew. `thread` is
    /// had before the host is asked for anything.
    pub fn on_its_host(
        thread: ParserThread,
        jar: jar::Jarred,
        command: &str,
        (rows, cols): (u16, u16),
        marked: Option<bool>,
        wake: PaneWake,
    ) -> anyhow::Result<Self> {
        let mut host = PtyHost::around_jar(jar, (rows, cols))?;
        let (snapshot, kitty_owner) = host.take_adoption().map_or((None, None), |a| {
            let _ = a.kitty_wake.set(std::sync::Arc::clone(&wake));
            (a.snapshot, Some(a.kitty_owner))
        });
        let parser = starting_engine(snapshot.as_ref(), marked, (rows, cols));
        let mut pane = Self::adopt_on(thread, host, parser, wake);
        pane.kitty_owner_asked = kitty_owner;
        pane.guard_pastes(command);
        Ok(pane)
    }

    /// A stand-in, watched by the worker `start` starting its tab.
    #[must_use]
    pub fn started_by(mut self, start: jar::Watch) -> Self {
        self.start = Some(start);
        self
    }

    /// Whether this is the stand-in of the start `start` watches, still
    /// starting: a landing lands only there, never on a later start in its
    /// tab's place (#1792).
    pub fn stands_in_for(&self, start: &jar::Watch) -> bool {
        self.starting && self.start.as_ref().is_some_and(|own| own.same_start(start))
    }

    /// The jar whose program this stand-in's restart has told to end, its
    /// end not yet seen.
    pub fn restart_told_to_end(&self) -> Option<std::path::PathBuf> {
        self.start
            .as_ref()
            .filter(|_| self.starting)
            .and_then(jar::Watch::told_to_end_at)
    }

    /// The program this stand-in's restart was to end first and never saw
    /// end, so started nothing in its place (#2025).
    pub fn restart_left(&self) -> Option<jar::JarProcess> {
        self.start
            .as_ref()
            .filter(|_| self.starting)
            .and_then(jar::Watch::unended)
    }

    /// Whether this stand-in's start found the program its tab had ended, or
    /// that it had none (#1851).
    pub fn start_found_ended(&self) -> bool {
        self.start
            .as_ref()
            .filter(|_| self.starting)
            .is_some_and(jar::Watch::has_found_ended)
    }

    /// Whether this stand-in's start goes ahead once the jar its program had,
    /// which has ended, is gone.
    pub(crate) fn starts_once_its_jar_goes(&self) -> bool {
        self.start
            .as_ref()
            .filter(|_| self.starting)
            .is_some_and(jar::Watch::has_waited_for_its_jar)
    }

    /// Whether the exit of the program this stand-in's tab had was seen, by
    /// the tab or over its connection as its start went (#2532).
    pub fn start_saw_exit(&self) -> bool {
        self.start
            .as_ref()
            .filter(|_| self.starting)
            .is_some_and(jar::Watch::has_seen_exit)
    }

    /// A tab's stand-in pane, around `jar`'s stand-ins (`jar::starting_watched`,
    /// `jar::unstarted`): `starting` while the tab's jar starts or is taken
    /// back.
    pub fn standing_in(
        jar: jar::Jarred,
        starting: bool,
        (rows, cols): (u16, u16),
        wake: PaneWake,
    ) -> anyhow::Result<Self> {
        let parses = Parses::around(&jar)?;
        let host = PtyHost::around_jar(jar, (rows, cols))?;
        let parser = <PaneEngine as engine::Engine>::new(rows, cols, 10_000);
        let mut pane = Self::adopt_parsing(parses, host, parser, wake);
        pane.starting = starting;
        Ok(pane)
    }
}

/// Starts that a test has stop where `tui.start` is, their program begun.
#[cfg(test)]
pub mod stops {
    use std::sync::{Mutex, PoisonError};

    static ASKED: Mutex<Vec<String>> = Mutex::new(Vec::new());

    /// The next start of `command` stops.
    pub fn ask(command: &str) {
        let mut asked = ASKED.lock().unwrap_or_else(PoisonError::into_inner);
        asked.push(command.to_string());
    }

    /// Whether the start asked for with `ask` was made, which is asked for no
    /// more.
    pub fn made(command: &str) -> bool {
        let mut asked = ASKED.lock().unwrap_or_else(PoisonError::into_inner);
        let before = asked.len();
        asked.retain(|c| c != command);
        asked.len() == before
    }

    pub(super) fn reached(command: &str) {
        let mut asked = ASKED.lock().unwrap_or_else(PoisonError::into_inner);
        let at = asked.iter().position(|c| command.contains(c.as_str()));
        let stops = at.map(|at| asked.swap_remove(at)).is_some();
        drop(asked);
        assert!(!stops, "a start that stops, as its test asked");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine::{Engine as _, TerminalScreen as _};
    use spyc_jar::proto::{SNAPSHOT_VT, Snapshot};

    /// Whether a pane taken back marks pastes: as its last pane knew, on or
    /// off, over what its jar's snapshot says, which is older.
    #[test]
    fn a_pane_taken_back_marks_pastes_as_its_last_one_knew() {
        let size = (24, 80);
        let snapshot = |on: bool| {
            let mut engine = PaneEngine::new(size.0, size.1, 100);
            engine.process(super::super::paste::mode(on));
            let binary = engine.encode_snapshot().expect("a snapshot");
            Snapshot {
                format: SNAPSHOT_VT,
                offset: 0,
                rows: size.0,
                cols: size.1,
                blob: PaneEngine::portable_from_binary(&binary, 100).expect("its portable form"),
            }
        };
        for (said, knew, marks) in [
            (Some(true), None, true),
            (Some(true), Some(false), false),
            (Some(false), Some(true), true),
            (None, Some(true), true),
            (None, None, false),
        ] {
            let snapshot = said.map(snapshot);
            let engine = starting_engine(snapshot.as_ref(), knew, size);
            assert_eq!(
                engine.screen().bracketed_paste(),
                marks,
                "the snapshot said {said:?}, the last pane knew {knew:?}"
            );
        }
    }
}
