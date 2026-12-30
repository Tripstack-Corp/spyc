//! Who asked for paste marks decides whose pastes wait (#2635): the group in
//! front as they were asked for, told by a jar that says what a real one would.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use spyc_jar::proto::Msg;

use super::engine::Engine as _;
use super::held_paste::{GONE, SILENT, STARTS};
use super::jar::fake::{FakeJar, Heard, host_in_fake_jar_at, host_in_far_jar};
use super::{Pane, PaneEngine};

/// The tab's shell, and two groups it runs.
const SHELL: u32 = 4001;
const JOB: u32 = 4002;
const LATER: u32 = 4003;

const ON: &str = "\x1b[?2004h";
const OFF: &str = "\x1b[?2004l";
const LINES: &str = "one\ntwo\n";
const MARKED: &str = "\x1b[200~one\ntwo\n\x1b[201~";

/// Each group was started, at a time of its own.
fn started() {
    STARTS.with(|s| s.borrow_mut().extend([(SHELL, 1), (JOB, 2), (LATER, 3)]));
}

struct Tab {
    jar: FakeJar,
    pane: Pane,
    offset: u64,
}

impl Tab {
    fn new(command: &str) -> Self {
        Self::taken_back(command, 0)
    }

    /// One whose jar replays its first `replayed` bytes.
    fn taken_back(command: &str, replayed: usize) -> Self {
        started();
        let (jar, host) = host_in_fake_jar_at(SHELL, replayed as u64);
        Self::around(jar, host, command, replayed)
    }

    /// One on another host, none of whose groups is one here.
    fn far(command: &str) -> Self {
        GONE.with(|gone| gone.borrow_mut().extend([SHELL, JOB, LATER]));
        let (jar, host) = host_in_far_jar(SHELL);
        Self::around(jar, host, command, 0)
    }

    fn around(
        jar: FakeJar,
        host: super::pty_host::PtyHost,
        command: &str,
        replayed: usize,
    ) -> Self {
        let mut pane = Pane::adopt(host, PaneEngine::new(24, 80, 100), Arc::new(|| {}));
        pane.guard_pastes(command);
        if replayed == 0 {
            // Noted later, it would count as output that `printed` waits for, and
            // `holds` would ask before there is an answer.
            // `pasted_before_the_end` is for what happens before it.
            crate::patience::until("the end noted", Duration::from_millis(1), || {
                pane.host.replay_ended()
            });
        }
        let mut tab = Self {
            jar,
            pane,
            offset: 0,
        };
        tab.front(SHELL);
        tab
    }

    /// `group` is in front from now on; the loop hasn't looked.
    fn fronts(&mut self, group: u32) {
        self.jar.send(&Msg::Foreground { pgid: group });
        crate::patience::until("the group in front", Duration::from_millis(1), || {
            self.pane.foreground_pgrp() == Some(group)
        });
    }

    /// `group` is in front from now on, and the loop has looked.
    fn front(&mut self, group: u32) {
        self.fronts(group);
        self.pane.drain_output();
    }

    /// The program prints `text`; the loop hasn't looked.
    fn printed(&mut self, text: &str) {
        let seen = self.pane.parser_gen.load(Ordering::Acquire);
        self.jar.send(&Msg::Output {
            offset: self.offset,
            bytes: text.as_bytes().to_vec(),
        });
        self.offset += text.len() as u64;
        crate::patience::until("the output parsed", Duration::from_millis(1), || {
            self.pane.parser_gen.load(Ordering::Acquire) > seen
        });
    }

    /// The program prints `text`, and the loop has looked.
    fn prints(&mut self, text: &str) {
        self.printed(text);
        self.pane.drain_output();
    }

    /// The shell runs `group`, which prints `text` once it is in front.
    fn runs(&mut self, group: u32, text: &str) {
        self.fronts(group);
        self.prints(text);
    }

    fn key(&mut self, c: char) {
        let key = KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
        self.pane.send_key(key).unwrap();
    }

    fn enter(&mut self) {
        let key = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        self.pane.send_key(key).unwrap();
    }

    /// What the program was sent, up to a `z` typed here.
    fn sent(&mut self) -> String {
        self.key('z');
        let mut all = Vec::new();
        while all.last() != Some(&b'z') {
            match self.jar.heard_for("what the program is sent") {
                Heard::Frame(Msg::Input { bytes }) => all.extend(bytes),
                Heard::Frame(_) => {}
                Heard::Closed => panic!("the connection closed after {all:?}"),
            }
        }
        String::from_utf8(all).unwrap()
    }

    /// Whether two lines pasted now wait; they are dropped again.
    fn holds(&mut self) -> bool {
        self.pane.send_paste(LINES).unwrap();
        self.pane.drop_held_lines().is_some()
    }
}

/// Lines that wait go in only while the marks are on, not because they were on
/// for a moment.
#[test]
fn lines_that_wait_go_in_once_the_marks_are_on_and_marked() {
    let mut tab = Tab::new("zsh");
    tab.pane.send_paste(LINES).unwrap();
    tab.prints(&format!("{ON}prompt{OFF}running"));
    assert!(tab.pane.lines_held().is_some(), "sent as the marks went");
    tab.prints("still running");
    assert!(tab.pane.lines_held().is_some(), "sent with the marks off");
    tab.prints(&format!("{ON}prompt"));
    assert_eq!(tab.sent(), format!("{MARKED}z"));
}

/// Nor because what the shell runs by then would get a new paste at once, and
/// whether they were pasted before the pane had read anything or after.
#[test]
fn lines_that_wait_arent_for_the_command_typed_ahead() {
    for read_first in [true, false] {
        let mut tab = Tab::new("zsh");
        if read_first {
            tab.prints("starting");
        }
        tab.pane.send_paste(LINES).unwrap();
        tab.prints("up soon");
        tab.runs(JOB, &format!("{ON}zsh% cat{OFF}"));
        tab.prints("running");
        let held = tab.pane.lines_held();
        assert!(held.is_some(), "sent, read first: {read_first}");
        tab.runs(SHELL, &format!("{ON}zsh% "));
        assert_eq!(tab.sent(), format!("{MARKED}z"));
    }
}

/// The marks are on for a moment before a command typed ahead starts: lines
/// that wait are for the prompt after it, one for each line typed ahead.
#[test]
fn a_prompt_that_reads_a_command_typed_ahead_isnt_for_the_lines() {
    for typed in 0..3 {
        let mut tab = Tab::new("zsh");
        tab.prints("starting");
        for _ in 0..typed {
            tab.enter();
        }
        tab.pane.send_paste(LINES).unwrap();
        for _ in 0..typed {
            tab.prints(&format!("{ON}zsh% "));
            assert!(tab.pane.lines_held().is_some(), "{typed} typed ahead");
            tab.prints(OFF);
            tab.runs(JOB, "running");
            tab.fronts(SHELL);
        }
        tab.prints(&format!("{ON}zsh% "));
        assert!(tab.pane.lines_held().is_none(), "{typed} typed ahead");
    }
}

/// Nor are they for an editor typed ahead, whose marks are its own.
#[test]
fn lines_that_wait_arent_for_an_editor_typed_ahead() {
    let mut tab = Tab::new("zsh");
    tab.prints("starting");
    tab.enter();
    tab.pane.send_paste(LINES).unwrap();
    tab.prints(&format!("{ON}zsh% "));
    tab.prints(OFF);
    tab.runs(JOB, &format!("{ON}editor"));
    assert!(tab.pane.lines_held().is_some(), "sent to the editor");
    tab.prints(OFF);
    tab.runs(SHELL, &format!("{ON}zsh% "));
    assert!(tab.pane.lines_held().is_none(), "at the shell's prompt");
}

/// Marks that a job behind the shell asks for aren't the shell's, which has
/// read lines with none on. What it runs next isn't let in either.
#[test]
fn marks_a_job_behind_the_shell_asks_for_let_nothing_in() {
    let mut tab = Tab::new("bash");
    tab.prints("bash-3.2$ ");
    tab.enter();
    tab.pane.send_paste(LINES).unwrap();
    tab.prints(ON);
    assert!(tab.pane.drop_held_lines().is_some(), "the lines went in");
    assert!(tab.holds(), "a new paste");
    tab.key('l');
    assert!(tab.holds(), "nor does a key typed under them settle it");
    tab.prints(OFF);
    tab.enter();
    tab.runs(JOB, "sh-3.2$ ");
    assert!(tab.holds(), "what the shell runs");
}

/// Marks left on by a program that isn't in front are off for the one that is,
/// until that asks itself. Lines sent by the chord go without marks.
#[test]
fn marks_another_program_left_on_count_as_off() {
    let mut tab = Tab::new("bash");
    tab.prints("bash-3.2$ ");
    tab.runs(JOB, &format!("{ON}far$ "));
    assert!(!tab.holds(), "its own");
    tab.runs(SHELL, "reset by peer\r\nbash-3.2$ ");
    assert!(tab.holds(), "the shell");
    tab.key('l');
    assert!(tab.holds(), "a key typed under them says nothing");
    tab.runs(LATER, "sh-3.2$ ");
    assert!(tab.holds(), "what it runs next");
    tab.runs(SHELL, "bash-3.2$ ");
    tab.sent();
    tab.pane.send_paste(LINES).unwrap();
    assert!(tab.pane.send_held_lines().is_some());
    assert_eq!(tab.sent(), format!("{LINES}z"));
}

/// A shell that asks at its prompt has asked, though the marks were on.
#[test]
fn a_shell_that_asks_over_marks_left_on_has_its_pastes() {
    let mut tab = Tab::new("sudo -i");
    tab.prints("# ");
    tab.runs(JOB, &format!("{ON}editor"));
    tab.runs(SHELL, &format!("killed\r\n{ON}# "));
    assert!(!tab.holds());
    tab.key('c');
    tab.prints(OFF);
    tab.runs(JOB, "cat");
    assert!(!tab.holds(), "what it runs");
}

/// `vim x; bash`, the shell never seen between them: with the editor gone, it
/// ran what follows.
#[test]
fn what_follows_a_gone_editor_on_its_line_waits() {
    let mut tab = Tab::new("bash");
    tab.prints("bash-3.2$ ");
    tab.runs(JOB, &format!("{ON}editor"));
    tab.key('q');
    tab.prints(OFF);
    GONE.with(|gone| gone.borrow_mut().push(JOB));
    assert!(tab.holds(), "before the jar has seen who is in front");
    tab.runs(LATER, "sh-3.2$ ");
    assert!(tab.holds());
}

/// The same with a program that was over before spyc looked: the jar said that
/// it was in front of what it printed.
#[test]
fn what_follows_a_program_that_blinked_the_marks_waits() {
    let mut tab = Tab::new("bash");
    tab.prints("bash-3.2$ ");
    tab.enter();
    tab.fronts(JOB);
    tab.printed(&format!("{ON}{OFF}"));
    GONE.with(|gone| gone.borrow_mut().push(JOB));
    tab.runs(LATER, "sh-3.2$ ");
    assert!(tab.holds());
}

/// The same with that program over, too, before its output was read, the next of
/// the line in front by then. macOS's bash ran the lines
/// (`$BIN/blink; /bin/bash --norc`).
#[test]
fn what_follows_a_program_read_late_waits() {
    let gives_way = "zsh -c 'exec /bin/bash --norc'";
    let comes_first = "/bin/bash --norc; zsh";
    for shell in ["bash", "sh", "sudo -i", gives_way, comes_first] {
        let mut tab = Tab::new(shell);
        tab.prints("$ ");
        tab.enter();
        tab.fronts(LATER);
        tab.printed(&format!("{ON}{OFF}"));
        tab.prints("sh-3.2$ ");
        assert!(tab.holds(), "{shell}");
    }
}

/// The same with the shell back in front as the output was read: a program that
/// asks more than once doesn't make up for the lines the shell has read.
#[test]
fn what_a_shell_runs_after_a_program_that_asked_twice_waits() {
    let mut tab = Tab::new("bash");
    tab.prints("bash-3.2$ ");
    tab.enter();
    tab.prints(&format!("{ON}{OFF}{ON}{OFF}bash-3.2$ "));
    assert!(tab.holds(), "the shell");
    tab.enter();
    tab.runs(LATER, "sh-3.2$ ");
    assert!(tab.holds(), "what it runs next");
}

/// What a jar replays asks nothing now: a key typed meanwhile doesn't make
/// marks an editor had on then the shell's.
#[test]
fn a_replay_says_nothing_of_who_asked() {
    let (then, later) = (format!("{ON}editor"), format!("{OFF}bash-3.2$ "));
    let mut tab = Tab::taken_back("bash", then.len() + later.len());
    tab.prints(&then);
    tab.key('l');
    tab.prints(&later);
    crate::patience::until("the replay's end", Duration::from_millis(1), || {
        tab.pane.host.replay_ended()
    });
    assert!(tab.holds());
}

/// Marks a gone program left on stay nobody's in the pane that takes the tab
/// back, whose jar replays them as on.
#[test]
fn marks_left_on_are_nobodys_after_a_take_back() {
    let mut tab = Tab::new("bash");
    tab.prints("bash-3.2$ ");
    tab.runs(JOB, &format!("{ON}far$ "));
    tab.runs(SHELL, "reset by peer\r\nbash-3.2$ ");
    let knew = tab.pane.take_held_input();
    let mut next = Tab::taken_back("bash", ON.len());
    next.pane.carry_held_input(knew);
    next.prints(ON);
    crate::patience::until("the replay's end", Duration::from_millis(1), || {
        next.pane.host.replay_ended()
    });
    assert!(next.holds());
}

/// A password typed at `ssh` isn't a command typed ahead of the far prompt.
#[test]
fn a_password_typed_first_costs_no_chord() {
    let mut tab = Tab::new("ssh far");
    tab.prints("Password:");
    tab.enter();
    tab.pane.send_paste(LINES).unwrap();
    tab.prints(&format!("{ON}far$ "));
    assert!(tab.pane.lines_held().is_none());
    assert!(!tab.holds());
}

/// A shell that never asks isn't let in by what it ran, an editor or another
/// shell, however often.
#[test]
fn what_a_program_in_front_asked_for_says_nothing_of_its_shell() {
    let mut tab = Tab::new("bash");
    tab.prints("bash-3.2$ ");
    for job in [JOB, LATER] {
        tab.runs(job, &format!("{ON}editor"));
        assert!(!tab.holds(), "the editor is in front, its marks on");
        tab.key('q');
        tab.prints(OFF);
        tab.runs(SHELL, "bash-3.2$ ");
        assert!(tab.holds(), "the shell never asked");
        tab.key('l');
        assert!(tab.holds(), "nor does a key typed at it say that it did");
    }
}

/// Nor is what such a shell runs let in: another that never asks either.
#[test]
fn a_shell_run_from_one_that_never_asked_waits_as_well() {
    let mut tab = Tab::new("bash");
    tab.prints("bash-3.2$ ");
    tab.runs(JOB, "sh-3.2$ ");
    assert!(tab.holds());
}

/// One that was over before spyc looked names no asker, so its shell waits.
#[test]
fn a_program_gone_before_a_look_doesnt_let_its_shell_in() {
    let mut tab = Tab::new("bash");
    tab.prints(&format!("{ON}editor{OFF}bash-3.2$ "));
    tab.key('l');
    assert!(tab.holds());
}

/// The jar can name the shell ahead of the last output of what it ran: marks
/// still on there aren't the shell's, though a key is typed at that moment.
#[test]
fn marks_an_editor_is_about_to_turn_off_arent_its_shells() {
    let mut tab = Tab::new("bash");
    tab.runs(JOB, &format!("{ON}editor"));
    tab.key('q');
    tab.front(SHELL);
    tab.key('l');
    tab.prints(&format!("{OFF}bash-3.2$ "));
    assert!(tab.holds());
}

/// A shell that asked turns the marks off for what it runs: all of that gets
/// its pastes at once, as does the shell itself.
#[test]
fn a_shell_that_asked_never_meets_the_hold() {
    let mut tab = Tab::new("zsh");
    tab.prints(&format!("{ON}zsh% "));
    assert!(!tab.holds(), "at the prompt");
    tab.key('c');
    tab.prints(OFF);
    assert!(!tab.holds(), "as it reads its own input");
    tab.runs(JOB, "cat");
    assert!(!tab.holds(), "a program it runs");
    tab.runs(LATER, "the next of the same line");
    assert!(!tab.holds(), "the next");
    tab.runs(SHELL, &format!("{ON}zsh% "));
    tab.runs(JOB, &format!("{ON}editor"));
    tab.key('q');
    tab.prints(OFF);
    tab.front(SHELL);
    assert!(!tab.holds(), "back from an editor, before the prompt");
}

/// The same with its command typed ahead, so that the prompt had come and gone
/// before spyc looked, or before anything was typed at it.
#[test]
fn a_shell_with_a_command_typed_ahead_lets_that_have_its_paste() {
    let first = format!("{ON}zsh% cat{OFF}");
    let mut one_look = Tab::new("zsh");
    // The jar says who is in front ahead of the output it had read.
    one_look.runs(JOB, &first);
    assert!(!one_look.holds(), "in one look");
    let mut two = Tab::new("zsh");
    two.prints(&first);
    two.front(JOB);
    assert!(!two.holds(), "in two");
}

/// The same with that command seen in front first, its shell's asking read after:
/// a shell at its prompt asks before it runs anything. What the command may have
/// asked for itself, once it has printed or its shell's asking was read, lets
/// nothing in.
#[test]
fn an_asking_read_once_the_command_is_seen_in_front_is_the_shells() {
    let blink = format!("{ON}{OFF}");
    for text in [format!("{blink}running"), format!("zsh% {blink}")] {
        let mut tab = Tab::new("zsh");
        tab.enter();
        tab.prints("starting");
        tab.front(JOB);
        tab.prints(&text);
        assert!(!tab.holds(), "the shell's asking, in {text:?}");
    }
    let mut printed = Tab::new("zsh");
    printed.enter();
    printed.front(JOB);
    printed.prints("running");
    printed.prints(&blink);
    assert!(printed.holds(), "it had printed: the asking is its own");
    let mut asked = Tab::new("zsh");
    asked.enter();
    asked.enter();
    asked.prints(&blink);
    asked.front(JOB);
    asked.prints(&blink);
    assert!(asked.holds(), "the shell's asking had been read");
    let mut back = Tab::new("zsh");
    back.enter();
    back.front(JOB);
    back.runs(LATER, "running");
    back.front(JOB);
    back.prints(&blink);
    assert!(back.holds(), "what it ran had printed");
    let mut next = Tab::taken_back("zsh", 0);
    printed = Tab::new("zsh");
    printed.enter();
    printed.front(JOB);
    printed.prints("running");
    next.pane.carry_held_input(printed.pane.take_held_input());
    next.front(JOB);
    next.prints(&blink);
    assert!(next.holds(), "it had printed in the pane before");
    let mut never = Tab::new("bash");
    never.enter();
    never.front(JOB);
    never.prints(&blink);
    assert!(never.holds(), "that shell may never ask");
}

/// With no line typed the shell has run nothing from its prompt: what is in
/// front was run by its startup file, and the asking is its own.
#[test]
fn what_a_startup_file_runs_asks_for_itself() {
    let mut tab = Tab::new("zsh");
    tab.prints("starting");
    tab.front(JOB);
    tab.prints(&format!("{ON}{OFF}$ "));
    assert!(tab.holds());
}

/// What follows a command let in that way on its line isn't let in by it: a `sh`
/// at the far end or here, nor macOS's bash, though the command still runs.
#[test]
fn what_follows_a_command_let_in_by_its_first_output_waits() {
    for (far, silent) in [(false, true), (false, false), (true, false)] {
        let mut tab = if far {
            Tab::far("zsh")
        } else {
            Tab::new("zsh")
        };
        tab.enter();
        tab.front(JOB);
        tab.prints(&format!("{ON}{OFF}running"));
        assert!(!tab.holds(), "premise: far {far}");
        if silent {
            macoss_bash(&[LATER]);
        } else {
            macoss_bash(&[]);
            GONE.with(|gone| gone.borrow_mut().push(JOB));
        }
        tab.runs(LATER, "sh-3.2$ ");
        assert!(tab.holds(), "far {far}, macOS's bash {silent}");
    }
}

/// The last output of what a program ran, read with that program back in front:
/// it had printed before, whether the loop looked meanwhile or not.
#[test]
fn an_asking_after_a_programs_own_output_isnt_its_shells() {
    for far in [false, true] {
        for looked in [false, true] {
            let mut tab = if far {
                Tab::far("zsh")
            } else {
                Tab::new("zsh")
            };
            tab.enter();
            tab.runs(JOB, "$ ");
            tab.fronts(LATER);
            tab.printed("editor");
            if looked {
                tab.pane.drain_output();
                tab.front(JOB);
            } else {
                tab.fronts(JOB);
            }
            tab.prints(&format!("{ON}{OFF}$ "));
            assert!(tab.holds(), "far {far}, looked {looked}");
        }
    }
}

/// A tab an earlier spyc had: what is in front may have printed to that one.
#[test]
fn the_first_asking_after_a_take_back_isnt_the_shells() {
    started();
    let (jar, mut host) = host_in_fake_jar_at(SHELL, 0);
    host.had_an_earlier_spyc();
    let mut tab = Tab::around(jar, host, "zsh", 0);
    tab.front(JOB);
    tab.enter();
    tab.prints(&format!("{ON}{OFF}$ "));
    assert!(tab.holds());
}

/// Keys typed right behind the lines stay there: with the asking read, all goes
/// to the command at once, and before it, all waits, till the chord at the latest.
#[test]
fn keys_behind_lines_for_a_command_typed_ahead_keep_their_place() {
    let blink = format!("{ON}zsh% cat{OFF}");
    for read_first in [true, false] {
        let mut tab = Tab::new("zsh");
        tab.enter();
        tab.prints("starting");
        tab.front(JOB);
        if read_first {
            tab.prints(&blink);
        }
        tab.pane.send_paste(LINES).unwrap();
        tab.key('k');
        tab.pane.send_paste(LINES).unwrap();
        if read_first {
            assert_eq!(tab.sent(), format!("\r{LINES}k{LINES}z"));
            continue;
        }
        tab.prints(&blink);
        tab.prints("reading");
        assert!(tab.pane.lines_held().is_some(), "sent to the command");
        tab.runs(SHELL, &format!("{ON}zsh% "));
        tab.pane.send_held_lines();
        assert_eq!(tab.sent(), format!("\r{MARKED}k{MARKED}z"));
    }
}

/// A shell that isn't the tab's own program (`su`, `sudo -i`) is known by its
/// group in the same way.
#[test]
fn a_shell_in_a_group_of_its_own_is_known_by_it() {
    let mut tab = Tab::new("sudo -i");
    tab.prints("Password:");
    tab.runs(JOB, &format!("{ON}zsh% "));
    tab.key('c');
    tab.prints(OFF);
    tab.runs(LATER, "cat");
    assert!(!tab.holds(), "what the inner shell runs");
    tab.front(JOB);
    assert!(!tab.holds(), "the inner shell");
    tab.runs(SHELL, "bash-3.2$ ");
    assert!(tab.holds(), "the outer one, which never asked");
}

/// Who asked goes on to the pane that takes the tab back.
#[test]
fn who_asked_is_known_to_the_pane_that_takes_the_tab_back() {
    for (command, shell_asks) in [("bash", false), ("zsh", true)] {
        let mut tab = Tab::new(command);
        tab.prints(if shell_asks { ON } else { "$ " });
        tab.key('v');
        tab.runs(JOB, &format!("{ON}editor"));
        tab.key('q');
        tab.prints(OFF);
        tab.front(SHELL);
        let knew = tab.pane.take_held_input();
        let mut next = Tab::new(command);
        next.pane.carry_held_input(knew);
        next.prints("read on");
        assert_eq!(next.holds(), !shell_asks, "{command}");
    }
}

/// Without a jar the worker asks the PTY who is in front as it reads what asks,
/// not the loop once it looks.
#[test]
fn an_asking_on_a_pty_of_spycs_own_is_by_who_was_in_front() {
    let dir = tempfile::tempdir().unwrap();
    let asks = "sh -c \"printf '\\033[?2004hready'; exec cat\"";
    let wake: super::PaneWake = Arc::new(|| {});
    let context = dir.path().join("context");
    let pane = Pane::spawn(asks, 24, 80, dir.path(), &context, wake).unwrap();
    crate::patience::until("the marks asked for", Duration::from_millis(1), || {
        pane.bracketed_paste_enabled()
    });
    let (askings, _) = pane.modes.take_askings();
    assert!(pane.process_id().is_some());
    assert_eq!(askings.last().unwrap().group, pane.process_id());
}

/// A shell's prompt come and gone for `cat`, which reads now.
fn runs_cat() -> String {
    format!("{ON}zsh% cat{OFF}\r\nreading")
}

/// What a zsh's tab knew that had `last` in front as its connection went.
fn knew_of_a_zsh(last: u32) -> super::send::HeldInput {
    let mut tab = Tab::new("zsh");
    tab.prints(&format!("{ON}zsh% "));
    tab.key('c');
    if last != SHELL {
        tab.prints(OFF);
        tab.runs(last, "reading");
    }
    tab.pane.take_held_input()
}

/// Two lines pasted in a tab taken back whose `replay` is read, but its end not
/// noted yet: held, whoever `front`, if the jar has named it, is. Then the end
/// is noted, and the loop hasn't looked.
fn pasted_before_the_end(
    command: &str,
    replay: &str,
    front: Option<u32>,
    knew: Option<super::send::HeldInput>,
) -> Tab {
    started();
    let (mut jar, host) = host_in_fake_jar_at(SHELL, replay.len() as u64);
    let sink = host.snapshot_sink().expect("a jar has a snapshot sink");
    let note = sink.hold_replay_note();
    let mut pane = Pane::adopt(host, PaneEngine::new(24, 80, 100), Arc::new(|| {}));
    pane.guard_pastes(command);
    if let Some(knew) = knew {
        pane.carry_held_input(knew);
    }
    if let Some(front) = front {
        jar.send(&Msg::Foreground { pgid: front });
    }
    jar.send(&Msg::Output {
        offset: 0,
        bytes: replay.as_bytes().to_vec(),
    });
    let offset = replay.len() as u64;
    let mut tab = Tab { jar, pane, offset };
    crate::patience::until("the replay read", Duration::from_millis(1), || {
        tab.pane.parser_gen.load(Ordering::Acquire) > 0
    });
    tab.pane.drain_output();
    let early = !tab.pane.host.replay_ended() && tab.pane.foreground_pgrp() == front;
    tab.pane.send_paste(LINES).unwrap();
    let held = tab.pane.holds_a_paste();
    note.go_on();
    assert!(early && held, "premise: held as the end isn't noted");
    crate::patience::until("the end noted", Duration::from_millis(1), || {
        // The note's own publish is in, for `printed` to count from.
        tab.pane.host.replay_ended() && tab.pane.parser_gen.load(Ordering::Acquire) > 1
    });
    tab
}

/// The lines wait, till the shell in front is at its prompt.
#[track_caller]
fn waits_for_the_shells_prompt(mut tab: Tab, what: &str) {
    assert!(tab.pane.lines_held().is_some(), "{what}: they went");
    tab.runs(SHELL, &format!("{ON}zsh% "));
    assert_eq!(tab.sent(), format!("{MARKED}z"), "{what}");
}

/// The loop doesn't look between the paste and the command typed ahead: that
/// isn't who the lines were pasted at (#2635).
#[test]
fn a_late_look_gives_no_lines_to_the_command_typed_ahead() {
    let mut tab = pasted_before_the_end("zsh", "up soon", Some(SHELL), None);
    tab.fronts(JOB);
    tab.prints(&format!("{ON}zsh% cat{OFF}"));
    waits_for_the_shells_prompt(tab, "cat is in front");
}

/// Pasted at a program that is still in front: it goes at once, whether the jar
/// had named that program by then or the pane before knew of it.
#[test]
fn lines_pasted_at_a_program_that_is_still_in_front_go_at_once() {
    for named in [true, false] {
        let (front, knew) = if named {
            (Some(JOB), None)
        } else {
            (None, Some(knew_of_a_zsh(JOB)))
        };
        let mut tab = pasted_before_the_end("zsh", &runs_cat(), front, knew);
        tab.front(JOB);
        assert!(tab.pane.lines_held().is_none(), "named {named}");
        assert_eq!(tab.sent(), format!("{LINES}z"), "named {named}");
    }
}

/// Pasted at a program that is over since: the shell doesn't run them, though
/// it has asked before.
#[test]
fn lines_pasted_at_a_program_that_is_over_wait_at_its_shell() {
    let knew = knew_of_a_zsh(JOB);
    let mut tab = pasted_before_the_end("zsh", &runs_cat(), Some(JOB), Some(knew));
    GONE.with(|gone| gone.borrow_mut().push(JOB));
    tab.runs(SHELL, "\r\n");
    waits_for_the_shells_prompt(tab, "the shell");
}

/// Nor does what follows that program, whether it is told apart by its number or
/// only by when it started.
#[test]
fn lines_pasted_at_a_program_arent_for_the_next() {
    for next in [LATER, JOB] {
        let knew = knew_of_a_zsh(JOB);
        let mut tab = pasted_before_the_end("zsh", &runs_cat(), Some(JOB), Some(knew));
        STARTS.with(|s| s.borrow_mut().insert(next, 9));
        tab.runs(next, "sh-3.2$ ");
        waits_for_the_shells_prompt(tab, &format!("{next} came later"));
    }
}

/// Pasted at a shell that has asked: they are for its prompt, not for what it
/// ran meanwhile, marks or not.
#[test]
fn lines_pasted_at_a_shell_arent_for_what_it_runs_next() {
    for text in ["reading".to_owned(), format!("{ON}editor")] {
        let knew = knew_of_a_zsh(SHELL);
        let replay = format!("{ON}zsh% ");
        let mut tab = pasted_before_the_end("zsh", &replay, Some(SHELL), Some(knew));
        tab.fronts(JOB);
        tab.prints(&format!("cat{OFF}"));
        tab.prints(&text);
        assert!(tab.pane.lines_held().is_some(), "{text:?}");
        tab.prints(OFF);
        waits_for_the_shells_prompt(tab, "cat or an editor");
    }
}

/// The same for a zsh typed ahead in a bash that never asks: its marks don't
/// have it take lines pasted at the bash.
#[test]
fn lines_pasted_at_a_bash_arent_for_a_zsh_typed_ahead() {
    let mut tab = Tab::new("bash");
    tab.prints("bash-3.2$ ");
    tab.enter();
    tab.pane.send_paste(LINES).unwrap();
    tab.runs(JOB, &format!("{ON}zsh% "));
    assert!(tab.pane.lines_held().is_some(), "the zsh got them");
    tab.runs(SHELL, "bash-3.2$ ");
    assert!(tab.pane.send_held_lines().is_some());
    assert_eq!(tab.sent(), format!("\r{LINES}z"));
}

/// Nobody can say who was in front: they are held as for a shell, also from the
/// program that is named first.
#[test]
fn lines_pasted_at_nobody_known_are_held_as_for_a_shell() {
    let mut tab = pasted_before_the_end("zsh", &runs_cat(), None, None);
    tab.front(JOB);
    waits_for_the_shells_prompt(tab, "cat, named after");
}

/// What is typed as a tab starts, at a shell landed `ago`: `keys`, each a key
/// or an Enter, or by its byte `^c` or `^j`, or for a tab a `Ctrl+Tab`, which waits
/// 10 s for the kitty flags; then two lines.
fn typed_ahead(tab: &mut Tab, keys: &str, ago: Duration) {
    use super::early::{Early, Landed};
    let mut held = super::send::HeldInput::default();
    for c in keys.chars() {
        let key = match c {
            '\r' => KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            '\n' => KeyEvent::new(KeyCode::Char('j'), KeyModifiers::CONTROL),
            '\x03' => KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
            '\t' => KeyEvent::new(KeyCode::Tab, KeyModifiers::CONTROL),
            c => KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE),
        };
        held.held.push_back(super::send::Held::Key(key));
    }
    (held.held).push_back(super::send::Held::Paste(LINES.into(), None));
    let of = Landed {
        agent: false,
        resuming: false,
    };
    tab.pane.take_early(held, of);
    let (landed, _) = tab.pane.early.unwrap();
    tab.pane.early = Some((landed.checked_sub(ago).unwrap(), Early::new(of, false)));
    tab.pane.drain_output();
}

/// No wait's end sends early lines to a shell that hasn't asked for marks: the
/// keys before them go, and the lines wait for the shell or the chord.
#[test]
fn early_lines_never_go_unmarked_by_a_waits_end() {
    let mut tab = Tab::new("bash");
    typed_ahead(&mut tab, "k", Duration::from_secs(3600));
    assert!(tab.pane.lines_held().is_some(), "they went");
    assert_eq!(tab.pane.held_until(), None, "they wake the loop");
    tab.pane.send_held_lines().unwrap();
    assert_eq!(tab.sent(), format!("k{LINES}z"));
    let mut tab = Tab::new("zsh");
    typed_ahead(&mut tab, "k", Duration::from_secs(3600));
    tab.prints(&format!("{ON}zsh% "));
    assert_eq!(tab.sent(), format!("k{MARKED}z"));
}

/// Early lines behind a command are for the prompt after it, though both could
/// go at the first: the command would read them.
#[test]
fn early_lines_behind_a_command_wait_for_the_prompt_after_it() {
    let mut tab = Tab::new("zsh");
    typed_ahead(&mut tab, "cat\r", Duration::ZERO);
    tab.prints(&format!("{ON}zsh% "));
    assert!(tab.pane.lines_held().is_some(), "sent with the command");
    tab.prints(OFF);
    tab.runs(JOB, "reading");
    assert!(tab.pane.lines_held().is_some(), "sent to the command");
    tab.runs(SHELL, &format!("{ON}zsh% "));
    assert_eq!(tab.sent(), format!("cat\r{MARKED}z"));
}

/// The same behind more commands than one: the lines wait for the prompt after
/// the last of them, whoever is in front as each goes (#2779).
#[test]
fn early_lines_behind_two_commands_wait_for_the_prompt_after_the_last() {
    for keys in ["true\rcat\r", "true\rtrue\rcat\r"] {
        let mut tab = Tab::new("zsh");
        typed_ahead(&mut tab, keys, Duration::ZERO);
        let commands = keys.matches('\r').count();
        for command in 0..commands {
            tab.prints(&format!("{ON}zsh% "));
            assert!(tab.pane.lines_held().is_some(), "{keys:?}: at {command}");
            tab.prints(OFF);
            tab.runs(JOB, "reading");
            assert!(tab.pane.lines_held().is_some(), "{keys:?}: to {command}");
            tab.fronts(SHELL);
        }
        tab.prints(&format!("{ON}zsh% "));
        assert_eq!(tab.sent(), format!("{keys}{MARKED}z"));
    }
}

/// The wait of what was typed early is over, and the loop has looked.
fn early_wait_over(tab: &mut Tab) {
    let (landed, early) = tab.pane.early.unwrap();
    tab.pane.early = Some((landed.checked_sub(Duration::from_hours(1)).unwrap(), early));
    tab.pane.drain_output();
}

/// Nor before a command that went before the shell had asked for anything is read:
/// the prompt that asks first is that one's.
#[test]
fn early_lines_wait_behind_commands_sent_before_and_after_the_first_prompt() {
    let mut tab = Tab::new("zsh");
    typed_ahead(&mut tab, "true\r\tcat\r", Duration::from_secs(2));
    tab.printed(&format!("{ON}zsh% "));
    early_wait_over(&mut tab);
    assert!(tab.pane.lines_held().is_some(), "at the first command's");
    tab.prints(OFF);
    tab.runs(JOB, "true");
    tab.runs(SHELL, &format!("{ON}zsh% "));
    assert!(tab.pane.lines_held().is_some(), "at the second's");
    tab.prints(OFF);
    tab.runs(JOB, "reading");
    tab.runs(SHELL, &format!("{ON}zsh% "));
    let sent = tab.sent();
    assert!(sent.starts_with("true\r"), "{sent:?}");
    assert!(sent.ends_with(&format!("cat\r{MARKED}z")), "{sent:?}");
}

/// Lines pasted at a prompt with its marks on, behind a command that still waits, are
/// for the prompt after it as well.
#[test]
fn lines_pasted_at_a_prompt_wait_behind_a_command_still_held() {
    use super::early::{Early, Landed};
    use super::send::{Held, HeldInput};
    let mut tab = Tab::new("zsh");
    tab.prints(&format!("{ON}zsh% "));
    let mut held = HeldInput::default();
    for (code, mods) in [
        (KeyCode::Tab, KeyModifiers::CONTROL),
        (KeyCode::Char('w'), KeyModifiers::NONE),
        (KeyCode::Enter, KeyModifiers::NONE),
    ] {
        held.held.push_back(Held::Key(KeyEvent::new(code, mods)));
    }
    let of = Landed {
        agent: false,
        resuming: false,
    };
    tab.pane.take_early(held, of);
    let (landed, _) = tab.pane.early.unwrap();
    tab.pane.early = Some((landed, Early::new(of, false)));
    tab.pane.send_paste(LINES).unwrap();
    early_wait_over(&mut tab);
    assert!(tab.pane.lines_held().is_some(), "sent with the command");
    tab.prints(OFF);
    tab.runs(JOB, "reading");
    assert!(tab.pane.lines_held().is_some(), "sent to the command");
    tab.runs(SHELL, &format!("{ON}zsh% "));
    let sent = tab.sent();
    assert!(sent.ends_with(&format!("w\r{MARKED}z")), "{sent:?}");
}

/// A `^j` runs what stands on the line as an Enter does, and a shell asks once
/// more for a `^c`, which runs nothing.
#[test]
fn early_lines_wait_behind_a_command_run_by_ctrl_j_and_behind_a_ctrl_c() {
    for (keys, prompts) in [("cat\n", 1), ("\x03cat\r", 2)] {
        let mut tab = Tab::new("zsh");
        typed_ahead(&mut tab, keys, Duration::ZERO);
        for prompt in 0..prompts {
            tab.prints(&format!("{ON}zsh% "));
            assert!(tab.pane.lines_held().is_some(), "{keys:?}: at {prompt}");
            tab.prints(OFF);
        }
        tab.runs(JOB, "reading");
        assert!(tab.pane.lines_held().is_some(), "{keys:?}: to the command");
        tab.runs(SHELL, &format!("{ON}zsh% "));
        assert_eq!(tab.sent(), format!("{keys}{MARKED}z"));
    }
}

/// Typing that stopped goes on by a `^c`, not by that key let go: the one pressed
/// may have found no room either.
#[test]
fn letting_go_of_an_interrupt_starts_no_typing_that_stopped() {
    let mut tab = Tab::new("cat");
    tab.pane.stop_typing(1);
    let ctrl_c = |kind| KeyEvent::new_with_kind(KeyCode::Char('c'), KeyModifiers::CONTROL, kind);
    tab.pane.send_key(ctrl_c(KeyEventKind::Release)).unwrap();
    let key = KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE);
    assert!(tab.pane.send_key(key).is_err(), "it goes on");
    tab.pane.send_key(ctrl_c(KeyEventKind::Press)).unwrap();
    assert_eq!(tab.sent(), "\x03z");
}

/// Typing that stopped is still stopped in the pane that takes the tab back: what comes
/// next belongs to the text that was cut.
#[test]
fn typing_that_stopped_stays_so_in_the_pane_that_takes_the_tab_back() {
    let (mut lapsed, mut tab) = (Tab::new("cat"), Tab::new("cat"));
    lapsed.pane.stop_typing(1);
    tab.pane.carry_held_input(lapsed.pane.take_held_input());
    let key = |c, mods| KeyEvent::new(KeyCode::Char(c), mods);
    let more = tab.pane.send_key(key('x', KeyModifiers::NONE));
    assert!(more.is_err(), "it goes on");
    assert!(tab.pane.send_paste("more").is_err(), "a paste goes on");
    (tab.pane.send_key(key('c', KeyModifiers::CONTROL))).unwrap();
    assert_eq!(tab.sent(), "\x03z");
}

/// A tab that holds lines from its start stops the typing at the most it holds. A
/// `^c` would only wait behind them, so what is said names the chord that starts it
/// again, and that does.
#[test]
fn typing_past_what_a_starting_tab_holds_goes_on_once_that_is_dropped() {
    let mut tab = Tab::new("zsh");
    typed_ahead(&mut tab, "", Duration::ZERO);
    let nearly = vec![b'x'; (1 << 20) - LINES.len() - 2];
    tab.pane.send_bytes(&nearly).unwrap();
    tab.key('a');
    tab.key('b');
    let key = |c, mods| KeyEvent::new(KeyCode::Char(c), mods);
    for (c, mods) in [
        ('x', KeyModifiers::NONE),
        ('c', KeyModifiers::CONTROL),
        ('y', KeyModifiers::NONE),
    ] {
        let said = tab.pane.send_key(key(c, mods)).unwrap_err().to_string();
        assert!(said.contains("^a Del") && !said.contains("^c"), "{said}");
    }
    assert!(tab.pane.drop_held_lines().is_some());
    tab.prints(&format!("{ON}zsh% "));
    assert_eq!(tab.sent(), "z");
}

/// Lines behind commands wait too at a shell that asks before spyc first looks: its
/// marks are on for the first command, not for them.
#[test]
fn early_lines_behind_a_command_wait_though_the_shell_asked_first() {
    let mut tab = Tab::new("zsh");
    tab.prints(&format!("{ON}zsh% "));
    typed_ahead(&mut tab, "true\rcat\r", Duration::ZERO);
    assert!(tab.pane.lines_held().is_some(), "at the first prompt");
    for _ in 0..2 {
        tab.prints(OFF);
        tab.runs(JOB, "reading");
        assert!(tab.pane.lines_held().is_some(), "to a command");
        tab.fronts(SHELL);
        tab.printed(&format!("{ON}zsh% "));
    }
    assert_eq!(tab.sent(), format!("true\rcat\r{MARKED}z"));
}

/// On another host a group goes by its number there, and nothing is asked of
/// this machine's process of that number: lines wait for the shell, and go to it
/// marked once it asks.
#[test]
fn a_shell_on_another_host_gets_its_lines_once_it_asks() {
    let mut tab = Tab::far("bash");
    tab.pane.send_paste(LINES).unwrap();
    assert!(tab.pane.lines_held().is_some(), "sent at once");
    tab.prints(&format!("{ON}bash$ "));
    assert!(tab.pane.lines_held().is_none(), "not sent at its prompt");
    assert_eq!(tab.sent(), format!("{MARKED}z"));
    // Its own marks are off for what it runs, which gets its lines as they are.
    tab.prints(OFF);
    tab.runs(JOB, "reading");
    assert!(!tab.holds());
}

/// Lines pasted at a shell run there from the tab's own are for that one, known by
/// its number: they go in once it asks.
#[test]
fn a_shell_run_from_another_on_its_host_gets_the_lines_pasted_at_it() {
    let mut tab = Tab::far("bash");
    tab.runs(JOB, "starting");
    tab.pane.send_paste(LINES).unwrap();
    assert!(tab.pane.lines_held().is_some(), "sent at once");
    tab.prints(&format!("{ON}zsh% "));
    assert!(tab.pane.lines_held().is_none(), "not sent at its prompt");
    assert_eq!(tab.sent(), format!("{MARKED}z"));
}

/// Pasted at a program that is over, or out of sight on another host, as an editor
/// is in front with its marks on: they wait for the tab's shell.
#[test]
fn an_editor_gets_no_lines_pasted_at_what_was_there_before_it() {
    for far in [true, false] {
        let mut tab = if far {
            Tab::far("bash")
        } else {
            Tab::new("bash")
        };
        tab.runs(JOB, "starting");
        tab.pane.send_paste(LINES).unwrap();
        assert!(tab.pane.lines_held().is_some(), "premise, far: {far}");
        GONE.with(|gone| gone.borrow_mut().push(JOB));
        tab.runs(LATER, &format!("{ON}editing"));
        assert!(tab.pane.lines_held().is_some(), "to the editor, far: {far}");
        tab.prints(OFF);
        tab.runs(SHELL, &format!("{ON}bash$ "));
        assert_eq!(tab.sent(), format!("{MARKED}z"), "far: {far}");
    }
}

/// Marks that an editor there asked for, on or left on, let nothing into the
/// shell it was run from, nor into what that runs next.
#[test]
fn an_editors_marks_on_another_host_arent_its_shells() {
    for left_on in [true, false] {
        let mut tab = Tab::far("bash");
        tab.runs(JOB, &format!("{ON}editing"));
        assert!(!tab.holds(), "the editor asked");
        if !left_on {
            tab.prints(OFF);
        }
        tab.runs(SHELL, "bash$ ");
        assert!(tab.holds(), "to the shell, left on: {left_on}");
        tab.runs(LATER, "reading");
        assert!(tab.holds(), "to what it runs, left on: {left_on}");
    }
}

/// Lines pasted at the shell there stay for it while an editor is in front.
#[test]
fn lines_for_a_shell_on_another_host_never_go_to_what_it_runs() {
    let mut tab = Tab::far("bash");
    tab.pane.send_paste(LINES).unwrap();
    tab.runs(JOB, &format!("{ON}editing"));
    assert!(tab.pane.lines_held().is_some(), "sent to the editor");
}

/// An editor there that has gone before its shell is seen again let nothing into
/// what that runs next.
#[test]
fn an_editor_out_of_sight_on_another_host_lets_nothing_in() {
    let mut tab = Tab::far("bash");
    tab.runs(JOB, &format!("{ON}editing"));
    assert!(!tab.holds(), "the editor asked");
    tab.runs(LATER, "reading");
    assert!(tab.holds(), "to what came after it");
}

/// A long line for the shell there waits while what that runs is in front, which
/// has its own at once.
#[test]
fn a_long_line_on_another_host_waits_for_the_shell_it_was_pasted_at() {
    use super::send::Held;
    let mut tab = Tab::far("bash");
    tab.prints(&format!("{ON}bash$ "));
    let long = "x".repeat(5000);
    let for_the_shell = Held::Paste(long.clone().into(), tab.pane.pasted_at());
    tab.runs(JOB, "reading");
    let for_the_job = Held::Paste(long.into(), tab.pane.pasted_at());
    for (front, waits) in [(JOB, true), (SHELL, false)] {
        tab.fronts(front);
        tab.pane.look_at_the_line(Some(&for_the_shell));
        let line = |held| tab.pane.waits_for_the_line(held);
        assert_eq!(line(&for_the_shell), waits, "{front} in front");
        assert!(!line(&for_the_job), "{front} in front");
    }
}

/// `groups` are macOS's bash, at a prompt, from now on.
fn macoss_bash(groups: &[u32]) {
    SILENT.with(|silent| *silent.borrow_mut() = groups.to_vec());
}

/// macOS's bash never asks, so that the zsh it is run from did says nothing of
/// it. Lines pasted there wait, and are put on the zsh's prompt once that is back.
#[test]
fn a_macos_bash_run_from_a_zsh_holds_a_paste() {
    let mut tab = Tab::new("zsh");
    tab.prints(&format!("{ON}zsh% "));
    tab.key('b');
    tab.prints(OFF);
    macoss_bash(&[JOB]);
    tab.runs(JOB, "bash-3.2$ ");
    assert!(tab.holds());
    tab.pane.send_paste(LINES).unwrap();
    tab.prints("still there");
    assert!(tab.pane.lines_held().is_some(), "looked at again");
    tab.runs(LATER, "cat, run by the bash");
    assert!(tab.pane.lines_held().is_some(), "sent to what it runs");
    tab.runs(SHELL, &format!("{ON}zsh% "));
    assert_eq!(tab.sent(), format!("b{MARKED}z"));
    assert!(!tab.holds(), "the zsh");
}

/// `exec bash` keeps the zsh's group, and `exec zsh` typed there the bash's.
#[test]
fn a_macos_bash_that_takes_a_zshs_place_holds_a_paste() {
    let mut tab = Tab::new("zsh");
    tab.prints(&format!("{ON}zsh% "));
    tab.key('e');
    macoss_bash(&[SHELL]);
    tab.prints(&format!("{OFF}bash-3.2$ "));
    assert!(tab.holds(), "the bash");
    tab.pane.send_paste(LINES).unwrap();
    macoss_bash(&[]);
    tab.prints(&format!("{ON}zsh% "));
    assert_eq!(tab.sent(), format!("e{MARKED}z"), "a zsh again");
}

/// Marks left on by a program that is over before its output is read, with the
/// next of its line in front (`killed; /bin/bash --norc`). Let in by the
/// chord, that bash gets the lines without marks, which it would run.
#[test]
fn marks_read_late_arent_the_macos_bash_in_front() {
    let mut tab = Tab::new("bash");
    macoss_bash(&[SHELL, LATER]);
    tab.prints("bash-3.2$ ");
    tab.enter();
    tab.runs(LATER, &format!("{ON}sh-3.2$ "));
    assert!(tab.holds());
    tab.pane.send_paste(LINES).unwrap();
    assert!(tab.pane.send_held_lines().is_some());
    assert_eq!(tab.sent(), format!("\r{LINES}z"));
}

/// Two such programs, a line each, with the shell back in front: neither a new
/// paste nor lines that wait are for it.
#[test]
fn marks_left_on_twice_arent_the_macos_bash_behind_them() {
    let mut tab = Tab::new("bash");
    macoss_bash(&[SHELL]);
    tab.prints("bash-3.2$ ");
    tab.pane.send_paste(LINES).unwrap();
    for time in 1..=3 {
        tab.prints(&format!("{ON}Killed: 9\r\nbash-3.2$ "));
        assert!(tab.pane.lines_held().is_some(), "waiting, time {time}");
    }
    assert!(tab.pane.drop_held_lines().is_some());
    assert!(tab.holds());
}

/// Marks left on, the tab then taken by a spyc that was told nothing of it.
#[test]
fn marks_a_jar_replays_as_on_arent_the_macos_bash_in_front() {
    macoss_bash(&[SHELL]);
    let mut next = Tab::taken_back("bash", ON.len());
    next.prints(ON);
    crate::patience::until("the replay's end", Duration::from_millis(1), || {
        next.pane.host.replay_ended()
    });
    assert!(next.holds());
}
