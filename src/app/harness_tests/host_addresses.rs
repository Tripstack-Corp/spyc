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
use crate::remote::address::At;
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
        Some((*at).into())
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
            Some(format!("192.0.2.{nth}").as_str().into())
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
        Self::by(dir, name, "x", Some(at))
    }

    /// One made with `alias` given to `ssh`, which goes through a proxy where it
    /// can't say an address.
    fn by(dir: &Path, name: &'a str, alias: &str, at: Option<&str>) -> Self {
        let said = dir.join("said");
        let at = at.map_or_else(|| "via proxy".into(), |at| format!("[{at}]:22"));
        let note = format!("Authenticated to x ({at}) using \"publickey\".\r\n");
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
        let master = hosts().master(&ssh, name, alias).unwrap_or_else(|e| {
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

/// Have `ssh` say that an alias of `known` goes by a name, to an IP address if any.
fn names_are(t: &mut Many, known: &'static [(&'static str, &'static str, Option<&'static str>)]) {
    t.app.runtime.pickers.hosts.addresses.ask = Arc::new(move |alias| {
        let (_, name, ip) = known.iter().find(|(known, ..)| *known == alias)?;
        Some(At {
            name: Some((*name).into()),
            ip: ip.map(|ip| ip.parse().unwrap()),
        })
    });
}

/// Have the user's own files give `ssh` `alias` for `host`.
fn given(t: &mut Many, host: &str, alias: &str) {
    let named = &mut t.app.state.active_project_mut().config.remote.hosts;
    named.insert(host.into(), alias.into());
}

/// A host given by a name shows it, connected or not, whether as `user@host` or as a
/// short name of the user's `ssh` configuration. After it is the IP address the
/// connection goes to, or else the one the name was found at. Opened with the host
/// connected already, the list says the same.
#[test]
fn a_name_stays_as_its_host_connects() {
    for (host, alias, name) in [
        ("ha-user", "me@web.example", "web.example"),
        ("ha-short", "short", "inner.example"),
        ("ha-uri", "ssh://me@web.example:2222", "web.example"),
        // Its own configuration has another name for it.
        ("ha-both", "me@both", "both"),
    ] {
        with_hosts(&[], |t| {
            given(t, host, alias);
            names_are(
                t,
                &[
                    ("me@web.example", "web.example", Some("192.0.2.7")),
                    (
                        "ssh://me@web.example:2222",
                        "web.example",
                        Some("192.0.2.7"),
                    ),
                    ("short", "inner.example", Some("192.0.2.7")),
                    ("me@both", "another.example", Some("192.0.2.7")),
                ],
            );
            let dir = tempfile::tempdir().unwrap();
            let reads = |t: &mut Many, ip: &str, state: &str| {
                all_in(t);
                let whole = format!("{name} ({ip})");
                comes_to_say(t, host, &[host, &whole, state]);
                for width in [140, 100, 60] {
                    let row = row(t, host, width);
                    assert!(says(&row, &[host, name, state]), "{width}: {row:?}");
                    assert!(!row.contains(&format!(" {ip}")), "{width}: {row:?}");
                }
            };
            open(t);
            reads(t, "192.0.2.7", "not connected");
            let connection = Connection::by(dir.path(), host, alias, Some("192.0.2.14"));
            reads(t, "192.0.2.14", " connected");
            open(t);
            reads(t, "192.0.2.14", " connected");
            drop(connection);
            reads(t, "192.0.2.7", "not connected");
        });
    }
}

/// The name of a host given by one stands before `ssh` has answered, and when it
/// never does.
#[test]
fn a_given_name_waits_for_no_answer() {
    with_hosts(&[], |t| {
        given(t, "ha-early", "me@web.example");
        open(t);
        comes_to_say(t, "ha-early", &["ha-early", "web.example", "not connected"]);
        all_in(t);
        let row = row(t, "ha-early", 120);
        assert!(!row.contains('('), "{row:?}");
    });
}

/// A host reached through a proxy has its name alone, connected or not: its IP
/// address isn't known here.
#[test]
fn a_proxied_host_has_its_name_alone() {
    with_hosts(&[], |t| {
        names_are(
            t,
            &[
                ("inner", "inner.example", None),
                ("me@inner.example", "inner.example", None),
            ],
        );
        for (host, alias) in [("ha-proxied", "inner"), ("ha-behind", "me@inner.example")] {
            given(t, host, alias);
            let dir = tempfile::tempdir().unwrap();
            for connected in [false, true] {
                let _connection = connected.then(|| Connection::by(dir.path(), host, alias, None));
                open(t);
                all_in(t);
                let state = if connected {
                    " connected"
                } else {
                    "not connected"
                };
                comes_to_say(t, host, &[host, "inner.example", state]);
                for width in [140, 100, 60] {
                    let row = row(t, host, width);
                    assert!(says(&row, &["inner.example", state]), "{width}: {row:?}");
                    assert!(!row.contains('('), "{width}: {row:?}");
                }
            }
        }
    });
}

/// Where a name was found is no word on where its connection went: one that says no
/// IP address has none after its name.
#[test]
fn a_connection_that_says_no_ip_address_shows_none() {
    with_hosts(&[], |t| {
        given(t, "ha-silent", "short");
        names_are(t, &[("short", "inner.example", Some("192.0.2.7"))]);
        let dir = tempfile::tempdir().unwrap();
        let _connection = Connection::by(dir.path(), "ha-silent", "short", None);
        open(t);
        all_in(t);
        comes_to_say(
            t,
            "ha-silent",
            &["ha-silent", "inner.example", " connected"],
        );
        let row = row(t, "ha-silent", 140);
        assert!(!row.contains('('), "{row:?}");
    });
}

/// A host given by its IP address shows that, with no name and no brackets.
#[test]
fn a_host_given_by_its_ip_address_shows_that() {
    with_hosts(&[], |t| {
        given(t, "ha-number", "me@192.0.2.7");
        goes_to(t, &[("me@192.0.2.7", "192.0.2.7")]);
        let dir = tempfile::tempdir().unwrap();
        for connected in [false, true] {
            let at = Some("192.0.2.7");
            let _connection =
                connected.then(|| Connection::by(dir.path(), "ha-number", "me@192.0.2.7", at));
            open(t);
            all_in(t);
            let state = if connected {
                " connected"
            } else {
                "not connected"
            };
            comes_to_say(t, "ha-number", &["ha-number  ", "192.0.2.7  ", state]);
            assert_eq!(row(t, "ha-number", 120).matches("192.0.2.7").count(), 1);
        }
    });
}

/// Another project may give the host's name to another machine, and the connection
/// is the process's: a connected host has the name its own connection was made by.
#[test]
fn a_connected_hosts_name_is_its_connections() {
    with_hosts(&[], |t| {
        given(t, "ha-other", "me@new.example");
        let dir = tempfile::tempdir().unwrap();
        let at = Some("192.0.2.14");
        let _connection = Connection::by(dir.path(), "ha-other", "me@old.example", at);
        open(t);
        all_in(t);
        let words = ["ha-other", "old.example (192.0.2.14)", " connected"];
        comes_to_say(t, "ha-other", &words);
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

/// An address and the name `ssh` gives are in the picker's rows alone: not in the
/// session, the saved hosts, a message or the event log.
#[test]
fn an_address_is_written_nowhere() {
    const AT: &str = "192.0.2.231";
    const NAME: &str = "inner.example";
    with_hosts(&["build"], |t| {
        names_are(
            t,
            &[
                ("build.example", NAME, Some(AT)),
                ("box.example", NAME, Some(AT)),
            ],
        );
        t.app.dispatch_command("remote add box box.example");
        open(t);
        all_in(t);
        let shown = row(t, "box", 120);
        assert!(says(&shown, &[NAME, AT]), "premise: they are shown");
        let manifest = serde_json::to_string(&t.app.build_manifest()).unwrap();
        press(t, KeyCode::Char('q'));
        t.app.dispatch_command("events");
        let events = lines(&t.app).unwrap_or_default().join("\n");
        let root = t.homes[0].parent().unwrap().to_path_buf();
        assert!(!holding(&root, "box.example").is_empty(), "premise");
        for text in [AT, NAME] {
            assert!(!manifest.contains(text), "{manifest}");
            assert!(!events.contains(text), "{events}");
            assert_eq!(holding(&root, text), Vec::<std::path::PathBuf>::new());
        }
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

/// The list's help keeps the addresses, whether the picker or `:remote list` is
/// under it: they are there as it closes, and no host is asked about again. One that
/// comes in meanwhile is there too.
#[test]
fn an_address_stays_under_the_help() {
    with_hosts(&["build", "gpu"], |t| {
        let (go, gate) = mpsc::channel::<()>();
        let gate = Mutex::new(gate);
        let asked = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&asked);
        t.app.runtime.pickers.hosts.addresses.ask = Arc::new(move |alias| {
            count.fetch_add(1, Ordering::SeqCst);
            if alias == "gpu.example" {
                let _ = gate.lock().unwrap().recv();
                return Some("192.0.2.31".into());
            }
            Some("192.0.2.14".into())
        });
        for listed in [false, true] {
            asked.store(0, Ordering::SeqCst);
            if listed {
                t.app.clear_pager();
                round(t);
                t.app.dispatch_command("remote list");
                round(t);
            } else {
                open(t);
            }
            eventually("the first address", || {
                round(t);
                lines(&t.app).is_some_and(|l| l.concat().contains("192.0.2.14"))
            });
            press(t, KeyCode::Char('H'));
            round(t);
            go.send(()).unwrap();
            all_in(t);
            press(t, KeyCode::Esc);
            round(t);
            let shown = lines(&t.app).expect("the list").join("\n");
            for at in ["192.0.2.14", "192.0.2.31"] {
                assert!(shown.contains(at), "listed {listed}: no {at} in\n{shown}");
            }
            assert_eq!(
                asked.load(Ordering::SeqCst),
                2,
                "listed {listed}: asked again"
            );
        }
    });
}
