//! `spyc attach`'s question about a session whose spyc runs from a file
//! replaced since: this spyc, installed there now. Older than the session's,
//! it is called older, and the answer when none is given is no (#1439, the
//! owner's ruling); of the same version, a newer one, or one the session's
//! spyc doesn't say, it is an upgrade, and the answer is yes.

use std::io::{BufRead, Write};
use std::path::PathBuf;

use crate::version_order::{self, Version};

/// This spyc, offered to a session.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Offer {
    /// The session's spyc.
    pub pid: u32,
    /// Where this spyc is installed.
    at: PathBuf,
    /// The session's version and this spyc's, when this one is older.
    back: Option<(Version, Version)>,
}

impl Offer {
    /// This spyc, installed at `at`, for the session's spyc `pid`, which
    /// says it is `runs`.
    pub(super) fn of(pid: u32, at: PathBuf, runs: Option<Version>) -> Self {
        Self::by(pid, at, runs, version_order::ours())
    }

    fn by(pid: u32, at: PathBuf, runs: Option<Version>, ours: Option<Version>) -> Self {
        let back = runs
            .zip(ours)
            .filter(|(runs, ours)| version_order::older(ours, runs));
        Self { pid, at, back }
    }

    /// Ask about the session `name`: whether to have it run this spyc.
    pub(super) fn taken(
        &self,
        name: &str,
        input: &mut impl BufRead,
        output: &mut impl Write,
    ) -> anyhow::Result<bool> {
        let at = self.at.display();
        let Some((runs, ours)) = &self.back else {
            return super::agrees(
                &format!(
                    "spyc: {name} runs a spyc older than the one installed at {at}. Upgrade it? [Y/n] "
                ),
                input,
                output,
            );
        };
        write!(
            output,
            "spyc: {name} runs spyc {}, and the one installed at {at} is older ({ours}). Move it to the older one? [y/N] ",
            spyc_jar::clean::shown_name(&runs.to_string()),
        )?;
        output.flush()?;
        let mut line = String::new();
        input.read_line(&mut line)?;
        Ok(matches!(
            line.trim().to_ascii_lowercase().as_str(),
            "y" | "yes"
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(runs: Option<&str>, answer: &str) -> (bool, String) {
        let v = |s: &str| s.parse::<Version>().unwrap();
        let offer = Offer::by(1, "/bin/spyc".into(), runs.map(v), Some(v("3.0.0")));
        let mut said = Vec::new();
        let taken = offer
            .taken("ANISE", &mut answer.as_bytes(), &mut said)
            .unwrap();
        (taken, String::from_utf8(said).unwrap())
    }

    /// #1439, the owner's ruling: an older install is called older, and only a
    /// `y` or a `yes` moves the session to it.
    #[test]
    fn an_older_install_is_called_older_and_no_is_the_default() {
        for (answer, moves) in [
            ("\n", false),
            ("", false),
            ("n\n", false),
            ("yikes\n", false),
            ("y\n", true),
            ("Yes\n", true),
        ] {
            let (taken, said) = asked(Some("3.1.0"), answer);
            assert_eq!(taken, moves, "{answer:?}");
            assert!(
                said.contains("runs spyc 3.1.0") && said.contains("is older (3.0.0)"),
                "{said}"
            );
            assert!(said.ends_with("[y/N] "), "{said}");
        }
    }

    /// The same version from other sources, an older session, and a session's
    /// spyc that doesn't say its version are offered the upgrade.
    #[test]
    fn any_other_install_is_an_upgrade_and_yes_is_the_default() {
        for runs in [Some("3.0.0"), Some("3.0.0-rc.1"), None] {
            for (answer, taken) in [("\n", true), ("n\n", false)] {
                let (took, said) = asked(runs, answer);
                assert_eq!(took, taken, "{runs:?} {answer:?}");
                assert!(said.ends_with("Upgrade it? [Y/n] "), "{said}");
            }
        }
    }
}
