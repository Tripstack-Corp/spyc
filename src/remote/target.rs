//! The targets spyc ships for, as a far side's `uname -sm` names them.
//!
//! A remote host gets the build of its own target, and one of no shipped
//! target gets none. Linux takes the static (musl) build, which runs on any
//! Linux of its architecture; a spyc built for glibc, as CI's test host is,
//! counts as its architecture's Linux target for a far side of its own.

use std::fmt;

/// A target spyc ships a build for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Target {
    /// `Linux x86_64`: `x86_64-unknown-linux-musl`.
    LinuxX86_64,
    /// `Linux aarch64` (or `arm64`): `aarch64-unknown-linux-musl`.
    LinuxAarch64,
    /// `Darwin arm64`: `aarch64-apple-darwin`.
    MacosAarch64,
}

impl Target {
    /// Every shipped target.
    pub const ALL: [Self; 3] = [Self::LinuxX86_64, Self::LinuxAarch64, Self::MacosAarch64];

    /// The target `uname -sm` names, as the far side printed it; `None`
    /// for one spyc ships no build for.
    pub fn from_uname(said: &str) -> Option<Self> {
        let mut words = said.split_whitespace();
        let (system, machine) = (words.next()?, words.next()?);
        if words.next().is_some() {
            return None;
        }
        match (system, machine) {
            ("Linux", "x86_64" | "amd64") => Some(Self::LinuxX86_64),
            ("Linux", "aarch64" | "arm64") => Some(Self::LinuxAarch64),
            ("Darwin", "arm64" | "aarch64") => Some(Self::MacosAarch64),
            _ => None,
        }
    }

    /// The target this spyc was built for, when it is a shipped one.
    pub const fn own() -> Option<Self> {
        if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            Some(Self::LinuxX86_64)
        } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
            Some(Self::LinuxAarch64)
        } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            Some(Self::MacosAarch64)
        } else {
            None
        }
    }

    /// The Rust target triple of the shipped build.
    pub const fn triple(self) -> &'static str {
        match self {
            Self::LinuxX86_64 => "x86_64-unknown-linux-musl",
            Self::LinuxAarch64 => "aarch64-unknown-linux-musl",
            Self::MacosAarch64 => "aarch64-apple-darwin",
        }
    }
}

impl fmt::Display for Target {
    /// The name a release archive gives the target: `linux-x86_64`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::LinuxX86_64 => "linux-x86_64",
            Self::LinuxAarch64 => "linux-aarch64",
            Self::MacosAarch64 => "macos-aarch64",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::Target;

    /// Each shipped target is read from what its `uname -sm` prints, with
    /// the line's end and spacing as a shell leaves them.
    #[test]
    fn uname_names_the_shipped_targets() {
        assert_eq!(
            Target::from_uname("Linux x86_64\n"),
            Some(Target::LinuxX86_64)
        );
        assert_eq!(
            Target::from_uname("Linux aarch64"),
            Some(Target::LinuxAarch64)
        );
        assert_eq!(
            Target::from_uname("Linux arm64"),
            Some(Target::LinuxAarch64)
        );
        assert_eq!(
            Target::from_uname("Darwin  arm64"),
            Some(Target::MacosAarch64)
        );
    }

    /// A target spyc ships no build for is none: Intel macOS, 32-bit ARM,
    /// RISC-V, another system, and a line that isn't `uname -sm`'s.
    #[test]
    fn uname_of_no_shipped_target_is_none() {
        for said in [
            "Darwin x86_64",
            "Linux armv7l",
            "Linux riscv64",
            "FreeBSD amd64",
            "",
            "Linux",
            "Linux x86_64 extra",
        ] {
            assert_eq!(Target::from_uname(said), None, "{said:?}");
        }
    }

    /// The build's own target is the one its OS and architecture name, and
    /// its triple names that architecture.
    #[test]
    fn own_target_follows_the_build() {
        let own = Target::own();
        match (std::env::consts::OS, std::env::consts::ARCH) {
            ("linux", "x86_64") => assert_eq!(own, Some(Target::LinuxX86_64)),
            ("linux", "aarch64") => assert_eq!(own, Some(Target::LinuxAarch64)),
            ("macos", "aarch64") => assert_eq!(own, Some(Target::MacosAarch64)),
            _ => assert_eq!(own, None),
        }
        if let Some(own) = own {
            assert!(own.triple().starts_with(std::env::consts::ARCH));
        }
    }
}
