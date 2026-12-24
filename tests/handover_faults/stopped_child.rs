//! #2146: a program spyc runs on its own screen (a `unix` binding, the
//! editor) that `^Z` stops, or that stops itself as vim does on `^Z`, runs
//! on. spyc keeps no stopped program, and one left stopped holds the terminal
//! while spyc waits on it: nothing on the screen answers. Linux: the tests read
//! `/proc`.

use super::failed_start::{descendants, mark, spyc_holds_its_terminal};
use super::*;

/// What spyc showed from byte `from` on.
fn shown_since(at: &Spyc, from: usize) -> String {
    String::from_utf8_lossy(&at.seen.lock().unwrap()[from..]).into_owned()
}

/// spyc with `X` bound to run `command` on its screen.
fn spyc_binding_x(world: &World, command: &str) -> Spyc {
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    // macOS scans a new executable on its first run: not inside the waits.
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let home = world.home("ha", 0);
    let config = home.join(".spycrc.toml");
    let rest = std::fs::read_to_string(&config).unwrap();
    let binding = format!("map X unix {command}");
    std::fs::write(&config, format!("keymap = [{binding:?}]\n{rest}")).unwrap();
    let alpha = world.project("alpha");
    let a = Spyc::start_with(world, spyc, (&home, &alpha), &[], &[("ENV", "")]);
    a.wait_drawn("alpha-files.txt");
    a
}

/// Run `command` with `X`, typing `stop` once `tr` runs (none: the
/// command stops itself, and the line is typed once it has, or `tr` runs);
/// then `tr` answers a line typed to it, ends at `^D`, and spyc has its
/// screen and its terminal back.
fn runs_on_after_a_stop(command: &str, stop: Option<&[u8]>) {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let a = spyc_binding_x(&world, command);
    let from = mark(&a);
    a.type_keys(b"X");
    if let Some(stop) = stop {
        eventually(
            "the bound `tr` runs",
            || descendants(a.pid()).iter().any(|d| d.1 == "tr"),
            || format!("under spyc: {:?}; {}", descendants(a.pid()), a.tail()),
        );
        a.type_keys(stop);
    } else {
        // Typed before the program has the terminal, the line goes to spyc.
        eventually(
            "the bound command stops itself, or `tr` runs",
            || {
                descendants(a.pid())
                    .iter()
                    .any(|d| d.1 == "tr" || matches!(d.2, 'T' | 't'))
            },
            || format!("under spyc: {:?}; {}", descendants(a.pid()), a.tail()),
        );
    }
    a.type_keys(b"ping\r");
    eventually(
        "the stopped program runs on and answers a line typed to it",
        || shown_since(&a, from).contains("PING"),
        || format!("under spyc: {:?}; {}", descendants(a.pid()), a.tail()),
    );
    a.type_keys(b"\x04");
    eventually(
        "spyc's pause line once the program ends",
        || shown_since(&a, from).contains("press any key"),
        || a.tail(),
    );
    a.type_keys(b"\r");
    eventually(
        "spyc draws its listing again after the pause",
        || {
            let s = shown_since(&a, from);
            s.rfind("press any key").is_some_and(|i| {
                s[i..]
                    .find(ALT_SCREEN)
                    .is_some_and(|j| s[i + j..].contains("alpha-files.txt"))
            })
        },
        || a.tail(),
    );
    spyc_holds_its_terminal(&a, "after the program ended");
}

/// `&& true` keeps `sh` as `tr`'s parent, so `^Z` stops two processes
/// of the program's group.
#[test]
fn ctrl_z_to_a_program_on_spycs_screen_leaves_it_running() {
    runs_on_after_a_stop("tr a-z A-Z && true", Some(b"\x1a"));
}

/// #2174: helix's `^Z` sends `SIGSTOP` to its own process group.
#[test]
fn an_editor_that_stops_itself_with_sigstop_runs_on() {
    runs_on_after_a_stop("kill -STOP 0 && tr a-z A-Z", None);
}

/// #2173: `^Z` stops a pager's parent, a shell or `git`, at once, and the
/// pager itself once it has put its screen away, as GNU `less` does. spyc
/// hears of its child's stop alone, and has continued it by then.
#[test]
fn a_pager_behind_a_shell_that_stops_itself_later_runs_on() {
    let pager = "trap \"\" TSTP; kill -TSTP 0; sleep 0.5; kill -STOP $$; exec tr a-z A-Z";
    runs_on_after_a_stop(&format!("sh -c '{pager}' && true"), None);
}

/// vim's `^Z` sends `SIGTSTP` to its own process group.
#[test]
fn a_program_on_spycs_screen_that_stops_itself_runs_on() {
    runs_on_after_a_stop("kill -TSTP 0 && tr a-z A-Z", None);
}
