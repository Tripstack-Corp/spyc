//! What a copy has of the folder it goes to and of the file it replaces: what
//! `std::fs::copy` gives one made in its place, though spyc makes it apart. And where
//! it is made when that folder takes no other in it, lets nothing in it be removed or
//! has a path with no room for more.

use super::apart::meanwhile;
use super::tests::{NEW, OLD, names, over_another};
use super::*;
use std::cell::Cell;
use std::os::unix::fs::PermissionsExt as _;
use std::rc::Rc;
use tempfile::tempdir;

fn mode(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

/// Let nothing in the folder `at` be made or removed, or let it again. A mode isn't
/// enough on macOS, where a folder's own ACL may let it go all the same.
fn shut(at: &Path, shut: bool) {
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::ffi::OsStrExt as _;
        let at = std::ffi::CString::new(at.as_os_str().as_bytes()).unwrap();
        let flags = if shut { libc::UF_IMMUTABLE } else { 0 };
        // SAFETY: `at` is a C string for the length of the call.
        assert_eq!(unsafe { libc::chflags(at.as_ptr(), flags) }, 0);
    }
    #[cfg(not(target_os = "macos"))]
    mode(at, if shut { 0o555 } else { 0o755 });
}

/// Nothing is said of an attribute that a system puts on each file, as SELinux does.
#[test]
fn only_what_a_user_gave_a_file_is_missed() {
    let its_own = [
        "security.selinux",
        "system.nfs4_acl",
        "com.apple.provenance",
    ];
    let users = [
        "user.note",
        "com.apple.metadata:_kMDItemUserTags",
        "com.apple.ResourceFork",
        "system.posix_acl_access",
        "security.capability",
    ];
    for (names, is) in [(&its_own[..], false), (&users[..], true)] {
        for name in names {
            assert_eq!(moved::is_the_users(name.as_bytes()), is, "{name}");
        }
    }
}

/// The first failed on another file, and nothing replaces a read-only one: its source goes
/// now, so what the copy there is without is said now.
#[test]
fn a_move_made_again_says_what_the_first_couldnt_give() {
    let tmp = tempdir().unwrap();
    let (from, to) = (tmp.path().join("from"), tmp.path().join("to"));
    for at in [&from, &to] {
        fs::write(at, NEW).unwrap();
        mode(at, 0o444);
    }
    let mut copies = Copies::of(&[&from], Apart::default(), "move");
    nothing_is_given(|| move_by_copying(&from, &to, &mut copies)).unwrap();
    assert!(!from.exists());
    let said = copies.take_not_kept().in_words().unwrap_or_default();
    assert!(said.starts_with("not kept: the group of "), "{said:?}");
}

/// Refused by the system itself: what is made in `/private/tmp` has its group, which only
/// an administrator may give. A copy is to have the group of the file it replaces, and a
/// move that of its source.
#[cfg(target_os = "macos")]
#[test]
fn a_group_the_system_lets_no_one_give_is_missed() {
    use std::os::unix::fs::{MetadataExt as _, chown};
    let tmp = tempfile::tempdir_in("/private/tmp").unwrap();
    let (from, to) = (tmp.path().join("from.txt"), tmp.path().join("to"));
    fs::create_dir(&to).unwrap();
    let at = to.join("at.txt");
    fs::write(&from, NEW).unwrap();
    fs::write(&at, OLD).unwrap();
    let gid = |at: &Path| fs::metadata(at).unwrap().gid();
    let refused = gid(&from);
    chown(&to, None, Some(rustix::process::getegid().as_raw())).unwrap();
    assert_ne!(gid(&to), refused, "premise");

    let mut copies = Copies::of(&[&from], Apart::default(), "copy");
    copy_tree_by(&from, &at, &mut copies).unwrap();
    assert_ne!(gid(&at), refused, "premise: it couldn't be given");
    let said = copies.take_not_kept().in_words().unwrap_or_default();
    assert!(said.starts_with("not kept: the group of "), "{said:?}");
    assert!(said.ends_with("to/at.txt"), "{said:?}");

    let mut copies = Copies::of(&[&from], Apart::default(), "move");
    move_by_copying(&from, &to.join("moved.txt"), &mut copies).unwrap();
    let said = copies.take_not_kept().in_words().unwrap_or_default();
    assert!(said.starts_with("not kept: the group of "), "{said:?}");
    assert!(said.ends_with("from.txt"), "{said:?}");
}

/// A folder closed to writing in the middle of a copy keeps the copy's folder, which
/// keeps its mark.
#[test]
fn a_folder_that_cant_go_from_its_place_goes_with_a_later_copy() {
    let tmp = tempdir().unwrap();
    let (from, dest) = over_another(tmp.path());
    let closed = dest.clone();
    halfway(move || {
        shut(&closed, true);
        Ok(())
    });
    let done = copy_selection_to(&[&from], &dest);
    shut(&dest, false);
    assert!(done.is_err());
    assert_eq!(names(&dest).len(), 2, "premise: it couldn't go");
    assert_eq!(fs::read_to_string(dest.join("a.txt")).unwrap(), OLD);
    copy_selection_to(&[&from], &dest).unwrap();
    assert_eq!(names(&dest), ["a.txt"]);
}

/// A folder in `tmp` whose path is `len` bytes long.
pub(super) fn deep(tmp: &Path, len: usize) -> PathBuf {
    let mut at = tmp.canonicalize().unwrap();
    while at.as_os_str().len() < len {
        // One byte of the rest would be a separator with no name.
        let rest = len - at.as_os_str().len() - 1;
        at.push("d".repeat(if rest > 101 { 100 } else { rest }));
    }
    fs::create_dir_all(&at).unwrap();
    assert_eq!(at.as_os_str().len(), len, "premise");
    at
}

/// The longest path the system takes.
const LONGEST: usize = libc::PATH_MAX as usize - 1;

fn put(at: &Path) -> io::Result<()> {
    new_file(at, &mut Apart::default(), |made, _| fs::write(made, NEW))
}

/// Each path as long as the system takes, whatever part of it is the name, and those
/// a little shorter, where one more folder fits and the names in it don't.
#[test]
fn a_file_goes_to_the_longest_path() {
    let mut failed = Vec::new();
    for (name, short) in (1..45).map(|n| (n, 0)).chain((1..45).map(|n| (1, n))) {
        let tmp = tempdir().unwrap();
        let (from, _) = over_another(tmp.path());
        let dest = deep(tmp.path(), LONGEST - short - name - 1);
        let at = dest.join("n".repeat(name));
        for text in [OLD, NEW] {
            fs::write(&from, text).unwrap();
            let done = copy_tree(&from, &at);
            let there = fs::read_to_string(&at).unwrap_or_default();
            if done.is_err() || there != text || names(&dest).len() != 1 {
                failed.push(format!("{name}, {short}, {done:?}, {:?}", names(&dest)));
            }
        }
        let _ = fs::remove_file(&at);
        let had = names(&dest);
        let done = put(&at);
        if done.is_err() || names(&dest).len() != had.len() + 1 {
            failed.push(format!("put {name}, {short}, {done:?}, {:?}", names(&dest)));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// A file made beside its place never has the name it goes to, which would show half of
/// it there. Every other name of a letter or a digit but `m` is taken, so that name is
/// drawn half of the time.
#[test]
fn a_file_is_never_made_under_the_name_it_goes_to() {
    let tmp = tempdir().unwrap();
    let (from, _) = over_another(tmp.path());
    let dest = deep(tmp.path(), LONGEST - 2);
    for taken in ('0'..='9').chain('a'..='z').chain('A'..='Z') {
        if !"nNmM".contains(taken) {
            fs::write(dest.join(taken.to_string()), "").unwrap();
        }
    }
    let had = names(&dest);
    let at = dest.join("n");
    for _ in 0..30 {
        let seen = Rc::new(Cell::new(None));
        meanwhile("copy.file-made", {
            let (at, seen) = (at.clone(), Rc::clone(&seen));
            move || seen.set(Some(at.exists()))
        });
        copy_tree(&from, &at).unwrap();
        assert_eq!(seen.get(), Some(false), "it was made there");
        fs::remove_file(&at).unwrap();
        assert_eq!(names(&dest), had);
    }
}

/// One that fails there leaves the old file, and nothing beside it.
#[test]
fn a_copy_to_the_longest_path_that_fails_leaves_the_old_file() {
    for name in [1, 2, 10, 30] {
        let tmp = tempdir().unwrap();
        let (from, _) = over_another(tmp.path());
        let dest = deep(tmp.path(), LONGEST - name - 1);
        let at = dest.join("n".repeat(name));
        fs::write(&at, OLD).unwrap();
        halfway(|| Err(io::ErrorKind::StorageFull.into()));
        let failed = copy_tree(&from, &at).unwrap_err();
        HALFWAY.take();
        assert_eq!(failed.kind(), io::ErrorKind::StorageFull, "{name}");
        assert_eq!(names(&dest), ["n".repeat(name)]);
        assert_eq!(fs::read_to_string(&at).unwrap(), OLD, "{name}");
    }
}

/// As `browsing.md` says: open to all, where the old one was its owner's alone.
#[test]
fn a_file_that_replaces_one_has_the_mode_of_what_was_copied() {
    for (its, old) in [(0o644, 0o600), (0o600, 0o644), (0o644, 0o755)] {
        let tmp = tempdir().unwrap();
        let (from, dest) = over_another(tmp.path());
        mode(&from, its);
        mode(&dest.join("a.txt"), old);
        copy_selection_to(&[&from], &dest).unwrap();
        let there = fs::metadata(dest.join("a.txt")).unwrap();
        assert_eq!(there.permissions().mode() & 0o777, its, "over {old:o}");
        assert_eq!(fs::read_to_string(dest.join("a.txt")).unwrap(), NEW);
    }
}

/// What a killed spyc left, by way of a link to it or into it, isn't removed before it
/// is copied.
#[test]
fn what_is_copied_through_a_link_to_a_killed_spycs_folder_arrives() {
    for within in ["", "tree/sub"] {
        let tmp = tempdir().unwrap();
        let (from, dest) = over_another(tmp.path());
        // The mark of a copy that runs, for a folder as a killed spyc leaves it.
        let mark = tmp.path().join("mark");
        halfway({
            let (dest, mark) = (dest.clone(), mark.clone());
            move || {
                let running = names(&dest).into_iter().find(|n| n != "a.txt").unwrap();
                fs::copy(dest.join(running).join("spyc-copies-here"), &mark)?;
                Err(io::ErrorKind::StorageFull.into())
            }
        });
        assert!(copy_selection_to(&[&from], &dest).is_err());
        let left = dest.join(".spyc-copy-aaaaaa");
        fs::create_dir_all(left.join(within)).unwrap();
        fs::copy(&mark, left.join("spyc-copies-here")).unwrap();
        fs::write(left.join(within).join("new"), NEW).unwrap();
        let link = tmp.path().join("link");
        std::os::unix::fs::symlink(left.join(within), &link).unwrap();
        copy_selection_to(&[&link.join("new")], &dest).unwrap();
        assert_eq!(fs::read_to_string(dest.join("new")).unwrap(), NEW);
        assert!(left.join(within).join("new").exists(), "it was a copy");
        // With nothing copied out of it, it goes.
        copy_selection_to(&[&from], &dest).unwrap();
        assert_eq!(names(&dest), ["a.txt", "new"]);
    }
}

/// Linux writes only bytes and a mode into a file that is there: the attributes it has
/// stay.
#[cfg(target_os = "linux")]
#[test]
fn a_file_that_replaces_one_keeps_its_attributes() {
    use rustix::fs::{XattrFlags, getxattr, setxattr};
    let tmp = tempdir().unwrap();
    let (from, dest) = over_another(tmp.path());
    let at = dest.join("a.txt");
    // One entry for each of the owner, user 0, the group, the mask and the others.
    let mut acl = vec![2, 0, 0, 0];
    for (tag, may, id) in [(1_u16, 6_u16, u32::MAX), (2, 4, 0), (4, 4, u32::MAX)]
        .into_iter()
        .chain([(16, 4, u32::MAX), (32, 4, u32::MAX)])
    {
        acl.extend(tag.to_le_bytes());
        acl.extend(may.to_le_bytes());
        acl.extend(id.to_le_bytes());
    }
    let own: [(&str, &[u8]); 2] = [
        ("user.its.own", b"the old one's"),
        ("system.posix_acl_access", &acl),
    ];
    let (own, _): (Vec<_>, Vec<_>) = own
        .into_iter()
        // A disk may take neither.
        .partition(|(name, value)| setxattr(&at, *name, value, XattrFlags::empty()).is_ok());
    copy_selection_to(&[&from], &dest).unwrap();
    assert_eq!(fs::read_to_string(&at).unwrap(), NEW);
    for (name, value) in own {
        let mut has = vec![0; 100];
        let len = getxattr(&at, name, has.as_mut_slice()).unwrap();
        assert_eq!(&has[..len], value, "{name}");
    }
}

/// What a copy has is what `std::fs::copy` gives one written in place, whatever the folder
/// gives, the old file has and the file copied has.
#[cfg(target_os = "linux")]
mod on_linux {
    use super::*;
    use rustix::fs::{XattrFlags, getxattr, listxattr, setxattr};
    use std::collections::BTreeMap;

    const ACL: &str = "system.posix_acl_access";
    const GIVEN: &str = "system.posix_acl_default";

    /// An ACL: what its owner may, user 0, the group, the mask and everyone else.
    fn acl(may: [u16; 5]) -> Vec<u8> {
        let mut acl = vec![2, 0, 0, 0];
        for ((tag, id), may) in [(1_u16, u32::MAX), (2, 0), (4, u32::MAX)]
            .into_iter()
            .chain([(16, u32::MAX), (32, u32::MAX)])
            .zip(may)
        {
            acl.extend(tag.to_le_bytes());
            acl.extend(may.to_le_bytes());
            acl.extend(id.to_le_bytes());
        }
        acl
    }

    fn give(at: &Path, name: &str, value: &[u8]) {
        setxattr(at, name, value, XattrFlags::empty()).unwrap();
    }

    /// The mode of `at`, and its attributes with what they hold.
    fn has(at: &Path) -> (u32, BTreeMap<String, Vec<u8>>) {
        let mut names = vec![0; 4096];
        let len = listxattr(at, names.as_mut_slice()).unwrap();
        let names = names[..len].split(|byte| *byte == 0);
        let attributes = names.filter(|name| !name.is_empty()).map(|name| {
            let mut value = vec![0; 4096];
            let len = getxattr(at, name, value.as_mut_slice()).unwrap();
            value.truncate(len);
            (String::from_utf8_lossy(name).into_owned(), value)
        });
        let attributes = attributes.collect();
        (fs::metadata(at).unwrap().permissions().mode(), attributes)
    }

    /// Whether the disk the tests' folders are on takes ACLs and attributes.
    fn takes_them(tmp: &Path) -> bool {
        let at = tmp.join("asked");
        fs::write(&at, "").unwrap();
        let takes =
            |name: &str, value: &[u8]| setxattr(&at, name, value, XattrFlags::empty()).is_ok();
        let both = takes("user.its.own", b"x") && takes(ACL, &acl([6, 4, 4, 4, 4]));
        if !both {
            eprintln!("not looked at: {} takes no ACL or attribute", tmp.display());
        }
        both
    }

    const FROM_THE_FOLDER: [Option<[u16; 5]>; 3] =
        [None, Some([7, 7, 5, 7, 0]), Some([7, 4, 0, 5, 0])];
    const MODES: [u32; 6] = [0o644, 0o444, 0o600, 0o755, 0o640, 0o400];

    #[test]
    fn a_copy_has_what_one_written_in_place_has() {
        let mut failed = Vec::new();
        for given in FROM_THE_FOLDER {
            for own in [None, Some([6, 6, 0, 6, 0]), Some([7, 4, 4, 4, 4])] {
                for (attribute, from_mode) in [true, false]
                    .into_iter()
                    .flat_map(|own| MODES.map(|mode| (own, mode)))
                {
                    let tmp = tempdir().unwrap();
                    if !takes_them(tmp.path()) {
                        return;
                    }
                    let (from, dest) = over_another(tmp.path());
                    give(&from, "user.the.sources", b"the source's");
                    let (at, plain) = (dest.join("a.txt"), dest.join("plain"));
                    fs::write(&plain, OLD).unwrap();
                    for old in [&at, &plain] {
                        if attribute {
                            give(old, "user.its.own", b"the old one's");
                            give(old, "user.empty", b"");
                        }
                        if let Some(own) = own {
                            give(old, ACL, &acl(own));
                        }
                    }
                    if let Some(given) = given {
                        give(&dest, GIVEN, &acl(given));
                    }
                    mode(&from, from_mode);
                    let case = format!("{given:?} {own:?} {attribute} {from_mode:o}");
                    fs::copy(&from, &plain).unwrap();
                    copy_selection_to(&[&from], &dest).unwrap();
                    if has(&at) != has(&plain) {
                        failed.push(format!(
                            "over one, {case}: {:?} {:?}",
                            has(&at),
                            has(&plain)
                        ));
                    }
                    fs::copy(&from, dest.join("new plain")).unwrap();
                    copy_selection_to(&[&from], &dest.join("new")).unwrap();
                    if has(&dest.join("new")) != has(&dest.join("new plain")) {
                        failed.push(format!("a new one, {case}"));
                    }
                }
            }
        }
        assert!(failed.is_empty(), "{}", failed.join("\n"));
    }
}

#[cfg(target_os = "macos")]
mod on_a_mac {
    use super::*;
    use crate::fork_lock::Fork as _;
    use std::os::macos::fs::MetadataExt as _;

    fn run(tool: &str, args: &[&str], at: &Path) -> String {
        let mut command = std::process::Command::new(crate::fork_lock::tool(tool));
        let done = command.args(args).arg(at).fork_output().unwrap();
        assert!(done.status.success(), "{tool} {args:?}: {done:?}");
        String::from_utf8_lossy(&done.stdout).into_owned()
    }

    fn give(at: &Path, entries: &[&str]) {
        for entry in entries {
            run("chmod", &["+a", entry], at);
        }
    }

    /// Lets everything in a test's folder go, so that the folder can.
    struct LetGo(PathBuf);

    impl Drop for LetGo {
        fn drop(&mut self) {
            run("chflags", &["-R", "nouchg,nouappnd"], &self.0);
            run("chmod", &["-R", "-N"], &self.0);
        }
    }

    /// The ACL of `at`, a line each, its attributes with what they hold, its flags and
    /// its mode.
    fn has(at: &Path) -> (Vec<String>, String, u32, u32) {
        let acl = run("ls", &["-lde"], at);
        let acl = acl.lines().skip(1).map(str::to_owned).collect();
        let there = fs::symlink_metadata(at).unwrap();
        // One of the system's own says which program made the file.
        let attributes = run("xattr", &["-l"], at);
        let attributes = attributes.lines().filter(|l| !l.contains("provenance"));
        let attributes = attributes.collect::<Vec<_>>().join("\n");
        (
            acl,
            attributes,
            there.st_flags(),
            there.permissions().mode(),
        )
    }

    /// What a folder may give.
    const GIVEN: &[&[&str]] = &[
        &[],
        &["everyone allow read,file_inherit"],
        &["everyone allow read,file_inherit,limit_inherit"],
        &["everyone allow read,file_inherit,directory_inherit"],
        &["everyone allow read,file_inherit,only_inherit"],
        &["everyone allow list,directory_inherit"],
        &[
            "everyone deny delete,file_inherit",
            "staff allow read,write,file_inherit,limit_inherit",
        ],
        &["everyone deny delete_child,file_inherit"],
        &["everyone deny writesecurity,file_inherit"],
        &[
            "everyone deny add_subdirectory",
            "staff allow read,file_inherit",
        ],
        &[
            "everyone deny delete_child",
            "staff allow read,file_inherit",
        ],
        &[
            "everyone deny add_subdirectory,delete_child",
            "staff allow read,file_inherit",
        ],
    ];

    /// What a file may have of its own.
    const OWN: &[&[&str]] = &[&[], &["everyone allow execute"], &["everyone deny delete"]];

    #[test]
    fn a_new_file_has_what_its_folder_gives() {
        let mut failed = Vec::new();
        for given in GIVEN {
            for own in OWN {
                let tmp = tempdir().unwrap();
                let _let_go = LetGo(tmp.path().to_path_buf());
                let (from, dest) = over_another(tmp.path());
                give(&from, own);
                run("xattr", &["-w", "its.own", "the source's"], &from);
                give(&dest, given);
                fs::copy(&from, dest.join("plain")).unwrap();
                // One, then two of one operation.
                let mut done = vec![copy_selection_to(&[&from], &dest.join("b.txt"))];
                let mut copies = Copies::of(&[from.as_path()], Apart::default(), "copy");
                for name in ["c.txt", "d.txt"] {
                    done.push(copy_selection_by(&[&from], &dest.join(name), &mut copies));
                }
                drop(copies);
                let of = format!("{given:?} {own:?}");
                if done.iter().any(Result::is_err) {
                    failed.push(format!("{of}: {done:?}"));
                    continue;
                }
                if names(&dest) != ["a.txt", "b.txt", "c.txt", "d.txt", "plain"] {
                    failed.push(format!("{of}: {:?}", names(&dest)));
                }
                for name in ["b.txt", "c.txt", "d.txt"] {
                    let at = dest.join(name);
                    assert_eq!(fs::read_to_string(&at).unwrap(), NEW);
                    let (new, plain) = (has(&at), has(&dest.join("plain")));
                    if new != plain {
                        failed.push(format!("{of}, {name}: {new:?}, not {plain:?}"));
                    }
                }
            }
        }
        assert!(failed.is_empty(), "{}", failed.join("\n"));
    }

    /// The same of one in a folder that the copy makes, its flags too: as the system's
    /// own copy has it there.
    #[test]
    fn a_file_in_a_new_folder_has_what_that_gives() {
        const TO_BOTH: &[&[&str]] = &[
            &[],
            &["everyone allow read,file_inherit,directory_inherit"],
            &["everyone deny delete,file_inherit,directory_inherit"],
            &["everyone deny delete_child,file_inherit,directory_inherit"],
        ];
        let mut failed = Vec::new();
        let flags = ["nouchg", "uchg", "hidden"];
        for ((given, own), flag) in (TO_BOTH.iter())
            .flat_map(|given| OWN.iter().map(move |own| (given, own)))
            .flat_map(|both| flags.map(|flag| (both, flag)))
        {
            let tmp = tempdir().unwrap();
            let _let_go = LetGo(tmp.path().to_path_buf());
            let (from, dest) = over_another(tmp.path());
            give(&from, own);
            run("xattr", &["-w", "its.own", "the source's"], &from);
            run("chflags", &[flag], &from);
            give(&dest, given);
            let done = copy_selection_to(&[from.parent().unwrap()], &dest);
            let new = dest.join("from");
            fs::copy(&from, new.join("plain")).unwrap();
            let of = format!("{given:?} {own:?} {flag}");
            if done.is_err() || names(&new) != ["a.txt", "plain"] {
                failed.push(format!("{of}: {done:?}, {:?}", names(&new)));
                continue;
            }
            let (it, plain) = (has(&new.join("a.txt")), has(&new.join("plain")));
            if it != plain {
                failed.push(format!("{of}: {it:?}, not {plain:?}"));
            }
        }
        assert!(failed.is_empty(), "{}", failed.join("\n"));
    }

    #[test]
    fn a_file_put_has_what_its_folder_gives() {
        let mut failed = Vec::new();
        for given in GIVEN {
            let tmp = tempdir().unwrap();
            let _let_go = LetGo(tmp.path().to_path_buf());
            let (_, dest) = over_another(tmp.path());
            give(&dest, given);
            fs::write(dest.join("plain"), NEW).unwrap();
            let done = put(&dest.join("b.txt"));
            if done.is_err() || names(&dest) != ["a.txt", "b.txt", "plain"] {
                failed.push(format!("{given:?}: {done:?} {:?}", names(&dest)));
                continue;
            }
            // Its mode was the caller's to give.
            let (new, plain) = (has(&dest.join("b.txt")).0, has(&dest.join("plain")).0);
            if new != plain {
                failed.push(format!("{given:?}: {new:?}, not {plain:?}"));
            }
        }
        assert!(failed.is_empty(), "{}", failed.join("\n"));
    }

    /// A file that replaces one is as if it was written into it: the old one's own
    /// attributes and entries go, and what its folder gave it stays.
    #[test]
    fn a_file_that_replaces_one_is_as_if_written_into_it() {
        let mut failed = Vec::new();
        // What the folder gave the old file, which may be another than it gives now.
        let olds: &[&[&str]] = &[&[], &["everyone allow write,file_inherit"]];
        for given in GIVEN {
            for (old, own) in olds
                .iter()
                .flat_map(|old| OWN.iter().map(move |own| (old, own)))
            {
                let tmp = tempdir().unwrap();
                let _let_go = LetGo(tmp.path().to_path_buf());
                let (from, dest) = over_another(tmp.path());
                give(from.parent().unwrap(), &["staff allow append,file_inherit"]);
                fs::remove_file(&from).unwrap();
                fs::write(&from, NEW).unwrap();
                give(&from, own);
                run("xattr", &["-w", "its.own", "the source's"], &from);
                give(&dest, old);
                for at in [dest.join("a.txt"), dest.join("plain")] {
                    let _ = fs::remove_file(&at);
                    fs::write(&at, OLD).unwrap();
                    give(&at, &["staff allow execute"]);
                    run("xattr", &["-w", "the.old", "the old one's"], &at);
                    run("chflags", &["hidden"], &at);
                }
                run("chmod", &["-N"], &dest);
                give(&dest, given);
                fs::copy(&from, dest.join("plain")).unwrap();
                let done = copy_selection_to(&[&from], &dest);
                let of = format!("{given:?} {old:?} {own:?}");
                if done.is_err() || names(&dest) != ["a.txt", "plain"] {
                    failed.push(format!("{of}: {done:?} {:?}", names(&dest)));
                    continue;
                }
                assert_eq!(fs::read_to_string(dest.join("a.txt")).unwrap(), NEW);
                let (new, plain) = (has(&dest.join("a.txt")), has(&dest.join("plain")));
                if new != plain {
                    failed.push(format!("{of}: {new:?}, not {plain:?}"));
                }
            }
        }
        assert!(failed.is_empty(), "{}", failed.join("\n"));
    }

    /// A file restored from the graveyard, alone or in a folder.
    #[test]
    fn what_is_restored_has_what_its_folder_gives() {
        for given in &GIVEN[1..6] {
            let tmp = tempdir().unwrap();
            let _let_go = LetGo(tmp.path().to_path_buf());
            let (_, dest) = over_another(tmp.path());
            give(&dest, given);
            for (name, at) in [("b.txt", "b.txt"), ("sub", "sub/b.txt")] {
                let mut tar = tar::Builder::new(Vec::new());
                let mut header = tar::Header::new_gnu();
                header.set_size(0);
                header.set_mode(0o644);
                tar.append_data(&mut header, at, &b""[..]).unwrap();
                unpack_new(&tar.into_inner().unwrap()[..], name, &dest).unwrap();
            }
            fs::write(dest.join("plain"), "").unwrap();
            fs::create_dir(dest.join("plainly")).unwrap();
            fs::write(dest.join("plainly/b.txt"), "").unwrap();
            for (one, plain) in [("b.txt", "plain"), ("sub/b.txt", "plainly/b.txt")] {
                let (new, plain) = (has(&dest.join(one)).0, has(&dest.join(plain)).0);
                assert_eq!(new, plain, "{given:?}, {one}");
            }
        }
    }

    /// Where its place has the longest path, it is unpacked further up, and has nothing of
    /// what the folders there give.
    #[test]
    fn what_is_restored_by_way_of_a_folder_above_has_what_its_own_gives() {
        let sets: [&[&str]; 2] = [&[], &["staff allow read,file_inherit,directory_inherit"]];
        for given in sets {
            let tmp = tempdir().unwrap();
            let _let_go = LetGo(tmp.path().to_path_buf());
            let dest = deep(tmp.path(), LONGEST - "/sub/b.txt".len());
            let top = tmp.path().canonicalize().unwrap();
            for above in dest.ancestors().skip(1) {
                if !above.starts_with(&top) {
                    break;
                }
                let entry = "everyone allow write,file_inherit,directory_inherit";
                give(above, &[entry]);
            }
            give(&dest, given);
            let mut tar = tar::Builder::new(Vec::new());
            let mut header = tar::Header::new_gnu();
            header.set_size(0);
            header.set_mode(0o644);
            tar.append_data(&mut header, "sub/b.txt", &b""[..]).unwrap();
            let tar = tar.into_inner().unwrap();
            assert!(unpack_new(&tar[..], "sub", &dest).is_err(), "premise");
            unpack_where_it_fits(|| Ok(&tar[..]), "sub", &dest).unwrap();
            fs::create_dir(dest.join("own")).unwrap();
            fs::write(dest.join("own/b.txt"), "").unwrap();
            for (one, plain) in [("sub", "own"), ("sub/b.txt", "own/b.txt")] {
                let (new, plain) = (has(&dest.join(one)).0, has(&dest.join(plain)).0);
                assert_eq!(new, plain, "{given:?}, {one}");
            }
        }
    }

    /// What the folder gives the file is not in force in the one it is made in, which
    /// stays closed to everyone else.
    #[test]
    fn a_copys_folder_is_opened_to_no_one() {
        let tmp = tempdir().unwrap();
        let _let_go = LetGo(tmp.path().to_path_buf());
        let (from, dest) = over_another(tmp.path());
        let both = "everyone allow list,search,add_file,file_inherit,directory_inherit";
        give(&dest, &[both]);
        let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        halfway({
            let (dest, seen) = (dest.clone(), std::rc::Rc::clone(&seen));
            move || {
                let made = names(&dest).into_iter().find(|n| n != "a.txt").unwrap();
                *seen.borrow_mut() = has(&dest.join(made)).0;
                Ok(())
            }
        });
        copy_selection_to(&[&from], &dest).unwrap();
        let seen = seen.take();
        let everyone = seen.iter().filter(|entry| entry.contains("everyone"));
        let everyone = everyone.collect::<Vec<_>>();
        assert_eq!(everyone.len(), 1, "premise: {seen:?}");
        assert!(everyone[0].contains("only_inherit"), "{seen:?}");
    }

    /// A locked one too, whose copy takes no ACL while it is locked.
    #[test]
    fn a_locked_file_that_replaces_one_is_as_if_written_into_it() {
        let tmp = tempdir().unwrap();
        let _let_go = LetGo(tmp.path().to_path_buf());
        let (from, dest) = over_another(tmp.path());
        give(&from, &["everyone allow execute"]);
        run("chflags", &["uchg"], &from);
        give(&dest, &["everyone allow write,file_inherit"]);
        for at in [dest.join("a.txt"), dest.join("plain")] {
            let _ = fs::remove_file(&at);
            fs::write(&at, OLD).unwrap();
        }
        run("chmod", &["-N"], &dest);
        fs::copy(&from, dest.join("plain")).unwrap();
        copy_selection_to(&[&from], &dest).unwrap();
        assert_eq!(has(&dest.join("a.txt")), has(&dest.join("plain")));
        assert_eq!(names(&dest), ["a.txt", "plain"]);
    }

    /// Folders that take a new file, and not a folder, or let nothing in them go.
    const NARROW: &[&[&str]] = &[
        &["everyone deny add_subdirectory"],
        &["everyone deny delete_child"],
        &["everyone deny add_subdirectory,delete_child"],
    ];

    /// A copy that fails there leaves the old file as it was, its ACL too, and nothing
    /// beside it.
    #[test]
    fn a_copy_that_fails_in_a_narrow_folder_leaves_the_old_file() {
        for given in NARROW {
            let tmp = tempdir().unwrap();
            let _let_go = LetGo(tmp.path().to_path_buf());
            let (from, dest) = over_another(tmp.path());
            give(&dest.join("a.txt"), &["staff allow execute"]);
            give(&dest, given);
            let had = has(&dest.join("a.txt"));
            halfway(|| Err(io::ErrorKind::StorageFull.into()));
            let failed = copy_selection_to(&[&from], &dest).unwrap_err();
            HALFWAY.take();
            assert_eq!(failed.kind(), io::ErrorKind::StorageFull, "{given:?}");
            assert_eq!(names(&dest), ["a.txt"], "{given:?}");
            assert_eq!(fs::read_to_string(dest.join("a.txt")).unwrap(), OLD);
            assert_eq!(has(&dest.join("a.txt")), had, "{given:?}");
        }
    }

    /// The folder may be reached by a link, which has no ACL of its own.
    #[test]
    fn a_folder_reached_by_a_link_gives_the_same() {
        let tmp = tempdir().unwrap();
        let _let_go = LetGo(tmp.path().to_path_buf());
        let (from, dest) = over_another(tmp.path());
        give(&dest, &["everyone allow read,file_inherit"]);
        let link = tmp.path().join("link");
        std::os::unix::fs::symlink(&dest, &link).unwrap();
        fs::copy(&from, dest.join("plain")).unwrap();
        copy_selection_to(&[&from], &link.join("b.txt")).unwrap();
        assert_eq!(has(&dest.join("b.txt")), has(&dest.join("plain")));
    }

    /// A file whose own ACL keeps it from being removed is replaced, as it could be
    /// written. When it can't be after all, it has its ACL still.
    #[test]
    fn a_file_that_denies_its_removal_is_replaced() {
        let tmp = tempdir().unwrap();
        let _let_go = LetGo(tmp.path().to_path_buf());
        let (from, dest) = over_another(tmp.path());
        give(&dest.join("a.txt"), &["everyone deny delete"]);
        give(&dest, &["everyone deny delete_child"]);
        let had = has(&dest.join("a.txt"));
        let closed = dest.clone();
        halfway(move || fs::set_permissions(&closed, fs::Permissions::from_mode(0o555)));
        assert!(copy_selection_to(&[&from], &dest).is_err());
        assert_eq!(has(&dest.join("a.txt")), had);
        mode(&dest, 0o755);
        copy_selection_to(&[&from], &dest).unwrap();
        assert_eq!(names(&dest), ["a.txt"]);
        assert_eq!(fs::read_to_string(dest.join("a.txt")).unwrap(), NEW);
    }

    /// A disk image, let go when this drops.
    struct Disk(PathBuf);

    impl Disk {
        fn new(tmp: &Path, kind: &str) -> Self {
            let (image, at) = (tmp.join("image.sparseimage"), tmp.join("disk"));
            let make = ["create", "-quiet", "-size", "40m", "-type", "SPARSE", "-fs"];
            run("hdiutil", &[&make[..], &[kind]].concat(), &image);
            fs::create_dir(&at).unwrap();
            let on = at.to_str().unwrap();
            let attach = ["attach", "-quiet", "-nobrowse", "-mountpoint", on];
            run("hdiutil", &attach, &image);
            Self(at)
        }
    }

    impl Drop for Disk {
        fn drop(&mut self) {
            run("hdiutil", &["detach", "-quiet", "-force"], &self.0);
        }
    }

    /// Such a disk keeps a file's attributes in another beside it, `._NAME`, which a
    /// folder's list has too.
    #[test]
    fn a_folder_over_itself_on_a_disk_with_no_attributes_gains_nothing() {
        let tmp = tempdir().unwrap();
        let disk = Disk::new(tmp.path(), "ExFAT");
        let from = disk.0.join("from");
        fs::create_dir_all(from.join("sub")).unwrap();
        for file in ["a.txt", "hidden", "sub/b.txt"] {
            fs::write(from.join(file), NEW).unwrap();
            run("xattr", &["-w", "its.own", file], &from.join(file));
        }
        run("chflags", &["hidden"], &from.join("hidden"));
        let dest = disk.0.join("dest");
        fs::create_dir(&dest).unwrap();
        for again in [false, true] {
            copy_selection_to(&[&from], &dest).unwrap();
            for within in ["", "sub"] {
                let (to, from) = (dest.join("from").join(within), from.join(within));
                assert_eq!(names(&to), names(&from), "again: {again}");
                for name in names(&from).iter().filter(|name| !name.starts_with("._")) {
                    let (new, old) = (has(&to.join(name)), has(&from.join(name)));
                    assert_eq!((new.1, new.2), (old.1, old.2), "{name}, again: {again}");
                }
            }
        }
    }
}
