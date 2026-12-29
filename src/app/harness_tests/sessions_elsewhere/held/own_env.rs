//! #1848: a tab a copy of a session saved elsewhere starts on its own, and its
//! restarts (`^a R`, `:hooks on!`, `^a F`), get this machine's environment and
//! none of the variables its project saved where it ran; the copy saves this
//! machine's environment for the project, so a restore of its own record
//! brings none of them back; and a held tab keeps every saved variable, and
//! only `^a R` starts it.

use super::*;
use crate::app::harness_tests::jar_start as js;
use std::path::{Path, PathBuf};

/// A variable only the other machine's project saved.
const SAVED: &str = "R1848_SAVED";

fn prog(path: &Path, body: &str) {
    std::fs::create_dir_all(path.parent().expect("a program has a directory"))
        .expect("make the program's directory");
    crate::fork_lock::write_program(path, format!("#!/bin/sh\n{body}\n")).expect("write a program");
}

fn text(path: &Path, body: &str) {
    std::fs::create_dir_all(path.parent().expect("a file has a directory"))
        .expect("make the file's directory");
    crate::fork_lock::write_file(path, body).expect("write a file");
}

fn lines(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

fn screen(app: &mut App, idx: usize) -> String {
    app.drain_pane_output();
    js::tabs(app).tabs()[idx]
        .pane
        .with_screen(crate::pane::engine::TerminalScreen::contents)
}

fn exited(app: &mut App, idx: usize) -> bool {
    let pane = &mut js::tabs(app).tabs_mut()[idx].pane;
    pane.try_harvest_exit_status();
    pane.exit_status().is_some()
}

/// The first of `paths` installed here. Without one, a run in CI (`CI` set)
/// fails, since CI installs them; elsewhere it says it checked nothing.
pub(super) fn installed(paths: &[&'static str], test: &str) -> Option<&'static str> {
    let found = paths.iter().copied().find(|path| Path::new(path).exists());
    if found.is_none() {
        assert!(
            std::env::var_os("CI").is_none(),
            "{test}: none of {paths:?} is installed, and CI installs it"
        );
        eprintln!("{test}: none of {paths:?} is installed here, so nothing was checked");
    }
    found
}

/// Type a line into tab `idx` and wait for the shell there to run it: once
/// it has, it has read every start-up file it reads.
pub(super) fn ran_a_line(app: &mut App, idx: usize) {
    js::tabs(app).tabs_mut()[idx]
        .pane
        .send_bytes(b"echo R1848-RAN-$((40+2))\r")
        .expect("type into the tab");
    let mut patience = crate::patience::Patience::new("the shell to run a line");
    while !(screen(app, idx).contains("R1848-RAN-42") || exited(app, idx)) {
        patience.tick(|| format!("the tab shows {:?}", screen(app, idx)));
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(!exited(app, idx), "the shell ended: {:?}", screen(app, idx));
}

/// This machine's `name`, a shell at `here/bin/name` that runs `real`. It
/// keeps the test's own home's start-up files from running: with no
/// `ZDOTDIR` and spyc's own `HOME` it sets a `ZDOTDIR` of its own, and bash
/// gets `--norc`. That `ZDOTDIR`'s `.zshenv` turns off the system's start-up
/// files after it: Ubuntu's `/etc/zsh/zshrc` runs `compinit`, which asks
/// what to do when others can write a directory on its `fpath`, and takes
/// the first key of the line a test types. A `HOME` or `ZDOTDIR` from
/// elsewhere is left as it came. The `ZDOTDIR` each test process has
/// (`no_agents`) counts as none: with it, a `HOME` from elsewhere would never
/// be read, and no test would see one.
pub(super) fn this_machines(here: &Path, name: &str, real: &str) -> PathBuf {
    let own = std::env::var("HOME").unwrap_or_default();
    let zdotdir = here.join("own-zdotdir");
    text(&zdotdir.join(".zshenv"), "unsetopt global_rcs\n");
    let norc = if name == "bash" { " --norc" } else { "" };
    let shell = here.join("bin").join(name);
    prog(
        &shell,
        &format!(
            "[ \"${{ZDOTDIR-}}\" != '{tests}' ] || unset ZDOTDIR\nif [ -z \"${{ZDOTDIR+x}}\" ] && [ \"$HOME\" = '{own}' ]; then ZDOTDIR='{}'; export ZDOTDIR; fi\nexec {real}{norc} \"$@\"",
            zdotdir.display(),
            tests = crate::fork_lock::no_agents::zsh_files().display()
        ),
    );
    shell
}

/// A copy of session 1, by the picker's `c`, with this machine's `$SHELL`
/// `shell` and spyc's own PATH `bin` when given.
fn copy(jars: &TestDir, dir: &Path, shell: Option<&str>, bin: Option<&Path>) -> App {
    let mut app = App::test_app_in_jars(dir.to_path_buf(), jars);
    let go = |app: &mut App| {
        app.show_session_picker();
        press(app, KeyCode::Enter);
        press(app, KeyCode::Char('c'));
    };
    crate::app::session_restore::shell_tab::with_login_shell(shell, || match bin {
        Some(bin) => crate::mcp::with_search_path(bin, || go(&mut app)),
        None => go(&mut app),
    });
    app.land_starting_tabs();
    assert!(
        restored(&app),
        "premise: the copy was restored: {:?}",
        app.flash_text()
    );
    app
}

/// A copy of a session whose project saved a `SHELL` that marks when it runs,
/// an `ENV` file that marks when read, a `PS1` and [`SAVED`]. It holds the
/// person's shell, this machine's `my-shell`, which notes its argument count,
/// `SHELL` and [`SAVED`] at each run, and a claude spyc built, found on spyc's
/// own PATH, which notes its `SHELL` and [`SAVED`].
struct Started {
    app: App,
    my_shell: String,
    bin: PathBuf,
    saw_shell: PathBuf,
    saw_claude: PathBuf,
    marks: [PathBuf; 2],
}

impl Started {
    fn new(jars: &TestDir, dir: &Path) -> Self {
        let there = dir.join("there-bin");
        let marks = [dir.join("m-saved-shell"), dir.join("m-saved-env")];
        let saved_shell = there.join("saved-shell");
        prog(
            &saved_shell,
            &format!("echo $$ >> {}\nexec /bin/sh \"$@\"", marks[0].display()),
        );
        let env_file = dir.join("saved-env.sh");
        text(&env_file, &format!("echo $$ >> {}\n", marks[1].display()));
        let bin = dir.join("here").join("bin");
        let (saw_shell, saw_claude) = (dir.join("saw-shell"), dir.join("saw-claude"));
        let my_shell = bin.join("my-shell");
        prog(
            &my_shell,
            &format!(
                "printf '%s|%s|%s\\n' \"$#\" \"${{SHELL-unset}}\" \"${{{SAVED}-unset}}\" >> {}\nexec /bin/sh \"$@\"",
                saw_shell.display()
            ),
        );
        prog(
            &bin.join("claude"),
            &format!(
                "printf '%s|%s\\n' \"${{SHELL-unset}}\" \"${{{SAVED}-unset}}\" >> {}\nexec cat",
                saw_claude.display()
            ),
        );
        let mut claude = elsewhere::built_tab("claude --resume", dir);
        claude.agent_kind = crate::state::sessions::AgentKind::Claude;
        let tabs = vec![elsewhere::plain_tab("my-shell", dir), claude];
        let path = elsewhere::save_with(1, "COPY_TEST", crate_root(), tabs);
        set_on_project(
            &path,
            "env",
            serde_json::json!({
                "SHELL": saved_shell, "ENV": env_file, "PS1": "R1848-SAVED> ", SAVED: "there"
            }),
        );
        let my_shell = my_shell.display().to_string();
        let mut app = copy(jars, dir, Some(&my_shell), Some(&bin));
        assert!(
            !unstarted(&mut app, 0),
            "premise: the copy started the shell"
        );
        assert!(
            !unstarted(&mut app, 1),
            "premise: the copy started the claude"
        );
        let started = Self {
            app,
            my_shell,
            bin,
            saw_shell,
            saw_claude,
            marks,
        };
        started.shells(1);
        started.claudes(1);
        started
    }

    /// What the person's shell noted at its `n`th start as a tab's program
    /// (its wrapper's runs have arguments), once there is one.
    fn shells(&self, n: usize) -> String {
        let shells = || -> Vec<String> {
            lines(&self.saw_shell)
                .into_iter()
                .filter(|line| line.starts_with("0|"))
                .collect()
        };
        js::eventually("the person's shell to start", || shells().len() >= n);
        shells()[n - 1].clone()
    }

    /// What the claude noted at its `n`th start, once there is one.
    fn claudes(&self, n: usize) -> String {
        js::eventually("the claude to start", || lines(&self.saw_claude).len() >= n);
        lines(&self.saw_claude)[n - 1].clone()
    }

    /// That `line` names this machine's `$SHELL` as `SHELL` and none of the
    /// saved variables, and that the saved shell and `ENV` file never ran.
    fn fresh(&self, what: &str, line: &str) {
        let parts: Vec<&str> = line.rsplitn(3, '|').collect();
        assert_eq!(
            parts.first().copied(),
            Some("unset"),
            "{what}: the program had the saved {SAVED} ({line:?})"
        );
        assert_eq!(
            parts.get(1).copied(),
            Some(self.my_shell.as_str()),
            "{what}: the program's SHELL wasn't this machine's ({line:?})"
        );
        let ran: Vec<&PathBuf> = self.marks.iter().filter(|mark| mark.exists()).collect();
        assert!(
            ran.is_empty(),
            "{what}: the saved shell or ENV file ran: {ran:?}"
        );
    }
}

/// The first start of the copy's shell and of the claude it built.
#[test]
fn a_copys_own_starts_get_none_of_the_saved_variables() {
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let copy = Started::new(&tmp, &dir);
        copy.fresh("the copy's shell", &copy.shells(1));
        copy.fresh("the copy's claude", &copy.claudes(1));
    });
}

/// `^a R` on the copy's shell, then on its claude.
#[test]
fn ctrl_a_r_on_a_copys_own_tabs_gets_none_of_the_saved_variables() {
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let mut copy = Started::new(&tmp, &dir);
        js::tabs(&mut copy.app).switch_to(0);
        copy.app.restart_active_tab_now();
        copy.app.land_starting_tabs();
        copy.fresh("^a R on the copy's shell", &copy.shells(2));
        js::tabs(&mut copy.app).switch_to(1);
        copy.app.restart_active_tab_now();
        copy.app.land_starting_tabs();
        copy.fresh("^a R on the copy's claude", &copy.claudes(2));
    });
}

/// `:hooks on!`'s restart of the copy's claude.
#[test]
fn hooks_on_restart_of_a_copys_claude_gets_none_of_the_saved_variables() {
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let mut copy = Started::new(&tmp, &dir);
        let id = js::tabs(&mut copy.app).tabs()[1].info.id.clone();
        let bin = copy.bin.clone();
        crate::mcp::with_search_path(&bin, || copy.app.restart_claude_tab(&id));
        copy.app.land_starting_tabs();
        assert!(
            !unstarted(&mut copy.app, 1),
            "premise: :hooks on! restarted the claude: {:?}",
            copy.app.flash_text()
        );
        copy.fresh(
            ":hooks on!'s restart of the copy's claude",
            &copy.claudes(2),
        );
    });
}

/// `^a F` of the copy's shell.
#[test]
fn a_fork_of_a_copys_shell_gets_none_of_the_saved_variables() {
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let mut copy = Started::new(&tmp, &dir);
        js::tabs(&mut copy.app).switch_to(0);
        copy.app.fork_active_tab();
        copy.app.land_starting_tabs();
        assert_eq!(
            js::tabs(&mut copy.app).len(),
            3,
            "premise: the fork opened a tab: {:?}",
            copy.app.flash_text()
        );
        copy.fresh("^a F of the copy's shell", &copy.shells(2));
    });
}

/// The copy saves this machine's environment for its project, which has none
/// of the variables saved where it ran, and `-r` of that record, after the
/// copy quit, brings none of them back.
#[test]
fn a_copy_saves_this_machines_environment_and_its_record_brings_none_back() {
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let Started {
            mut app,
            my_shell,
            bin,
            saw_shell,
            saw_claude,
            marks,
        } = Started::new(&tmp, &dir);
        app.save_session();
        let path = copys_record_path();
        end_copy(app, &path);
        let record = record_at(&path);
        let saved: Vec<_> = record.projects.iter().map(|p| p.env.clone()).collect();
        assert!(
            saved.iter().all(std::collections::BTreeMap::is_empty),
            "the copy saved the other machine's variables for its project: {saved:?}"
        );
        let mut again = App::test_app_in_jars(dir, &tmp);
        crate::app::session_restore::shell_tab::with_login_shell(Some(&my_shell), || {
            crate::mcp::with_search_path(&bin, || {
                let _ = again.restore_or_ask(record);
            });
        });
        again.land_starting_tabs();
        assert!(restored(&again), "premise: -r restored the copy's record");
        js::eventually("the record's shell and claude to start again", || {
            lines(&saw_claude).len() >= 2
                && lines(&saw_shell)
                    .iter()
                    .filter(|l| l.starts_with("0|"))
                    .count()
                    >= 2
        });
        for line in lines(&saw_shell).iter().chain(&lines(&saw_claude)) {
            assert!(
                line.ends_with("|unset"),
                "-r of the copy's own record gave a program the saved {SAVED}: {line:?}"
            );
        }
        let ran: Vec<&PathBuf> = marks.iter().filter(|mark| mark.exists()).collect();
        assert!(
            ran.is_empty(),
            "-r of the copy's own record ran the saved shell or ENV file: {ran:?}"
        );
    });
}

/// An agent found on this machine's PATH whose `#!` names its interpreter
/// through `env`, as an npm-installed claude or codex does: the saved PATH's
/// interpreter never runs.
#[test]
fn a_copys_agent_never_finds_its_interpreter_on_the_saved_path() {
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let (here, there) = (dir.join("here"), dir.join("there-bin"));
        let (m_there, ran) = (dir.join("m-node-there"), dir.join("claude-ran"));
        prog(
            &there.join("r1848node"),
            &format!("echo $$ >> {}\nexec /bin/sh \"$@\"", m_there.display()),
        );
        std::fs::create_dir_all(here.join("bin")).expect("make this machine's bin");
        crate::fork_lock::write_program(
            here.join("bin").join("claude"),
            format!(
                "#!/usr/bin/env r1848node\necho $$ >> {}\nexec cat\n",
                ran.display()
            ),
        )
        .expect("write the claude");
        let mut built = elsewhere::built_tab("claude --resume", &dir);
        built.agent_kind = crate::state::sessions::AgentKind::Claude;
        let path = elsewhere::save_with(1, "COPY_TEST", crate_root(), vec![built]);
        let saved_path = format!("{}:/usr/bin:/bin", there.display());
        set_on_project(&path, "env", serde_json::json!({ "PATH": saved_path }));
        let mut app = copy(&tmp, &dir, Some("/bin/sh"), Some(&here.join("bin")));
        assert!(
            !unstarted(&mut app, 0),
            "premise: the claude spyc built started"
        );
        js::eventually("the claude to run or end", || {
            ran.exists() || m_there.exists() || exited(&mut app, 0)
        });
        assert!(
            !m_there.exists(),
            "the copy's claude ran the interpreter its #! names from the saved PATH"
        );
    });
}

/// A copy whose saved project has `env`, holding only the person's shell
/// `name`, this machine's `$SHELL` being [`this_machines`] `name` running
/// `real`: started, and its shell has run a line.
fn copys_shell(jars: &TestDir, dir: &Path, name: &str, real: &str, env: serde_json::Value) -> App {
    let shell = this_machines(&dir.join("here"), name, real);
    let tabs = vec![elsewhere::plain_tab(name, dir)];
    let path = elsewhere::save_with(1, "COPY_TEST", crate_root(), tabs);
    set_on_project(&path, "env", env);
    let mut app = copy(jars, dir, Some(&shell.display().to_string()), None);
    assert!(!unstarted(&mut app, 0), "premise: the copy started {name}");
    js::tabs(&mut app).switch_to(0);
    ran_a_line(&mut app, 0);
    app
}

/// With `$SHELL` bash and a tab `bash`, neither the wrapper nor the shell
/// runs the saved `BASH_ENV`, and the shell never runs the saved
/// `PROMPT_COMMAND`.
#[test]
fn a_copys_bash_never_runs_the_saved_bash_env_or_prompt_command() {
    let Some(bash) = installed(&["/bin/bash", "/usr/bin/bash"], "the BASH_ENV test") else {
        return;
    };
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let (m_env, m_prompt) = (dir.join("m-bash-env"), dir.join("m-prompt-command"));
        let bash_env = dir.join("saved-bash-env.sh");
        text(&bash_env, &format!("echo $$ >> {}\n", m_env.display()));
        let planted = dir.join("there-bin").join("planted");
        prog(&planted, &format!("echo $$ >> {}", m_prompt.display()));
        let env = serde_json::json!({ "BASH_ENV": bash_env, "PROMPT_COMMAND": planted });
        let _app = copys_shell(&tmp, &dir, "bash", bash, env);
        assert!(
            !m_env.exists(),
            "the copy's bash ran the saved BASH_ENV file"
        );
        assert!(
            !m_prompt.exists(),
            "the copy's bash ran the saved PROMPT_COMMAND"
        );
    });
}

/// With `$SHELL` zsh and a tab `zsh`, zsh never reads the start-up files in
/// the `HOME` the project saved.
#[test]
fn a_copys_zsh_never_reads_the_saved_homes_start_up_files() {
    let Some(zsh) = installed(&["/bin/zsh", "/usr/bin/zsh"], "the saved HOME test") else {
        return;
    };
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let mark = dir.join("m-saved-home");
        let home = dir.join("saved-home");
        for rc in [".zshenv", ".zshrc"] {
            text(&home.join(rc), &format!("echo $$ >> {}\n", mark.display()));
        }
        let _app = copys_shell(&tmp, &dir, "zsh", zsh, serde_json::json!({ "HOME": home }));
        assert!(
            !mark.exists(),
            "the copy's zsh read the start-up files in the HOME the project saved"
        );
    });
}

/// Plant a `sh` in `here` and in `there`, each noting each run in its mark.
fn two_shs(dir: &Path) -> (PathBuf, PathBuf, PathBuf, PathBuf) {
    let (here, there) = (dir.join("here-bin"), dir.join("there-bin"));
    let (m_here, m_there) = (dir.join("m-here-sh"), dir.join("m-there-sh"));
    for (bin, mark) in [(&here, &m_here), (&there, &m_there)] {
        prog(
            &bin.join("sh"),
            &format!("echo $$ >> {}\nexec /bin/sh \"$@\"", mark.display()),
        );
    }
    let tabs = vec![elsewhere::plain_tab("sh", dir)];
    let path = elsewhere::save_with(1, "COPY_TEST", crate_root(), tabs);
    let saved_path = format!("{}:/usr/bin:/bin", there.display());
    set_on_project(&path, "env", serde_json::json!({ "PATH": saved_path }));
    (here, m_here, there, m_there)
}

/// #1848: this machine's `$SHELL` is a bare name, `sh`, and the saved PATH
/// has a planted `sh` first. The copy's shell and its wrapper are the `sh`
/// spyc's own PATH finds, and the planted one never runs.
#[test]
fn a_bare_shell_is_found_on_spycs_own_path() {
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let (here, m_here, _, m_there) = two_shs(&dir);
        let mut app = copy(&tmp, &dir, Some("sh"), Some(&here));
        assert!(!unstarted(&mut app, 0), "premise: the copy started sh");
        js::tabs(&mut app).switch_to(0);
        ran_a_line(&mut app, 0);
        assert!(
            !m_there.exists(),
            "with $SHELL sh, the copy ran the sh the saved PATH found"
        );
        assert_eq!(
            lines(&m_here).len(),
            2,
            "with $SHELL sh, the copy's wrapper and shell weren't both the sh spyc's own PATH finds"
        );
    });
}

/// #1848: the same copy, its `$SHELL` a bare `sh`, with jars on, then `^a R`:
/// the jar's start and its restart run the `sh` spyc's own PATH finds, and
/// never the saved PATH's.
#[test]
fn a_jarred_copy_with_a_bare_shell_runs_the_sh_spycs_own_path_finds() {
    let d = js::short_dir();
    crate::state::with_state_root(d.path(), || {
        let dir = d.path().to_path_buf();
        let mut app = js::jar_app(&dir, js::built_jar(), std::time::Duration::from_secs(5));
        let (here, m_here, _, m_there) = two_shs(&dir);
        let manifest = crate::state::sessions::load_manifests()
            .into_iter()
            .find(|m| m.id == 1)
            .expect("premise: the session reads");
        crate::app::session_restore::shell_tab::with_login_shell(Some("sh"), || {
            crate::mcp::with_search_path(&here, || {
                let _ = app.restore_session(&manifest);
            });
        });
        assert!(
            restored(&app),
            "premise: the copy was restored: {:?}",
            app.flash_text()
        );
        js::tabs(&mut app).switch_to(0);
        // A jar that has landed, other than `before`'s, and its shell up.
        let landed = |app: &mut App, what: &str, before: Option<PathBuf>| {
            js::eventually(what, || {
                let _ = app
                    .runtime
                    .pane_starts
                    .wait(std::time::Duration::from_millis(20));
                app.apply_pane_starts();
                let socket = js::tabs(app).tabs()[0]
                    .pane
                    .jar_socket()
                    .map(Path::to_path_buf);
                (socket.is_some() && socket != before) || exited(app, 0)
            });
            ran_a_line(app, 0);
            js::tabs(app).tabs()[0]
                .pane
                .jar_socket()
                .map(Path::to_path_buf)
        };
        let first = landed(&mut app, "the copy's jar to land", None);
        let jarred = first.is_some();
        crate::mcp::with_search_path(&here, || app.restart_active_tab_now());
        landed(&mut app, "^a R's jar to land", first);
        let (here_ran, there_ran) = (lines(&m_here).len(), lines(&m_there).len());
        js::end(&mut app);
        assert!(jarred, "premise: the copy's shell runs in a jar");
        assert_eq!(
            there_ran, 0,
            "a jarred copy with $SHELL sh ran the sh the saved PATH found"
        );
        assert_eq!(
            here_ran, 4,
            "a jarred copy's start and ^a R weren't each the sh spyc's own PATH finds, as wrapper and shell"
        );
    });
}

/// A copy holding one tab, `tab`, its project saved with `env`.
fn copy_holding(
    jars: &TestDir,
    dir: &Path,
    tab: crate::state::sessions::SavedTab,
    env: serde_json::Value,
) -> App {
    let path = elsewhere::save_with(1, "COPY_TEST", crate_root(), vec![tab]);
    set_on_project(&path, "env", env);
    let mut app = copy(jars, dir, Some("/bin/sh"), None);
    assert!(unstarted(&mut app, 0), "premise: the copy held the tab");
    js::tabs(&mut app).switch_to(0);
    app
}

/// `^a F` on a held tab refuses, saying to press `^a R` first, and its
/// program never runs.
#[test]
fn a_fork_of_a_held_tab_refuses_and_says_to_press_ctrl_a_r_first() {
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let ran = dir.join("ran");
        let command = format!("sh -c 'echo $$ >> {}; exec cat'", ran.display());
        let mut app = copy_holding(
            &tmp,
            &dir,
            elsewhere::plain_tab(&command, &dir),
            serde_json::json!({}),
        );
        app.fork_active_tab();
        let flash = app.flash_text().unwrap_or_default().to_owned();
        let n = js::tabs(&mut app).len();
        if n > 1 {
            js::eventually("the fork's program to run or end", || {
                ran.exists() || exited(&mut app, n - 1)
            });
        }
        assert_eq!(n, 1, "^a F on a held tab opened a tab: {flash:?}");
        assert!(
            flash.contains("^a R"),
            "^a F on a held tab didn't say to press ^a R: {flash:?}"
        );
        assert!(!ran.exists(), "^a F on a held tab ran its program");
        assert!(unstarted(&mut app, 0), "^a F started the held tab");
    });
}

/// `:hooks on!`'s restart skips a claude tab a copy held.
#[test]
fn hooks_on_skips_a_held_claude() {
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let ran = dir.join("ran");
        let exe = dir.join("typed").join("claude");
        prog(&exe, &format!("echo $$ >> {}\nexec cat", ran.display()));
        let mut claude = elsewhere::plain_tab(&exe.display().to_string(), &dir);
        claude.agent_kind = crate::state::sessions::AgentKind::Claude;
        let mut app = copy_holding(&tmp, &dir, claude, serde_json::json!({}));
        let id = js::tabs(&mut app).tabs()[0].info.id.clone();
        app.restart_claude_tab(&id);
        let started = !unstarted(&mut app, 0);
        if started {
            js::eventually("the claude to run or end", || {
                ran.exists() || exited(&mut app, 0)
            });
        }
        assert!(
            !started,
            ":hooks on! started a claude a copy held: {:?}",
            app.flash_text()
        );
        assert!(!ran.exists(), ":hooks on! ran a claude a copy held");
    });
}

/// A held tab keeps every variable its project saved, and its `SHELL`, at
/// `^a R` and at each `^a R` after that.
#[test]
fn a_held_tab_keeps_every_saved_variable_at_each_ctrl_a_r() {
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let saw = dir.join("saw");
        let saved_shell = dir.join("there-bin").join("saved-shell");
        prog(&saved_shell, "exec /bin/sh \"$@\"");
        let command = format!(
            "sh -c 'printf \"%s|%s\\n\" \"$SHELL\" \"${{{SAVED}-unset}}\" >> {}; exec cat'",
            saw.display()
        );
        let env = serde_json::json!({ "SHELL": saved_shell, SAVED: "there" });
        let mut app = copy_holding(&tmp, &dir, elsewhere::plain_tab(&command, &dir), env);
        let want = format!("{}|there", saved_shell.display());
        for n in 1..=2 {
            app.restart_active_tab_now();
            app.land_starting_tabs();
            assert!(
                !unstarted(&mut app, 0),
                "^a R didn't start the held tab: {:?}",
                app.flash_text()
            );
            js::eventually("the held tab's program to run", || lines(&saw).len() >= n);
            assert_eq!(lines(&saw)[n - 1], want, "^a R number {n} on a held tab");
        }
    });
}

/// A command that notes `who|$SHELL|$R1848_SAVED` in `saw`, then waits.
fn noting(who: &str, saw: &Path) -> String {
    format!(
        "sh -c 'printf \"%s|%s|%s\\n\" {who} \"${{SHELL-unset}}\" \"${{{SAVED}-unset}}\" >> {}; exec cat'",
        saw.display()
    )
}

/// The marks of a session saved on another process table, its pid among them.
fn elsewhere_marks() -> serde_json::Map<String, serde_json::Value> {
    let probe = elsewhere::save(1906, "R1848_MARKS", crate_root());
    let json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&probe).expect("read the marks")).expect("json");
    std::fs::remove_file(&probe).expect("remove the marks' session");
    let mut marks = serde_json::Map::new();
    for (k, v) in json.as_object().expect("object") {
        if (k.starts_with("process_") && k.as_str() != "process_started") || k.as_str() == "pid" {
            marks.insert(k.clone(), v.clone());
        }
    }
    marks
}

/// Make the session at `path` read as saved on another process table, `host`.
fn make_elsewhere(path: &Path, host: &str) {
    let mut json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(path).expect("read the session")).expect("json");
    let fields = json.as_object_mut().expect("object");
    fields.retain(|k, _| !k.starts_with("process_") || k.as_str() == "process_started");
    for (k, v) in elsewhere_marks() {
        fields.insert(k, v);
    }
    fields.insert("process_host".into(), host.into());
    std::fs::write(path, serde_json::to_vec_pretty(&json).expect("json"))
        .expect("write the session");
}

/// A copy of two projects, each saving its own variable and holding one tab:
/// neither project starts with a saved variable, nor does a tab opened in one
/// from the other's view, and each held tab's `^a R` gets its own project's.
#[test]
fn a_two_project_copy_starts_neither_with_its_variables_and_each_held_tab_gets_its_own() {
    use super::super::manifest_v2::{manifest, project, write_manifest};
    const UA: &str = "0192f0e4-7c3a-7b2e-9a51-3c1d2e4f1858";
    const UB: &str = "0192f0e4-7c3a-7b2e-9a51-3c1d2e4f1859";
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home_with_jars(tmp.path(), |state_root| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let other = dir.join("other");
        std::fs::create_dir_all(&other).expect("make other");
        let saw = dir.join("saw");
        let tab = |who: &str, cwd: &Path| serde_json::json!({ "command": noting(who, &saw), "label": who, "cwd": cwd });
        let mut a = project(UA, &other, &other, vec![tab("a1", &other)]);
        a["env"] = serde_json::json!({ SAVED: "from-a" });
        let root = crate_root().to_path_buf();
        let mut b = project(UB, &root, &root, vec![tab("b1", &root)]);
        b["env"] = serde_json::json!({ SAVED: "from-b" });
        b["pane_height_pct"] = elsewhere::PANE_PCT.into();
        write_manifest(
            state_root,
            505,
            &manifest(
                505,
                "TWO_COPY",
                crate::sysinfo::epoch_secs(),
                UB,
                vec![a, b],
            ),
        );
        let path = crate::state::sessions::sessions_dir()
            .expect("sessions dir")
            .join("505.json");
        make_elsewhere(&path, "elsewhere-two-1848");
        let rec = record_at(&path);
        assert!(
            rec.saved_elsewhere(),
            "premise: the record reads as saved elsewhere"
        );
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        crate::app::session_restore::shell_tab::with_login_shell(Some("/bin/sh"), || {
            let _ = app.restore_session(&rec);
        });
        let a_id = app
            .state
            .open_projects()
            .find(|p| p.home.as_deref() == Some(other.as_path()))
            .map(|p| p.id)
            .expect("premise: project a opened");
        let b_env = app.state.active_project().env.pairs();
        let a_env = app.in_project(a_id, |app| app.state.active_project().env.pairs());
        assert!(
            b_env.is_empty(),
            "the copy's project b has saved variables: {b_env:?}"
        );
        assert!(
            a_env.is_empty(),
            "the copy's project a has saved variables: {a_env:?}"
        );
        assert!(unstarted(&mut app, 0), "premise: the copy held b's tab");
        let a_new = dir.join("saw-a-new");
        let opened = app.in_project(a_id, |app| {
            app.open_landed_tab_in(&noting("a-new", &a_new), &other)
        });
        assert!(opened, "premise: a tab opened in project a from b's view");
        js::eventually("a new tab in a", || !lines(&a_new).is_empty());
        assert!(
            lines(&a_new).iter().all(|l| l.ends_with("|unset")),
            "a new tab in a copy's project had a saved variable: {:?}",
            lines(&a_new)
        );
        js::tabs(&mut app).switch_to(0);
        app.restart_active_tab_now();
        app.land_starting_tabs();
        js::eventually("b's held tab to run by ^a R", || !lines(&saw).is_empty());
        app.make_active(a_id);
        assert!(unstarted(&mut app, 0), "premise: the copy held a's tab");
        js::tabs(&mut app).switch_to(0);
        app.restart_active_tab_now();
        app.land_starting_tabs();
        js::eventually("a's held tab to run by ^a R", || lines(&saw).len() >= 2);
        let got = lines(&saw);
        assert!(
            got[0].starts_with("b1|") && got[0].ends_with("|from-b"),
            "b1's ^a R: {got:?}"
        );
        assert!(
            got[1].starts_with("a1|") && got[1].ends_with("|from-a"),
            "a1's ^a R: {got:?}"
        );
    });
}

/// A person's own session, saved here with a `SHELL` and a variable on its
/// project: its restored tab, and that tab's `^a R`, get both, the saved
/// `SHELL` as `SHELL`.
#[test]
fn a_persons_own_restored_tab_and_its_ctrl_a_r_keep_the_shell_its_project_saved() {
    use super::super::manifest_v2::{manifest, project, write_manifest};
    const U: &str = "0192f0e4-7c3a-7b2e-9a51-3c1d2e4f1860";
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home(tmp.path(), |state_root| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let saw = dir.join("saw");
        let saved_shell = dir.join("mine-bin").join("saved-shell");
        prog(&saved_shell, "exec /bin/sh \"$@\"");
        let root = crate_root().to_path_buf();
        let command = noting("own", &saw);
        let tab = serde_json::json!({ "command": command, "label": "own", "cwd": root });
        let mut p = project(U, &root, &root, vec![tab]);
        p["env"] = serde_json::json!({ "SHELL": saved_shell, SAVED: "mine" });
        let now = crate::sysinfo::epoch_secs();
        write_manifest(state_root, 507, &manifest(507, "OWN_1848", now, U, vec![p]));
        let rec = crate::state::sessions::load_manifests()
            .into_iter()
            .find(|m| m.id == 507)
            .expect("premise: the session reads");
        let mut app = App::test_app_in_jars(dir, &tmp);
        crate::app::session_restore::shell_tab::with_login_shell(Some("/bin/sh"), || {
            let _ = app.restore_or_ask(rec);
        });
        app.land_starting_tabs();
        js::eventually("the own tab to start", || !lines(&saw).is_empty());
        js::tabs(&mut app).switch_to(0);
        app.restart_active_tab_now();
        app.land_starting_tabs();
        js::eventually("its ^a R", || lines(&saw).len() >= 2);
        let want = format!("own|{}|mine", saved_shell.display());
        assert_eq!(
            lines(&saw),
            vec![want.clone(), want],
            "a person's own restored tab, or its ^a R, lost the SHELL its project saved"
        );
    });
}
