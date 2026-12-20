//! A remote agent tab's far files, with the far side's `sh` run on this
//! machine under a `HOME` of the test's own: the scripts are the ones a
//! host runs through its master. `ssh_tests` runs them through real OpenSSH.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc;

use crate::pane::jar::test_dir::TestDir;
use super::*;
use crate::patience::HANG_GUARD;

/// The far side as this machine's `/bin/sh` with `home` as its `HOME` and
/// `env` beside it; `cut` passes on only the first half of a push's input,
/// as a link that ends mid-push does.
#[derive(Debug)]
struct Here {
    home: PathBuf,
    env: Vec<(&'static str, String)>,
    cut: bool,
}

impl Here {
    fn at(home: &Path) -> Self {
        std::fs::create_dir_all(home).unwrap();
        Self {
            home: home.to_path_buf(),
            env: Vec::new(),
            cut: false,
        }
    }
}

impl Shell for Here {
    fn sh(&self, script: &str, input: &[u8], cap: u64) -> anyhow::Result<Vec<u8>> {
        let input = if self.cut {
            &input[..input.len() / 2]
        } else {
            input
        };
        let mut command = self.command(script)?;
        let (mut out, theirs) = crate::child_io::output()?;
        command
            .stdin(crate::child_io::input(input)?)
            .stdout(theirs);
        let status = command.spawn()?.wait()?;
        drop(command);
        anyhow::ensure!(status.success(), "the far script failed ({status})");
        Ok(crate::child_io::written(&mut out, cap)?)
    }

    fn command(&self, script: &str) -> anyhow::Result<Command> {
        anyhow::ensure!(!script.contains('\''), "a far command with a quote");
        anyhow::ensure!(!script.contains('!'), "a far command with a `!`");
        let mut command = Command::new("/bin/sh");
        command
            .arg("-c")
            .arg(script)
            .env("HOME", &self.home)
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("CODEX_HOME");
        for (key, value) in &self.env {
            command.env(key, value);
        }
        Ok(command)
    }
}

fn mode(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn a_pushed_image_lands_private_in_the_far_xfer_directory_and_its_path_comes_back() {
    let dir = TestDir::new("ff");
    let far = Here::at(&dir.path().join("far-home"));
    let png = b"\x89PNG\r\n\x1a\nnot really an image".to_vec();
    let path = push(&far, "tab-1", "paste-1.png", &png).unwrap();
    let xfer = far.home.join(".cache/spyc/xfer/tab-1");
    assert_eq!(Path::new(&path), xfer.join("paste-1.png"));
    assert_eq!(std::fs::read(&path).unwrap(), png);
    assert_eq!(mode(Path::new(&path)), 0o600);
    assert_eq!(mode(&xfer), 0o700);
}

#[test]
fn a_push_cut_short_leaves_no_file_of_its_name_and_no_temporary_one() {
    let dir = TestDir::new("ff");
    let mut far = Here::at(&dir.path().join("far-home"));
    far.cut = true;
    let err = push(&far, "tab-1", "paste-1.png", &[7; 4096]).unwrap_err();
    assert!(format!("{err:#}").contains("paste-1.png"), "{err:#}");
    let xfer = far.home.join(".cache/spyc/xfer/tab-1");
    let left: Vec<_> = std::fs::read_dir(&xfer)
        .map(|d| d.map(|e| e.unwrap().file_name()).collect())
        .unwrap_or_default();
    assert!(left.is_empty(), "left in the xfer directory: {left:?}");
}

#[test]
fn a_far_name_outside_the_allow_list_is_refused_with_a_message_and_nothing_runs() {
    let dir = TestDir::new("ff");
    let far = Here::at(&dir.path().join("far-home"));
    for (id, name) in [
        ("tab-1", "a b.png"),
        ("tab-1", "../up.png"),
        ("tab-1", ".hidden.png"),
        ("tab;1", "x.png"),
        ("tab-1", "x$(id).png"),
    ] {
        let err = push(&far, id, name, b"x").unwrap_err();
        assert!(
            format!("{err:#}").contains("spyc doesn"),
            "{id} {name}: {err:#}"
        );
    }
    assert!(!far.home.join(".cache").exists(), "a refused push ran");
    for path in ["/tmp/a b", "/tmp/a'b", "/tmp/a\nb", "~/x", "/tmp/a&b"] {
        assert!(read(&far, path, 10).is_err(), "{path:?} was read");
        assert!(typed_path(path, true).is_err(), "{path:?} was typed");
        assert!(newest(&far, path, ".jsonl").is_err(), "{path:?} was listed");
    }
}

#[test]
fn a_far_file_is_read_whole_and_one_past_the_bound_is_refused() {
    let dir = TestDir::new("ff");
    let far = Here::at(&dir.path().join("far-home"));
    let file = dir.path().join("t.jsonl");
    std::fs::write(&file, b"one\ntwo\n").unwrap();
    let path = file.display().to_string();
    assert_eq!(read(&far, &path, 8).unwrap(), b"one\ntwo\n");
    let err = read(&far, &path, 7).unwrap_err();
    assert!(format!("{err:#}").contains("larger than 7"), "{err:#}");
    assert!(read(&far, &dir.path().join("none").display().to_string(), 8).is_err());
}

#[test]
fn the_homes_resolve_on_the_far_side_and_a_tabs_own_wins() {
    let dir = TestDir::new("ff");
    let home = dir.path().join("far-home");
    let mut far = Here::at(&home);
    let h = home.display().to_string();
    let homes = homes(&far).unwrap();
    assert_eq!(
        homes,
        Homes {
            home: h.clone(),
            claude: format!("{h}/.claude"),
            codex: format!("{h}/.codex"),
        }
    );
    far.env = vec![
        ("CLAUDE_CONFIG_DIR", "/srv/claude-b".into()),
        ("CODEX_HOME", "relative/codex".into()),
    ];
    let homes = super::homes(&far).unwrap();
    assert_eq!(homes.claude, "/srv/claude-b");
    assert_eq!(homes.codex, format!("{h}/.codex"), "a relative home names none");
    let tab = homes.for_tab(&[
        ("CLAUDE_CONFIG_DIR".into(), "/srv/claude-tab".into()),
        ("CODEX_HOME".into(), "/srv/codex tab".into()),
    ]);
    assert_eq!(tab.claude, "/srv/claude-tab");
    assert_eq!(tab.codex, format!("{h}/.codex"), "a home spyc can't pass is passed over");
}

#[test]
fn a_far_home_spyc_cant_pass_to_a_shell_is_refused() {
    for out in [
        "home=/home/a b\nclaude=\ncodex=\n",
        "home=/home/a\nclaude=/x$y\ncodex=\n",
        "home=relative\nclaude=\ncodex=\n",
        "home=/a\nhome=/b\nclaude=\ncodex=\n",
        "home=/a\n",
    ] {
        assert!(parse_homes(out).is_err(), "{out:?} was taken");
    }
}

#[test]
fn the_newest_transcript_is_found_by_its_time_written_and_its_pinned_one_by_name() {
    let dir = TestDir::new("ff");
    let far = Here::at(&dir.path().join("far-home"));
    let claude = dir.path().join("claude");
    let cwd = "/work/app";
    let project = claude.join("projects").join("-work-app");
    std::fs::create_dir_all(&project).unwrap();
    for (name, age) in [("old.jsonl", 300), ("new.jsonl", 10), ("not it.jsonl", 0)] {
        let path = project.join(name);
        std::fs::write(&path, b"{}\n").unwrap();
        let when = std::time::SystemTime::now() - std::time::Duration::from_secs(age);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(when)
            .unwrap();
    }
    std::fs::write(project.join("notes.txt"), b"x").unwrap();
    let home = claude.display().to_string();
    assert_eq!(
        claude_transcript(&far, &home, cwd, None).unwrap(),
        Some(format!("{}/new.jsonl", project.display()))
    );
    assert_eq!(
        claude_transcript(&far, &home, cwd, Some("abc-123")).unwrap(),
        Some(format!("{}/abc-123.jsonl", project.display()))
    );
    assert_eq!(claude_transcript(&far, &home, "/elsewhere", None).unwrap(), None);
}

#[test]
fn a_far_path_is_typed_in_a_bracketed_paste_when_the_program_asked_for_one() {
    assert_eq!(
        typed_path("/home/a/.cache/spyc/xfer/t/p.png", true).unwrap(),
        b"\x1b[200~/home/a/.cache/spyc/xfer/t/p.png\x1b[201~"
    );
    assert_eq!(typed_path("/h/p.png", false).unwrap(), b"/h/p.png");
    assert!(typed_path("/h/p\x1b[201~.png", true).is_err());
}

/// Each line a follower hands on, and a wake after each read.
fn follower(
    far: &Here,
    path: &Path,
) -> (FarTail, mpsc::Receiver<Vec<u8>>, mpsc::Receiver<()>) {
    let (lines, got) = mpsc::channel();
    let (wakes, woken) = mpsc::channel();
    let tail = FarTail::follow(
        far,
        &path.display().to_string(),
        move |l| lines.send(l.to_vec()).unwrap(),
        move || {
            let _ = wakes.send(());
        },
    )
    .unwrap();
    (tail, got, woken)
}

fn append(path: &Path, bytes: &[u8]) {
    use std::io::Write;
    std::fs::File::options()
        .append(true)
        .open(path)
        .unwrap()
        .write_all(bytes)
        .unwrap();
}

/// Whether a process names `marker` on its command line.
fn runs(marker: &str) -> bool {
    Command::new("pgrep")
        .args(["-f", marker])
        .status()
        .unwrap()
        .success()
}

#[test]
fn a_far_follower_hands_on_what_the_file_gains_line_by_line_and_wakes_its_owner() {
    let dir = TestDir::new("ff");
    let far = Here::at(&dir.path().join("far-home"));
    let path = dir.path().join("session-follow.jsonl");
    std::fs::write(&path, b"{\"a\":1}\n").unwrap();
    let (tail, got, woken) = follower(&far, &path);
    assert_eq!(got.recv_timeout(HANG_GUARD).unwrap(), b"{\"a\":1}\n");
    woken.recv_timeout(HANG_GUARD).unwrap();
    append(&path, b"{\"b\":");
    append(&path, b"2}\n");
    assert_eq!(got.recv_timeout(HANG_GUARD).unwrap(), b"{\"b\":2}\n");
    assert_eq!(tail.state(), TailState::Following);
    crate::patience::until("the offset to reach the file's end", HANG_GUARD / 1000, || {
        tail.offset() == 16
    });
}

#[test]
fn a_far_follower_ends_with_its_tab_and_leaves_nothing_running() {
    let dir = TestDir::new("ff");
    let far = Here::at(&dir.path().join("far-home"));
    let path = dir.path().join("session-ends-with-tab.jsonl");
    std::fs::write(&path, b"x\n").unwrap();
    let (tail, got, _woken) = follower(&far, &path);
    got.recv_timeout(HANG_GUARD).unwrap();
    assert!(runs(&path.display().to_string()), "no follower ran");
    drop(tail);
    crate::patience::until("the far tail to end", HANG_GUARD / 1000, || {
        !runs(&path.display().to_string())
    });
}

#[test]
fn a_far_follower_whose_file_is_missing_is_stale_saying_so() {
    let dir = TestDir::new("ff");
    let far = Here::at(&dir.path().join("far-home"));
    let path = dir.path().join("gone.jsonl");
    let (tail, _got, woken) = follower(&far, &path);
    woken.recv_timeout(HANG_GUARD).unwrap();
    match tail.state() {
        TailState::Stale(why) => assert!(why.contains("no file"), "{why}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_far_follower_skips_a_line_cut_by_its_backlog_and_one_past_the_line_bound() {
    let dir = TestDir::new("ff");
    let far = Here::at(&dir.path().join("far-home"));
    let path = dir.path().join("session-big.jsonl");
    let mut big = vec![b'a'; usize::try_from(MAX_TAIL_BYTES).unwrap()];
    big.extend_from_slice(b"\nkept\n");
    std::fs::write(&path, &big).unwrap();
    let (tail, got, _woken) = follower(&far, &path);
    assert_eq!(got.recv_timeout(HANG_GUARD).unwrap(), b"kept\n");
    append(&path, &vec![b'b'; MAX_LINE_BYTES + 1]);
    append(&path, b"\nafter\n");
    assert_eq!(got.recv_timeout(HANG_GUARD).unwrap(), b"after\n");
    drop(tail);
}
