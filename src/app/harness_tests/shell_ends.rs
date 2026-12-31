//! A tab whose program is a shell, itself in front, is ended as a terminal
//! window you close ends it (#2650): the shell saves its history and tells its
//! jobs to end. With another program in front, both are ended as any program
//! is: one that ignores a hangup never runs on. On each road that ends a tab,
//! with the shells' own rc files and histories never read.

use super::jar_start::{built_jar, eventually, jar_app, land, short_dir, tabs, type_into};
use super::never_twice::{fifo, pausing_jar, reached};
use super::*;
use std::path::Path;
use std::time::Duration;

/// How long a test's shell has to end once asked: a loaded machine may take
/// longer over it than the quarter of a second a close gives.
const WHILE_LOADED: Duration = Duration::from_secs(20);

/// What the user typed, as the history has it.
const TYPED: &str = "tail -f /dev/null";

/// A line that begins a job, which notes its own pid in `file` once it runs. A
/// shell hung up on in the instant after it forked a job can miss that one, as
/// zsh did.
fn job_line(file: &Path) -> String {
    format!("sh -c 'echo $$ > {}; exec {TYPED}' &", file.display())
}

const BASH: &str = "bash --noprofile --norc";

/// Where a tab's program runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Runs {
    InAJar,
    OnOurPty,
}

/// The pid a program wrote to `file`.
fn noted(file: &Path) -> Option<u32> {
    std::fs::read_to_string(file)
        .ok()
        .filter(|s| s.ends_with('\n'))
        .and_then(|s| s.trim().parse().ok())
}

fn alive(pid: u32) -> bool {
    crate::sysinfo::pid_alive(pid)
}

/// The program that noted its pid at this path, killed as the test ends if it
/// still runs.
struct Noted<'a>(&'a Path);

impl Drop for Noted<'_> {
    fn drop(&mut self) {
        let pid = noted(self.0).filter(|p| alive(*p));
        if let Some(pid) = pid
            .and_then(|p| i32::try_from(p).ok())
            .and_then(rustix::process::Pid::from_raw)
        {
            let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
        }
    }
}

/// Run `command` in a tab of `app`, in `dir`, given a loaded machine's time to
/// end once asked.
fn opens(app: &mut App, dir: &Path, runs: Runs, command: &str) {
    if runs == Runs::InAJar {
        assert!(app.open_pane_tab_in(command, dir));
        land(app);
    } else {
        app.open_tab_outside_a_jar(command, dir);
    }
    assert_eq!(tabs(app).active().host.jarred(), runs == Runs::InAJar);
    tabs(app).active_mut().host.end_grace = Some(WHILE_LOADED);
}

/// An app with one tab, `shell` at its prompt, its history kept in
/// `dir/history`.
fn app_with_shell(dir: &Path, runs: Runs, shell: &str) -> App {
    let mut app = jar_app(dir, built_jar(), crate::pane::jar::place::HOLD);
    opens(&mut app, dir, runs, &with_history(dir, shell));
    app
}

fn with_history(dir: &Path, shell: &str) -> String {
    format!("HISTFILE={} {shell}", dir.join("history").display())
}

/// Type `line` at the shell's prompt and wait for `file` to have a pid, which
/// this returns.
fn types(app: &mut App, line: &str, file: &Path) -> u32 {
    type_into(app, format!("{line}\r").as_bytes());
    eventually("the shell to run the line", || {
        app.drain_pane_output();
        noted(file).is_some()
    });
    noted(file).expect("just read")
}

fn answers_yes(app: &mut App) {
    assert!(
        matches!(app.state.mode, Mode::Prompting(_)),
        "it asked nothing: {:?}",
        app.flash_text()
    );
    app.handle_key(key('y')).unwrap();
}

fn prefixed(app: &mut App, c: char) {
    app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL))
        .unwrap();
    app.handle_key(key(c)).unwrap();
}

/// `^a x`, then `y`.
fn closes_the_tab(app: &mut App) {
    prefixed(app, 'x');
    answers_yes(app);
    assert!(app.closes().wait().is_empty(), "its end wasn't seen");
}

/// `:q`, then `y`.
fn quits(app: &mut App) {
    app.dispatch_command("q");
    answers_yes(app);
    assert!(app.state.should_quit, "`y` didn't quit");
    app.run_teardown();
}

/// `^a R`, then `y`, and the shell started in the old one's place.
fn restarts(app: &mut App) {
    prefixed(app, 'R');
    answers_yes(app);
    land(app);
}

/// `end` on a tab at `shell`'s prompt with a job behind it: the history has
/// the line typed, and the job ends.
fn ends_the_shell(shell: &str, runs: Runs, end: fn(&mut App)) {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = app_with_shell(dir.path(), runs, shell);
        let job = dir.path().join("job");
        let _job = Noted(&job);
        let pid = types(&mut app, &job_line(&job), &job);
        end(&mut app);
        keeps_its_history(dir.path());
        eventually("the job to end", || !alive(pid));
    });
}

fn keeps_its_history(dir: &Path) {
    let history = std::fs::read_to_string(dir.join("history")).unwrap_or_default();
    assert!(
        history.contains(TYPED),
        "the history lost the line: {history:?}"
    );
}

#[test]
fn a_closed_bash_tab_in_a_jar_keeps_its_history_and_ends_its_jobs() {
    ends_the_shell(BASH, Runs::InAJar, closes_the_tab);
}

#[test]
fn a_closed_bash_tab_outside_a_jar_keeps_its_history_and_ends_its_jobs() {
    ends_the_shell(BASH, Runs::OnOurPty, closes_the_tab);
}

#[test]
fn a_quit_with_a_bash_tab_in_a_jar_keeps_its_history_and_ends_its_jobs() {
    ends_the_shell(BASH, Runs::InAJar, quits);
}

#[test]
fn a_quit_with_a_bash_tab_outside_a_jar_keeps_its_history_and_ends_its_jobs() {
    ends_the_shell(BASH, Runs::OnOurPty, quits);
}

#[test]
fn a_restarted_bash_tab_keeps_its_history_and_ends_its_jobs() {
    ends_the_shell(BASH, Runs::InAJar, restarts);
}

/// zsh, where there is one. It keeps a history only when it reads an rc
/// file, so it is given one, and `-d` has it read no other.
#[test]
fn a_zsh_tab_keeps_its_history_and_ends_its_jobs() {
    if !Path::new("/bin/zsh").exists() {
        return;
    }
    let rc = tempfile::tempdir().unwrap();
    std::fs::write(rc.path().join(".zshrc"), "HISTSIZE=100 SAVEHIST=100\n").unwrap();
    let shell = format!("ZDOTDIR={} zsh -d", rc.path().display());
    for (runs, end) in [
        (Runs::InAJar, closes_the_tab as fn(&mut App)),
        (Runs::OnOurPty, closes_the_tab),
        (Runs::InAJar, quits),
        (Runs::InAJar, restarts),
    ] {
        ends_the_shell(&shell, runs, end);
    }
}

/// Closing a project ends its shells in the same way.
#[test]
fn a_closed_projects_bash_tab_keeps_its_history_and_ends_its_jobs() {
    super::projects_open::with_three(|t| {
        let (app, home) = (&mut t.app, t.z_home.clone());
        super::projects_open::open(app, &home);
        opens(app, &home, Runs::InAJar, &with_history(&home, BASH));
        let job = home.join("job");
        let _job = Noted(&job);
        let pid = types(app, &job_line(&job), &job);

        super::projects_close::leader_from_pane(app, 'x');
        answers_yes(app);
        assert!(app.closes().wait().is_empty(), "its end wasn't seen");

        keeps_its_history(&home);
        eventually("the job to end", || !alive(pid));
    });
}

/// `sh` doesn't keep a history everywhere, but is asked in the same way, and
/// that ends it: no kill does. A trap wouldn't tell, as dash runs one only once
/// it has read a line.
#[test]
fn a_closed_sh_tab_is_hung_up_on() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = app_with_shell(dir.path(), Runs::InAJar, "sh");
        let up = dir.path().join("up");
        let pid = types(&mut app, &format!("echo $$ > {}", up.display()), &up);
        let tab = tabs(&mut app).active_mut();
        tab.shutdown_reporting(WHILE_LOADED, || {});
        let by = tab.exit_status().and_then(portable_pty::ExitStatus::signal);
        assert_eq!(by, Some("signal 1"), "it wasn't the hangup that ended it");
        assert!(!alive(pid), "the shell runs on");
    });
}

/// Which process group a program in front of the shell runs in.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Group {
    ItsOwn,
    /// As in `x=$(program)`.
    TheShells,
}

/// A program in front of the shell that ignores a hangup, as one under
/// `nohup` or `sshd -D` does, is ended with the tab. It prints nothing once
/// it runs, so its jar has had no cause to say that it is in front.
fn ends_what_ignores_a_hangup(group: Group, end: fn(&mut App)) {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = app_with_shell(dir.path(), Runs::InAJar, BASH);
        if group == Group::ItsOwn {
            tabs(&mut app).active_mut().host.end_grace = None;
        }
        let up = dir.path().join("up");
        let _program = Noted(&up);
        let mut line = format!(
            "sh -c 'trap \"\" HUP; echo $$ > {}; exec tail -f /dev/null'",
            up.display()
        );
        if group == Group::TheShells {
            line = format!("x=$({line})");
        }
        let pid = types(&mut app, &line, &up);
        end(&mut app);
        eventually("the program in front to end", || !alive(pid));
        // bash acts on the hangup only once that program has ended.
        if group == Group::TheShells {
            keeps_its_history(dir.path());
        }
    });
}

#[test]
fn a_program_in_front_that_ignores_a_hangup_ends_with_its_closed_tab() {
    ends_what_ignores_a_hangup(Group::ItsOwn, closes_the_tab);
}

#[test]
fn a_program_in_front_that_ignores_a_hangup_ends_at_a_quit() {
    ends_what_ignores_a_hangup(Group::ItsOwn, quits);
}

#[test]
fn a_program_in_front_that_ignores_a_hangup_ends_at_a_restart() {
    ends_what_ignores_a_hangup(Group::ItsOwn, restarts);
}

#[test]
fn a_program_in_the_shells_own_group_ends_and_the_shell_keeps_its_history() {
    for end in [closes_the_tab as fn(&mut App), quits, restarts] {
        ends_what_ignores_a_hangup(Group::TheShells, end);
    }
}

/// The same for the end of a pipeline whose first program, which its group is
/// numbered by, has ended.
#[test]
fn the_rest_of_a_pipeline_in_front_ends_with_its_closed_tab() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = app_with_shell(dir.path(), Runs::InAJar, BASH);
        tabs(&mut app).active_mut().host.end_grace = None;
        let up = dir.path().join("up");
        let _program = Noted(&up);
        let line = format!(
            "true | sh -c 'trap \"\" HUP; echo $$ > {}; exec tail -f /dev/null'",
            up.display()
        );
        let pid = types(&mut app, &line, &up);
        let own = i32::try_from(pid).ok().map(nix::unistd::Pid::from_raw);
        let group = nix::unistd::getpgid(own).expect("its group").as_raw();
        let first = u32::try_from(group).expect("a group's number");
        assert_ne!(first, pid, "premise: another program began its group");
        eventually("the first program to go", || !alive(first));
        closes_the_tab(&mut app);
        eventually("the rest of the pipeline to end", || !alive(pid));
    });
}

/// A shell that takes just over its quarter of a second has ended when the kill
/// reaches its jar, and spyc hasn't heard so: here the jar holds the exit back
/// until spyc has sent its kill and stopped waiting. What the user let go of
/// goes on all the same. It does where the close's connection fails then, so that it
/// ends the program over another, and where a close or a restart does so later.
#[test]
fn a_kill_that_crosses_the_shells_exit_ends_no_disowned_job() {
    use crate::pane::jar::{Asks, LeftJar, Place, end_held};
    let once: fn(&Place, &Path) = |_, _| ();
    let as_a_close = |place: &Place, socket: &Path| {
        let left = LeftJar {
            socket: socket.to_path_buf(),
            process: None,
            program: None,
            tokens: place.tokens.clone(),
            asks: Asks::of(BASH),
        };
        let ended = left.end_its_program(Duration::from_secs(1), || None);
        assert!(ended.unwrap(), "another spyc has it");
    };
    let as_a_restart = |place: &Place, socket: &Path| {
        end_held(place, socket, None, None, None).unwrap();
    };
    for (case, fails, again) in [
        ("one connection", false, once),
        ("the close's fails", true, once),
        ("a close later", false, as_a_close),
        ("a restart later", false, as_a_restart),
    ] {
        let dir = short_dir();
        let exited = dir.path().join("exit-taken");
        fifo(&exited);
        let jar = pausing_jar(dir.path(), "exit-taken", "");
        crate::state::with_state_root(dir.path(), || {
            let mut app = jar_app(dir.path(), jar, crate::pane::jar::place::HOLD);
            let shell = with_history(dir.path(), BASH);
            opens(&mut app, dir.path(), Runs::InAJar, &shell);
            let (kept, let_go) = (dir.path().join("kept"), dir.path().join("let-go"));
            let (_kept, _let_go) = (Noted(&kept), Noted(&let_go));
            let kept = types(&mut app, &format!("nohup {}", job_line(&kept)), &kept);
            let line = format!("{TYPED} & disown; echo $! > {}", let_go.display());
            let let_go = types(&mut app, &line, &let_go);
            let host = &mut tabs(&mut app).active_mut().host;
            // Time for the jar to say who is in front, on a loaded machine too.
            host.end_grace = Some(Duration::from_secs(1));
            let socket = host.jar_socket().expect("its jar").to_path_buf();
            let connection = host.jars_connection();

            prefixed(&mut app, 'x');
            answers_yes(&mut app);
            let holding = reached(&exited);
            if fails {
                connection.lapse();
            }
            drop(connection);
            // The kill has gone once this returns, and the first connection holds the
            // exit back still.
            let unseen = app.closes().wait();
            if fails {
                assert!(unseen.is_empty(), "premise: another connection saw the end");
            }
            // On a loaded machine the close may have gone over another connection by
            // itself, and seen the end there: the jar has none to give again.
            if !unseen.is_empty() {
                again(app.runtime.jar_place.as_ref().expect("a place"), &socket);
            }
            assert!(alive(kept), "{case}: the job under nohup was killed");
            assert!(alive(let_go), "{case}: the disowned job was killed");
            drop(holding);
        });
    }
}

/// A shell hung up on whose exit nobody collected, spyc having gone, leaves its jar
/// for a time. The jar's end, which the user is asked for then, is meant: it ends what
/// the shell left, but for what ignores a hangup. Only Linux tells a jar what holds
/// its terminal then.
#[cfg(target_os = "linux")]
#[test]
fn a_jar_ended_on_purpose_later_ends_the_disowned_job_in_it() {
    let dir = short_dir();
    let exited = dir.path().join("exit-taken");
    fifo(&exited);
    let jar = pausing_jar(dir.path(), "exit-taken", "");
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), jar, crate::pane::jar::place::HOLD);
        let shell = with_history(dir.path(), BASH);
        opens(&mut app, dir.path(), Runs::InAJar, &shell);
        let (kept, let_go) = (dir.path().join("kept"), dir.path().join("let-go"));
        let (_kept, _let_go) = (Noted(&kept), Noted(&let_go));
        let kept = types(&mut app, &format!("nohup {}", job_line(&kept)), &kept);
        let line = format!("{TYPED} & disown; echo $! > {}", let_go.display());
        let let_go = types(&mut app, &line, &let_go);
        let host = &tabs(&mut app).active().host;
        let socket = host.jar_socket().expect("its jar").to_path_buf();
        // As a close does: bash can miss a hangup on its way back to its prompt.
        host.signal(spyc_jar::proto::JarSignal::Hangup).unwrap();
        std::thread::sleep(Duration::from_secs(1));
        host.signal(spyc_jar::proto::JarSignal::Kill).unwrap();
        // The shell has ended, and spyc goes before the exit reaches it.
        let holding = reached(&exited);
        host.sever_jar();
        eventually("the jar to have no owner", || {
            spyc_jar::client::describe(&socket)
                .is_ok_and(|said| (said.iter()).any(|(k, v)| k == "owner" && v.starts_with("none")))
        });
        assert!(alive(let_go), "premise: the disowned job runs on");

        let place = app.runtime.jar_place.clone();
        crate::pane::jar::orphans::discard(place, &socket).unwrap();
        eventually("the disowned job to end", || !alive(let_go));
        assert!(alive(kept), "the job under nohup ended");
        drop(holding);
    });
}

/// What the user began with `nohup`, or disowned, goes on, as after a closed
/// terminal window. Its jar doesn't stay for it.
#[test]
fn a_nohup_job_and_a_disowned_one_run_on_after_each_end() {
    for end in [closes_the_tab as fn(&mut App), quits, restarts] {
        let dir = short_dir();
        crate::state::with_state_root(dir.path(), || {
            let mut app = app_with_shell(dir.path(), Runs::InAJar, BASH);
            let (kept, let_go) = (dir.path().join("kept"), dir.path().join("let-go"));
            let (_kept, _let_go) = (Noted(&kept), Noted(&let_go));
            let line = format!("nohup {}", job_line(&kept));
            let kept = types(&mut app, &line, &kept);
            let line = format!("{TYPED} & disown; echo $! > {}", let_go.display());
            let let_go = types(&mut app, &line, &let_go);
            let shell = tabs(&mut app).active().process_id().expect("its pid");
            let host = &tabs(&mut app).active().host;
            let jar = host.jar_facts().process.expect("its jar");
            end(&mut app);
            eventually("the shell to end", || !alive(shell));
            eventually("its jar to go", || !crate::pane::jar::runs(jar));
            assert!(alive(kept), "the job under nohup ended with its shell");
            assert!(alive(let_go), "the disowned job ended with its shell");
        });
    }
}

/// A shell that ignores the hangup too is killed, within the grace that every
/// program has.
#[test]
fn a_shell_that_ignores_every_ask_is_killed() {
    for (runs, end) in [
        (Runs::InAJar, closes_the_tab as fn(&mut App)),
        (Runs::OnOurPty, closes_the_tab),
        (Runs::InAJar, quits),
        (Runs::InAJar, restarts),
    ] {
        let dir = short_dir();
        crate::state::with_state_root(dir.path(), || {
            let mut app = app_with_shell(dir.path(), runs, BASH);
            let up = dir.path().join("up");
            let line = format!("trap '' HUP TERM; echo $$ > {}", up.display());
            let pid = types(&mut app, &line, &up);
            tabs(&mut app).active_mut().host.end_grace = None;
            end(&mut app);
            eventually("the shell to end", || !alive(pid));
        });
    }
}

/// A tab's program that is no shell at a prompt is asked with `SIGTERM`, as
/// before: a shell that runs a script is one.
#[test]
fn a_script_is_asked_with_a_term_never_a_hangup() {
    for runs in [Runs::InAJar, Runs::OnOurPty] {
        let dir = short_dir();
        crate::state::with_state_root(dir.path(), || {
            let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
            let (up, asked) = (dir.path().join("up"), dir.path().join("asked"));
            let command = format!(
                "sh -c 'trap \"echo term >> {asked}; exit\" TERM; \
                 trap \"echo hup >> {asked}; exit\" HUP; \
                 tail -f /dev/null & echo $$ > {up}; wait'",
                asked = asked.display(),
                up = up.display()
            );
            opens(&mut app, dir.path(), runs, &command);
            eventually("the script to run", || noted(&up).is_some());
            closes_the_tab(&mut app);
            let asked = std::fs::read_to_string(&asked).unwrap_or_default();
            assert_eq!(asked, "term\n", "{runs:?}");
        });
    }
}

/// zsh reading `dir/.zshrc` alone, told to keep a history.
fn zsh(dir: &Path) -> Option<String> {
    if !Path::new("/bin/zsh").exists() {
        return None;
    }
    std::fs::write(dir.join(".zshrc"), "HISTSIZE=100 SAVEHIST=100\n").unwrap();
    Some(format!("ZDOTDIR={} zsh -d", dir.display()))
}

/// How many of the history's lines hold `text`.
fn lines_with(history: &Path, text: &str) -> usize {
    let history = std::fs::read(history).unwrap_or_default();
    let history = String::from_utf8_lossy(&history);
    history.lines().filter(|line| line.contains(text)).count()
}

/// Two shells that share a history each add what was typed in them, once, to
/// what it held before.
#[test]
fn two_shells_that_end_at_once_each_write_their_history_once() {
    let rc = tempfile::tempdir().unwrap();
    for shell in [Some(BASH.to_string()), zsh(rc.path())]
        .into_iter()
        .flatten()
    {
        let dir = short_dir();
        crate::state::with_state_root(dir.path(), || {
            let history = dir.path().join("history");
            std::fs::write(&history, "echo from-before\n").unwrap();
            let mut app = app_with_shell(dir.path(), Runs::InAJar, &shell);
            let first = dir.path().join("first");
            types(&mut app, &format!("echo $$ > {}", first.display()), &first);
            opens(
                &mut app,
                dir.path(),
                Runs::InAJar,
                &with_history(dir.path(), &shell),
            );
            let second = dir.path().join("second");
            types(
                &mut app,
                &format!("echo $$ > {}", second.display()),
                &second,
            );
            quits(&mut app);
            for typed in ["from-before", "/first", "/second"] {
                assert_eq!(lines_with(&history, typed), 1, "{shell}: {typed}");
            }
        });
    }
}

/// With `HISTFILE` unset nothing is written, and the shell and its job end.
#[test]
fn a_shell_that_keeps_no_history_ends_with_its_jobs() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = app_with_shell(dir.path(), Runs::InAJar, BASH);
        let job = dir.path().join("job");
        let _job = Noted(&job);
        let line = format!("unset HISTFILE; {}", job_line(&job));
        let pid = types(&mut app, &line, &job);
        let shell = tabs(&mut app).active().process_id().expect("its pid");
        closes_the_tab(&mut app);
        eventually("the shell and its job to end", || {
            !alive(shell) && !alive(pid)
        });
        assert!(!dir.path().join("history").exists(), "it wrote a history");
    });
}

/// A job stopped with `^Z`, as an editor may be, hears the hangup, so it can
/// keep what isn't saved, and ends. bash sends its stopped jobs a `SIGTERM` as
/// well, which this one ignores.
#[test]
fn a_stopped_job_hears_the_hangup_and_ends() {
    let rc = tempfile::tempdir().unwrap();
    for shell in [Some(BASH.to_string()), zsh(rc.path())]
        .into_iter()
        .flatten()
    {
        let dir = short_dir();
        crate::state::with_state_root(dir.path(), || {
            let mut app = app_with_shell(dir.path(), Runs::InAJar, &shell);
            let (up, saved) = (dir.path().join("up"), dir.path().join("saved"));
            let _job = Noted(&up);
            let editor = super::jar_start::script(
                dir.path(),
                "editor",
                &format!(
                    "trap '' TERM\ntrap 'echo yes > {}; exit' HUP\necho $$ > {}\ntail -f /dev/null &\nwait\n",
                    saved.display(),
                    up.display()
                ),
            );
            let pid = types(&mut app, &editor.display().to_string(), &up);
            type_into(&mut app, b"\x1a");
            eventually("the job to stop", || crate::proc_group::has_stopped(pid));
            // The shell has its terminal back once it runs another line.
            let again = dir.path().join("again");
            types(&mut app, &format!("echo $$ > {}", again.display()), &again);
            closes_the_tab(&mut app);
            eventually("the stopped job to end", || !alive(pid));
            assert!(saved.exists(), "{shell}: it was never hung up on");
        });
    }
}
