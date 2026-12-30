//! A jar's token (`JAR_PROTOCOL.md` R26): 32 random bytes as hex, handed to
//! the jar on its standard input and kept `0600` under spyc's state, by the
//! socket's name, so a spyc after a crash can take its jars back. Never in an
//! argument or the environment, where any process of the user's can read it.
//!
//! Forgetting a token takes the jar's start mark with it (`start_mark`).
//!
//! Beside each, in `jar-token-owners/`, the process table of the spyc that
//! wrote it (#1848): two machines sharing a home share this directory, and a
//! session of one name on both shares a token's path. A token another
//! table's spyc keeps is never replaced or forgotten here; one with no owner
//! recorded, an older spyc's, is judged as before.

use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::Context;

use super::place::Place;

/// A fresh token.
pub(super) fn new() -> anyhow::Result<Vec<u8>> {
    let mut raw = [0u8; 32];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut raw))
        .context("read a jar token from /dev/urandom")?;
    Ok(raw
        .iter()
        .fold(String::new(), |mut s, b| {
            use std::fmt::Write as _;
            let _ = write!(s, "{b:02x}");
            s
        })
        .into_bytes())
}

fn path(place: &Place, socket: &Path) -> Option<PathBuf> {
    path_in(&place.tokens, socket)
}

fn path_in(dir: &Path, socket: &Path) -> Option<PathBuf> {
    Some(dir.join(socket.file_stem()?))
}

/// Where the owner of the token for the jar at `socket` in the tokens
/// directory `dir` is kept: `jar-token-owners/` beside it, by the same name.
fn owner_path_in(dir: &Path, socket: &Path) -> Option<PathBuf> {
    dir.parent()?;
    Some(owners_beside(dir).join(socket.file_stem()?))
}

/// The folder of who keeps each token, beside the tokens directory `dir`.
pub(super) fn owners_beside(dir: &Path) -> PathBuf {
    dir.with_file_name("jar-token-owners")
}

/// Who keeps the token for the jar at `socket` in `dir`, named, when it is
/// a spyc on another process table (#1848). `None` when there is no token,
/// or it is this table's, or an earlier boot's of this machine, or no owner
/// was recorded for it.
fn kept_by_another(dir: &Path, socket: &Path) -> Option<String> {
    use crate::proc_group::table::{self, Table, Whereabouts};
    crate::state::private::look(&path_in(dir, socket)?).ok()?;
    let owner = crate::state::private::read(&owner_path_in(dir, socket)?).ok()?;
    let owner: Table = serde_json::from_slice(&owner).ok()?;
    (table::judge(&owner, &table::here()) == Whereabouts::Elsewhere).then(|| owner.named())
}

/// Refused when a spyc on another process table keeps the token for the jar
/// at `socket` (#1848): it is that spyc's, never replaced here.
pub(super) fn not_anothers(place: &Place, socket: &Path) -> anyhow::Result<()> {
    match kept_by_another(&place.tokens, socket) {
        Some(owner) => anyhow::bail!(
            "{} is the jar token a spyc on {owner} keeps under this name in a home this \
             machine shares: it isn't replaced",
            path(place, socket).unwrap_or_default().display()
        ),
        None => Ok(()),
    }
}

/// Keep `token` for the jar at `socket`: only in a `jar-tokens/` that is
/// this user's alone, as a new `0600` file put in place whole by the state
/// helper, so neither a directory left open (by hand, or a restore from a
/// backup) nor a file or link already at that path decides who can read it. A `jar-tokens/` of
/// this user's found open to others is closed again ([`repair`]).
#[track_caller]
pub(super) fn save(place: &Place, socket: &Path, token: &[u8]) -> anyhow::Result<()> {
    save_noting(place, socket, token, &NOTES)
}

/// [`save`], a repair said in `notes`.
fn save_noting(place: &Place, socket: &Path, token: &[u8], notes: &NoteBook) -> anyhow::Result<()> {
    let path = path(place, socket).context("a socket without a name")?;
    close_tokens(&place.tokens, notes)?;
    crate::state::private::make_dir(&place.tokens)
        .with_context(|| format!("create {}", place.tokens.display()))?;
    not_anothers(place, socket)?;
    // Its owner first: a token is never this table's without saying so.
    let owner = owner_path_in(&place.tokens, socket).context("a socket without a name")?;
    if let Some(owners) = owner.parent() {
        crate::state::private::make_dir(owners)
            .with_context(|| format!("create {}", owners.display()))?;
    }
    let table = serde_json::to_vec(&crate::proc_group::table::here())?;
    crate::state::private::write(&owner, &table)
        .with_context(|| format!("write {}", owner.display()))?;
    crate::state::private::write(&path, token)
        .with_context(|| format!("write {}", path.display()))?;
    crate::handover_fault::wrote(crate::handover_fault::Wrote::Token);
    Ok(())
}

/// Close the tokens directory `dir`, when it is there and this user's, if it
/// was open to others ([`repair`]).
fn close_tokens(dir: &Path, notes: &NoteBook) -> anyhow::Result<()> {
    use rustix::fs::{Mode, OFlags};
    use rustix::io::Errno;
    let (Some(above), Some(name)) = (dir.parent(), dir.file_name()) else {
        anyhow::bail!("{} names no folder", dir.display());
    };
    // Under the state root, the folder above and the token are reached from
    // the handle spyc's start checked, so a link swapped in for the root
    // since leads nowhere.
    let at = crate::state::private::dir_fd(above, true)
        .with_context(|| format!("open {}", above.display()))?;
    match rustix::fs::openat(
        &at,
        name,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => repair(&fd, dir, notes),
        Err(Errno::NOENT | Errno::LOOP | Errno::NOTDIR) => Ok(()),
        Err(e) => Err(e).with_context(|| format!("open {}", dir.display())),
    }
}

/// Refused where [`save`] couldn't keep a token in `dir`, or who keeps it,
/// with the folder that takes nothing. Nothing is left there.
pub(super) fn takes_one(dir: &Path) -> Result<(), (PathBuf, anyhow::Error)> {
    close_tokens(dir, &NOTES).map_err(|e| (dir.to_path_buf(), e))?;
    for dir in [dir.to_path_buf(), owners_beside(dir)] {
        crate::state::private::takes_a_file(&dir).map_err(|e| (dir, e.into()))?;
    }
    Ok(())
}

/// Make the token for the jar at `socket` this table's, as a person who took
/// over the session that keeps it chose (#1848): its owner names this table.
/// Only a token the taken-over session's table `from` keeps, or one with no
/// owner recorded, is taken: one another table keeps, a third machine's of
/// the same name, stays with it. Nothing is written when there is no token.
/// What it took, which [`give_back`] gives back; `None` when it took nothing.
#[track_caller]
pub fn take_over(
    place: &Place,
    socket: &Path,
    from: &crate::proc_group::table::Table,
) -> anyhow::Result<Option<Taken>> {
    use crate::proc_group::table::{Table, Whereabouts, judge};
    let token = path(place, socket).context("a socket without a name")?;
    if crate::state::private::look(&token).is_err() {
        return Ok(None);
    }
    let owner = owner_path_in(&place.tokens, socket).context("a socket without a name")?;
    let before = if crate::state::private::look(&owner).is_ok() {
        let text = crate::state::private::read(&owner).ok();
        let kept = text
            .as_deref()
            .and_then(|text| serde_json::from_slice::<Table>(text).ok());
        if kept.is_none_or(|kept| judge(&kept, from) != Whereabouts::Here) {
            return Ok(None);
        }
        text
    } else {
        None
    };
    if let Some(owners) = owner.parent() {
        crate::state::private::make_dir(owners)
            .with_context(|| format!("create {}", owners.display()))?;
    }
    let table = serde_json::to_vec(&crate::proc_group::table::here())?;
    crate::state::private::write(&owner, &table)
        .with_context(|| format!("write {}", owner.display()))?;
    crate::handover_fault::wrote(crate::handover_fault::Wrote::Token);
    Ok(Some(Taken { owner, before }))
}

/// A token [`take_over`] took: its owner record, and what that said before.
#[derive(Debug)]
pub struct Taken {
    owner: PathBuf,
    before: Option<Vec<u8>>,
}

/// Give back a token [`take_over`] took, when the take over it was part of
/// failed: its owner record as it was, or none where there was none.
#[track_caller]
pub fn give_back(taken: Taken) -> anyhow::Result<()> {
    let Taken { owner, before } = taken;
    match before {
        Some(before) => crate::state::private::write(&owner, &before)
            .with_context(|| format!("write {}", owner.display()))?,
        None => match crate::state::private::remove(&owner) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(e).with_context(|| format!("remove {}", owner.display()));
            }
            _ => {}
        },
    }
    crate::handover_fault::wrote(crate::handover_fault::Wrote::Token);
    Ok(())
}

/// Give back each token in `taken`, the last taken first, when the take over
/// they were part of failed with `failed`: that error, saying how many
/// couldn't be given back.
pub fn give_back_all(failed: anyhow::Error, taken: Vec<Taken>) -> anyhow::Error {
    let kept = taken
        .into_iter()
        .rev()
        .filter_map(|token| give_back(token).err())
        .count();
    if kept == 0 {
        return failed;
    }
    failed.context(format!(
        "{kept} of the jar tokens it took weren't given back"
    ))
}

/// What the token file of the jar at `socket` held, and its owner record,
/// each byte for byte: what a start found there before it saved its own, for
/// [`put_back`].
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Found {
    token: Vec<u8>,
    owner: Option<Vec<u8>>,
}

/// The token kept for the jar at `socket`, read as [`load`] reads it but
/// untrimmed, with its owner record when it has one; `None` when there is no
/// token.
pub(super) fn found(place: &Place, socket: &Path) -> Option<Found> {
    let token = crate::state::private::read(&path(place, socket)?).ok()?;
    let owner = owner_path_in(&place.tokens, socket)
        .and_then(|owner| crate::state::private::read(&owner).ok());
    Some(Found { token, owner })
}

/// Put back what [`found`] read, as it was: the owner record, or none where
/// there was none, then the token, each through the raw write, so a token
/// comes back naming whoever it named. With nothing found, [`forget_token_in`]
/// the token there.
#[track_caller]
pub(super) fn put_back(place: &Place, socket: &Path, found: Option<&Found>) -> anyhow::Result<()> {
    let Some(Found {
        token,
        owner: before,
    }) = found
    else {
        // Never its start's mark, which may name what that start ran.
        forget_token_in(&place.tokens, socket);
        return Ok(());
    };
    let path = path(place, socket).context("a socket without a name")?;
    let owner = owner_path_in(&place.tokens, socket).context("a socket without a name")?;
    match before {
        Some(before) => crate::state::private::write(&owner, before)
            .with_context(|| format!("write {}", owner.display()))?,
        None => match crate::state::private::remove(&owner) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(e).with_context(|| format!("remove {}", owner.display()));
            }
            _ => {}
        },
    }
    crate::state::private::write(&path, token)
        .with_context(|| format!("write {}", path.display()))?;
    crate::handover_fault::wrote(crate::handover_fault::Wrote::Token);
    Ok(())
}

/// Undo a start's save of `own` for the jar at `socket`, its jar not up: put
/// back what [`found`] read before it. A save that failed halfway may have
/// changed the owner record alone. Another start's token kept there since, or
/// one forgotten since, is left as it is.
#[track_caller]
pub(super) fn give_back_start(
    place: &Place,
    socket: &Path,
    own: &[u8],
    before: Option<&Found>,
) -> anyhow::Result<()> {
    let now = found(place, socket);
    let ours_to_undo = match &now {
        Some(now) => {
            Some(now) != before
                && (now.token == own || before.is_some_and(|before| before.token == now.token))
        }
        None => before.is_none(),
    };
    if ours_to_undo {
        put_back(place, socket, before)?;
    }
    Ok(())
}

/// A `jar-tokens/` that is this user's own directory, not a link, but open
/// to others: set it back to `0700`, then remove what in it isn't this
/// user's regular file, which no token of spyc's is. All through one handle
/// on the directory, `fd`, opened without following a link, so nothing put
/// in the path's place meanwhile is changed; an entry goes with `unlinkat`, a
/// directory only when empty, and nothing below an entry is touched. Said
/// once for the directory: on stderr, the `:stderr` log, and as a flash
/// ([`take_notes`]). A directory that is another's, or a link, is left for
/// `place::private_dir` to refuse.
fn repair(fd: &rustix::fd::OwnedFd, dir: &Path, notes: &NoteBook) -> anyhow::Result<()> {
    use rustix::fs::{AtFlags, FileType, Mode};
    let st = rustix::fs::fstat(fd).with_context(|| format!("look at {}", dir.display()))?;
    let uid = rustix::process::getuid().as_raw();
    let mode = Mode::from_raw_mode(st.st_mode);
    if FileType::from_raw_mode(st.st_mode) != FileType::Directory
        || st.st_uid != uid
        || !mode.intersects(Mode::RWXG | Mode::RWXO)
    {
        return Ok(());
    }
    rustix::fs::fchmod(fd, Mode::RWXU).with_context(|| format!("close {}", dir.display()))?;
    let (mut removed, mut left) = (0usize, 0usize);
    let entries =
        rustix::fs::Dir::read_from(fd).with_context(|| format!("read {}", dir.display()))?;
    for entry in entries {
        let entry = entry.with_context(|| format!("read {}", dir.display()))?;
        let name = entry.file_name();
        if name == c"." || name == c".." {
            continue;
        }
        let Ok(st) = rustix::fs::statat(fd, name, AtFlags::SYMLINK_NOFOLLOW) else {
            continue;
        };
        let kind = FileType::from_raw_mode(st.st_mode);
        if kind == FileType::RegularFile && st.st_uid == uid {
            continue;
        }
        let flags = if kind == FileType::Directory {
            AtFlags::REMOVEDIR
        } else {
            AtFlags::empty()
        };
        if rustix::fs::unlinkat(fd, name, flags).is_ok() {
            removed += 1;
        } else {
            left += 1;
        }
    }
    let entries = |n: usize| if n == 1 { "entry" } else { "entries" };
    let kept = if left == 0 {
        String::new()
    } else {
        format!(", {left} {} it couldn't remove left", entries(left))
    };
    note(
        notes,
        dir,
        format!(
            "{} was open to others (mode {:o}): set back to 0700, {removed} {} other than \
             this user's token files removed{kept}",
            dir.display(),
            mode.bits(),
            entries(removed),
        ),
    );
    Ok(())
}

/// What repairs said, for the loop to flash, and the directories already
/// said, so each is said once.
struct Notes {
    said: Vec<String>,
    dirs: Vec<PathBuf>,
}

type NoteBook = std::sync::Mutex<Notes>;

/// The process's notes, which the loop takes ([`take_notes`]).
static NOTES: NoteBook = NoteBook::new(Notes {
    said: Vec::new(),
    dirs: Vec::new(),
});

fn note(notes: &NoteBook, dir: &Path, text: String) {
    let mut notes = notes
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if notes.dirs.iter().any(|d| d == dir) {
        return;
    }
    crate::stderr_capture::say(format_args!("spyc: {text}"));
    notes.dirs.push(dir.to_path_buf());
    notes.said.push(text);
}

/// What repairs said since the last take, to flash.
pub fn take_notes() -> Vec<String> {
    std::mem::take(
        &mut NOTES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .said,
    )
}

/// Whether this spyc has the token of the jar at `socket`, kept in `place`
/// (this user's when `None`): without it, it can neither take the jar back
/// nor end its program.
pub fn known(place: Option<&Place>, socket: &Path) -> bool {
    match place {
        Some(place) => load(place, socket).is_some(),
        None => super::place::tokens_dir().is_ok_and(|dir| load_in(&dir, socket).is_some()),
    }
}

/// The token saved for the jar at `socket`.
pub(super) fn load(place: &Place, socket: &Path) -> Option<Vec<u8>> {
    load_in(&place.tokens, socket)
}

/// [`load`], from the tokens directory `dir`: only from this user's own
/// regular file, never through a link, read by the state helper
/// ([`crate::state::private::read`]): opened without waiting, checked on the
/// open handle, and under the state root reached from the handle spyc's
/// start checked, so a link swapped in for the root since reads nothing of
/// anyone's.
pub(super) fn load_in(dir: &Path, socket: &Path) -> Option<Vec<u8>> {
    read_own(&path_in(dir, socket)?)
}

/// What this user's own regular file at `path` holds, trimmed, read as
/// [`load_in`] reads a token: by the state helper, never through a link.
pub(super) fn read_own(path: &Path) -> Option<Vec<u8>> {
    let text = crate::state::private::read(path).ok()?;
    Some(text.trim_ascii().to_vec())
}

/// Forget the token for the jar at `socket`, and its owner, unless a spyc
/// on another process table keeps it (#1848): whether it wasn't kept.
#[track_caller]
pub(super) fn forget(place: &Place, socket: &Path) -> bool {
    forget_in(&place.tokens, socket)
}

/// [`forget`], from the tokens directory `dir`, through its handle: under
/// the state root, the one walked down from the root spyc's start checked.
#[track_caller]
pub(super) fn forget_in(dir: &Path, socket: &Path) -> bool {
    let forgotten = forget_token_in(dir, socket);
    if forgotten {
        super::start_mark::forget_in(dir, socket);
    }
    forgotten
}

/// [`forget_in`], the jar's start mark left as it is.
#[track_caller]
pub(super) fn forget_token_in(dir: &Path, socket: &Path) -> bool {
    if kept_by_another(dir, socket).is_some() {
        return false;
    }
    if let Some(p) = path_in(dir, socket) {
        let _ = crate::state::private::remove(&p);
        if let Some(owner) = owner_path_in(dir, socket) {
            let _ = crate::state::private::remove(&owner);
        }
        crate::handover_fault::wrote(crate::handover_fault::Wrote::TokenForgotten);
    }
    true
}

#[cfg(test)]
mod tests {
    use crate::fork_lock::Fork;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use super::super::place::{HOLD, Place};

    fn place_in(dir: &Path) -> Place {
        Place {
            binary: PathBuf::from("/nonexistent"),
            dirs: vec![dir.join("jars")],
            tokens: dir.join("jar-tokens"),
            hold: HOLD,
            repaint_hold: Duration::from_secs(2),
        }
    }

    fn mode(path: &Path) -> u32 {
        std::fs::symlink_metadata(path)
            .unwrap()
            .permissions()
            .mode()
            & 0o777
    }

    /// The state root swapped for a link after spyc's start checked it: a
    /// token saved after that goes into the directory spyc checked, never
    /// through the link.
    #[test]
    fn a_token_goes_into_the_checked_state_root_not_through_a_link() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("spyc");
        let victim = tmp.path().join("victim");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&victim).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        crate::state::private::settle_root_at(&root).unwrap();
        let checked = tmp.path().join("spyc.checked");
        std::fs::rename(&root, &checked).unwrap();
        std::os::unix::fs::symlink(&victim, &root).unwrap();
        let place = place_in(&root);
        let saved = crate::state::with_state_root(&root, || {
            super::save(&place, &place.sockets().join("a1.sock"), b"secret")
        });
        let wrote: Vec<_> = std::fs::read_dir(&victim)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert!(
            wrote.is_empty(),
            "the token went through the link: {wrote:?} ({saved:?})"
        );
        assert_eq!(
            std::fs::read(checked.join("jar-tokens").join("a1")).unwrap(),
            b"secret",
            "premise: the token was saved where spyc checked"
        );
    }

    /// The state root swapped for a link after spyc's start checked it, to a
    /// folder of the user's with a `jar-tokens/` in it: a token is neither
    /// read nor forgotten through the link, and the one saved in the root
    /// spyc checked is.
    #[test]
    fn a_token_is_read_and_forgotten_in_the_checked_state_root_not_through_a_link() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("spyc");
        let mine = tmp.path().join("mine");
        std::fs::create_dir(&root).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::create_dir_all(mine.join("jar-tokens")).unwrap();
        std::fs::write(mine.join("jar-tokens").join("a1"), "not spyc's").unwrap();
        crate::state::private::settle_root_at(&root).unwrap();
        let place = place_in(&root);
        let socket = place.sockets().join("a1.sock");
        crate::state::with_state_root(&root, || super::save(&place, &socket, b"secret")).unwrap();
        let checked = tmp.path().join("spyc.checked");
        std::fs::rename(&root, &checked).unwrap();
        std::os::unix::fs::symlink(&mine, &root).unwrap();
        let loaded = crate::state::with_state_root(&root, || super::load(&place, &socket));
        assert_eq!(
            loaded.as_deref(),
            Some(&b"secret"[..]),
            "the token wasn't read from the state root spyc checked"
        );
        crate::state::with_state_root(&root, || super::forget(&place, &socket));
        assert_eq!(
            std::fs::read_to_string(mine.join("jar-tokens").join("a1")).unwrap(),
            "not spyc's",
            "a file was forgotten through the link"
        );
        assert!(
            !checked.join("jar-tokens").join("a1").exists(),
            "the token in the state root spyc checked wasn't forgotten"
        );
    }

    /// A `jar-tokens/` of this user's that others can read, made by hand or
    /// put back from a backup, is closed again: `0700`, this user's tokens in
    /// it kept, and the new token written.
    #[test]
    fn an_open_tokens_directory_is_closed_again() {
        let tmp = tempfile::tempdir().unwrap();
        let place = place_in(tmp.path());
        let socket = place.sockets().join("a1.sock");
        let earlier = place.sockets().join("a0.sock");
        super::save(&place, &earlier, b"earlier").unwrap();
        std::fs::set_permissions(&place.tokens, std::fs::Permissions::from_mode(0o755)).unwrap();
        super::save(&place, &socket, b"secret").unwrap();
        assert_eq!(mode(&place.tokens), 0o700);
        assert_eq!(
            super::load(&place, &socket).as_deref(),
            Some(&b"secret"[..])
        );
        assert_eq!(
            super::load(&place, &earlier).as_deref(),
            Some(&b"earlier"[..])
        );
    }

    /// In a `jar-tokens/` found open to others, what isn't this user's token
    /// file (a link, a directory) is removed, and what it pointed at is left.
    #[test]
    fn what_was_planted_in_an_open_tokens_directory_goes() {
        let tmp = tempfile::tempdir().unwrap();
        let place = place_in(tmp.path());
        std::fs::create_dir(&place.tokens).unwrap();
        let elsewhere = tmp.path().join("elsewhere");
        std::fs::write(&elsewhere, "a token of someone's choosing").unwrap();
        std::os::unix::fs::symlink(&elsewhere, place.tokens.join("b1")).unwrap();
        std::fs::create_dir(place.tokens.join("c1")).unwrap();
        std::fs::set_permissions(&place.tokens, std::fs::Permissions::from_mode(0o757)).unwrap();
        super::save(&place, &place.sockets().join("a1.sock"), b"secret").unwrap();
        let mut left: Vec<String> = std::fs::read_dir(&place.tokens)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(left, ["a1"]);
        assert_eq!(
            std::fs::read_to_string(&elsewhere).unwrap(),
            "a token of someone's choosing"
        );
    }

    /// A directory planted in a `jar-tokens/` found open to others is removed
    /// only when empty: what is in one is left, never removed with it.
    #[test]
    fn a_repair_leaves_what_is_in_a_planted_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let place = place_in(tmp.path());
        std::fs::create_dir(&place.tokens).unwrap();
        let planted = place.tokens.join("c1");
        std::fs::create_dir(&planted).unwrap();
        std::fs::write(planted.join("kept"), "not spyc's to remove").unwrap();
        std::fs::set_permissions(&place.tokens, std::fs::Permissions::from_mode(0o757)).unwrap();
        super::save(&place, &place.sockets().join("a1.sock"), b"secret").unwrap();
        assert_eq!(mode(&place.tokens), 0o700);
        assert_eq!(
            std::fs::read_to_string(planted.join("kept")).unwrap(),
            "not spyc's to remove"
        );
        assert_eq!(
            super::load(&place, &place.sockets().join("a1.sock")).as_deref(),
            Some(&b"secret"[..])
        );
    }

    /// A repair is said once for its directory, to flash. The notes are
    /// this test's own, so no other test's take or repair reaches them.
    #[test]
    fn a_repair_is_said_once() {
        let tmp = tempfile::tempdir().unwrap();
        let place = place_in(tmp.path());
        let notes = super::NoteBook::new(super::Notes {
            said: Vec::new(),
            dirs: Vec::new(),
        });
        for n in 0..2 {
            std::fs::create_dir_all(&place.tokens).unwrap();
            std::fs::set_permissions(&place.tokens, std::fs::Permissions::from_mode(0o755))
                .unwrap();
            let socket = place.sockets().join(format!("a{n}.sock"));
            super::save_noting(&place, &socket, b"t", &notes).unwrap();
        }
        let said = &notes.lock().unwrap().said;
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(
            said[0].contains(&place.tokens.display().to_string()),
            "{said:?}"
        );
    }

    /// A token a spyc on another process table keeps here (a home shared with
    /// another machine, #1848) is that spyc's: a save here under its name is
    /// refused, a forget leaves it, and it stays as that spyc wrote it.
    #[test]
    fn a_token_kept_on_another_process_table_is_neither_replaced_nor_forgotten() {
        let tmp = tempfile::tempdir().unwrap();
        let place = place_in(tmp.path());
        let socket = place.sockets().join("SAME_NAME.sock");
        let token =
            crate::state::sessions::elsewhere::token(&place.tokens, &socket, b"the other spyc's");
        assert!(
            super::save(&place, &socket, b"this spyc's").is_err(),
            "a save replaced another table's token"
        );
        super::forget(&place, &socket);
        assert_eq!(
            std::fs::read(&token).expect("the token is kept"),
            b"the other spyc's",
            "the other spyc's token was replaced or forgotten"
        );
    }

    /// A token is read only from this user's own regular file: a link at a
    /// token's path, put there before any repair, gives no token.
    #[test]
    fn a_link_at_a_tokens_path_gives_no_token() {
        let tmp = tempfile::tempdir().unwrap();
        let place = place_in(tmp.path());
        std::fs::create_dir(&place.tokens).unwrap();
        let elsewhere = tmp.path().join("elsewhere");
        std::fs::write(&elsewhere, "forged").unwrap();
        std::os::unix::fs::symlink(&elsewhere, place.tokens.join("a1")).unwrap();
        assert_eq!(super::load(&place, &place.sockets().join("a1.sock")), None);
    }

    /// A FIFO at a token's path gives no token, and taking it waits for no
    /// writer: the read opens without waiting and checks what it opened.
    #[test]
    fn a_fifo_at_a_tokens_path_gives_no_token() {
        let tmp = tempfile::tempdir().unwrap();
        let place = place_in(tmp.path());
        std::fs::create_dir(&place.tokens).unwrap();
        let made = std::process::Command::new("mkfifo")
            .arg(place.tokens.join("a1"))
            .fork_status()
            .unwrap();
        assert!(made.success());
        assert_eq!(super::load(&place, &place.sockets().join("a1.sock")), None);
    }

    /// A token file left open to others keeps none of its mode: the token
    /// replaces it, `0600`.
    #[test]
    fn a_token_replaces_an_open_file_owner_only() {
        let tmp = tempfile::tempdir().unwrap();
        let place = place_in(tmp.path());
        let socket = place.sockets().join("a1.sock");
        super::save(&place, &socket, b"first").unwrap();
        let file = place.tokens.join("a1");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        super::save(&place, &socket, b"second").unwrap();
        assert_eq!(mode(&file), 0o600, "an open token file kept its mode");
        assert_eq!(
            super::load(&place, &socket).as_deref(),
            Some(&b"second"[..])
        );
    }

    /// A link at a token's path, hard or symbolic, carries the token to no
    /// other file: the token replaces the link.
    #[test]
    fn a_token_is_never_written_through_a_link() {
        let tmp = tempfile::tempdir().unwrap();
        let place = place_in(tmp.path());
        let socket = place.sockets().join("a1.sock");
        super::save(&place, &socket, b"first").unwrap();
        let file = place.tokens.join("a1");
        let other = tmp.path().join("other");
        for (how, link) in [
            (
                "hard",
                (|from: &Path, to: &Path| std::fs::hard_link(from, to))
                    as fn(&Path, &Path) -> std::io::Result<()>,
            ),
            ("symbolic", |from: &Path, to: &Path| {
                std::os::unix::fs::symlink(from, to)
            }),
        ] {
            std::fs::write(&other, "untouched").unwrap();
            std::fs::remove_file(&file).unwrap();
            link(&other, &file).unwrap();
            super::save(&place, &socket, b"second").unwrap();
            assert_eq!(
                std::fs::read_to_string(&other).unwrap(),
                "untouched",
                "the token went through a {how} link"
            );
            assert_eq!(mode(&file), 0o600, "{how}");
            assert_eq!(
                super::load(&place, &socket).as_deref(),
                Some(&b"second"[..])
            );
            std::fs::remove_file(&other).unwrap();
        }
    }
}
