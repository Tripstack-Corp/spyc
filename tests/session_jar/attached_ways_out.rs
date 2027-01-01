//! The ways a terminal attached to a session leaves it: its window closed, a detach
//! and a quit. What each leaves of the session, and of the terminal.

use std::os::fd::OwnedFd;
use std::sync::atomic::{AtomicBool, Ordering};

use super::given_back::is_given_back;
use super::tied::open_tab;
use super::*;

/// `spyc attach` in a window of the test's that closes as a user closes one: with
/// every descriptor of the terminal's controlling end.
pub struct Window {
    child: Box<dyn portable_pty::Child + Send + Sync>,
    seen: Arc<Mutex<Vec<u8>>>,
    /// The controlling end, and the thread that reads it until `closing`.
    keys: std::fs::File,
    closing: Arc<AtomicBool>,
    reader: std::thread::JoinHandle<()>,
}

/// A copy of `master`'s descriptor that no process the test starts holds. As a
/// writer it types nothing as it closes, where portable-pty's types an end of file.
fn own_copy(master: &dyn portable_pty::MasterPty) -> OwnedFd {
    let fd = master.as_raw_fd().unwrap();
    // SAFETY: `fd` is the master's, open for as long as `master` is borrowed here.
    let fd = unsafe { std::os::fd::BorrowedFd::borrow_raw(fd) };
    rustix::io::fcntl_dupfd_cloexec(fd, 0).unwrap()
}

impl Window {
    pub fn attach(dirs: &Dirs) -> Self {
        use rustix::event::{PollFd, PollFlags, Timespec, poll};
        let pair = openpty_unforked(portable_pty::PtySize {
            rows: 30,
            cols: 100,
            pixel_width: 0,
            pixel_height: 0,
        })
        .unwrap();
        let mut cmd = pty_command(env!("CARGO_BIN_EXE_spyc"));
        cmd.args(["attach", NAME]);
        cmd.cwd(&dirs.project);
        cmd.env_clear();
        cmd.env(test_jars::LIFELINE, test_jars::lifeline());
        for (k, v) in dirs.env() {
            cmd.env(k, v);
        }
        let child = spawn_on(&*pair.slave, cmd).unwrap();
        let (read, keys) = (own_copy(&*pair.master), own_copy(&*pair.master));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let closing = Arc::new(AtomicBool::new(false));
        let reader = {
            let (seen, closing) = (Arc::clone(&seen), Arc::clone(&closing));
            let look = Timespec::try_from(READ_POLL).unwrap();
            std::thread::spawn(move || {
                let (mut buf, mut carry) = ([0u8; 8192], Vec::new());
                while !closing.load(Ordering::SeqCst) {
                    let mut fds = [PollFd::new(&read, PollFlags::IN)];
                    if poll(&mut fds, Some(&look)).is_ok_and(|ready| ready == 0) {
                        continue;
                    }
                    let Ok(n @ 1..) = rustix::io::read(&read, &mut buf) else {
                        break;
                    };
                    for (_, answer) in asked_in(&mut carry, &buf[..n], KITTY) {
                        let _ = rustix::io::write(&read, answer);
                    }
                    seen.lock().unwrap().extend_from_slice(&buf[..n]);
                }
            })
        };
        let window = Self {
            child,
            seen,
            keys: keys.into(),
            closing,
            reader,
        };
        eventually("spyc to draw in the window", || {
            let text = window.text();
            text.rfind(ALT_SCREEN)
                .is_some_and(|at| text[at..].contains(NAME))
        });
        window
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.seen.lock().unwrap()).into_owned()
    }

    pub fn type_keys(&self, keys: &[u8]) {
        (&self.keys).write_all(keys).unwrap();
    }

    pub fn wait_for(&self, what: &str, needle: &str) {
        patience::until_seen(
            what,
            Duration::from_millis(50),
            || self.text().contains(needle),
            || format!("the window showed:\n{:?}", self.text()),
        );
    }

    /// Close it, and wait for the `spyc attach` in it to have gone.
    pub fn close(self) {
        let Self {
            mut child,
            keys,
            closing,
            reader,
            ..
        } = self;
        closing.store(true, Ordering::SeqCst);
        reader.join().unwrap();
        drop(keys);
        eventually("the client of a closed window to end", || {
            child.try_wait().unwrap().is_some()
        });
    }
}

/// The session's jar has no terminal, and its spyc knows.
pub fn let_go(dirs: &Dirs, jar: &Jar) {
    eventually("the jar to have let the terminal go", || {
        jar.described("owner_pid").as_deref() == Some("")
    });
    let log = dirs.state.join(format!("spyc/events/{NAME}.log"));
    eventually("spyc to note its terminal gone", || {
        let log = std::fs::read_to_string(&log).unwrap_or_default();
        log.matches("terminal detached").count() == log.matches("terminal attached").count()
    });
}

/// A window closed on a session: the client ends, spyc and its tab's program run
/// on as the processes they were, and the next terminal shows both.
#[test]
fn a_window_closed_on_a_session_leaves_its_spyc_and_tabs_running() {
    let dirs = Dirs::new();
    let jar = session(&dirs, NAME);
    let first = Attached::start(&dirs, &["attach", NAME]);
    first.wait_drawn(NAME);
    let tab = open_tab(&dirs, &first, "cat");
    let mut program = None;
    eventually("the tab's program to run", || {
        program = described(&tab.0, "program_pid");
        program.as_deref().is_some_and(|pid| pid != "0")
    });
    let spyc = spyc_of(&jar);
    first.type_keys(b"before-it-closed\r");
    first.wait_for("the tab's answer", "before-it-closed");
    first.type_keys(&[0x1c]);
    let_go(&dirs, &jar);

    let window = Window::attach(&dirs);
    window.close();
    let_go(&dirs, &jar);
    assert_eq!(jar.described("exit"), None, "the session's spyc ended");
    assert_eq!(spyc_of(&jar), spyc, "another spyc runs");
    assert!(runs(spyc));
    assert_eq!(described(&tab.0, "program_pid"), program);

    let mut back = Attached::start(&dirs, &["attach", NAME]);
    back.wait_drawn(NAME);
    back.wait_for("the tab as it was", "before-it-closed");
    back.type_keys(b"after-it-closed\r");
    back.wait_for("the tab's answer", "after-it-closed");
    back.type_keys(b"\x01k");
    back.quit_spyc();
}

/// What a terminal has on its stacks, each entry `spyc attach`'s or its spyc's.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Stacks {
    /// The kitty keyboard's, on the main screen and on the alternate one.
    keyboard: [i32; 2],
    /// The window title's: tmux's own or the only terminal's, and the one's around tmux.
    title: [i32; 2],
    /// An entry was taken that was there before.
    took_the_shells: Vec<&'static str>,
}

impl Stacks {
    pub fn after(text: &str) -> Self {
        let mut stacks = Self::default();
        let mut alternate = 0;
        for (at, _) in text.match_indices('\x1b') {
            let rest = &text[at..];
            // tmux passes on what comes with its escape doubled.
            let around_tmux = usize::from(text[..at].ends_with('\x1b'));
            let is = |sequence: &str| rest.starts_with(sequence);
            if is(ALT_SCREEN) {
                alternate = 1;
            } else if is("\x1b[?1049l") {
                alternate = 0;
            } else if is(KITTY_PUSH) {
                stacks.keyboard[alternate] += 1;
            } else if is("\x1b[<1u") {
                stacks.keyboard[alternate] -= 1;
            } else if is("\x1b[22;0t") {
                stacks.title[around_tmux] += 1;
            } else if is("\x1b[23;0t") {
                stacks.title[around_tmux] -= 1;
            }
            if stacks.keyboard[0] < 0 {
                stacks.took_the_shells.push("keyboard");
                stacks.keyboard[0] = 0;
            }
            // On its own screen spyc may pop what isn't there: no one else's is.
            stacks.keyboard[1] = stacks.keyboard[1].max(0);
            if stacks.title[around_tmux] < 0 {
                stacks.took_the_shells.push("title");
                stacks.title[around_tmux] = 0;
            }
        }
        stacks
    }
}

/// `term`, its `spyc attach` ended, has every mode undone, and its title and its
/// keyboard are the shell's.
pub fn is_as_it_was(term: &Attached, how: &str) {
    is_given_back(term, how);
    let left = Stacks::after(&term.text());
    assert_eq!(left, Stacks::default(), "{how}: {:?}", term.text());
}

/// What `term` was sent once spyc had left its screen.
fn left_on(term: &Attached) -> String {
    let text = term.text();
    let (_, last) = text.rsplit_once(ALT_SCREEN).unwrap();
    last.split_once("\x1b[?1049l").unwrap().1.to_string()
}

/// A quit through the client says what a plain spyc's does, ends with its status,
/// and leaves nothing of the session.
#[test]
fn a_quit_through_the_client_says_what_became_of_the_session() {
    let dirs = Dirs::new();
    let jar = session(&dirs, NAME);
    let mut term = Attached::start(&dirs, &["attach", NAME]);
    term.wait_drawn(NAME);
    let _tab = open_tab(&dirs, &term, "cat");
    term.type_keys(b"\x01k");
    term.quit_spyc();
    let text = term.text();
    for said in ["restore with spyc -r", "[the program exited]"] {
        assert_eq!(text.matches(said).count(), 1, "{said:?}: {text:?}");
        assert!(left_on(&term).contains(said), "{said:?}: {text:?}");
    }
    is_given_back(&term, "a quit");
    eventually("the session's socket to go", || !jar.socket.exists());
    assert!(!token_file(&dirs, NAME).exists(), "its token is left");
}

/// The shell's own title and keyboard are its own again.
#[test]
fn a_quit_through_the_client_takes_nothing_of_the_shells() {
    let dirs = Dirs::new();
    let _jar = session(&dirs, NAME);
    let mut term = Attached::start(&dirs, &["attach", NAME]);
    term.wait_drawn(NAME);
    term.quit_spyc();
    is_as_it_was(&term, "a quit");
}

#[test]
fn a_detach_takes_nothing_of_the_shells() {
    for detach in [&b"\x04\x04"[..], b"\x1c"] {
        let dirs = Dirs::new();
        let _jar = session(&dirs, NAME);
        let mut term = Attached::start(&dirs, &["attach", NAME]);
        term.wait_drawn(NAME);
        term.wait_for("the wheel's reports", "\x1b[?1000h");
        term.type_keys(detach);
        assert!(term.exit().success(), "{:?}", term.text());
        is_as_it_was(&term, &format!("a detach by {detach:?}"));
    }
}

/// Quit a session browsed into `sub`, attached to by `spyc ARGS` with `vars`.
fn quit_in_sub(dirs: &Dirs, args: &[&str], vars: &[(&str, &Path)]) {
    let _jar = session(dirs, NAME);
    let mut term = Attached::start_env(dirs, args, vars);
    term.wait_drawn(NAME);
    eventually("the folder under the cursor", || dirs.context_shows("sub/"));
    term.type_keys(b"\r");
    eventually("the file in it", || dirs.context_shows("inside"));
    term.quit_spyc();
}

/// The folder a shell's wrapper goes to is written by a quit through the client
/// too: the wrapper names its file to every `spyc` it runs, `spyc attach` among them.
#[test]
fn a_quit_through_the_client_writes_the_cwd_file_of_that_terminal() {
    for by_flag in [true, false] {
        let dirs = Dirs::new();
        let sub = dirs.project.join("sub");
        std::fs::create_dir(&sub).unwrap();
        std::fs::write(sub.join("inside"), "").unwrap();
        let file = dirs.root.path().join("cwd");
        std::fs::write(&file, "").unwrap();
        if by_flag {
            let flag = ["--cwd-file", file.to_str().unwrap(), "attach", NAME];
            quit_in_sub(&dirs, &flag, &[]);
        } else {
            quit_in_sub(&dirs, &["attach", NAME], &[("SPYC_CWD_FILE", &file)]);
        }
        assert_eq!(
            PathBuf::from(std::fs::read_to_string(&file).unwrap()),
            sub.canonicalize().unwrap(),
            "by the flag: {by_flag}"
        );
    }
}

/// Each terminal has its own file, though it names it by a path from its own folder, and
/// a link there is replaced, never followed. One that names none has none written, not
/// the last one's either, and a detach writes nothing.
#[test]
fn a_quit_writes_the_cwd_file_of_the_last_terminal_alone() {
    for names_one in [true, false] {
        let dirs = Dirs::new();
        let jar = session(&dirs, NAME);
        let at = |name: &str| dirs.root.path().join(name);
        let (first, second, linked) = (at("first"), at("second"), at("linked"));
        for file in [&first, &linked] {
            std::fs::write(file, "as it was").unwrap();
        }
        std::os::unix::fs::symlink(&linked, &second).unwrap();
        let mut one = Attached::start_env(&dirs, &["attach", NAME], &[("SPYC_CWD_FILE", &first)]);
        one.wait_drawn(NAME);
        one.type_keys(b"\x04\x04");
        assert!(one.exit().success(), "{:?}", one.text());
        let_go(&dirs, &jar);
        let folder = dirs.project.file_name().unwrap().to_str().unwrap();
        let by_its_folder = format!("../{folder}/../second");
        let args: &[&str] = if names_one {
            &["--cwd-file", &by_its_folder, "attach", NAME]
        } else {
            &["attach", NAME]
        };
        let mut two = Attached::start(&dirs, args);
        two.wait_drawn(NAME);
        two.quit_spyc();
        let read = |file: &Path| std::fs::read_to_string(file).unwrap();
        assert_eq!(read(&first), "as it was", "the first terminal's");
        assert_eq!(read(&linked), "as it was", "what the link led to");
        let is_link = std::fs::symlink_metadata(&second).unwrap().is_symlink();
        assert_eq!(is_link, !names_one);
        if names_one {
            let project = dirs.project.canonicalize().unwrap();
            assert_eq!(PathBuf::from(read(&second)), project);
        }
    }
}
