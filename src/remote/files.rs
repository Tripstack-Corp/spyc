//! Reading one file on a remote host (#2182), through the host's connection.
//!
//! The host is taken for hostile. The paths asked about go to a fixed script
//! on its standard input, one a line, so no shell there reads a name as
//! anything but a name, and each begins with `/`, so no program there reads
//! one as an option. The answer is a number, which picks one of the paths
//! asked about, a letter for what is there and then the file's bytes: a host
//! can lie about a file's content but can't have spyc show another path. A
//! wait ends at its time limit, at more bytes than were asked for or as soon
//! as nobody wants it, and its `ssh` with it.
//!
//! A start-up file of the login shell there (`.zshenv`, `.bashrc`) may read
//! from the same input first. So the paths come after a line of the question's
//! own, its mark, with [`SPARE`] empty lines before it for such a file to take,
//! and each has its number on its line: one that is gone makes no other path
//! answer for it. The script says the mark back, and an answer without it is
//! none.
//!
//! All of it blocks, so it runs on a worker.

use std::fmt::Write as _;
use std::fs::File;
use std::path::Path;
use std::sync::Weak;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};

use super::Link;
use super::ssh::{ANSWER, last_line};

/// The most of a file that is read. Not the pager's own limit for a file here,
/// which it can read in parts: this comes over a link, within [`READ_WAIT`], and
/// is laid out at once.
pub const MOST: u64 = 5 * 1024 * 1024;

/// How long a host may take to say what is at a path and send it.
pub const READ_WAIT: Duration = Duration::from_secs(30);

/// How long it may take to say only what is there.
pub const LOOK_WAIT: Duration = Duration::from_secs(5);

/// How often a wait looks whether it is over.
const LOOK_AGAIN: Duration = Duration::from_millis(20);

/// What a login there may print around the answer.
pub(super) const NOISE: u64 = 64 * 1024;

/// The most paths one question holds.
pub const MOST_PATHS: usize = 1000;

/// The longest path asked about.
const LONGEST: usize = 4096;

/// The empty lines before a question's mark.
pub(super) const SPARE: usize = 16;

/// What the script says instead of the mark when its input has none.
pub(super) const UNASKED: &str = "unasked";

/// What a host has at the first of the paths asked about that is there: its
/// place among them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// A file, and its first bytes if they were asked for.
    File {
        at: usize,
        bytes: Vec<u8>,
        /// The file goes on past them.
        more: bool,
    },
    Folder(usize),
    /// A device, a pipe or a socket.
    Other(usize),
    BrokenLink(usize),
    /// A file the user there may not read.
    Unreadable(usize),
    Nothing,
}

/// What a host says to one question.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub answer: Answer,
    /// The first of the paths asked about that is a file the user there may not
    /// read, of those before the one in `answer` that can be.
    pub unreadable: Option<usize>,
}

/// Why what a host sent is no reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NoReply {
    /// The script never got its question.
    Unasked,
    Unusable,
}

/// Whether to have the file's bytes too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    WhatIsThere,
    Bytes,
}

impl Ask {
    const fn wait(self) -> Duration {
        match self {
            Self::WhatIsThere => LOOK_WAIT,
            Self::Bytes => READ_WAIT,
        }
    }

    const fn most(self) -> u64 {
        match self {
            Self::WhatIsThere => 0,
            Self::Bytes => MOST,
        }
    }
}

/// Whether `path` can be asked about and shown: whole, and with nothing in it
/// that ends a line or doesn't show, by which it would read as another.
pub fn askable(path: &Path) -> bool {
    path.is_absolute()
        && path.as_os_str().len() <= LONGEST
        && path
            .to_str()
            .is_some_and(|text| !text.chars().any(super::bootstrap::unshown))
}

/// A mark no other question has, which no path is.
pub(super) fn new_mark() -> String {
    static ASKED: AtomicU64 = AtomicU64::new(0);
    let number = ASKED.fetch_add(1, Ordering::Relaxed);
    format!("spyc-asks-{}-{number}", std::process::id())
}

/// The script's input: `paths` after `mark`.
fn question(paths: &[&Path], mark: &str) -> Result<String> {
    let mut asked = "\n".repeat(SPARE);
    asked.push_str(mark);
    asked.push('\n');
    for (at, path) in paths.iter().enumerate() {
        let text = path.to_str().filter(|_| askable(path));
        let text = text.ok_or_else(|| anyhow!("a path that can't be asked about"))?;
        let _ = writeln!(asked, "{} {text}", at + 1);
    }
    Ok(asked)
}

/// The script that reads paths after `mark` and answers of the first that is a
/// file it can read, else of the first that is there at all.
///
/// It holds no single quote, backslash, `!` or line end, as the far user's own
/// shell reads it first. `head` ends at the limit however the file grows.
fn script(ask: Ask, mark: &str) -> String {
    let read = match ask {
        Ask::WhatIsThere => "exit 0".to_string(),
        // One byte more than is kept tells that there are more.
        Ask::Bytes => format!("exec head -c {} < \"$p\"", MOST + 1),
    };
    format!(
        "p=; until [ \"$p\" = {mark} ]; do \
         IFS= read -r p || {{ echo {UNASKED}; exit 0; }}; done; echo {mark}; \
         at=0; k=n; u=0; while IFS= read -r p; do n=${{p%% *}}; p=${{p#* }}; \
         if [ -f \"$p\" ]; then \
         if [ -r \"$p\" ]; then echo \"$n f $u\"; {read}; fi; \
         if [ $u = 0 ]; then u=$n; fi; fi; \
         if [ $at = 0 ]; then \
         if [ -d \"$p\" ]; then k=d; \
         elif [ -f \"$p\" ]; then k=u; \
         elif [ -e \"$p\" ]; then k=o; \
         elif [ -h \"$p\" ]; then k=l; \
         else continue; fi; at=$n; fi; \
         done; echo \"$at $k $u\""
    )
}

/// What `host`, reached by `link`, has at the first of `paths` that is there.
/// The wait ends once `wanted` has nobody holding it.
pub fn ask(link: &Link, host: &str, paths: &[&Path], ask: Ask, wanted: &Weak<()>) -> Result<Reply> {
    if paths.is_empty() {
        return Ok(Reply {
            answer: Answer::Nothing,
            unreadable: None,
        });
    }
    let mark = new_mark();
    let asked = question(paths, &mark)?;
    let limits = Limits {
        most: ask.most() + 1 + NOISE,
        wait: Some(ask.wait()),
    };
    let ran = run(link, &script(ask, &mark), asked.as_bytes(), limits, wanted)
        .map_err(|ended| unanswered(ended, host, ask.wait()))?;
    match read_reply(&ran.out, paths.len(), ask, &mark) {
        Ok(Reply {
            answer: Answer::File { at, .. },
            ..
        }) if ran.code != Some(0) && ask == Ask::Bytes => {
            let path = paths[at].display();
            let why = spyc_jar::clean::shown(
                &last_line(&String::from_utf8_lossy(&ran.err)),
                spyc_jar::client::SHOWN_AT_MOST,
            );
            bail!("{host}:{path} couldn't be read: {why}")
        }
        Ok(reply) => Ok(reply),
        Err(NoReply::Unasked) => bail!(
            "nothing was read: a start-up file on {host} (`.zshenv` or `.bashrc`) reads the input \
             meant for spyc"
        ),
        Err(NoReply::Unusable) => {
            bail!("{host} gave no answer spyc can use, so nothing was read")
        }
    }
}

/// Why `host`, given `wait` to answer, left nothing to read.
pub(super) fn unanswered(ended: Ended, host: &str, wait: Duration) -> anyhow::Error {
    match ended {
        Ended::NotWanted => anyhow!("given up"),
        Ended::TooMuch => {
            anyhow!("{host} sent more than was asked for, so its answer was dropped")
        }
        Ended::TooLong => anyhow!(
            "{host} hasn't answered within {} s, so spyc stopped waiting",
            wait.as_secs()
        ),
        Ended::Lost => {
            anyhow!("the link to {host} was lost while it answered: try again once it is back")
        }
        Ended::Failed(why) => why,
    }
}

/// What an `ssh` left.
pub(super) struct Ran {
    pub code: Option<i32>,
    pub out: Vec<u8>,
    pub err: Vec<u8>,
}

/// How far a wait for an `ssh` goes.
#[derive(Debug, Clone, Copy)]
pub(super) struct Limits {
    /// The most bytes it may send.
    pub most: u64,
    /// How long it may take; `None` for as long as the link is there.
    pub wait: Option<Duration>,
}

/// Why an `ssh` left nothing to read.
#[derive(Debug)]
pub(super) enum Ended {
    NotWanted,
    TooMuch,
    TooLong,
    /// `ssh`'s own exit for a connection that went.
    Lost,
    /// This side failed.
    Failed(anyhow::Error),
}

impl<E: Into<anyhow::Error>> From<E> for Ended {
    fn from(why: E) -> Self {
        Self::Failed(why.into())
    }
}

/// Run `script` on the far side with `input`, for as long as somebody holds
/// `wanted` and `limits` let it.
pub(super) fn run(
    link: &Link,
    script: &str,
    input: &[u8],
    limits: Limits,
    wanted: &Weak<()>,
) -> Result<Ran, Ended> {
    let mut command = link.script_command(script).map_err(|why| anyhow!(why))?;
    let (mut out, out_theirs) = crate::child_io::output()?;
    let (mut err, err_theirs) = crate::child_io::output()?;
    command
        .stdin(crate::child_io::input(input)?)
        .stdout(out_theirs)
        .stderr(err_theirs);
    let mut child = crate::fork_lock::forking(|| command.spawn())
        .map_err(|e| anyhow!("run {}: {e}", link.program.display()))?;
    drop(command);
    let until = limits.wait.map(|wait| Instant::now() + wait);
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if let Some(ended) = ended(wanted, &[&out, &err], limits.most, until) {
            // It is this function's own child, not yet waited for.
            let _ = child.kill();
            let _ = child.wait();
            return Err(ended);
        }
        std::thread::sleep(LOOK_AGAIN);
    };
    if matches!(status.code(), None | Some(255)) {
        return Err(Ended::Lost);
    }
    if out.metadata()?.len() > limits.most {
        return Err(Ended::TooMuch);
    }
    Ok(Ran {
        code: status.code(),
        out: crate::child_io::written(&mut out, limits.most)?,
        err: crate::child_io::written(&mut err, NOISE)?,
    })
}

/// Why the wait is over, if it is.
fn ended(wanted: &Weak<()>, sent: &[&File], most: u64, until: Option<Instant>) -> Option<Ended> {
    if wanted.strong_count() == 0 {
        return Some(Ended::NotWanted);
    }
    let too_much = |file: &&File| file.metadata().is_ok_and(|m| m.len() > most);
    if sent.iter().any(too_much) {
        return Some(Ended::TooMuch);
    }
    until
        .is_some_and(|until| Instant::now() >= until)
        .then_some(Ended::TooLong)
}

/// The first line of `rest`, which is taken off it.
fn next_line<'a>(rest: &mut &'a [u8]) -> Option<&'a [u8]> {
    let end = rest.iter().position(|&b| b == b'\n')?;
    let line = &rest[..end];
    *rest = &rest[end + 1..];
    Some(line)
}

/// What of `out` follows the line [`ANSWER`], before which a login may greet.
pub(super) fn after_the_mark(out: &[u8]) -> Option<&[u8]> {
    let mut rest = out;
    while next_line(&mut rest)? != ANSWER.as_bytes() {}
    Some(rest)
}

/// `out` read as the script's answer to the question of `mark` about `count`
/// paths.
fn read_reply(out: &[u8], count: usize, ask: Ask, mark: &str) -> Result<Reply, NoReply> {
    let mut rest = after_the_mark(out).ok_or(NoReply::Unusable)?;
    match next_line(&mut rest) {
        Some(line) if line == mark.as_bytes() => {}
        Some(line) if line == UNASKED.as_bytes() => return Err(NoReply::Unasked),
        _ => return Err(NoReply::Unusable),
    }
    let said = next_line(&mut rest).and_then(|line| std::str::from_utf8(line).ok());
    said.and_then(|said| answered(said, rest, count, ask))
        .ok_or(NoReply::Unusable)
}

/// What `said`, the script's own line about `count` paths, and the `bytes` after
/// it come to; `None` when they aren't an answer.
fn answered(said: &str, bytes: &[u8], count: usize, ask: Ask) -> Option<Reply> {
    let mut words = said.split(' ');
    let (number, kind, shut) = (words.next()?, words.next()?, words.next()?);
    if words.next().is_some() {
        return None;
    }
    // None of them is 0.
    let place = |number: &str| match number.parse::<usize>().ok()?.checked_sub(1) {
        Some(at) if at >= count => None,
        at => Some(at),
    };
    let unreadable = place(shut)?;
    let Some(at) = place(number)? else {
        return (kind == "n" && unreadable.is_none()).then_some(Reply {
            answer: Answer::Nothing,
            unreadable,
        });
    };
    let answer = match kind {
        "f" => {
            let most = usize::try_from(ask.most()).unwrap_or(usize::MAX);
            let more = bytes.len() > most;
            let bytes = bytes[..bytes.len().min(most)].to_vec();
            Answer::File { at, bytes, more }
        }
        "d" => Answer::Folder(at),
        "o" => Answer::Other(at),
        "l" => Answer::BrokenLink(at),
        "u" => Answer::Unreadable(at),
        _ => return None,
    };
    Some(Reply { answer, unreadable })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The far user's own shell reads the scripts inside single quotes first.
    #[test]
    fn the_scripts_hold_nothing_a_login_shell_would_read() {
        for ask in [Ask::WhatIsThere, Ask::Bytes] {
            for c in ['\'', '\\', '!', '\n'] {
                let script = script(ask, &new_mark());
                assert!(!script.contains(c), "{c:?} in {script}");
            }
        }
    }

    #[test]
    fn a_path_is_asked_about_only_whole_and_as_it_shows() {
        assert!(askable(Path::new("/srv/it's a $(b)/-n.rs")));
        for path in [
            "",
            "a.rs",
            "-n",
            "~/a",
            "/a\nb",
            "/a\u{1b}[2J",
            "/a\u{202e}b",
        ] {
            assert!(!askable(Path::new(path)), "{path:?}");
        }
        assert!(!askable(Path::new(&format!("/{}", "a".repeat(LONGEST)))));
        use std::os::unix::ffi::OsStrExt;
        let not_text = std::ffi::OsStr::from_bytes(b"/a\xff");
        assert!(!askable(Path::new(not_text)));
    }

    const MARK: &str = "spyc-asks-1-2";

    /// A host says which of the paths asked about it means by a number alone:
    /// one that isn't theirs, or anything else, is no answer.
    #[test]
    fn an_answer_is_read_strictly() {
        let read = |out: &[u8]| read_reply(out, 2, Ask::Bytes, MARK);
        let reply = |answer, unreadable| Ok(Reply { answer, unreadable });
        let file = |at, bytes: &[u8], more| Answer::File {
            at,
            bytes: bytes.to_vec(),
            more,
        };
        assert_eq!(
            read(b"motd\n\nspyc-answers\nspyc-asks-1-2\n2 f 1\na\nspyc-answers\n1 d 0\n"),
            reply(file(1, b"a\nspyc-answers\n1 d 0\n", false), Some(0)),
            "the file's own text is no answer"
        );
        let after = |said: &[u8]| read(&[b"spyc-answers\nspyc-asks-1-2\n", said].concat());
        assert_eq!(after(b"1 d 0\n"), reply(Answer::Folder(0), None));
        assert_eq!(after(b"0 n 0\n"), reply(Answer::Nothing, None));
        assert_eq!(read(b"spyc-answers\nunasked\n"), Err(NoReply::Unasked));
        for lie in [
            &b""[..],
            b"1 f 0",
            b"0 f 0\nx",
            b"3 f 0\nx",
            b"-1 f 0\nx",
            b"99999999999999999999999 f 0\nx",
            b"1 x 0\n",
            b"1 f\nx",
            b"1 f 3\nx",
            b"1 f 0 0\nx",
            b"0 n 1\n",
            b"1\n",
            b"\xff f 0\n",
        ] {
            assert_eq!(after(lie), Err(NoReply::Unusable), "{lie:?}");
        }
        for unmarked in [
            &b""[..],
            b"1 f 0\nx",
            b"spyc-answers\n",
            b"spyc-answers\n1 f 0\nx",
            b"spyc-answers\nspyc-asks-1-3\n1 f 0\nx",
            b"spyc-asks-1-2\n1 f 0\nx",
        ] {
            assert_eq!(read(unmarked), Err(NoReply::Unusable), "{unmarked:?}");
        }
        let long = [&b"1 f 0\n"[..], &vec![b'a'; 1 + 5 * 1024 * 1024]].concat();
        let Ok(Reply {
            answer: Answer::File { bytes, more, .. },
            ..
        }) = after(&long)
        else {
            panic!("no file");
        };
        assert_eq!((bytes.len() as u64, more), (MOST, true));
    }

    /// The shells there are here, and what has each read no file of its own.
    fn shells() -> Vec<&'static [&'static str]> {
        let all: [&[&str]; 6] = [
            &["/bin/sh"],
            &["/bin/bash"],
            &["/bin/zsh", "-f"],
            &["/bin/dash"],
            &["/bin/ksh"],
            &["/bin/busybox", "sh"],
        ];
        let here = all.into_iter().filter(|sh| Path::new(sh[0]).exists());
        here.collect()
    }

    /// The script, run here by `far` on `input`, down a pipe as `sshd` gives it,
    /// once the shell `login` has run `start_up` on the same input.
    fn replies_after(
        (login, start_up): (&[&str], &str),
        far: &[&str],
        input: &str,
        count: usize,
    ) -> Result<Reply, NoReply> {
        use crate::fork_lock::Fork as _;
        use std::io::Write as _;
        use std::process::Stdio;
        let script = script(Ask::Bytes, MARK);
        let far = far.join(" ");
        let mut child = std::process::Command::new(login[0])
            .args(&login[1..])
            .arg("-c")
            .arg(format!(
                "{start_up}\nexec {far} -c 'echo; echo {ANSWER}; {script}'"
            ))
            .env_remove("BASH_ENV")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .fork_spawn()
            .unwrap();
        let mut asks = child.stdin.take().unwrap();
        asks.write_all(input.as_bytes()).unwrap();
        drop(asks);
        let ran = child.wait_with_output().unwrap();
        read_reply(&ran.stdout, count, Ask::Bytes, MARK)
    }

    fn replies(input: &str, count: usize) -> Result<Reply, NoReply> {
        let sh = &["/bin/sh"];
        replies_after((sh, ":"), sh, input, count)
    }

    /// Shells differ in how far ahead they read their input. None takes more
    /// of the question than its start-up file asks for, nor does the script's.
    #[test]
    fn every_shell_leaves_the_question_to_the_script() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(" a\\n b ");
        std::fs::write(&path, "whole").unwrap();
        let gone = dir.path().join("gone");
        let asked = question(&[&gone, &path], MARK).unwrap();
        let whole = Ok(Reply {
            answer: Answer::File {
                at: 1,
                bytes: b"whole".to_vec(),
                more: false,
            },
            unreadable: None,
        });
        let mut wrong = Vec::new();
        for login in shells() {
            for far in shells() {
                for (start_up, right) in [
                    (":", &whole),
                    ("read x", &whole),
                    ("read x; read y", &whole),
                    ("cat > /dev/null", &Err(NoReply::Unasked)),
                ] {
                    let reply = replies_after((login, start_up), far, &asked, 2);
                    if reply != *right {
                        wrong.push(format!("{login:?}, {start_up:?}, {far:?}: {reply:?}"));
                    }
                }
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// Whatever lines a start-up file took of the question, no path answers for
    /// another.
    #[test]
    fn a_line_taken_from_the_question_moves_no_answer_to_another_path() {
        let dir = tempfile::tempdir().unwrap();
        let paths: Vec<_> = ["a b.rs", " b\\n ", "c"]
            .iter()
            .map(|name| dir.path().join(name))
            .collect();
        for path in &paths {
            let name = path.file_name().unwrap().as_encoded_bytes();
            std::fs::write(path, name).unwrap();
        }
        let asked: Vec<&Path> = paths.iter().map(std::path::PathBuf::as_path).collect();
        let whole = question(&asked, MARK).unwrap();
        let lines: Vec<&str> = whole.split_inclusive('\n').collect();
        let mark = lines.iter().position(|line| line.trim_end() == MARK);
        let mark = mark.expect("premise: a mark");
        for taken in 0..=lines.len() {
            let reply = replies(&lines[taken..].concat(), paths.len());
            if taken > mark {
                assert_eq!(reply, Err(NoReply::Unasked), "{taken} lines taken");
                continue;
            }
            let answer = reply.map(|reply| reply.answer);
            let bytes = b"a b.rs".to_vec();
            let first = Answer::File {
                at: 0,
                bytes,
                more: false,
            };
            assert_eq!(answer, Ok(first), "{taken} lines taken");
        }
        // One lost from among the paths.
        for (lost, at) in [(1, 1), (2, 0)] {
            let mut lines = lines.clone();
            lines.remove(mark + lost);
            let answer = replies(&lines.concat(), paths.len()).map(|reply| reply.answer);
            let bytes = paths[at].file_name().unwrap().as_encoded_bytes().to_vec();
            assert_eq!(
                answer,
                Ok(Answer::File {
                    at,
                    bytes,
                    more: false
                })
            );
        }
    }
}
