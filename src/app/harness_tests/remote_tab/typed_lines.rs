//! Each way a line is typed for a tab on another host: which process the jar
//! there notes and signals, and what is left when its tab closes. On Debian and
//! Ubuntu `/bin/sh` is dash, which stays as the parent of a line's last command.

use super::stall::{far_socket, jar_says};
use super::*;
use crate::test_programs::cleans_up_when_asked;

/// Put `prog` in the host's home, which notes its arguments, then its pid as the
/// start it is, and runs on.
fn put_prog(scene: &Scene) {
    let home = scene.ssh.remote_dir();
    let body = format!(
        "#!/bin/sh\nprintf '[%s]' \"$@\" > ~/args\necho \"$$ $HOME $PWD\" >> {}\n\
         exec tail -f /dev/null\n",
        scene.noted().display()
    );
    crate::fork_lock::write_program(home.join("prog"), body).unwrap();
    std::fs::write(home.join("one.x"), "").unwrap();
    std::fs::write(home.join("two.x"), "").unwrap();
}

/// The process the active tab's jar has for its program, by itself and by the
/// record that a jar killed is judged by.
fn noted(scene: &Scene, app: &mut App) -> [i32; 2] {
    let socket = far_socket(app);
    let says = jar_says(&socket, "program_pid").and_then(|pid| pid.parse().ok());
    let name = socket.file_stem().unwrap().to_owned();
    let starts = (scene.ssh.remote_dir()).join(".local/state/spyc/jar-starts");
    let record = std::fs::read_to_string(starts.join(name).join("program")).unwrap();
    let first = record.split(' ').next().and_then(|pid| pid.parse().ok());
    [says.expect("the jar's word"), first.expect("the record")]
}

fn group_of(pid: i32) -> i32 {
    let pid = nix::unistd::Pid::from_raw(pid);
    nix::unistd::getpgid(Some(pid)).map_or(0, nix::unistd::Pid::as_raw)
}

/// A line of one program is that program: noted, leading its own group and ended
/// with its tab, with the arguments it was typed with.
#[test]
fn a_line_of_one_program_is_the_process_the_jar_knows() {
    let Some(scene) = Scene::new("rt-lines-one") else {
        return;
    };
    scene.run(|scene| {
        put_prog(scene);
        let mut wrong = Vec::new();
        for (nth, (line, args)) in [
            ("./prog", "[]"),
            ("~/prog 'a b' \"c  d\" e\\ f", "[a b][c  d][e f]"),
            (
                "A=1 B='two words' ./prog \"$HOME\" '$HOME'",
                "[HOME][$HOME]",
            ),
            ("./prog *.x", "[one.x][two.x]"),
            ("./prog a 2>&1 >/dev/null </dev/null", "[a]"),
            ("./prog 'a;b' \"c&d\" 'e|f'", "[a;b][c&d][e|f]"),
            ("exec ./prog x", "[x]"),
            ("  ./prog  y  ", "[y]"),
            ("\"$HOME/prog\" é 'a\\tb' 'a\\\\b'", "[é][a\\tb][a\\\\b]"),
            ("PATH=\"$HOME:$PATH\" prog", "[]"),
        ]
        .into_iter()
        .enumerate()
        {
            let mut app = scene.app();
            app.dispatch_command(&format!("tab @{} {line}", scene.name));
            land(&mut app);
            lands_jarred(&mut app);
            let pid = scene.start(nth + 1);
            let had = std::fs::read_to_string(scene.ssh.remote_dir().join("args")).unwrap();
            let home = scene.ssh.remote_dir().display().to_string();
            let had = had.replace('\n', "").replace(&home, "HOME");
            let known = noted(scene, &mut app);
            if known != [pid; 2] || group_of(pid) != pid || had != args {
                let group = group_of(pid);
                wrong.push(format!(
                    "{line}: {pid} of {group}, noted {known:?}, with {had}"
                ));
            }
            scene.close(&mut app);
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    });
}

/// A line only a shell can run keeps its shell, and its tab's close leaves
/// nothing that it runs.
#[test]
fn a_line_of_several_programs_ends_whole_with_its_tab() {
    let Some(scene) = Scene::new("rt-lines-many") else {
        return;
    };
    scene.run(|scene| {
        put_prog(scene);
        for (nth, line) in [
            "cd / && ~/prog",
            "true; ./prog",
            "./prog; true",
            "./prog | cat",
            "(./prog)",
            "if true; then ./prog; fi",
            "./prog & wait",
        ]
        .into_iter()
        .enumerate()
        {
            let mut app = scene.app();
            app.dispatch_command(&format!("tab @{} {line}", scene.name));
            land(&mut app);
            lands_jarred(&mut app);
            let pid = scene.start(nth + 1);
            let [shell, recorded] = noted(scene, &mut app);
            assert_eq!([shell, recorded], [group_of(pid); 2], "{line}");
            assert!(shell != pid && alive(shell), "{line}: no shell runs it");
            // Closed with its shell, which is no start of its own.
            scene.close(&mut app);
            eventually("its shell to end", || !alive(shell));
        }
    });
}

/// What `/bin/sh` of this system says of a line it can't run, and its exit code: a
/// dash's or busybox's, or on macOS bash 3.2's.
const fn said_by_sh(others: (&'static str, i32), macs: (&'static str, i32)) -> (&'static str, i32) {
    if cfg!(target_os = "macos") {
        macs
    } else {
        others
    }
}

/// A line that ends at once shows its shell's words and its exit code, and what it left
/// in the background ends with its tab.
#[test]
fn a_line_that_ends_at_once_says_how_and_leaves_nothing() {
    let Some(scene) = Scene::new("rt-lines-ends") else {
        return;
    };
    scene.run(|scene| {
        put_prog(scene);
        let no_file = said_by_sh(("./nope: not found", 127), ("/nope: No such file", 126));
        let no_command = said_by_sh(("nope: not found", 5), ("nope: command not found", 5));
        let no_folder = said_by_sh(("/nowhere", 2), ("/nowhere: No such file", 1));
        let open_quote = said_by_sh(("unquoted|nterminated", 2), ("unexpected EOF", 2));
        for (line, (words, code)) in [
            ("nope", ("nope: not found", 127)),
            ("./nope --x", no_file),
            ("/tmp", ("/tmp", 126)),
            ("nope --x; exit 5", no_command),
            ("cd /", ("", 0)),
            ("cd /nowhere", no_folder),
            ("echo hi", ("hi", 0)),
            ("true;", ("", 0)),
            ("exit 3", ("", 3)),
            (":", ("", 0)),
            ("A=1", ("", 0)),
            ("'unclosed", open_quote),
            ("./prog &", ("", 0)),
            ("./prog >out 2>&1 &", ("", 0)),
        ] {
            let mut app = scene.app();
            app.dispatch_command(&format!("tab @{} {line}", scene.name));
            land(&mut app);
            eventually(&format!("{line} to end"), || {
                app.drain_pane_output();
                tabs(&mut app).active_mut().try_harvest_exit_status();
                tabs(&mut app).active_info().ended.is_some()
            });
            // It is known to have ended before its last words are on the screen.
            eventually(&format!("the screen to have all of {line}"), || {
                tabs(&mut app).active().all_parsed()
            });
            app.drain_pane_output();
            let label = tabs(&mut app).active_info().shown_with_end();
            let shows = shown(&mut app);
            // A long path breaks a sentence at the screen's edge.
            let joined = |text: &str| text.replace(char::is_whitespace, "");
            assert!(
                words
                    .split('|')
                    .any(|words| joined(&shows).contains(&joined(words))),
                "{line}: {shows:?}"
            );
            assert!(
                label.ends_with(&format!("(exited {code})")),
                "{line}: {label}"
            );
            app.close_active_tab_now();
            app.see_closes_out("test");
            scene.all_ended();
        }
    });
}

/// Without a line the tab is the user's own shell, itself the process noted.
#[test]
fn a_tab_with_no_line_or_a_shells_path_is_that_shell() {
    let Some(scene) = Scene::new("rt-lines-shell") else {
        return;
    };
    scene.run(|scene| {
        for line in [
            "",
            "sh",
            "/bin/sh",
            "/bin/bash --noprofile --norc",
            "bash -l",
        ] {
            let mut app = scene.app();
            app.dispatch_command(&format!("tab @{} {line}", scene.name));
            land(&mut app);
            lands_jarred(&mut app);
            let file = scene.dir.path().join("shell-pid");
            let _ = std::fs::remove_file(&file);
            type_into(
                &mut app,
                format!("echo $$ > {}\r", file.display()).as_bytes(),
            );
            let pid = shells::pid_in(&mut app, &file);
            assert_eq!(noted(scene, &mut app), [pid; 2], "{line:?}");
            assert_eq!(group_of(pid), pid, "{line:?}");
            app.close_active_tab_now();
            app.see_closes_out("test");
            eventually("the shell to end", || !alive(pid));
        }
    });
}

/// A shell that `SIGTERM` ends would leave what it runs with no moment to clean up,
/// and one that takes no signal running where nobody sees it: the tab's close asks what
/// the line runs, ends all of it and comes to no later command.
#[test]
fn what_a_line_of_several_runs_is_asked_to_end_and_never_stays() {
    let Some(scene) = Scene::new("rt-lines-clean") else {
        return;
    };
    scene.run(|scene| {
        let home = scene.ssh.remote_dir();
        let start = format!("echo \"$$ $HOME $PWD\" >> {}", scene.noted().display());
        let clean = "sleep 0.3; echo done > ~/cleaned";
        let cleans = cleans_up_when_asked("TERM", clean, &start, &home);
        let cleans = format!("#!/bin/sh\n{cleans}\n");
        let stays = format!("#!/bin/sh\ntrap '' TERM HUP\n{start}\nexec tail -f /dev/null\n");
        for (name, body) in [("cleans", cleans), ("stays", stays)] {
            crate::fork_lock::write_program(home.join(name), body).unwrap();
        }
        let mut wrong = Vec::new();
        for (nth, line) in [
            "~/cleans",
            "cd / && ~/cleans",
            "~/cleans; echo b > ~/went-on",
            "~/cleans | cat",
            "(cd / && ~/cleans); echo b > ~/went-on",
            "~/cleans & wait",
            "~/stays",
            "cd / && ~/stays",
            "(cd / && ~/stays)",
            "~/stays & wait",
        ]
        .into_iter()
        .enumerate()
        {
            let _ = std::fs::remove_file(home.join("cleaned"));
            let mut app = scene.app();
            app.dispatch_command(&format!("tab @{} {line}", scene.name));
            land(&mut app);
            lands_jarred(&mut app);
            let pid = scene.start(nth + 1);
            let cleans = line.contains("cleans");
            // The grace a loaded machine needs to clean up.
            let grace = Duration::from_millis(if cleans { 2500 } else { 250 });
            tabs(&mut app).active_mut().host.end_grace = Some(grace);
            app.close_active_tab_now();
            app.see_closes_out("test");
            let mut looks = 0..100;
            while alive(pid) && looks.next().is_some() {
                std::thread::sleep(Duration::from_millis(20));
            }
            if alive(pid) {
                wrong.push(format!("{line}: it stays"));
                let pid = rustix::process::Pid::from_raw(pid).unwrap();
                let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
            }
            if cleans && !home.join("cleaned").exists() {
                wrong.push(format!("{line}: it had no moment to clean up"));
            }
            if home.join("went-on").exists() {
                wrong.push(format!("{line}: the rest of the line ran"));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    });
}

/// `^z`, a spyc that went without ending the tab, `^a R`, `:q` and `spyc -r` each act on
/// the program, whether it is the tab's whole line or its shell runs it.
#[test]
fn a_line_is_stopped_taken_back_restarted_and_quit() {
    use crate::proc_group::has_stopped;
    for (host, line) in [
        ("rt-lines-life", "./prog"),
        ("rt-lines-life2", "cd / && ~/prog; true"),
    ] {
        let Some(scene) = Scene::new(host) else {
            return;
        };
        scene.run(|scene| {
            put_prog(scene);
            let mut app = scene.app();
            app.dispatch_command(&format!("tab @{host} {line}"));
            land(&mut app);
            lands_jarred(&mut app);
            let first = scene.start(1);
            let ctrl_z = |app: &mut App| {
                let z = KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL);
                let fx = app.handle_key(z).unwrap();
                super::super::jar_signals::run(app, fx);
            };
            ctrl_z(&mut app);
            eventually("it to stop", || has_stopped(first.cast_unsigned()));
            ctrl_z(&mut app);
            eventually("it to go on", || !has_stopped(first.cast_unsigned()));

            let (manifest, _) = saved(&mut app);
            crate::remote::ssh::hosts().end(scene.name);
            tabs(&mut app).active().host.sever_jar();
            std::mem::forget(app);
            let mut app = scene.app();
            app.restore_session(&manifest);
            lands_jarred(&mut app);
            assert_eq!(scene.start(1), first, "{line}: another was started");
            assert!(alive(first), "{line}");

            assert!(restart(&mut app), "{line}: a live program ended unasked");
            land(&mut app);
            let second = scene.start(2);
            eventually("the first to end", || !alive(first));

            let (mut manifest, _) = saved(&mut app);
            app.run_teardown();
            eventually("the quit to end it", || !alive(second));
            manifest.projects[0].tabs[0].program_state = SavedProgramState::ToldToEnd;
            drop(app);
            let mut app = scene.app();
            app.restore_session(&manifest);
            land(&mut app);
            scene.start(3);
            scene.close(&mut app);
        });
    }
}
