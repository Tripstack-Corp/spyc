//! Source guards of the jar crate from the 3.0.x clean-up: each keeps one
//! pattern out of `crates/spyc-jar/src`, every site of it, and fails closed
//! when it finds nothing to check.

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

/// Review finding A5 (issue #1426), every site: after an upgrade's `exec`,
/// nothing in the new image's `resume` returns early. Each failure there
/// (receiving the descriptors, the head, the blob, decoding, starting) goes
/// on to the held mode with whatever crossed; a `?`, `bail!` or `return`
/// in its body would end the image, and the program with it.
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

/// Review finding B9 (issue #1443), every site: a wake can't be lost. Every
/// notify of the jar's condition variables (`cv`, `park_cv`, `inbox_cv`)
/// goes through a `wake` that takes the variable's lock first, or one that
/// is handed the guard of a lock already held: a waiter looks at what it
/// waits for under that lock and then waits, so a change made outside it and
/// notified in between wakes nobody (a `replay` once waited out the writer's
/// tick so). Found by `grep -rn notify_ crates/spyc-jar/src`. The two other
/// condition variables are notified only after a change made under their
/// own lock: the start's gate (`Gate::settle`), the held mode's
/// `childless` (`held.rs`'s `reap`) and a bounded step's slot
/// (`threads::within`).
#[test]
fn every_wake_in_the_jar_takes_its_waiters_lock() {
    const ALLOWED: [(&str, &str); 8] = [
        ("jar/mod.rs", "wake"),
        ("jar/mod.rs", "wake_held"),
        ("jar/mod.rs", "wake_parked"),
        ("jar/mod.rs", "wake_parked_held"),
        ("jar/mod.rs", "wake_inbox"),
        ("jar/mod.rs", "settle"),
        ("held.rs", "reap"),
        ("threads.rs", "within"),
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

/// The v1 inventory's F2: `JAR_PROTOCOL.md`'s version-1 text names every key
/// a version-1 jar's description carries, a held jar's included, so a
/// client knows what it may read. The keys are the `("key", …)` pairs
/// `describe.rs` and `held.rs` build.
#[test]
#[ignore = "red until the version-1 frozen-text PR: the key list leaves out exit_linger"]
fn the_protocol_names_every_key_a_jar_describes() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let doc = std::fs::read_to_string(root.join("docs/JAR_PROTOCOL.md")).unwrap();
    let (_, rest) = doc
        .split_once("### What freezes for good")
        .expect("premise: JAR_PROTOCOL.md has its version-1 sections' opening heading");
    let (v1, _) = rest
        .split_once("### A jar's time limits")
        .expect("premise: JAR_PROTOCOL.md has the heading that closes its version-1 sections");
    let mut keys = Vec::new();
    for file in [
        "crates/spyc-jar/src/jar/describe.rs",
        "crates/spyc-jar/src/held.rs",
    ] {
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
                keys.push((file, k.to_string()));
            }
            opened = t.ends_with('(');
        }
    }
    assert!(
        keys.len() >= 25 && keys.iter().any(|(_, k)| k == "program_pid"),
        "premise: the scan finds the jar's description keys: {keys:?}"
    );
    let unnamed: Vec<_> = keys
        .iter()
        .filter(|(_, k)| !v1.contains(&format!("`{k}`")))
        .collect();
    assert!(
        unnamed.is_empty(),
        "a key a version-1 jar describes that the protocol doesn't name: {unnamed:?}"
    );
}
