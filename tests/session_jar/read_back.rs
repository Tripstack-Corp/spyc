//! #2545: spyc ends while it reads an archive again after `:archive write`. A
//! change saved while the write ran is in no archive then, and in no list of
//! unwritten changes: each way out asks about it, and a spyc with nobody to
//! ask leaves it for the next one to keep and name.

use super::archives::{EDITED, archives, files_named, shutdown};
use super::*;

/// What is saved over `b.txt` while the write of `a.txt` runs.
pub const LATE: &str = "saved while the archive was written\n";

/// What a question says of the archive being read again.
pub const LATER: &str = "may have later changes";

/// The terminal a spyc is on.
pub trait Screen {
    fn keys(&self, keys: &[u8]);
    /// All it has been sent.
    fn shown(&self) -> String;
}

impl Screen for Attached {
    fn keys(&self, keys: &[u8]) {
        self.type_keys(keys);
    }
    fn shown(&self) -> String {
        self.text()
    }
}

impl Screen for Terminal {
    fn keys(&self, keys: &[u8]) {
        self.type_keys(keys);
    }
    fn shown(&self) -> String {
        self.text()
    }
}

/// The folder of the test's pauses at `points`.
pub fn pauses(dirs: &Dirs, points: &str) -> PathBuf {
    let at = dirs.root.path().join("pause");
    std::fs::create_dir(&at).unwrap();
    for point in points.split(',') {
        let made = Command::new(crate::fork_lock::tool("mkfifo"))
            .arg(at.join(point))
            .fork_status();
        assert!(made.unwrap().success(), "mkfifo");
    }
    at
}

/// spyc stops as a write has landed on its worker, and as the re-read is
/// about to start, what it holds aside already moved.
const POINTS: &str = "archive.written,archive.read-back";

fn two_members(dirs: &Dirs) {
    let mut zip = zip::ZipWriter::new(std::fs::File::create(dirs.project.join("pkg.zip")).unwrap());
    for name in ["a.txt", "b.txt"] {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"as archived\n").unwrap();
    }
    zip.finish().unwrap();
}

/// The spyc on `screen`, its cursor on the archive, has written an edit to
/// `a.txt` and is about to read the archive again; `b.txt` was saved while
/// the write ran. It goes on once what this returns is dropped.
fn reading_back(dirs: &Dirs, screen: &impl Screen, pauses: &Path) -> spyc_jar::pause::Gate {
    eventually("the cursor is on the archive", || {
        dirs.context_shows("pkg.zip")
    });
    screen.keys(b"\r");
    let copy = |name: &str| files_named(&archives(dirs), name).pop();
    for name in ["a.txt", "b.txt"] {
        eventually("the cursor is on the member", || dirs.context_shows(name));
        let from = screen.shown().len();
        screen.keys(b"\r");
        // Its viewer, not its copy alone: a `q` typed before that opens goes
        // to the list, and the viewer then takes what is typed next.
        eventually("the member's viewer opens", || {
            screen.shown()[from..].contains("as archived")
        });
        screen.keys(b"qj");
    }
    std::fs::write(copy("a.txt").unwrap(), EDITED).unwrap();
    eventually("the change is noticed", || {
        std::fs::read_dir(archives(dirs))
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().ends_with(".changed"))
    });
    screen.keys(b":archive write\r");
    let written = held_at_showing(pauses.join("archive.written"), || screen.shown());
    std::fs::write(copy("b.txt").unwrap(), LATE).unwrap();
    drop(written);
    held_at(pauses.join("archive.read-back"))
}

/// A plain spyc in that state, `program` run for it.
fn plain_reading_back(dirs: &Dirs, program: &Path) -> (Attached, spyc_jar::pause::Gate) {
    two_members(dirs);
    let pauses = pauses(dirs, POINTS);
    let env: &[(&str, &Path)] = &[
        ("SPYC_PAUSE", Path::new(POINTS)),
        ("SPYC_PAUSE_DIR", &pauses),
    ];
    let spyc = Attached::start_program(dirs, program, &[], env);
    spyc.wait_drawn(&dirs.mark());
    let held = reading_back(dirs, &spyc, &pauses);
    (spyc, held)
}

/// Whether `spyc`, told `keys`, asks about the later changes rather than
/// ends.
fn asks(spyc: &mut Attached, keys: &[u8]) -> bool {
    says_or_ends(spyc, keys, LATER)
}

/// Whether `spyc`, told `keys`, says `what` rather than ends. Its window
/// changes size meanwhile, so that it draws whole lines: a line drawn over
/// another sends only what differs.
pub fn says_or_ends(spyc: &mut Attached, keys: &[u8], what: &str) -> bool {
    spyc.keys(keys);
    let mut patience = patience::Patience::new("spyc to ask or end");
    let mut cols = 110;
    loop {
        if spyc.text().contains(what) {
            return true;
        }
        if spyc.child.try_wait().unwrap().is_some() {
            return false;
        }
        // Never as a key is on its way: spyc may read a key that comes with a
        // change of size only once another follows.
        std::thread::sleep(READ_POLL);
        spyc.resize(30, cols);
        cols = 221 - cols;
        patience.tick(|| format!("the terminal showed:\n{:?}", spyc.text()));
        std::thread::sleep(READ_POLL);
    }
}

/// The copies of `b.txt` with the late change.
fn late(dirs: &Dirs) -> usize {
    files_named(&archives(dirs), "b.txt")
        .iter()
        .filter(|f| std::fs::read_to_string(f).is_ok_and(|t| t == LATE))
        .count()
}

/// The folders of kept changes.
pub fn kept_folders(dirs: &Dirs) -> Vec<PathBuf> {
    std::fs::read_dir(archives(dirs))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let name = p.file_name().unwrap().to_string_lossy();
            name.starts_with("unwritten-")
        })
        .collect()
}

/// Another spyc starts and quits: what its sweep of dead spycs' files leaves.
pub fn a_next_start(dirs: &Dirs) -> String {
    let mut next = Attached::start(dirs, &[]);
    next.wait_drawn(&dirs.mark());
    if !kept_folders(dirs).is_empty() {
        next.wait_for("it says so", "unwritten changes");
    }
    let said = next.text();
    next.quit_spyc();
    said
}

/// The spyc, answered yes, ends; and nothing of what the yes dropped is kept,
/// then or by the next start.
fn a_yes_drops_it(dirs: &Dirs, mut spyc: Attached, held: spyc_jar::pause::Gate) {
    let status = spyc.exit();
    assert!(status.success(), "{:?}", spyc.text());
    drop(held);
    a_next_start(dirs);
    let kept = kept_folders(dirs);
    assert!(
        kept.is_empty() && late(dirs) == 0,
        "a yes dropped it, and it is kept: {kept:?}, {:?}",
        spyc.text()
    );
}

pub const SPYC: &str = env!("CARGO_BIN_EXE_spyc");

#[test]
fn a_quit_while_a_written_archive_is_read_back_asks() {
    let dirs = Dirs::new();
    let (mut spyc, held) = plain_reading_back(&dirs, Path::new(SPYC));
    assert!(asks(&mut spyc, b":q\r"), ":q asked nothing");
    // A no: it runs on, and the change is pending once the archive is read.
    spyc.keys(b"n");
    drop(held);
    eventually("the late change is pending", || {
        std::fs::read_dir(archives(&dirs))
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".changed"))
            .any(|e| std::fs::read_to_string(e.path()).is_ok_and(|t| t.contains("changed b.txt\n")))
    });
    assert_eq!(late(&dirs), 1, "the late change isn't back");
}

#[test]
fn a_yes_to_a_quit_while_a_written_archive_is_read_back_drops_the_change() {
    let dirs = Dirs::new();
    let (mut spyc, held) = plain_reading_back(&dirs, Path::new(SPYC));
    assert!(asks(&mut spyc, b":q\r"), ":q asked nothing");
    spyc.keys(b"y");
    a_yes_drops_it(&dirs, spyc, held);
}

#[test]
fn a_capital_q_while_a_written_archive_is_read_back_names_the_changes() {
    let dirs = Dirs::new();
    let (mut spyc, held) = plain_reading_back(&dirs, Path::new(SPYC));
    assert!(asks(&mut spyc, b"Q"), "Q named nothing");
    let mut patience = patience::Patience::new("a second Q inside its window to quit");
    while spyc.child.try_wait().unwrap().is_none() {
        let mut keys = spyc.keys.lock().unwrap();
        let _ = keys.write_all(b"Q").and_then(|()| keys.flush());
        drop(keys);
        patience.tick(String::new);
        std::thread::sleep(READ_POLL);
    }
    a_yes_drops_it(&dirs, spyc, held);
}

#[test]
fn a_detach_while_a_written_archive_is_read_back_asks() {
    let dirs = Dirs::new();
    let _sessions = EndSessions(&dirs);
    let (mut spyc, held) = plain_reading_back(&dirs, Path::new(SPYC));
    assert!(asks(&mut spyc, b"\x04"), "^d asked nothing");
    spyc.keys(b"y");
    a_yes_drops_it(&dirs, spyc, held);
}

#[test]
fn an_upgrade_while_a_written_archive_is_read_back_asks() {
    let dirs = Dirs::new();
    let _sessions = EndSessions(&dirs);
    let bin = dirs.root.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let installed = bin.join("spyc");
    fork_lock::copy_program(SPYC, &installed).unwrap();
    let jar = Path::new(SPYC).with_file_name("spyc-jar");
    fork_lock::copy_program(jar, bin.join("spyc-jar")).unwrap();
    let (mut spyc, held) = plain_reading_back(&dirs, &installed);
    fork_lock::copy_program(SPYC, bin.join("spyc.new")).unwrap();
    std::fs::rename(bin.join("spyc.new"), &installed).unwrap();
    assert!(asks(&mut spyc, b":upgrade\r"), ":upgrade asked nothing");
    spyc.keys(b"y");
    a_yes_drops_it(&dirs, spyc, held);
}

#[test]
fn a_shutdown_while_a_written_archive_is_read_back_names_it() {
    let dirs = Dirs::new();
    two_members(&dirs);
    let pauses = pauses(&dirs, POINTS);
    let env: &[(&str, &Path)] = &[
        ("SPYC_PAUSE", Path::new(POINTS)),
        ("SPYC_PAUSE_DIR", &pauses),
    ];
    let jar = Jar::start_env(&dirs, session_socket(&dirs, NAME), env);
    keep_token(&dirs, NAME);
    jar.wait_for_spyc();
    let terminal = Terminal::attach(&jar, (30, 100), PLAIN);
    terminal.wait_for("the session drawn", NAME);
    let held = reading_back(&dirs, &terminal, &pauses);
    let (_, said) = shutdown(&dirs, &[NAME], "n\n");
    assert!(
        said.contains("pkg.zip"),
        "it doesn't name the archive: {said}"
    );
    assert!(
        spyc_runs(&jar) && late(&dirs) == 1,
        "a no dropped something"
    );
    let (ok, said) = shutdown(&dirs, &[NAME], "y\n");
    assert!(ok, "{said}");
    drop(held);
    a_next_start(&dirs);
    let kept = kept_folders(&dirs);
    assert!(kept.is_empty() && late(&dirs) == 0, "{kept:?}: {said}");
}

/// Nobody can be asked: the next spyc keeps the change the archive doesn't
/// have, and only that, and says so.
fn the_next_spyc_keeps_the_late_change(signal: rustix::process::Signal) {
    let dirs = Dirs::new();
    let (mut spyc, held) = plain_reading_back(&dirs, Path::new(SPYC));
    send_signal(spyc.child.process_id().expect("its pid"), signal);
    let _ = spyc.exit();
    drop(held);
    assert_eq!(late(&dirs), 1, "premise: the change outlives its spyc");
    let said = a_next_start(&dirs);
    let kept = kept_folders(&dirs);
    let [folder] = &kept[..] else {
        panic!("not one folder of kept changes: {kept:?}");
    };
    assert_eq!(late(&dirs), 1, "the next start deleted the change");
    assert!(
        files_named(folder, "a.txt").is_empty(),
        "what the archive has is kept as unwritten"
    );
    let list = std::fs::read_to_string(folder.join("changes.txt")).unwrap();
    assert!(
        list.contains("/pkg.zip\n") && list.contains("changed b.txt\n"),
        "{list}"
    );
    assert!(said.contains("unwritten changes"), "it doesn't say so");
}

#[test]
fn a_spyc_killed_while_it_reads_back_leaves_the_late_change_to_the_next() {
    the_next_spyc_keeps_the_late_change(rustix::process::Signal::KILL);
}

#[test]
fn a_spyc_whose_terminal_closes_while_it_reads_back_leaves_the_late_change_to_the_next() {
    the_next_spyc_keeps_the_late_change(rustix::process::Signal::HUP);
}

#[test]
fn a_spyc_terminated_while_it_reads_back_leaves_the_late_change_to_the_next() {
    the_next_spyc_keeps_the_late_change(rustix::process::Signal::TERM);
}
