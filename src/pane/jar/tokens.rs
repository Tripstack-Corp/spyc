//! A jar's token (R26): 32 random bytes as hex, handed to the jar on its
//! standard input and kept `0600` under spyc's state, by the socket's name, so
//! a spyc after a crash can take its jars back. Never in an argument or the
//! environment, where any process of the user's can read it.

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

/// Keep `token` for the jar at `socket`: only in a `jar-tokens/` that is
/// this user's alone, as a new `0600` file put in place whole, so neither a
/// directory left open (by hand, or a restore from a backup) nor a file or
/// link already at that path decides who can read it.
#[track_caller]
pub(super) fn save(place: &Place, socket: &Path, token: &[u8]) -> anyhow::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    let path = path(place, socket).context("a socket without a name")?;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&place.tokens)
        .with_context(|| format!("create {}", place.tokens.display()))?;
    super::place::private_dir(&place.tokens)?;
    crate::fs::write_atomic_with_permissions(&path, token, std::fs::Permissions::from_mode(0o600))
        .with_context(|| format!("write {}", path.display()))?;
    crate::handover_fault::wrote(crate::handover_fault::Wrote::Token);
    Ok(())
}

/// The token saved for the jar at `socket`.
pub(super) fn load(place: &Place, socket: &Path) -> Option<Vec<u8>> {
    load_in(&place.tokens, socket)
}

/// [`load`], from the tokens directory `dir`.
pub(super) fn load_in(dir: &Path, socket: &Path) -> Option<Vec<u8>> {
    spyc_jar::client::read_token_file(&path_in(dir, socket)?).ok()
}

#[track_caller]
pub(super) fn forget(place: &Place, socket: &Path) {
    forget_in(&place.tokens, socket);
}

/// [`forget`], from the tokens directory `dir`.
#[track_caller]
pub(super) fn forget_in(dir: &Path, socket: &Path) {
    if let Some(p) = path_in(dir, socket) {
        let _ = std::fs::remove_file(p);
        crate::handover_fault::wrote(crate::handover_fault::Wrote::TokenForgotten);
    }
}

#[cfg(test)]
mod tests {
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

    /// A `jar-tokens/` of this user's that others can read, made by hand or
    /// put back from a backup, is closed again: `0700`, this user's tokens in
    /// it kept, and the new token written.
    #[test]
    #[ignore = "red until E8 (#1446), fix/token-dir-private-1446"]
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
    #[ignore = "red until E8 (#1446), fix/token-dir-private-1446"]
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

    /// A token is read only from this user's own regular file: a link at a
    /// token's path, put there before any repair, gives no token.
    #[test]
    #[ignore = "red until E8 (#1446), fix/token-dir-private-1446"]
    fn a_link_at_a_tokens_path_gives_no_token() {
        let tmp = tempfile::tempdir().unwrap();
        let place = place_in(tmp.path());
        std::fs::create_dir(&place.tokens).unwrap();
        let elsewhere = tmp.path().join("elsewhere");
        std::fs::write(&elsewhere, "forged").unwrap();
        std::os::unix::fs::symlink(&elsewhere, place.tokens.join("a1")).unwrap();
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
