//! `:q` ends spyc's masters. spyc runs on a PTY of its own, a host named
//! in its `[remote.hosts]`, started by a shell that keeps the terminal after
//! it as a user's shell does, so no hangup of the terminal ends a master for
//! spyc. Each master is counted by its pid.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use portable_pty::{CommandBuilder, PtySize, native_pty_system};

use super::fork_lock::{self, spawn_on};
use super::ssh_host::SshHost;
use super::{patience, processes_naming, test_jars};

/// The queries spyc makes of its terminal, and what this one answers.
const ANSWERS: &[(&[u8], &[u8])] = &[
    (b"\x1b[6n", b"\x1b[1;1R"),
    (b"\x1b[5n", b"\x1b[0n"),
    (b"\x1b[16t", b"\x1b[6;16;8t"),
    (b"\x1b[?u", b"\x1b[?0u"),
    (b"\x1b[c", b"\x1b[?62;22c"),
    (b"\x1b[0c", b"\x1b[?62;22c"),
];

/// What the shell says once spyc has ended.
const ENDED: &str = "spyc-has-ended";

/// spyc on a PTY, started by a shell that keeps the terminal.
struct Spyc {
    child: Box<dyn portable_pty::Child + Send + Sync>,
    seen: Arc<Mutex<Vec<u8>>>,
    keys: Arc<Mutex<Box<dyn Write + Send>>>,
}

impl Spyc {
    /// spyc with `host` in its `[remote.hosts]` as `far`, every directory
    /// under `root`; its `ssh` the harness's, with the harness's
    /// configuration.
    fn start(root: &Path, host: &SshHost) -> Self {
        let home = root.join("home");
        std::fs::create_dir_all(&home).expect("spyc's home");
        fork_lock::write_file(
            home.join(".spycrc.toml"),
            "[remote.hosts]\nfar = \"spyc-test-remote\"\n",
        )
        .expect("spyc's configuration");
        let client = host.client();
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).expect("a directory for ssh");
        fork_lock::write_program(
            bin.join("ssh"),
            format!(
                "#!/bin/sh\nexec '{}' {} \"$@\"\n",
                client.program.display(),
                client
                    .args
                    .iter()
                    .map(|a| format!("'{}'", a.to_string_lossy()))
                    .collect::<Vec<_>>()
                    .join(" ")
            ),
        )
        .expect("ssh as the harness runs it");
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: 30,
                cols: 200,
                pixel_width: 0,
                pixel_height: 0,
            })
            .expect("a PTY");
        let script = format!("\"$0\"; echo {ENDED}; exec cat");
        let mut cmd = CommandBuilder::new("/bin/sh");
        cmd.args(["-c", script.as_str(), env!("CARGO_BIN_EXE_spyc")]);
        cmd.cwd(root);
        cmd.env_clear();
        cmd.env(test_jars::LIFELINE, test_jars::lifeline());
        for (key, dir) in [
            ("HOME", home),
            ("XDG_STATE_HOME", root.join("state")),
            ("XDG_CONFIG_HOME", root.join("config")),
            ("XDG_DATA_HOME", root.join("data")),
            ("XDG_CACHE_HOME", root.join("cache")),
            ("XDG_RUNTIME_DIR", root.join("run")),
            ("TMPDIR", root.join("tmp")),
        ] {
            std::os::unix::fs::DirBuilderExt::mode(
                std::fs::DirBuilder::new().recursive(true),
                0o700,
            )
            .create(&dir)
            .expect("one of spyc's directories");
            cmd.env(key, dir);
        }
        cmd.env("PATH", format!("{}:/usr/bin:/bin", bin.display()));
        cmd.env("SHELL", "/bin/sh");
        cmd.env("TERM", "xterm-256color");
        if let Some(profile) = std::env::var_os("LLVM_PROFILE_FILE") {
            cmd.env("LLVM_PROFILE_FILE", profile);
        }
        let child = spawn_on(&*pair.slave, cmd).expect("start spyc");
        drop(pair.slave);
        let keys: Arc<Mutex<Box<dyn Write + Send>>> = Arc::new(Mutex::new(
            pair.master.take_writer().expect("the PTY's writer"),
        ));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let mut reader = pair.master.try_clone_reader().expect("the PTY's reader");
        {
            let (seen, keys) = (Arc::clone(&seen), Arc::clone(&keys));
            std::thread::spawn(move || {
                let _master = pair.master;
                let mut buf = [0u8; 8192];
                while let Ok(n) = reader.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    let chunk = &buf[..n];
                    for (query, answer) in ANSWERS {
                        let asked = chunk.windows(query.len()).filter(|w| w == query).count();
                        for _ in 0..asked {
                            let _ = keys.lock().unwrap().write_all(answer);
                        }
                    }
                    seen.lock().unwrap().extend_from_slice(chunk);
                }
            });
        }
        Self { child, seen, keys }
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.seen.lock().unwrap()).into_owned()
    }

    fn type_keys(&self, keys: &[u8]) {
        let mut w = self.keys.lock().unwrap();
        let _ = w.write_all(keys).and_then(|()| w.flush());
    }

    fn wait_shown(&self, needle: &str) {
        patience::until_seen(
            &format!("spyc to show {needle:?}"),
            Duration::from_millis(50),
            || self.text().contains(needle),
            || format!("{:?}", self.text()),
        );
    }
}

impl Drop for Spyc {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A directory of the test's own, by its real path.
fn scratch() -> (tempfile::TempDir, PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::Builder::new()
        .prefix("rq")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .expect("a scratch directory");
    let root = std::fs::canonicalize(dir.path()).expect("its real path");
    (dir, root)
}

/// The masters spyc made: `ssh` with `ControlMaster=yes` whose control
/// socket is under `root`.
fn masters_under(root: &Path) -> Vec<u32> {
    processes_naming(&root.display().to_string())
        .into_iter()
        .filter(|(_, args)| args.contains("ControlMaster=yes"))
        .map(|(pid, _)| pid)
        .collect()
}

/// `:q` with a remote tab open: once spyc has ended, so have the tab's
/// program and its jar on the host, ended before spyc's connection there.
#[test]
fn quitting_spyc_ends_its_remote_tabs_on_their_host() {
    let Some(host) = SshHost::start() else { return };
    let (_dir, root) = scratch();
    let spyc = Spyc::start(&root, &host);
    spyc.wait_shown("\x1b[?2026l");
    spyc.type_keys(b":remote connect far\r");
    spyc.wait_shown("ready, ");
    // The far side is this machine: the far program's pid lands here.
    let began = root.join("began");
    spyc.type_keys(
        format!(
            ":tab @far sh -c 'echo $$ > {b}.tmp && mv {b}.tmp {b}; exec cat'\r",
            b = began.display()
        )
        .as_bytes(),
    );
    patience::until_seen(
        "the remote tab's program to start",
        Duration::from_millis(50),
        || began.exists(),
        || spyc.text(),
    );
    let far = host.remote_dir().display().to_string();
    assert!(
        !processes_naming(&far).is_empty(),
        "premise: the tab's jar runs from the far store under {far}"
    );
    spyc.type_keys(b":q\r");
    spyc.wait_shown(ENDED);
    let program = std::fs::read_to_string(&began).expect("the far program's pid");
    patience::until_seen(
        "the remote tab's program and its jar to end",
        Duration::from_millis(50),
        || processes_naming(&far).is_empty() && !runs(program.trim()),
        || format!("{:?}", processes_naming(&far)),
    );
}

/// Whether the process `pid` runs.
fn runs(pid: &str) -> bool {
    pid.parse::<i32>()
        .ok()
        .and_then(rustix::process::Pid::from_raw)
        .is_some_and(|pid| rustix::process::test_kill_process(pid).is_ok())
}

/// `:q` with a host connected: once spyc has ended, its master has too.
#[test]
fn quitting_spyc_ends_its_masters() {
    let Some(host) = SshHost::start() else { return };
    let (_dir, root) = scratch();
    let spyc = Spyc::start(&root, &host);
    spyc.wait_shown("\x1b[?2026l");
    spyc.type_keys(b":remote connect far\r");
    // ratatui writes only the cells that change: the flash after
    // "remote far: connecting" shows from "ready, " on.
    spyc.wait_shown("ready, ");
    let masters = masters_under(&root);
    assert_eq!(masters.len(), 1, "premise: spyc's one master: {masters:?}");
    spyc.type_keys(b":q\r");
    spyc.wait_shown(ENDED);
    let left: Vec<u32> = masters_under(&root)
        .into_iter()
        .filter(|pid| masters.contains(pid))
        .collect();
    for &pid in &left {
        if let Some(pid) = i32::try_from(pid)
            .ok()
            .and_then(rustix::process::Pid::from_raw)
        {
            let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
        }
    }
    assert_eq!(left, Vec::<u32>::new(), "masters left once spyc ended");
}
