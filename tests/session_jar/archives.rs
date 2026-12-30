//! #2464: a session with an archive's unwritten changes, ended from outside
//! it. `spyc shutdown` names the archives in its question, and a spyc that is
//! killed leaves the changes for the next one to say where they are.

use super::*;

/// What an agent saves over the extracted copy of the archive's `a.txt`.
pub const EDITED: &str = "changed by an agent, never written back\n";

/// A session in its own jar whose `pkg.zip` has one unwritten change: its
/// `a.txt`, extracted to be read, saved over by another program, and noticed.
fn with_an_unwritten_change(dirs: &Dirs) -> Jar {
    let (jar, terminal) = with_the_member_shown(dirs, &[]);
    terminal.type_keys(b"q");
    std::fs::write(extracted(dirs), EDITED).unwrap();
    terminal.wait_for("the change is noticed", "~1");
    jar
}

/// The archive's extracted `a.txt`.
fn extracted(dirs: &Dirs) -> PathBuf {
    let copy = files_named(&archives(dirs), "a.txt").pop();
    copy.expect("the extracted copy")
}

/// A session in its own jar, `extra` in its environment, reading the `a.txt`
/// of its `pkg.zip` in the pager; and the terminal attached to it.
fn with_the_member_shown(dirs: &Dirs, extra: &[(&str, &Path)]) -> (Jar, Terminal) {
    let mut zip = zip::ZipWriter::new(std::fs::File::create(dirs.project.join("pkg.zip")).unwrap());
    zip.start_file("a.txt", zip::write::SimpleFileOptions::default())
        .unwrap();
    zip.write_all(b"as archived\n").unwrap();
    zip.finish().unwrap();
    let jar = Jar::start_env(dirs, session_socket(dirs, NAME), extra);
    keep_token(dirs, NAME);
    jar.wait_for_spyc();
    let terminal = Terminal::attach(&jar, (30, 100), PLAIN);
    terminal.wait_for("the session drawn", NAME);
    eventually("the cursor is on the archive", || {
        dirs.context_shows("pkg.zip")
    });
    terminal.type_keys(b"\r");
    eventually("the archive is entered", || dirs.context_shows("a.txt"));
    terminal.type_keys(b"\r");
    eventually("the member is extracted and shown", || {
        !files_named(&archives(dirs), "a.txt").is_empty() && terminal.text().contains("as archived")
    });
    (jar, terminal)
}

/// Where spyc extracts what it reads from an archive.
pub fn archives(dirs: &Dirs) -> PathBuf {
    dirs.state.join("spyc/archives")
}

/// Every file called `name` anywhere under `dir`.
pub fn files_named(dir: &Path, name: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            found.extend(files_named(&entry.path(), name));
        } else if entry.file_name() == name {
            found.push(entry.path());
        }
    }
    found
}

/// Whether the change is still anywhere spyc keeps an archive's files.
fn kept(dirs: &Dirs) -> bool {
    kept_as(dirs, EDITED)
}

/// The same for `a.txt` saved as `text`.
fn kept_as(dirs: &Dirs, text: &str) -> bool {
    files_named(&archives(dirs), "a.txt")
        .iter()
        .any(|f| std::fs::read_to_string(f).is_ok_and(|t| t == text))
}

/// `spyc shutdown` with `args`, `answer` typed at its question: whether it
/// succeeded, and what it said.
pub fn shutdown(dirs: &Dirs, args: &[&str], answer: &str) -> (bool, String) {
    shutdown_while(dirs, args, answer, || {})
}

/// [`shutdown`], with `meanwhile` done once it has asked, its question still
/// unanswered.
pub fn shutdown_while(
    dirs: &Dirs,
    args: &[&str],
    answer: &str,
    meanwhile: impl FnOnce(),
) -> (bool, String) {
    use std::io::Read;
    let mut child = Command::new(env!("CARGO_BIN_EXE_spyc"))
        .arg("shutdown")
        .args(args)
        .env_clear()
        .env(test_jars::LIFELINE, test_jars::lifeline())
        .envs(dirs.env())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .fork_spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let mut asked = Vec::new();
    let mut byte = [0];
    while !asked.ends_with(b"[y/N] ") && stderr.read(&mut byte).unwrap() > 0 {
        asked.push(byte[0]);
    }
    meanwhile();
    stdin.write_all(answer.as_bytes()).unwrap();
    drop(stdin);
    stderr.read_to_end(&mut asked).unwrap();
    let out = child.wait_with_output().unwrap();
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&asked)
    );
    (out.status.success(), said)
}

/// `spyc shutdown`'s question names the archive whose changes it would drop;
/// a no keeps session and changes; `-y` ends both and says what it dropped.
#[test]
fn a_shutdown_names_the_archives_whose_changes_it_drops() {
    let dirs = Dirs::new();
    let jar = with_an_unwritten_change(&dirs);
    let archive = dirs.project.join("pkg.zip");
    let (_, said) = shutdown(&dirs, &[NAME], "n\n");
    let (names, asks) = (said.find("pkg.zip"), said.find("[y/N]"));
    assert!(
        said.contains("unwritten changes")
            && matches!((names, asks), (Some(name), Some(ask)) if name < ask),
        "its question doesn't name the archive: {said}"
    );
    assert!(spyc_runs(&jar) && kept(&dirs), "a no dropped something");
    let (ok, said) = shutdown(&dirs, &[NAME, "-y"], "");
    assert!(ok && !said.contains("[y/N]"), "{said}");
    assert!(
        said.contains("dropped") && said.contains("pkg.zip"),
        "it doesn't say what it dropped: {said}"
    );
    assert!(!kept(&dirs), "the changes let go are still kept");
    assert!(archive.exists(), "the archive itself went");
}

/// A yes lets go what the question named: the member saved once more while it
/// waited is kept, and the terminal says so.
#[test]
fn a_change_saved_while_a_shutdown_asks_is_kept() {
    const LATER: &str = "saved while the question waited\n";
    let dirs = Dirs::new();
    let _jar = with_an_unwritten_change(&dirs);
    let (ok, said) = shutdown_while(&dirs, &[NAME], "y\n", || {
        std::fs::write(extracted(&dirs), LATER).unwrap();
    });
    assert!(ok, "{said}");
    assert!(
        kept_as(&dirs, LATER),
        "the later change was dropped: {said}"
    );
    assert!(
        said.contains("An archive changed again after it was listed was kept whole instead"),
        "it says it dropped it: {said}"
    );
}

/// `e` stops spyc's loop until the editor exits. A spyc ended meanwhile knows
/// nothing of what the editor saved: the next one keeps it and says so.
#[test]
fn a_save_in_an_open_editor_is_kept_and_named_after_its_spyc_ends() {
    let dirs = Dirs::new();
    let script = dirs.home.join("editor");
    // Open until its terminal goes, as an editor is.
    std::fs::write(
        &script,
        format!(
            "printf '{}\\n' > \"$1\"\n: > \"$0.open\"\nexec cat\n",
            EDITED.trim_end()
        ),
    )
    .unwrap();
    let editor = PathBuf::from(format!("/bin/sh {}", script.display()));
    let (jar, terminal) = with_the_member_shown(&dirs, &[("EDITOR", &editor)]);
    terminal.type_keys(b"q");
    terminal.type_keys(b"e");
    eventually("the editor has saved and is open", || {
        dirs.home.join("editor.open").exists()
    });
    let spyc = spyc_of(&jar);
    send_signal(spyc, rustix::process::Signal::TERM);
    eventually("the session's spyc is gone", || !runs(spyc));
    let next = session(&dirs, OTHER);
    let terminal = Terminal::attach(&next, (30, 200), PLAIN);
    terminal.wait_for("the next session drawn", OTHER);
    assert!(kept(&dirs), "the next spyc kept nothing of the save");
    terminal.wait_for("it says so", "unwritten changes");
}

/// A spyc killed, or ended by a terminate signal, can ask nobody: the next
/// spyc keeps the changes and says where they are.
fn the_next_spyc_says_where_the_changes_are(signal: rustix::process::Signal) {
    let dirs = Dirs::new();
    let jar = with_an_unwritten_change(&dirs);
    let spyc = spyc_of(&jar);
    send_signal(spyc, signal);
    eventually("the session's spyc is gone", || !runs(spyc));
    assert!(kept(&dirs), "premise: the change outlives its spyc");
    let next = session(&dirs, OTHER);
    let terminal = Terminal::attach(&next, (30, 200), PLAIN);
    terminal.wait_for("the next session drawn", OTHER);
    assert!(kept(&dirs), "the next spyc's start deleted the changes");
    let left: Vec<_> = std::fs::read_dir(archives(&dirs))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert!(
        matches!(&left[..], [only] if only.starts_with("unwritten-")),
        "not kept from the next sweep: {left:?}"
    );
    terminal.wait_for("it says so", "unwritten changes");
}

#[test]
fn a_killed_spycs_unwritten_changes_are_kept_and_named_at_the_next_start() {
    the_next_spyc_says_where_the_changes_are(rustix::process::Signal::KILL);
}

#[test]
fn a_terminated_spycs_unwritten_changes_are_kept_and_named_at_the_next_start() {
    the_next_spyc_says_where_the_changes_are(rustix::process::Signal::TERM);
}

/// `outer.zip`, holding only `inner.zip`, whose `a.txt` holds `text`.
fn one_in_another(dirs: &Dirs, text: &str) {
    let zip_of = |name: &str, bytes: &[u8]| {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(bytes).unwrap();
        zip.finish().unwrap().into_inner()
    };
    let outer = zip_of("inner.zip", &zip_of("a.txt", text.as_bytes()));
    std::fs::write(dirs.project.join("outer.zip"), outer).unwrap();
}

/// The `a.txt` in the `inner.zip` of `outer.zip` as it is on disk.
fn innermost(dirs: &Dirs) -> String {
    let member = |bytes: Vec<u8>, name: &str| {
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
        let mut found = Vec::new();
        std::io::Read::read_to_end(&mut zip.by_name(name).unwrap(), &mut found).unwrap();
        found
    };
    let outer = std::fs::read(dirs.project.join("outer.zip")).unwrap();
    String::from_utf8(member(member(outer, "inner.zip"), "a.txt")).unwrap()
}

/// A write of an archive inside another changes a file of that one's, which spyc
/// sees before it hears that the write is done: the outer one can be written
/// then.
#[test]
fn an_archive_written_inside_another_is_a_change_to_write_there() {
    let dirs = Dirs::new();
    one_in_another(&dirs, "as archived\n");
    let point = "archive.written";
    let pauses = read_back::pauses(&dirs, point);
    // A point stops spyc once: the second write passes it.
    let env: &[(&str, &Path)] = &[
        ("SPYC_PAUSE", Path::new(point)),
        ("SPYC_PAUSE_DIR", &pauses),
    ];
    let spyc = Attached::start_env(&dirs, &[], env);
    spyc.wait_drawn(&dirs.mark());
    let at = |what: &str| {
        patience::until_seen(
            &format!("the cursor on {what}"),
            Duration::from_millis(50),
            || dirs.context_shows(what),
            || screen::shown(&spyc.text(), (30, 100)),
        );
    };
    at("outer.zip");
    spyc.type_keys(b"\r");
    at("inner.zip");
    spyc.type_keys(b"\r");
    at("a.txt");
    spyc.type_keys(b"\r");
    spyc.wait_for("the member's viewer opens", "as archived");
    spyc.type_keys(b"q");
    let copy = files_named(&archives(&dirs), "a.txt").pop();
    std::fs::write(copy.expect("the extracted copy"), EDITED).unwrap();
    spyc.wait_for("the change is noticed", "~1");
    spyc.type_keys(b":archive write\r");
    let written = held_at_showing(pauses.join(point), || spyc.text());
    // Time to hear of the file the write put in the outer one's folder.
    std::thread::sleep(Duration::from_millis(500));
    drop(written);
    spyc.wait_for("the inner one is written", "write there too");
    let screen = || screen::shown(&spyc.text(), (30, 100));
    let shows = |what: &str, is: &dyn Fn(&str) -> bool| {
        patience::until_seen(what, Duration::from_millis(50), || is(&screen()), screen);
    };
    // It is refused while spyc reads the inner one again, so ask until it isn't.
    let refused = |shown: &str| shown.contains("is being read after its write");
    let mut read_again = patience::Patience::new("the inner one to be read again");
    loop {
        spyc.type_keys(b":archive unmount");
        shows("the command", &|now| now.contains(":archive unmount"));
        spyc.type_keys(b"\r");
        shows("an answer", &|now| {
            let asked = now.contains(":archive unmount");
            !asked && (now.contains("unmounted inner.zip") || refused(now))
        });
        if !refused(&screen()) {
            break;
        }
        read_again.tick(screen);
    }
    at("inner.zip");
    spyc.type_keys(b":archive write\r");
    eventually("the outer one has the change", || {
        innermost(&dirs) == EDITED
    });
}

/// Agents read where the user is from the context file. An archive that takes a
/// while to open is entered with no key typed since.
#[test]
fn the_context_names_the_member_of_an_archive_that_opened_slowly() {
    let dirs = Dirs::new();
    let mut tar = tar::Builder::new(std::fs::File::create(dirs.project.join("big.tar")).unwrap());
    for n in 0..40_000 {
        let mut h = tar::Header::new_gnu();
        h.set_size(0);
        h.set_mode(0o644);
        h.set_cksum();
        tar.append_data(&mut h, format!("m{n:05}.txt"), std::io::empty())
            .unwrap();
    }
    tar.finish().unwrap();
    let spyc = Attached::start(&dirs, &[]);
    spyc.wait_drawn(&dirs.mark());
    eventually("the cursor is on the archive", || {
        dirs.context_shows("big.tar")
    });
    spyc.type_keys(b"\r");
    spyc.wait_for("the archive is entered", "m00001.txt");
    eventually("the context names the member", || {
        dirs.context_shows("m00000.txt")
    });
}
