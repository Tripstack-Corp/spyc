//! #2554: another program rebuilds an archive spyc has listed, its members in
//! another order. A member not extracted yet is then read by the old list's
//! places: opened, yanked or edited, it must not be another's text.

use super::archives::{archives, files_named};
use super::*;

/// The members in the order spyc lists them, and in the other program's:
/// each text as long as the others, so `c.txt` is where `a.txt` was.
const LISTED: [&str; 3] = ["a.txt", "b.txt", "c.txt"];
const REBUILT: [&str; 3] = ["c.txt", "b.txt", "a.txt"];

const NAMES: [&str; 2] = ["pkg.zip", "pkg.tar"];

/// What spyc says of an archive that isn't the one it listed.
const SAID: &str = "changed on disk";

/// An archive of `order`, each member's text naming it.
fn packed(name: &str, order: [&str; 3]) -> Vec<u8> {
    let text = |member: &str| format!("the text of {member}\n").into_bytes();
    if name == "pkg.zip" {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for member in order {
            zip.start_file(member, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(&text(member)).unwrap();
        }
        return zip.finish().unwrap().into_inner();
    }
    let mut tar = tar::Builder::new(Vec::new());
    for member in order {
        let mut h = tar::Header::new_gnu();
        h.set_size(text(member).len() as u64);
        h.set_mode(0o644);
        tar.append_data(&mut h, member, &text(member)[..]).unwrap();
    }
    tar.into_inner().unwrap()
}

/// `member`'s text in the archive at `path`; `None` while it can't be read.
fn text_in(path: &Path, member: &str) -> Option<String> {
    use std::io::Read;
    let file = std::fs::File::open(path).ok()?;
    let mut text = String::new();
    if path.extension()? == "zip" {
        let mut zip = zip::ZipArchive::new(file).ok()?;
        zip.by_name(member).ok()?.read_to_string(&mut text).ok()?;
    } else {
        let mut tar = tar::Archive::new(file);
        let mut entries = tar.entries().ok()?.flatten();
        let mut found = entries.find(|e| e.path().is_ok_and(|p| p == Path::new(member)))?;
        found.read_to_string(&mut text).ok()?;
    }
    Some(text)
}

/// Put an archive of `order` at `name`'s path as another program does: a new
/// file moved there.
fn put(dirs: &Dirs, name: &str, order: [&str; 3]) {
    let new = dirs.root.path().join("new");
    std::fs::write(&new, packed(name, order)).unwrap();
    std::fs::rename(new, dirs.project.join(name)).unwrap();
}

/// A spyc in the archive `name`, which is rebuilt since, its cursor on
/// `c.txt`; its editor is one that says it ran.
fn on_a_rebuilt_archives_member(dirs: &Dirs, name: &str) -> Attached {
    put(dirs, name, LISTED);
    let script = dirs.home.join("editor");
    std::fs::write(&script, "cp \"$1\" \"$0.had\"\n").unwrap();
    let editor = PathBuf::from(format!("/bin/sh {}", script.display()));
    let spyc = Attached::start_env(dirs, &[], &[("EDITOR", &editor)]);
    spyc.wait_drawn(&dirs.mark());
    eventually("the cursor is on the archive", || dirs.context_shows(name));
    spyc.type_keys(b"\r");
    eventually("the archive is entered", || dirs.context_shows("a.txt"));
    put(dirs, name, REBUILT);
    spyc.type_keys(b"G");
    eventually("the cursor is on the member", || {
        dirs.context_shows("c.txt")
    });
    spyc
}

/// The extracted copy of `c.txt`, if there is one.
fn copy_of_c(dirs: &Dirs) -> Option<PathBuf> {
    files_named(&archives(dirs), "c.txt").pop()
}

/// Whether `spyc` has shown `what`. While it hasn't, its window changes size,
/// so that it draws whole lines: a line drawn over another sends only what
/// differs. Never as a key is on its way: spyc may read a key that comes with a
/// change of size only once another follows.
fn shows(spyc: &Attached, what: &str) -> bool {
    static WIDER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let shown = spyc.text().contains(what);
    if !shown {
        std::thread::sleep(READ_POLL);
        let wider = WIDER.fetch_xor(true, std::sync::atomic::Ordering::Relaxed);
        spyc.resize(30, if wider { 111 } else { 110 });
        std::thread::sleep(READ_POLL);
    }
    shown
}

/// `key` on the member of a rebuilt archive extracts nothing, and says why
/// and what to do.
fn refused_by(key: &[u8]) {
    for name in NAMES {
        let dirs = Dirs::new();
        let mut spyc = on_a_rebuilt_archives_member(&dirs, name);
        spyc.type_keys(key);
        eventually("the member is extracted or refused", || {
            copy_of_c(&dirs).is_some() || shows(&spyc, SAID)
        });
        let got = copy_of_c(&dirs).map(|copy| std::fs::read_to_string(copy).unwrap());
        assert_eq!(got, None, "{name}: extracted as c.txt");
        eventually("it says what to do", || shows(&spyc, ":archive unmount"));
        assert!(!dirs.home.join("editor.had").exists(), "{name}: an editor");
        spyc.quit_spyc();
    }
}

#[test]
fn a_member_of_a_rebuilt_archive_isnt_opened_as_anothers_text() {
    refused_by(b"\r");
}

#[test]
fn a_member_of_a_rebuilt_archive_isnt_yanked_as_anothers_text() {
    refused_by(b"yy");
}

#[test]
fn a_member_of_a_rebuilt_archive_isnt_edited_as_anothers_text() {
    refused_by(b"e");
}

/// The archive is back as it was before the write, which then goes ahead: the
/// edit is to the member's own text.
#[test]
fn an_edit_made_while_another_archive_was_there_is_to_the_members_own_text() {
    for name in NAMES {
        let dirs = Dirs::new();
        let mut spyc = on_a_rebuilt_archives_member(&dirs, name);
        spyc.type_keys(b"\r");
        eventually("the member is extracted or refused", || {
            copy_of_c(&dirs).is_some() || shows(&spyc, SAID)
        });
        put(&dirs, name, LISTED);
        if copy_of_c(&dirs).is_none() {
            spyc.type_keys(b"\r");
            eventually("the member is extracted", || copy_of_c(&dirs).is_some());
        }
        spyc.wait_for("the member is shown", "the text of");
        spyc.type_keys(b"q");
        let copy = copy_of_c(&dirs).unwrap();
        let had = std::fs::read_to_string(&copy).unwrap();
        std::fs::write(&copy, had + "and an edit\n").unwrap();
        spyc.wait_for("the change is noticed", "~1");
        spyc.type_keys(b":archive write\r");
        let at = dirs.project.join(name);
        let edited = || text_in(&at, "c.txt").filter(|t| t.contains("and an edit"));
        eventually("the edit is written", || edited().is_some());
        assert_eq!(
            edited().unwrap(),
            "the text of c.txt\nand an edit\n",
            "{name}"
        );
        spyc.quit_spyc();
    }
}
