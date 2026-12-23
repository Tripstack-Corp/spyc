//! #2521: a tab whose program printed past its jar's window while no spyc
//! ran, taken back by `spyc -r`.

use super::*;
use spyc_jar::pause::Gate;

/// A jar's window: how far ahead of its owner it reads its program.
const WINDOW: u64 = 1 << 20;

/// How much the program of the jar at `socket` has printed.
fn printed(socket: &Path) -> u64 {
    let log = described(socket, "log").unwrap_or_default();
    let head = log.split(" printed").next().unwrap_or_default();
    head.rsplit(' ').next().unwrap().parse().unwrap_or(0)
}

/// `spyc -r` takes back a tab whose program printed three windows since its
/// spyc was killed, and the program prints on: the new spyc is sent all it
/// missed, and acknowledges it. The jar is held between two reads until the
/// new spyc owns it, so what it reads next waits on that spyc.
#[test]
fn spyc_r_takes_back_a_tab_a_window_ahead_and_its_program_prints_on() {
    let dirs = dirs_running(&test_programs::counts_flat_out());
    let pauses = dirs.root.path().join("pauses");
    std::fs::create_dir(&pauses).unwrap();
    let mut left = Leftovers(Vec::new());
    let first = Spyc::start_env(
        &dirs,
        &[],
        &[
            ("SPYC_JAR_PAUSE", "output-logged".as_ref()),
            ("SPYC_JAR_PAUSE_DIR", pauses.as_os_str()),
        ],
    );
    left.0.push(first.pid());
    first.eventually("the tab's output shows", || first.shows("n="));
    let mut socket = None;
    eventually("the session records the tab's jar", || {
        socket = saved_jar_socket(&dirs.state);
        socket.is_some()
    });
    let socket = socket.unwrap();
    for key in ["program_pid", "pid"] {
        left.0
            .extend(described(&socket, key).and_then(|p| p.parse::<i32>().ok()));
    }
    first.crash();
    eventually("the jar hears its owner go", || {
        described(&socket, "owner").is_some_and(|o| o.starts_with("none"))
    });
    let gone_at = printed(&socket);
    eventually("the program prints three windows with no owner", || {
        printed(&socket) >= gone_at + 3 * WINDOW
    });
    let point = pauses.join("output-logged");
    let made = std::process::Command::new("mkfifo")
        .arg(&point)
        .fork_status()
        .unwrap();
    assert!(made.success());
    let mut held = None;
    eventually("the jar held between two reads", || {
        held = Gate::open_now(&point).ok();
        held.is_some()
    });

    let second = Spyc::start(&dirs, &["-r"]);
    left.0.push(second.pid());
    second.eventually("the restore picker", || second.shows("Enter restore"));
    // As `spyc_r_after_a_kill_takes_the_running_program_back` types it.
    let mut typed: Option<Instant> = None;
    second.eventually("the new spyc owns the jar", || {
        if typed.is_none_or(|t| t.elapsed() >= Duration::from_secs(2)) {
            second.type_keys(b"\r");
            typed = Some(Instant::now());
        }
        described(&socket, "owner_pid") == Some(second.pid().to_string())
    });
    let taken_at = printed(&socket);
    // Passed freely from here on.
    std::fs::remove_file(&point).unwrap();
    drop(held);
    second.eventually("the program prints two windows more", || {
        printed(&socket) >= taken_at + 2 * WINDOW
    });
    second.eventually("the restored tab shows it", || second.shows("n="));
}
