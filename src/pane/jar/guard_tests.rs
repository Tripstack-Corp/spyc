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
    const ALLOWED: [(&str, &str); 4] = [
        ("jar/life.rs", "signal_group"),
        ("held.rs", "end"),
        ("upgrade.rs", "end_group"),
        ("validation.rs", "validate"),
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
        sends.len() >= 5,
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
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("crates/spyc-jar/src/upgrade.rs");
    let text = std::fs::read_to_string(&src).unwrap();
    let production = crate::guard_support::production_half(&text);
    let body: String = production
        .split("pub fn resume() -> anyhow::Result<()> {")
        .nth(1)
        .and_then(|rest| rest.split("\n}\n").next())
        .expect("premise: upgrade.rs has `resume`")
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
