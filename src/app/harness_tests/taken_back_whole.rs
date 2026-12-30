//! A program's output across each way from one spyc to the next: a kill, a
//! handover (`^d`, `:upgrade`) and a tab moved to a session of its own. The
//! first spyc goes with output it has acknowledged and never shown, and the
//! program prints on until its jar holds none of that. The next shows a task
//! as if the first had never gone, and a tab's last lines, each once.

use std::path::Path;
use std::time::Duration;

use super::jar_start::{
    built_jar, eventually, jar_app, jar_says, land, short_dir, shows, type_into,
};
use super::*;
use crate::handover_fault::Point;
use crate::pane::output_tail::TASK_BUFFER_CAP;
use crate::state::sessions::Manifest;

/// A jar's window, how much of its output it keeps, and its largest read.
const WINDOW: u64 = 1 << 20;
const RING: u64 = 4 << 20;
const READ: u64 = 8 << 10;

const LAST: u32 = 1_200_000;

/// The numbered lines the program prints, as its file has them.
fn lines() -> String {
    use std::fmt::Write as _;
    (0..=LAST).fold(String::new(), |mut all, i| {
        writeln!(all, "{i:09}").unwrap();
        all
    })
}

/// The program, in `dir`: it prints the lines once asked to.
fn program(dir: &Path) -> String {
    let file = dir.join("lines");
    std::fs::write(&file, lines()).unwrap();
    let script = crate::test_programs::prints_a_file_for_each_line(&file, &dir.join("began"));
    let program = super::jar_start::script(dir, "program", &script);
    program.display().to_string()
}

/// How many bytes the program of the jar at `socket` has printed, and the
/// oldest the jar holds.
fn printed_and_base(socket: &Path) -> (u64, u64) {
    let log = jar_says(socket, "log").expect("the jar's log");
    let numbers: Vec<u64> = log
        .split([' ', ','])
        .filter_map(|word| word.parse().ok())
        .collect();
    let [_, _, printed, base] = numbers[..] else {
        panic!("{log}");
    };
    (printed, base)
}

#[derive(Clone, Copy, Debug)]
enum Goes {
    Killed,
    HandedOver,
    Moved,
}

/// `app` goes, and what the next spyc restores.
fn goes(mut app: App, how: Goes) -> Manifest {
    let manifest = match how {
        Goes::Killed => {
            let saved = app.build_manifest();
            for (_, host) in app.jar_hosts() {
                host.sever_jar();
            }
            saved
        }
        Goes::HandedOver => {
            app.state.session_name = Some("HANDED".into());
            let saved = app.save_released(Point::DetachSaved).unwrap();
            let id = saved.id();
            app.release_jars(saved, Point::DetachReleased);
            let saved = crate::state::sessions::load_manifests();
            saved
                .into_iter()
                .find(|m| m.id == id)
                .expect("it was saved")
        }
        Goes::Moved => {
            let (tab, owner) = {
                let tabs = app.runtime.project().pane_tabs.as_ref().unwrap();
                let info = tabs.active_info();
                (info.id.clone(), info.claim_owner.clone())
            };
            let moved = app.moved_tab_manifest(&tab, &owner, "MOVED").unwrap();
            app.let_tab_go(&tab, owner, "MOVED");
            moved
        }
    };
    std::mem::forget(app);
    manifest
}

/// `printed` with each line's end as the program's terminal should give it.
/// macOS's gives the `\r` before a `\n` twice where its queue was full between the
/// two.
fn each_return_once(printed: &[u8]) -> Vec<u8> {
    if !cfg!(target_os = "macos") {
        return printed.to_vec();
    }
    let text = String::from_utf8(printed.to_vec()).expect("digits");
    text.replace("\r\r\n", "\r\n").into_bytes()
}

/// A capture whose spyc goes with a full queue comes back as a task that shows
/// what it would have shown: the last bytes, each in its place.
fn a_capture_taken_back(how: Goes) {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut first = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        first.start_capture(&program(dir.path()), "lines", "lines");
        super::jar_captures::land(&mut first);
        eventually("the program to be ready", || {
            super::jar_captures::shown(&mut first).contains("ready")
        });
        let capture = first.runtime.pending_capture.as_mut().unwrap();
        let socket = capture.host.jar_socket().unwrap().to_path_buf();
        let before = printed_and_base(&socket).0;
        capture.host.write_all(b"r1\n").unwrap();
        // Nothing drains the queue: a window is always printed past it.
        eventually("the program to print", || {
            printed_and_base(&socket).0 >= before + WINDOW
        });
        let left_at = printed_and_base(&socket).0;
        let saved = goes(first, how);
        eventually("the program to fill what its jar keeps", || {
            printed_and_base(&socket).0 >= left_at + RING - WINDOW - 2 * READ
        });
        let (printed, base) = printed_and_base(&socket);
        assert!(base > before, "premise: the jar dropped bytes nobody saw");
        assert!(printed < u64::from(LAST) * 11, "premise: it prints on");

        let mut next = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        next.restore_tasks(&saved.tasks);
        super::jar_captures::land(&mut next);
        let mut all = lines().replace('\n', "\r\n").into_bytes();
        all.extend(b"end-r1\r\n");
        let mut got = Vec::new();
        let host = &mut next.runtime.background_tasks.tasks[0].host;
        eventually("the task to read to the end", || {
            host.drain(|bytes| got.extend_from_slice(bytes));
            got.ends_with(b"end-r1\r\n")
        });
        // The byte that ends a sequence the drop cut, then all its jar held.
        assert_eq!(got.remove(0), 0x18, "{how:?}");
        assert!(
            all.ends_with(&each_return_once(&got)),
            "{how:?}: not all that it printed since"
        );
        let begins = printed_and_base(&socket).0 - got.len() as u64;
        // It dropped a little more if the program still printed as asked.
        let held = base - 32..=base + WINDOW + 2 * READ + 32;
        assert!(held.contains(&begins), "{how:?}: {begins} for {base}");
        assert!(got.len() > TASK_BUFFER_CAP, "more than a task shows");
        host.shutdown(Duration::from_millis(500));
    });
}

#[test]
fn a_killed_spycs_capture_comes_back_showing_the_last_it_printed() {
    a_capture_taken_back(Goes::Killed);
}

#[test]
fn a_handed_over_capture_comes_back_showing_the_last_it_printed() {
    a_capture_taken_back(Goes::HandedOver);
}

/// A tab whose spyc goes as its program prints shows the last lines, each once
/// and in order, though its jar dropped all that came before them.
fn a_tab_taken_back(how: Goes) {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut first = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        assert!(first.open_pane_tab_in(&program(dir.path()), dir.path()));
        land(&mut first);
        shows(&mut first, "ready");
        let socket = {
            let tabs = first.runtime.project().pane_tabs.as_ref().unwrap();
            tabs.active().jar_socket().unwrap().to_path_buf()
        };
        let before = printed_and_base(&socket).0;
        type_into(&mut first, b"r1\n");
        eventually("the program to print", || {
            first.drain_pane_output();
            printed_and_base(&socket).0 >= before + WINDOW
        });
        let left_at = printed_and_base(&socket).0;
        let saved = goes(first, how);
        eventually("the program to print it all", || {
            printed_and_base(&socket).0 >= u64::from(LAST) * 11
        });
        let base = printed_and_base(&socket).1;
        assert!(base > left_at, "premise: the jar dropped what it had sent");

        let mut next = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        next.restore_session(&saved);
        land(&mut next);
        shows(&mut next, "end-r1");
        let tabs = next.runtime.project().pane_tabs.as_ref().unwrap();
        let text = tabs.active().last_lines(500).join("\n");
        let numbers: Vec<u32> = (text.lines())
            .filter_map(|l| l.trim_end().parse().ok())
            .collect();
        let first = LAST + 1 - u32::try_from(numbers.len()).unwrap();
        assert!(numbers.len() > 400, "{how:?}: {text}");
        assert!(numbers.iter().copied().eq(first..=LAST), "{how:?}: {text}");
        let asked = std::fs::read_to_string(dir.path().join("began")).unwrap();
        assert_eq!(asked, "r1\n", "{how:?}: asked once");
        let tabs = next.runtime.project_mut().pane_tabs.as_mut().unwrap();
        tabs.active_mut()
            .shutdown_reporting(Duration::from_millis(500), || {});
    });
}

#[test]
fn a_killed_spycs_tab_comes_back_showing_the_last_lines_once() {
    a_tab_taken_back(Goes::Killed);
}

#[test]
fn a_handed_over_tab_comes_back_showing_the_last_lines_once() {
    a_tab_taken_back(Goes::HandedOver);
}

#[test]
fn a_moved_tab_comes_back_showing_the_last_lines_once() {
    a_tab_taken_back(Goes::Moved);
}
