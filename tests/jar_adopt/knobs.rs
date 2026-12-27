//! A debug spyc's knobs (#1793): the variables a test sets to reach a pause
//! point, a fault point or a shortened wait are spyc's and its jars' alone.
//! A spyc started with every one of them set starts a program each way it
//! can that no other test covers: Lua's `os.execute`, a clipboard helper,
//! the system opener, `claude mcp` from the wiring prompt, `spyc-jar
//! build-info`, and a tab's program in its jar. None of those programs'
//! environments has any knob.

use super::*;
use crate::fork_lock::{Fork, copy_program, write_program};

/// Every debug knob spyc or its jar reads (`scripts/binary-size.sh`'s
/// list, `spyc_jar::knobs::NAMES`).
const KNOBS: [&str; 27] = [
    "SPYC_JAR_TEST_LIFELINE",
    "SPYC_PAUSE",
    "SPYC_PAUSE_DIR",
    "SPYC_PANIC_AT",
    "SPYC_HANDOVER_FAULT",
    "SPYC_JAR_PAUSE",
    "SPYC_JAR_PAUSE_DIR",
    "SPYC_JAR_PANIC_AT",
    "SPYC_JAR_PANIC",
    "SPYC_JAR_TIMEOUT_FAULT",
    "SPYC_JAR_RESUME_FAULT",
    "SPYC_JAR_THREAD_FAULT",
    "SPYC_JAR_HOLDER_FAULT",
    "SPYC_JAR_EXEC_FAULT",
    "SPYC_JAR_STRETCH",
    "SPYC_JAR_END_GAP",
    "SPYC_JAR_HOLD_WRITERS",
    "SPYC_JAR_SOCKET_CHECK_MS",
    "SPYC_JAR_SOCKET_FIRST_CHECK_MS",
    "SPYC_JAR_START_NOTICE_MS",
    "SPYC_ATTACH_HOLD_INPUT",
    "SPYC_JAR_REAP_FAULT",
    "SPYC_JAR_LOCK_FAULT",
    "SPYC_RELEASE_ANSWER_WAIT_MS",
    "SPYC_RELEASE_LOOP_WAIT_MS",
    "SPYC_DRAWN_NAMES",
    "SPYC_END_UNTIMED",
];

/// Each knob but the lifeline, which every test's spyc is started with,
/// set to a value that asks for nothing: a point no code has, a directory
/// with no FIFO in it, a file that isn't there, a wait that isn't a number.
/// `SPYC_JAR_REAP_FAULT` asks with any value, for a jar to reap its program
/// as it ends, and no program here ends while the test looks.
fn knob_env(dirs: &Dirs) -> Vec<(&'static str, std::ffi::OsString)> {
    let empty = dirs.root.path().join("no-fifos");
    std::fs::create_dir_all(&empty).unwrap();
    let absent = dirs.root.path().join("not-there");
    KNOBS
        .iter()
        .filter(|k| **k != crate::test_jars::LIFELINE)
        .map(|k| {
            let v = match *k {
                "SPYC_PAUSE_DIR" | "SPYC_JAR_PAUSE_DIR" => empty.clone().into_os_string(),
                "SPYC_JAR_HOLD_WRITERS" | "SPYC_ATTACH_HOLD_INPUT" => {
                    absent.clone().into_os_string()
                }
                _ => "none-such".into(),
            };
            (*k, v)
        })
        .collect()
}

/// A spyc started from `binary` with every knob set, and `extra`.
fn start_with_knobs(
    binary: &Path,
    dirs: &Dirs,
    extra: &[(&'static str, std::ffi::OsString)],
) -> Spyc {
    let mut env = knob_env(dirs);
    env.extend(extra.iter().cloned());
    let env: Vec<(&str, &std::ffi::OsStr)> = env.iter().map(|(k, v)| (*k, v.as_os_str())).collect();
    Spyc::start_from_env(binary, dirs, &[], &env)
}

/// A program at `path` that writes its environment to `seen`, its
/// standard input read first, then prints `then`.
fn env_writer(path: &Path, seen: &Path, then: &str) {
    write_program(
        path,
        format!(
            "#!/bin/sh\ncat > /dev/null\nenv > {0}.new; mv {0}.new {0}\nprintf '%s\\n' '{then}'\n",
            seen.display()
        ),
    )
    .unwrap();
}

/// The knobs in the environment written to `seen`, which must be one: its
/// `HOME` is there.
fn knobs_seen(seen: &Path) -> Vec<String> {
    let got = std::fs::read_to_string(seen).unwrap();
    assert!(
        got.lines().any(|l| l.starts_with("HOME=")),
        "premise: the program's environment is read: {got}"
    );
    got.lines()
        .filter(|l| KNOBS.iter().any(|k| l.starts_with(&format!("{k}="))))
        .map(String::from)
        .collect()
}

/// Lua's `os.execute`, from `init.lua`: the C library's `system`, which
/// hands the program spyc's own environment.
#[test]
fn a_program_luas_os_execute_starts_sees_no_debug_knob() {
    let dirs = dirs();
    std::fs::write(dirs.home.join(".spycrc.toml"), "[pane]\njars = false\n").unwrap();
    let seen = dirs.root.path().join("env");
    let cfg = dirs.home.join(".config");
    std::fs::create_dir_all(cfg.join("spyc")).unwrap();
    std::fs::write(
        cfg.join("spyc/init.lua"),
        format!(
            "os.execute(\"env > {0}.new; mv {0}.new {0}\")\n",
            seen.display()
        ),
    )
    .unwrap();
    let mut left = Leftovers(Vec::new());
    let spyc = start_with_knobs(
        Path::new(env!("CARGO_BIN_EXE_spyc")),
        &dirs,
        &[("XDG_CONFIG_HOME", cfg.into_os_string())],
    );
    left.0.push(spyc.pid());
    spyc.eventually("init.lua's os.execute writes its environment", || {
        seen.exists()
    });
    let knobs = knobs_seen(&seen);
    assert!(
        knobs.is_empty(),
        "spyc passed {knobs:?} on to a program Lua's os.execute started"
    );
    spyc.crash();
}

/// A clipboard helper (`$SPYC_CLIPBOARD`), which `yf` runs to copy a path.
#[test]
fn a_clipboard_helper_sees_no_debug_knob() {
    let dirs = dirs();
    std::fs::write(dirs.home.join(".spycrc.toml"), "[pane]\njars = false\n").unwrap();
    std::fs::write(dirs.project.join("listed-mark"), "").unwrap();
    let seen = dirs.root.path().join("env");
    let helper = dirs.root.path().join("clipboard");
    env_writer(&helper, &seen, "");
    let mut left = Leftovers(Vec::new());
    let spyc = start_with_knobs(
        Path::new(env!("CARGO_BIN_EXE_spyc")),
        &dirs,
        &[("SPYC_CLIPBOARD", helper.into_os_string())],
    );
    left.0.push(spyc.pid());
    spyc.eventually("the project listed", || spyc.shows("listed-mark"));
    spyc.type_keys(b"yf");
    spyc.eventually("the clipboard helper writes its environment", || {
        seen.exists()
    });
    let knobs = knobs_seen(&seen);
    assert!(
        knobs.is_empty(),
        "spyc passed {knobs:?} on to its clipboard helper"
    );
    spyc.crash();
}

/// The system opener: a URL picked with `^a u` and opened (an uppercase
/// label), which the `open` crate hands to `xdg-open` from `PATH`. Linux
/// only: macOS's opener is `/usr/bin/open`, which no `PATH` replaces.
#[cfg(target_os = "linux")]
#[test]
fn the_system_opener_sees_no_debug_knob() {
    let dirs = dirs();
    std::fs::write(
        dirs.home.join(".spycrc.toml"),
        "[pane]\njars = false\ntabs = [\"sh -c 'printf https://example.invalid/knob-mark; exec cat'\"]\n",
    )
    .unwrap();
    let seen = dirs.root.path().join("env");
    let bin = dirs.root.path().join("opener");
    std::fs::create_dir_all(&bin).unwrap();
    env_writer(&bin.join("xdg-open"), &seen, "");
    let path = std::env::join_paths(
        std::iter::once(bin).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let mut left = Leftovers(Vec::new());
    let spyc = start_with_knobs(
        Path::new(env!("CARGO_BIN_EXE_spyc")),
        &dirs,
        &[("PATH", path)],
    );
    left.0.push(spyc.pid());
    spyc.eventually("the tab shows the URL", || spyc.shows("knob-mark"));
    spyc.type_keys(b"\x01u");
    spyc.type_keys(b"A");
    spyc.eventually("the opener writes its environment", || seen.exists());
    let knobs = knobs_seen(&seen);
    assert!(
        knobs.is_empty(),
        "spyc passed {knobs:?} on to the system opener"
    );
    spyc.crash();
}

/// `claude mcp`, which spyc runs once the wiring prompt a claude tab
/// brings up is answered `y`: a stand-in `claude` first on `PATH`. Linux
/// only: an organization's `managed-mcp.json` or `managed-settings.json`
/// can keep spyc from running `claude mcp` at all, and macOS's live under
/// `/Library`, where a managed Mac has them and no test can move them.
#[cfg(target_os = "linux")]
#[test]
fn claude_mcp_from_the_wiring_prompt_sees_no_debug_knob() {
    for managed in [
        "/etc/claude-code/managed-mcp.json",
        "/etc/claude-code/managed-settings.json",
    ] {
        assert!(
            !Path::new(managed).exists(),
            "premise: no {managed} decides claude's MCP servers"
        );
    }
    let dirs = dirs_with_agent("printf ready-mark; exec cat");
    let seen = dirs.root.path().join("env");
    let bin = dirs.root.path().join("cli");
    std::fs::create_dir_all(&bin).unwrap();
    env_writer(&bin.join("claude"), &seen, "");
    let path = format!("{}:/usr/bin:/bin", bin.display());
    let mut left = Leftovers(Vec::new());
    let spyc = start_with_knobs(
        Path::new(env!("CARGO_BIN_EXE_spyc")),
        &dirs,
        &[("PATH", path.into())],
    );
    left.0.push(spyc.pid());
    spyc.eventually("the agent-wiring question", || {
        squeezed(&spyc.since_last_screen()).contains("[y]yes[n]no")
    });
    spyc.type_keys(b"y");
    spyc.eventually("claude mcp writes its environment", || seen.exists());
    let knobs = knobs_seen(&seen);
    assert!(knobs.is_empty(), "spyc passed {knobs:?} on to claude mcp");
    spyc.crash();
}

/// A tab's program, run by its jar: spyc hands the jar the jar's own knobs,
/// and the jar passes none on to its program.
#[test]
fn a_tabs_program_in_a_jar_sees_no_debug_knob() {
    let dirs = dirs();
    let seen = dirs.root.path().join("env");
    std::fs::write(
        dirs.home.join(".spycrc.toml"),
        format!(
            "[pane]\njars = true\ntabs = [\"sh -c 'env > {0}.new; mv {0}.new {0}; exec cat'\"]\n",
            seen.display()
        ),
    )
    .unwrap();
    let mut left = Leftovers(Vec::new());
    let spyc = start_with_knobs(Path::new(env!("CARGO_BIN_EXE_spyc")), &dirs, &[]);
    left.0.push(spyc.pid());
    spyc.eventually("the tab's program writes its environment", || seen.exists());
    let knobs = knobs_seen(&seen);
    assert!(
        knobs.is_empty(),
        "spyc's jar passed {knobs:?} on to its tab's program"
    );
    spyc.crash();
}

/// `spyc-jar build-info`, which spyc runs to check the jar binary beside it
/// as it starts its jar store: here a stand-in that writes its environment
/// and names no build, beside a copy of spyc.
#[test]
fn spyc_jar_build_info_sees_no_debug_knob() {
    let dirs = dirs();
    std::fs::write(dirs.home.join(".spycrc.toml"), "[pane]\njars = true\n").unwrap();
    let seen = dirs.root.path().join("env");
    let bin = dirs.root.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let spyc_copy = bin.join("spyc");
    copy_program(Path::new(env!("CARGO_BIN_EXE_spyc")), &spyc_copy).unwrap();
    env_writer(&bin.join("spyc-jar"), &seen, "no-such-build");
    let mut left = Leftovers(Vec::new());
    let spyc = start_with_knobs(&spyc_copy, &dirs, &[]);
    left.0.push(spyc.pid());
    spyc.eventually("build-info writes its environment", || seen.exists());
    let knobs = knobs_seen(&seen);
    assert!(
        knobs.is_empty(),
        "spyc passed {knobs:?} on to spyc-jar build-info"
    );
    spyc.crash();
}

/// A debug spyc started with a knob in its environment `exec`s itself
/// without it, keeping the name it was started by (`argv[0]`), which clap's
/// usage names it by. Started through a link named `other-name`, with a
/// knob and an argument it refuses, spyc's usage names `other-name`, not
/// the file the link leads to, which the restart runs.
#[test]
fn a_spyc_restarted_without_its_knobs_keeps_its_argv0() {
    let dirs = dirs();
    let link = dirs.root.path().join("other-name");
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_spyc"), &link).unwrap();
    let out = std::process::Command::new(&link)
        .arg("--no-such-flag")
        .env_clear()
        .env(crate::test_jars::LIFELINE, crate::test_jars::lifeline())
        .env("SPYC_PANIC_AT", "none-such")
        .fork_output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        out.status.code(),
        Some(2),
        "premise: spyc refused the argument: {said}"
    );
    assert!(
        said.contains("Usage: other-name "),
        "spyc's restart without its knobs lost its argv[0]: {said}"
    );
}
