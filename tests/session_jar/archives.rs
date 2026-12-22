//! #2464: a session with an archive's unwritten changes, ended from outside
//! it. `spyc shutdown` names the archives in its question, and a spyc that is
//! killed leaves the changes for the next one to say where they are.

use super::*;

/// What an agent saves over the extracted copy of the archive's `a.txt`.
const EDITED: &str = "changed by an agent, never written back\n";

/// A session in its own jar whose `pkg.zip` has one unwritten change: its
/// `a.txt`, extracted to be read, saved over by another program, and noticed.
fn with_an_unwritten_change(dirs: &Dirs) -> Jar {
    let mut zip = zip::ZipWriter::new(std::fs::File::create(dirs.project.join("pkg.zip")).unwrap());
    zip.start_file("a.txt", zip::write::SimpleFileOptions::default())
        .unwrap();
    zip.write_all(b"as archived\n").unwrap();
    zip.finish().unwrap();
    let jar = session(dirs, NAME);
    let terminal = Terminal::attach(&jar, (30, 100), PLAIN);
    terminal.wait_for("the session drawn", NAME);
    eventually("the cursor is on the archive", || {
        dirs.context_shows("pkg.zip")
    });
    terminal.type_keys(b"\r");
    eventually("the archive is entered", || dirs.context_shows("a.txt"));
    terminal.type_keys(b"\r");
    let mut copy = None;
    eventually("the member is extracted and shown", || {
        copy = files_named(&archives(dirs), "a.txt").pop();
        copy.is_some() && terminal.text().contains("as archived")
    });
    terminal.type_keys(b"q");
    std::fs::write(copy.expect("the extracted copy"), EDITED).unwrap();
    terminal.wait_for("the change is noticed", "~1");
    jar
}

/// Where spyc extracts what it reads from an archive.
fn archives(dirs: &Dirs) -> PathBuf {
    dirs.state.join("spyc/archives")
}

/// Every file called `name` anywhere under `dir`.
fn files_named(dir: &Path, name: &str) -> Vec<PathBuf> {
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
    files_named(&archives(dirs), "a.txt")
        .iter()
        .any(|f| std::fs::read_to_string(f).is_ok_and(|t| t == EDITED))
}

/// `spyc shutdown` with `args`, `answer` typed at its question: whether it
/// succeeded, and what it said.
fn shutdown(dirs: &Dirs, args: &[&str], answer: &str) -> (bool, String) {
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
    stdin.write_all(answer.as_bytes()).unwrap();
    drop(stdin);
    let out = child.wait_with_output().unwrap();
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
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
