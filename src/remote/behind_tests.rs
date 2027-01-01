//! Unit tests of the copy that follows: its script, run by the shells a host may
//! have, how much it has under way and who waits for it.

use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::process::Stdio;

use super::*;
use crate::fork_lock::Fork as _;

const WHOLE: &[u8] = b"a program, all of it";

/// A store with an entry in it, on this machine, for a `spyc` that is [`WHOLE`].
struct Store {
    dir: tempfile::TempDir,
    entry: PathBuf,
    wanted: Wanted,
}

impl Store {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("a directory");
        let root = std::fs::canonicalize(dir.path()).expect("its real path");
        let entry = root.join("state/jar-bin/entry");
        std::fs::create_dir_all(&entry).expect("an entry");
        let whole = root.join("whole");
        std::fs::write(&whole, WHOLE).expect("a program");
        let spyc_sha256 = Source::open(whole)
            .and_then(|s| s.sha256())
            .expect("its hash");
        let shown = |path: &Path| path.display().to_string();
        let wanted = Wanted {
            state: shown(&root.join("state")),
            store: shown(&root.join("state/jar-bin")),
            entry: shown(&entry),
            jar_sha256: String::new(),
            spyc_sha256,
        };
        Self { dir, entry, wanted }
    }

    /// The script run by `shell`, for a program of `size` bytes, the host's own
    /// programs in [`Store::tool`]'s directory before the system's.
    fn begins(&self, shell: &Path, size: usize) -> Child {
        self.runs(shell, &script(&self.wanted, size as u64))
    }

    /// `script` run by `shell`, as [`Self::begins`] runs the copy's.
    fn runs(&self, shell: &Path, script: &str) -> Child {
        use std::os::unix::process::CommandExt as _;
        let path = std::env::var("PATH").expect("a PATH");
        std::process::Command::new(shell)
            .arg0("sh")
            .args(["-c", script])
            .env("PATH", format!("{}:{path}", self.tools().display()))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .fork_spawn()
            .expect("run the script")
    }

    fn tools(&self) -> PathBuf {
        self.dir.path().join("tools")
    }

    /// Have the host's `name` be `body`, in which `$real` is the system's.
    fn tool(&self, name: &str, body: &str) {
        let real = crate::fork_lock::tool(name);
        std::fs::create_dir_all(self.tools()).expect("a directory");
        crate::fork_lock::write_program(
            self.tools().join(name),
            format!("#!/bin/sh\nreal='{}'\n{body}\n", real.display()),
        )
        .expect("a program");
    }

    /// The script run by `shell` with `input` as all that comes: its status and
    /// what it said.
    fn takes(&self, shell: &Path, input: &[u8]) -> (Option<i32>, String) {
        let mut child = self.begins(shell, WHOLE.len());
        let mut to = child.stdin.take().expect("its input");
        // Refused by one that has ended already.
        let _ = to.write_all(input);
        drop(to);
        let out = child.wait_with_output().expect("its end");
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
        )
    }

    fn holds(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&self.entry)
            .expect("the entry")
            .map(|e| {
                e.expect("a name")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        names.sort();
        names
    }

    fn has(&self, name: &str) -> Vec<u8> {
        std::fs::read(self.entry.join(name)).unwrap_or_default()
    }
}

/// The far shells there are here.
fn shells() -> Vec<PathBuf> {
    let shells = ["sh", "dash", "bash", "busybox", "zsh"].map(crate::fork_lock::tool);
    assert!(shells[0].is_file(), "every system has one");
    shells.into_iter().filter(|shell| shell.is_file()).collect()
}

/// Those of [`shells`] that run a [`Store::tool`]: Ubuntu's busybox runs its own
/// `cat`, whatever the `PATH` holds.
fn shells_that_run_tools() -> Vec<PathBuf> {
    let store = Store::new();
    store.tool("cat", "echo ours");
    let all = shells();
    let run: Vec<PathBuf> = (all.iter())
        .filter(|shell| {
            let out = store.runs(shell, "cat").wait_with_output();
            out.expect("its end").stdout == b"ours\n"
        })
        .cloned()
        .collect();
    assert_eq!(run.first(), all.first(), "the system's own `sh` does");
    run
}

#[test]
fn the_script_holds_nothing_a_login_shell_would_read() {
    let script = script(&Store::new().wanted, 42);
    for c in ['\'', '\\', '!', '\n'] {
        assert!(!script.contains(c), "{c:?} in {script}");
    }
}

/// A copy that is cut leaves a part under another name, and the next one goes on
/// from it.
#[test]
fn a_copy_that_was_cut_goes_on_where_it_was() {
    for shell in shells() {
        let store = Store::new();
        let (status, said) = store.takes(&shell, &WHOLE[..7]);
        assert_eq!(status, Some(6), "{shell:?}: {said}");
        assert_eq!(store.holds(), [".spyc.part"], "{shell:?}");
        // Nor is it lost when the next is cut before anything came.
        assert_eq!(store.takes(&shell, b"").0, Some(6), "{shell:?}");
        assert_eq!(store.has(".spyc.part"), &WHOLE[..7], "{shell:?}");
        let (status, said) = store.takes(&shell, &WHOLE[7..]);
        assert_eq!(status, Some(0), "{shell:?}: {said}");
        assert!(
            said.starts_with("have 7\n") && said.ends_with("placed\n"),
            "{said}"
        );
        assert_eq!(store.holds(), ["spyc"], "{shell:?}");
        assert_eq!(store.has("spyc"), WHOLE, "{shell:?}");
        // There already, it takes nothing.
        assert_eq!(store.takes(&shell, b""), (Some(0), "placed\n".into()));
    }
}

/// A part that isn't of this program never gets its name: it goes, and the next
/// copy sends all of it.
#[test]
fn a_part_of_something_else_is_never_named_spyc() {
    let sh = &shells()[0];
    let store = Store::new();
    std::fs::write(store.entry.join(".spyc.part"), b"another").unwrap();
    let (status, said) = store.takes(sh, &WHOLE[7..]);
    assert_eq!(status, Some(9), "{said}");
    assert_eq!(store.holds(), Vec::<String>::new());
    let (status, said) = store.takes(sh, WHOLE);
    assert_eq!(
        (status, store.has("spyc").as_slice()),
        (Some(0), WHOLE),
        "{said}"
    );
    // Nor does one that is too long, or a link to somewhere else.
    let store = Store::new();
    let elsewhere = store.entry.with_file_name("elsewhere");
    std::fs::write(&elsewhere, b"theirs").unwrap();
    std::os::unix::fs::symlink(&elsewhere, store.entry.join(".spyc.part")).unwrap();
    let (status, said) = store.takes(sh, WHOLE);
    assert_eq!(
        (status, store.has("spyc").as_slice()),
        (Some(0), WHOLE),
        "{said}"
    );
    assert_eq!(std::fs::read(elsewhere).unwrap(), b"theirs");
    std::fs::remove_file(store.entry.join("spyc")).unwrap();
    std::fs::write(store.entry.join(".spyc.part"), [b'x'; 40]).unwrap();
    let (status, said) = store.takes(sh, WHOLE);
    assert_eq!(
        (status, store.has("spyc").as_slice()),
        (Some(0), WHOLE),
        "{said}"
    );
}

/// One that others can write isn't this build's `spyc`, whatever it holds: another
/// takes its place, that they can't.
#[test]
fn one_that_others_can_write_is_replaced() {
    for name in ["spyc", ".spyc.part"] {
        for shell in shells() {
            let store = Store::new();
            let there = store.entry.join(name);
            std::fs::write(&there, WHOLE).unwrap();
            std::fs::set_permissions(&there, std::fs::Permissions::from_mode(0o757)).unwrap();
            let (status, said) = store.takes(&shell, WHOLE);
            assert_eq!(status, Some(0), "{shell:?}, {name}: {said}");
            assert!(said.contains("have 0\n"), "{shell:?}, {name}: {said}");
            let mode = store.entry.join("spyc").metadata().unwrap().mode();
            assert_eq!(mode & 0o777, 0o555, "{shell:?}, {name}");
            assert_eq!(store.holds(), ["spyc"], "{shell:?}, {name}");
        }
    }
}

/// One writes it at a time. A second waits while it grows, and has it once it is
/// there; it takes over a part that stands still.
#[test]
fn a_second_copy_waits_for_the_first_and_takes_over_one_that_stands_still() {
    let sh = shells().remove(0);
    let store = Arc::new(Store::new());
    let sends = store.entry.join(".spyc.sends");
    std::fs::create_dir(&sends).unwrap();
    let second = |input: &'static [u8]| {
        let (store, sh) = (Arc::clone(&store), sh.clone());
        std::thread::spawn(move || store.takes(&sh, input))
    };
    let waits = second(b"");
    std::thread::sleep(Duration::from_millis(1500));
    assert!(!waits.is_finished(), "it didn't wait");
    std::fs::write(store.entry.join("spyc"), WHOLE).unwrap();
    let (status, said) = waits.join().unwrap();
    assert_eq!(status, Some(0), "{said}");
    assert!(
        said.starts_with("other 0\n") && said.ends_with("placed\n"),
        "{said}"
    );
    std::fs::remove_file(store.entry.join("spyc")).unwrap();
    std::fs::write(store.entry.join(".spyc.part"), &WHOLE[..7]).unwrap();
    let (status, said) = second(&WHOLE[7..]).join().unwrap();
    assert_eq!(status, Some(0), "{said}");
    assert!(
        said.contains("other 7\n") && said.contains("have 7\n"),
        "{said}"
    );
    assert_eq!(
        (store.holds(), store.has("spyc").as_slice()),
        (vec!["spyc".into()], WHOLE)
    );
}

/// A program takes some hosts 10 ms to start, so what the far side starts for a copy
/// goes by how long that takes and not by its size.
#[test]
fn one_program_takes_all_of_a_copy() {
    for shell in shells_that_run_tools() {
        let store = Store::new();
        let noted = store.dir.path().join("noted");
        store.tool(
            "cat",
            &format!("echo cat >> '{}'; exec \"$real\" \"$@\"", noted.display()),
        );
        let size = 32 << 20;
        let mut child = store.begins(&shell, size);
        let mut to = child.stdin.take().expect("its input");
        let block = vec![7; 1 << 15];
        for _ in 0..size >> 15 {
            to.write_all(&block).expect("it takes it");
        }
        drop(to);
        let out = child.wait_with_output().expect("its end");
        assert_eq!(
            out.status.code(),
            Some(9),
            "{shell:?}: it isn't this program"
        );
        let noted = std::fs::read_to_string(noted).expect("what it started");
        assert_eq!(noted.lines().count(), 1, "{shell:?}");
    }
}

/// One whose part was taken over says so as it waits for more, writes nothing that
/// the other has, and leaves the other's lock alone.
#[test]
fn one_whose_part_was_taken_over_writes_no_more_of_it() {
    use std::io::BufRead as _;
    for shell in shells() {
        let store = Store::new();
        let (part, sends) = (
            store.entry.join(".spyc.part"),
            store.entry.join(".spyc.sends"),
        );
        let mut child = store.begins(&shell, WHOLE.len());
        let mut to = child.stdin.take().expect("its input");
        let mut says = std::io::BufReader::new(child.stdout.take().expect("its words")).lines();
        to.write_all(&WHOLE[..7]).expect("it takes it");
        // It has a word every 20 ms, so this is some 30 s of them.
        let heard = |says: &mut std::io::Lines<_>, what: &str| {
            says.take(1500).any(|line| line.expect("a line") == what)
        };
        assert!(heard(&mut says, "7"), "{shell:?}");
        // As the script of another does it.
        std::fs::rename(&sends, store.entry.join("aside")).unwrap();
        std::fs::create_dir(&sends).unwrap();
        std::fs::write(sends.join("r"), "").unwrap();
        std::fs::copy(&part, sends.join("p")).unwrap();
        std::fs::rename(sends.join("p"), &part).unwrap();
        assert!(heard(&mut says, "taken"), "{shell:?}");
        let _ = to.write_all(&WHOLE[7..]);
        drop(to);
        assert_eq!(child.wait().unwrap().code(), Some(8), "{shell:?}");
        assert_eq!(store.has(".spyc.part"), &WHOLE[..7], "{shell:?}");
        assert!(sends.join("r").exists(), "{shell:?}: the other's lock");
        assert!(!store.entry.join("spyc").exists());
    }
}

/// A host whose `sleep` takes whole seconds alone has it all the same, and one that
/// can't write all of it keeps no part.
#[test]
fn a_host_with_other_programs_has_it_or_says_why() {
    for shell in shells_that_run_tools() {
        let store = Store::new();
        store.tool(
            "sleep",
            "case $1 in *.*) exit 1;; esac; exec \"$real\" \"$@\"",
        );
        let (status, said) = store.takes(&shell, WHOLE);
        assert_eq!(status, Some(0), "{shell:?}: {said}");
        assert_eq!(store.has("spyc"), WHOLE, "{shell:?}");
        let store = Store::new();
        store.tool("cat", "head -c 7; exit 1");
        let (status, said) = store.takes(&shell, WHOLE);
        assert_eq!(status, Some(5), "{shell:?}: {said}");
        assert_eq!(store.holds(), Vec::<String>::new(), "{shell:?}");
    }
}

#[test]
fn what_the_far_side_says_is_read_by_whole_lines() {
    assert_eq!(said(""), None);
    assert_eq!(said("spyc-answers\nhave 12\n34"), Some(Said::Has(12)));
    assert_eq!(said("have 12\n34\n"), Some(Said::Has(34)));
    assert_eq!(said("other 9\n"), Some(Said::Another(9)));
    assert_eq!(said("34\nplaced\n"), Some(Said::Placed));
    assert_eq!(said("34\ntaken\n"), Some(Said::Taken));
    assert_eq!(said("a banner\n"), None);
}

/// A link that carries `rate` bytes a millisecond, each after `base` as well, with
/// the copy's blocks on it at the times and in the sizes that [`UnderWay`] gives, to
/// a host that says every [`Self::SAYS`] ms how much it has.
struct Line {
    begun: Instant,
    now: f64,
    /// When all that was sent has gone.
    free: f64,
    sent: u64,
    under_way: UnderWay,
    /// When each block is there, and where it ends.
    comes: VecDeque<(f64, u64)>,
    came: u64,
    says: f64,
}

impl Line {
    /// The far side's pause, and what two programs take to start on a busy one.
    const SAYS: f64 = 30.0;

    fn new() -> Self {
        let begun = crate::app::RunCtx::some_time();
        Self {
            begun,
            now: 0.0,
            free: 0.0,
            sent: 0,
            under_way: UnderWay::new(0, begun),
            comes: VecDeque::new(),
            came: 0,
            says: 0.0,
        }
    }

    fn at(&self, ms: f64) -> Instant {
        self.begun + Duration::from_secs_f64(ms / 1000.0)
    }

    /// Run for `ms`: how many bytes a millisecond came over, and the longest that a
    /// key typed meanwhile had to wait for them.
    fn runs(&mut self, ms: f64, base: f64, rate: f64) -> (f64, f64) {
        let look = LOOK.as_secs_f64() * 1000.0;
        let (before, mut waits) = (self.came, 0.0_f64);
        for _ in 0..(ms / look) as u32 {
            while let Some((_, end)) = self.comes.pop_front_if(|b| b.0 <= self.now) {
                self.came = end;
            }
            let now = self.at(self.now);
            if self.now >= self.says {
                self.says += Self::SAYS;
                self.under_way.says(self.came, now);
            }
            while let Some(n) = self.under_way.more(self.sent, now) {
                self.free = self.free.max(self.now) + n as f64 / rate;
                self.sent += n;
                self.comes.push_back((self.free + base, self.sent));
                self.under_way.goes(self.sent, n, now);
            }
            waits = waits.max(self.free - self.now);
            self.now += look;
        }
        ((self.came - before) as f64 / ms, waits)
    }
}

/// What is under way fills the link and leaves room for a key, whatever the link is.
#[test]
fn what_is_under_way_leaves_room() {
    for (base, rate) in [(100.0, 1000.0), (5.0, 50_000.0), (150.0, 10_000.0)] {
        let mut line = Line::new();
        line.runs(5_000.0, base, rate);
        let (went, waits) = line.runs(9_000.0, base, rate);
        assert!(went > 0.9 * rate, "{went} of {rate}, {base} ms away");
        assert!(
            waits < 80.0,
            "a key waits {waits} ms at {rate}, {base} ms away"
        );
    }
}

/// A link that became a longer one isn't taken for a busy one for good; nor does
/// one that became narrower keep a key for long.
#[test]
fn a_link_that_became_another_one_is_measured_again() {
    let mut line = Line::new();
    line.runs(5_000.0, 10.0, 1000.0);
    line.runs(25_000.0, 200.0, 1000.0);
    let (went, waits) = line.runs(9_000.0, 200.0, 1000.0);
    assert!(went > 500.0 && waits < 90.0, "{went}, {waits} ms");
    // What was under way for the wider link goes first.
    line.runs(5_000.0, 200.0, 200.0);
    let (went, waits) = line.runs(9_000.0, 200.0, 200.0);
    assert!(went > 100.0 && waits < 130.0, "{went}, {waits} ms");
}

/// Who needs it waits until it is there, or until a try fails after they asked;
/// and one who gives up is let go.
#[test]
fn who_needs_it_waits_for_it() {
    let behind = Arc::new(Behind::new());
    assert_eq!(behind.there(|| true), Ok(()), "nothing says that it isn't");
    let part = Part { sent: 3, size: 9 };
    behind.is(How::Comes(part));
    assert_eq!(behind.waited_for(), None, "nobody waits");
    assert!(behind.there(|| false).is_err());
    let waits = |behind: &Arc<Behind>| {
        let behind = Arc::clone(behind);
        std::thread::spawn(move || behind.there(|| true))
    };
    let one = waits(&behind);
    while behind.waited_for().is_none() {
        std::thread::yield_now();
    }
    behind.is(How::There);
    assert_eq!(one.join().unwrap(), Ok(()));
    // An earlier failure isn't this one's: it is tried again.
    behind.is(How::Failed("the disk is full".into()));
    let another = waits(&behind);
    behind.pauses(Duration::from_mins(5));
    behind.is(How::Comes(part));
    behind.is(How::Failed("it is full still".into()));
    assert_eq!(another.join().unwrap(), Err("it is full still".into()));
}
