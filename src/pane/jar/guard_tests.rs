//! Source guards of the jar crate from the 3.0.x clean-up: each keeps one
//! pattern out of `crates/spyc-jar/src`, every site of it, and fails closed
//! when it finds nothing to check. The last keeps test-only state out of a
//! shipping build, on both sides of a jar's connection.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Issue #1343, every site: a signal the jar sends to a process group goes
/// through `life.rs`'s `signal_group`, which reaches a program too new to
/// lead its group yet, or to a group that is never the program's own: the
/// PTY's foreground group, read as the held mode ends, and an upgrade's own
/// children, each made a group's leader as it is spawned
/// (`process_group(0)`): a holder's and a validator's. Found by `grep -rn kill_process_group
/// crates/spyc-jar/src`. SPYC-TRAP `jar-signal-before-group`.
#[test]
fn every_signal_for_the_programs_group_reaches_its_first_instant() {
    const ALLOWED: [(&str, &str); 3] = [
        ("jar/life.rs", "signal_group"),
        ("held.rs", "end"),
        ("upgrade.rs", "end_group"),
    ];
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("crates/spyc-jar/src");
    let mut sends = Vec::new();
    let mut dirs = vec![src.clone()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
                continue;
            }
            if path.extension().is_none_or(|x| x != "rs") {
                continue;
            }
            let file = path
                .strip_prefix(&src)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            let text = std::fs::read_to_string(&path).unwrap();
            let mut function = String::new();
            for line in crate::guard_support::production_half(&text).lines() {
                let t = line.trim_start();
                if let Some(rest) = t
                    .split_once("fn ")
                    .filter(|(head, _)| !head.contains("//") && !head.contains('"'))
                    .map(|(_, rest)| rest)
                {
                    function = rest
                        .split(|c: char| !c.is_alphanumeric() && c != '_')
                        .next()
                        .unwrap_or_default()
                        .to_string();
                }
                if t.starts_with("//") || t.starts_with("use ") {
                    continue;
                }
                if t.contains("kill_process_group(") {
                    sends.push((file.clone(), function.clone(), t.to_string()));
                }
            }
        }
    }
    assert!(
        sends.len() >= 4,
        "premise: the scan finds the jar's group signals ({sends:?})"
    );
    let stray: Vec<_> = sends
        .iter()
        .filter(|(file, function, _)| !ALLOWED.iter().any(|(f, n)| file == f && function == n))
        .collect();
    assert!(
        stray.is_empty(),
        "a signal for the program's group outside `signal_group` is lost in the program's first instant: {stray:#?}"
    );
}

/// Issue #2083: an owner's signal goes under the very hold of the state's lock
/// that looked at the exit. Let go in between, the lock lets the exit be kept
/// and the program reaped, and the signal reaches whoever has its pid by then.
/// No run can hold a jar there, so its source is read. SPYC-TRAP
/// `jar-pid-held-until-exit-kept`.
#[test]
fn an_owners_signal_goes_under_the_hold_that_looked_at_the_exit() {
    const LOCK: &str = ".lock()";
    let life = Path::new(env!("CARGO_MANIFEST_DIR")).join("crates/spyc-jar/src/jar/life.rs");
    let text = std::fs::read_to_string(life).unwrap();
    let code =
        crate::guard_support::without_comments(&crate::guard_support::production_half(&text));
    let body = code
        .split_once("fn deliver_for(")
        .and_then(|(_, rest)| rest.split_once("\n}\n"))
        .map(|(body, _)| body)
        .expect("premise: `deliver_for` is in life.rs");
    // Its first look, for what a program that ended left, sends nothing.
    let (before, held) = body
        .rsplit_once(LOCK)
        .expect("premise: it takes the state's lock");
    assert_eq!(
        before.matches(LOCK).count(),
        1,
        "the state's lock is taken again between the look and the signal"
    );
    let look = held.find("st.exit.is_some()").expect("a look at the exit");
    let send = held.find("deliver(").expect("the signal's send");
    let done = held.find("drop(st)").unwrap_or(held.len());
    assert!(
        look < send && send < done,
        "the signal goes outside the hold that looked at the exit"
    );
}

/// Issue #1338, every site: the jar calls `accept` only through
/// `Room::accept`, which gives up its reserve descriptor first; an accept at
/// the descriptors' limit loses the connection it would have taken, on
/// macOS. Found by `grep -rn "\.accept()" crates/spyc-jar/src`: the jar's
/// acceptor and the held mode's. SPYC-TRAP `jar-accepts-with-room`.
#[test]
fn every_accept_in_the_jar_has_room_for_what_it_takes() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("crates/spyc-jar/src");
    let (mut accepts, mut rooms) = (Vec::new(), 0);
    let mut dirs = vec![src.clone()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
                continue;
            }
            if path.extension().is_none_or(|x| x != "rs") {
                continue;
            }
            let file = path
                .strip_prefix(&src)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            let text = std::fs::read_to_string(&path).unwrap();
            let mut function = String::new();
            for line in crate::guard_support::production_half(&text).lines() {
                let t = line.trim_start();
                if t.starts_with("//") {
                    continue;
                }
                if let Some((head, rest)) = t.split_once("fn ")
                    && !head.contains('"')
                    && !head.contains('.')
                {
                    function = rest
                        .split(|c: char| !c.is_alphanumeric() && c != '_')
                        .next()
                        .unwrap_or_default()
                        .to_string();
                }
                if t.contains(".accept()") {
                    accepts.push((file.clone(), function.clone(), t.to_string()));
                }
                rooms += usize::from(t.contains("room.accept("));
            }
        }
    }
    assert!(
        rooms >= 1 && !accepts.is_empty(),
        "premise: the scan finds the jar's accepts ({rooms} through a room, {accepts:?})"
    );
    let bare: Vec<_> = accepts
        .iter()
        .filter(|(file, function, _)| !(file == "jar/accept.rs" && function == "accept"))
        .collect();
    assert!(
        bare.is_empty(),
        "an accept with no descriptor in reserve loses a connection at the limit on macOS: {bare:#?}"
    );
}

/// Issue #1426, every site: after an upgrade's `exec`, nothing in the new
/// image's `resume` returns early. Each failure there (receiving the
/// descriptors, the head, the blob, decoding, starting) goes on to the held
/// mode with whatever crossed; a `?`, `bail!` or `return` in its body would
/// end the image, and the program with it.
#[test]
fn a_new_image_holds_what_crossed_whatever_fails() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("crates/spyc-jar/src/resume.rs");
    let text = std::fs::read_to_string(&src).unwrap();
    let production = crate::guard_support::production_half(&text);
    let body: String = production
        .split("pub fn resume() -> anyhow::Result<()> {")
        .nth(1)
        .and_then(|rest| rest.split("\n}\n").next())
        .expect("premise: resume.rs has `resume`")
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        body.contains("held::hold("),
        "premise: `resume` is the body that holds what crossed: {body}"
    );
    let early: Vec<&str> = body
        .lines()
        .filter(|l| l.contains(")?") || l.contains("bail!") || l.trim_start().starts_with("return"))
        .collect();
    assert!(
        early.is_empty(),
        "the new image's resume returns before it holds what crossed: {early:#?}"
    );
}

/// Issue #1443, every site: a wake can't be lost. Every notify of the jar's
/// condition variables (`cv`, `park_cv`, `inbox_cv`) goes through a `wake`
/// that takes the variable's lock first, or one that is handed the guard of a
/// lock already held: a waiter looks at what it waits for under that lock and
/// then waits, so a change made outside it and notified in between wakes
/// nobody (a `replay` once waited out the writer's tick so). Found by
/// `grep -rn notify_ crates/spyc-jar/src`. The other condition variables are
/// notified only after a change made under their own lock: the start's gate
/// (`Gate::settle`), the held mode's `childless` (`held.rs`'s `reap`) and a
/// bounded step's slot (`threads::within`), and so is what is typed into an
/// attach client (`Typed::change`).
#[test]
fn every_wake_in_the_jar_takes_its_waiters_lock() {
    const ALLOWED: [(&str, &str); 9] = [
        ("jar/mod.rs", "wake"),
        ("jar/mod.rs", "wake_held"),
        ("jar/mod.rs", "wake_parked"),
        ("jar/mod.rs", "wake_parked_held"),
        ("jar/mod.rs", "wake_inbox"),
        ("jar/mod.rs", "settle"),
        ("held.rs", "reap"),
        ("threads.rs", "within"),
        ("attach/typed.rs", "change"),
    ];
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("crates/spyc-jar/src");
    let mut notifies = Vec::new();
    let mut wakes = 0;
    let mut dirs = vec![src.clone()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
                continue;
            }
            if path.extension().is_none_or(|x| x != "rs") {
                continue;
            }
            let file = path
                .strip_prefix(&src)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            let text = std::fs::read_to_string(&path).unwrap();
            let mut function = String::new();
            for line in crate::guard_support::production_half(&text).lines() {
                let t = line.trim_start();
                if t.starts_with("//") {
                    continue;
                }
                if let Some((head, rest)) = t.split_once("fn ")
                    && !head.contains('"')
                    && !head.contains('.')
                {
                    function = rest
                        .split(|c: char| !c.is_alphanumeric() && c != '_')
                        .next()
                        .unwrap_or_default()
                        .to_string();
                }
                if t.contains(".notify_all()") || t.contains(".notify_one()") {
                    notifies.push((file.clone(), function.clone(), t.to_string()));
                }
                wakes += [
                    ".wake(",
                    ".wake_held(",
                    ".wake_parked(",
                    ".wake_parked_held(",
                    ".wake_inbox(",
                ]
                .iter()
                .filter(|w| t.contains(*w))
                .count();
            }
        }
    }
    assert!(
        notifies.len() >= 6,
        "premise: the scan finds the jar's notifies ({notifies:?})"
    );
    let bare: Vec<_> = notifies
        .iter()
        .filter(|(file, function, _)| !ALLOWED.iter().any(|(f, n)| file == f && function == n))
        .collect();
    assert!(
        bare.is_empty(),
        "a notify that doesn't take its waiters' lock can fall between a waiter's look and its wait: {bare:#?}"
    );
    assert!(
        wakes >= 15,
        "premise: the jar's wakes go through `wake` and its kin ({wakes} found)"
    );
}

/// Issue #1935, every site: the jar's client sets a timeout on a jar's
/// socket only through `client.rs`'s `set_timeout`, where a refused one
/// (macOS's `EINVAL` once the peer has closed, which Linux never answers)
/// is met, and which a debug build's `SPYC_JAR_TIMEOUT_FAULT` reaches. The
/// scan reads every file of `crates/spyc-jar/src` for the bare names that
/// set a socket's timeout, called or not, so a function pointer or a helper
/// in another file is a site too. Each site found must be one of `SITES`,
/// the jar's own included, and each of `SITES` must be found: a site added,
/// moved or gone fails it. Found by `grep -rnw
/// "set_read_timeout\|set_write_timeout" crates/spyc-jar/src`.
#[test]
fn the_client_sets_a_jar_sockets_timeouts_in_one_place() {
    const NAMES: [&str; 5] = [
        "set_read_timeout",
        "set_write_timeout",
        "set_socket_timeout",
        "SO_RCVTIMEO",
        "SO_SNDTIMEO",
    ];
    // (file, function, name, why it may set one there)
    const SITES: [(&str, &str, &str, &str); 9] = [
        (
            "client.rs",
            "set_timeout",
            "set_read_timeout",
            "the client's one place",
        ),
        (
            "client.rs",
            "set_timeout",
            "set_write_timeout",
            "the client's one place",
        ),
        (
            "held.rs",
            "carried",
            "set_read_timeout",
            "a held jar, on a connection that crossed",
        ),
        (
            "held.rs",
            "carried",
            "set_write_timeout",
            "a held jar, on a connection that crossed",
        ),
        (
            "held.rs",
            "lookup",
            "set_write_timeout",
            "a held jar, on a lookup",
        ),
        (
            "held.rs",
            "lookup",
            "set_write_timeout",
            "a held jar, on a lookup from its welcome",
        ),
        (
            "jar/accept.rs",
            "serve",
            "set_write_timeout",
            "the jar, on a new connection",
        ),
        (
            "jar/accept.rs",
            "serve",
            "set_write_timeout",
            "the jar, its welcome sent",
        ),
        (
            "jar/conn.rs",
            "stream_log",
            "set_write_timeout",
            "the jar's writer to a connection",
        ),
    ];
    let ident = |c: char| c.is_alphanumeric() || c == '_';
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("crates/spyc-jar/src");
    let mut files = 0;
    let mut found = Vec::new();
    let mut dirs = vec![src.clone()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
                continue;
            }
            if path.extension().is_none_or(|x| x != "rs") {
                continue;
            }
            files += 1;
            let file = path
                .strip_prefix(&src)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            let text = std::fs::read_to_string(&path).unwrap();
            let mut function = String::new();
            for line in crate::guard_support::production_half(&text).lines() {
                let t = line.trim_start();
                if t.starts_with("//") {
                    continue;
                }
                if let Some(rest) = t
                    .split_once("fn ")
                    .filter(|(head, _)| !head.contains('"') && !head.contains('.'))
                    .map(|(_, rest)| rest)
                {
                    function = rest
                        .split(|c: char| !ident(c))
                        .next()
                        .unwrap_or_default()
                        .to_string();
                }
                for name in NAMES {
                    for (at, _) in t.match_indices(name) {
                        let before = t[..at].chars().next_back();
                        let after = t[at + name.len()..].chars().next();
                        if !before.is_some_and(ident) && !after.is_some_and(ident) {
                            found.push((file.clone(), function.clone(), name.to_string()));
                        }
                    }
                }
            }
        }
    }
    assert!(
        files >= 20,
        "premise: the scan reads the jar crate's files ({files} read)"
    );
    assert!(
        found
            .iter()
            .filter(|(file, function, _)| file == "client.rs" && function == "set_timeout")
            .count()
            >= 2,
        "premise: the scan finds the client's timeouts, both in `set_timeout` ({found:?})"
    );
    let mut missing: Vec<_> = SITES
        .iter()
        .map(|(file, function, name, _)| {
            (
                (*file).to_string(),
                (*function).to_string(),
                (*name).to_string(),
            )
        })
        .collect();
    let mut stray = Vec::new();
    for site in found {
        match missing.iter().position(|s| *s == site) {
            Some(i) => {
                missing.swap_remove(i);
            }
            None => stray.push(site),
        }
    }
    assert!(
        stray.is_empty(),
        "a timeout set on a socket outside `SITES` is, on the client's side, refused on macOS once the jar has closed, where no test on Linux sees it: {stray:#?}"
    );
    assert!(
        missing.is_empty(),
        "a site of `SITES` is gone or has moved; its entry goes with it: {missing:#?}"
    );
}

/// `wire-v1.md`'s version-1 text names every key a version-1 jar's
/// description carries, each in the list it belongs to, so a client knows
/// what it may read: the `("key", …)` pairs `describe.rs` builds in the
/// paragraph that lists a jar's keys, and those `held.rs` builds in "Contain,
/// as built"'s bullet for a held jar's `describe`.
#[test]
fn the_protocol_names_every_key_a_jar_describes() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let doc = protocol_doc();
    let (_, rest) = doc
        .split_once("### What freezes for good")
        .expect("premise: wire-v1.md has its version-1 sections' opening heading");
    let (v1, _) = rest
        .split_once("### A jar's time limits")
        .expect("premise: wire-v1.md has the heading that closes its version-1 sections");
    let mut keys = Vec::new();
    for (file, opening) in [
        (
            "crates/spyc-jar/src/jar/describe.rs",
            "A version-1 jar describes itself with",
        ),
        (
            "crates/spyc-jar/src/held.rs",
            "A new connection may look the jar up.",
        ),
    ] {
        let list = passage(v1, opening);
        let src = std::fs::read_to_string(root.join(file)).unwrap();
        let mut opened = false;
        for line in crate::guard_support::production_half(&src).lines() {
            let t = line.trim();
            // `("key", value)` on one line, or `(` then `"key",` on the next.
            let key = t
                .strip_prefix("(\"")
                .or_else(|| t.strip_prefix('"').filter(|_| opened))
                .and_then(|rest| rest.split_once("\","))
                .map(|(k, _)| k)
                .filter(|k| !k.is_empty() && k.chars().all(|c| c.is_ascii_lowercase() || c == '_'));
            if let Some(k) = key {
                keys.push((file, k.to_string(), list));
            }
            opened = t.ends_with('(');
        }
    }
    for (file, key, at_least) in [
        ("crates/spyc-jar/src/jar/describe.rs", "program_pid", 20),
        ("crates/spyc-jar/src/held.rs", "drained", 5),
    ] {
        let found: Vec<_> = keys.iter().filter(|(f, ..)| *f == file).collect();
        assert!(
            found.len() >= at_least && found.iter().any(|(_, k, _)| k == key),
            "premise: the scan finds {file}'s description keys: {found:?}"
        );
    }
    let unnamed: Vec<_> = keys
        .iter()
        .filter(|(_, k, list)| !list.contains(&format!("`{k}`")))
        .map(|(file, k, _)| (file, k))
        .collect();
    assert!(
        unnamed.is_empty(),
        "a key a version-1 jar describes that the protocol's list for it doesn't name: {unnamed:?}"
    );
}

/// The paragraph or list item of `text` that `opening` begins: up to the
/// next blank line or the next bullet.
fn passage<'a>(text: &'a str, opening: &str) -> &'a str {
    let at = text
        .find(opening)
        .unwrap_or_else(|| panic!("premise: wire-v1.md's version-1 text has {opening:?}"));
    let rest = &text[at..];
    let end = [rest.find("\n\n"), rest.find("\n- ")]
        .into_iter()
        .flatten()
        .min()
        .unwrap_or(rest.len());
    &rest[..end]
}

/// `rows` by their first cell, failing on a repeated one: a second row for
/// one limit, kind or reason, wrong or right, would hide behind the other.
fn unique_rows<K: Ord + std::fmt::Debug, V>(
    table: &str,
    rows: impl IntoIterator<Item = (K, V)>,
) -> BTreeMap<K, V> {
    use std::collections::btree_map::Entry;
    let mut map = BTreeMap::new();
    for (key, value) in rows {
        match map.entry(key) {
            Entry::Vacant(e) => {
                e.insert(value);
            }
            Entry::Occupied(e) => panic!("the {table} table has two rows for {:?}", e.key()),
        }
    }
    map
}

/// `docs/architecture/jars/wire-v1.md`, version 1's text, read whole.
fn protocol_doc() -> String {
    let page = "docs/architecture/jars/wire-v1.md";
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(page))
        .unwrap_or_else(|e| panic!("premise: {page} reads: {e}"))
}

/// The cells of each row of the first table after `heading` in `doc`, its
/// header and rule left out.
fn table_after<'a>(doc: &'a str, heading: &str) -> Vec<Vec<&'a str>> {
    let (_, rest) = doc
        .split_once(heading)
        .unwrap_or_else(|| panic!("premise: wire-v1.md has {heading:?}"));
    rest.lines()
        .map(str::trim)
        .skip_while(|l| !l.starts_with('|'))
        .take_while(|l| l.starts_with('|'))
        .skip(2)
        .map(|l| l.trim_matches('|').split('|').map(str::trim).collect())
        .collect()
}

/// `crates/spyc-jar/src/<file>`'s production half.
fn jar_source(file: &str) -> String {
    let src = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("crates/spyc-jar/src")
            .join(file),
    )
    .unwrap_or_else(|e| panic!("premise: {file} reads: {e}"));
    crate::guard_support::production_half(&src)
}

/// spyc says that nothing ran where a jar refuses its first owner with reason 0
/// (`welcome::start_refused`), so the jar may give an owner that reason only
/// where its program's start made no process: here, each place that gives it.
#[test]
fn a_jar_refuses_an_owner_unspecified_only_where_its_program_didnt_start() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("crates/spyc-jar/src");
    let mut given = Vec::new();
    let mut dirs = vec![src.clone()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
                continue;
            }
            if path.extension().is_none_or(|x| x != "rs") {
                continue;
            }
            let file = path.strip_prefix(&src).unwrap().to_str().unwrap();
            let lines = jar_source(file);
            given.extend(
                (lines.lines().map(str::trim))
                    .filter(|l| l.contains("reason::UNSPECIFIED") && !l.starts_with("//"))
                    .map(|l| (file.to_string(), l.to_string())),
            );
        }
    }
    given.sort();
    let expected = [
        ("jar/accept.rs", "reason::UNSPECIFIED,"),
        ("jar/accept.rs", "refuse(reason::UNSPECIFIED, why.clone());"),
        ("jar/conn.rs", "reason: reason::UNSPECIFIED,"),
    ]
    .map(|(f, l)| (f.to_string(), l.to_string()));
    assert_eq!(given, expected, "each place that gives reason 0");
    let accept = jar_source("jar/accept.rs");
    let squashed: String = accept.split_whitespace().collect::<Vec<_>>().join(" ");
    for shape in [
        // The first: never an owner's.
        "Role::Lookup | Role::Owner => Ok(()), Role::Reader | Role::Program if",
        // The second: the start's own error.
        "match shared.start_program(&st) { Ok(Some(pid)) => \
         super::life::watch_start(shared, pid, st.log.head), Ok(None) => {} Err(e) => { \
         drop(st); let why = format!(\"the program didn't start:",
    ] {
        assert!(squashed.contains(shape), "accept.rs no longer has: {shape}");
    }
    // The third answers a detach, which only a welcomed owner sends.
    let conn = jar_source("jar/conn.rs");
    assert!(conn.contains("the owner wasn't detached: no thread for it"));
    // The start's error is the spawn's own: nothing after it can fail, in the
    // spawn's function or in the one that calls it.
    for (file, to_its_end) in [
        (
            "pty.rs",
            "let child = cmd.spawn().context(\"spawn the program\")?; Ok(child.id()) }",
        ),
        (
            "jar/mod.rs",
            "let pid = crate::pty::start(&self.cfg, slave); drop(fds); let pid = pid?; \
             self.child_pid.store(pid, Ordering::SeqCst); self.wake_held(st); Ok(Some(pid)) }",
        ),
    ] {
        let source = jar_source(file);
        let squashed: String = source.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            squashed.contains(to_its_end),
            "{file}: a jar's start can fail once its program has a process"
        );
    }
}

/// #2698: spyc says that nothing ran where a new jar ends with 1
/// (`welcome::ran_nothing`), so a jar may end so only where it made its program
/// no process: here, each place that ends one with it. The jar's `main` does
/// too, at its start's error, which comes before it takes a connection.
#[test]
fn a_jar_ends_with_a_failure_only_where_its_program_didnt_start() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("crates/spyc-jar/src");
    let squashed = |file: &str| -> String {
        let code = jar_source(file);
        code.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    let mut ends = Vec::new();
    let mut dirs = vec![src.clone()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|x| x == "rs") {
                let file = path.strip_prefix(&src).unwrap().to_str().unwrap();
                let code = squashed(file);
                let ends_with_1 =
                    code.matches("socket, 1,").count() + code.matches("exit(1)").count();
                ends.extend((0..ends_with_1).map(|_| file.to_string()));
            }
        }
    }
    ends.sort();
    assert_eq!(
        ends,
        [
            // `--detach`, which runs no program: its jar is a child of it.
            "cli.rs",
            "jar/accept.rs",
            // A test's jar, that test gone: its program is ended first.
            "jar/lifeline.rs",
        ]
    );
    for (file, shape) in [
        (
            "jar/accept.rs",
            "Ok(None) => {} Err(e) => { drop(st); let why = format!(",
        ),
        (
            "jar/accept.rs",
            "refuse(reason::UNSPECIFIED, why.clone()); \
             super::end::end(&shared.cfg.socket, 1, &why); }",
        ),
        (
            "jar/lifeline.rs",
            "super::life::end_program(&shared); super::end::end(&shared.cfg.socket, 1,",
        ),
        // Nothing after the program's spawn can fail its start.
        (
            "pty.rs",
            "let child = cmd.spawn().context(\"spawn the program\")?; Ok(child.id()) }",
        ),
        (
            "jar/mod.rs",
            "let pid = pid?; self.child_pid.store(pid, Ordering::SeqCst); self.wake_held(st); \
             Ok(Some(pid)) }",
        ),
        // A start's error comes before a connection is taken.
        (
            "jar/mod.rs",
            "let shared = self.launch()?; accept_loop(&shared) }",
        ),
        ("jar/mod.rs", "fn accept_loop(shared: &Arc<Shared>) -> ! {"),
    ] {
        assert!(
            squashed(file).contains(shape),
            "{file} no longer has: {shape}"
        );
    }
}

/// #2091: "A jar's time limits" gives each limit `spyc_jar::limits`
/// publishes at the value the jar keeps, so a client sizing its waits from
/// the table outwaits the jar. A new published `Duration` fails this until
/// it has a row or is named here as one the table leaves out.
#[test]
fn the_protocols_limits_table_gives_the_jars_limits() {
    use spyc_jar::limits;
    const NOT_TABLED: [&str; 2] = ["SHORTEST_WAIT", "ASK_HOLDS"];
    let tabled = [
        ("PARKED_AT_MOST", limits::PARKED_AT_MOST),
        ("UPGRADE_AT_MOST", limits::UPGRADE_AT_MOST),
        ("OWNER_DEADLINE", limits::OWNER_DEADLINE),
    ];
    let published: BTreeSet<String> = jar_source("limits.rs")
        .lines()
        .filter_map(|l| l.trim().strip_prefix("pub const "))
        .filter_map(|l| l.split_once(": Duration"))
        .map(|(name, _)| name.to_string())
        .collect();
    assert!(
        published.contains("PARKED_AT_MOST"),
        "premise: the scan finds limits.rs's published limits: {published:?}"
    );
    let named: BTreeSet<String> = tabled
        .iter()
        .map(|(n, _)| (*n).to_string())
        .chain(NOT_TABLED.iter().map(|n| (*n).to_string()))
        .collect();
    assert_eq!(
        published, named,
        "a limit limits.rs publishes isn't in this guard, or one here is gone"
    );
    let doc = protocol_doc();
    let rows: BTreeMap<&str, &str> = unique_rows(
        "limits",
        table_after(&doc, "### A jar's time limits")
            .into_iter()
            .filter(|cells| cells.len() >= 3 && cells[0].starts_with('`'))
            .map(|cells| (cells[0].trim_matches('`'), cells[1])),
    );
    let wanted: BTreeSet<&str> = tabled.iter().map(|(n, _)| *n).collect();
    assert_eq!(
        rows.keys().copied().collect::<BTreeSet<_>>(),
        wanted,
        "the limits table's named rows aren't the jar's published limits"
    );
    for (name, value) in tabled {
        assert_eq!(value.subsec_nanos(), 0, "premise: {name} is whole seconds");
        assert_eq!(
            rows[name],
            format!("{} s", value.as_secs()),
            "the limits table gives {name} a value the jar doesn't keep"
        );
    }
}

/// #2091: the kinds table names each kind `proto.rs` gives a number below
/// 240, by its number, and each reserved number as reserved, and nothing
/// else: a released client reads the table as the wire.
#[test]
fn the_protocols_kinds_table_is_the_jars_kinds() {
    let mut kinds = BTreeMap::new();
    for line in jar_source("proto.rs").lines() {
        let Some((name, number)) = line
            .trim()
            .strip_prefix("const ")
            .and_then(|l| l.split_once(": u8 = "))
        else {
            continue;
        };
        let number: u8 = number
            .trim_end_matches(';')
            .parse()
            .unwrap_or_else(|e| panic!("premise: kind {name} is a decimal number: {e}"));
        // 240 to 254 are test builds' kinds, which no table names.
        if number < 240 {
            kinds.insert(number, format!("`{}`", name.to_ascii_lowercase()));
        }
    }
    for &reserved in spyc_jar::proto::RESERVED_KINDS {
        assert!(
            kinds.insert(reserved, "reserved".to_string()).is_none(),
            "a reserved kind, {reserved}, is also a kind proto.rs names"
        );
    }
    assert!(
        kinds.len() >= 30 && kinds.get(&1).is_some_and(|k| k == "`hello`"),
        "premise: the scan finds proto.rs's kinds: {kinds:?}"
    );
    let doc = protocol_doc();
    let table: BTreeMap<u8, String> = unique_rows(
        "kinds",
        table_after(&doc, "### The rest of version 1")
            .into_iter()
            .map(|cells| {
                let number = cells[0].parse().unwrap_or_else(|e| {
                    panic!("a kinds row whose number doesn't read: {cells:?}: {e}")
                });
                (number, cells[1].to_string())
            }),
    );
    assert_eq!(
        table, kinds,
        "the kinds table isn't the kinds proto.rs numbers"
    );
}

/// #2091: the reason table under `refused` has a row for each reason
/// `proto::reason` numbers, and none other, since a client acts on the
/// number alone.
#[test]
fn the_protocols_reason_table_is_the_jars_reasons() {
    let src = jar_source("proto.rs");
    let (_, block) = src
        .split_once("pub mod reason {")
        .expect("premise: proto.rs has its reason module");
    let (block, _) = block
        .split_once("\n}")
        .expect("premise: proto.rs's reason module ends");
    let reasons: BTreeSet<u16> = block
        .lines()
        .filter_map(|l| l.trim().strip_prefix("pub const "))
        .filter_map(|l| l.split_once(": u16 = "))
        .map(|(name, n)| {
            n.trim_end_matches(';')
                .parse()
                .unwrap_or_else(|e| panic!("premise: reason {name} is a decimal number: {e}"))
        })
        .collect();
    assert!(
        reasons.len() >= 10 && reasons.contains(&0),
        "premise: the scan finds proto.rs's reasons: {reasons:?}"
    );
    let doc = protocol_doc();
    let table: BTreeSet<u16> = unique_rows(
        "reason",
        table_after(&doc, "- **`refused`:**")
            .into_iter()
            .map(|cells| {
                let number: u16 = cells[0].parse().unwrap_or_else(|e| {
                    panic!("a reason row whose number doesn't read: {cells:?}: {e}")
                });
                (number, ())
            }),
    )
    .into_keys()
    .collect();
    assert_eq!(
        table, reasons,
        "the reason table isn't the reasons proto.rs numbers"
    );
}

/// #2091: the protocol's text gives each role, signal and snapshot format the
/// number the jar gives it, in the sentence a client's author reads.
/// `crates/spyc-jar/tests/v1_numbers.rs` holds the numbers themselves.
#[test]
fn the_protocols_roles_signals_and_formats_are_the_jars_numbers() {
    use spyc_jar::proto::{JarSignal, Role, SNAPSHOT_BINARY, SNAPSHOT_VT};
    let doc = protocol_doc();
    let hello = passage(&doc, "- **The `hello`,**");
    let roles = format!(
        "owner {}, reader {}, lookup {}, program {}",
        Role::Owner as u8,
        Role::Reader as u8,
        Role::Lookup as u8,
        Role::Program as u8,
    );
    assert!(hello.contains(&roles), "no {roles:?} in {hello:?}");
    let payloads: BTreeMap<&str, &str> = table_after(&doc, "### The rest of version 1")
        .into_iter()
        .map(|cells| (cells[1], cells[2]))
        .collect();
    let signals = format!(
        "{} interrupt, {} terminate, {} kill, {} stop, {} continue, {} hang up",
        JarSignal::Interrupt as i32,
        JarSignal::Terminate as i32,
        JarSignal::Kill as i32,
        JarSignal::Stop as i32,
        JarSignal::Continue as i32,
        JarSignal::Hangup as i32,
    );
    let formats = format!("u16: {SNAPSHOT_BINARY} binary, {SNAPSHOT_VT} VT");
    for (kind, numbers) in [("`signal`", signals), ("`store_snapshot`", formats)] {
        let row = payloads[kind];
        assert!(row.contains(&numbers), "{kind}: no {numbers:?} in {row:?}");
    }
}

/// #2094: `spyc-jar program-events` stands in for a jar's program in tests,
/// so each piece of it in `cli.rs` (its arm, its function, its tick) is built
/// in debug builds only.
#[test]
fn the_program_events_stand_in_is_in_no_release_build() {
    const ONLY_IN_DEBUG: &str = "#[cfg(debug_assertions)]";
    let src = jar_source("cli.rs");
    let code: Vec<&str> = src
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("//"))
        .collect();
    let mut in_release = Vec::new();
    for opening in [
        "Some(\"program-events\") =>",
        "fn program_events(",
        "const PROGRAM_EVENTS_TICK:",
    ] {
        let at: Vec<usize> = (0..code.len())
            .filter(|&i| code[i].starts_with(opening))
            .collect();
        let [at] = at[..] else {
            panic!("premise: cli.rs has {opening:?} once: {at:?}");
        };
        if at == 0 || code[at - 1] != ONLY_IN_DEBUG {
            in_release.push(opening);
        }
    }
    assert!(
        in_release.is_empty(),
        "a release build of spyc-jar has a test's stand-in: {in_release:?}"
    );
}

/// Every time constant in the `spyc-jar` crate, by what running out costs: a
/// new timer fails this until it is classified. A running jar keeps its
/// compiled-in timers for its whole life, so each is sized for its kind
/// before it ships. A parked one is part of `limits::PARKED_AT_MOST`, which
/// clients outwait (SPYC-TRAP `jar-outwait`). None runs out after an
/// upgrade's `exec`: running out there loses something, so what waits
/// there ends on an event (#2077).
#[test]
fn every_timer_in_the_jar_is_classified_by_what_running_out_costs() {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Kind {
        /// Before an upgrade's `exec`, the program served: nothing is lost,
        /// so a long backstop.
        Served,
        /// Before the `exec`, the program parked: the jar unparks and reports
        /// busy, so short.
        Parked,
        /// A peer's deadline: running out ends a lease or a connection, so
        /// sized for a starved but live peer.
        Peer,
        /// Running out fails a jar's start; nothing running is lost.
        Start,
        /// Running out ends a program that is being ended anyway.
        Ending,
        /// How often something is looked at, not a wait.
        Poll,
        /// A limit published for clients, made from the others.
        Limit,
        /// Never runs out: what it keeps ends on an event (a capture's exit
        /// collected by its owner), or it only says that a wait goes on.
        Unbounded,
        /// A command-line client's own wait (`attach`, `upgrade`, a lookup):
        /// running out ends that command with an error; nothing in a jar is lost.
        Command,
        /// A floor that keeps a computed wait from being zero, which a socket
        /// takes as none, waiting for ever.
        Floor,
        /// How long a jar keeps something for an owner that isn't there, or
        /// remembers what one asked: running out drops it.
        Keep,
        /// An attached client's wait for the rest of what its terminal is writing:
        /// running out takes what came for typed, and it goes to the program.
        Typed,
        /// How long the second of two signals waits for the first to be
        /// acted on: running out sends it anyway.
        Order,
        /// A debug build's stretch of a deadline, for a test that tells "at
        /// once" from "at the deadline"; a release build has none.
        DebugStretch,
        /// A test's wait (`patience`, behind `test-support`): running out
        /// fails a hung test; no build that ships has it.
        TestWait,
    }
    use Kind::{
        Command, DebugStretch, Ending, Floor, Keep, Limit, Order, Parked, Peer, Poll, Served,
        Start, TestWait, Typed, Unbounded,
    };
    const TIMERS: [(&str, Kind); 62] = [
        ("ATTACH_WAIT", Command),
        ("ANSWER_REST", Typed),
        ("ATTACH_PING", Poll),
        ("SIZE_POLL", Poll),
        ("WRITE_STALL", Peer),
        ("RECONNECT_RETRY", Poll),
        ("INPUT_RETRY", Poll),
        ("HOLD_LOOK", Poll),
        ("SHORTEST_WAIT", Floor),
        ("PARK_POLL", Poll),
        ("VALIDATOR_POLL", Poll),
        ("SILENCE", Poll),
        ("LOOK", Poll),
        ("CONNECT_RETRY", Poll),
        ("DESCRIBE_WAIT", Command),
        ("DESCRIBE_PATIENCE", Unbounded),
        ("DESCRIBE_POLL", Poll),
        ("ACCEPT_RETRY", Poll),
        ("LOCK_RETRY", Poll),
        ("ASK_EVERY", Poll),
        ("EXIT_LINGER", Keep),
        ("ASK_HOLDS", Keep),
        ("COMMAND_WAIT", Command),
        ("UPGRADE_ANSWER_WAIT", Command),
        ("PROGRAM_EVENTS_TICK", Poll),
        ("END_GRACE", Ending),
        ("END_POLL", Poll),
        ("FIRST_VALIDATION", Served),
        ("FIRST_START", Served),
        ("UNTIL_READ", Unbounded),
        ("PARK_DEADLINE", Parked),
        ("FLUSH_DEADLINE", Parked),
        ("PARKED_VALIDATION", Parked),
        ("OUTPUT_GRACE", Parked),
        ("HOLDER_ANSWER", Parked),
        ("BLOB_NUDGE", Poll),
        ("OWNER_DEADLINE", Peer),
        ("FIRST_OWNER_GRACE", Peer),
        ("FRAME_DEADLINE", Peer),
        ("LOOKUP_DEADLINE", Peer),
        ("WELCOME_WAIT", Peer),
        ("REST_OF_FRAME", Peer),
        ("WAIT", Peer),
        ("ENDING_GRACE", Start),
        ("START_NOTICE_AFTER", Start),
        ("HANGUP_GRACE", Ending),
        ("HOLDER_POLL", Poll),
        ("TICK", Poll),
        ("SOCKET_CHECK", Poll),
        ("SOCKET_RETRY", Poll),
        ("GAP_POLL", Poll),
        ("STOPPED_POLL", Poll),
        ("STOP_POLL", Poll),
        ("STOP_SEEN", Order),
        ("LOOK", Poll),
        ("PARKED_AT_MOST", Limit),
        ("UPGRADE_AT_MOST", Limit),
        ("STRETCHED", DebugStretch),
        ("HANG_GUARD", TestWait),
        ("SAY_EVERY", TestWait),
        ("SAMPLER_AT_MOST", TestWait),
        ("SAMPLER_POLL", TestWait),
    ];
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("crates/spyc-jar/src");
    // Each timer's name, and the files it is in.
    let mut found = BTreeMap::<String, BTreeSet<String>>::new();
    let mut dirs = vec![src.clone()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
                continue;
            }
            if path.extension().is_none_or(|x| x != "rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            for line in crate::guard_support::production_half(&text).lines() {
                let Some((head, rest)) = line.split_once(": ") else {
                    continue;
                };
                if let Some(name) = head.trim_start().split("const ").nth(1)
                    && rest.contains("Duration =")
                {
                    let file = path.strip_prefix(&src).unwrap().display().to_string();
                    found.entry(name.to_string()).or_default().insert(file);
                }
            }
        }
    }
    assert!(
        found.contains_key("FIRST_VALIDATION"),
        "premise: the scan finds timers"
    );
    let listed: BTreeSet<String> = TIMERS.iter().map(|(n, _)| (*n).to_string()).collect();
    assert_eq!(
        found.keys().cloned().collect::<BTreeSet<_>>(),
        listed,
        "every time constant in spyc-jar is classified by what running out costs"
    );
    let test_waits: Vec<&str> = (TIMERS.iter())
        .filter(|(_, kind)| *kind == TestWait)
        .map(|(name, _)| *name)
        .collect();
    let elsewhere = test_waits_elsewhere(&test_waits, &found);
    assert!(
        elsewhere.is_empty(),
        "a test's wait is in no build that ships, so it is only {TEST_WAIT_FILE}'s \
         (or its {TEST_WAIT_DIR} modules'): {elsewhere:?}"
    );
    let limits = std::fs::read_to_string(src.join("limits.rs")).unwrap();
    let parked_at_most = crate::guard_support::production_half(&limits)
        .split("pub const PARKED_AT_MOST")
        .nth(1)
        .and_then(|rest| rest.split(';').next())
        .map(str::to_string)
        .expect("PARKED_AT_MOST's definition");
    for (name, kind) in TIMERS {
        if kind == Parked {
            assert!(
                parked_at_most.contains(name),
                "{name} parks the jar, so it is part of PARKED_AT_MOST"
            );
        }
    }
}

/// The one file a timer classified as a test's wait may be in, with its
/// child modules in [`TEST_WAIT_DIR`]: the tests' patience, behind
/// `test-support`, which no build that ships has.
const TEST_WAIT_FILE: &str = "patience.rs";

/// Where [`TEST_WAIT_FILE`]'s child modules are, behind the same feature.
const TEST_WAIT_DIR: &str = "patience/";

/// Each of `test_waits` found in a file but [`TEST_WAIT_FILE`], and where:
/// `found` names the files each timer is in.
fn test_waits_elsewhere(
    test_waits: &[&str],
    found: &BTreeMap<String, BTreeSet<String>>,
) -> Vec<String> {
    (test_waits.iter())
        .filter_map(|name| {
            let files = found.get(*name)?;
            (files
                .iter()
                .any(|f| f != TEST_WAIT_FILE && !f.starts_with(TEST_WAIT_DIR)))
            .then(|| format!("{name} in {files:?}"))
        })
        .collect()
}

/// A timer classified as a test's wait fails the timer guard anywhere but in
/// the tests' patience: a production timer filed as one would ship with
/// nothing said of what its running out costs.
#[test]
fn a_test_wait_outside_patience_fails_the_timer_guard() {
    let in_files =
        |files: &[&str]| -> BTreeSet<String> { files.iter().map(|f| (*f).to_string()).collect() };
    let found = BTreeMap::from([
        ("HANG_GUARD".to_string(), in_files(&["patience.rs"])),
        (
            "SAMPLER_AT_MOST".to_string(),
            in_files(&["patience/sampler.rs"]),
        ),
        ("OWNER_DEADLINE".to_string(), in_files(&["limits.rs"])),
        (
            "SAY_EVERY".to_string(),
            in_files(&["jar/mod.rs", "patience.rs"]),
        ),
    ]);
    assert_eq!(
        test_waits_elsewhere(&["HANG_GUARD", "SAMPLER_AT_MOST"], &found),
        Vec::<String>::new(),
        "patience's child modules are behind its feature too"
    );
    assert_eq!(
        test_waits_elsewhere(&["HANG_GUARD", "OWNER_DEADLINE", "SAY_EVERY"], &found),
        [
            r#"OWNER_DEADLINE in {"limits.rs"}"#,
            r#"SAY_EVERY in {"jar/mod.rs", "patience.rs"}"#,
        ]
    );
}

/// The file a `#[path]` attribute on `line` names, if it has one: `#[path =
/// "…"]`, or a `path = "…"` inside a `#[cfg_attr(…)]`.
fn path_attribute(line: &str) -> Option<&str> {
    let line = line.trim_start();
    if !line.starts_with("#[") {
        return None;
    }
    let at = line.find("path")?;
    let rest = line[at + "path".len()..].trim_start().strip_prefix('=')?;
    let rest = rest.trim_start().strip_prefix('"')?;
    rest.split('"').next()
}

/// Whether a `#[path]` names a file of the tests' patience: one under a
/// `patience/` directory, or a `patience.rs`.
fn pulls_in_patience(target: &str) -> bool {
    target.contains("patience/") || target.ends_with("patience.rs")
}

/// No code that ships pulls a file of the tests' patience in by `#[path]`:
/// one would ship its timers, which [`test_waits_elsewhere`] lets through as
/// test waits by their file. Production code of every crate is read (its
/// `production_half`), and each crate's tests, where patience is behind
/// `test-support` anyway, are not; nor `patience.rs`, whose child modules
/// are behind the same feature.
#[test]
fn no_shipping_module_pulls_in_patience_by_path() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"));
    let sources = crate::size_guard::rust_sources(repo);
    let mut read = 0;
    let mut pulled = Vec::new();
    for (file, src) in &sources {
        if file.starts_with("tests/")
            || crate::size_guard::is_test_module(file)
            || file == "crates/spyc-jar/src/patience.rs"
        {
            continue;
        }
        read += 1;
        for line in crate::guard_support::production_half(src).lines() {
            if path_attribute(line).is_some_and(pulls_in_patience) {
                pulled.push(format!("{file}: {}", line.trim()));
            }
        }
    }
    assert!(
        read > 300
            && sources
                .iter()
                .any(|(f, _)| f == "crates/spyc-jar/src/lib.rs"),
        "premise: the scan reads the production code, the jar's lib.rs among it ({read} files)"
    );
    assert!(
        pulled.is_empty(),
        "a module that ships pulls in the tests' patience, timers and all: {pulled:#?}"
    );
}

/// What the scan above takes for a `#[path]` into the tests' patience.
#[test]
fn a_path_into_patience_is_seen_in_each_form() {
    let pulls = |line: &str| path_attribute(line).is_some_and(pulls_in_patience);
    assert!(pulls(r#"#[path = "patience/shipped.rs"] pub mod shipped;"#));
    assert!(pulls(
        r#"    #[path="../crates/spyc-jar/src/patience/sampler.rs"]"#
    ));
    assert!(pulls(r#"#[path = "../src/patience.rs"]"#));
    assert!(pulls(r#"#[cfg_attr(unix, path = "patience/x.rs")]"#));
    assert!(!pulls(r#"#[path = "jar/shipped.rs"]"#));
    assert!(!pulls(r#"// #[path = "patience/x.rs"]"#));
    assert!(!pulls(r#"let path = "patience/x.rs";"#));
}

/// State and readers that only a test uses, each named only where a test
/// gate holds it: `(file, name)`. Ungated, each still builds and fails
/// nothing, and every shipping connection carries it.
const TEST_ONLY: [(&str, &str); 14] = [
    ("src/pane/jar/link.rs", "closed_until"),
    ("src/pane/jar/link.rs", "replay_note"),
    ("src/pane/jar/link.rs", "end_note"),
    ("src/pane/jar/mod.rs", "closed_until"),
    ("src/pane/jar/mod.rs", "replay_note"),
    ("src/pane/jar/mod.rs", "end_note"),
    ("src/pane/jar/snapshots.rs", "replay_note"),
    ("src/pane/jar/closing.rs", "closed_until"),
    ("src/pane/jar/closing.rs", "end_note"),
    ("src/pane/jar/closing.rs", "queued_kinds"),
    ("src/pane/jar/closing.rs", "closing"),
    ("crates/spyc-jar/src/client.rs", "queued_kinds"),
    ("crates/spyc-jar/src/client.rs", "closing"),
    ("src/pane/kitty.rs", "BETWEEN_READS"),
];

/// Whether `line` is a gate no shipping build passes: one
/// `guard_support::cfg_is_test` takes, or the one that has spyc-jar's own
/// tests and spyc's reach an item.
fn gates_to_tests(line: &str) -> bool {
    let line = line.trim();
    line.starts_with("#[cfg(")
        && (crate::guard_support::cfg_is_test(line)
            || line == r#"#[cfg(any(test, feature = "test-support"))]"#)
}

/// Each line of `src` that an item or block gated to tests holds: the item
/// after a [`gates_to_tests`] gate (other attributes passed over), one line, or when it opens a brace, every line through the one closing it.
fn test_gated(src: &str) -> Vec<bool> {
    let code = crate::guard_support::code_only(src);
    let lines: Vec<&str> = code.lines().collect();
    let mut gated = vec![false; lines.len()];
    // `code_only` blanks the feature's name: a gate is read as it is written,
    // where the code has one.
    for (i, (line, written)) in lines.iter().zip(src.lines()).enumerate() {
        if !(line.trim().starts_with("#[cfg(") && gates_to_tests(written)) {
            continue;
        }
        let mut k = i + 1;
        while k < lines.len() && (lines[k].trim().is_empty() || lines[k].trim().starts_with("#[")) {
            k += 1;
        }
        let mut depth = 0usize;
        while k < lines.len() {
            gated[k] = true;
            depth += lines[k].matches('{').count();
            depth = depth.saturating_sub(lines[k].matches('}').count());
            k += 1;
            if depth == 0 {
                break;
            }
        }
    }
    gated
}

/// #1928: a gate that names `test` beside anything a shipping build has isn't
/// a test gate.
#[test]
fn only_a_gate_no_shipping_build_passes_is_a_test_gate() {
    let gates = |cfg: &str| test_gated(&format!("#[cfg({cfg})]\nstate: u8,\n"))[1];
    for cfg in [
        "test",
        "all(test, unix)",
        r#"any(test, feature = "test-support")"#,
    ] {
        assert!(gates(cfg), "{cfg} is a test gate");
    }
    for cfg in [
        "any(test, unix)",
        "not(test)",
        r#"any(test, feature = "differ")"#,
        r#"feature = "latest""#,
    ] {
        assert!(!gates(cfg), "{cfg} lets a shipping build through");
    }
}

/// Whether `line` names `name` as a whole identifier.
fn names(line: &str, name: &str) -> bool {
    let ident = |c: char| c.is_alphanumeric() || c == '_';
    line.match_indices(name).any(|(at, _)| {
        !line[..at].chars().next_back().is_some_and(ident)
            && !line[at + name.len()..].chars().next().is_some_and(ident)
    })
}

/// Every line that names a [`TEST_ONLY`] item sits under a test gate:
/// `cfg(test)` in spyc, `test-support` in spyc-jar, where spyc's tests
/// reach it.
#[test]
fn test_only_state_is_named_only_under_a_test_gate() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut seen = BTreeMap::new();
    let mut ungated = Vec::new();
    for (file, name) in TEST_ONLY {
        let src = std::fs::read_to_string(root.join(file)).unwrap();
        let code = crate::guard_support::code_only(&src);
        let gated = test_gated(&src);
        for (n, line) in code.lines().enumerate() {
            if names(line, name) {
                *seen.entry((file, name)).or_insert(0) += 1;
                if !gated[n] {
                    ungated.push(format!("{file}:{}: {}", n + 1, line.trim()));
                }
            }
        }
    }
    let unseen: Vec<_> = TEST_ONLY
        .iter()
        .filter(|item| !seen.contains_key(&(item.0, item.1)))
        .collect();
    assert!(
        unseen.is_empty(),
        "premise: each test-only item is named in its file: {unseen:?} found nowhere"
    );
    assert!(
        ungated.is_empty(),
        "test-only state named outside a test gate, so a shipping build carries it: {ungated:#?}"
    );
}

/// The functions of `lock.rs` that name the jar's lock file: they take it,
/// make it again, read it from a client, set its times or remove it.
const LOCK_FILE_FNS: [&str; 6] = ["take", "keep", "remake", "open_lock", "freshen", "forget"];

/// The functions of `lock.rs` that name the jar's lock file to a caller:
/// its path, and the two that open it without holding its lock.
const LOCK_FILE_READS: [&str; 3] = ["path", "state", "holder"];

/// The functions outside `lock.rs` that reach the jar's lock file, by name:
/// each runs only in a client's process, never in a jar's. `cli.rs`'s `main`
/// (and `main_built`, which calls it) start a jar too, and reach the file
/// only in their client arms, `describe` and `attach`.
const LOCK_FILE_CLIENTS: [(&str, &str); 16] = [
    ("attach.rs", "described"),
    ("attach.rs", "reconnect"),
    ("attach.rs", "relay"),
    ("attach.rs", "run"),
    ("cli.rs", "main"),
    ("cli.rs", "main_built"),
    ("cli.rs", "program_events"),
    ("cli.rs", "upgrade"),
    ("client.rs", "connect"),
    ("client.rs", "connect_waiting"),
    ("client.rs", "connect_while"),
    ("client.rs", "connect_within"),
    ("client.rs", "describe"),
    ("client.rs", "describe_within"),
    ("client.rs", "gone"),
    ("client.rs", "reach"),
];

/// Whether `line` calls `function` by its bare name, not defining it.
fn calls(line: &str, function: &str) -> bool {
    let call = format!("{function}(");
    line.match_indices(&call).any(|(at, _)| {
        let before = &line[..at];
        !before.ends_with("fn ")
            && !before
                .chars()
                .next_back()
                .is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '.')
    })
}

/// One file of the jar crate's production code, as the lock-file scan reads
/// it: its functions' lines, and the names its `use`s bring in.
struct JarFile {
    /// Each function's name and code lines, in order; `""` for the lines
    /// before the first.
    fns: Vec<(String, Vec<String>)>,
    /// Each name a `use` brings in, and the path it names.
    uses: BTreeMap<String, Vec<String>>,
    /// The paths a `use …::*` brings in whole.
    globs: Vec<Vec<String>>,
}

impl JarFile {
    fn new(code: &str) -> Self {
        let (mut fns, mut function) = (Vec::new(), (String::new(), Vec::new()));
        for line in code.lines() {
            let t = line.trim();
            if let Some(name) = defined(t) {
                fns.push(std::mem::replace(&mut function, (name, Vec::new())));
            }
            function.1.push(t.to_string());
        }
        fns.push(function);
        let (uses, globs) = uses_in(code);
        Self { fns, uses, globs }
    }

    fn defines(&self, function: &str) -> bool {
        self.fns.iter().any(|(name, _)| name == function)
    }
}

/// The function `line` defines, if it does: `fn name` at a word's start,
/// with no `.` before it.
fn defined(line: &str) -> Option<String> {
    let ident = |c: char| c.is_alphanumeric() || c == '_';
    let at = line
        .match_indices("fn ")
        .map(|(at, _)| at)
        .find(|at| !line[..*at].chars().next_back().is_some_and(ident))?;
    if line[..at].contains('.') {
        return None;
    }
    let name: String = line[at + 3..].chars().take_while(|c| ident(*c)).collect();
    (!name.is_empty()).then_some(name)
}

/// The names the `use`s in `code` bring in, each with the path it names,
/// and the paths they bring in whole (`…::*`).
fn uses_in(code: &str) -> (BTreeMap<String, Vec<String>>, Vec<Vec<String>>) {
    let (mut uses, mut globs) = (BTreeMap::new(), Vec::new());
    let mut open: Option<String> = None;
    for line in code.lines() {
        let t = line.trim();
        let text = if let Some(open) = open.take() {
            format!("{open} {t}")
        } else {
            let unmarked = t.strip_prefix("pub").map_or(t, |rest| {
                rest.split_once(' ').map_or(rest, |(_, item)| item)
            });
            let Some(tree) = unmarked.strip_prefix("use ") else {
                continue;
            };
            tree.to_string()
        };
        match text.split_once(';') {
            Some((tree, _)) => used_names(&[], &tidied(tree), &mut uses, &mut globs),
            None => open = Some(text),
        }
    }
    (uses, globs)
}

/// A `use` tree on one line, with no space in it but around `as`.
fn tidied(tree: &str) -> String {
    let mut tidy = tree.split_whitespace().collect::<Vec<_>>().join(" ");
    for mark in ["::", "{", "}", ","] {
        tidy = tidy
            .replace(&format!(" {mark}"), mark)
            .replace(&format!("{mark} "), mark);
    }
    tidy
}

/// Each name the `use` tree `tree` brings in under `prefix`, with the path
/// it names, into `uses`, and each path it brings in whole into `globs`.
fn used_names(
    prefix: &[String],
    tree: &str,
    uses: &mut BTreeMap<String, Vec<String>>,
    globs: &mut Vec<Vec<String>>,
) {
    let tree = tree.trim_start_matches("::");
    if tree.is_empty() {
        return;
    }
    if let Some((base, inner)) = tree.split_once('{') {
        let mut path = prefix.to_vec();
        path.extend(base.split("::").filter(|s| !s.is_empty()).map(String::from));
        for branch in top_level(inner.strip_suffix('}').unwrap_or(inner)) {
            used_names(&path, branch, uses, globs);
        }
        return;
    }
    let (named, alias) = tree
        .split_once(" as ")
        .map_or((tree, None), |(named, alias)| (named, Some(alias)));
    let mut path: Vec<String> = prefix
        .iter()
        .cloned()
        .chain(named.split("::").map(String::from))
        .collect();
    match path.last().map(String::as_str) {
        Some("*") => {
            path.pop();
            globs.push(path);
            return;
        }
        Some("self") => {
            path.pop();
        }
        _ => {}
    }
    let name = alias.map(str::to_string).or_else(|| path.last().cloned());
    if let Some(name) = name.filter(|name| name != "_") {
        uses.insert(name, path);
    }
}

/// `list` split at its commas outside braces.
fn top_level(list: &str) -> Vec<&str> {
    let (mut parts, mut depth, mut from) = (Vec::new(), 0_i32, 0);
    for (at, c) in list.char_indices() {
        match c {
            '{' => depth += 1,
            '}' => depth -= 1,
            ',' if depth == 0 => {
                parts.push(&list[from..at]);
                from = at + 1;
            }
            _ => {}
        }
    }
    parts.push(&list[from..]);
    parts
}

/// Each call in `line`: the path written before the function's name, and
/// the name. A method's call (`.name(`) and a function's definition are no
/// call here.
fn calls_in(line: &str) -> Vec<(Vec<String>, String)> {
    let ident = |c: char| c.is_alphanumeric() || c == '_';
    let chars: Vec<char> = line.chars().collect();
    let word_from = |end: usize| {
        let mut from = end;
        while from > 0 && ident(chars[from - 1]) {
            from -= 1;
        }
        from
    };
    let mut found = Vec::new();
    for (at, c) in chars.iter().enumerate() {
        let from = word_from(at);
        if *c != '(' || from == at {
            continue;
        }
        let (mut path, mut start) = (Vec::new(), from);
        while start >= 2 && chars[start - 1] == ':' && chars[start - 2] == ':' {
            let segment = word_from(start - 2);
            if segment == start - 2 {
                break;
            }
            path.insert(0, chars[segment..start - 2].iter().collect::<String>());
            start = segment;
        }
        let before: String = chars[..start].iter().collect();
        let before = before.trim_end();
        let defines = path.is_empty() && (before == "fn" || before.ends_with(" fn"));
        if (start > 0 && chars[start - 1] == '.') || defines {
            continue;
        }
        found.push((path, chars[from..at].iter().collect()));
    }
    found
}

/// The jar crate's production code, as the lock-file scan reads it.
struct JarCrate {
    /// Each file, by its path under `src`.
    files: BTreeMap<String, JarFile>,
    /// The file of each module, by its name: `jar/mod.rs` is `jar`'s.
    modules: BTreeMap<String, String>,
    /// The file that defines each type, by its name, for each name only one
    /// file defines.
    types: BTreeMap<String, String>,
}

impl JarCrate {
    fn read(src: &Path) -> Self {
        let mut files = BTreeMap::new();
        let mut dirs = vec![src.to_path_buf()];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    dirs.push(path);
                    continue;
                }
                if path.extension().is_none_or(|x| x != "rs") {
                    continue;
                }
                let file = path
                    .strip_prefix(src)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                let text = std::fs::read_to_string(&path).unwrap();
                let code =
                    crate::guard_support::code_only(&crate::guard_support::production_half(&text));
                files.insert(file, JarFile::new(&code));
            }
        }
        let modules = files
            .keys()
            .filter_map(|file| {
                let stem = file
                    .strip_suffix("/mod.rs")
                    .or_else(|| file.strip_suffix(".rs"))?;
                let name = stem.rsplit('/').next()?;
                (name != "lib").then(|| (name.to_string(), file.clone()))
            })
            .collect();
        let (mut types, mut twice) = (BTreeMap::new(), BTreeSet::new());
        for (file, jar_file) in &files {
            for line in jar_file.fns.iter().flat_map(|(_, lines)| lines) {
                let words: Vec<&str> = line.split_whitespace().collect();
                for pair in words.windows(2) {
                    if !matches!(pair[0], "struct" | "enum" | "trait") {
                        continue;
                    }
                    let name: String = pair[1]
                        .chars()
                        .take_while(|c| c.is_alphanumeric() || *c == '_')
                        .collect();
                    if types
                        .insert(name.clone(), file.clone())
                        .is_some_and(|other| other != *file)
                    {
                        twice.insert(name);
                    }
                }
            }
        }
        for name in twice {
            types.remove(&name);
        }
        Self {
            files,
            modules,
            types,
        }
    }

    /// The file of the module or type of this crate that `path` names last.
    fn module(&self, path: &[String]) -> Option<&String> {
        path.iter()
            .rev()
            .find_map(|s| self.types.get(s).or_else(|| self.modules.get(s)))
    }

    /// The function of this crate a call in `file` reaches, as its file and
    /// name: the `path` written before `name`, read through `file`'s `use`s.
    fn target(&self, file: &str, path: &[String], name: &str) -> Option<(String, String)> {
        let here = &self.files[file];
        let full: Vec<String> = match path.first().map(String::as_str) {
            None => match here.uses.get(name) {
                Some(full) => full.clone(),
                None if here.defines(name) => return Some((file.to_string(), name.to_string())),
                None => {
                    return here.globs.iter().find_map(|glob| {
                        let module = self.module(glob)?;
                        self.files[module]
                            .defines(name)
                            .then(|| (module.clone(), name.to_string()))
                    });
                }
            },
            Some("Self") => return Some((file.to_string(), name.to_string())),
            Some(first) => {
                let mut full = here
                    .uses
                    .get(first)
                    .cloned()
                    .unwrap_or_else(|| vec![first.to_string()]);
                full.extend(path[1..].iter().cloned());
                full.push(name.to_string());
                full
            }
        };
        let (name, path) = full.split_last()?;
        let first = path.first()?;
        let ours = matches!(first.as_str(), "crate" | "super" | "self")
            || self.module(std::slice::from_ref(first)).is_some();
        Some((self.module(path).filter(|_| ours)?.clone(), name.clone()))
    }
}

/// The functions of `lock.rs` that name its file (a bare call of a
/// [`LOCK_FILE_READS`] function), and each line that does in any other.
fn lock_own(krate: &JarCrate) -> (BTreeSet<String>, Vec<String>) {
    let (mut own, mut named) = (BTreeSet::new(), Vec::new());
    let fns = krate
        .files
        .get("lock.rs")
        .map_or(&[][..], |lock| lock.fns.as_slice());
    for (function, lines) in fns {
        for line in lines {
            if !LOCK_FILE_READS.iter().any(|f| calls(line, f)) {
                continue;
            }
            if LOCK_FILE_FNS.contains(&function.as_str()) {
                own.insert(function.clone());
            } else {
                named.push(format!("lock.rs: {function}: {line}"));
            }
        }
    }
    (own, named)
}

/// Each function outside `lock.rs` that reaches the jar's lock file, with
/// the first of its lines that does: one that calls a [`LOCK_FILE_READS`]
/// function by any path or `use` alias, names one as `lock::<name>`, or
/// calls a function that reaches the file, followed until no more are found.
fn reaching(krate: &JarCrate) -> BTreeMap<(String, String), String> {
    let mut reach = BTreeMap::new();
    loop {
        let found = reach.len();
        for (file, jar_file) in &krate.files {
            if file == "lock.rs" {
                continue;
            }
            for (function, lines) in &jar_file.fns {
                let at = (file.clone(), function.clone());
                if reach.contains_key(&at) {
                    continue;
                }
                let hit = lines.iter().find(|line| {
                    LOCK_FILE_READS
                        .iter()
                        .any(|f| names(line, &format!("lock::{f}")))
                        || calls_in(line).iter().any(|(path, name)| {
                            krate.target(file, path, name).is_some_and(|target| {
                                (target.0 == "lock.rs"
                                    && LOCK_FILE_READS.contains(&target.1.as_str()))
                                    || reach.contains_key(&target)
                            })
                        })
                });
                if let Some(line) = hit {
                    reach.insert(at, line.clone());
                }
            }
        }
        if reach.len() == found {
            return reach;
        }
    }
}

/// Issue #1742, every site: no code a jar runs opens its lock file but the
/// lock's own. An `fcntl` lock is the process's, so a descriptor of the file
/// opened and closed anywhere in the jar lets go of its lock. In `lock.rs`
/// only [`LOCK_FILE_FNS`] name the file; elsewhere only [`LOCK_FILE_CLIENTS`]
/// reach it, by name: through a call of a [`LOCK_FILE_READS`] function by any
/// path or `use` alias, or a call of a function that reaches it, followed
/// through the crate.
///
/// What the scan doesn't see: a lock path built by hand (the socket's path
/// with `.lock` pushed on, then opened), and a call through a method, a
/// function value or a trait. The behaviour tests catch a jar that reopens
/// its lock file at today's site, in `clear_dead_socket`:
/// `a_jar_holds_the_names_lock_after_it_removes_a_dead_socket` and the
/// dead-socket starts in `session_start_tests`.
#[test]
fn only_a_client_and_the_lock_itself_name_a_jars_lock_file() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("crates/spyc-jar/src");
    let krate = JarCrate::read(&src);
    let (own, mut named) = lock_own(&krate);
    let reach = reaching(&krate);
    let clients: BTreeSet<(String, String)> = LOCK_FILE_CLIENTS
        .iter()
        .map(|(file, function)| ((*file).to_string(), (*function).to_string()))
        .collect();
    named.extend(
        reach
            .iter()
            .filter(|(at, _)| !clients.contains(*at))
            .map(|((file, function), line)| format!("{file}: {function}: {line}")),
    );
    let unseen: Vec<_> = LOCK_FILE_FNS
        .iter()
        .filter(|f| !own.contains(**f))
        .collect();
    let unreached: Vec<_> = clients
        .iter()
        .filter(|at| !reach.contains_key(*at))
        .collect();
    assert!(
        unseen.is_empty() && unreached.is_empty(),
        "premise: the scan finds each of lock.rs's own functions naming its file ({unseen:?} found nowhere) and each client's function reaching it ({unreached:?} reach nothing)"
    );
    assert!(
        named.is_empty(),
        "the jar's own code reaches its lock file, and closing a descriptor of it lets go of the lock: {named:#?}"
    );
}

/// Issue #2077: an upgrade's holder learns that the jar's process has gone
/// from an event the kernel reports, never by asking for its parent on a
/// clock. A look every so often lets go of the sockets late, and a clock
/// that ends the hold loses them, so `hold_stdin`, which holds them, and
/// each `JarEnd::wait`, which it waits in, have no sleep, no `getppid` and
/// no time in them, and each wait passes the kernel no timeout (`None`).
#[test]
fn an_upgrades_holder_waits_on_an_event_never_a_clock() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("crates/spyc-jar/src/holder.rs");
    let text = std::fs::read_to_string(&path).unwrap();
    let production = crate::guard_support::production_half(&text);
    // A function's body: from `at` to the closing brace at its indent.
    let body_of = |at: usize, close: &str| {
        let rest = &production[at..];
        &rest[..rest.find(close).expect("premise: the function ends")]
    };
    let start = production
        .find("pub fn hold_stdin(")
        .expect("premise: holder.rs has `hold_stdin`");
    let hold = body_of(start, "\n}\n");
    assert!(
        hold.contains("jar_end.wait()"),
        "premise: `hold_stdin` waits on the jar's end: {hold}"
    );
    let waits: Vec<&str> = production
        .match_indices("    fn wait(&self) {\n")
        .map(|(at, _)| body_of(at, "\n    }\n"))
        .collect();
    assert!(
        waits.len() >= 2,
        "premise: a `JarEnd::wait` for macOS and one for Linux: {waits:?}"
    );
    let clock = |l: &&str| {
        ["sleep(", "getppid", "Instant::", "Duration::"]
            .iter()
            .any(|c| l.contains(c))
    };
    let clocks: Vec<&str> = std::iter::once(hold)
        .chain(waits.iter().copied())
        .flat_map(str::lines)
        .filter(clock)
        .collect();
    assert!(
        clocks.is_empty(),
        "the holder looks for the jar's end on a clock, or ends its hold on one: {clocks:?}"
    );
    for wait in &waits {
        assert!(
            wait.contains(", None)") && !wait.contains("Some("),
            "a `JarEnd::wait` passes the kernel a timeout: {wait}"
        );
    }
}

/// Issues #1959 and #2065, every site: no test makes a dead socket by closing
/// a listener at once. A child another test's thread forks meanwhile holds
/// that listener until it execs, and a connection to the "dead" socket is
/// taken; `spyc_jar::dead_socket` never listens. The site listed is in a
/// handover test, and is left as it is.
#[test]
fn no_test_makes_a_dead_socket_by_closing_a_listener() {
    const LISTED: [&str; 1] = ["tests/handover_faults.rs"];
    let (mut binds, mut closed) = (0, Vec::new());
    for (file, text) in crate::size_guard::rust_sources(Path::new(env!("CARGO_MANIFEST_DIR"))) {
        let code = crate::guard_support::code_only(&text);
        for (at, _) in code.match_indices("UnixListener::bind(") {
            binds += 1;
            let before = code[..at]
                .trim_end_matches(|c: char| c.is_alphanumeric() || c == '_' || c == ':')
                .trim_end();
            if before.ends_with("drop(") || before.ends_with("let _ =") {
                closed.push((file.clone(), code[..at].lines().count()));
            }
        }
    }
    assert!(
        binds > 50,
        "premise: the scan finds the tests' listeners ({binds})"
    );
    let (listed, stray): (Vec<_>, Vec<_>) = closed
        .into_iter()
        .partition(|(file, _)| LISTED.contains(&file.as_str()));
    assert!(
        stray.is_empty(),
        "a listener closed at once can still answer: use `spyc_jar::dead_socket`: {stray:#?}"
    );
    let mut listed: Vec<_> = listed.into_iter().map(|(file, _)| file).collect();
    listed.sort();
    assert_eq!(listed, LISTED, "a listed site has gone or grown");
}
