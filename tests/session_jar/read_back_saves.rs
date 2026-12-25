//! #2562: a member's extracted copy saved by an agent while spyc reads the
//! archive again after `:archive write`. That read extracts a compressed tar's
//! members anew, so the save is to a file spyc wrote a moment before, and must
//! not be taken for spyc's own.

use super::archives::{EDITED, archives, files_named};
use super::read_back::{LATE, SPYC, a_next_start, kept_folders, pauses, says_or_ends};
use super::*;

/// What is saved over a member once it is extracted again.
pub const LATEST: &str = "saved while the archive was read again\n";

/// Its members are all extracted as it is read.
pub const NAME: &str = "pkg.tar.gz";
/// A member of this one is extracted once it is asked for.
pub const ZIP: &str = "pkg.zip";
pub const TAR: &str = "pkg.tar";

/// spyc stops as a write has landed on its worker, and as the re-read has
/// extracted every member and the loop hasn't heard so.
const POINTS: &str = "archive.written,archive.extracted";

/// The extracted copy of `member` where another program knows it, in the open
/// archive's own tree: not in a folder spyc has beside that, whose name has a
/// dot, nor kept.
pub fn extracted(dirs: &Dirs, member: &str) -> Option<PathBuf> {
    let open = |at: &PathBuf| {
        let at = at.strip_prefix(archives(dirs)).unwrap().to_string_lossy();
        let tree = at.split('/').next().unwrap();
        !tree.contains('.') && !tree.starts_with("unwritten-")
    };
    files_named(&archives(dirs), member).into_iter().find(open)
}

/// The list of the archive's unwritten changes beside its extracted files.
pub fn listed(dirs: &Dirs) -> String {
    let lists = std::fs::read_dir(archives(dirs)).unwrap().flatten();
    let mut lists = lists.filter(|e| e.file_name().to_string_lossy().ends_with(".changed"));
    let list = lists.next();
    list.map_or_else(String::new, |list| {
        std::fs::read_to_string(list.path()).unwrap_or_default()
    })
}

/// Whether an archive is being read again: the list of the files spyc puts in
/// its tree is there from before that of its unwritten changes goes.
fn is_read_again(dirs: &Dirs) -> bool {
    let mut names = std::fs::read_dir(archives(dirs)).unwrap().flatten();
    names.any(|e| e.file_name().to_string_lossy().ends_with(".reading"))
}

/// How many files under `dir` hold `text` as `b.txt`.
pub fn copies_of_b(dir: &Path, text: &str) -> usize {
    let copies = files_named(dir, "b.txt").into_iter();
    copies
        .filter(|at| std::fs::read_to_string(at).is_ok_and(|t| t == text))
        .count()
}

/// A spyc that has written an edit to `a.txt` and extracted every member
/// again, `meanwhile` done as the write landed. It goes on once what this
/// returns is dropped.
fn extracted_again(dirs: &Dirs, meanwhile: impl FnOnce()) -> (Attached, spyc_jar::pause::Gate) {
    read_again(dirs, NAME, meanwhile)
}

/// The archive `name` of `members`, at its place in the project.
pub fn put(dirs: &Dirs, name: &str, members: &[&str]) {
    let to = std::fs::File::create(dirs.project.join(name)).unwrap();
    if name == ZIP {
        let mut zip = zip::ZipWriter::new(to);
        for &member in members {
            zip.start_file(member, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(b"as archived\n").unwrap();
        }
        zip.finish().unwrap();
        return;
    }
    let mut tar = tar::Builder::new(Vec::new());
    for &member in members {
        let text = b"as archived\n";
        let mut h = tar::Header::new_gnu();
        h.set_size(text.len() as u64);
        h.set_mode(0o644);
        tar.append_data(&mut h, member, &text[..]).unwrap();
    }
    let tar = tar.into_inner().unwrap();
    match name.rsplit_once('.').unwrap().1 {
        "gz" => {
            let mut gz = flate2::write::GzEncoder::new(to, flate2::Compression::fast());
            gz.write_all(&tar).unwrap();
            gz.finish().unwrap();
        }
        "zst" => zstd::stream::copy_encode(&tar[..], to, 0).unwrap(),
        _ => (&to).write_all(&tar).unwrap(),
    }
}

/// [`extracted_again`], of the archive `name`.
fn read_again(
    dirs: &Dirs,
    name: &str,
    meanwhile: impl FnOnce(),
) -> (Attached, spyc_jar::pause::Gate) {
    let (spyc, pauses) = written(dirs, name, POINTS, meanwhile);
    let held = held_at(pauses.join("archive.extracted"));
    (spyc, held)
}

/// A spyc that pauses at `points` and has written an edit to `a.txt` of the
/// archive `name`, `meanwhile` done as the write landed; and the folder of its
/// pauses.
pub fn written(
    dirs: &Dirs,
    name: &str,
    points: &str,
    meanwhile: impl FnOnce(),
) -> (Attached, PathBuf) {
    put(dirs, name, &["a.txt", "b.txt"]);
    let pauses = pauses(dirs, points);
    let env: &[(&str, &Path)] = &[
        ("SPYC_PAUSE", Path::new(points)),
        ("SPYC_PAUSE_DIR", &pauses),
    ];
    let spyc = Attached::start_program(dirs, Path::new(SPYC), &[], env);
    spyc.wait_drawn(&dirs.mark());
    eventually("the cursor is on the archive", || dirs.context_shows(name));
    spyc.type_keys(b"\r");
    patience::until_seen(
        "the archive is entered",
        Duration::from_millis(50),
        || dirs.context_shows("a.txt"),
        || format!("the terminal was sent:\n{:?}", spyc.text()),
    );
    if [ZIP, TAR].contains(&name) {
        spyc.type_keys(b"\r");
        eventually("a.txt is extracted", || extracted(dirs, "a.txt").is_some());
        spyc.wait_for("a.txt is shown", "as archived");
        spyc.type_keys(b"q");
    }
    std::fs::write(extracted(dirs, "a.txt").unwrap(), EDITED).unwrap();
    eventually("the change is noticed", || listed(dirs).contains("a.txt"));
    spyc.type_keys(b":archive write\r");
    let written = held_at(pauses.join("archive.written"));
    meanwhile();
    drop(written);
    (spyc, pauses)
}

fn save_b(dirs: &Dirs, text: &str) {
    std::fs::write(extracted(dirs, "b.txt").unwrap(), text).unwrap();
}

/// Let the archive open again, and wait until it has: a save of `a.txt` is
/// noticed then at the latest, and one is made until it is.
pub fn open_again(dirs: &Dirs, held: spyc_jar::pause::Gate) {
    drop(held);
    let mut saves = 0;
    eventually("the archive is open again", || {
        saves += 1;
        if let Some(at) = extracted(dirs, "a.txt") {
            std::fs::write(at, format!("save {saves}\n")).unwrap();
        }
        listed(dirs).contains("changed a.txt\n")
    });
}

#[test]
fn a_save_made_while_an_archive_is_read_again_is_pending_and_asked_about() {
    let dirs = Dirs::new();
    let (mut spyc, held) = extracted_again(&dirs, || {});
    save_b(&dirs, LATEST);
    open_again(&dirs, held);
    assert_eq!(copies_of_b(&archives(&dirs), LATEST), 1, "the save is gone");
    let list = listed(&dirs);
    assert!(list.contains("changed b.txt\n"), "not pending: {list}");
    assert!(
        says_or_ends(&mut spyc, b":q\r", "unwritten changes"),
        ":q asked nothing"
    );
    spyc.type_keys(b"y");
    assert!(spyc.exit().success(), "{:?}", spyc.text());
    a_next_start(&dirs);
    let kept = kept_folders(&dirs);
    assert!(
        kept.is_empty(),
        "a yes dropped it, and it is kept: {kept:?}"
    );
}

/// The write took `a.txt`'s first edit; the save made since stays.
#[test]
fn a_written_member_saved_again_while_the_archive_is_read_isnt_put_back_as_written() {
    let dirs = Dirs::new();
    let (mut spyc, held) = extracted_again(&dirs, || {});
    std::fs::write(extracted(&dirs, "a.txt").unwrap(), LATEST).unwrap();
    drop(held);
    // Of `b.txt` here, so that nothing but spyc touches `a.txt`.
    let mut saves = 0;
    eventually("the archive is open again", || {
        saves += 1;
        if extracted(&dirs, "b.txt").is_some() {
            save_b(&dirs, &format!("save {saves}\n"));
        }
        listed(&dirs).contains("changed b.txt\n")
    });
    let now = std::fs::read_to_string(extracted(&dirs, "a.txt").unwrap()).unwrap();
    assert_eq!(now, LATEST, "the save was undone");
    let list = listed(&dirs);
    assert!(list.contains("changed a.txt\n"), "not pending: {list}");
    assert_eq!(
        kept_folders(&dirs),
        [] as [PathBuf; 0],
        "what was written is kept"
    );
    spyc.type_keys(b":q\ry");
    let _ = spyc.exit();
}

/// Two saves of one member, before the tree was emptied and after: the last
/// is the one pending, and the first isn't lost.
#[test]
fn a_member_saved_before_and_after_it_is_extracted_again_loses_neither_save() {
    let dirs = Dirs::new();
    let (mut spyc, held) = extracted_again(&dirs, || save_b(&dirs, LATE));
    save_b(&dirs, LATEST);
    open_again(&dirs, held);
    let now = std::fs::read_to_string(extracted(&dirs, "b.txt").unwrap()).unwrap();
    assert_eq!(now, LATEST, "the last save was undone");
    let list = listed(&dirs);
    assert!(list.contains("changed b.txt\n"), "not pending: {list}");
    let kept = kept_folders(&dirs);
    let [folder] = &kept[..] else {
        panic!("not one folder for the first save: {kept:?}");
    };
    assert_eq!(copies_of_b(folder, LATE), 1, "the first save is gone");
    spyc.type_keys(b":q\ry");
    let _ = spyc.exit();
}

/// A yes lets go what the question named: a member saved while it waits is
/// kept.
#[test]
fn a_save_made_while_a_quit_during_the_read_asks_is_kept() {
    let dirs = Dirs::new();
    let (mut spyc, held) = extracted_again(&dirs, || {});
    assert!(
        says_or_ends(&mut spyc, b":q\r", super::read_back::LATER),
        ":q asked nothing"
    );
    save_b(&dirs, LATEST);
    spyc.type_keys(b"y");
    assert!(spyc.exit().success(), "{:?}", spyc.text());
    drop(held);
    a_next_start(&dirs);
    assert_eq!(copies_of_b(&archives(&dirs), LATEST), 1, "the save is gone");
}

#[test]
fn a_yes_to_a_quit_during_the_read_drops_the_save_it_was_about() {
    let dirs = Dirs::new();
    let (mut spyc, held) = extracted_again(&dirs, || {});
    save_b(&dirs, LATEST);
    assert!(
        says_or_ends(&mut spyc, b":q\r", super::read_back::LATER),
        ":q asked nothing"
    );
    spyc.type_keys(b"y");
    assert!(spyc.exit().success(), "{:?}", spyc.text());
    drop(held);
    a_next_start(&dirs);
    let kept = kept_folders(&dirs);
    assert!(
        kept.is_empty() && copies_of_b(&archives(&dirs), LATEST) == 0,
        "a yes dropped it, and it is kept: {kept:?}"
    );
}

/// Nobody can be asked: the next spyc keeps the save, and only that, and says
/// so.
fn the_next_spyc_keeps_the_save(signal: rustix::process::Signal) {
    let dirs = Dirs::new();
    let (mut spyc, held) = extracted_again(&dirs, || {});
    save_b(&dirs, LATEST);
    send_signal(spyc.child.process_id().expect("its pid"), signal);
    let _ = spyc.exit();
    drop(held);
    let said = a_next_start(&dirs);
    assert_eq!(copies_of_b(&archives(&dirs), LATEST), 1, "the save is gone");
    let kept = kept_folders(&dirs);
    let [folder] = &kept[..] else {
        panic!("not one folder of kept changes: {kept:?}");
    };
    assert!(
        files_named(folder, "a.txt").is_empty(),
        "what the archive has is kept as unwritten"
    );
    let list = std::fs::read_to_string(folder.join("changes.txt")).unwrap();
    assert!(
        list.contains("/pkg.tar.gz\n") && list.contains("changed b.txt\n"),
        "{list}"
    );
    assert!(said.contains("unwritten changes"), "it doesn't say so");
}

#[test]
fn a_spyc_killed_during_the_read_leaves_the_save_to_the_next() {
    the_next_spyc_keeps_the_save(rustix::process::Signal::KILL);
}

#[test]
fn a_spyc_terminated_during_the_read_leaves_the_save_to_the_next() {
    the_next_spyc_keeps_the_save(rustix::process::Signal::TERM);
}

/// The tree a zip's changed member was extracted to: emptied by now, and gone
/// or not.
pub fn emptied_tree(dirs: &Dirs, copy: Option<PathBuf>) -> PathBuf {
    let tree = copy.expect("a.txt was extracted").parent().unwrap().into();
    assert_eq!(extracted(dirs, "a.txt"), None, "premise: it is emptied");
    std::fs::create_dir_all(&tree).unwrap();
    tree
}

/// Of a zip nothing is extracted by the read, so every file there but the
/// written copies spyc puts back is another program's.
#[test]
fn a_file_saved_in_a_zips_tree_while_the_zip_is_read_again_is_pending() {
    let dirs = Dirs::new();
    let mut a = None;
    let (mut spyc, held) = read_again(&dirs, ZIP, || a = extracted(&dirs, "a.txt"));
    std::fs::write(emptied_tree(&dirs, a).join("b.txt"), LATEST).unwrap();
    open_again(&dirs, held);
    assert_eq!(copies_of_b(&archives(&dirs), LATEST), 1, "the save is gone");
    let list = listed(&dirs);
    assert!(list.contains("changed b.txt\n"), "not pending: {list}");
    spyc.type_keys(b":q\ry");
    let _ = spyc.exit();
}

#[test]
fn a_spyc_killed_as_it_reads_a_zip_again_leaves_a_save_to_the_next() {
    let dirs = Dirs::new();
    let mut a = None;
    let (mut spyc, held) = read_again(&dirs, ZIP, || a = extracted(&dirs, "a.txt"));
    std::fs::write(emptied_tree(&dirs, a).join("b.txt"), LATEST).unwrap();
    send_signal(
        spyc.child.process_id().expect("its pid"),
        rustix::process::Signal::KILL,
    );
    let _ = spyc.exit();
    drop(held);
    a_next_start(&dirs);
    let kept = kept_folders(&dirs);
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert_eq!(copies_of_b(&kept[0], LATEST), 1, "the save is gone");
}

/// Another program takes `b.txt` out of the archive before it is read again,
/// so its late edit is put back as a file to add, which no read extracted.
#[test]
fn a_spyc_killed_as_it_puts_a_late_edit_back_leaves_it_to_the_next() {
    let dirs = Dirs::new();
    let points = "archive.written,archive.read-back,archive.restored";
    let (mut spyc, pauses) = written(&dirs, NAME, points, || save_b(&dirs, LATE));
    let held = held_at(pauses.join("archive.read-back"));
    put(&dirs, NAME, &["a.txt"]);
    drop(held);
    let held = held_at(pauses.join("archive.restored"));
    send_signal(
        spyc.child.process_id().expect("its pid"),
        rustix::process::Signal::KILL,
    );
    let _ = spyc.exit();
    drop(held);
    a_next_start(&dirs);
    assert_eq!(copies_of_b(&archives(&dirs), LATE), 1, "the edit is gone");
}

/// The re-read fails: no mount will have the save, so it is held with the
/// other later changes.
#[test]
fn a_save_made_while_a_read_that_fails_runs_outlives_a_kill() {
    let dirs = Dirs::new();
    let points = "archive.written,archive.read-back";
    let mut a = None;
    let (mut spyc, pauses) = written(&dirs, ZIP, points, || a = extracted(&dirs, "a.txt"));
    let held = held_at(pauses.join("archive.read-back"));
    std::fs::write(emptied_tree(&dirs, a).join("b.txt"), LATEST).unwrap();
    std::fs::write(dirs.project.join(ZIP), "no archive\n").unwrap();
    drop(held);
    eventually("the read has failed", || !is_read_again(&dirs));
    send_signal(
        spyc.child.process_id().expect("its pid"),
        rustix::process::Signal::KILL,
    );
    let _ = spyc.exit();
    a_next_start(&dirs);
    assert_eq!(copies_of_b(&archives(&dirs), LATEST), 1, "the save is gone");
}

/// Two saves of one member, before the tree was emptied and after, and no
/// mount to put either in: both are kept.
#[test]
fn both_saves_of_a_member_are_kept_when_spyc_ends_during_the_read() {
    let dirs = Dirs::new();
    let (mut spyc, held) = extracted_again(&dirs, || save_b(&dirs, LATE));
    assert!(
        says_or_ends(&mut spyc, b":q\r", super::read_back::LATER),
        ":q asked nothing"
    );
    save_b(&dirs, LATEST);
    spyc.type_keys(b"y");
    assert!(spyc.exit().success(), "{:?}", spyc.text());
    drop(held);
    a_next_start(&dirs);
    let kept = archives(&dirs);
    assert_eq!(copies_of_b(&kept, LATEST), 1, "the last save is gone");
    let earlier = files_named(&kept, "b.txt.earlier");
    let [earlier] = &earlier[..] else {
        panic!("not one earlier save: {earlier:?}");
    };
    assert_eq!(std::fs::read_to_string(earlier).unwrap(), LATE);
}

/// The text of `member` in the zip at `archive`.
pub fn in_zip(archive: &Path, member: &str) -> Option<String> {
    use std::io::Read as _;
    let mut zip = zip::ZipArchive::new(std::fs::File::open(archive).ok()?).ok()?;
    let mut text = String::new();
    zip.by_name(member).ok()?.read_to_string(&mut text).ok()?;
    Some(text)
}

/// By keys: `b.txt` is read, renamed and that written, then another `b.txt` put
/// in and written, spyc held at `point` from the write until a `p` was typed. The
/// renamed member keeps its own text (#2591).
fn another_file_is_put_in_under_a_renamed_members_old_name(point: Option<&str>) {
    let dirs = Dirs::new();
    put(&dirs, ZIP, &["a.txt", "b.txt"]);
    let zip = dirs.project.join(ZIP);
    std::fs::write(dirs.project.join("b.txt"), "a new b\n").unwrap();
    let pauses = pauses(&dirs, point.unwrap_or("none"));
    let env: &[(&str, &Path)] = &[
        ("SPYC_PAUSE", Path::new(point.unwrap_or_default())),
        ("SPYC_PAUSE_DIR", &pauses),
    ];
    let mut spyc = Attached::start_program(&dirs, Path::new(SPYC), &[], env);
    spyc.wait_drawn(&dirs.mark());
    eventually("on the file outside", || dirs.context_shows("b.txt"));
    spyc.type_keys(b"yyj");
    eventually("on the archive", || dirs.context_shows(ZIP));
    spyc.type_keys(b"\r");
    eventually("the archive is entered", || dirs.context_shows("a.txt"));
    spyc.type_keys(b"j\r");
    spyc.wait_for("b.txt is shown", "as archived");
    assert!(
        extracted(&dirs, "b.txt").is_some(),
        "premise: b.txt was read"
    );
    spyc.type_keys(b"qMold.txt\r");
    eventually("the rename is pending", || {
        listed(&dirs).contains("old.txt")
    });
    spyc.type_keys(b":archive write\r");
    let mut held = point.map(|point| held_at(pauses.join(point)));
    eventually("the rename is written", || {
        in_zip(&zip, "old.txt").is_some()
    });
    // Refused until the archive is read again, and once the file is there.
    eventually("the file is put in", || {
        spyc.type_keys(b"p");
        let put_in = listed(&dirs).contains("added b.txt\n");
        if !put_in {
            held = None;
        }
        put_in
    });
    drop(held.take());
    eventually("its bytes are there", || {
        copies_of_b(&archives(&dirs), "a new b\n") > 0
    });
    spyc.type_keys(b":archive write\r");
    eventually("the file is written", || {
        in_zip(&zip, "b.txt").as_deref() == Some("a new b\n")
    });
    assert_eq!(in_zip(&zip, "old.txt").as_deref(), Some("as archived\n"));
    // Until then a quit asks about later changes, and afterwards there are none.
    eventually("the archive is open again", || {
        listed(&dirs).is_empty() && !is_read_again(&dirs)
    });
    spyc.type_keys(b":q\r");
    assert!(spyc.exit().success(), "{:?}", spyc.text());
}

#[test]
fn a_file_put_in_under_a_renamed_members_old_name_leaves_that_member_alone() {
    another_file_is_put_in_under_a_renamed_members_old_name(None);
}

/// The zip is written and spyc hasn't heard so: its list still has the rename.
#[test]
fn a_file_put_in_under_an_old_name_before_the_rename_is_known_written_goes_in_after() {
    another_file_is_put_in_under_a_renamed_members_old_name(Some("archive.written"));
}
