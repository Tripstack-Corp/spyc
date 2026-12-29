//! Putting an image on a remote host (#2182), through the host's connection, for
//! an agent there to read.
//!
//! It goes to a fixed script on its standard input, after a mark as the paths of
//! a question do ([`super::files`]), so a start-up file there that reads some of
//! that input is found out and never leaves an image short. The script makes the
//! tab's directory in the one that goes with the connection
//! (`super::tools_dir`), `0700`, and in it one new file, `0600`, which it takes
//! away unless every byte came. So a link that drops, a full disk and an image
//! given up leave none, and nobody but the user there can read, guess or swap
//! one. A link that goes in silence is seen there only when `sshd` gives it up,
//! and until then what had come stays.
//!
//! It blocks, so it runs on a worker.

use std::fmt::Write as _;
use std::sync::Weak;

use anyhow::{Context as _, Result, anyhow, bail};

use super::Link;
use super::bootstrap::{CHECK_DIR, word};
use super::files::{Ended, Limits, SPARE, UNASKED, new_mark, run};
use super::ssh::{answer, last_line};

/// The largest image sent.
pub const MOST: usize = 20 * 1024 * 1024;

/// The most the far side may say.
const SAID_MOST: u64 = 64 * 1024;
/// What the script says of an image it has whole.
const KEPT: &str = "spyc-image-kept";
/// And of one that isn't.
const SHORT: &str = "spyc-image-short";

/// Where an image goes on its host, each a whole path there.
#[derive(Debug, Clone, Copy)]
pub struct Spot<'a> {
    /// The directory that goes with the connection.
    pub kept: &'a str,
    /// The tab's own in it, made when it isn't there.
    pub dir: &'a str,
    /// The image's file in that, which no other image has had.
    pub file: &'a str,
    /// The images there that go once this one has come whole.
    pub old: &'a [String],
}

/// The script that puts the `size` bytes after `mark` at `spot`. A trapped signal
/// exits, as only bash runs an `EXIT` trap for one that ends the shell.
///
/// It holds no single quote, backslash, `!` or line end, as the far user's own
/// shell reads it first.
fn script(spot: Spot, size: usize, mark: &str) -> String {
    let Spot {
        kept,
        dir,
        file,
        old,
    } = spot;
    let mut goes = String::new();
    for file in old {
        let _ = write!(goes, "rm -f \"{file}\"; ");
    }
    format!(
        "u=$(id -u) || exit 3; x=; {CHECK_DIR}; umask 077; \
         p=; until [ \"$p\" = {mark} ]; do \
         IFS= read -r p || {{ echo {UNASKED}; exit 0; }}; done; \
         d=\"{dir}\"; f=\"{file}\"; \
         test -d \"{kept}\" || {{ echo \"its directory there has gone\"; exit 7; }}; \
         ck \"{kept}\"; mkdir \"$d\" 2>/dev/null; ck \"$d\"; \
         test -d \"$d\" || {{ echo \"$d can not be made\"; exit 7; }}; \
         test -z \"$x\" || {{ echo \"others can write $d\"; exit 7; }}; \
         k=; gone() {{ test -n \"$k\" || rm -f \"$f\"; }}; \
         trap gone EXIT; trap \"exit 1\" HUP INT TERM PIPE; \
         set -C; head -c {size} > \"$f\" || exit 6; set -- $(wc -c < \"$f\"); \
         test \"$1\" -eq {size} || {{ echo {SHORT}; exit 6; }}; \
         {goes}echo {KEPT} && k=1"
    )
}

/// The script's input: `image` after `mark`.
fn input(image: &[u8], mark: &str) -> Vec<u8> {
    let mut input = Vec::with_capacity(SPARE + mark.len() + 1 + image.len());
    input.resize(SPARE, b'\n');
    input.extend_from_slice(mark.as_bytes());
    input.push(b'\n');
    input.extend_from_slice(image);
    input
}

/// Put `image` at `spot` on the host `link` reaches.
///
/// It ends once `wanted` has nobody holding it, or the link has gone, and by no
/// clock: a slow link takes as long as it takes. The error says why there is no
/// image there: the outermost with no path and no word of the host's, which are
/// in what it wraps.
pub fn put(link: &Link, spot: Spot, image: &[u8], wanted: &Weak<()>) -> Result<()> {
    let old = spot.old.iter().map(String::as_str);
    for path in [spot.kept, spot.dir, spot.file].into_iter().chain(old) {
        word(path)
            .map_err(|e| anyhow!("{e}"))
            .context("its path there can't be used")?;
    }
    let mark = new_mark();
    let script = script(spot, image.len(), &mark);
    let limits = Limits {
        most: SAID_MOST,
        wait: None,
    };
    let ran = match run(link, &script, &input(image, &mark), limits, wanted) {
        Ok(ran) => ran,
        Err(ended) => {
            let why = match ended {
                Ended::NotWanted => anyhow!("given up"),
                Ended::Lost => anyhow!(
                    "the link was lost on the way, or the host allows it no more sessions now. \
                     Press the key again once the tab is back"
                ),
                Ended::TooMuch | Ended::TooLong => anyhow!("the host gave no answer spyc can use"),
                Ended::Failed(why) => return Err(why.context("ssh couldn't be run for it")),
            };
            // The script may have had it whole, its answer unread.
            remove(link, spot.file);
            return Err(why);
        }
    };
    let out = String::from_utf8_lossy(&ran.out);
    let said = last_line(answer(&out));
    if ran.code == Some(0) && said == KEPT {
        return Ok(());
    }
    if said == UNASKED {
        bail!("a start-up file there (`.zshenv` or `.bashrc`) reads the input meant for spyc");
    }
    let error = last_line(&String::from_utf8_lossy(&ran.err));
    if said == SHORT && error.is_empty() {
        bail!("it didn't come whole, so it was taken away there");
    }
    let why = if error.is_empty() || ran.code == Some(7) {
        said
    } else {
        error
    };
    let why = spyc_jar::clean::shown(&why, spyc_jar::client::SHOWN_AT_MOST);
    Err(anyhow!("{why}").context("the host couldn't keep it"))
}

/// Take `path`, a file or a directory of images there, away, if the link is
/// still up: with the link it goes by itself.
pub fn remove(link: &Link, path: &str) {
    if word(path).is_ok() {
        let _ = link.run_script(&format!("rm -rf \"{path}\""), b"", "removing an image");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    const MARK: &str = "spyc-asks-1-2";

    fn spot<'a>(kept: &'a str, dir: &'a str, file: &'a str) -> Spot<'a> {
        Spot {
            kept,
            dir,
            file,
            old: &[],
        }
    }

    /// The far user's own shell reads the script inside single quotes first.
    #[test]
    fn the_script_holds_nothing_a_login_shell_would_read() {
        let old = ["/r/m1/t/g.png".to_string(), "/r/m1/t/h.png".to_string()];
        let spot = Spot {
            old: &old,
            ..spot("/r/m1", "/r/m1/t", "/r/m1/t/i.png")
        };
        let script = script(spot, 7, MARK);
        for c in ['\'', '\\', '!', '\n'] {
            assert!(!script.contains(c), "{c:?} in {script}");
        }
    }

    /// In each shell there is here: a whole image is kept, `0600` in a `0700`
    /// directory, and one cut short, or whose mark was taken, leaves no file.
    #[test]
    fn every_shell_keeps_a_whole_image_and_no_other() {
        use crate::fork_lock::Fork as _;
        use std::io::Write as _;
        use std::os::unix::fs::PermissionsExt as _;
        use std::process::Stdio;
        let shells: [&[&str]; 6] = [
            &["/bin/sh"],
            &["/bin/bash"],
            &["/bin/zsh", "-f"],
            &["/bin/dash"],
            &["/bin/ksh"],
            &["/bin/busybox", "sh"],
        ];
        let image: Vec<u8> = (0..200_000_u32).map(|n| (n % 251) as u8).collect();
        let whole = input(&image, MARK);
        let mode = |path: &Path| path.metadata().unwrap().permissions().mode() & 0o777;
        for shell in shells.iter().filter(|sh| Path::new(sh[0]).exists()) {
            let kept = crate::state::private::temp_dir("spyc-images-").unwrap();
            let dir = kept.path().join("t");
            for (nth, (sent, said)) in [
                (&whole[..], KEPT),
                (&whole[..whole.len() - 1], SHORT),
                (&whole[SPARE + 3..], UNASKED),
            ]
            .into_iter()
            .enumerate()
            {
                let file = dir.join(format!("{nth}.png"));
                let at = spot(
                    kept.path().to_str().unwrap(),
                    dir.to_str().unwrap(),
                    file.to_str().unwrap(),
                );
                let mut child = std::process::Command::new(shell[0])
                    .args(&shell[1..])
                    .arg("-c")
                    .arg(script(at, image.len(), MARK))
                    .env_remove("BASH_ENV")
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .fork_spawn()
                    .unwrap();
                let mut asks = child.stdin.take().unwrap();
                // One that read no mark leaves its input at its end only.
                asks.write_all(sent).unwrap();
                drop(asks);
                let ran = child.wait_with_output().unwrap();
                let out = String::from_utf8_lossy(&ran.stdout).into_owned();
                assert_eq!(last_line(&out), said, "{shell:?}: {ran:?}");
                assert_eq!(file.exists(), said == KEPT, "{shell:?}, {said}");
                if said == KEPT {
                    assert!(std::fs::read(&file).unwrap() == image, "{shell:?}");
                    assert_eq!((mode(&dir), mode(&file)), (0o700, 0o600), "{shell:?}");
                }
            }
        }
    }
}
