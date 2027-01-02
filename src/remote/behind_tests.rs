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
    /// Whether the script has what ends it with its link, which pauses too.
    watches: bool,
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
        Self {
            dir,
            entry,
            wanted,
            watches: true,
        }
    }

    /// The script run by `shell`, for a program of `size` bytes, the host's own
    /// programs in [`Store::tool`]'s directory before the system's.
    fn begins(&self, shell: &Path, size: usize) -> Child {
        let mut script = script(&self.wanted, size as u64);
        if !self.watches {
            assert!(script.contains(bootstrap::ENDS_WITH_ITS_LINK));
            script = script.replace(bootstrap::ENDS_WITH_ITS_LINK, "dn() { :; }; ");
        }
        self.runs(shell, &script)
    }

    /// `script` run by `shell`, as [`Self::begins`] runs the copy's.
    fn runs(&self, shell: &Path, script: &str) -> Child {
        use std::os::unix::process::CommandExt as _;
        let path = std::env::var("PATH").expect("a PATH");
        let mut command = std::process::Command::new(shell);
        command
            .arg0("sh")
            .args(["-c", script])
            .env("PATH", format!("{}:{path}", self.tools().display()))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        // `sshd` gives each command a session of its own.
        super::super::own_session::apart(&mut command);
        command.fork_spawn().expect("run the script")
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
            bootstrap::heard(&String::from_utf8_lossy(&out.stdout)),
        )
    }

    /// Take the part over, as the script of another spyc does it.
    fn another_takes_over(&self) {
        let (part, sends) = (
            self.entry.join(".spyc.part"),
            self.entry.join(".spyc.sends"),
        );
        std::fs::rename(&sends, self.entry.join("aside")).unwrap();
        std::fs::create_dir(&sends).unwrap();
        std::fs::write(sends.join("r"), "").unwrap();
        std::fs::copy(&part, sends.join("p")).unwrap();
        std::fs::rename(sends.join("p"), &part).unwrap();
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
            said.starts_with("other 7\nhave 7\n") && said.ends_with("placed\n"),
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
        let sends = store.entry.join(".spyc.sends");
        let mut child = store.begins(&shell, WHOLE.len());
        let mut to = child.stdin.take().expect("its input");
        let mut says = std::io::BufReader::new(child.stdout.take().expect("its words")).lines();
        to.write_all(&WHOLE[..7]).expect("it takes it");
        // It has a word every 20 ms, so this is some 30 s of them.
        let heard = |says: &mut std::io::Lines<_>, what: &str| {
            says.take(1500).any(|line| line.expect("a line") == what)
        };
        assert!(heard(&mut says, "7"), "{shell:?}");
        store.another_takes_over();
        // Without that word it says nothing more, with its output still open.
        let hears = std::thread::spawn(move || heard(&mut says, "taken"));
        let mut patience = crate::patience::Patience::new("word that the part was taken over");
        while !hears.is_finished() {
            patience.tick(|| format!("{shell:?}"));
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(hears.join().unwrap(), "{shell:?}");
        let _ = to.write_all(&WHOLE[7..]);
        drop(to);
        assert_eq!(child.wait().unwrap().code(), Some(8), "{shell:?}");
        assert_eq!(store.has(".spyc.part"), &WHOLE[..7], "{shell:?}");
        assert!(sends.join("r").exists(), "{shell:?}: the other's lock");
        assert!(!store.entry.join("spyc").exists());
    }
}

/// All of it is on the host's disk before it has its name: a host that loses its power
/// just after has no half of one under it.
#[test]
fn it_is_on_the_disk_before_it_has_its_name() {
    for shell in shells_that_run_tools() {
        let store = Store::new();
        let noted = store.dir.path().join("noted");
        store.tool(
            "sync",
            &format!(
                "test -e '{}' && echo late; echo $(wc -c < \"$1\") >> '{}'",
                store.entry.join("spyc").display(),
                noted.display()
            ),
        );
        let (status, said) = store.takes(&shell, WHOLE);
        assert_eq!(status, Some(0), "{shell:?}: {said}");
        assert!(!said.contains("late"), "{shell:?}: {said}");
        let synced = std::fs::read_to_string(&noted).unwrap_or_default();
        assert_eq!(synced, format!("{}\n", WHOLE.len()), "{shell:?}");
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

/// What goes on with a part writes a file that no other has open. Between a lock's
/// removal by one that waited and its next `mkdir`, a third may make it, with the
/// `cat` of the one before still writing.
#[test]
fn a_part_that_is_gone_on_with_is_a_file_of_its_own() {
    use std::io::BufRead as _;
    for shell in shells() {
        let store = Store::new();
        let part = store.entry.join(".spyc.part");
        std::fs::write(&part, &WHOLE[..7]).unwrap();
        let mut before = File::options().append(true).open(&part).unwrap();
        let mut child = store.begins(&shell, WHOLE.len());
        let mut to = child.stdin.take().expect("its input");
        let says = std::io::BufReader::new(child.stdout.take().expect("its words"));
        let mut lines = says.lines().map(|line| line.expect("a line"));
        assert!(lines.any(|line| line == "have 7"), "{shell:?}");
        before.write_all(b"late").unwrap();
        to.write_all(&WHOLE[7..]).expect("it takes it");
        drop(to);
        // Nobody reads its words any more, so its status says nothing.
        child.wait().unwrap();
        let has = [".spyc.part", "spyc"].map(|name| store.has(name));
        assert!(has.iter().any(|it| it == WHOLE), "{shell:?}: {has:?}");
    }
}

/// One that found its part wrong after another had taken it over leaves the other's.
#[test]
fn one_whose_part_was_taken_over_as_it_was_checked_removes_nothing() {
    for shell in shells_that_run_tools() {
        let store = Store::new();
        let (began, go) = (store.dir.path().join("began"), store.dir.path().join("go"));
        store.tool(
            "sha256sum",
            &format!(
                "[ $# -gt 0 ] || exec \"$real\"; : > '{}'; {}; echo bad",
                began.display(),
                crate::test_programs::held_until(&go)
            ),
        );
        let mut child = store.begins(&shell, WHOLE.len());
        let mut to = child.stdin.take().expect("its input");
        to.write_all(WHOLE).expect("it takes it");
        drop(to);
        let mut patience = crate::patience::Patience::new("the part to be checked");
        while !began.exists() {
            patience.tick(|| format!("{shell:?}: {:?}", store.holds()));
            std::thread::sleep(Duration::from_millis(5));
        }
        store.another_takes_over();
        std::fs::write(&go, "").unwrap();
        let out = child.wait_with_output().unwrap();
        assert_eq!(store.has(".spyc.part"), WHOLE, "{shell:?}: the other's");
        assert_eq!(out.status.code(), Some(8), "{shell:?}");
    }
}

/// Where `sleep` takes no fraction, the loop beside the copy pauses by `usleep`, or for
/// whole seconds, and doesn't keep a processor of the host busy.
#[test]
fn a_host_whose_sleep_takes_no_fraction_still_pauses() {
    use std::io::BufRead as _;
    let hosts = [("usleep 20000\n", 0), ("1\n", 127)];
    for (shell, (pause, usleep)) in shells_that_run_tools()
        .into_iter()
        .flat_map(|s| hosts.map(|h| (s.clone(), h)))
    {
        let mut store = Store::new();
        store.watches = false;
        let noted = store.dir.path().join("noted");
        store.tool(
            "usleep",
            &format!(
                "test {usleep} = 0 || exit {usleep}; echo usleep $1 >> '{}'",
                noted.display()
            ),
        );
        store.tool(
            "sleep",
            &format!(
                "case $1 in *.*) exit 1;; esac; echo $1 >> '{}'; exec \"$real\" \"$@\"",
                noted.display()
            ),
        );
        let mut child = store.begins(&shell, WHOLE.len());
        let to = child.stdin.take().expect("its input");
        let says = std::io::BufReader::new(child.stdout.take().expect("its words"));
        // `have 0`, then the loop's own two with a pause between them.
        let said: Vec<_> = says.lines().take(3).map(|l| l.expect("a line")).collect();
        assert_eq!(said, ["have 0", "0", "0"], "{shell:?}");
        let pauses = std::fs::read_to_string(&noted).unwrap_or_default();
        drop(to);
        child.wait().unwrap();
        assert!(pauses.starts_with(pause), "{shell:?}: {pauses:?}");
    }
}

/// A part that another writes is left to it for as long as it grows, for
/// [`STANDS`] looks once it stands still, and for [`CHECKS`] while it is checked. The
/// host's `sleep` doesn't wait here, and its first 20 calls add a byte to the part.
#[test]
fn a_part_that_grows_or_is_checked_is_left_to_its_writer() {
    for (checked, looks) in [(false, 20 + STANDS), (true, 20 + CHECKS)] {
        for shell in shells_that_run_tools() {
            let mut store = Store::new();
            store.watches = false;
            let (part, sends) = (
                store.entry.join(".spyc.part"),
                store.entry.join(".spyc.sends"),
            );
            std::fs::write(&part, b"").unwrap();
            std::fs::create_dir(&sends).unwrap();
            if checked {
                std::fs::write(sends.join("w"), b"").unwrap();
            }
            let noted = store.dir.path().join("noted");
            store.tool(
                "sleep",
                &format!(
                    "case $1 in *.*) exec \"$real\" $1;; esac; echo >> '{0}'; \
                     test $(wc -l < '{0}') -gt 20 || printf x >> '{1}'",
                    noted.display(),
                    part.display()
                ),
            );
            let (_, said) = store.takes(&shell, b"");
            let waited = said.lines().filter(|l| l.starts_with("other ")).count();
            // And one as it copies the part it has taken over.
            assert_eq!(waited as u32, looks + 1, "{shell:?}, {checked}: {said}");
        }
    }
}

/// An entry that can't be written is said to be that, and isn't waited for as one that
/// another spyc writes.
#[test]
fn an_entry_that_cant_be_written_is_no_lock() {
    if rustix::process::geteuid().is_root() {
        eprintln!("skipped: root writes a 0555 directory");
        return;
    }
    for shell in shells() {
        let store = Store::new();
        let mode = |mode| {
            let mode = std::fs::Permissions::from_mode(mode);
            std::fs::set_permissions(&store.entry, mode).unwrap();
        };
        mode(0o555);
        let (status, said) = store.takes(&shell, WHOLE);
        mode(0o755);
        assert_eq!(status, Some(4), "{shell:?}: {said}");
        assert_eq!(said.lines().count(), 2, "{shell:?}: {said}");
    }
}

/// The script killed outright, as by a host short of memory, the loop beside it ends
/// with it, though the lock is still there: else it says so much for as long as the
/// connection stands.
#[test]
fn a_script_that_was_killed_leaves_no_loop() {
    use std::io::BufRead as _;
    for shell in shells() {
        let store = Store::new();
        let mut child = store.begins(&shell, WHOLE.len());
        let to = child.stdin.take().expect("its input");
        let mut says = std::io::BufReader::new(child.stdout.take().expect("its words")).lines();
        assert_eq!(says.next().unwrap().unwrap(), "have 0", "{shell:?}");
        assert_eq!(says.next().unwrap().unwrap(), "0", "{shell:?}");
        child.kill().unwrap();
        child.wait().unwrap();
        // Its output ends once nothing has it open any more.
        let more = says.take(1500).count();
        assert!(more < 1500, "{shell:?}: the loop goes on");
        drop(to);
        assert!(store.entry.join(".spyc.sends").exists(), "premise");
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
    // What tells the script that its link stands is no word of it.
    assert_eq!(said("have 12\n\n"), Some(Said::Has(12)));
    assert_eq!(said("34\nplaced\n\n\n"), Some(Said::Placed));
}

/// A copy is no silence while more of it comes, however slowly, nor while another
/// spyc's is waited for. The same number said again is one: it is said for as long as
/// `cat` runs.
#[test]
fn a_copy_that_goes_on_is_not_given_up() {
    let waits = Waits {
        push: Duration::from_millis(200),
        ..Waits::default()
    };
    let mut still = Still::begins(waits);
    let goes_on = [
        (Said::Another(4), true),
        (Said::Another(4), true),
        (Said::Has(4), true),
        (Said::Has(5), true),
    ];
    for (now, anew) in goes_on {
        std::thread::sleep(waits.push);
        still.hears(Some(now), anew);
        assert_eq!(still.silence.no_answer(), None, "{now:?}");
    }
    std::thread::sleep(waits.push);
    still.hears(Some(Said::Has(5)), true);
    assert!(still.silence.no_answer().is_some(), "no more of it came");
    still.hears(Some(Said::Another(5)), true);
    std::thread::sleep(waits.push);
    still.hears(Some(Said::Another(5)), false);
    assert!(still.silence.no_answer().is_some(), "nothing was said");
}

/// A program that hangs as the copy is checked ends, and the script with it, once
/// nobody reads what that says. The part is whole, for the next one.
#[test]
fn what_hangs_as_spyc_is_placed_ends_with_the_link() {
    for shell in shells() {
        let store = Store::new();
        let [noted, began, go] = ["pid", "began", "go"].map(|name| store.dir.path().join(name));
        let note = format!("echo $$ > '{}' || exit 1", noted.display());
        let held = crate::test_programs::far_side_held(&began, &go, &note, "exit 1");
        std::fs::create_dir_all(store.tools()).expect("a directory");
        crate::fork_lock::write_program(store.tools().join("sync"), held).expect("a held sync");
        let mut child = store.begins(&shell, WHOLE.len());
        let mut to = child.stdin.take().expect("its input");
        to.write_all(WHOLE).expect("it takes it");
        drop(to);
        let look = Duration::from_millis(10);
        crate::patience::until("sync to hang", look, || began.exists());
        let pid: i32 = (std::fs::read_to_string(&noted).expect("its pid").trim())
            .parse()
            .expect("a pid");
        drop(child.stdout.take());
        let what = format!("{}: what hung to end", shell.display());
        crate::patience::until(&what, look, || !crate::running::runs(pid));
        child.wait().expect("the script's end");
        assert_eq!(store.has(".spyc.part"), WHOLE, "{shell:?}");
        assert!(!store.entry.join("spyc").exists(), "{shell:?}");
    }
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

/// A slow disk takes its time to copy a part, and a host is ready at the script's first
/// word: that comes before.
#[test]
fn its_first_word_waits_for_no_copy_of_the_part() {
    for shell in shells() {
        let store = Store::new();
        std::fs::write(store.entry.join(".spyc.part"), &WHOLE[..7]).unwrap();
        store.tool("cp", "echo copies; exec \"$real\" \"$@\"");
        let (status, said) = store.takes(&shell, &WHOLE[7..]);
        assert_eq!(status, Some(0), "{shell:?}: {said}");
        let first: Vec<&str> = said.lines().take(3).collect();
        assert_eq!(first, ["other 7", "copies", "have 7"], "{shell:?}");
    }
}

/// On a nearly full disk, what a copy of the part that failed wrote is gone before the
/// program is sent from its start: it needs that room.
#[test]
fn a_copy_of_the_part_that_failed_takes_no_room() {
    use std::io::BufRead as _;
    for shell in shells() {
        let store = Store::new();
        std::fs::write(store.entry.join(".spyc.part"), &WHOLE[..7]).unwrap();
        store.tool("cp", "head -c 3 \"$1\" > \"$2\"; exit 1");
        let mut child = store.begins(&shell, WHOLE.len());
        let mut to = child.stdin.take().expect("its input");
        let says = std::io::BufReader::new(child.stdout.take().expect("its words"));
        let mut lines = says.lines().map(|line| line.expect("a line"));
        assert!(lines.any(|line| line == "have 0"), "{shell:?}");
        let sends = std::fs::read_dir(store.entry.join(".spyc.sends")).unwrap();
        let full: Vec<_> = sends
            .map(|e| e.unwrap())
            .filter(|e| e.metadata().is_ok_and(|m| m.len() > 0))
            .map(|e| e.file_name())
            .collect();
        to.write_all(WHOLE).expect("it takes it");
        drop(to);
        // Read to its end, so that it can say all of it.
        assert_eq!(lines.last().as_deref(), Some("placed"), "{shell:?}");
        child.wait().unwrap();
        assert_eq!(store.has("spyc"), WHOLE, "{shell:?}");
        assert!(full.is_empty(), "{shell:?}: {full:?}");
    }
}

/// One whose part was taken over as it copied it, whether that copy then works or not,
/// leaves the other's part and lock as they are, and takes nothing.
#[test]
fn one_whose_part_was_taken_over_as_it_copied_it_changes_nothing() {
    let ends = ["exec \"$real\" \"$@\"", "exit 1"];
    for (shell, end) in shells()
        .into_iter()
        .flat_map(|s| ends.map(|end| (s.clone(), end)))
    {
        let store = Store::new();
        let part = store.entry.join(".spyc.part");
        std::fs::write(&part, &WHOLE[..7]).unwrap();
        let (began, go) = (store.dir.path().join("began"), store.dir.path().join("go"));
        store.tool(
            "cp",
            &format!(
                ": > '{}'; {}; {end}",
                began.display(),
                crate::test_programs::held_until(&go)
            ),
        );
        let mut child = store.begins(&shell, WHOLE.len());
        let mut to = child.stdin.take().expect("its input");
        let mut patience = crate::patience::Patience::new("the part to be copied");
        while !began.exists() {
            patience.tick(|| format!("{shell:?}: {:?}", store.holds()));
            std::thread::sleep(Duration::from_millis(5));
        }
        store.another_takes_over();
        std::fs::write(store.entry.join(".spyc.sends/w"), "").unwrap();
        let theirs = part.metadata().unwrap().ino();
        std::fs::write(&go, "").unwrap();
        let _ = to.write_all(&WHOLE[7..]);
        drop(to);
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(8), "{shell:?}, {end}");
        let now = part.metadata().map(|m| m.ino()).ok();
        assert_eq!(now, Some(theirs), "{shell:?}, {end}: the other's part");
        assert_eq!(store.has(".spyc.part"), &WHOLE[..7], "{shell:?}, {end}");
        let mut lock: Vec<_> = std::fs::read_dir(store.entry.join(".spyc.sends"))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        lock.sort();
        assert_eq!(lock, ["r", "w"], "{shell:?}, {end}: the other's lock");
    }
}

/// What a host's programs say as the loop pauses is none of the copy's words.
#[test]
fn a_program_that_speaks_as_it_pauses_is_not_heard() {
    use std::io::BufRead as _;
    for shell in shells() {
        let store = Store::new();
        store.tool("sleep", "echo spoke; exec \"$real\" \"$@\"");
        let mut child = store.begins(&shell, WHOLE.len());
        let to = child.stdin.take().expect("its input");
        let says = std::io::BufReader::new(child.stdout.take().expect("its words"));
        let said: Vec<String> = says
            .lines()
            .map(|line| line.expect("a line"))
            .filter(|line| !line.is_empty())
            .take(4)
            .collect();
        drop(to);
        child.wait().unwrap();
        assert_eq!(said, ["have 0", "0", "0", "0"], "{shell:?}");
    }
}
