//! A session with a tab on another host and one here, taken by another terminal
//! with `spyc attach -d`: with the link up, standing still or gone, while the far
//! tab still waits for its host, and as a far tab closed here still ends or starts.
//! And a quit in a stall cut short by `^c` and a hangup at once. No program starts
//! twice, and none is lost.
//!
//! Each step waits for what it types into: the screen as it is drawn, spyc's save
//! or log, or the program itself, which keeps what it is given. A program is
//! counted once every spyc and `sshd` that could start it has gone.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::super::ssh_host::{SshHost, Stall};
use super::super::{fork_lock, patience, running, screen};
use super::refuter::{EndsSshs, own_copy, spycs_pid};
use super::{ENDED, Spyc, end_by_pid, scratch};

const POLL: Duration = Duration::from_millis(50);

/// A program that notes its pid, says `HERE-` and its name, and keeps what is typed
/// into it.
struct Program {
    path: PathBuf,
    here: String,
}

impl Program {
    fn new(root: &Path, name: &str) -> Self {
        let path = root.join(name);
        fork_lock::write_program(
            &path,
            format!(
                "#!/bin/sh\necho $$ >> '{0}.pids'\necho HERE-{name}\nexec tee -a '{0}.typed'\n",
                path.display()
            ),
        )
        .expect("write the program");
        Self {
            path,
            here: format!("HERE-{name}"),
        }
    }

    fn lines(&self, of: &str) -> Vec<String> {
        let file = format!("{}.{of}", self.path.display());
        let text = std::fs::read_to_string(file).unwrap_or_default();
        text.lines().map(str::to_string).collect()
    }

    /// The pid of each start.
    fn pids(&self) -> Vec<i32> {
        let pids = self.lines("pids");
        pids.iter().filter_map(|l| l.parse().ok()).collect()
    }

    /// The pid of its one start.
    fn pid(&self) -> i32 {
        let pids = self.pids();
        assert_eq!(pids.len(), 1, "{}: one start", self.here);
        pids[0]
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        let pids = self.pids();
        end_by_pid(&pids.iter().map(|p| p.unsigned_abs()).collect::<Vec<_>>());
    }
}

fn wait_until(what: &str, spyc: &Spyc, done: impl Fn() -> bool) {
    patience::until_seen(what, POLL, done, || {
        format!("{}\n{:?}", shown(spyc), left_saying(spyc))
    });
}

/// What the terminal `spyc` runs on shows.
fn shown(spyc: &Spyc) -> String {
    screen::shown(&spyc.text(), (30, 200))
}

fn shows(spyc: &Spyc, words: &str) {
    wait_until(&format!("the screen to show {words:?}"), spyc, || {
        shown(spyc).contains(words)
    });
}

/// What `spyc` left on its terminal once it gave that back.
fn left_saying(spyc: &Spyc) -> String {
    let text = spyc.text();
    let left = text.rsplit("\x1b[?1049l").next().unwrap_or_default();
    left.chars().take(2000).collect()
}

/// The name of the saved session that holds every one of `needles`.
fn saved_with(root: &Path, spyc: &Spyc, needles: &[&Program]) -> String {
    let name = || {
        let files = std::fs::read_dir(root.join("state/spyc/sessions")).ok()?;
        files.filter_map(Result::ok).find_map(|e| {
            let text = std::fs::read_to_string(e.path()).ok()?;
            let named = |p: &&Program| text.contains(&*p.path.to_string_lossy());
            let saved: serde_json::Value = serde_json::from_str(&text).ok()?;
            (needles.iter().all(named)).then(|| saved["name"].as_str().map(str::to_string))?
        })
    };
    wait_until("the save to name the tabs", spyc, || name().is_some());
    name().expect("seen just now")
}

/// The keys from the pane to the list. spyc drops a `k` that comes within 60 ms of
/// `^a k`, one in a scratch directory's name too: one is typed into a prompt until it
/// is drawn, and what is typed next arrives whole.
fn to_the_list(spyc: &Spyc) {
    spyc.type_keys(b"\x01k:");
    wait_until("a prompt to draw a k typed after ^a k", spyc, || {
        spyc.type_keys(b"k");
        shown(spyc).contains(":k")
    });
    spyc.type_keys(b"\x03");
}

/// A spyc whose one tab runs `near` here, in front.
fn near_tab(spyc: &Spyc, near: &Program) {
    spyc.wait_shown("\x1b[?2026l");
    spyc.type_keys(format!("\x01c\x15{}\r", near.path.display()).as_bytes());
    shows(spyc, &near.here);
}

/// [`near_tab`], and a second that runs `far` on the host, in front: the session's
/// name.
fn two_tabs(root: &Path, spyc: &Spyc, near: &Program, far: &Program) -> String {
    near_tab(spyc, near);
    to_the_list(spyc);
    spyc.type_keys(format!(":tab @far {}\r", far.path.display()).as_bytes());
    shows(spyc, &far.here);
    saved_with(root, spyc, &[near, far])
}

/// `spyc ARGS` in another terminal.
fn also(root: &Path, host: &SshHost, args: &str) -> Spyc {
    let dir = tempfile::tempdir_in(root)
        .expect("a directory for it")
        .keep();
    let program = dir.join("spyc");
    fork_lock::write_program(
        &program,
        format!("#!/bin/sh\nexec '{}' {args}\n", env!("CARGO_BIN_EXE_spyc")),
    )
    .expect("spyc with arguments");
    Spyc::start_as(root, host, "", "", &program, &[])
}

/// `spyc attach -d NAME` in another terminal, and what it said if it was told no.
fn takes_over(root: &Path, host: &SshHost, name: &str) -> (Spyc, Option<String>) {
    let next = also(root, host, &format!("attach -d {name}"));
    wait_until("the attach to go ahead or be told no", &next, || {
        let text = next.text();
        text.contains(ENDED) || text.contains("\x1b[?1049h")
    });
    let text = next.text();
    let no = (!text.contains("\x1b[?1049h")).then_some(text);
    (next, no)
}

/// [`takes_over`], which goes ahead.
fn taken_over(root: &Path, host: &SshHost, name: &str) -> Spyc {
    let (next, no) = takes_over(root, host, name);
    assert_eq!(no, None, "it was told no");
    next
}

/// Let the link go on, and wait for each `sshd` it held to end but the harness's own,
/// `kept`: the spyc it served has gone, so what stood in the link has run by then or
/// never will.
fn moves_again(stall: Stall, kept: &[u32]) {
    let held: Vec<i32> = (stall.pids().iter())
        .filter(|pid| !kept.contains(pid))
        .map(|pid| pid.cast_signed())
        .collect();
    assert!(!held.is_empty(), "premise: spyc's link stood still");
    drop(stall);
    patience::until_seen(
        "the stalled sshd to end",
        POLL,
        || !held.iter().any(|pid| running::runs(*pid)),
        || format!("{held:?}"),
    );
}

/// Bring the tab numbered `nth` to the front, which runs `program`, and type
/// `word` into that.
fn takes(spyc: &Spyc, nth: u8, program: &Program, word: &str) {
    spyc.type_keys(format!("\x01{nth}\x01j").as_bytes());
    shows(spyc, &program.here);
    spyc.type_keys(format!("{word}\r").as_bytes());
    wait_until(&format!("the program to have {word:?}"), spyc, || {
        program.lines("typed").iter().any(|l| l == word)
    });
}

/// Both programs go on in `spyc`, which then quits and ends them: neither
/// was ever started again.
fn both_go_on(spyc: &Spyc, near: &Program, far: &Program) {
    takes(spyc, 2, far, "to the far one");
    takes(spyc, 1, near, "to the near one");
    quits(spyc);
    for program in [near, far] {
        let pid = program.pid();
        assert!(!running::runs(pid), "the quit left {}", program.here);
    }
}

/// `:q`, and yes to what it asks.
fn quits(spyc: &Spyc) {
    spyc.type_keys(b"\x01k:q\r");
    shows(spyc, "quit anyway?");
    spyc.type_keys(b"y");
    spyc.wait_shown(ENDED);
}

/// `first` has ended, saying that another terminal took its session.
fn says_taken(first: &Spyc) {
    first.wait_shown(ENDED);
    let said = left_saying(first);
    assert!(said.contains("was taken to another terminal"), "{said:?}");
}

/// `^a x` on the tab in front, and yes to what it asks.
fn closes(spyc: &Spyc) {
    spyc.type_keys(b"\x01x");
    shows(spyc, "[y/N]");
    spyc.type_keys(b"y");
}

/// What spyc said on its standard error once its terminal wasn't its own.
fn logged(root: &Path) -> String {
    let files = std::fs::read_dir(root.join("state/spyc/stderr"));
    let files = files.into_iter().flatten().filter_map(Result::ok);
    files
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .collect()
}

/// With the link up: both programs go on in the terminal that took them, and the
/// one left is told.
#[test]
fn another_terminal_takes_a_session_with_a_remote_tab() {
    let Some(host) = SshHost::start() else { return };
    let (_dir, root) = scratch();
    let _ends = EndsSshs(&root);
    let (near, far) = (Program::new(&root, "near"), Program::new(&root, "far"));
    let first = Spyc::start(&root, &host);
    let name = two_tabs(&root, &first, &near, &far);
    let next = taken_over(&root, &host, &name);
    shows(&next, &far.here);
    says_taken(&first);
    both_go_on(&next, &near, &far);
}

/// With the link standing still: the terminal that takes the session has the far
/// program over a link of its own, the first one still stalled, and what stood in
/// that changes nothing once it moves.
#[test]
fn another_terminal_takes_it_in_a_stall() {
    let Some(host) = SshHost::start() else { return };
    let kept = host.far_end_pids();
    let (_dir, root) = scratch();
    let _ends = EndsSshs(&root);
    let (near, far) = (Program::new(&root, "near"), Program::new(&root, "far"));
    let first = Spyc::start(&root, &host);
    let name = two_tabs(&root, &first, &near, &far);
    let stall = host.stall_link();
    let next = taken_over(&root, &host, &name);
    shows(&next, &far.here);
    says_taken(&first);
    moves_again(stall, &kept);
    both_go_on(&next, &near, &far);
}

/// With the link gone: the terminal that takes the session reaches the host again.
#[test]
fn another_terminal_takes_it_after_the_link_dropped() {
    let Some(host) = SshHost::start() else { return };
    let (_dir, root) = scratch();
    let _ends = EndsSshs(&root);
    let (near, far) = (Program::new(&root, "near"), Program::new(&root, "far"));
    let first = Spyc::start(&root, &host);
    let name = two_tabs(&root, &first, &near, &far);
    host.drop_link();
    shows(&first, "the link to far dropped");
    let next = taken_over(&root, &host, &name);
    shows(&next, &far.here);
    says_taken(&first);
    both_go_on(&next, &near, &far);
}

/// What was typed into the far tab stands in a stalled link: another terminal is
/// told no, naming the tab, and has the session once the program has its input.
#[test]
fn input_on_its_way_to_a_far_program_keeps_the_session_until_it_is_there() {
    let Some(host) = SshHost::start() else { return };
    let (_dir, root) = scratch();
    let _ends = EndsSshs(&root);
    let (near, far) = (Program::new(&root, "near"), Program::new(&root, "far"));
    let first = Spyc::start(&root, &host);
    let name = two_tabs(&root, &first, &near, &far);
    let stall = host.stall_link();
    // Keys are taken in order: the prompt drawn, the line before it was typed.
    first.type_keys(b"on its way\r\x01k:seen");
    shows(&first, ":seen");
    first.type_keys(b"\x03");
    let (_, no) = takes_over(&root, &host, &name);
    let no = no.expect("taken with input on its way");
    assert!(no.contains("far@far hasn't read all its input"), "{no:?}");
    assert!(!first.text().contains(ENDED), "told no, and it left");
    drop(stall);
    wait_until("the program to have it", &first, || {
        far.lines("typed") == ["on its way"]
    });
    // The program has it before the jar's word of that is back here.
    let mut patience = patience::Patience::new("spyc to hear that its input is there");
    let next = loop {
        let (next, no) = takes_over(&root, &host, &name);
        let Some(no) = no else { break next };
        assert!(no.contains("hasn't read all its input"), "{no:?}");
        patience.tick(|| no.clone());
    };
    shows(&next, &far.here);
    says_taken(&first);
    both_go_on(&next, &near, &far);
}

/// The far tab's start stands in a stalled link as the session is taken: the
/// program starts in the terminal that took it, and what stood in the link starts
/// no second.
#[test]
fn a_far_tab_still_starting_as_its_session_is_taken_starts_once() {
    let Some(host) = SshHost::start() else { return };
    let kept = host.far_end_pids();
    let (_dir, root) = scratch();
    let _ends = EndsSshs(&root);
    let (near, far) = (Program::new(&root, "near"), Program::new(&root, "far"));
    let first = Spyc::start(&root, &host);
    near_tab(&first, &near);
    to_the_list(&first);
    first.type_keys(b":remote connect far\r");
    shows(&first, "ready, ");
    let stall = host.stall_link();
    first.type_keys(format!(":tab @far {}\r", far.path.display()).as_bytes());
    shows(&first, "Starting this tab on far");
    let name = saved_with(&root, &first, &[&near, &far]);
    let next = taken_over(&root, &host, &name);
    shows(&next, &far.here);
    says_taken(&first);
    moves_again(stall, &kept);
    both_go_on(&next, &near, &far);
}

/// `^c` and a hangup at once, in the wait of a quit whose link stands still: spyc
/// ends, the program on the host runs on, and `spyc -r` has that same one back.
#[test]
fn a_ctrl_c_and_a_hangup_in_a_quits_wait_leave_the_far_program_to_the_next_spyc() {
    let Some(host) = SshHost::start() else { return };
    let kept = host.far_end_pids();
    let (_dir, root) = scratch();
    let _ends = EndsSshs(&root);
    let (near, far) = (Program::new(&root, "near"), Program::new(&root, "far"));
    let own = own_copy(&root);
    let first = Spyc::start_as(&root, &host, "", "", &own, &[]);
    let name = two_tabs(&root, &first, &near, &far);
    let spyc = spycs_pid(&own);
    let stall = host.stall_link();
    first.type_keys(b"\x01k:q\r");
    shows(&first, "quit anyway?");
    first.type_keys(b"y");
    first.wait_shown("^c leaves");
    first.type_keys(b"\x03");
    let _ = rustix::process::kill_process(spyc, rustix::process::Signal::HUP);
    first.wait_shown(ENDED);
    moves_again(stall, &kept);
    assert!(running::runs(far.pid()), "the far program ended");
    let next = also(&root, &host, "-r");
    shows(&next, &name);
    next.type_keys(b"\r");
    shows(&next, &far.here);
    takes(&next, 2, &far, "to the far one");
    quits(&next);
    assert!(!running::runs(far.pid()), "the quit left it");
}

/// The end of a far tab closed here stands in a stalled link as the session is
/// taken: spyc waits for it, that program ends once the link moves, and the near
/// one goes on.
#[test]
fn a_far_tab_closed_in_a_stall_ends_though_another_terminal_takes_the_session() {
    let Some(host) = SshHost::start() else { return };
    let (_dir, root) = scratch();
    let _ends = EndsSshs(&root);
    let (near, far) = (Program::new(&root, "near"), Program::new(&root, "far"));
    let first = Spyc::start(&root, &host);
    let name = two_tabs(&root, &first, &near, &far);
    let stall = host.stall_link();
    closes(&first);
    shows(&first, &near.here);
    let next = taken_over(&root, &host, &name);
    shows(&next, &near.here);
    wait_until("the first spyc to wait for its closed tab", &first, || {
        let log = logged(&root);
        log.contains("waiting for what was closed to end") || first.text().contains(ENDED)
    });
    assert!(!first.text().contains(ENDED), "it left the end unsent");
    drop(stall);
    says_taken(&first);
    assert!(!running::runs(far.pid()), "it left, that program running");
    takes(&next, 1, &near, "to the near one");
    quits(&next);
    assert!(!running::runs(near.pid()), "the quit left the near one");
}

/// A far tab closed while its start stands in a stalled link: another terminal is
/// told no, and why, until ssh gives the link up. It then has the session, and the
/// closed tab's program never started.
#[test]
fn a_far_tab_closed_as_it_started_keeps_the_session_no_longer_than_ssh_lives() {
    let Some(host) = SshHost::start() else { return };
    let kept = host.far_end_pids();
    let (_dir, root) = scratch();
    let _ends = EndsSshs(&root);
    let (near, far) = (Program::new(&root, "near"), Program::new(&root, "far"));
    // The first value ssh reads holds: it gives up in seconds, not a minute.
    let soon = "set -- -o ServerAliveInterval=3 -o ServerAliveCountMax=3 \"$@\"";
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let first = Spyc::start_as(&root, &host, "", soon, spyc, &[]);
    near_tab(&first, &near);
    to_the_list(&first);
    first.type_keys(b":remote connect far\r");
    shows(&first, "ready, ");
    let name = saved_with(&root, &first, &[&near]);
    let stall = host.stall_link();
    first.type_keys(format!(":tab @far {}\r", far.path.display()).as_bytes());
    shows(&first, "Starting this tab on far");
    closes(&first);
    shows(&first, &near.here);
    let (_, mut no) = takes_over(&root, &host, &name);
    assert!(no.is_some(), "taken with a closed tab's start going");
    let mut patience = patience::Patience::new("ssh to give the link up");
    let next = loop {
        if let Some(no) = &no {
            assert!(no.contains("a closed tab's start hasn't ended"), "{no:?}");
            patience.tick(|| no.clone());
            std::thread::sleep(POLL * 10);
        }
        let (next, again) = takes_over(&root, &host, &name);
        if again.is_none() {
            break next;
        }
        no = again;
    };
    says_taken(&first);
    moves_again(stall, &kept);
    takes(&next, 1, &near, "to the near one");
    quits(&next);
    assert_eq!(far.pids(), Vec::<i32>::new(), "it started");
}
