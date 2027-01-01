//! A tab whose program runs as another user, as one whose command is `sudo …`:
//! no restore and no `^a R` starts a second beside it. Pid 1, another user's on
//! every system, stands in for the program the save names; nothing here runs
//! as another user.

use super::saved::restored;
use super::survivors::restart_shows;
use super::*;
use crate::pane::jar::JarProcess;
use crate::proc_group::other_user_tests::{earlier_program_of_its_pid, others_program};
use crate::state::sessions::SavedTab;

/// A tab saved as it ran `program`, in a jar that has gone or in none.
fn saved_running(dir: &Path, program: JarProcess, jarred: bool) -> SavedTab {
    let mut tab = serde_json::json!({
        "command": marking(dir),
        "label": "sh",
        "cwd": dir,
        "pane_id": "runs-as-another-user",
        "program_state": "running",
        "jar_program": program,
    });
    if jarred {
        tab["jar_socket"] = serde_json::json!(dir.join("gone.sock"));
        tab["jar_process"] = serde_json::json!(crate::pane::jar::test_dir::gone_jar());
    }
    serde_json::from_value(tab).unwrap()
}

/// How many copies a restore of such a tab, and then `^a R` on it, started, and
/// what the tab said.
fn restored_and_restarted(program: JarProcess, jarred: bool) -> (usize, String) {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let _ends = EndsNamedIn(dir.path().join("pid"));
        let saved = saved_running(dir.path(), program, jarred);
        let mut shown = restored(&mut app, dir.path(), &saved, 0);
        if starts(dir.path()).is_empty() {
            shown = format!("{shown} | {}", restart_shows(&mut app, dir.path(), 0));
        }
        (starts(dir.path()).len(), shown)
    })
}

#[test]
fn a_tab_whose_program_runs_as_another_user_is_not_started_twice() {
    let Some(program) = others_program() else {
        return;
    };
    for jarred in [true, false] {
        let (started, shown) = restored_and_restarted(program, jarred);
        assert_eq!(started, 0, "in a jar: {jarred}: {shown}");
        assert!(shown.contains("nothing was started"), "{shown}");
    }
}

/// Once the program has gone and another user's process has its pid, the tab
/// starts, as it does where nothing has the pid.
#[test]
fn a_tab_whose_programs_pid_another_users_process_took_starts() {
    let Some(program) = earlier_program_of_its_pid() else {
        return;
    };
    for jarred in [true, false] {
        let (started, shown) = restored_and_restarted(program, jarred);
        assert_eq!(started, 1, "in a jar: {jarred}: {shown}");
    }
}
