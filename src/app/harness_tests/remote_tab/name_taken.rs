//! A start whose name its host already has a record of, an earlier start's:
//! the host runs nothing by it, whatever became of the earlier one, and the tab
//! has one program once it is started under another name.

use super::*;

/// An `ssh` before which the host gets a record by the name of each start sent
/// while `dir/armed` is there, one that ran and has gone, taking that file with
/// it. With `loses`, that start's answer is lost.
fn taking_names(scene: &Scene, loses: bool) -> PathBuf {
    let path = scene.dir.path().join("taking-ssh");
    // No system gives a process a pid this high.
    let body = format!(
        "#!/bin/sh\ncase \"$*\" in *--detach*)\n if rm '{armed}' 2>/dev/null; then\n  \
         name=$(printf '%s' \"$*\" | grep -oE '[$]g/[0-9a-f]{{16}}' | head -n 1)\n  \
         at='{starts}'/\"${{name#??/}}\"\n  \
         (umask 077; mkdir -p \"$at\"; echo 'ready 4194305 old' > \"$at/said\"\n  \
         echo '4194305 1' > \"$at/program\")\n  \
         echo \"$at\" >> '{taken}'\n  {then}\n fi;;\nesac\nexec '{ssh}' \"$@\"\n",
        armed = armed(scene).display(),
        starts = (scene.ssh.remote_dir())
            .join(".local/state/spyc/jar-starts")
            .display(),
        taken = scene.dir.path().join("taken").display(),
        then = if loses {
            format!(
                "'{}' \"$@\" > /dev/null; exit 255",
                scene.ssh.client().program.display()
            )
        } else {
            ":".into()
        },
        ssh = scene.ssh.client().program.display(),
    );
    crate::fork_lock::write_program(&path, body).expect("write the taking ssh");
    path
}

fn armed(scene: &Scene) -> PathBuf {
    scene.dir.path().join("armed")
}

/// Have the next start find its name taken.
fn arm(scene: &Scene) {
    crate::fork_lock::write_file(armed(scene), b"").expect("arm the ssh");
}

/// How many starts found their name taken, each by a record of its own.
fn taken(scene: &Scene) -> usize {
    let taken = std::fs::read_to_string(scene.dir.path().join("taken")).unwrap_or_default();
    let records = taken.lines().filter(|at| {
        let name = at.rsplit('/').next().unwrap_or_default();
        name.len() == 16 && Path::new(at).join("said").is_file()
    });
    records.count()
}

/// The tab says its host started nothing.
fn says_refused(app: &mut App) {
    land(app);
    eventually("the tab to say its host refused", || {
        shown(app).contains("run it no more")
    });
}

/// A new tab's start and `^a R`'s: refused by the host, the tab says so and
/// nothing runs, and the next `^a R` starts one program.
#[test]
fn a_start_by_a_name_its_host_has_runs_nothing_until_the_next() {
    let Some(scene) = Scene::new("rt-name-taken") else {
        return;
    };
    scene.run(|scene| {
        scene.note_way(Some(taking_names(scene, false)), &[]);
        let mut app = scene.app_as_noted();
        arm(scene);
        app.dispatch_command(&format!("tab @rt-name-taken {}", scene.noting()));
        says_refused(&mut app);
        assert_eq!((taken(scene), scene.starts()), (1, vec![]));
        assert!(!restart(&mut app), "asked about a program that never ran");
        lands_jarred(&mut app);
        let first = scene.start(1);

        arm(scene);
        assert!(restart(&mut app), "a live program ended unasked");
        says_refused(&mut app);
        assert_eq!((taken(scene), scene.starts().len()), (2, 1));
        assert!(!alive(first), "its last program runs on");
        assert!(!restart(&mut app), "asked about a program that never ran");
        lands_jarred(&mut app);
        scene.start(2);
        scene.close(&mut app);
    });
}

/// The answer lost as well: the host's record of the earlier start isn't
/// taken for the tab's program, and one is started under another name.
#[test]
fn a_start_by_a_name_its_host_has_whose_answer_is_lost_is_sent_anew_once() {
    let Some(scene) = Scene::new("rt-name-lost") else {
        return;
    };
    scene.run(|scene| {
        scene.note_way(Some(taking_names(scene, true)), &[]);
        let mut app = scene.app_as_noted();
        arm(scene);
        app.dispatch_command(&format!("tab @rt-name-lost {}", scene.noting()));
        lands_jarred(&mut app);
        assert_eq!(taken(scene), 1, "premise: its name was taken");
        scene.start(1);
        scene.close(&mut app);
        assert_eq!(scene.starts().len(), 1);
    });
}
