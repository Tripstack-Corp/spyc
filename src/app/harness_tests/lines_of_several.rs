//! A tab started at `^a c` with a line of several commands (#2843), in a real
//! jar and by the shells people have, their rc file read.

use super::jar_start::{built_jar, eventually, land, script, short_dir, tabs, type_into};
use super::*;
use std::path::Path;

/// [`by_shells`] for each shell a person may have, `sh` too, which reads no rc file:
/// dash on Ubuntu, busybox's on Alpine.
fn by_each_shell(body: impl Fn(&Path)) {
    by_shells(&["/bin/bash", "/bin/zsh", "/bin/sh"], body);
}

/// `body` for each of `shells` this machine has, as the `$SHELL` of a
/// person whose home is `dir/home`: its rc file notes the pid that read it in
/// `dir/rc`. `dir/work/api` is a directory to go to.
fn by_shells(shells: &[&str], body: impl Fn(&Path)) {
    for shell in shells {
        if !Path::new(shell).exists() {
            continue;
        }
        eprintln!("by {shell}");
        let tmp = short_dir();
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let dir = std::fs::canonicalize(tmp.path()).unwrap();
            let (home, bin) = (dir.join("home"), dir.join("shell"));
            for made in [&home, &bin, &dir.join("work/api")] {
                std::fs::create_dir_all(made).unwrap();
            }
            for rc in [".bashrc", ".zshrc"] {
                let notes = format!("echo $$ >>'{}'\n", dir.join("rc").display());
                std::fs::write(home.join(rc), notes).unwrap();
            }
            // Ubuntu's own zshrc sets up completion for each zsh, which asks at a
            // terminal first where its folders are open to all, as on GitHub's.
            std::fs::write(home.join(".zshenv"), "skip_global_compinit=1\n").unwrap();
            // By the shell's own name: spyc gives `-i` to one it knows.
            let name = Path::new(shell).file_name().unwrap().to_str().unwrap();
            let home = home.display();
            let run = format!(
                "export HOME='{home}' ZDOTDIR='{home}' TERM_PROGRAM=\nexec {shell} \"$@\"\n"
            );
            let person = script(&bin, name, &run);
            crate::shell::with_test_shell(person.to_str().unwrap(), || body(&dir));
        });
    }
}

/// A program at `dir/<name>` that notes its pid and directory in
/// `dir/<name>.ran`, waits for a line and ends with `code`.
fn waits(dir: &Path, name: &str, code: u8) -> String {
    let ran = dir.join(format!("{name}.ran"));
    let body = format!(
        "echo \"$$ ${{PWD##*/}}\" >'{}'\nread go\nexit {code}\n",
        ran.display()
    );
    script(dir, name, &body).display().to_string()
}

/// The pid and the directory `name` noted, once it has.
fn ran(app: &mut App, dir: &Path, name: &str) -> (u32, String) {
    let file = dir.join(format!("{name}.ran"));
    let mut said = String::new();
    eventually(&format!("{name} to run"), || {
        app.drain_pane_output();
        said = std::fs::read_to_string(&file).unwrap_or_default();
        let done = said.ends_with('\n');
        let label = label(app);
        assert!(
            done || tabs(app).active_info().ended.is_none(),
            "{name} never ran: {label}"
        );
        done
    });
    let (pid, at) = said.trim().split_once(' ').expect("a pid and a directory");
    (pid.parse().unwrap(), at.to_string())
}

/// An app with a tab started by `^a c`, `line` and `Enter`.
fn tab_of(dir: &Path, line: &str) -> App {
    let mut app = App::test_app(dir.join("work"));
    super::jar_start::jars_in(&mut app, dir, built_jar(), crate::pane::jar::place::HOLD);
    let ctrl_a = KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL);
    app.handle_key(ctrl_a).unwrap();
    app.handle_key(key('c')).unwrap();
    let Mode::Prompting(prompt) = &mut app.state.mode else {
        panic!("premise: ^a c asks for the command");
    };
    line.clone_into(&mut prompt.buffer);
    if let Some(editor) = prompt.editor.as_mut() {
        editor.set_content(line);
    }
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::empty());
    app.handle_key(enter).unwrap();
    land(&mut app);
    app
}

fn label(app: &mut App) -> String {
    tabs(app).active_info().shown_with_end()
}

/// Each command of the line runs, where the one before it left the shell, and
/// the tab ends with the last one's exit code.
#[test]
fn a_tab_runs_each_command_of_its_line() {
    by_each_shell(|dir| {
        let (a, b) = (waits(dir, "a", 0), waits(dir, "b", 7));
        let mut app = tab_of(dir, &format!("cd api && {a} && {b}"));
        assert_eq!(ran(&mut app, dir, "a").1, "api");
        assert_eq!(label(&mut app), "cd");
        type_into(&mut app, b"\r");
        assert_eq!(ran(&mut app, dir, "b").1, "api");
        type_into(&mut app, b"\r");
        eventually("the tab to say how it ended", || {
            app.drain_pane_output();
            tabs(&mut app).active_info().ended.is_some()
        });
        assert_eq!(label(&mut app), "cd (exited 7)");
    });
}

/// `^a x` ends the shell and what it runs, and the rest of the line never runs.
#[test]
fn a_closed_tab_ends_what_its_line_runs() {
    by_each_shell(|dir| {
        let (a, b) = (waits(dir, "a", 0), waits(dir, "b", 7));
        let mut app = tab_of(dir, &format!("cd api; {a}; {b}"));
        let (pid, _) = ran(&mut app, dir, "a");
        let shell = tabs(&mut app).active().process_id().expect("its pid");
        assert_ne!(pid, shell, "premise: the shell waits for what it runs");
        super::jar_start::end(&mut app);
        eventually("both to end", || {
            !crate::sysinfo::pid_alive(pid) && !crate::sysinfo::pid_alive(shell)
        });
        assert!(!dir.join("b.ran").exists(), "the shell went on to `b`");
    });
}

/// A `^c` ends a line that `sh` runs, as it did in the one process group it had
/// without job control. It does where `sh` is a bash too, as on macOS (3.2) and Fedora.
#[test]
fn a_ctrl_c_ends_a_line_that_sh_runs() {
    let links = short_dir();
    let bash = links.path().join("sh");
    std::os::unix::fs::symlink("/bin/bash", &bash).unwrap();
    by_shells(&["/bin/sh", bash.to_str().unwrap()], |dir| {
        let (a, b) = (waits(dir, "a", 0), waits(dir, "b", 7));
        let mut app = tab_of(dir, &format!("{a}; {b}"));
        let (pid, _) = ran(&mut app, dir, "a");
        let shell = tabs(&mut app).active().process_id().expect("its pid");
        type_into(&mut app, b"\x03");
        eventually("both to end", || {
            !crate::sysinfo::pid_alive(pid) && !crate::sysinfo::pid_alive(shell)
        });
        assert!(!dir.join("b.ran").exists(), "the shell went on to `b`");
    });
}

/// A program at `dir/a` that a `SIGTERM` has clean up, which takes a moment: it notes
/// that in `dir/a.asked` and ends well, so `a && b` would come to `b`.
fn cleans_up(dir: &Path) -> String {
    let clean = format!("sleep 0.2; echo yes >'{}'", dir.join("a.asked").display());
    let start = format!(
        "echo \"$$ ${{PWD##*/}}\" >'{}'",
        dir.join("a.ran").display()
    );
    let body = crate::test_programs::cleans_up_when_asked("TERM", &clean, &start, dir);
    script(dir, "a", &body).display().to_string()
}

/// `^a x` asks what the line runs to end, as it asks a tab's one program, so
/// a server cleans up. The shell, which ignores that, still doesn't go on.
#[test]
fn a_closed_tab_asks_what_its_line_runs_to_end() {
    // The grace a loaded machine needs. Each close takes the whole of it.
    const WHILE_LOADED: std::time::Duration = std::time::Duration::from_secs(5);
    by_each_shell(|dir| {
        for joined in ["&&", ";"] {
            let (a, b) = (cleans_up(dir), waits(dir, "b", 7));
            for noted in ["a.ran", "a.asked", "b.ran"] {
                let _ = std::fs::remove_file(dir.join(noted));
            }
            let mut app = tab_of(dir, &format!("cd api && {a} {joined} {b}"));
            let (pid, _) = ran(&mut app, dir, "a");
            let shell = tabs(&mut app).active().process_id().expect("its pid");
            assert_ne!(pid, shell, "premise: the shell waits for what it runs");
            tabs(&mut app).active_mut().host.end_grace = Some(WHILE_LOADED);
            super::jar_start::end(&mut app);
            eventually("both to end", || {
                !crate::sysinfo::pid_alive(pid) && !crate::sysinfo::pid_alive(shell)
            });
            assert!(
                dir.join("a.asked").exists(),
                "{joined}: `a` was only killed"
            );
            assert!(!dir.join("b.ran").exists(), "{joined}: it went on to `b`");
        }
    });
}

/// The last command of a line, which zsh gives its own place, is asked too,
/// and never stopped first.
#[test]
fn a_closed_tab_asks_the_last_command_of_its_line_to_end() {
    by_each_shell(|dir| {
        let a = cleans_up(dir);
        let mut app = tab_of(dir, &format!("cd api && {a}"));
        let (pid, _) = ran(&mut app, dir, "a");
        tabs(&mut app).active_mut().host.end_grace = Some(std::time::Duration::from_secs(5));
        super::jar_start::end(&mut app);
        eventually("it to end", || !crate::sysinfo::pid_alive(pid));
        assert!(dir.join("a.asked").exists(), "it was only killed");
    });
}

/// A shell the line comes to last reads its rc file in a process of its own:
/// two rc passes under one pid collide (SPYC-TRAP
/// `pane-shell-rc-double-source`).
#[test]
fn a_shell_at_the_end_of_a_line_has_a_pid_of_its_own() {
    by_shells(&["/bin/bash", "/bin/zsh"], |dir| {
        for inner in ["bash", "zsh", "$SHELL"] {
            if inner == "zsh" && !Path::new("/bin/zsh").exists() {
                continue;
            }
            let rc = dir.join("rc");
            let _ = std::fs::remove_file(&rc);
            let mut app = tab_of(dir, &format!("cd api && SHELL=/bin/bash; {inner} -i"));
            let mut pids = Vec::new();
            eventually("both shells to read their rc file", || {
                app.drain_pane_output();
                let read = std::fs::read_to_string(&rc).unwrap_or_default();
                pids = read.lines().map(str::to_string).collect();
                pids.len() == 2 || tabs(&mut app).active_info().ended.is_some()
            });
            assert_eq!(pids.len(), 2, "{inner}: {}", label(&mut app));
            assert_ne!(pids[0], pids[1], "{inner} took its shell's place");
            super::jar_start::end(&mut app);
        }
    });
}

/// `^z` stops the shell and what its line runs, and `^z` again wakes both, the
/// shell never going past what it runs (#2789).
#[test]
fn ctrl_z_stops_and_wakes_what_a_line_runs() {
    use crate::proc_group::has_stopped;
    by_each_shell(|dir| {
        for joined in ["&&", ";"] {
            let (a, b) = (waits(dir, "a", 0), waits(dir, "b", 7));
            for noted in ["a.ran", "b.ran"] {
                let _ = std::fs::remove_file(dir.join(noted));
            }
            let mut app = tab_of(dir, &format!("cd api && {a} {joined} {b}"));
            let (pid, _) = ran(&mut app, dir, "a");
            let shell = tabs(&mut app).active().process_id().expect("its pid");
            assert_ne!(pid, shell, "premise: the shell waits for what it runs");
            let ctrl_z = |app: &mut App| {
                let z = KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL);
                let fx = app.handle_key(z).unwrap();
                super::jar_signals::run(app, fx);
            };
            for round in 0..10 {
                ctrl_z(&mut app);
                eventually("both to stop", || has_stopped(shell) && has_stopped(pid));
                ctrl_z(&mut app);
                eventually("both to go on", || !has_stopped(shell) && !has_stopped(pid));
                assert!(!dir.join("b.ran").exists(), "it went past `a`: {round}");
            }
            type_into(&mut app, b"\r");
            ran(&mut app, dir, "b");
            super::jar_start::end(&mut app);
        }
    });
}

/// A tab of `a; b`, `a` one that cleans up: the pids of `a` and of the shell.
fn at_work(dir: &Path) -> (App, u32, u32) {
    let (a, b) = (cleans_up(dir), waits(dir, "b", 7));
    let mut app = tab_of(dir, &format!("{a}; {b}"));
    let (pid, _) = ran(&mut app, dir, "a");
    let shell = tabs(&mut app).active().process_id().expect("its pid");
    assert_ne!(pid, shell, "premise: the shell waits for what it runs");
    (app, pid, shell)
}

/// `:q` asks what a line runs to end as `^a x` does, and never comes to `b`.
#[test]
fn a_quit_asks_what_a_tabs_line_runs_to_end() {
    by_each_shell(|dir| {
        let (mut app, a, shell) = at_work(dir);
        tabs(&mut app).active_mut().host.end_grace = Some(std::time::Duration::from_secs(5));
        app.run_teardown();
        eventually("both to end", || {
            !crate::sysinfo::pid_alive(a) && !crate::sysinfo::pid_alive(shell)
        });
        assert!(dir.join("a.asked").exists(), "`a` was only killed");
        assert!(!dir.join("b.ran").exists(), "the shell went on to `b`");
    });
}

/// One that `^z` stopped ends so too: `a` alone is woken, by the jar. The shell stays
/// stopped, or it would go on to `b`.
#[test]
fn a_stopped_line_never_goes_on_as_spyc_quits() {
    use crate::proc_group::has_stopped;
    by_each_shell(|dir| {
        let (mut app, a, shell) = at_work(dir);
        tabs(&mut app).active_mut().host.end_grace = Some(std::time::Duration::from_secs(5));
        let z = KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL);
        let fx = app.handle_key(z).unwrap();
        super::jar_signals::run(&mut app, fx);
        eventually("both to stop", || has_stopped(shell) && has_stopped(a));
        app.run_teardown();
        eventually("both to end", || {
            !crate::sysinfo::pid_alive(a) && !crate::sysinfo::pid_alive(shell)
        });
        assert!(dir.join("a.asked").exists(), "`a` was only killed");
        assert!(!dir.join("b.ran").exists(), "the shell went on to `b`");
    });
}

/// So does a `!` command's line that `:pause` stopped, which spyc knows only as a
/// program.
#[test]
fn a_paused_tasks_line_never_goes_on_as_spyc_quits() {
    use crate::proc_group::has_stopped;
    by_shells(&["/bin/bash", "/bin/zsh"], |dir| {
        let (a, b) = (cleans_up(dir), waits(dir, "b", 7));
        let mut app = App::test_app(dir.join("work"));
        super::jar_start::jars_in(&mut app, dir, built_jar(), crate::pane::jar::place::HOLD);
        app.start_capture(&format!("{a}; {b}"), "x", "x");
        super::jar_captures::land(&mut app);
        app.background_capture();
        let ran = dir.join("a.ran");
        let mut a = None;
        eventually("`a` to run", || {
            app.drain_background_tasks();
            let said = std::fs::read_to_string(&ran).unwrap_or_default();
            a = said.split_once(' ').and_then(|(pid, _)| pid.parse().ok());
            a.is_some()
        });
        let a: u32 = a.expect("just read");
        let shell = app.runtime.background_tasks.tasks[0].host.process_id();
        let shell = shell.expect("its pid");
        assert_ne!(a, shell, "premise: the shell waits for what it runs");
        let fx = app.pause_task(None);
        super::jar_signals::run(&mut app, fx);
        eventually("both to stop", || has_stopped(shell) && has_stopped(a));
        app.runtime.background_tasks.tasks[0].host.end_grace =
            Some(std::time::Duration::from_secs(5));
        app.run_teardown();
        eventually("both to end", || {
            !crate::sysinfo::pid_alive(a) && !crate::sysinfo::pid_alive(shell)
        });
        assert!(dir.join("a.asked").exists(), "`a` was only killed");
        assert!(!dir.join("b.ran").exists(), "the shell went on to `b`");
    });
}

/// Nor does a line that the tab's own program is a shell for, as in `zsh -ic 'a; b'`,
/// which gives what it runs a group of its own. `^z` stops it where another program
/// starts it, and `:pause` once the tab is a task.
#[test]
fn a_stopped_shells_own_line_never_goes_on_as_spyc_quits() {
    use crate::proc_group::has_stopped;
    by_shells(&["/bin/bash", "/bin/zsh"], |dir| {
        let inner = ["/bin/bash", "/bin/zsh"]
            .into_iter()
            .find(|shell| dir.join("shell").join(&shell[5..]).exists())
            .expect("premise: one of the two");
        for (before, as_task) in [("env ", false), ("", true)] {
            for noted in ["a.ran", "a.asked", "b.ran"] {
                let _ = std::fs::remove_file(dir.join(noted));
            }
            let (a, b) = (cleans_up(dir), waits(dir, "b", 7));
            let mut app = tab_of(dir, &format!("{before}{inner} -ic '{a}; {b}'"));
            let (a, _) = ran(&mut app, dir, "a");
            let shell = tabs(&mut app).active().process_id().expect("its pid");
            assert_ne!(a, shell, "premise: the shell waits for what it runs");
            let grace = Some(std::time::Duration::from_secs(5));
            tabs(&mut app).active_mut().host.end_grace = grace;
            let fx = if as_task {
                app.demote_pane_to_task();
                app.pause_task(None)
            } else {
                let z = KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL);
                app.handle_key(z).unwrap()
            };
            super::jar_signals::run(&mut app, fx);
            eventually("both to stop", || has_stopped(shell) && has_stopped(a));
            app.run_teardown();
            eventually("both to end", || {
                !crate::sysinfo::pid_alive(a) && !crate::sysinfo::pid_alive(shell)
            });
            assert!(
                dir.join("a.asked").exists(),
                "`a` was only killed: {before}"
            );
            assert!(!dir.join("b.ran").exists(), "it went on to `b`: {before}");
        }
    });
}

/// `^a R` kills the shell, then what it runs: the old line never comes to `b`, and
/// the new one begins at `a`.
#[test]
fn a_restart_never_goes_on_with_the_old_line() {
    by_each_shell(|dir| {
        let (mut app, a, shell) = at_work(dir);
        std::fs::remove_file(dir.join("a.ran")).unwrap();
        app.restart_active_tab();
        if matches!(app.state.mode, Mode::Prompting(_)) {
            app.note_frame_drawn(app.runtime.inputs_handled);
            app.runtime.inputs_handled += 1;
            app.handle_key(key('y')).unwrap();
        }
        land(&mut app);
        let (again, _) = ran(&mut app, dir, "a");
        assert_ne!(again, a, "premise: `a` was started again");
        eventually("the old ones to end", || {
            !crate::sysinfo::pid_alive(a) && !crate::sysinfo::pid_alive(shell)
        });
        assert!(!dir.join("b.ran").exists(), "the old line went on to `b`");
        super::jar_start::end(&mut app);
    });
}

/// A program at `dir/job` that notes its pid in `dir/job.ran` and runs until it is
/// ended, its terminal kept.
fn job(dir: &Path) -> String {
    let ran = dir.join("job.ran").display().to_string();
    let body = format!("echo \"$$ ${{PWD##*/}}\" >'{ran}'\nexec tail -f /dev/null\n");
    script(dir, "job", &body).display().to_string()
}

/// Ends a job of the test's as it ends.
struct Ends(u32);

impl Drop for Ends {
    fn drop(&mut self) {
        let pid = i32::try_from(self.0).ok();
        if let Some(pid) = pid.and_then(rustix::process::Pid::from_raw) {
            let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
        }
    }
}

/// What the user let go of before a line of several goes on, however the tab ends,
/// and nothing else does: `a` is asked to end, the shell ends, `b` never starts.
#[test]
fn a_job_let_go_of_before_a_line_outlives_it_and_nothing_else_does() {
    by_each_shell(|dir| {
        let job = job(dir);
        for first in [
            format!("{job} & disown; "),
            format!("({job} &); "),
            format!("nohup {job} >/dev/null 2>&1 & "),
        ] {
            for end in [super::jar_start::end as fn(&mut App), App::run_teardown] {
                for noted in ["job.ran", "a.ran", "a.asked"] {
                    let _ = std::fs::remove_file(dir.join(noted));
                }
                let (a, b) = (cleans_up(dir), waits(dir, "b", 7));
                let mut app = tab_of(dir, &format!("{first}{a}; {b}"));
                let let_go = ran(&mut app, dir, "job").0;
                let _ends = Ends(let_go);
                let (a, _) = ran(&mut app, dir, "a");
                let shell = tabs(&mut app).active().process_id().expect("its pid");
                tabs(&mut app).active_mut().host.end_grace =
                    Some(std::time::Duration::from_secs(5));
                end(&mut app);
                eventually("the line to end", || {
                    !crate::sysinfo::pid_alive(a) && !crate::sysinfo::pid_alive(shell)
                });
                assert!(dir.join("a.asked").exists(), "`a` was only killed: {first}");
                assert!(!dir.join("b.ran").exists(), "it went on to `b`: {first}");
                assert!(crate::sysinfo::pid_alive(let_go), "it was ended: {first}");
            }
        }
    });
}

/// The first program of a pipeline in a line can have gone, and its group's leader
/// with it: the rest is asked to end all the same.
#[test]
fn a_closed_tab_asks_the_rest_of_a_pipeline_in_its_line_to_end() {
    by_each_shell(|dir| {
        let (a, b) = (cleans_up(dir), waits(dir, "b", 7));
        let mut app = tab_of(dir, &format!("true | {a}; {b}"));
        let (pid, _) = ran(&mut app, dir, "a");
        let shell = tabs(&mut app).active().process_id().expect("its pid");
        tabs(&mut app).active_mut().host.end_grace = Some(std::time::Duration::from_secs(5));
        super::jar_start::end(&mut app);
        eventually("both to end", || {
            !crate::sysinfo::pid_alive(pid) && !crate::sysinfo::pid_alive(shell)
        });
        assert!(dir.join("a.asked").exists(), "`a` was only killed");
        assert!(!dir.join("b.ran").exists(), "the shell went on to `b`");
    });
}

/// What a line runs ends with its tab, however little it heeds: one that ignores each
/// ask, and one of a shell with no job control, whose group it shares. `b` may start
/// in that shell (ARCHITECTURE's `panes.md`), and ends too.
#[test]
fn a_closed_tab_leaves_nothing_of_its_line_running() {
    by_each_shell(|dir| {
        for first in ["", "set +m; "] {
            let ran_at = dir.join("a.ran");
            let ignores = format!(
                "trap '' TERM HUP INT\necho \"$$ here\" >'{}'\ntail -f /dev/null &\nwait\n",
                ran_at.display()
            );
            let _ = std::fs::remove_file(&ran_at);
            let a = script(dir, "a", &ignores).display().to_string();
            let b = job(dir);
            let _ = std::fs::remove_file(dir.join("job.ran"));
            let mut app = tab_of(dir, &format!("{first}{a}; {b}"));
            let (a, _) = ran(&mut app, dir, "a");
            let shell = tabs(&mut app).active().process_id().expect("its pid");
            super::jar_start::end(&mut app);
            eventually("the line to end", || {
                let b = std::fs::read_to_string(dir.join("job.ran")).unwrap_or_default();
                let b = b.split(' ').next().and_then(|pid| pid.parse().ok());
                [Some(a), Some(shell), b]
                    .into_iter()
                    .flatten()
                    .all(|pid| !crate::sysinfo::pid_alive(pid))
            });
        }
    });
}
