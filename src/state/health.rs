//! Startup health check for the `~/.local/state/spyc/` persistence layer.
//!
//! Validates inventory, marks, sessions, graveyard, frecency and the menu
//! hints' `learned.json` on launch.
//! Cleans up orphaned files automatically and returns warnings for
//! anything the user should know about. A file it reads goes through
//! `state::private::open_read`: a link, or a file not this user's, is never
//! read, warned about or removed.

use std::path::{Path, PathBuf};

use crate::state::graveyard::GRAVEYARD_CAP_BYTES;

/// Result of a startup health scan.
pub struct HealthReport {
    /// Human-readable warnings to flash to the user.
    pub warnings: Vec<String>,
    /// Number of orphaned files cleaned up.
    pub cleaned: usize,
}

/// Run all health checks. Safe to call before loading any state —
/// it only reads and removes orphaned files, never touches valid data.
pub fn check(state_dir: &Path) -> HealthReport {
    let mut warnings = Vec::new();
    let mut cleaned = 0usize;

    let (inv_cleaned, _inv_bytes) = check_paired_dir(
        &state_dir.join("inventory"),
        &mut warnings,
        "inventory",
        &["dat"],
    );
    cleaned += inv_cleaned;
    // The graveyard payload is `<uuid>.tar.zst` (current) or `<uuid>.dat`
    // (pre-v1.41.0 legacy, migrated by the cascade). Both must be recognized
    // as the metadata json's partner — otherwise every valid entry's json is
    // mistaken for an orphan and deleted, permanently breaking undo.
    let (gy_cleaned, gy_bytes) = check_paired_dir(
        &state_dir.join("graveyard"),
        &mut warnings,
        "graveyard",
        &["tar.zst", "dat"],
    );
    cleaned += gy_cleaned;
    check_marks(&state_dir.join("marks.toml"), &mut warnings);
    check_sessions(&state_dir.join("sessions"), &mut warnings);
    warn_on_graveyard_size(gy_bytes, &mut warnings);
    check_frecency(&state_dir.join("frecency.json"), &mut warnings);
    check_learned(&state_dir.join("learned.json"), &mut warnings);

    HealthReport { warnings, cleaned }
}

/// Check a paired-file directory (inventory or graveyard). Every
/// `<stem>.json` should have a matching payload (`<stem>.<suffix>` for one
/// of `payload_suffixes`) and vice versa. Orphans on either side are
/// removed and counted.
///
/// `payload_suffixes` is matched as a full filename suffix, not via
/// `Path::extension` — the graveyard's `<uuid>.tar.zst` has extension
/// `zst` and stem `<uuid>.tar`, so naive extension/stem pairing would
/// never match it against `<uuid>.json` and would delete every live
/// entry as an "orphan".
///
/// Another spyc may be writing a pair, whose payload comes first: one that was written
/// less than [`LEFT_FOR`] ago, is held, or whose other half is there by now, stays. So
/// does the temporary file that either is written to first.
///
/// **Opens nothing but an old payload with no metadata.** Pairing is decided from
/// filenames, and a corrupt metadata file is detected from the size `read_dir`
/// already reports. This used to `read_to_string` + `serde_json::from_str`
/// *every* `<stem>.json` on every launch to prove it parsed, which cost 526ms
/// of the 550ms this function took on a 5000-entry graveyard — 5000 file opens,
/// on the synchronous startup path.
///
/// That validation was guarding a state that cannot occur: both writers
/// ([`crate::state::graveyard::Graveyard::write_entry_as`] and
/// [`crate::state::inventory`]) emit their json through
/// [`crate::fs::write_atomic`], which writes a temp file and renames it. A
/// rename is atomic, so a `<stem>.json` here is either absent or complete —
/// never half-written. A zero-length one is still treated as corrupt, since
/// that check is free.
///
/// Anything unparseable that does slip in (bit rot, a hand-edited file) is
/// skipped by the readers rather than crashing them —
/// `graveyard::read_entries` and the inventory loader both `.ok()?` the parse —
/// so the cost of not catching it eagerly is a stale pair on disk, not a
/// failure. The size warning below still counts its bytes.
///
/// Returns `(removed, total_bytes)`; the byte total is summed from the same
/// walk so the caller doesn't need a second pass over the directory.
fn check_paired_dir(
    dir: &Path,
    warnings: &mut Vec<String>,
    label: &str,
    payload_suffixes: &[&str],
) -> (usize, u64) {
    // Listed and removed through the folder's handle, walked down from the
    // root spyc's start checked (`crate::state::private`).
    let Ok(entries) = crate::state::private::list(dir) else {
        return (0, 0); // directory missing is fine — first run
    };

    let mut jsons = std::collections::HashSet::new();
    let mut payload_stems = std::collections::HashSet::new();
    let mut payload_files: Vec<(String, PathBuf)> = Vec::new();
    let mut corrupt_json = 0usize;
    let mut unfinished = 0usize;
    let mut total_bytes = 0u64;

    for entry in entries {
        let path = entry.path.clone();
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        // One `lstat` per entry, from the listing, reused for both the
        // corrupt check and the size total.
        let len = entry.len();
        total_bytes += len;
        if let Some(stem) = name.strip_suffix(".json") {
            if len == 0 {
                // An empty metadata file can never parse. Written atomically,
                // so this should be unreachable; cheap to keep honest.
                corrupt_json += 1;
                let _ = crate::state::private::remove(&path);
            } else {
                jsons.insert(stem.to_string());
            }
        } else if let Some(stem) = payload_suffixes
            .iter()
            .find_map(|suf| name.strip_suffix(&format!(".{suf}")))
        {
            payload_stems.insert(stem.to_string());
            if is_old(&entry) {
                payload_files.push((stem.to_string(), path));
            }
        } else if let Some(stem) = moved_aside_stem(name, payload_suffixes) {
            // A payload refused and moved aside keeps its metadata, which
            // says what it was and where it goes back to.
            payload_stems.insert(stem.to_string());
        } else if is_temporary(name) && is_old(&entry) {
            let _ = crate::state::private::remove(&path);
            unfinished += 1;
        }
        // else: ignore unexpected files
    }

    let mut removed = corrupt_json + unfinished;

    // Orphaned .json (no matching payload) — already skipped by load,
    // clean them up.
    for stem in jsons.difference(&payload_stems) {
        let there = |suf| crate::state::private::look(&dir.join(format!("{stem}.{suf}"))).is_ok();
        if payload_suffixes.iter().any(there) {
            continue;
        }
        let path = dir.join(format!("{stem}.json"));
        let _ = crate::state::private::remove(&path);
        removed += 1;
    }

    // Orphaned payloads (no matching .json) — interrupted writes, or
    // entries whose metadata was already lost. Reclaim the disk.
    for (stem, path) in &payload_files {
        // The lock first: its writer lets go once the `.json` is there.
        if !jsons.contains(stem)
            && !is_held(path)
            && crate::state::private::look(&dir.join(format!("{stem}.json"))).is_err()
        {
            let _ = crate::state::private::remove(path);
            removed += 1;
        }
    }

    if corrupt_json > 0 {
        warnings.push(format!(
            "{label}: removed {}",
            crate::words::counted(corrupt_json, "corrupt metadata file")
        ));
    }
    if removed > corrupt_json {
        let orphans = removed - corrupt_json;
        warnings.push(format!(
            "{label}: cleaned up {}",
            crate::words::counted(orphans, "orphaned file")
        ));
    }

    (removed, total_bytes)
}

/// Whether `name` is one `state::private` writes to before the file has its own.
fn is_temporary(name: &str) -> bool {
    let before = name.strip_suffix(".tmp");
    before.is_some_and(|before| before.starts_with('.'))
}

/// How long ago a file was last written before it can be what a killed spyc left. A lock
/// alone doesn't say: spyc 3.0 takes none, a disk may have none, and either goes on to
/// remove the user's file for an archive that isn't there.
const LEFT_FOR: std::time::Duration = std::time::Duration::from_hours(24);

fn is_old(entry: &crate::state::private::Listed) -> bool {
    entry.modified().elapsed().is_ok_and(|age| age >= LEFT_FOR)
}

/// Whether a spyc that is writing the payload at `path` has it locked.
fn is_held(path: &Path) -> bool {
    use crate::state::private::{is_held, open_member};
    open_member(path).is_ok_and(|file| is_held(&file))
}

/// The stem of `name` when it is a payload `state::private` moved aside:
/// `<stem>.<suffix>.open-to-others`, or that and `.<n>`.
fn moved_aside_stem<'a>(name: &'a str, payload_suffixes: &[&str]) -> Option<&'a str> {
    let (before, after) = name.split_once(".open-to-others")?;
    let numbered = after
        .strip_prefix('.')
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    if !after.is_empty() && !numbered {
        return None;
    }
    payload_suffixes
        .iter()
        .find_map(|suf| before.strip_suffix(&format!(".{suf}")))
}

/// Check marks.toml — warn if it exists but can't be parsed.
fn check_marks(path: &Path, warnings: &mut Vec<String>) {
    let Ok(text) = crate::state::private::read_to_string(path) else {
        return; // missing, or not this user's own file, which spyc doesn't read
    };
    if text.is_empty() {
        return;
    }
    if toml::from_str::<toml::Value>(&text).is_err() {
        warnings.push("marks.toml is corrupt; marks will be empty this session".into());
    }
}

/// Check session files — warn about corrupt ones.
fn check_sessions(dir: &Path, warnings: &mut Vec<String>) {
    let Ok(entries) = crate::state::private::list(dir) else {
        return; // missing is fine
    };

    let mut corrupt = 0usize;
    for entry in entries {
        let path = entry.path;
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        // A link, or a file not this user's, is neither read nor removed.
        let Ok(text) = crate::state::private::read_to_string(&path) else {
            continue;
        };
        if serde_json::from_str::<serde_json::Value>(&text).is_err() {
            let _ = crate::state::private::remove(&path);
            corrupt += 1;
        }
    }

    if corrupt > 0 {
        warnings.push(format!(
            "sessions: removed {}",
            crate::words::counted(corrupt, "corrupt session file")
        ));
    }
}

/// Warn if the graveyard is approaching the cap its own FIFO cascade enforces.
///
/// Takes the total rather than deriving it, because [`check_paired_dir`] has
/// already walked the directory and stat'd every entry — this used to be a
/// second full walk for the same number.
///
/// The threshold is derived from [`GRAVEYARD_CAP_BYTES`] rather than set
/// independently. A fixed 100 MB against a 500 MB cap told the user to act on a
/// state spyc considers entirely healthy — the cascade evicts nothing until the
/// cap — so the warning read as a chore that never went away no matter what was
/// cleared.
fn warn_on_graveyard_size(total_bytes: u64, warnings: &mut Vec<String>) {
    if total_bytes <= WARN_ABOVE_BYTES {
        return;
    }
    let mb = total_bytes / (1024 * 1024);
    let cap_mb = GRAVEYARD_CAP_BYTES / (1024 * 1024);
    // Names the way in that exists. This used to say "run `z`" — which is bound,
    // but to `EmptyInventory`: following the advice moves the inventory INTO the
    // graveyard, growing the thing the warning is about. `Z` (purge all) is the
    // key meant, and it only exists once you are inside the view.
    warnings.push(format!(
        "graveyard is using {mb} MB of {cap_mb} MB; above that the oldest entries move to the \
         system trash (`:graveyard` then `Z` clears it now)"
    ));
}

/// Warn once the graveyard passes 80% of the cap: close enough that the next few
/// deletions start silently evicting the oldest, which is worth a heads-up, and
/// far enough that an ordinary working graveyard never trips it.
const WARN_ABOVE_BYTES: u64 = GRAVEYARD_CAP_BYTES / 5 * 4;

/// Validate the frecency database (JSON).
fn check_frecency(path: &Path, warnings: &mut Vec<String>) {
    if let Ok(text) = crate::state::private::read_to_string(path)
        && serde_json::from_str::<crate::state::frecency::Frecency>(&text).is_err()
    {
        warnings.push(format!("frecency: corrupt {}", path.display()));
    }
}

/// Validate `learned.json`: one that doesn't parse loads as empty, so the menu
/// hints start over, and the user hears why.
fn check_learned(path: &Path, warnings: &mut Vec<String>) {
    if let Ok(text) = crate::state::private::read_to_string(path)
        && crate::state::Learned::parse(&text).is_err()
    {
        warnings.push(format!(
            "menu hints: corrupt {}; the menus name every key again",
            path.display()
        ));
    }
}

/// Resolve the state directory path, consistent with other state modules.
pub fn state_dir() -> Option<PathBuf> {
    crate::state::state_root()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The warning must name a way in that exists. It said "run `z`" long after
    /// the keymap slimming demoted the graveyard to a `:` command, so following it
    /// landed the user in `^a z`'s pane zoom with no idea what they were looking
    /// at — and `Z`, the purge-all, is only reachable once inside the view.
    #[test]
    fn the_graveyard_warning_names_the_command_that_opens_it() {
        let mut warnings = Vec::new();
        warn_on_graveyard_size(GRAVEYARD_CAP_BYTES, &mut warnings);
        let [msg] = warnings.as_slice() else {
            panic!("expected one warning, got {warnings:?}");
        };
        assert!(msg.contains(":graveyard"), "names the view: {msg}");
        assert!(
            msg.contains("`Z`"),
            "names the purge-all key you press once inside: {msg}"
        );
    }

    /// Derived from the cap, not set independently. A fixed 100 MB against a
    /// 500 MB cascade cap nagged about a graveyard spyc considers entirely
    /// healthy — nothing is evicted until the cap, so the warning asked for work
    /// that changed nothing and came back every launch.
    #[test]
    fn the_graveyard_warning_stays_quiet_well_under_the_cap() {
        // The reported graveyard: a hair over the old fixed 100 MB threshold, and
        // a fifth of the cap. Sized past that old number on purpose — at exactly
        // 100 MB the old code was silent too, so this would prove nothing.
        let mut warnings = Vec::new();
        warn_on_graveyard_size(101 * 1024 * 1024, &mut warnings);
        assert!(
            warnings.is_empty(),
            "a fifth of the cap warrants nothing: {warnings:?}"
        );

        // It does still fire as the cap comes into range, where the next few
        // deletions start silently evicting the oldest entries.
        let mut warnings = Vec::new();
        warn_on_graveyard_size(WARN_ABOVE_BYTES + 1, &mut warnings);
        assert_eq!(warnings.len(), 1, "got: {warnings:?}");
        // The heads-up has to land before the cascade, not after.
        const { assert!(WARN_ABOVE_BYTES < GRAVEYARD_CAP_BYTES) };
    }

    #[test]
    fn empty_state_dir_is_healthy() {
        let tmp = tempfile::tempdir().unwrap();
        let report = check(tmp.path());
        assert_eq!(report.warnings, [] as [String; 0]);
        assert_eq!(report.cleaned, 0);
    }

    #[test]
    fn orphaned_dat_cleaned_up() {
        let tmp = tempfile::tempdir().unwrap();
        let inv = tmp.path().join("inventory");
        std::fs::create_dir_all(&inv).unwrap();
        // .dat without .json
        std::fs::write(inv.join("abc123.dat"), b"orphan").unwrap();
        age(&inv.join("abc123.dat"));
        let report = check(tmp.path());
        assert_eq!(report.cleaned, 1);
        assert!(!inv.join("abc123.dat").exists());
    }

    /// Two days ago, for a file `at` that nothing writes any more.
    fn age(at: &Path) {
        let then = std::time::SystemTime::now() - std::time::Duration::from_hours(48);
        let file = std::fs::File::options().write(true).open(at).unwrap();
        file.set_modified(then).unwrap();
    }

    /// An older spyc beside this one may be writing it, and holds no lock: 3.0 went on,
    /// wrote the `.json` and removed what the archive no longer had.
    #[test]
    fn what_was_written_a_moment_ago_stays_and_an_old_leftover_goes() {
        for name in [
            "graveyard/a.tar.zst",
            "graveyard/.a.json.7.0.tmp",
            "inventory/a.dat",
            "inventory/.a.dat.7.0.tmp",
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let at = tmp.path().join(name);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(&at, b"a part").unwrap();
            assert_eq!(check(tmp.path()).cleaned, 0, "{name}");
            assert!(at.exists(), "{name}");
            age(&at);
            assert_eq!(check(tmp.path()).cleaned, 1, "{name}");
            assert!(!at.exists(), "{name}");
        }
    }

    #[test]
    fn orphaned_json_cleaned_up() {
        let tmp = tempfile::tempdir().unwrap();
        let inv = tmp.path().join("inventory");
        std::fs::create_dir_all(&inv).unwrap();
        // .json without .dat
        std::fs::write(inv.join("abc123.json"), r#"{"id":"abc123"}"#).unwrap();
        let report = check(tmp.path());
        assert_eq!(report.cleaned, 1);
        assert!(!inv.join("abc123.json").exists());
    }

    /// An empty metadata file is still cleaned. This is the reachable form of
    /// "corrupt": the writers rename a complete temp file into place, so a
    /// zero-length json is the only shape a broken write could leave, and the
    /// size `read_dir` already reports is enough to spot it.
    #[test]
    fn empty_json_removed() {
        let tmp = tempfile::tempdir().unwrap();
        let inv = tmp.path().join("inventory");
        std::fs::create_dir_all(&inv).unwrap();
        std::fs::write(inv.join("bad.json"), b"").unwrap();
        std::fs::write(inv.join("bad.dat"), b"data").unwrap();
        let report = check(tmp.path());
        assert!(report.cleaned > 0);
        assert!(report.warnings.iter().any(|w| w.contains("corrupt")));
        assert!(!inv.join("bad.json").exists());
    }

    /// DELIBERATE NARROWING, recorded so it isn't mistaken for a regression.
    ///
    /// A non-empty but unparseable json is no longer removed. Detecting it meant
    /// opening and parsing every metadata file on every launch — 526ms of a
    /// 550ms startup check on a 5000-entry graveyard — to guard a state atomic
    /// writes make impossible.
    ///
    /// The cost of tolerating it is a stale pair on disk, NOT a failure: the
    /// readers skip an unparseable entry rather than choking on it, which this
    /// test also pins.
    #[test]
    fn a_nonempty_unparseable_json_is_tolerated_not_removed() {
        let tmp = tempfile::tempdir().unwrap();
        let grave = tmp.path().join("graveyard");
        std::fs::create_dir_all(&grave).unwrap();
        std::fs::write(grave.join("bad.json"), "not json {{{").unwrap();
        std::fs::write(grave.join("bad.tar.zst"), b"payload").unwrap();

        let report = check(tmp.path());
        assert_eq!(report.cleaned, 0, "the pair is left alone");
        assert!(grave.join("bad.json").exists());
        assert!(
            grave.join("bad.tar.zst").exists(),
            "its payload is not an orphan while the json is present"
        );

        // And the reader tolerates it: the entry simply doesn't appear.
        crate::state::with_state_root(tmp.path(), || {
            assert!(
                crate::state::graveyard::Graveyard::load()
                    .entries
                    .is_empty(),
                "an unparseable entry must be skipped, not surfaced or fatal"
            );
        });
    }

    /// The size warning still fires — it now reads the total from the same walk
    /// that does the pairing, instead of a second pass over the directory.
    #[test]
    fn size_warning_comes_from_the_pairing_walk() {
        let tmp = tempfile::tempdir().unwrap();
        let grave = tmp.path().join("graveyard");
        std::fs::create_dir_all(&grave).unwrap();
        // One valid pair, payload just over the warn threshold. Sized from the
        // constant, not a literal, so moving the threshold can't leave this test
        // asserting against a number it no longer means. Sparse — `set_len`
        // allocates nothing.
        std::fs::write(grave.join("big.json"), br#"{"id":"big"}"#).unwrap();
        let f = std::fs::File::create(grave.join("big.tar.zst")).unwrap();
        f.set_len(WARN_ABOVE_BYTES + 1).unwrap();
        drop(f);

        let report = check(tmp.path());
        assert_eq!(report.cleaned, 0, "a valid pair is untouched");
        assert!(
            report.warnings.iter().any(|w| w.contains("MB")),
            "expected a size warning, got {:?}",
            report.warnings
        );
    }

    #[test]
    fn valid_pair_untouched() {
        let tmp = tempfile::tempdir().unwrap();
        let inv = tmp.path().join("inventory");
        std::fs::create_dir_all(&inv).unwrap();
        std::fs::write(inv.join("good.json"), r#"{"id":"good"}"#).unwrap();
        std::fs::write(inv.join("good.dat"), b"content").unwrap();
        let report = check(tmp.path());
        assert_eq!(report.cleaned, 0);
        assert!(inv.join("good.json").exists());
        assert!(inv.join("good.dat").exists());
    }

    #[test]
    fn graveyard_tar_zst_pair_is_untouched() {
        // The post-v1.41.0 schema: <uuid>.json + <uuid>.tar.zst. The old
        // check paired json↔dat only, so it deleted every live json here.
        let tmp = tempfile::tempdir().unwrap();
        let grave = tmp.path().join("graveyard");
        std::fs::create_dir_all(&grave).unwrap();
        std::fs::write(grave.join("uuid1.json"), r#"{"id":"uuid1"}"#).unwrap();
        std::fs::write(grave.join("uuid1.tar.zst"), b"\x28\xb5\x2f\xfd").unwrap();
        let report = check(tmp.path());
        assert_eq!(report.cleaned, 0, "valid graveyard pair must survive");
        assert!(grave.join("uuid1.json").exists());
        assert!(grave.join("uuid1.tar.zst").exists());
    }

    #[test]
    fn graveyard_legacy_dat_pair_is_untouched() {
        // Pre-v1.41.0 entries (<uuid>.json + <uuid>.dat) are still valid —
        // the cascade migrates them; the health check must not delete them.
        let tmp = tempfile::tempdir().unwrap();
        let grave = tmp.path().join("graveyard");
        std::fs::create_dir_all(&grave).unwrap();
        std::fs::write(grave.join("old1.json"), r#"{"id":"old1"}"#).unwrap();
        std::fs::write(grave.join("old1.dat"), b"legacy").unwrap();
        let report = check(tmp.path());
        assert_eq!(report.cleaned, 0);
        assert!(grave.join("old1.json").exists());
        assert!(grave.join("old1.dat").exists());
    }

    #[test]
    fn graveyard_orphaned_tar_zst_removed() {
        // A tarball with no metadata json (interrupted write, or stranded by
        // the old bug) is unreachable from the viewer — reclaim the disk.
        let tmp = tempfile::tempdir().unwrap();
        let grave = tmp.path().join("graveyard");
        std::fs::create_dir_all(&grave).unwrap();
        std::fs::write(grave.join("lonely.tar.zst"), b"\x28\xb5\x2f\xfd").unwrap();
        age(&grave.join("lonely.tar.zst"));
        let report = check(tmp.path());
        assert_eq!(report.cleaned, 1);
        assert!(!grave.join("lonely.tar.zst").exists());
    }

    #[test]
    fn graveyard_orphaned_json_removed() {
        let tmp = tempfile::tempdir().unwrap();
        let grave = tmp.path().join("graveyard");
        std::fs::create_dir_all(&grave).unwrap();
        std::fs::write(grave.join("meta.json"), r#"{"id":"meta"}"#).unwrap();
        let report = check(tmp.path());
        assert_eq!(report.cleaned, 1);
        assert!(!grave.join("meta.json").exists());
    }

    #[test]
    fn corrupt_marks_warns() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("marks.toml"), "not = [valid toml").unwrap();
        let report = check(tmp.path());
        assert!(report.warnings.iter().any(|w| w.contains("marks.toml")));
    }

    #[test]
    fn corrupt_session_removed() {
        let tmp = tempfile::tempdir().unwrap();
        let sess = tmp.path().join("sessions");
        std::fs::create_dir_all(&sess).unwrap();
        std::fs::write(sess.join("123.json"), "broken{{{").unwrap();
        let report = check(tmp.path());
        assert!(report.warnings.iter().any(|w| w.contains("session")));
        assert!(!sess.join("123.json").exists());
    }

    #[test]
    fn corrupt_frecency_warns() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("frecency.json"), "not valid json{{{").unwrap();
        let report = check(tmp.path());
        assert!(report.warnings.iter().any(|w| w.contains("frecency")));
    }

    #[test]
    fn valid_frecency_no_warning() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("frecency.json"), r#"{"entries":{}}"#).unwrap();
        let report = check(tmp.path());
        assert!(!report.warnings.iter().any(|w| w.contains("frecency")));
    }

    /// `path` holding `text`, `0600`: a file of this user's that only they
    /// can write.
    fn plant(path: &Path, text: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(path, text).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }

    /// The check at start reads a state file only when it is this user's own:
    /// one that is a link, or another user's, is neither read, warned about as
    /// corrupt, nor removed.
    #[test]
    fn a_state_file_that_is_a_link_or_another_users_is_never_read() {
        let tmp = tempfile::tempdir().unwrap();
        let state = tmp.path().join("spyc");
        let sessions = state.join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        let corrupt = tmp.path().join("corrupt");
        plant(&corrupt, "{{{ none of toml or json");
        let files = [
            state.join("marks.toml"),
            state.join("frecency.json"),
            state.join("learned.json"),
            sessions.join("1.json"),
        ];
        for file in &files {
            std::os::unix::fs::symlink(&corrupt, file).unwrap();
        }
        let report = check(&state);
        assert_eq!(
            report.warnings,
            [] as [String; 0],
            "a state file was read through a link"
        );
        assert!(
            sessions.join("1.json").symlink_metadata().is_ok(),
            "a session file was judged through a link and removed"
        );
        for file in &files {
            std::fs::remove_file(file).unwrap();
            plant(file, "{{{ none of toml or json");
        }
        let other = rustix::process::getuid().as_raw() + 1;
        let report = crate::state::private::as_uid(other, || check(&state));
        assert_eq!(
            report.warnings,
            [] as [String; 0],
            "another user's state file was read"
        );
        assert!(
            sessions.join("1.json").exists(),
            "another user's session file was read and removed"
        );
        let report = check(&state);
        assert_eq!(
            report.warnings.len(),
            4,
            "premise: this user's corrupt files are each found: {:?}",
            report.warnings
        );
    }
}
