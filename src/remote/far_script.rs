//! A script run on a host through its master ([`Link`]): how it is handed to the
//! shell there, where its answer starts ([`ANSWER`]) and why it gave none. A forward
//! asked of the master goes the same way.

use std::fs::File;
use std::process::{Command, Stdio};

use super::said::why_ended;
use super::ssh::{ForwardRequest, ForwardSpec, Link, OUTPUT_MAX, Ran};
use super::{Failure, given_up};

/// Why a script on the far side gave no answer.
#[derive(Debug)]
pub enum Unrun {
    /// It was never sent: this side failed first.
    NotSent(String),
    /// Its `ssh` ended with no answer: it may have run, or run on.
    Cut(Failure),
}

impl Unrun {
    pub fn into_failure(self) -> Failure {
        match self {
            Self::NotSent(why) => Failure::Other(why),
            Self::Cut(failure) => failure,
        }
    }
}

impl Link {
    /// [`super::ssh::Master::run_far`] through this link, `input` on the script's
    /// standard input.
    pub fn run_script(&self, script: &str, input: &[u8], step: &'static str) -> Result<Ran, Unrun> {
        let input = crate::child_io::input(input)
            .map_err(|e| Unrun::NotSent(format!("a file for ssh: {e}")))?;
        self.script_with(script, Some(input), step, None)
    }

    /// Ask the master to add or cancel the forward `spec`.
    pub fn ask_forward(&self, request: ForwardRequest, spec: ForwardSpec) -> Result<(), Failure> {
        let mut command = self.forward_command(request, spec)?;
        let (mut err, theirs) = crate::child_io::output()
            .map_err(|e| Failure::Other(format!("a file for ssh: {e}")))?;
        command.stdout(Stdio::null()).stderr(theirs);
        let status = crate::fork_lock::forking(|| command.spawn())
            .and_then(|mut c| c.wait())
            .map_err(|e| Failure::Other(format!("run {}: {e}", self.program.display())))?;
        drop(command);
        if status.success() {
            return Ok(());
        }
        let said = crate::child_io::written(&mut err, OUTPUT_MAX).unwrap_or_default();
        Err(Failure::Lost {
            step: "asking for a forward",
            said: why_ended(&String::from_utf8_lossy(&said)),
        })
    }

    /// The `ssh` that runs `script` there in `/bin/sh`, its answer after the
    /// line [`ANSWER`]; why not, for one that holds a single quote.
    pub(super) fn script_command(&self, script: &str) -> Result<Command, String> {
        if script.contains('\'') {
            return Err(format!("a script with a quote: {script}"));
        }
        let mut command = self.far_command();
        command.arg(format!("exec /bin/sh -c 'echo; echo {ANSWER}; {script}'"));
        Ok(command)
    }

    pub(super) fn script_with(
        &self,
        script: &str,
        input: Option<File>,
        step: &'static str,
        over: Option<given_up::Over<'_>>,
    ) -> Result<Ran, Unrun> {
        let mut command = self.script_command(script).map_err(Unrun::NotSent)?;
        let io = || -> std::io::Result<_> {
            let (out, out_theirs) = crate::child_io::output()?;
            let (err, err_theirs) = crate::child_io::output()?;
            Ok((out, out_theirs, err, err_theirs))
        };
        let (mut out, out_theirs, mut err, err_theirs) =
            io().map_err(|e| Unrun::NotSent(format!("files for ssh: {e}")))?;
        command.stdout(out_theirs).stderr(err_theirs);
        if let Some(input) = input {
            command.stdin(input);
        }
        let status = crate::fork_lock::forking(|| command.spawn())
            .map_err(|e| Unrun::NotSent(format!("run {}: {e}", self.program.display())))
            .and_then(|mut c| {
                let how = given_up::waited(&mut c, over).map_err(|e| {
                    Unrun::Cut(Failure::Other(format!(
                        "wait for {}: {e}",
                        self.program.display()
                    )))
                })?;
                how.map_err(Unrun::Cut)
            })?;
        drop(command);
        let read = |f: &mut File| {
            String::from_utf8_lossy(&crate::child_io::written(f, OUTPUT_MAX).unwrap_or_default())
                .into_owned()
        };
        let ran = Ran {
            code: status.code(),
            out: answer(&read(&mut out)).to_string(),
            err: read(&mut err),
        };
        if ran.code == Some(255) || ran.code.is_none() {
            return Err(Unrun::Cut(Failure::Lost {
                step,
                said: super::lost::words(status, &ran.err),
            }));
        }
        Ok(ran)
    }
}

/// The line a far script says before its answer.
pub(super) const ANSWER: &str = "spyc-answers";

/// What a far script said: all after its first [`ANSWER`] line. The whole
/// output when there is none, for the failure to show.
pub(super) fn answer(out: &str) -> &str {
    let mut rest = out;
    while let Some((line, after)) = rest.split_once('\n') {
        if line == ANSWER {
            return after;
        }
        rest = after;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A script's answer is what follows its marker's line, whatever the far
    /// shell printed first; the marker inside another line isn't one.
    #[test]
    fn an_answer_starts_after_the_markers_line() {
        for greeting in [
            "",
            "Welcome\n",
            "not ended by a line break",
            "a spyc-answers\n",
        ] {
            let out = format!("{greeting}\n{ANSWER}\nuname=Linux\n\nuid=1\r\n");
            assert_eq!(answer(&out), "uname=Linux\n\nuid=1\r\n", "{greeting:?}");
        }
        assert_eq!(
            answer(&format!("\n{ANSWER}\n")),
            "",
            "a script that says nothing"
        );
        assert_eq!(answer("no such shell\n"), "no such shell\n");
    }
}
