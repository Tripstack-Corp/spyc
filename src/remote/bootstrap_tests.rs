//! Unit tests of the bootstrap's pure half: its scripts' shape, and its
//! reading of what the far side says.

use std::path::Path;

use super::*;

const LINUX: &str = "uname=Linux x86_64\nuid=1000\nruntime=/run/user/1000\ntmpdir=\nstate=\nhome=/home/me\nboot=b1 pid:[1]\n";

/// Every script goes to the far side's login shell inside single quotes, so
/// none holds a quote, a backslash, a `!` or a line's end.
#[test]
fn scripts_hold_nothing_a_login_shell_would_read() {
    let wanted = wanted();
    for script in [
        probe_script(),
        found_script(&wanted),
        push_script(&wanted, "spyc-jar", 42),
    ] {
        for c in ['\'', '\\', '!', '\n'] {
            assert!(!script.contains(c), "{c:?} in {script}");
        }
    }
}

/// The entry a Linux far side's store would hold.
fn wanted() -> Wanted {
    Wanted {
        state: "/home/me/.local/state/spyc".into(),
        store: "/home/me/.local/state/spyc/jar-bin".into(),
        entry: "/home/me/.local/state/spyc/jar-bin/3.0.0-0123456789ab".into(),
        jar_sha256: "0123456789ab".repeat(5) + "0123",
        spyc_sha256: "ba9876543210".repeat(5) + "ba98",
    }
}

/// A Linux far side: its runtime directory, its state under `$HOME`.
#[test]
fn a_far_side_says_its_target_and_directories() {
    assert_eq!(
        Far::parse(LINUX),
        Ok(Far {
            uname: "Linux x86_64".into(),
            runtime: "/run/user/1000/spyc".into(),
            sockets: "/run/user/1000/spyc/jars".into(),
            state: "/home/me/.local/state/spyc".into(),
            home: "/home/me".into(),
            here: Far::parse(LINUX).expect("read").here,
        })
    );
}

/// `$XDG_STATE_HOME` wins over `$HOME`; with no runtime directory and no
/// `$TMPDIR`, the runtime directory is `/tmp/spyc-<uid>`, as locally.
#[test]
fn the_far_directories_follow_the_local_rules() {
    let said =
        "uname=Darwin arm64\nuid=501\nruntime=\ntmpdir=\nstate=/s\nhome=/Users/me\nboot=b2 \n";
    let far = Far::parse(said).expect("read");
    assert_eq!(far.state, "/s/spyc");
    assert_eq!(far.runtime, "/tmp/spyc-501");
    let said =
        "uname=Darwin arm64\nuid=501\nruntime=\ntmpdir=/var/t\nstate=\nhome=/Users/me\nboot=b2 \n";
    assert_eq!(Far::parse(said).expect("read").runtime, "/var/t/spyc");
}

/// An answer missing a line, holding one twice or one spyc didn't ask for,
/// or with no home, is refused.
#[test]
fn an_odd_answer_is_refused() {
    let missing = LINUX.replace("uid=1000\n", "");
    let twice = format!("{LINUX}home=/x\n");
    let extra = format!("{LINUX}what=1\n");
    let homeless = LINUX.replace("home=/home/me", "home=");
    let relative = LINUX.replace("home=/home/me", "home=me");
    for said in [missing, twice, extra, homeless, relative, String::new()] {
        assert!(Far::parse(&said).is_err(), "{said:?}");
    }
}

/// A far variable holding a line break is named, never the far side's
/// answer; an answer naming another is odd.
#[test]
fn a_line_break_in_a_far_variable_is_named() {
    assert_eq!(
        line_break("newline=XDG_STATE_HOME\n").to_string(),
        "$XDG_STATE_HOME on the host has a line break, so spyc can't use it in a command"
    );
    assert!(
        line_break("newline=PATH\n")
            .to_string()
            .contains("unexpected answer"),
        "an answer spyc didn't ask for"
    );
}

/// A far variable ending in a carriage return names a directory of that
/// name: it is kept, so the path is refused by its character, never made
/// without it (#2294).
#[test]
fn a_carriage_return_ending_a_far_variable_is_kept_and_refused() {
    for (var, given) in [("state=", "state=/s\r"), ("home=/home/me", "home=/h\r")] {
        let said = LINUX.replace(var, given);
        let far = Far::parse(&said).expect("read");
        let refused = word(&far.state).expect_err("a control character");
        assert!(
            refused.to_string().contains("U+000D"),
            "{given:?}: {refused}"
        );
    }
}

/// A character drawn as nothing, or that reorders or breaks the line it is
/// in, is refused and named by its code point: what spyc says of the path
/// would show another (#2295).
#[test]
fn a_far_path_holding_a_character_that_isnt_seen_is_refused_and_named() {
    for c in [
        '\u{AD}',
        '\u{200B}',
        '\u{200D}',
        '\u{200F}',
        '\u{2028}',
        '\u{2029}',
        '\u{202E}',
        '\u{2060}',
        '\u{206F}',
        '\u{3164}',
        '\u{FEFF}',
        '\u{E0041}',
    ] {
        let path = format!("/home/a{c}b");
        let Err(failure) = word(&path) else {
            panic!("{path:?} passed");
        };
        let said = failure.to_string();
        assert!(!said.contains(c), "{c:?} raw in {said:?}");
        let named = format!("U+{:04X}", u32::from(c));
        assert!(said.contains(&named), "names {named}: {said:?}");
    }
}

/// A far side whose only SHA-256 program is `openssl`: the script checks
/// the entry with it, runs this build's `spyc-jar` and never another's
/// (#2284). The script runs here, its `PATH` a directory holding the three
/// programs it needs.
#[test]
fn a_far_side_with_openssl_alone_checks_the_entry() {
    use crate::fork_lock::{Fork as _, tool, write_program};
    let openssl = tool("openssl");
    if !openssl.is_file() {
        eprintln!("skipped: no openssl on PATH");
        return;
    }
    let dir = tempfile::tempdir().expect("a directory");
    let root = std::fs::canonicalize(dir.path()).expect("its real path");
    let bin = root.join("bin");
    std::fs::create_dir(&bin).expect("a directory of programs");
    for program in [openssl, tool("id"), tool("ls")] {
        let name = program.file_name().expect("its name");
        std::os::unix::fs::symlink(&program, bin.join(name)).expect("link a program");
    }
    let entry = root.join("state/jar-bin/entry");
    std::fs::create_dir_all(&entry).expect("an entry");
    for (name, says) in [("spyc-jar", "echo commit; echo built"), ("spyc", ":")] {
        write_program(entry.join(name), format!("#!/bin/sh\n{says}\n")).expect("a binary");
    }
    let hash = |name| {
        Source::open(entry.join(name))
            .and_then(|s| s.sha256())
            .expect("its hash")
    };
    let shown = |path: &Path| path.display().to_string();
    let mut wanted = Wanted {
        state: shown(&root.join("state")),
        store: shown(&root.join("state/jar-bin")),
        entry: shown(&entry),
        jar_sha256: hash("spyc-jar"),
        spyc_sha256: hash("spyc"),
    };
    let found = |wanted: &Wanted| {
        let out = std::process::Command::new("/bin/sh")
            .args(["-c", &found_script(wanted)])
            .env("PATH", &bin)
            .fork_output()
            .expect("run the script");
        parse_found(&heard(&String::from_utf8_lossy(&out.stdout)))
    };
    assert_eq!(
        found(&wanted),
        Found::Build(("commit".into(), "built".into()))
    );
    wanted.spyc_sha256 = "0".repeat(64);
    let alone = Found::JarAlone(("commit".into(), "built".into()));
    assert_eq!(found(&wanted), alone, "another spyc");
    std::fs::remove_file(entry.join("spyc")).expect("take spyc away");
    assert_eq!(found(&wanted), alone, "no spyc");
    wanted.jar_sha256 = "0".repeat(64);
    assert_eq!(found(&wanted), Found::Untrusted, "another jar");
}

/// Each `sh` a far side may have, of those here.
fn shells() -> Vec<std::path::PathBuf> {
    let mut shells = vec![crate::fork_lock::tool("sh")];
    for name in ["dash", "bash", "busybox", "zsh"] {
        let shell = crate::fork_lock::tool(name);
        if shell.is_file() {
            shells.push(shell);
        } else {
            eprintln!("skipped: no {name} on PATH");
        }
    }
    shells
}

/// A hash program that is there and doesn't work, `shasum` without its Perl say, is
/// passed over for the next that does: one that fails, and one that says another sum.
/// With none that works the script says so.
#[test]
fn a_hash_program_that_doesnt_work_is_passed_over() {
    use crate::fork_lock::{Fork as _, tool, write_program};
    use std::os::unix::process::CommandExt as _;
    let openssl = tool("openssl");
    if !openssl.is_file() {
        eprintln!("skipped: no openssl on PATH");
        return;
    }
    let dir = tempfile::tempdir().expect("a directory");
    let bin = dir.path();
    let wrong = format!("echo {} -", "0".repeat(64));
    write_program(bin.join("sha256sum"), format!("#!/bin/sh\n{wrong}\n")).expect("one");
    write_program(bin.join("shasum"), "#!/bin/sh\necho no Perl >&2; exit 2\n").expect("another");
    for works in [true, false] {
        if works {
            std::os::unix::fs::symlink(&openssl, bin.join("openssl")).expect("link openssl");
        } else {
            std::fs::remove_file(bin.join("openssl")).expect("take openssl away");
        }
        for shell in shells() {
            let out = std::process::Command::new(&shell)
                .arg0("sh")
                .args(["-c", &format!("{HASHER}; echo \"$H\"")])
                .env("PATH", bin)
                .fork_output()
                .expect("run the script");
            let said = String::from_utf8_lossy(&out.stdout).into_owned();
            let want = if works {
                "openssl dgst -sha256 -r\n"
            } else {
                "nohash\n"
            };
            assert_eq!(said, want, "{}", shell.display());
            let err = String::from_utf8_lossy(&out.stderr);
            assert_eq!(err, "", "{}", shell.display());
        }
    }
}

/// A program that hangs on the far side ends, and its script with it, once nobody reads
/// what the script says, as `sshd` has it when the connect is given up: in every shell,
/// and where that shell doesn't lead its process group, as below a `ForceCommand`. The
/// standard error stays open, as it does there.
#[test]
fn what_hangs_on_the_far_side_ends_with_the_link() {
    use crate::fork_lock::{Fork as _, write_program};
    use std::os::unix::process::CommandExt as _;
    use std::process::{Command, Stdio};
    use std::time::Duration;
    let sh = crate::fork_lock::tool("sh");
    let leads = shells().into_iter().map(|shell| (shell, false));
    for (shell, led) in leads.chain([(sh, true)]) {
        let dir = tempfile::tempdir().expect("a directory");
        let [noted, began, go] = ["pid", "began", "go"].map(|name| dir.path().join(name));
        let note = format!("echo $$ > '{}' || exit 1", noted.display());
        let held = crate::test_programs::far_side_held(&began, &go, &note, "exit 1");
        write_program(dir.path().join("uname"), held).expect("a uname that hangs");
        let path = format!("{}:/usr/bin:/bin:/usr/sbin:/sbin", dir.path().display());
        let mut command = Command::new(&shell);
        command.arg0("sh").arg("-c");
        if led {
            command.args(["/bin/sh -c \"$1\"; exit 1", "sh"]);
        }
        command
            .arg(probe_script())
            .env("PATH", path)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // `sshd` gives each command a session of its own.
        super::super::own_session::apart(&mut command);
        let mut child = command.fork_spawn().expect("run the script");
        let look = Duration::from_millis(10);
        crate::patience::until("uname to hang", look, || began.exists());
        let pid: i32 = std::fs::read_to_string(&noted)
            .expect("its pid")
            .trim()
            .parse()
            .expect("a pid");
        drop(child.stdout.take());
        let what = format!("{}, led: {led}: what hung to end", shell.display());
        crate::patience::until(&what, look, || !crate::running::runs(pid));
        child.wait().expect("the script's end");
    }
}

/// The empty lines that go between a script's own are no part of its answer.
#[test]
fn what_tells_that_the_link_stands_is_no_answer() {
    assert_eq!(
        heard("\nuname=Linux\n\n\nhome=/h\r\n\n"),
        "uname=Linux\nhome=/h\r\n"
    );
    assert_eq!(heard("\nplaced"), "placed");
}

/// How a push's script ends in [`push_in`].
#[derive(Debug, Clone, Copy)]
enum Ends {
    /// The whole file comes.
    Whole,
    /// Half of it comes, then the input ends and nobody reads the answer, as
    /// when the link is cut.
    Cut,
    /// The far shell is sent these signals with half of it come.
    Signals(&'static [rustix::process::Signal]),
}

/// [`push_script`] run by `shell` under the name `sh`, the programs in `first` before the
/// system's, ended as `ends` says: how it ended, what it said and what the entry holds
/// then.
fn push_in(
    shell: &Path,
    first: Option<&Path>,
    ends: Ends,
) -> (std::process::ExitStatus, String, Vec<String>) {
    use crate::fork_lock::{Fork as _, close_unforked, pair_unforked};
    use std::io::{Read as _, Write as _};
    use std::os::unix::process::CommandExt as _;
    let dir = tempfile::tempdir().expect("a directory");
    let root = std::fs::canonicalize(dir.path()).expect("its real path");
    let shown = |path: &str| root.join(path).display().to_string();
    let wanted = Wanted {
        state: shown("state"),
        store: shown("state/jar-bin"),
        entry: shown("state/jar-bin/entry"),
        ..wanted()
    };
    let entry = Path::new(&wanted.entry);
    let held = || -> Vec<(String, u64)> {
        std::fs::read_dir(entry)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| {
                let size = e.metadata().map_or(0, |m| m.len());
                (e.file_name().to_string_lossy().into_owned(), size)
            })
            .collect()
    };
    let (mut answer, theirs) = pair_unforked().expect("a socketpair");
    let across = theirs.try_clone().expect("a copy to see its answer closed");
    let mut command = std::process::Command::new(shell);
    command
        .arg0("sh")
        .args(["-c", &push_script(&wanted, "spyc-jar", 8)])
        .stdin(std::process::Stdio::piped())
        .stdout(std::os::fd::OwnedFd::from(theirs));
    if let Some(first) = first {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let dirs = std::iter::once(first.to_path_buf()).chain(std::env::split_paths(&path));
        command.env("PATH", std::env::join_paths(dirs).expect("a PATH"));
    }
    // As `sshd` does: the script ends its process group when its answer can't be read.
    super::super::own_session::apart(&mut command);
    let mut child = command.fork_spawn().expect("run the script");
    // Its copy of `theirs` goes with it, so `answer` can end.
    drop(command);
    let mut input = child.stdin.take().expect("its input");
    input.write_all(b"half").expect("half the file");
    let mut patience = crate::patience::Patience::new("half the file to be written");
    while !held().iter().any(|(_, size)| *size == 4) {
        patience.tick(|| format!("{shell:?}, {ends:?}: {:?}", held()));
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let mut said = String::new();
    match ends {
        Ends::Whole => {
            input.write_all(b"half").expect("the other half");
            drop((input, across));
            answer.read_to_string(&mut said).expect("its answer");
        }
        Ends::Cut => {
            // The script meets its input's end with nobody left to answer.
            close_unforked(answer, across);
            drop(input);
        }
        Ends::Signals(signals) => {
            let pid = rustix::process::Pid::from_child(&child);
            for &signal in signals {
                rustix::process::kill_process(pid, signal).expect("signal the far shell");
            }
            drop(input);
        }
    }
    let status = child.wait().expect("the script's end");
    let left = held().into_iter().map(|(name, _)| name).collect();
    (status, heard(&said), left)
}

/// A push cut off takes its temporary file away in every `sh` a far side may
/// have: bash runs an `EXIT` trap when a signal ends it, and dash, busybox's
/// ash and zsh don't, so a write to the cut link (`SIGPIPE`) alone would end
/// them with the file left. A whole one is placed.
#[test]
fn a_push_cut_off_leaves_no_file_in_any_shell() {
    use rustix::process::Signal;
    let mut wrong = Vec::new();
    for name in ["sh", "dash", "bash", "busybox", "zsh"] {
        let shell = crate::fork_lock::tool(name);
        if !shell.is_file() {
            assert_ne!(name, "sh", "every system has one");
            eprintln!("skipped: no {name} on PATH");
            continue;
        }
        let (status, said, left) = push_in(&shell, None, Ends::Whole);
        assert!(status.success(), "{name}: {status}");
        assert_eq!(
            (said.as_str(), left),
            ("placed\n", vec!["spyc-jar".into()]),
            "{name}"
        );
        for ends in [
            Ends::Cut,
            Ends::Signals(&[Signal::HUP]),
            Ends::Signals(&[Signal::INT]),
            Ends::Signals(&[Signal::TERM]),
            // As systemd ends a session.
            Ends::Signals(&[Signal::TERM, Signal::HUP]),
        ] {
            let (status, _, left) = push_in(&shell, None, ends);
            if !left.is_empty() {
                wrong.push(format!("{name}, {ends:?}: {left:?}, {status}"));
            }
        }
    }
    assert!(wrong.is_empty(), "left behind:\n{}", wrong.join("\n"));
}

/// Before a file has its name in the store its bytes are on the disk: a push asks the
/// far `sync` for that file alone, and for every disk only where that one can't. Each
/// stand-in notes what it was asked and what it found, then ends as given.
#[test]
fn a_push_waits_for_its_own_file_and_not_for_the_hosts_disks() {
    let sh = crate::fork_lock::tool("sh");
    for (can, wanted) in [(true, vec!["8 bytes"]), (false, vec!["8 bytes", "all"])] {
        let dir = tempfile::tempdir().expect("a directory");
        let noted = dir.path().join("noted");
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).expect("a directory of programs");
        let says = format!(
            "#!/bin/sh\nif [ $# = 0 ]; then echo all; else [ -e \"${{1%/*}}/spyc-jar\" ] && echo late; \
             echo $(wc -c < \"$1\") bytes; fi >> '{}'\n[ $# = 0 ] || exit {}\n",
            noted.display(),
            i32::from(!can)
        );
        crate::fork_lock::write_program(bin.join("sync"), says).expect("a sync");
        let (status, said, left) = push_in(&sh, Some(&bin), Ends::Whole);
        assert!(status.success(), "{status}");
        assert_eq!((said.as_str(), left), ("placed\n", vec!["spyc-jar".into()]));
        let noted = std::fs::read_to_string(&noted).expect("what sync was asked");
        assert_eq!(noted.lines().collect::<Vec<_>>(), wanted, "it can: {can}");
    }
}

/// A new build's push takes away the parts of `spyc` that copies of other builds left
/// and nobody goes on with: a day old, with no lock, under spyc's name for one, in a
/// folder that is an entry by its name and what it holds. Nothing else goes.
#[test]
fn a_push_removes_the_parts_of_copies_that_were_given_up() {
    use crate::fork_lock::Fork as _;
    use std::io::Write as _;
    use std::os::unix::process::CommandExt as _;
    use std::time::{Duration, SystemTime};
    let (old, new) = (Duration::from_hours(49), Duration::from_hours(20));
    for name in ["sh", "dash", "bash", "busybox", "zsh"] {
        let shell = crate::fork_lock::tool(name);
        if !shell.is_file() {
            continue;
        }
        let dir = tempfile::tempdir().expect("a directory");
        let root = std::fs::canonicalize(dir.path()).expect("its real path");
        let store = root.join("state/jar-bin");
        let part = |entry: &str, age| {
            let entry = store.join(entry);
            std::fs::create_dir_all(&entry).unwrap();
            std::fs::write(entry.join("spyc-jar"), "a jar").unwrap();
            let file = std::fs::File::create(entry.join(".spyc.part")).unwrap();
            file.set_modified(SystemTime::now() - age).unwrap();
        };
        part("3.0.9-0000000gone0", old);
        part("3.0.9-00000000new0", new);
        part("3.0.9-0000000held0", old);
        std::fs::create_dir(store.join("3.0.9-0000000held0/.spyc.sends")).unwrap();
        part("3.0.9-000000nojar0", old);
        std::fs::remove_file(store.join("3.0.9-000000nojar0/spyc-jar")).unwrap();
        part("somebodys", old);
        part("3.1.0-0000000mine0", old);
        part("../elsewhere", old);
        std::os::unix::fs::symlink("../elsewhere", store.join("3.0.9-0000000link0")).unwrap();
        let shown = |path: &Path| path.display().to_string();
        let wanted = Wanted {
            state: shown(&root.join("state")),
            store: shown(&store),
            entry: shown(&store.join("3.1.0-0000000mine0")),
            ..wanted()
        };
        let mut child = std::process::Command::new(&shell)
            .arg0("sh")
            .args(["-c", &push_script(&wanted, "spyc-jar", 8)])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .fork_spawn()
            .expect("run the script");
        let mut to = child.stdin.take().expect("its input");
        to.write_all(b"halfhalf").expect("all of it");
        drop(to);
        let out = child.wait_with_output().expect("its end");
        assert_eq!(out.stdout, b"placed\n", "{name}");
        let mut left: Vec<String> = std::fs::read_dir(&store)
            .unwrap()
            .map(|e| e.unwrap())
            .filter(|e| e.path().join(".spyc.part").exists())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        let kept = [
            "3.0.9-00000000new0",
            "3.0.9-0000000held0",
            "3.0.9-0000000link0",
            "3.0.9-000000nojar0",
            "3.1.0-0000000mine0",
            "somebodys",
        ];
        assert_eq!(left, kept, "{name}");
        for entry in ["3.0.9-0000000gone0", "3.0.9-00000000new0"] {
            let lock = store.join(entry).join(".spyc.sends");
            assert!(!lock.exists(), "{name}: a lock was left in {entry}");
        }
    }
}

/// A push that ends as it looks at the part of another build leaves no lock on it: the
/// next copy of that build would wait for it, and no push would remove that part.
#[test]
fn a_push_that_ends_as_it_sweeps_leaves_no_lock() {
    use crate::fork_lock::Fork as _;
    use std::os::unix::process::CommandExt as _;
    use std::time::Duration;
    for name in ["sh", "dash", "bash", "busybox", "zsh"] {
        let shell = crate::fork_lock::tool(name);
        if !shell.is_file() {
            continue;
        }
        let dir = tempfile::tempdir().expect("a directory");
        let root = std::fs::canonicalize(dir.path()).expect("its real path");
        let (store, tools) = (root.join("state/jar-bin"), root.join("tools"));
        let (began, never) = (root.join("began"), root.join("never"));
        let other = store.join("3.0.9-0000000gone0");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::create_dir(&tools).unwrap();
        for file in ["spyc-jar", ".spyc.part"] {
            std::fs::write(other.join(file), "some").unwrap();
        }
        crate::fork_lock::write_program(
            tools.join("find"),
            format!(
                "#!/bin/sh\ncase $1 in *.spyc.part) : > '{}'; {};; esac\n",
                began.display(),
                crate::test_programs::held_until(&never)
            ),
        )
        .expect("a program");
        let shown = |path: &Path| path.display().to_string();
        let wanted = Wanted {
            state: shown(&root.join("state")),
            store: shown(&store),
            entry: shown(&store.join("3.1.0-0000000mine0")),
            ..wanted()
        };
        let path = std::env::var("PATH").expect("a PATH");
        let mut command = std::process::Command::new(&shell);
        command
            .arg0("sh")
            .args(["-c", &push_script(&wanted, "spyc-jar", 8)])
            .env("PATH", format!("{}:{path}", tools.display()))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped());
        // `sshd` gives each command a session of its own.
        super::super::own_session::apart(&mut command);
        let mut child = command.fork_spawn().expect("run the script");
        let mut patience = crate::patience::Patience::new("the sweep to look at the part");
        while !began.exists() {
            patience.tick(|| name.to_string());
            std::thread::sleep(Duration::from_millis(5));
        }
        let lock = other.join(".spyc.sends");
        assert!(lock.exists(), "premise: {name} holds the lock");
        let group = rustix::process::Pid::from_child(&child);
        rustix::process::kill_process_group(group, rustix::process::Signal::TERM).unwrap();
        child.wait().unwrap();
        assert!(!lock.exists(), "{name}: the lock was left");
        assert!(other.join(".spyc.part").exists(), "{name}");
    }
}

/// A far path with a character a shell reads, or white space, is refused;
/// an ordinary one isn't.
#[test]
fn a_far_path_a_shell_would_read_is_refused() {
    assert_eq!(word("/home/me/.local/state/spyc/jar-bin/3.0.0-ab"), Ok(()));
    for path in [
        "/home/a b",
        "/home/a'b",
        "/home/$x",
        "/home/a\"b",
        "/home/a\\b",
        "/h/`x`",
        "/h/a!",
    ] {
        assert!(word(path).is_err(), "{path:?}");
    }
}

/// An entry's answer: absent, a build, or a `spyc-jar` that couldn't run.
#[test]
fn an_entrys_answer_is_read() {
    assert_eq!(parse_found("absent\n"), Found::Absent);
    assert_eq!(
        parse_found("abc123\n2026-12-19T00:00:00Z\nrc=0\n"),
        Found::Build(("abc123".into(), "2026-12-19T00:00:00Z".into()))
    );
    assert_eq!(
        parse_found("sh: 1: /e/spyc-jar: Permission denied\nrc=126\n"),
        Found::CantRun("sh: 1: /e/spyc-jar: Permission denied, exit 126".into())
    );
    assert_eq!(parse_found("rc=1\n"), Found::CantRun("exit 1".into()));
}

/// An entry that isn't this build's, or that the local store's rules don't
/// trust, is read as one to replace; a far side with no SHA-256 program, as
/// one.
#[test]
fn an_untrusted_entry_is_read() {
    assert_eq!(parse_found("untrusted\n"), Found::Untrusted);
    assert_eq!(parse_found("nohash\n"), Found::NoHash);
}

/// A directory spyc won't use is known by the script's status, 7, whatever
/// the far side's words, its last line saying why. Status 0 is what the
/// entry holds, a far side with no SHA-256 program said as one, and any
/// other status a far side that couldn't look.
#[test]
fn a_store_spyc_wont_use_is_known_by_the_status_not_the_words() {
    let ran = |code, out: &str| Ran {
        code,
        out: out.into(),
        err: "sh: ls: not found\n".into(),
    };
    let entry = "/h/.local/state/spyc/jar-bin/3.0.0-ab";
    for why in [
        "/h/.local/state/spyc/jar-bin is a link",
        "/h/.local/state/spyc is not yours",
        "any words at all",
    ] {
        assert_eq!(
            read_found(&ran(Some(7), &format!("{why}\n")), entry),
            Err(Failure::Untrusted(why.into())),
            "{why}"
        );
    }
    assert_eq!(
        read_found(&ran(Some(0), "untrusted\n"), entry),
        Ok(Found::Untrusted)
    );
    let Err(Failure::Other(no_hash)) = read_found(&ran(Some(0), "nohash\n"), entry) else {
        panic!("no SHA-256 program is a failure");
    };
    assert!(
        no_hash.contains("no sha256sum, shasum or openssl"),
        "{no_hash}"
    );
    assert_eq!(
        read_found(&ran(Some(3), ""), entry),
        Err(Failure::Other(format!(
            "the far side couldn't look in {entry} (sh: ls: not found)"
        )))
    );
}

/// A push that wasn't taken says why in words: a disk that filled up is a
/// store that can't be written, a file cut short says how much came, and no
/// message shows a status as the code holds it.
#[test]
fn a_push_not_taken_says_why_in_words() {
    let read = |code, out: &str, err: &str| {
        let ran = Ran {
            code,
            out: out.into(),
            err: err.into(),
        };
        read_push(&ran, "spyc-jar", 42, "/s/spyc/jar-bin")
    };
    assert_eq!(read(Some(0), "placed\n", ""), Ok(()));
    for code in [4, 5] {
        for (err, said) in [
            ("cat: No space left on device\n", "No space left on device"),
            ("", "spyc-jar wasn't written whole"),
        ] {
            let Err(Failure::CantWrite { dir, said: why }) = read(Some(code), "", err) else {
                panic!("{code}: a store that can't be written");
            };
            assert_eq!(dir, "/s/spyc/jar-bin");
            assert!(why.contains(said), "{code}: {why}");
        }
    }
    assert_eq!(
        read(Some(6), "7\n", ""),
        Err(Failure::Other(
            "only 7 of spyc-jar's 42 bytes arrived: connect again".into()
        ))
    );
    assert_eq!(
        read(Some(7), "/s/spyc is a link\n", ""),
        Err(Failure::Untrusted("/s/spyc is a link".into()))
    );
    for (code, out) in [(Some(0), ""), (Some(1), ""), (Some(3), ""), (Some(6), "")] {
        let said = read(code, out, "").expect_err("not placed").to_string();
        assert!(
            said.contains("spyc-jar") && !said.contains("Some("),
            "{code:?}: {said}"
        );
    }
}

/// The entry's files are hashed against this build's before anything in
/// the entry runs.
#[test]
fn nothing_in_an_entry_runs_before_its_hashes_match() {
    let wanted = wanted();
    let script = found_script(&wanted);
    let run = script
        .find("build-info")
        .expect("the script runs build-info");
    for sha256 in [&wanted.jar_sha256, &wanted.spyc_sha256] {
        let at = script
            .find(sha256.as_str())
            .expect("the script checks each hash");
        assert!(at < run, "{sha256} checked before the run: {script}");
    }
}

/// Of ASCII, only plain characters pass, which no shell reads: letters and
/// digits, and `/ . _ - + , : @ =`.
#[test]
fn a_far_path_holding_anything_but_plain_characters_is_refused() {
    assert_eq!(word("/home/me-2/a_b.c+d,e:f@g=h/3.0.0-ab"), Ok(()));
    for c in [
        '&', ';', '|', '<', '>', '(', ')', '*', '?', '[', ']', '{', '}', '#', '~', '%', '^', '\t',
    ] {
        let path = format!("/home/a{c}b");
        assert!(word(&path).is_err(), "{path:?}");
    }
}

/// Every path a script names is quoted wherever the script reads it, the
/// push's clean-up included.
#[test]
fn scripts_quote_every_path_they_read() {
    let wanted = wanted();
    for script in [found_script(&wanted), push_script(&wanted, "spyc-jar", 42)] {
        for var in ["$s", "$r", "$e", "$t", "$q", "$f"] {
            for (at, _) in script.match_indices(var) {
                assert!(
                    script[..at].ends_with('"'),
                    "{var} unquoted at {at}: {script}"
                );
            }
        }
    }
}

/// A far path of non-ASCII letters passes: a far `HOME` of `/home/josé`,
/// or of a CJK name.
#[test]
fn a_far_path_of_non_ascii_letters_passes() {
    for path in [
        "/home/josé",
        "/home/josé/.local/state/spyc/jar-bin/3.0.0-0123456789ab",
        "/home/张伟",
        "/home/山田/.local/state/spyc",
        "/srv/한국어/日本語-é",
    ] {
        assert_eq!(word(path), Ok(()), "{path:?}");
    }
}

/// Every control character is refused, C0 and C1 alike (U+0085 and U+009B
/// among them), and named by its code point, so none reaches the terminal
/// raw.
#[test]
fn a_far_path_holding_a_control_character_is_refused_and_named_readably() {
    let controls: Vec<char> = (0u32..=0x1F)
        .chain([0x7F])
        .chain(0x80..=0x9F)
        .filter_map(char::from_u32)
        .collect();
    assert_eq!(controls.len(), 65, "premise: C0, DEL and C1");
    assert!(controls.contains(&'\u{85}') && controls.contains(&'\u{9b}'));
    for c in controls {
        assert!(c.is_control(), "premise: {c:?} is a control character");
        let path = format!("/home/a{c}b");
        let Err(failure) = word(&path) else {
            panic!("{path:?} passed");
        };
        let said = failure.to_string();
        assert!(!said.contains(c), "{c:?} raw in {said:?}");
        let named = format!("U+{:04X}", u32::from(c));
        assert!(said.contains(&named), "names {named}: {said:?}");
    }
}

/// The ASCII characters a shell reads that a far locale's double-byte
/// character (GBK, Big5, Shift-JIS) can end in stay refused, after a
/// non-ASCII letter as well as alone, and are named.
#[test]
fn the_shell_characters_a_double_byte_character_can_end_in_stay_refused() {
    for c in ['\\', '`', '|'] {
        for path in [format!("/home/a{c}b"), format!("/home/a{c}")] {
            let Err(failure) = word(&path) else {
                panic!("{path:?} passed");
            };
            assert!(
                failure.to_string().contains(&format!("{c:?}")),
                "names {c:?}: {failure}"
            );
        }
        let after = format!("/home/中{c}");
        assert!(word(&after).is_err(), "{after:?} passed");
    }
}

/// A U+FFFD, which stands in spyc's reading of the far side's answer for
/// bytes that weren't UTF-8, is refused: the path it stands for isn't one
/// spyc can name.
#[test]
fn a_far_path_that_wasnt_utf8_is_refused() {
    let path = String::from_utf8_lossy(b"/home/jos\xe9").into_owned();
    assert!(
        path.contains(char::REPLACEMENT_CHARACTER),
        "premise: {path:?}"
    );
    assert!(word(&path).is_err(), "{path:?} passed");
}
