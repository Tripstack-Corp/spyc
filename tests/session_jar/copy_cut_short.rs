//! A spyc that ends, or is killed, while its `c` runs: what is left where the copy
//! was going.

use super::copied_in::copy_asks::agree_to_replace;
use super::read_back::{SPYC, a_frame_shows, pauses, wait_shown};
use super::*;
use rustix::process::Signal;

const POINT: &str = "copy.made";
const OLD: &str = "the old one\n";
const NEW: &str = "the new one\n";

fn names(dir: &Path) -> Vec<String> {
    let there = std::fs::read_dir(dir).unwrap();
    let mut names: Vec<_> = there
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// A project with `big.txt` and `other.txt`, and in its `dest` a `big.txt` too.
fn project() -> (Dirs, PathBuf) {
    let dirs = Dirs::new();
    let dest = dirs.project.join("dest");
    std::fs::create_dir(&dest).unwrap();
    std::fs::write(dest.join("big.txt"), OLD).unwrap();
    std::fs::write(dirs.project.join("big.txt"), NEW).unwrap();
    std::fs::write(dirs.project.join("other.txt"), NEW).unwrap();
    (dirs, dest)
}

fn started(dirs: &Dirs, env: &[(&str, &Path)]) -> Attached {
    let spyc = Attached::start_program(dirs, Path::new(SPYC), &[], env);
    spyc.wait_drawn(&dirs.mark());
    spyc
}

/// A spyc whose `c` of `big.txt` over the one in `dest` has its file copied, and
/// not yet in place. Told to end, it waits for the copy's folder to go, however long
/// that takes.
fn copying(dirs: &Dirs) -> (Attached, spyc_jar::pause::Gate) {
    let pauses = pauses(dirs, POINT);
    let env: &[(&str, &Path)] = &[
        ("SPYC_PAUSE", Path::new(POINT)),
        ("SPYC_PAUSE_DIR", &pauses),
        ("SPYC_END_UNTIMED", Path::new("1")),
    ];
    let spyc = started(dirs, env);
    let held = copies(dirs, &spyc, &pauses);
    (spyc, held)
}

/// `c` of `big.txt` typed in `spyc` and agreed to, held at [`POINT`] in `pauses`.
fn copies(dirs: &Dirs, spyc: &Attached, pauses: &Path) -> spyc_jar::pause::Gate {
    // Folders are listed first.
    spyc.type_keys(b"j");
    eventually("on the file", || dirs.context_shows("big.txt"));
    spyc.type_keys(b"cdest\r");
    agree_to_replace(spyc);
    held_at(pauses.join(POINT))
}

/// The folder a copy to `dest` is made in, beside what else is there.
fn made_in(dest: &Path) -> Option<PathBuf> {
    let there = names(dest).into_iter();
    let mut apart = there.filter(|name| name.starts_with(".spyc-copy-"));
    apart.next().map(|name| dest.join(name))
}

fn only_the_old_file(dest: &Path) {
    assert_eq!(names(dest), ["big.txt"], "beside the old file");
    assert_eq!(std::fs::read_to_string(dest.join("big.txt")).unwrap(), OLD);
}

/// A spyc given `signal` in the middle of its `c`, and gone.
fn signalled(signal: Signal) -> (Dirs, PathBuf) {
    let (dirs, dest) = project();
    let (mut spyc, _held) = copying(&dirs);
    assert!(made_in(&dest).is_some(), "premise");
    send_signal(spyc.child.process_id().expect("its pid"), signal);
    let _ = spyc.exit();
    (dirs, dest)
}

#[test]
fn a_quit_takes_its_copys_folder_along() {
    let (dirs, dest) = project();
    let (mut spyc, _held) = copying(&dirs);
    assert!(made_in(&dest).is_some(), "premise");
    spyc.quit_spyc();
    only_the_old_file(&dest);
}

#[test]
fn a_closed_terminal_takes_its_copys_folder_along() {
    only_the_old_file(&signalled(Signal::HUP).1);
}

#[test]
fn a_terminated_spyc_takes_its_copys_folder_along() {
    only_the_old_file(&signalled(Signal::TERM).1);
}

/// What `^d` in a plain spyc says of a copy, which doesn't go with the session.
const CUT_SHORT: &str = "is still running and would be cut short";

/// `^d` in a plain spyc hands the session over and its process ends, the copy with
/// it: it asks, and with a no the copy goes on.
#[test]
fn a_detach_asks_and_a_no_lets_the_copy_finish() {
    let (dirs, dest) = project();
    let (mut spyc, held) = copying(&dirs);
    spyc.type_keys(b"\x04");
    wait_shown(&spyc, "it asks", CUT_SHORT);
    let asked = spyc.text().len();
    spyc.type_keys(b"n");
    // A key clears what is said, so the copy's word comes only once this one is in.
    eventually("the question goes", || {
        a_frame_shows(&spyc.text(), asked, "Enter open")
    });
    drop(held);
    wait_shown(&spyc, "the copy is done", "copied 1 item");
    assert_eq!(names(&dest), ["big.txt"]);
    assert_eq!(std::fs::read_to_string(dest.join("big.txt")).unwrap(), NEW);
    spyc.quit_spyc();
}

#[test]
fn a_detach_agreed_to_takes_its_copys_folder_along() {
    let (dirs, dest) = project();
    let _sessions = EndSessions(&dirs);
    let (mut spyc, _held) = copying(&dirs);
    assert!(made_in(&dest).is_some(), "premise");
    spyc.type_keys(b"\x04");
    wait_shown(&spyc, "it asks", CUT_SHORT);
    spyc.type_keys(b"y");
    assert!(spyc.exit().success(), "{:?}", spyc.text());
    only_the_old_file(&dest);
}

/// `spyc attach -d` would end the copy too, and who types it can't see that it
/// runs: it is refused, naming the copy, which goes on.
#[test]
fn a_takeover_is_refused_while_a_copy_runs_and_names_it() {
    let (dirs, dest) = project();
    let _sessions = EndSessions(&dirs);
    let pauses = pauses(&dirs, POINT);
    let env: &[(&str, &Path)] = &[
        ("SPYC_PAUSE", Path::new(POINT)),
        ("SPYC_PAUSE_DIR", &pauses),
    ];
    let mut old = never_detached::plain(&dirs, env);
    let held = copies(&dirs, &old.term, &pauses);
    let said = never_detached::refused_there(&dirs, &["attach", "-d", &old.name]);
    assert!(
        said.contains("the copy to ") && said.contains(CUT_SHORT),
        "{said:?}"
    );
    old.assert_stayed(&dirs);
    drop(held);
    wait_shown(&old.term, "the copy is done", "copied 1 item");
    assert_eq!(std::fs::read_to_string(dest.join("big.txt")).unwrap(), NEW);
    old.term.quit_spyc();
}

/// #2785: `spyc shutdown` names the copy and the editor open over the file list
/// before it asks, and a no leaves both be; with `-y` it names them and ends them.
#[test]
fn a_shutdown_names_the_copy_and_the_open_editor_it_ends() {
    let (dirs, dest) = project();
    std::fs::remove_file(dest.join("big.txt")).unwrap();
    let script = dirs.home.join("editor");
    std::fs::write(&script, ": > \"$0.open\"\nexec cat\n").unwrap();
    let editor = PathBuf::from(format!("/bin/sh {}", script.display()));
    let pauses = pauses(&dirs, POINT);
    let env: &[(&str, &Path)] = &[
        ("SPYC_PAUSE", Path::new(POINT)),
        ("SPYC_PAUSE_DIR", &pauses),
        ("EDITOR", &editor),
    ];
    let jar = Jar::start_env(&dirs, session_socket(&dirs, NAME), env);
    keep_token(&dirs, NAME);
    jar.wait_for_spyc();
    let terminal = Terminal::attach(&jar, (30, 100), PLAIN);
    terminal.wait_for("the session drawn", NAME);
    terminal.type_keys(b"j");
    eventually("on the file", || dirs.context_shows("big.txt"));
    terminal.type_keys(b"cdest\r");
    let _held = held_at_showing(pauses.join(POINT), || terminal.text());
    terminal.type_keys(b"V");
    eventually("the editor is open", || {
        dirs.home.join("editor.open").exists()
    });

    let names_both = |said: &str| {
        said.contains("the copy to ")
            && said.contains(CUT_SHORT)
            && said.contains("big.txt is still open")
    };
    let (_, said) = archives::shutdown(&dirs, &[NAME], "n\n");
    let question = said.split("[y/N]").next().unwrap();
    assert!(
        said.contains("[y/N]") && names_both(question),
        "its question doesn't name both: {said}"
    );
    assert!(spyc_runs(&jar), "a no ended the session");
    assert!(made_in(&dest).is_some(), "a no ended the copy");
    let (ok, said) = archives::shutdown(&dirs, &[NAME, "-y"], "");
    assert!(ok && !said.contains("[y/N]"), "{said}");
    assert!(names_both(&said), "`-y` doesn't say what it ends: {said}");
}

/// #2785: a yes ends what the question named. A copy begun while it waited is
/// named before it is cut short, and with no more to answer the session runs on.
#[test]
fn a_copy_begun_while_a_shutdown_asks_isnt_ended_unnamed() {
    let (dirs, dest) = project();
    std::fs::remove_file(dest.join("big.txt")).unwrap();
    let pauses = pauses(&dirs, POINT);
    let env: &[(&str, &Path)] = &[
        ("SPYC_PAUSE", Path::new(POINT)),
        ("SPYC_PAUSE_DIR", &pauses),
    ];
    let jar = Jar::start_env(&dirs, session_socket(&dirs, NAME), env);
    keep_token(&dirs, NAME);
    jar.wait_for_spyc();
    let terminal = Terminal::attach(&jar, (30, 100), PLAIN);
    terminal.wait_for("the session drawn", NAME);
    terminal.type_keys(b"j");
    eventually("on the file", || dirs.context_shows("big.txt"));
    let mut held = None;
    let (_, said) = archives::shutdown_while(&dirs, &[NAME], "y\n", || {
        terminal.type_keys(b"cdest\r");
        held = Some(held_at_showing(pauses.join(POINT), || terminal.text()));
    });
    let (first, after) = said.split_once("[y/N]").expect("it asks");
    assert!(!first.contains("the copy to "), "premise: {said}");
    assert!(
        after.contains("the copy to ") && after.contains(CUT_SHORT),
        "it ended a copy it hadn't named: {said}"
    );
    assert!(spyc_runs(&jar), "one yes ended both: {said}");
    assert!(made_in(&dest).is_some(), "the copy was ended: {said}");
    drop(held);
}

/// Finder's Locked: a clone has it before spyc takes it off.
#[cfg(target_os = "macos")]
#[test]
fn a_closed_terminal_takes_the_folder_of_a_locked_files_copy_along() {
    use fork_lock::Fork as _;
    let chflags = |flag: &str, at: &Path| {
        let mut command = Command::new(fork_lock::tool("chflags"));
        let done = command.args(["-R", flag]).arg(at).fork_status();
        assert!(done.unwrap().success(), "chflags {flag}");
    };
    let (dirs, dest) = project();
    chflags("uchg", &dirs.project.join("big.txt"));
    let (mut spyc, _held) = copying(&dirs);
    let premise = made_in(&dest).is_some();
    send_signal(spyc.child.process_id().expect("its pid"), Signal::HUP);
    let _ = spyc.exit();
    let left = names(&dest);
    chflags("nouchg", &dirs.project);
    assert!(premise);
    assert_eq!(left, ["big.txt"]);
}

/// Nothing of a killed spyc's runs, so its folder waits for the next copy there.
#[test]
fn the_next_copy_there_takes_what_a_killed_spyc_left() {
    let (dirs, dest) = signalled(Signal::KILL);
    assert!(made_in(&dest).is_some(), "premise");
    assert_eq!(std::fs::read_to_string(dest.join("big.txt")).unwrap(), OLD);
    let mut spyc = started(&dirs, &[]);
    spyc.type_keys(b"j");
    eventually("on the file", || dirs.context_shows("big.txt"));
    spyc.type_keys(b"cdest\r");
    agree_to_replace(&spyc);
    wait_shown(&spyc, "the copy is done", "copied 1 item");
    assert_eq!(names(&dest), ["big.txt"]);
    assert_eq!(std::fs::read_to_string(dest.join("big.txt")).unwrap(), NEW);
    spyc.quit_spyc();
}

/// Another spyc's copy to the same folder leaves the one still running alone.
#[test]
fn a_copy_there_leaves_what_another_spyc_is_still_writing() {
    let (dirs, dest) = project();
    let (mut first, held) = copying(&dirs);
    let running = made_in(&dest).expect("premise");
    let had = names(&running);
    let mut second = started(&dirs, &[]);
    second.type_keys(b"jj");
    eventually("on the other file", || dirs.context_shows("other.txt"));
    second.type_keys(b"cdest\r");
    wait_shown(&second, "the copy is done", "copied 1 item");
    assert_eq!(made_in(&dest), Some(running.clone()));
    assert_eq!(names(&running), had);
    drop(held);
    wait_shown(&first, "the first is done", "copied 1 item");
    assert_eq!(names(&dest), ["big.txt", "other.txt"]);
    assert_eq!(std::fs::read_to_string(dest.join("big.txt")).unwrap(), NEW);
    second.quit_spyc();
    first.quit_spyc();
}
