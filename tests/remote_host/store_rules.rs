//! The far store's rules, each with a test that notices it gone: this
//! build's own files are replaced, never run, when a directory of spyc's
//! or the file itself is one others can write, or the file is a link
//! however `ls` shows its mode; another user's directory is refused and
//! another user's file replaced (#2283); and a user's `ControlMaster`
//! doesn't take spyc's commands from its master.

use std::path::{Path, PathBuf};

use spyc::remote::Failure;

use super::fork_lock;
use super::ssh_host::{STRANGER, can_give_away, give_away};
use super::{Far, chmod, connect_bounded, holds_this_build, mode_of, with_config};

/// This build's own files in an entry under a directory of spyc's that
/// group or others can write: not trusted as they are, so put there again,
/// and the directory made its user's alone to write.
#[test]
fn this_builds_files_under_a_directory_others_can_write_are_replaced() {
    let Some(far) = Far::start() else { return };
    let first = far.connect().unwrap_or_else(|f| panic!("first: {f}"));
    let entry = PathBuf::from(&first.entry);
    let state = far
        .store()
        .parent()
        .expect("spyc's state directory")
        .to_path_buf();
    for (dir, mode) in [
        (far.store(), 0o775),
        (entry.clone(), 0o770),
        (state, 0o757),
        (far.store(), 0o757),
    ] {
        chmod(&dir, mode);
        let again = far
            .connect()
            .unwrap_or_else(|f| panic!("{} {mode:o}: {f}\n{}", dir.display(), far.host.said()));
        assert!(
            again.pushed,
            "this build under {} at {mode:o} is replaced, not trusted: {again:?}",
            dir.display()
        );
        assert_eq!(
            mode_of(&dir) & 0o022,
            0,
            "only its user writes {} now",
            dir.display()
        );
        assert!(
            holds_this_build(&entry),
            "this build in {}",
            entry.display()
        );
    }
}

/// This build's own `spyc-jar` or `spyc`, writable by group or others:
/// not trusted as it is, so put there again, `0555`.
#[test]
fn this_builds_file_others_can_write_is_replaced() {
    let Some(far) = Far::start() else { return };
    let first = far.connect().unwrap_or_else(|f| panic!("first: {f}"));
    let entry = PathBuf::from(&first.entry);
    for (name, mode) in [("spyc-jar", 0o775), ("spyc", 0o757)] {
        let file = entry.join(name);
        chmod(&file, mode);
        let again = far
            .connect()
            .unwrap_or_else(|f| panic!("{name} {mode:o}: {f}\n{}", far.host.said()));
        assert!(
            again.pushed,
            "this build's {name} at {mode:o} is replaced, not trusted: {again:?}"
        );
        assert_eq!(mode_of(&file), 0o555, "{name}'s mode");
        assert!(
            holds_this_build(&entry),
            "this build in {}",
            entry.display()
        );
    }
}

/// The far side's own `ls`, for a wrapper in its place.
fn system_ls() -> PathBuf {
    ["/bin/ls", "/usr/bin/ls"]
        .iter()
        .map(PathBuf::from)
        .find(|p| p.exists())
        .expect("premise: ls in /bin or /usr/bin")
}

/// A store readied, then in part another user's, as `give` makes a path
/// and `take_back` undoes: spyc uses no directory of its own that is
/// another's, and says which; another's `spyc-jar` or `spyc` in its user's
/// own entry is replaced, never run.
fn a_strangers_part_of_the_store_is_not_used(
    far: &Far,
    give: impl Fn(&Path),
    take_back: impl Fn(&Path),
) {
    let first = far.connect().unwrap_or_else(|f| panic!("first: {f}"));
    let entry = PathBuf::from(&first.entry);
    let store = far.store();
    let state = store.parent().expect("spyc's state directory");
    for dir in [state, &store, &entry] {
        give(dir);
        let got = far.connect();
        let said = format!("{} is not yours", dir.display());
        assert!(
            matches!(&got, Err(Failure::Untrusted(why)) if *why == said),
            "{} is another user's: {got:?}\n{}",
            dir.display(),
            far.host.said()
        );
        take_back(dir);
    }
    for name in ["spyc-jar", "spyc"] {
        let file = entry.join(name);
        // Held open, so no file made meanwhile takes its inode's number,
        // by which the stand-in `ls` knows it.
        let _held = std::fs::File::open(&file).expect("open the far file");
        give(&file);
        let again = far
            .connect()
            .unwrap_or_else(|f| panic!("another user's {name}: {f}\n{}", far.host.said()));
        assert!(
            again.pushed,
            "another user's {name} is replaced, not trusted: {again:?}"
        );
        assert!(
            holds_this_build(&entry),
            "this build in {}",
            entry.display()
        );
    }
}

/// Parts of the far store that belong to another user, which only root
/// can make: elsewhere this skips, and the next test stands in for it.
#[test]
fn another_users_part_of_the_far_store_is_not_used() {
    use std::os::unix::fs::MetadataExt;
    if !can_give_away() {
        return;
    }
    let Some(far) = Far::start() else { return };
    a_strangers_part_of_the_store_is_not_used(
        &far,
        |path| {
            give_away(path, STRANGER);
            let owner = std::fs::metadata(path).expect("the far path").uid();
            assert_eq!(owner, STRANGER, "premise: {} is another's", path.display());
        },
        |path| give_away(path, 0),
    );
}

/// The same on a far side whose `ls` only shows them as another user's,
/// which needs no root.
#[test]
fn a_part_of_the_far_store_shown_as_another_users_is_not_used() {
    use std::os::unix::fs::MetadataExt;
    let Some(far) = Far::start() else { return };
    let strange = far.host.local_dir().join("strange-inode");
    std::fs::write(&strange, "none").expect("no path is another's yet");
    // spyc asks `ls -ldn PATH`, so the path is the second argument.
    fork_lock::write_program(
        far.host.far_bin().join("ls"),
        format!(
            "#!/bin/sh\n\
             inode=$('{ls}' -di \"$2\" | awk '{{ print $1 }}')\n\
             if [ \"$inode\" = \"$(cat '{strange}')\" ]; then\n\
             '{ls}' \"$@\" | awk '{{ $3 = {STRANGER}; print }}'\n\
             else exec '{ls}' \"$@\"; fi\n",
            strange = strange.display(),
            ls = system_ls().display(),
        ),
    )
    .expect("an ls that shows one path as another user's");
    a_strangers_part_of_the_store_is_not_used(
        &far,
        |path| {
            let inode = std::fs::metadata(path).expect("the far path").ino();
            std::fs::write(&strange, inode.to_string()).expect("name it another's");
        },
        |_| std::fs::write(&strange, "none").expect("no path is another's"),
    );
}

fn is_link(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

/// The entry's `spyc-jar` a link to a `0555` copy of this build's own, on
/// a far side whose `ls` shows a link's mode as macOS does
/// (`lrwxr-xr-x`), so no mode says it is lax: the link itself is what
/// spyc won't run, and it is replaced by this build's file. (Linux's
/// `lrwxrwxrwx` would read as lax anyway.)
#[test]
fn a_spyc_jar_link_whose_mode_reads_as_macos_shows_it_is_replaced() {
    let Some(far) = Far::start() else { return };
    let first = far.connect().unwrap_or_else(|f| panic!("first: {f}"));
    let entry = PathBuf::from(&first.entry);
    let good = far.host.local_dir().join("good-spyc-jar");
    fork_lock::copy_program(env!("CARGO_BIN_EXE_spyc-jar"), &good).expect("a good copy");
    chmod(&good, 0o555);
    let jar = entry.join("spyc-jar");
    std::fs::remove_file(&jar).expect("take the far spyc-jar away");
    std::os::unix::fs::symlink(&good, &jar).expect("link it to the good copy");
    fork_lock::write_program(
        far.host.far_bin().join("ls"),
        format!(
            "#!/bin/sh\n'{}' \"$@\" | sed 's/^lrwxrwxrwx/lrwxr-xr-x/'\n",
            system_ls().display()
        ),
    )
    .expect("an ls that shows a link as macOS does");
    let shown = far.host.run(&format!("ls -ldn '{}'", jar.display()));
    assert!(
        String::from_utf8_lossy(&shown.stdout).starts_with("lrwxr-xr-x"),
        "premise: the far ls shows the link as macOS does: {}",
        String::from_utf8_lossy(&shown.stdout)
    );
    let again = far
        .connect()
        .unwrap_or_else(|f| panic!("again: {f}\n{}", far.host.said()));
    assert!(again.pushed, "the link is replaced, not trusted: {again:?}");
    assert!(!is_link(&jar), "the link is replaced");
    assert!(
        holds_this_build(&entry),
        "this build in {}",
        entry.display()
    );
}

/// A host the user's ssh configuration makes every `ssh` a master of
/// (`ControlMaster yes`, or `auto`): spyc's commands still go through its
/// own master, so the host is readied whole over one connection.
#[test]
fn a_host_whose_ssh_config_says_control_master_yes_is_readied() {
    for setting in ["yes", "auto"] {
        let Some(mut far) = Far::start() else { return };
        with_config(&mut far, &format!("  ControlMaster {setting}\n"));
        let ready = connect_bounded(&far)
            .unwrap_or_else(|f| panic!("ControlMaster {setting}: {f}\n{}", far.host.said()));
        assert!(ready.pushed, "ControlMaster {setting}: {ready:?}");
        assert!(
            holds_this_build(Path::new(&ready.entry)),
            "ControlMaster {setting}: this build in {}",
            ready.entry
        );
        assert_eq!(
            far.host.connections(),
            2,
            "ControlMaster {setting}: the harness's connection and spyc's one master: {}",
            far.host.said()
        );
    }
}
