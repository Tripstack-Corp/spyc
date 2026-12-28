//! `spyc --jars`: this user's jars, each as it describes itself and by what
//! it holds, the sockets whose jars are gone, and the records failed jars
//! left (#1427). Nothing is started, ended or removed; a record it names is
//! marked shown, which lets a later sweep take it.

use std::path::Path;

use super::place::{SocketState, socket_dirs, socket_state};

/// Print every jar in this user's socket directory.
pub fn print() {
    let dir = socket_dirs(
        std::env::var_os("XDG_RUNTIME_DIR"),
        std::env::var_os("TMPDIR"),
        rustix::process::getuid().as_raw(),
    )
    .pop()
    .unwrap_or_default();
    println!("jars in {}:", dir.display());
    let sockets = match super::place::sockets_in(&dir) {
        Ok(sockets) => sockets,
        Err(e) => {
            println!("  none read: {e:#}");
            return;
        }
    };
    if sockets.is_empty() {
        println!("  none");
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    for socket in sockets {
        println!("  {}", line(&socket, now));
    }
    for socket in super::place::lone_records(&dir) {
        println!("  {}", line(&socket, now));
    }
    for record in super::place::aside_records(&dir) {
        println!("  {}", aside_line(&record));
    }
}

/// A record set aside when its tab's next jar started at the same socket
/// (#1427), as `spyc --jars` lists it, saying what the record says
/// (#1792): marked shown.
fn aside_line(record: &Path) -> String {
    use spyc_jar::record::Said;
    super::place::record_shown_at(record);
    let text = std::fs::read(record).unwrap_or_default();
    let at = record.display();
    match spyc_jar::record::said(&String::from_utf8_lossy(&text)) {
        Said::Failed(_) => format!("an earlier jar failed; its record: {at}"),
        Said::ProgramEnded(end) => format!(
            "an earlier jar went after its program ended ({}); its record: {at}",
            spyc_jar::client::shown(end)
        ),
        Said::Unknown(_) => format!("an earlier jar left a record: {at}"),
    }
}

/// One jar's line, `now` in seconds since the epoch.
fn line(socket: &Path, now: u64) -> String {
    let id = socket
        .file_stem()
        .map_or_default(|s| s.to_string_lossy().into_owned());
    let record = spyc_jar::record::path(socket);
    if matches!(
        socket_state(socket),
        SocketState::Stale | SocketState::Missing
    ) {
        // #1427: a jar that failed left why beside its socket.
        return if record.exists() {
            super::place::record_shown(socket);
            format!("{id}  its jar is gone; its record: {}", record.display())
        } else {
            format!("{id}  stale: its jar is gone")
        };
    }
    let fields = match super::place::describe(socket) {
        Ok(fields) => fields,
        Err(e) => return format!("{id}  no answer ({e:#})"),
    };
    described(&id, socket, &fields, now)
}

/// The line of jar `id` at `socket` from the fields it described.
fn described(id: &str, socket: &Path, fields: &[(String, String)], now: u64) -> String {
    // What a jar describes came off its socket: each field cleaned, and a
    // path cut so its end shows (#1868).
    let field = |key: &str| {
        fields
            .iter()
            .find(|(k, _)| k == key)
            .map_or("", |(_, v)| v.as_str())
    };
    let get = |key: &str| spyc_jar::clean::shown(field(key), spyc_jar::client::SHOWN_AT_MOST);
    let path = |key: &str| spyc_jar::clean::shown_path(field(key), spyc_jar::client::SHOWN_AT_MOST);
    // As the leftover offer names it (`app::orphan_jars`), a name's width: by
    // what it was told, else by where its program ran, else by its id alone.
    // Never by its program, which for a tab is spyc's launch wrapper.
    let name = |key: &str| spyc_jar::clean::shown_name(field(key));
    let label = crate::pane::tabs::restored_label(field("label"), field("command"));
    let label = crate::pane::tabs::shown_label(&label);
    let command = crate::shell::assignments::without_values(field("command"));
    let command = spyc_jar::clean::shown_name(&command);
    let what = match (label, command, field("cwd")) {
        (label, _, _) if !label.is_empty() => format!(
            "{label} ({}, {} in {})",
            get("is"),
            get("agent"),
            name("project")
        ),
        (_, command, _) if !command.is_empty() => command,
        (_, _, "") => id.to_owned(),
        (_, _, cwd) => {
            let gone = if Path::new(cwd).is_dir() {
                ""
            } else {
                " (gone)"
            };
            let cwd = spyc_jar::clean::shown_path(cwd, spyc_jar::clean::NAME_AT_MOST);
            format!("{cwd}{gone}")
        }
    };
    let up = get("created").parse::<u64>().map_or_else(
        |_| String::new(),
        |at| {
            let s = now.saturating_sub(at);
            format!("{}h{:02}m", s / 3600, s / 60 % 60)
        },
    );
    // The jar's own pid, the one a user ends a hung jar by, and the owning
    // spyc's.
    let owner_pid = match get("owner_pid").as_str() {
        "" => String::new(),
        pid => format!(" (pid {pid})"),
    };
    format!(
        "{id}  {what}  pid {}  jar pid {}  up {up}  build {}  owner {}{owner_pid}  linger {}  log {}",
        get("program_pid"),
        get("pid"),
        get("build"),
        get("owner"),
        get("linger"),
        path("log")
    ) + &match path("record").as_str() {
        "" => String::new(),
        record => {
            super::place::record_shown(socket);
            format!("  record {record}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// A place in `dir`, laid out as spyc lays one out.
    fn place_in(dir: &Path) -> super::super::Place {
        let place = super::super::Place {
            binary: dir.join("spyc-jar"),
            dirs: vec![dir.join("spyc"), dir.join("spyc").join("jars")],
            tokens: dir.join("tokens"),
            hold: super::super::place::HOLD,
            repaint_hold: Duration::from_secs(2),
        };
        place.prepare().unwrap();
        place
    }

    /// A socket at `path` whose jar is gone, its file and lock left.
    fn stale_socket(path: &Path) {
        spyc_jar::dead_socket::dead_socket(path);
        std::fs::write(spyc_jar::lock::path(path), b"").unwrap();
        assert_eq!(socket_state(path), SocketState::Stale, "premise");
    }

    /// #1868: a jar's log and record are paths, cut at their front so the
    /// file they name still shows; an end cut would leave only their start.
    #[test]
    fn a_long_log_or_record_path_keeps_its_end() {
        let dir = tempfile::tempdir().unwrap();
        let deep = format!("/{}", "a-deep-directory/".repeat(20));
        let fields: Vec<(String, String)> = [
            ("program", "zsh".to_owned()),
            ("log", format!("{deep}the-jar.log")),
            ("record", format!("{deep}the-jar.record")),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect();
        let line = described("SAGE", &dir.path().join("SAGE.sock"), &fields, 0);
        let log = line
            .split_once("  log ")
            .and_then(|(_, rest)| rest.split_once("  record "))
            .unwrap_or_else(|| panic!("no log and record: {line}"));
        assert!(log.0.ends_with("/the-jar.log"), "{line}");
        assert!(log.1.ends_with("/the-jar.record"), "{line}");
    }

    /// #2016: a jar never told what it holds is named by its command, else by
    /// where its program ran, else not at all beyond its id; never by the
    /// program, which for a tab is spyc's launch wrapper. A told one's label is
    /// cut as a name is.
    #[test]
    fn a_jar_is_named_as_the_leftover_offer_names_it() {
        let wrapper = "/bin/sh -c command printf %s x > /tmp/spyc-launch-0123";
        let said = |told: &[(&str, &str)]| {
            let fields: Vec<(String, String)> = std::iter::once(&("program", wrapper))
                .chain(told)
                .map(|&(k, v)| (k.to_owned(), v.to_owned()))
                .collect();
            described("SAGE", Path::new("/tmp/SAGE.sock"), &fields, 0)
        };
        for (told, name) in [
            (vec![("command", "make test"), ("cwd", "/")], "make test"),
            (vec![("command", "KEY=hunter2 make")], "KEY=… make"),
            (vec![("cwd", "/")], "/"),
            (vec![("cwd", "/no/such/dir")], "/no/such/dir (gone)"),
            (vec![], "SAGE"),
        ] {
            let line = said(&told);
            assert!(!line.contains("spyc-launch"), "{line}");
            assert!(line.starts_with(&format!("SAGE  {name}  pid ")), "{line}");
        }
        // A spyc of before 3.1 told its jar the setting the command opens with.
        let line = said(&[
            ("label", "KEY=hunter2;"),
            ("command", "KEY=hunter2; cat"),
            ("is", "pane"),
        ]);
        assert!(line.starts_with("SAGE  KEY=… (pane"), "{line}");
        let long = "x".repeat(200);
        let line = said(&[("label", long.as_str()), ("is", "pane")]);
        assert!(!line.contains(&"x".repeat(61)), "{line}");
    }

    /// #1427: a jar that failed leaves its record beside its socket, and
    /// `spyc --jars` names it on that jar's line, gone as the jar is, and
    /// once its socket file has gone too.
    #[test]
    fn a_gone_jars_line_names_its_record() {
        let dir = super::super::test_dir::TestDir::new("jls");
        let socket = dir.path().join("0123456789abcdef.sock");
        stale_socket(&socket);
        let record = spyc_jar::record::path(&socket);
        std::fs::write(&record, "1 spyc-jar x pid 9: ended 101\n").unwrap();
        let said = line(&socket, 0);
        assert!(
            said.contains(&record.display().to_string()),
            "a gone jar's line: {said}"
        );
        std::fs::remove_file(&socket).unwrap();
        let said = line(&socket, 0);
        assert!(
            said.contains(&record.display().to_string()),
            "a jar whose socket has gone: {said}"
        );
    }

    /// #1427: a gone jar's record stays through spyc's sweeps until spyc has
    /// shown it once (here by `spyc --jars`); the next sweep then takes it.
    /// A crash's leftover `.log.new` (the jar's trim, half done) goes with
    /// the socket. A record whose socket has gone is kept the same way.
    #[test]
    fn a_gone_jars_record_stays_until_shown_then_goes() {
        let dir = super::super::test_dir::TestDir::new("jlr");
        let place = place_in(dir.path());
        let gone = place.socket("aaaaaaaaaaaaaaaa");
        stale_socket(&gone);
        let record = spyc_jar::record::path(&gone);
        std::fs::write(&record, "x\n").unwrap();
        let mut leftover = record.clone().into_os_string();
        leftover.push(".new");
        std::fs::write(&leftover, "x\n").unwrap();
        let alone_socket = place.socket("bbbbbbbbbbbbbbbb");
        let alone = spyc_jar::record::path(&alone_socket);
        std::fs::write(&alone, "x\n").unwrap();

        super::super::place::sweep(&place, Duration::ZERO);
        assert!(!gone.exists(), "premise: the gone jar's socket is swept");
        assert!(
            !Path::new(&leftover).exists(),
            "a crash's leftover `.log.new` was left"
        );
        assert!(record.exists(), "a record nobody was shown was swept");
        assert!(alone.exists(), "a lone record nobody was shown was swept");

        let _ = line(&gone, 0);
        let _ = line(&alone_socket, 0);
        super::super::place::sweep(&place, Duration::ZERO);
        assert!(!record.exists(), "a record spyc has shown was left");
        assert!(!alone.exists(), "a lone record spyc has shown was left");
    }

    /// #1427: a tab's next jar takes the same socket (`^a R`, or a restore
    /// that starts afresh). The first jar's record was shown; the second
    /// fails while no spyc runs and adds why to the same record. The sweep
    /// keeps what nobody was shown.
    #[test]
    fn a_failure_added_to_a_record_after_it_was_shown_is_kept_until_shown() {
        let dir = super::super::test_dir::TestDir::new("jpa");
        let place = place_in(dir.path());
        let socket = place.socket("cccccccccccccccc");
        stale_socket(&socket);
        let record = spyc_jar::record::path(&socket);
        std::fs::write(&record, "first jar: ended 101\n").unwrap();
        let _ = line(&socket, 0);
        // The second jar at this socket fails, and notes why.
        use std::io::Write as _;
        std::fs::OpenOptions::new()
            .append(true)
            .open(&record)
            .unwrap()
            .write_all(b"second jar: ended 101\n")
            .unwrap();
        super::super::place::sweep(&place, Duration::ZERO);
        assert!(
            record.exists(),
            "the second jar's failure was swept unshown"
        );
        let _ = line(&socket, 0);
        super::super::place::sweep(&place, Duration::ZERO);
        assert!(!record.exists(), "a record spyc has shown whole was left");
    }

    /// #1427: a record set aside as the tab's next jar starts at the same
    /// socket is kept through sweeps until `spyc --jars` has listed it, then
    /// goes; its mark goes with it.
    #[test]
    fn a_record_set_aside_stays_until_listed_then_goes() {
        let dir = super::super::test_dir::TestDir::new("jas");
        let place = place_in(dir.path());
        let socket = place.socket("dddddddddddddddd");
        let record = spyc_jar::record::path(&socket);
        std::fs::write(&record, "old jar: ended 101\n").unwrap();
        let aside = super::super::place::set_record_aside(&socket).expect("set aside");
        assert!(
            !record.exists(),
            "the record was left where the next jar writes"
        );
        assert_eq!(
            super::super::place::aside_records(place.sockets()),
            vec![aside.clone()]
        );
        super::super::place::sweep(&place, Duration::ZERO);
        assert!(
            aside.exists(),
            "a record set aside nobody was shown was swept"
        );
        let said = aside_line(&aside);
        assert!(said.contains(&aside.display().to_string()), "{said}");
        super::super::place::sweep(&place, Duration::ZERO);
        assert!(!aside.exists(), "a record set aside and listed was left");
        assert!(
            super::super::place::aside_records(place.sockets()).is_empty(),
            "a mark was left"
        );
        let mut mark = aside.into_os_string();
        mark.push(".shown");
        assert!(!Path::new(&mark).exists(), "its mark was left");
    }

    /// #1790: a task's jar, or a capture's, that sent a kind spyc doesn't
    /// know, so the client rule closed the connection and the task or
    /// capture ended `[detached]`, is listed as the jar describes itself:
    /// what it runs, and no owner.
    #[test]
    fn a_task_or_captures_jar_that_met_an_unknown_kind_is_listed_with_no_owner() {
        use super::super::fake::{MetJar, host_met_by};
        for is in ["task", "capture"] {
            let dir = super::super::test_dir::TestDir::new("jlm");
            let place = place_in(dir.path());
            let socket = place.socket("ffffffffffffffff");
            let jar = MetJar::at(&socket, is);
            let host = host_met_by(&jar);
            let said = line(&socket, 0);
            drop(host);
            assert!(said.contains(&format!("later ({is}, ")), "{is}: {said}");
            assert!(
                said.contains("owner none"),
                "{is}: the jar still has an owner: {said}"
            );
        }
    }

    /// #1792: a jar whose program ended with no spyc there, then which its
    /// user ended with `SIGTERM`, failed in nothing: its record says how its
    /// program ended. Set aside as the tab's next jar starts, `spyc --jars`
    /// lists it as that, never as a failure.
    #[test]
    fn a_record_set_aside_after_its_program_ended_is_listed_as_how_it_ended() {
        use crate::pane::pty_host::{PtyEvent, PtyHost, PtySpec};
        use rustix::process::{Pid, Signal, kill_process};
        let dir = super::super::test_dir::TestDir::new("jlp");
        let mut place = place_in(dir.path());
        place.binary = super::super::test_dir::built_jar();
        let spec = super::super::spec_for(Some(place.clone()), "ffffffffffffffff", None).unwrap();
        let socket = place.socket("ffffffffffffffff");
        let mut host = PtyHost::spawn(PtySpec {
            project_env: &[],
            shell: None,
            command: "printf ready; exec cat",
            rows: 24,
            cols: 80,
            cwd: dir.path(),
            env: &[],
            term: "dumb",
            nudge_winch: false,
            debug_dump: false,
            exec_replace: false,
            capture_launch_env: false,
            jar: Some(spec),
            record: None,
            record_process: None,
            earlier: crate::pane::earlier::Earlier::None,
            forget: crate::pane::earlier::Forget::default(),
            keep_unfinished: false,
        })
        .unwrap();
        let rx = host.event_rx.take().unwrap();
        let mut seen = Vec::new();
        let mut patience = crate::patience::Patience::new("its program to start");
        while !String::from_utf8_lossy(&seen).contains("ready") {
            match rx.try_recv() {
                Ok(PtyEvent::Bytes(b)) => seen.extend(b),
                Ok(PtyEvent::Closed) | Err(std::sync::mpsc::TryRecvError::Disconnected) => panic!(
                    "its program's output ended before it started: {:?}",
                    String::from_utf8_lossy(&seen)
                ),
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    patience.tick(|| format!("it printed {:?}", String::from_utf8_lossy(&seen)));
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
        }
        let program = i32::try_from(host.process_id().unwrap()).unwrap();
        // spyc goes, leaving the jar; then the program ends, and its user
        // ends the jar.
        host.sever_jar();
        std::mem::forget(host);
        kill_process(Pid::from_raw(program).unwrap(), Signal::TERM).unwrap();
        let said_by_jar = |key: &str| {
            spyc_jar::client::describe(&socket)
                .ok()?
                .into_iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v)
        };
        crate::patience::until(
            "the jar to see its program end",
            Duration::from_millis(20),
            || said_by_jar("exit").is_some(),
        );
        let jar: i32 = said_by_jar("pid").expect("the jar's pid").parse().unwrap();
        kill_process(Pid::from_raw(jar).unwrap(), Signal::TERM).unwrap();
        crate::patience::until("the jar to go", Duration::from_millis(20), || {
            spyc_jar::lock::state(&socket) != spyc_jar::lock::LockState::Held
        });
        let aside = super::super::place::set_record_aside(&socket).expect("the jar's record");
        let said = aside_line(&aside);
        assert!(!said.contains("failed"), "{said}");
        assert!(
            said.contains(&format!("signal {}", Signal::TERM.as_raw())),
            "the listing doesn't say how its program ended: {said}"
        );
    }

    /// #1427: at most 64 records are set aside at one socket; past that the
    /// oldest goes, never the newest, and the newest says how many went, so
    /// the loss is told.
    #[test]
    fn past_64_records_set_aside_the_oldest_goes_and_the_newest_says_so() {
        let dir = super::super::test_dir::TestDir::new("jas");
        let place = place_in(dir.path());
        let socket = place.socket("eeeeeeeeeeeeeeee");
        let record = spyc_jar::record::path(&socket);
        for k in 1..=65 {
            std::fs::write(&record, format!("jar {k} failed\n")).unwrap();
            assert!(super::super::place::set_record_aside(&socket).is_some());
        }
        let asides = super::super::place::aside_records(place.sockets());
        assert_eq!(asides.len(), 64, "the bound: {asides:?}");
        let texts: Vec<String> = asides
            .iter()
            .map(|p| std::fs::read_to_string(p).unwrap())
            .collect();
        let holding = |line: &str| texts.iter().filter(|t| t.contains(line)).count();
        assert_eq!(holding("jar 1 failed\n"), 0, "the oldest went");
        assert_eq!(holding("jar 64 failed\n"), 1, "a newer record went");
        let newest: Vec<&String> = texts
            .iter()
            .filter(|t| t.contains("jar 65 failed\n"))
            .collect();
        assert_eq!(newest.len(), 1, "the newest is kept");
        assert!(
            newest[0].contains("1 older record"),
            "the newest says how many went: {:?}",
            newest[0]
        );
    }

    /// #1792: a record set aside that holds only notes, or lines spyc doesn't
    /// know, is listed as a record an earlier jar left, never as a failure.
    #[test]
    fn a_set_aside_record_of_notes_or_unknown_lines_isnt_listed_as_failed() {
        let dir = super::super::test_dir::TestDir::new("jan");
        let aside = dir.path().join("j.sock.1.log");
        // A note, a later jar's kind, and an unmarked line.
        for text in [
            "1 spyc-jar 3.0.0 pid 7 note: an upgrade gave up waiting on a copy\n",
            "2 spyc-jar 3.1.0 pid 7 something-new: what a later jar says\n",
            "a line with no marker\n",
        ] {
            std::fs::write(&aside, text).unwrap();
            let said = aside_line(&aside);
            assert!(
                !said.contains("failed") && said.contains("left a record"),
                "{text:?}: {said}"
            );
        }
    }

    /// #1792: what a record set aside quotes, on its tab's screen as the next
    /// jar starts or in `spyc --jars` on a terminal, is shown as a client
    /// shows a refusal's text: no escape sequence, no control character,
    /// nothing that reorders the text, and bounded.
    #[test]
    fn a_set_aside_records_quoted_text_is_shown_clean_and_bounded() {
        let dir = super::super::test_dir::TestDir::new("jaq");
        let aside = dir.path().join("j.sock.log.aside");
        let most = spyc_jar::client::SHOWN_AT_MOST;
        let hostile = "seen\x1b]0;a title\x07\x1b[2J\rfaked\u{202E}words\x08";
        let long = "y".repeat(4 * most);
        let bound = most + aside.display().to_string().chars().count() + 100;
        for marker in ["program-end", "something-new"] {
            for text in [hostile, &*long] {
                std::fs::write(&aside, format!("1 spyc-jar 3.0.0 pid 7 {marker}: {text}\n"))
                    .unwrap();
                for (reader, said) in [
                    ("the tab", super::super::link::aside_note(&aside)),
                    ("spyc --jars", aside_line(&aside)),
                ] {
                    assert!(
                        !said.chars().any(|c| c.is_control() || c == '\u{202E}'),
                        "{reader}, {marker}: {said:?}"
                    );
                    assert!(
                        said.chars().count() <= bound,
                        "{reader}, {marker}: {} characters",
                        said.chars().count()
                    );
                }
            }
        }
    }
}
