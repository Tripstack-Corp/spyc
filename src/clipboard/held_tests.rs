//! The clipboard helpers' input and output reach their ends whatever else
//! holds them (#1323). spyc starts children from many threads, and Rust on
//! macOS makes a pipe with `pipe`, marking it close-on-exec a moment later: a
//! child another thread starts in that moment keeps a copy of the pipe for
//! its life, and a reader waiting for the pipe's end waits that long. Each
//! test does by construction what that race leaves behind: another process
//! holding a copy of what the helper writes to (paste's output and error) or
//! of what spyc gives it to read (copy's input).

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Set in the copy of the test binary that runs [`a_copy_whose_descriptors_another_process_holds`].
const CHILD: &str = "SPYC_TEST_CLIPBOARD_HELD";

/// A payload longer than any pipe holds, so spyc still has its input open
/// once the helper has started.
const PAYLOAD: usize = 256 * 1024;

/// What bounds each wait below. None concludes anything: each test says
/// what it saw once the wait ends.
const BOUND: Duration = Duration::from_secs(10);

/// Whether `path` exists, waiting for it up to `bound`.
fn appears(path: &Path, bound: Duration) -> bool {
    let until = Instant::now() + bound;
    while !path.exists() {
        if Instant::now() >= until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    true
}

/// End the process whose pid the helper wrote to `pid_file`.
fn end(pid_file: &Path) {
    let pid = fs::read_to_string(pid_file).expect("the helper wrote its child's pid");
    let pid = rustix::process::Pid::from_raw(pid.trim().parse().expect("a pid"))
        .expect("a pid above zero");
    let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
}

/// Paste's output: the helper prints the clipboard and exits, and a process
/// it started holds its output open. The paste is what the helper printed.
#[test]
#[ignore = "red until #1323 (fix/clipboard-pipes-1323)"]
fn a_paste_whose_output_another_process_holds_is_what_the_helper_printed() {
    let dir = tempfile::tempdir().unwrap();
    let pid = dir.path().join("pid");
    let script = format!(
        "sleep 600 </dev/null 2>/dev/null & echo $! > '{}'; printf pasted",
        pid.display()
    );
    let pasted = super::capture("/bin/sh", &["-c", &script]);
    end(&pid);
    assert_eq!(pasted.expect("the helper succeeded"), "pasted");
}

/// Paste's error: the helper says why it failed and exits, and a process it
/// started holds its error output open. The paste's error says why.
#[test]
#[ignore = "red until #1323 (fix/clipboard-pipes-1323)"]
fn a_paste_whose_error_output_another_process_holds_says_why_it_failed() {
    let dir = tempfile::tempdir().unwrap();
    let pid = dir.path().join("pid");
    let script = format!(
        "sleep 600 </dev/null >/dev/null & echo $! > '{}'; echo 'no display' >&2; exit 1",
        pid.display()
    );
    let pasted = super::capture("/bin/sh", &["-c", &script]);
    end(&pid);
    let err = pasted.expect_err("the helper failed");
    assert!(
        err.to_string().contains("no display"),
        "the helper's own words: {err}"
    );
}

/// The descriptors this process holds open, by path.
fn descriptors() -> Vec<PathBuf> {
    let dir = if Path::new("/proc/self/fd").is_dir() {
        Path::new("/proc/self/fd")
    } else {
        Path::new("/dev/fd")
    };
    let mut found: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .collect();
    found.sort();
    found
}

/// Run in a process of its own by
/// [`a_copy_reaches_the_helper_whatever_else_holds_its_input`]: copy to a
/// helper held at its start until every descriptor this process opened for
/// the copy has gone to a long-lived process, as the race leaves one, then
/// see the helper read its input to the end.
#[test]
#[ignore = "run in a process of its own: it hands this process's descriptors to other processes"]
fn a_copy_whose_descriptors_another_process_holds() {
    if std::env::var_os(CHILD).is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let [began, go, got, done] = ["began", "go", "got", "done"].map(|f| dir.path().join(f));
    let helper = dir.path().join("helper.sh");
    fs::write(
        &helper,
        format!(
            ": > '{}'\nwhile [ ! -e '{}' ]; do sleep 0.01; done\ncat > '{}'\n: > '{}'\n",
            began.display(),
            go.display(),
            got.display(),
            done.display()
        ),
    )
    .unwrap();
    let before = descriptors();
    let command = format!("/bin/sh {}", helper.display());
    let copying = std::thread::spawn(move || {
        super::with_reap_budget(BOUND, || {
            super::copy_via_user_command(&command, &"x".repeat(PAYLOAD))
        })
    });
    assert!(appears(&began, BOUND), "the helper started");
    let mut holders = Vec::new();
    for fd in descriptors().into_iter().filter(|d| !before.contains(d)) {
        let Ok(held) = fs::OpenOptions::new().write(true).open(&fd) else {
            continue;
        };
        holders.push(
            std::process::Command::new("/bin/sleep")
                .arg("600")
                .stdout(held)
                .spawn()
                .unwrap(),
        );
    }
    eprintln!("descriptors handed to other processes: {}", holders.len());
    fs::write(&go, "").unwrap();
    let copied = copying.join().unwrap();
    let finished = appears(&done, BOUND);
    for mut holder in holders {
        let _ = holder.kill();
        let _ = holder.wait();
    }
    copied.expect("the copy");
    assert!(
        finished,
        "the helper never saw the end of its input while another process held a copy"
    );
    assert_eq!(
        fs::metadata(&got).unwrap().len(),
        PAYLOAD as u64,
        "the whole payload"
    );
}

/// Copy's input: the helper reads the payload to its end and finishes, while
/// another process holds a copy of every descriptor spyc opened for it.
#[test]
#[ignore = "red until #1323 (fix/clipboard-pipes-1323)"]
fn a_copy_reaches_the_helper_whatever_else_holds_its_input() {
    let out = std::process::Command::new(std::env::current_exe().expect("the test binary"))
        .args([
            "--exact",
            "clipboard::held_tests::a_copy_whose_descriptors_another_process_holds",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CHILD, "1")
        .output()
        .expect("run the copy of the test binary");
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(said.contains("1 passed"), "{said}");
}

/// A helper that reads a large payload slowly, but never stops reading for
/// long, is never ended for being slow: a copy is judged on what the helper
/// does, not on a clock.
#[test]
#[ignore = "red until #1323 (fix/clipboard-pipes-1323)"]
fn a_slow_helper_that_keeps_reading_is_not_given_up_on() {
    /// The longest a helper may go without reading, here.
    const STALL: Duration = Duration::from_millis(1500);
    let dir = tempfile::tempdir().unwrap();
    let helper = dir.path().join("slow.sh");
    // 20 reads of 16 KiB, 0.15 s apart: about 3 s in all, twice STALL, and
    // never more than a tenth of it between two reads. A pipe holds the last
    // 64 KiB of it, so a writer to a pipe is still at it past STALL.
    fs::write(
        &helper,
        "i=0; while [ $i -lt 20 ]; do dd bs=16384 count=1 of=/dev/null 2>/dev/null; sleep 0.15; i=$((i+1)); done\n",
    )
    .unwrap();
    let copied = super::with_reap_budget(STALL, || {
        super::copy_via_user_command(
            &format!("/bin/sh {}", helper.display()),
            &"x".repeat(20 * 16384),
        )
    });
    copied.expect("a helper that keeps reading takes the payload");
}
