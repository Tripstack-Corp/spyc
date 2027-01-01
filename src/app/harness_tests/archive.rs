//! Harness tests for archive mounts: `Enter` on a container, browsing what it
//! holds, and climbing back out.
//!
//! The mount itself is driven by running the worker inline and applying its
//! outcome, which is exactly what the event loop does — just without the thread,
//! so the assertions are deterministic.
//!
//! A fixture that moves a column into or out of a mount canonicalizes its
//! directory first, as `chdir` canonicalizes a column's.

use super::*;
use crate::app::archive_ops::{ArchiveOp, ArchiveOutcome, run_archive_op};
use crate::keymap::Action;

use std::io::Write as _;
use std::path::{Path, PathBuf};

pub(super) fn build_zip(path: &Path) {
    let file = std::fs::File::create(path).unwrap();
    let mut w = zip::ZipWriter::new(file);
    let opts = zip::write::SimpleFileOptions::default().unix_permissions(0o644);
    for (name, body) in [
        ("README.md", "# pkg\n"),
        ("src/main.rs", "fn main() {}\n"),
        ("src/deep/mod.rs", "pub fn helper() {}\n"),
    ] {
        w.start_file(name, opts).unwrap();
        w.write_all(body.as_bytes()).unwrap();
    }
    w.finish().unwrap();
}

/// Run the mount the way the loop would — worker first, then the drain that
/// applies the outcome — and hand back the effects the drain produced.
pub(super) fn mount_inline(app: &mut App, archive: &Path, staging: &Path) -> Vec<Effect> {
    let outcome = run_archive_op(ArchiveOp::Mount {
        path: archive.to_path_buf(),
        staging_root: staging.to_path_buf(),
        limits: app.state.active_project().config.archive.limits(),
        max_entries: 1000,
        confirmed: false,
        cancel: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        then: None,
        address: None,
        depth: 0,
        reset_staging: false,
        hold: None,
        given: crate::archive::mount::GivenOut::new(),
        watch: None,
    });
    assert!(
        matches!(outcome, ArchiveOutcome::Mounted { .. }),
        "fixture should mount: {outcome:?}"
    );
    app.file_archive_outcome(outcome);
    let (_, fx) = app.apply_archive_outcomes();
    fx
}

/// Puts the process cwd back on drop, at the crate root: the one path
/// guaranteed to still exist. A process cwd left in a cleaned-up tempdir fails
/// every later test in this binary that needs a working directory with "Could
/// not obtain the current working directory".
struct CwdGuard;

impl Drop for CwdGuard {
    fn drop(&mut self) {
        let _ = std::env::set_current_dir(env!("CARGO_MANIFEST_DIR"));
    }
}

/// Apply the effects a handler returned, for the two kinds these tests produce.
/// The real executor spawns threads; running them inline keeps the assertions
/// deterministic.
fn apply_effects(app: &mut App, effects: Vec<Effect>) {
    for effect in effects {
        match effect {
            Effect::ChangeDir {
                path,
                focus,
                on_ok,
                err_prefix,
            } => app
                .state
                .change_dir(&path, focus.as_deref(), on_ok.as_deref(), err_prefix),
            Effect::Archive(op) => {
                let outcome = run_archive_op(op);
                app.file_archive_outcome(outcome);
                app.apply_archive_outcomes();
            }
            _ => {}
        }
    }
}

fn row_names(app: &App) -> Vec<String> {
    app.state
        .cur()
        .rows
        .iter()
        .map(|r| r.display.clone())
        .collect()
}

/// Run whatever the screen produced, then whatever the drain produced, until the
/// effects settle — the loop's behaviour, minus the threads. A question whether a copy
/// may replace what is there is answered `y`: `folder_opening/asks.rs` is of those.
/// The hop limit is a runaway guard, not a budget — reaching it means the chain
/// grew past what this driver models, and every assertion after the call would
/// then run against half-applied state and fail somewhere unrelated. Say so here
/// instead.
const SETTLE_HOPS: usize = 5;

fn settle(app: &mut App, effects: Vec<Effect>) {
    let mut queue = effects;
    for _ in 0..SETTLE_HOPS {
        if queue.is_empty() {
            return;
        }
        let mut next = Vec::new();
        for effect in queue {
            let Some(effect) = app.screen_archive_effect(effect) else {
                continue;
            };
            match effect {
                Effect::Archive(op) => {
                    let outcome = run_archive_op(op);
                    app.file_archive_outcome(outcome);
                }
                Effect::Inventory(op) => {
                    app.file_inventory_outcome(crate::app::inventory_ops::run_inventory_op(op));
                }
                Effect::FileOp(op) => {
                    let (work, _) = app.file_work(op);
                    app.runtime.file_results.land(work());
                }
                Effect::Graveyard(op) => {
                    app.file_graveyard_outcome(crate::app::graveyard_ops::run_graveyard_op(op));
                }
                // A folder of a mount is open at once.
                Effect::ChangeDir { ref path, .. } if app.state.mounts.contains(path) => {
                    app.change_folder(effect);
                }
                // A mount re-issues the `ChangeDir` that was waiting for it.
                Effect::ChangeDir {
                    path,
                    focus,
                    on_ok,
                    err_prefix,
                } => app
                    .state
                    .change_dir(&path, focus.as_deref(), on_ok.as_deref(), err_prefix),
                _ => {}
            }
        }
        let (_, fx) = app.apply_archive_outcomes();
        next.extend(fx);
        next.extend(app.land_paged_files());
        app.apply_graveyard_outcomes();
        app.apply_inventory_outcomes();
        let (_, file_fx) = app.apply_file_outcomes();
        next.extend(file_fx);
        next.extend(app.say_yes_to_replacing());
        queue = next;
    }
    assert!(
        queue.is_empty(),
        "effects still pending after {SETTLE_HOPS} hops: {queue:?}. The chain got \
         longer than this driver models — raise SETTLE_HOPS deliberately rather \
         than letting the caller assert against half-applied state."
    );
}

/// `effect` past the screen, with a yes to what it would replace.
fn screened(app: &mut App, effect: Effect) -> Option<Effect> {
    let went = app.screen_archive_effect(effect);
    went.or_else(|| {
        let agreed = app.say_yes_to_replacing().pop()?;
        app.screen_archive_effect(agreed)
    })
}

/// Read an archive's member names back off disk.
fn member_names(archive: &Path) -> Vec<String> {
    let indexed =
        crate::archive::read::index_seekable(archive, crate::archive::ArchiveFormat::Zip, 1000)
            .unwrap();
    let mut names: Vec<String> = indexed
        .index
        .entries
        .iter()
        .filter(|e| e.locator != crate::archive::Locator::Implied)
        .map(|e| e.inner.clone())
        .collect();
    names.sort();
    names
}

/// Same three members, as a `.tar.gz` — a *streamed* mount, which extracts every
/// member as it reads because a compressed tar can't be listed any other way.
fn build_tar_gz(path: &Path) {
    let enc = flate2::write::GzEncoder::new(
        std::fs::File::create(path).unwrap(),
        flate2::Compression::default(),
    );
    let mut b = tar::Builder::new(enc);
    for (name, body) in [
        ("README.md", "# pkg\n"),
        ("src/main.rs", "fn main() {}\n"),
        ("src/deep/mod.rs", "pub fn helper() {}\n"),
    ] {
        let mut h = tar::Header::new_gnu();
        h.set_size(body.len() as u64);
        h.set_mode(0o644);
        h.set_mtime(1_000_000);
        h.set_entry_type(tar::EntryType::Regular);
        b.append_data(&mut h, name, body.as_bytes()).unwrap();
    }
    b.into_inner().unwrap().finish().unwrap();
}

/// A `.tar.gz` with `count` small members, for the staged-set bound.
fn build_tar_gz_with(path: &Path, count: usize) {
    let enc = flate2::write::GzEncoder::new(
        std::fs::File::create(path).unwrap(),
        flate2::Compression::default(),
    );
    let mut b = tar::Builder::new(enc);
    for i in 0..count {
        let body = format!("member {i}\n");
        let mut h = tar::Header::new_gnu();
        h.set_size(body.len() as u64);
        h.set_mode(0o644);
        h.set_mtime(1_000_000);
        h.set_entry_type(tar::EntryType::Regular);
        b.append_data(&mut h, format!("file-{i}.txt"), body.as_bytes())
            .unwrap();
    }
    b.into_inner().unwrap().finish().unwrap();
}

mod canonical;
mod columns;
mod copying;
mod failed_copy;
mod gone;
mod kept;
mod leaving;
mod many;
mod menu;
mod mounting;
mod navigation;
mod no_threads;
mod paging;
mod pane;
mod pending;
mod put_again;
mod read_only;
mod reading;
mod rebuilt;
mod replaced;
mod reread;
mod resaved;
mod same_to_a_disk;
mod shell;
mod unread;
mod unsaid;
mod writing;
mod written;
