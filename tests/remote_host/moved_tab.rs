//! `:detach tab` by the real binaries, for a tab on a remote host: its program
//! runs on there, `spyc attach` of the session it moved to has it, and so has
//! `:attach` in the spyc it left; two spycs with tabs on one host; and a tab
//! whose link drops.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::super::ssh_host::SshHost;
use super::super::{fork_lock, patience, running, test_programs};
use super::refuter::EndsSshs;
use super::{ENDED, Spyc, end_by_pid, scratch};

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

/// All that spyc's event logs say.
fn logged(root: &Path) -> String {
    let files = std::fs::read_dir(root.join("state/spyc/events")).expect("the event logs");
    let logs = files.filter_map(|e| std::fs::read_to_string(e.ok()?.path()).ok());
    logs.collect()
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

/// A program at `root/name` that notes its pid, says `HERE-`, and keeps what is
/// typed into it in `root/name.typed`.
fn keeping(root: &Path, name: &str) -> PathBuf {
    let program = root.join(name);
    fork_lock::write_program(
        &program,
        format!(
            "#!/bin/sh\necho $$ >> '{}'\necho HERE-$$\nexec tee -a '{}.typed'\n",
            root.join("noted").display(),
            program.display()
        ),
    )
    .expect("write the program");
    program
}

/// Wait until the program [`keeping`] made at `program` has `line`.
fn wait_typed(program: &Path, line: &str, spyc: &Spyc) {
    let kept = PathBuf::from(format!("{}.typed", program.display()));
    wait_for(&format!("the program to have {line:?}"), spyc, || {
        let text = std::fs::read_to_string(&kept).unwrap_or_default();
        text.lines().any(|l| l == line).then_some(())
    });
}

/// From the pane to the list.
fn to_the_list(spyc: &Spyc) {
    spyc.type_keys(b"\x01");
    std::thread::sleep(Duration::from_millis(300));
    spyc.type_keys(b"k");
    std::thread::sleep(Duration::from_millis(300));
}

/// `:attach` in the spyc the tab left has it back, though the spyc that had it
/// meanwhile reached the same jar from this same machine.
#[test]
fn a_remote_tab_comes_back_to_the_spyc_it_left() {
    let Some(host) = SshHost::start() else {
        return;
    };
    let (_dir, root) = scratch();
    let _ends = EndsSshs(&root);
    let _noted = EndsNoted(&root);
    let program = keeping(&root, "stays");
    let spyc = Spyc::start(&root, &host);
    spyc.wait_shown("\x1b[?2026l");
    spyc.type_keys(format!(":tab @far {}\r", program.display()).as_bytes());
    spyc.wait_shown("HERE-");
    let first = noted(&root)[0];
    to_the_list(&spyc);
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
    next.type_keys(b"there\r");
    wait_typed(&program, "there", &next);
    drop(next);
    wait_for("the first spyc to let it go", &spyc, || {
        (sessions_with(&root, "stays") == [name.clone()]).then_some(())
    });

    let taken_back = || logged(&root).matches("taken back from its jar").count();
    let before = taken_back();
    spyc.type_keys(format!(":attach tab {name}\r").as_bytes());
    wait_for("the first spyc to have the tab again", &spyc, || {
        (taken_back() > before).then_some(())
    });
    spyc.type_keys(b"back\r");
    wait_typed(&program, "back", &spyc);
    assert!(
        !spyc.text().contains("AllowTcpForwarding"),
        "it blamed sshd's configuration"
    );
    assert_eq!(noted(&root), [first], "started again");
    assert!(running::runs(first));
}

/// Every connection to the host is closed, as when its sshd restarts: the tab
/// comes back with no key pressed, its program the one there was.
#[test]
fn a_remote_tab_whose_link_drops_comes_back_by_itself() {
    let Some(host) = SshHost::start() else {
        return;
    };
    let (_dir, root) = scratch();
    let _ends = EndsSshs(&root);
    let _noted = EndsNoted(&root);
    let program = keeping(&root, "stays");
    let spyc = Spyc::start(&root, &host);
    spyc.wait_shown("\x1b[?2026l");
    spyc.type_keys(format!(":tab @far {}\r", program.display()).as_bytes());
    spyc.wait_shown("HERE-");
    let first = noted(&root)[0];
    let taken_back = || logged(&root).matches("taken back from its jar").count();
    for time in 1..=2 {
        host.drop_link();
        wait_for("the tab to be back", &spyc, || {
            (taken_back() == time).then_some(())
        });
        let line = format!("again {time}");
        spyc.type_keys(format!("{line}\r").as_bytes());
        wait_typed(&program, &line, &spyc);
    }
    assert_eq!(noted(&root), [first], "started again");
    assert!(running::runs(first));
}

/// The link drops as the program prints 2 MB, five times over: each time the
/// tab comes back to the end of it, and the program still reads what is typed.
#[test]
fn a_remote_tab_whose_link_drops_as_its_program_prints_shows_it_to_the_end() {
    let Some(host) = SshHost::start() else {
        return;
    };
    let (_dir, root) = scratch();
    let _ends = EndsSshs(&root);
    let _noted = EndsNoted(&root);
    let (file, began) = (root.join("lines"), root.join("began"));
    std::fs::write(&file, "a line of 20 bytes.\n".repeat(100_000)).expect("write the lines");
    let program = root.join("prints");
    let script = test_programs::prints_a_file_for_each_line(&file, &began);
    let noted_in = root.join("noted");
    fork_lock::write_program(
        &program,
        format!("#!/bin/sh\necho $$ >> '{}'\n{script}\n", noted_in.display()),
    )
    .expect("write the program");
    let spyc = Spyc::start(&root, &host);
    spyc.wait_shown("\x1b[?2026l");
    spyc.type_keys(format!(":tab @far {}\r", program.display()).as_bytes());
    spyc.wait_shown("ready");
    let taken_back = || logged(&root).matches("taken back from its jar").count();
    for time in 1..=5 {
        let line = format!("r{time}");
        spyc.type_keys(format!("{line}\r").as_bytes());
        wait_for("the program to print", &spyc, || {
            let text = std::fs::read_to_string(&began).unwrap_or_default();
            text.lines().any(|l| l == line).then_some(())
        });
        host.drop_link();
        wait_for("the tab to be back", &spyc, || {
            (taken_back() == time).then_some(())
        });
        spyc.wait_shown(&format!("end-{line}"));
    }
    let asked = std::fs::read_to_string(&began).expect("what was asked");
    assert_eq!(asked, "r1\nr2\nr3\nr4\nr5\n", "asked once each");
    assert_eq!(noted(&root).len(), 1, "started again");
}

/// `:q` while the link stands still: the first line that says what it waits
/// for says that `^c` leaves it. Left alone, it ends the program once the link
/// moves.
#[test]
fn a_quit_in_a_stall_says_at_once_that_ctrl_c_leaves_it() {
    let Some(host) = SshHost::start() else {
        return;
    };
    let (_dir, root) = scratch();
    let _ends = EndsSshs(&root);
    let _noted = EndsNoted(&root);
    let program = keeping(&root, "stays");
    let spyc = Spyc::start(&root, &host);
    spyc.wait_shown("\x1b[?2026l");
    spyc.type_keys(format!(":tab @far {}\r", program.display()).as_bytes());
    spyc.wait_shown("HERE-");
    let pid = noted(&root)[0];
    to_the_list(&spyc);
    let stall = host.stall_link();
    spyc.type_keys(b":q\r");
    spyc.wait_shown("quit anyway?");
    spyc.type_keys(b"y");
    spyc.wait_shown("^c leaves");
    let text = spyc.text();
    let first = text.lines().find(|l| l.contains("spyc: waiting for"));
    let first = first.expect("a line that says what it waits for");
    assert!(first.contains("^c leaves"), "{first:?}");
    drop(stall);
    spyc.wait_shown(ENDED);
    assert!(!running::runs(pid), "the quit left its program");
}

/// `^c` typed as `:q` waits on a link that stands still ends the wait, and
/// leaves the program running on its host.
#[test]
fn ctrl_c_ends_a_quit_in_a_stall_and_leaves_its_program() {
    let Some(host) = SshHost::start() else {
        return;
    };
    let (_dir, root) = scratch();
    let _ends = EndsSshs(&root);
    let _noted = EndsNoted(&root);
    let program = keeping(&root, "left");
    let spyc = Spyc::start(&root, &host);
    spyc.wait_shown("\x1b[?2026l");
    spyc.type_keys(format!(":tab @far {}\r", program.display()).as_bytes());
    spyc.wait_shown("HERE-");
    let pid = noted(&root)[0];
    to_the_list(&spyc);
    let stall = host.stall_link();
    spyc.type_keys(b":q\r");
    spyc.wait_shown("quit anyway?");
    spyc.type_keys(b"y");
    spyc.wait_shown("^c leaves");
    spyc.type_keys(b"\x03");
    spyc.wait_shown("remote host far was unavailable");
    spyc.wait_shown(ENDED);
    assert!(running::runs(pid), "the quit ended its program");
    drop(stall);
}

/// Two spycs with tabs on one host, and one quits: the other's tab goes on.
#[test]
fn a_spyc_that_quits_leaves_another_spycs_tab_on_that_host() {
    let Some(host) = SshHost::start() else {
        return;
    };
    let (_dir, root) = scratch();
    let _ends = EndsSshs(&root);
    let _noted = EndsNoted(&root);
    let programs = [keeping(&root, "ones"), keeping(&root, "others")];
    let [one, other] = &programs.each_ref().map(|program| {
        let spyc = Spyc::start(&root, &host);
        spyc.wait_shown("\x1b[?2026l");
        spyc.type_keys(format!(":tab @far {}\r", program.display()).as_bytes());
        spyc.wait_shown("HERE-");
        spyc
    });
    let pids = noted(&root);
    to_the_list(other);
    other.type_keys(b":q\r");
    std::thread::sleep(Duration::from_millis(300));
    other.type_keys(b"y");
    other.wait_shown(ENDED);
    assert!(!running::runs(pids[1]), "premise: the quit ended its own");
    one.type_keys(b"goes on\r");
    wait_typed(&programs[0], "goes on", one);
    assert_eq!(noted(&root), pids);
    assert!(running::runs(pids[0]));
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
