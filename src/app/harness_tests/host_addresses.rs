//! The address beside each host in `Space h` and `:remote list`
//! (`app::remote_hosts::addresses`), as a frame shows it.
//!
//! No host is reached and no name is looked up: the test says what `ssh` answers, and
//! a connection is a
//! stand-in `ssh` that says where it went.

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use crossterm::event::KeyCode;

use super::agent_board::{lines, press};
use super::claude_home::tick;
use super::jar_start::eventually;
use super::many_agents::Many;
use super::projects_open::leader;
use super::remote_hosts::{frame, with_hosts};
use super::*;
use crate::remote::ssh::hosts;
use crate::remote::{Ready, Ssh, Target};

/// One round of the loop.
fn round(t: &mut Many) {
    super::process_cwd::stay_in_the_crate(&mut t.app);
    tick(&mut t.app, &mut RunCtx::for_test());
}

/// Open the picker, and go round once.
fn open(t: &mut Many) {
    t.app.clear_pager();
    leader(&mut t.app, 'h');
    round(t);
}

/// Go round until every address asked for is in.
fn all_in(t: &mut Many) {
    eventually("the addresses to be in", || {
        round(t);
        !t.app.addresses_awaited()
    });
    round(t);
}

/// `host`'s row in a frame `width` wide.
fn row(t: &mut Many, host: &str, width: u16) -> String {
    let seen = frame(t, width);
    let of_host = |l: &&str| l.split_whitespace().any(|word| word == host);
    let row = seen.lines().find(of_host);
    row.unwrap_or_else(|| panic!("no {host} at {width}:\n{seen}"))
        .to_string()
}

/// Go round until `host`'s row says `words`. The first look at a host says "connecting"
/// while its state can't be seen, as another test of this process may be at the hosts
/// just then; from then on its row keeps what it said.
fn comes_to_say(t: &mut Many, host: &str, words: &[&str]) {
    eventually("the host says how it stands", || {
        round(t);
        says(&row(t, host, 120), words)
    });
}

/// Go round until `host` reads as not connected.
fn stands(t: &mut Many, host: &str) {
    comes_to_say(t, host, &[host, "not connected"]);
}

/// Whether `row` says `words` in this order.
fn says(row: &str, words: &[&str]) -> bool {
    let mut rest = row;
    words.iter().all(|word| {
        let found = rest.split_once(word);
        rest = found.map_or("", |(_, after)| after);
        found.is_some()
    })
}

/// Have `ssh` go to `at` for the host whose alias starts so.
fn goes_to(t: &mut Many, at: &'static [(&'static str, &'static str)]) {
    t.app.runtime.pickers.hosts.addresses.ask = Arc::new(move |alias| {
        let mut known = at.iter();
        let (_, at) = known.find(|(host, _)| alias.starts_with(host))?;
        Some((*at).to_string())
    });
}

/// The picker opens with no address and each comes in after, second in its row,
/// before the state, at 120, 80 and 60 columns; `:remote list` has the same.
#[test]
fn an_address_comes_in_after_the_picker_has_opened() {
    with_hosts(&["build", "gpu"], |t| {
        let (go, gate) = mpsc::channel::<()>();
        let gate = Mutex::new(gate);
        t.app.runtime.pickers.hosts.addresses.ask = Arc::new(move |alias| {
            if alias == "gpu.example" {
                let _ = gate.lock().unwrap().recv();
                return Some("2001:db8::1:7".into());
            }
            Some("192.0.2.14".into())
        });
        open(t);
        stands(t, "build");
        stands(t, "gpu");
        go.send(()).unwrap();
        all_in(t);
        for width in [120, 80, 60] {
            println!("{}", frame(t, width));
            let build = row(t, "build", width);
            let gpu = row(t, "gpu", width);
            assert!(
                says(&build, &["build", "192.0.2.14", "not connected"]),
                "{build:?}"
            );
            assert!(
                says(&gpu, &["gpu", "2001:db8::1:7", "not connected"]),
                "{gpu:?}"
            );
        }

        go.send(()).unwrap();
        t.app.clear_pager();
        round(t);
        t.app.dispatch_command("remote list");
        round(t);
        all_in(t);
        let shown = lines(&t.app).expect("the list").join("\n");
        assert!(shown.contains("2001:db8::1:7"), "{shown}");
        assert!(shown.contains("192.0.2.14"), "{shown}");
        let pager = t.app.view.project().pager.as_ref();
        assert_eq!(pager.and_then(|p| p.picker_cursor), None, "a picker's row");
    });
}

/// A name that is never found holds up its own row's address, and no key, no
/// frame and no other host.
#[test]
fn a_name_that_never_resolves_holds_up_nothing() {
    with_hosts(&["build", "gpu"], |t| {
        let (never, gate) = mpsc::channel::<()>();
        let gate = Mutex::new(gate);
        t.app.runtime.pickers.hosts.addresses.ask = Arc::new(move |alias| {
            if alias == "gpu.example" {
                let _ = gate.lock().unwrap().recv();
                return None;
            }
            Some("192.0.2.14".into())
        });
        open(t);
        eventually("the other host's address", || {
            round(t);
            row(t, "build", 120).contains("192.0.2.14")
        });
        assert!(t.app.addresses_awaited(), "premise: one is still out");
        stands(t, "gpu");
        assert!(t.app.addresses_awaited(), "its address came after all");
        press(t, KeyCode::Char('q'));
        assert!(lines(&t.app).is_none(), "q didn't close it");
        drop(never);
        all_in(t);
    });
}

/// An address that comes in once the picker has closed is dropped. With it closed
/// nothing is asked; opened again, it asks again.
#[test]
fn nothing_is_asked_or_kept_with_the_picker_closed() {
    with_hosts(&["gpu"], |t| {
        let (go, gate) = mpsc::channel::<()>();
        let gate = Mutex::new(gate);
        let asked = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&asked);
        t.app.runtime.pickers.hosts.addresses.ask = Arc::new(move |_| {
            let nth = count.fetch_add(1, Ordering::SeqCst);
            let _ = gate.lock().unwrap().recv();
            Some(format!("192.0.2.{nth}"))
        });
        round(t);
        assert!(!t.app.addresses_awaited(), "asked with no picker open");
        open(t);
        press(t, KeyCode::Char('q'));
        go.send(()).unwrap();
        all_in(t);
        assert!(lines(&t.app).is_none(), "it opened again");
        assert_eq!(asked.load(Ordering::SeqCst), 1);

        go.send(()).unwrap();
        open(t);
        all_in(t);
        assert_eq!(asked.load(Ordering::SeqCst), 2);
        let gpu = row(t, "gpu", 120);
        assert!(says(&gpu, &["gpu", "192.0.2.1 "]), "{gpu:?}");
    });
}

/// A connection to `name` through a stand-in `ssh` that says it went to `at`.
struct Connection<'a> {
    name: &'a str,
}

impl<'a> Connection<'a> {
    fn new(dir: &Path, name: &'a str, at: &str) -> Self {
        let said = dir.join("said");
        let note = format!("Authenticated to x ([{at}]:22) using \"publickey\".\r\n");
        std::fs::write(&said, note).unwrap();
        let program = dir.join("ssh");
        crate::fork_lock::write_program(
            &program,
            format!(
                "#!/bin/sh\nall=\"$*\"\ncase \"$all\" in *ControlMaster=yes*) ;; *) exit 0;; esac\n\
                 at=${{all#*ControlPath=}}\ncat '{}' >&2 || exit 1\n: > \"${{at%% -o *}}\" || exit 1\n\
                 exec tail -f /dev/null\n",
                said.display()
            ),
        )
        .unwrap();
        let ssh = Ssh {
            program,
            ..Ssh::system(dir.join("c"))
        };
        let master = hosts().master(&ssh, name, "x").unwrap_or_else(|e| {
            hosts().end(name);
            panic!("the stand-in didn't connect: {e}")
        });
        hosts().note_ready(name, master.link(&ssh), ready());
        Self { name }
    }
}

impl Drop for Connection<'_> {
    fn drop(&mut self) {
        hosts().end(self.name);
    }
}

fn ready() -> Ready {
    Ready {
        target: Target::LinuxX86_64,
        runtime: "/run/x".into(),
        state: "/x".into(),
        entry: "/x/entry".into(),
        jar: "/x/entry/spyc-jar".into(),
        jar_sha256: "0".repeat(64),
        spyc_sha256: "0".repeat(64),
        home: "/home/x".into(),
        here: "9e107d".into(),
        sockets: "/run/x/jars".into(),
        pushed: false,
    }
}

/// A connected host's address is where its connection goes, not where its name now
/// leads, and the next connection's is its own.
#[test]
fn a_connected_hosts_address_is_its_connections() {
    with_hosts(&["ha-moves"], |t| {
        goes_to(t, &[("ha-moves", "198.51.100.7")]);
        let dir = tempfile::tempdir().unwrap();
        for at in ["192.0.2.14", "2001:db8::1:7"] {
            let connection = Connection::new(dir.path(), "ha-moves", at);
            open(t);
            comes_to_say(t, "ha-moves", &["ha-moves", at, "connected"]);
            for width in [120, 80, 60] {
                let row = row(t, "ha-moves", width);
                assert!(says(&row, &["ha-moves", at, "connected"]), "{row:?}");
                assert!(!row.contains("198.51"), "{row:?}");
            }
            drop(connection);
            stands(t, "ha-moves");
            all_in(t);
            let row = row(t, "ha-moves", 120);
            let words = ["ha-moves", "198.51.100.7", "not connected"];
            assert!(says(&row, &words), "{row:?}");
        }
    });
}

/// A `HostName` with escapes in it reaches no frame as one.
#[test]
fn a_hostname_with_escapes_is_text_in_the_frame() {
    with_hosts(&["gpu"], |t| {
        let dir = tempfile::tempdir().unwrap();
        let said = dir.path().join("said");
        std::fs::write(&said, "hostname evil\u{1b}[2J\u{202e}\n").unwrap();
        let program = dir.path().join("ssh");
        let script = format!("#!/bin/sh\nexec cat '{}'\n", said.display());
        crate::fork_lock::write_program(&program, script).unwrap();
        let ssh = Ssh {
            program,
            ..Ssh::system(dir.path().join("c"))
        };
        let long = Duration::from_secs(60);
        t.app.runtime.pickers.hosts.addresses.ask =
            Arc::new(move |alias| crate::remote::address::asked(&ssh, alias, long, |_| Vec::new()));
        open(t);
        all_in(t);
        stands(t, "gpu");
        let gpu = row(t, "gpu", 120);
        assert!(says(&gpu, &["gpu", "evil", "not connected"]), "{gpu:?}");
        assert!(!gpu.contains(['\u{1b}', '\u{202e}']), "{gpu:?}");
        // A frame leaves a control character out by itself, so the row is read too.
        let drawn = lines(&t.app).expect("the picker").concat();
        assert!(!drawn.contains(['\u{1b}', '\u{202e}']), "{drawn:?}");
    });
}

/// Every file under `dir` that holds `text`.
fn holding(dir: &Path, text: &str) -> Vec<std::path::PathBuf> {
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
    let mut found = Vec::new();
    for entry in entries {
        let path = entry.path();
        let kind = entry.file_type().unwrap();
        if kind.is_dir() {
            found.extend(holding(&path, text));
        } else if kind.is_file() {
            let bytes = std::fs::read(&path).unwrap_or_default();
            if String::from_utf8_lossy(&bytes).contains(text) {
                found.push(path);
            }
        }
    }
    found
}

/// An address is in the picker's rows alone: not in the session, the saved hosts,
/// a message or the event log.
#[test]
fn an_address_is_written_nowhere() {
    const AT: &str = "192.0.2.231";
    with_hosts(&["build"], |t| {
        goes_to(t, &[("build", AT), ("box", AT)]);
        t.app.dispatch_command("remote add box box.example");
        open(t);
        all_in(t);
        assert!(row(t, "box", 120).contains(AT), "premise: it is shown");
        let manifest = serde_json::to_string(&t.app.build_manifest()).unwrap();
        assert!(!manifest.contains(AT), "{manifest}");
        press(t, KeyCode::Char('q'));
        t.app.dispatch_command("events");
        let events = lines(&t.app).unwrap_or_default().join("\n");
        assert!(!events.contains(AT), "{events}");
        let root = t.homes[0].parent().unwrap().to_path_buf();
        assert!(!holding(&root, "box.example").is_empty(), "premise");
        assert_eq!(holding(&root, AT), Vec::<std::path::PathBuf>::new());
    });
}

/// `ssh -G` may run a command of the user's (`Match exec`), so each alias is asked
/// for once an opening, whatever is done in the picker meanwhile, and once for two
/// names of one alias.
#[test]
fn each_alias_is_asked_for_once_an_opening() {
    with_hosts(&["build", "gpu"], |t| {
        let named = &mut t.app.state.active_project_mut().config.remote.hosts;
        named.insert("gpu2".into(), "gpu.example".into());
        let asked = Arc::new(Mutex::new(Vec::new()));
        let note = Arc::clone(&asked);
        t.app.runtime.pickers.hosts.addresses.ask = Arc::new(move |alias| {
            note.lock().unwrap().push(alias.to_string());
            None
        });
        for opening in 1..=2 {
            open(t);
            all_in(t);
            for key in ['j', 'k', 'D'] {
                press(t, KeyCode::Char(key));
                all_in(t);
            }
            press(t, KeyCode::Enter);
            all_in(t);
            press(t, KeyCode::Char('q'));
            all_in(t);
            let mut all = asked.lock().unwrap().clone();
            all.sort();
            let want = ["build.example", "gpu.example"].map(|alias| vec![alias; opening]);
            assert_eq!(all, want.concat(), "opening {opening}");
            t.app.clear_pager();
            round(t);
        }
    });
}

/// An address that comes in while another host connects shows at once: how a host
/// stands can't be looked at then, and its row keeps what it said before.
#[test]
fn an_address_comes_in_while_another_host_connects() {
    with_hosts(&["build"], |t| {
        let (go, gate) = mpsc::channel::<()>();
        let gate = Mutex::new(gate);
        t.app.runtime.pickers.hosts.addresses.ask = Arc::new(move |_| {
            let _ = gate.lock().unwrap().recv();
            Some("192.0.2.14".into())
        });
        open(t);
        stands(t, "build");
        let held = hosts().held_as_by_a_connect();
        go.send(()).unwrap();
        all_in(t);
        let build = row(t, "build", 120);
        drop(held);
        let words = ["build", "192.0.2.14", "not connected"];
        assert!(says(&build, &words), "{build:?}");
    });
}
