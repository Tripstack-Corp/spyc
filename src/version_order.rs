//! Which of two spyc versions is the older one: what is asked before an older
//! build takes a session or a tab's jar over from a newer one (#1439, the
//! owner's ruling), and nothing else. A build whose version can't be read is
//! never called older, and the same version from other sources isn't either.
//!
//! The order is semver's, so `3.0.0-CURRENT` comes before `3.0.0-rc.1`, and
//! that before `3.0.0`.

pub use semver::Version;

/// How many hex digits of its SHA-256 end a store entry's name
/// (`pane::jar::store`).
const HASH_LEN: usize = 12;

/// This spyc's version.
pub fn ours() -> Option<Version> {
    env!("CARGO_PKG_VERSION").parse().ok()
}

/// The version `spyc --version` printed, the word after `spyc`.
pub fn printed(said: &str) -> Option<Version> {
    let mut words = said.split_whitespace().skip_while(|word| *word != "spyc");
    words.nth(1)?.parse().ok()
}

/// The version in `build`, a store entry's name: `<version>-<hash>`.
pub fn of_build(build: &str) -> Option<Version> {
    let (version, hash) = build.rsplit_once('-')?;
    let hashed = hash.len() == HASH_LEN && hash.bytes().all(|b| b.is_ascii_hexdigit());
    hashed.then(|| version.parse().ok())?
}

/// Whether `this` is an older version than `than`.
pub fn older(this: &Version, than: &Version) -> bool {
    this.cmp_precedence(than).is_lt()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_order_as_releases_come() {
        let v = |s: &str| s.parse::<Version>().unwrap();
        let order = [
            "2.4.0",
            "2.10.0",
            "3.0.0-CURRENT",
            "3.0.0-rc.1",
            "3.0.0-rc.10",
            "3.0.0",
        ];
        for (at, this) in order.iter().enumerate() {
            for (other, than) in order.iter().enumerate() {
                assert_eq!(older(&v(this), &v(than)), at < other, "{this} and {than}");
            }
        }
        assert!(ours().is_some(), "spyc's own version is one");
    }

    #[test]
    fn a_version_is_read_from_what_spyc_prints_and_from_an_entrys_name() {
        let printed = |said| printed(said).map(|v| v.to_string());
        for (said, version) in [
            ("spyc 3.0.0-rc.1 (0123abc)\n", Some("3.0.0-rc.1")),
            ("\u{1f336}\u{fe0f} spyc 2.4.0\n", Some("2.4.0")),
            ("spyc", None),
            ("spyc next\n", None),
            ("vim 9.1.0\n", None),
            ("", None),
        ] {
            assert_eq!(printed(said).as_deref(), version, "{said:?}");
        }
        let named = |build| of_build(build).map(|v| v.to_string());
        for (build, version) in [
            ("3.0.0-rc.1-0123456789ab", Some("3.0.0-rc.1")),
            ("2.4.0-0123456789ab", Some("2.4.0")),
            ("2.4.0-0123456789", None),
            ("spyc-jar.1f.0123456789ab", None),
            ("", None),
        ] {
            assert_eq!(named(build).as_deref(), version, "{build:?}");
        }
    }
}
