//! `:detach tab` by the real binaries, for a tab on a remote host: its program
//! runs on there, and `spyc attach` of the session it moved to has it.

use std::path::Path;
use std::time::Duration;

use super::super::ssh_host::SshHost;
use super::super::{fork_lock, patience, running};
use super::refuter::EndsSshs;
use super::{Spyc, end_by_pid, scratch};

/// The pids the program noted, one per start.
fn noted(root: &Path) -> Vec<i32> {
    let noted = std::fs::read_to_string(root.join("noted")).unwrap_or_default();
    noted.lines().filter_map(|l| l.parse().ok()).collect()
}

struct EndsNoted<'a>(&'a Path);

impl Drop for EndsNoted<'_> {
    fn drop(&mut self) {
        let pids: Vec<u32> = noted(self.0).iter().map(|p| p.unsigned_abs()).collect();
        end_by_pid(&pids);
    }
}

/// The session spyc's event log says it detached the tab into.
fn moved_into(root: &Path) -> Option<String> {
    let files = std::fs::read_dir(root.join("state/spyc/events")).ok()?;
    files.filter_map(Result::ok).find_map(|e| {
        let log = std::fs::read_to_string(e.path()).ok()?;
        let (_, name) = log.split_once("into session ")?;
        let name = name.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '-'));
        name.into_iter().next().map(str::to_string)
    })
}

/// The names of the saved sessions that hold `needle`.
fn sessions_with(root: &Path, needle: &str) -> Vec<String> {
    let files = std::fs::read_dir(root.join("state/spyc/sessions")).expect("the sessions");
    let saved = files.filter_map(|e| std::fs::read_to_string(e.ok()?.path()).ok());
    (saved.filter(|text| text.contains(needle)))
        .filter_map(|text| {
            let saved: serde_json::Value = serde_json::from_str(&text).ok()?;
            Some(saved["name"].as_str()?.to_string())
        })
        .collect()
}

/// Wait for `found` to find it.
fn wait_for<T>(what: &str, spyc: &Spyc, found: impl Fn() -> Option<T>) -> T {
    let mut patience = patience::Patience::new(what);
    loop {
        if let Some(found) = found() {
            return found;
        }
        patience.tick(|| spyc.text());
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_remote_tab_moved_out_runs_on_in_the_session_it_moved_to() {
    let Some(host) = SshHost::start() else {
        return;
    };
    let (_dir, root) = scratch();
    let _ends = EndsSshs(&root);
    let _noted = EndsNoted(&root);
    let program = root.join("stays");
    fork_lock::write_program(
        &program,
        format!(
            "#!/bin/sh\necho $$ >> '{}'\necho HERE-$$\nexec cat\n",
            root.join("noted").display()
        ),
    )
    .expect("write the program");

    let spyc = Spyc::start(&root, &host);
    spyc.wait_shown("\x1b[?2026l");
    spyc.type_keys(format!(":tab @far {}\r", program.display()).as_bytes());
    spyc.wait_shown("HERE-");
    let first = noted(&root)[0];
    // The list, from the pane.
    spyc.type_keys(b"\x01");
    std::thread::sleep(Duration::from_millis(300));
    spyc.type_keys(b"k");
    std::thread::sleep(Duration::from_millis(300));
    spyc.type_keys(b":detach tab\r");
    let name = wait_for("the tab's own session", &spyc, || moved_into(&root));
    let with_name = root.join("spyc-attach");
    fork_lock::write_program(
        &with_name,
        format!(
            "#!/bin/sh\nexec '{}' attach {name}\n",
            env!("CARGO_BIN_EXE_spyc")
        ),
    )
    .expect("spyc attach");
    let next = Spyc::start_as(&root, &host, "", "", &with_name, &[]);
    next.wait_shown("HERE-");
    // The first spyc has let it go once its own session has no such tab.
    wait_for("the first spyc to let it go", &spyc, || {
        (sessions_with(&root, "stays") == [name.clone()]).then_some(())
    });
    assert!(running::runs(first), "moving it out ended its program");
    assert_eq!(noted(&root), [first], "started again");
}
