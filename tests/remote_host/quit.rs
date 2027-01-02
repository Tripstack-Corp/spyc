//! `:q` ends spyc's masters. spyc runs on a PTY of its own, a host named
//! in its `[remote.hosts]`, started by a shell that keeps the terminal after
//! it as a user's shell does, so no hangup of the terminal ends a master for
//! spyc. Each master is counted by its pid, and one a test leaves is ended
//! by its pid.

use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use portable_pty::PtySize;

use super::fork_lock::{self, openpty_unforked, pty_command, spawn_on};
use super::ssh_host::SshHost;
use super::{patience, processes_naming, test_jars};

#[path = "refuter.rs"]
mod refuter;

#[path = "left_behind.rs"]
mod left_behind;

#[path = "second_look.rs"]
mod second_look;

#[path = "moved_tab.rs"]
mod moved_tab;

#[path = "as_a_master_starts.rs"]
mod as_a_master_starts;

#[path = "joined.rs"]
mod joined;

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
pub const ENDED: &str = "spyc-has-ended";

/// spyc on a PTY, started by a shell that keeps the terminal.
pub struct Spyc {
    child: Box<dyn portable_pty::Child + Send + Sync>,
    seen: Arc<Mutex<Vec<u8>>>,
    keys: Arc<Mutex<Box<dyn Write + Send>>>,
    /// The terminal's device.
    tty: PathBuf,
    /// The thread that holds the terminal's other end.
    window: Option<std::thread::JoinHandle<()>>,
    /// Tells that thread to let it go at spyc's next output.
    closing: Arc<AtomicBool>,
}

impl Spyc {
    /// spyc with `host` in its `[remote.hosts]` as `far`, every directory
    /// under `root`; its `ssh` the harness's, with the harness's
    /// configuration.
    pub fn start(root: &Path, host: &SshHost) -> Self {
        Self::start_with_config(root, host, "")
    }

    /// [`Self::start`], the host's entry in the ssh configuration also
    /// holding `lines`, as the user's own `~/.ssh/config` may.
    fn start_with_config(root: &Path, host: &SshHost, lines: &str) -> Self {
        let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
        Self::start_as(root, host, lines, "", spyc, &[])
    }

    /// [`Self::start_with_config`], its `ssh` running the shell lines
    /// `before` first, spyc the program at `spyc` with `vars` in its
    /// environment.
    pub fn start_as(
        root: &Path,
        host: &SshHost,
        lines: &str,
        before: &str,
        spyc: &Path,
        vars: &[(&str, &Path)],
    ) -> Self {
        let home = root.join("home");
        std::fs::create_dir_all(&home).expect("spyc's home");
        let (settings, named) = (
            home.join(".spycrc.toml"),
            "[remote.hosts]\nfar = \"spyc-test-remote\"\n",
        );
        // Written once: a write empties it first, and a spyc that an earlier one
        // started may be reading it.
        if std::fs::read_to_string(&settings).ok().as_deref() != Some(named) {
            fork_lock::write_file(&settings, named).expect("spyc's configuration");
        }
        let mut client = host.client();
        if !lines.is_empty() {
            let at = client
                .args
                .iter()
                .position(|a| a == "-F")
                .expect("the harness names its configuration")
                + 1;
            let text = std::fs::read_to_string(&client.args[at])
                .expect("read the harness's configuration");
            let (first, rest) = text.split_once('\n').expect("its Host line first");
            let changed = root.join("ssh_config_of_the_user");
            fork_lock::write_file(&changed, format!("{first}\n{lines}{rest}"))
                .expect("write the configuration");
            client.args[at] = changed.into_os_string();
        }
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).expect("a directory for ssh");
        // Beside it and then in its place: a spyc that an earlier one started may be
        // running it, and a program that runs can't be written over.
        let next = bin.join("ssh.next");
        fork_lock::write_program(
            &next,
            format!(
                "#!/bin/sh\n{before}\nexec '{}' {} \"$@\"\n",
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
        std::fs::rename(&next, bin.join("ssh")).expect("ssh in its place");
        let pair = openpty_unforked(PtySize {
            rows: 30,
            cols: 200,
            pixel_width: 0,
            pixel_height: 0,
        })
        .expect("a PTY");
        // It goes on after a `^c`, as the user's own shell does.
        let script = format!("trap : INT; \"$0\"; echo {ENDED}; exec cat");
        let mut cmd = pty_command("/bin/sh");
        cmd.args(["-c", script.as_str()]);
        cmd.arg(spyc);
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
            ("CLAUDE_CONFIG_DIR", root.join("claude")),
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
        for (key, value) in vars {
            cmd.env(key, value);
        }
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
        let tty = pair.master.tty_name().expect("the terminal's device");
        let closing = Arc::new(AtomicBool::new(false));
        let window = {
            let (seen, keys) = (Arc::clone(&seen), Arc::clone(&keys));
            let closing = Arc::clone(&closing);
            std::thread::spawn(move || {
                let _master = pair.master;
                let mut buf = [0u8; 8192];
                while let Ok(n) = reader.read(&mut buf) {
                    if n == 0 || closing.load(Ordering::SeqCst) {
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
            })
        };
        Self {
            child,
            seen,
            keys,
            tty,
            window: Some(window),
            closing,
        }
    }

    /// Close the terminal's other end, as closing its window does.
    fn close_window(&mut self) {
        use rustix::termios::{OptionalActions, SpecialCodeIndex, tcgetattr, tcsetattr};
        self.closing.store(true, Ordering::SeqCst);
        // Something for spyc to draw, which wakes the window's thread.
        self.type_keys(b":");
        let window = self.window.take().expect("a window closed once");
        window.join().expect("the window's thread");
        // portable-pty's writer types the end-of-file character as it goes,
        // which spyc would read as a key; with none set it types nothing.
        let tty = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NOCTTY)
            .open(&self.tty)
            .expect("open the terminal");
        let mut modes = tcgetattr(&tty).expect("the terminal's modes");
        modes.special_codes[SpecialCodeIndex::VEOF] = 0;
        tcsetattr(&tty, OptionalActions::Now, &modes).expect("no end-of-file character");
        drop(tty);
        *self.keys.lock().unwrap() = Box::new(std::io::sink());
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.seen.lock().unwrap()).into_owned()
    }

    pub fn type_keys(&self, keys: &[u8]) {
        let mut w = self.keys.lock().unwrap();
        let _ = w.write_all(keys).and_then(|()| w.flush());
    }

    pub fn wait_shown(&self, needle: &str) {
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
pub fn scratch() -> (tempfile::TempDir, PathBuf) {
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
pub fn masters_under(root: &Path) -> Vec<u32> {
    processes_naming(&root.display().to_string())
        .into_iter()
        .filter(|(_, args)| args.contains("ControlMaster=yes"))
        .map(|(pid, _)| pid)
        .collect()
}

/// End each of `pids` by its pid.
pub fn end_by_pid(pids: &[u32]) {
    for &pid in pids {
        if let Some(pid) = i32::try_from(pid)
            .ok()
            .and_then(rustix::process::Pid::from_raw)
        {
            let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
        }
    }
}

/// Ends, when dropped, each master spyc made under its directory that still
/// runs, so a test that fails leaves none.
pub struct EndsMasters<'a>(pub &'a Path);

impl Drop for EndsMasters<'_> {
    fn drop(&mut self) {
        end_by_pid(&masters_under(self.0));
    }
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
    end_by_pid(&left);
    assert_eq!(left, Vec::<u32>::new(), "masters left once spyc ended");
}

/// A user's ssh configuration that sends ssh to the background once it has
/// logged in (`ForkAfterAuthentication yes`): spyc's master stays the
/// child spyc started, so the host is readied, and `:q` ends that master,
/// counted by its pid.
#[test]
fn a_master_the_users_config_would_fork_is_readied_and_ended_by_quitting() {
    let Some(host) = SshHost::start() else { return };
    let (_dir, root) = scratch();
    let _ends = EndsMasters(&root);
    let spyc = Spyc::start_with_config(&root, &host, "  ForkAfterAuthentication yes\n");
    spyc.wait_shown("\x1b[?2026l");
    spyc.type_keys(b":remote connect far\r");
    spyc.wait_shown("ready, ");
    let masters = masters_under(&root);
    assert_eq!(masters.len(), 1, "premise: spyc's one master: {masters:?}");
    spyc.type_keys(b":q\r");
    spyc.wait_shown(ENDED);
    let left: Vec<u32> = masters_under(&root)
        .into_iter()
        .filter(|pid| masters.contains(pid))
        .collect();
    assert_eq!(left, Vec::<u32>::new(), "masters left once spyc ended");
}
