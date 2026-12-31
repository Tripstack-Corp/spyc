//! A terminal whose answers wait unread in spyc's terminal before spyc asks
//! (#1457): a loaded computer can take longer to bring an answer than spyc
//! waits for one (`image_probe::BACKSTOP`), and a test of what spyc does with
//! the answers can't tell that from a spyc that didn't heed them.

use rustix::fs::{Mode, OFlags};

use super::typed_early::{LOOKS, PARKS, hold_the_reader};
use super::*;

/// The answers of [`KITTY`] to what spyc asks as it attaches, DA1's last.
const ANSWERS: [usize; 4] = [0, 5, 1, 2];

/// What it answers once it is attached, those left out.
const LATER: &[(&[u8], &[u8])] = &[KITTY[3], KITTY[4]];

/// A session whose spyc stops as a terminal attaches, once the test has made
/// the FIFOs in the directory given back.
pub fn session_that_stops(dirs: &Dirs) -> (Jar, PathBuf) {
    let pause = dirs.root.path().join("pause");
    std::fs::create_dir(&pause).unwrap();
    let points = [LOOKS, PARKS].join(",");
    let env: &[(&str, &Path)] = &[
        ("SPYC_PAUSE", Path::new(&points)),
        ("SPYC_PAUSE_DIR", &pause),
    ];
    let jar = Jar::start_env(dirs, session_socket(dirs, NAME), env);
    jar.wait_for_spyc();
    // The points are passed on spyc's loop, so it runs before a terminal comes.
    let marker = dirs.project.join("loop-marker");
    std::fs::write(&marker, "").unwrap();
    eventually("spyc's loop to run", || dirs.context_shows("loop-marker"));
    std::fs::remove_file(&marker).unwrap();
    eventually("spyc to see the marker go", || {
        !dirs.context_shows("loop-marker")
    });
    (jar, pause)
}

/// Attach a [`KITTY`] terminal to `jar`, its spyc held in `pause` before it
/// asks anything until the answers are there for it to read.
pub fn attach(jar: &Jar, pause: &Path, size: (u16, u16)) -> Terminal {
    let (terminal, looks, parks) = with_its_answers_there(jar, pause, size);
    drop(parks);
    terminal.wait_for("the session's name drawn", NAME);
    drop(looks);
    terminal
}

/// A [`KITTY`] terminal attached to `jar`, its answers waiting to be read: its
/// spyc's input reader held before a look, so that only the questions' reader can
/// take one, and spyc's loop held before it sets the terminal up.
pub fn with_its_answers_there(
    jar: &Jar,
    pause: &Path,
    size: (u16, u16),
) -> (Terminal, spyc_jar::pause::Gate, spyc_jar::pause::Gate) {
    let looks = hold_the_reader(jar, pause);
    own_jar::fifo(pause, PARKS);
    let terminal = Terminal::attach(jar, size, LATER);
    let parks = held_at(pause.join(PARKS));
    let answers = ANSWERS.map(|i| KITTY[i].1).concat();
    terminal.type_keys(&answers);
    let tty = tty_of(spyc_of(jar));
    eventually("the answers to be there to read", || {
        rustix::io::ioctl_fionread(&tty).unwrap() >= answers.len() as u64
    });
    (terminal, looks, parks)
}

/// The terminal process `pid` runs in.
fn tty_of(pid: u32) -> std::os::fd::OwnedFd {
    let out = Command::new(crate::fork_lock::tool("ps"))
        .args(["-o", "tty=", "-p", &pid.to_string()])
        .fork_output()
        .unwrap();
    let name = String::from_utf8(out.stdout).unwrap();
    let path = Path::new("/dev").join(name.trim());
    let flags = OFlags::RDONLY | OFlags::NOCTTY | OFlags::NONBLOCK | OFlags::CLOEXEC;
    rustix::fs::open(&path, flags, Mode::empty())
        .unwrap_or_else(|e| panic!("open {}: {e}", path.display()))
}
