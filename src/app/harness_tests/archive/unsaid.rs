//! Ordinary steps in an archive that went wrong without a word: a removal
//! undone, a save dropped, a member read or written as another (#2612, #2546).

use super::put_again::remove;
use super::replaced::{NAMES, entered, opened};
use super::resaved::{SAVED, badge, noticed, save, text, write_back};
use super::*;

const AGAIN: &str = "and saved again\n";

/// Run `check` on each format, its staging folder watched or not.
fn each_way(check: impl Fn(&mut App, &Path, &str)) {
    for name in NAMES {
        for watched in [false, true] {
            entered(name, false, |app, archive, _| {
                let (wake, _woken) = std::sync::mpsc::channel();
                if watched {
                    watch(app, archive, wake);
                }
                check(app, archive, &format!("{name}, watched {watched}"));
            });
        }
    }
}

/// Watch `archive`'s staging folder, as the loop does from the mount on.
fn watch(app: &mut App, archive: &Path, wake: std::sync::mpsc::Sender<crate::app::Message>) {
    app.runtime.pane_wake_tx = Some(wake.clone());
    let root = &app.state.mounts.get(archive).expect("mounted").staging_root;
    let watch = crate::app::archive::StagingWatch::start(root, wake).expect("a watch");
    let watches = &mut app.runtime.staging_watches;
    watches.insert(archive.to_path_buf(), watch);
}

/// The names in the archive on disk, by the mount that read it again.
fn names(app: &App, archive: &Path) -> Vec<String> {
    let mount = app.state.mounts.get(archive).expect("mounted");
    let mut names: Vec<String> = (mount.index.entries.iter())
        .map(|entry| entry.inner.clone())
        .collect();
    names.sort();
    names
}

fn changed(app: &mut App, archive: &Path, member: &str, how: &str) {
    let at = opened(app, archive, member);
    save(&at, SAVED, false);
    noticed(app, archive, how);
}

// ── after a discard ──────────────────────────────────────────────────────────

#[test]
fn a_member_removed_after_a_discard_stays_removed() {
    each_way(|app, archive, how| {
        changed(app, archive, "a.txt", how);
        changed(app, archive, "b.txt", how);
        let _ = app.cmd_archive("discard");
        remove(app, archive, "a.txt");
        write_back(app);
        app.scan_archive_edits();
        let said = app.flash_text().unwrap_or_default().to_string();
        assert_eq!(badge(app, archive), "", "{how}: {said}");
        assert_eq!(names(app, archive), ["b.txt", "c.txt"], "{how}: {said}");
        let _ = opened(app, archive, "b.txt");
        assert_eq!(text(app, archive, "b.txt"), "original b\n", "{how}");
    });
}

#[test]
fn a_member_opens_as_the_archive_has_it_once_its_change_is_discarded() {
    each_way(|app, archive, how| {
        changed(app, archive, "b.txt", how);
        let _ = app.cmd_archive("discard");
        let b = opened(app, archive, "b.txt");
        let said = app.flash_text().unwrap_or_default().to_string();
        assert_eq!(text(app, archive, "b.txt"), "original b\n", "{how}: {said}");
        app.scan_archive_edits();
        assert_eq!(
            badge(app, archive),
            "",
            "{how}: read, and taken for a change"
        );
        save(&b, AGAIN, false);
        noticed(app, archive, how);
        assert_eq!(badge(app, archive), "~1", "{how}");
    });
}
