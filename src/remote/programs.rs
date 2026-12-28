//! What runs on a connected host (#2182): its own `spyc --jars-json`, run from
//! inside the store entry this build was put in, once that passes its rules.
//!
//! It is asked through the connection that is there, never one made for it. The
//! host may answer nothing, or without end, so the `ssh` is ended here at a
//! limit of time and of size. Either is no answer, and says nothing of what
//! runs there.

use std::process::Stdio;
use std::time::{Duration, Instant};

use super::bootstrap::in_its_entry;
use super::ssh::{answer, last_line};
use super::{Link, Ready};
use crate::pane::jar::listed::{self, Listed};

/// How long a host has to answer.
const WAIT: Duration = Duration::from_secs(15);

/// The most of an answer that is read.
const MOST: u64 = 1 << 20;

/// How often the `ssh` is looked at.
const POLL: Duration = Duration::from_millis(20);

/// The jars on the host `at`, reached by `link`; why it can't be told.
pub fn on_host(link: &Link, at: &Ready) -> Result<Vec<Listed>, String> {
    let entry =
        in_its_entry(&format!("{}/spyc", at.entry), &at.spyc_sha256).map_err(|e| e.to_string())?;
    let said = ask(link, &format!("{entry} \"./$j\" --jars-json"), WAIT, MOST)?;
    match said.strip_prefix("failed ") {
        Some(why) => Err(last_line(why)),
        None => listed::read(&said),
    }
}

/// What `script` prints there, ended once it has had `wait` or printed `most`.
fn ask(link: &Link, script: &str, wait: Duration, most: u64) -> Result<String, String> {
    let mut command = link.script_command(script)?;
    let (mut out, theirs) =
        crate::child_io::output().map_err(|e| format!("a file for ssh: {e}"))?;
    command.stdout(theirs).stderr(Stdio::null());
    let started = Instant::now();
    let mut child = crate::fork_lock::forking(|| command.spawn())
        .map_err(|e| format!("run {}: {e}", link.program.display()))?;
    drop(command);
    let refused = loop {
        let long = out.metadata().map_or(0, |m| m.len()) > most;
        match child.try_wait() {
            Ok(Some(_)) if !long => break None,
            Ok(None) if !long && started.elapsed() < wait => std::thread::sleep(POLL),
            Err(e) => break Some(format!("wait for ssh: {e}")),
            Ok(_) if long => break Some("its answer is too long".to_string()),
            Ok(_) => break Some(format!("no answer within {} s", wait.as_secs())),
        }
    };
    if let Some(why) = refused {
        let _ = child.kill();
        let _ = child.wait();
        return Err(why);
    }
    let said = crate::child_io::written(&mut out, most).map_err(|e| format!("read ssh: {e}"))?;
    Ok(answer(&String::from_utf8_lossy(&said)).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A link whose `ssh` is a program that runs `body`.
    fn link(dir: &std::path::Path, body: &str) -> Link {
        use std::os::unix::fs::PermissionsExt;
        let program = dir.join("ssh");
        std::fs::write(&program, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        Link {
            program,
            args: Vec::new(),
            env: Vec::new(),
            control: None,
            alias: "x".into(),
        }
    }

    /// A host that answers nothing, or that never stops, is given up, and its
    /// `ssh` ended.
    #[test]
    fn a_host_that_never_ends_its_answer_is_given_up() {
        let dir = tempfile::tempdir().unwrap();
        let noted = dir.path().join("pid");
        let note = format!("echo $$ > {}", noted.display());
        let ends = |body: &str, wait| {
            let link = link(dir.path(), &format!("{note}; {body}"));
            let said = ask(&link, "true", wait, 4096);
            let pid = std::fs::read_to_string(&noted).unwrap();
            assert!(
                !crate::running::runs(pid.trim().parse::<i32>().unwrap()),
                "{body}"
            );
            said.unwrap_err()
        };
        let long = Duration::from_secs(600);
        let said = ends("exec sleep 600", Duration::from_millis(1500));
        assert!(said.contains("no answer within"), "{said}");
        let said = ends("while :; do echo xxxxxxxxxxxxxxxx; done", long);
        assert!(said.contains("too long"), "{said}");
    }

    /// What a login shell greets with is no part of the answer.
    #[test]
    fn an_answer_is_what_follows_its_mark() {
        let dir = tempfile::tempdir().unwrap();
        let link = link(dir.path(), "echo hello; echo spyc-answers; echo end 0");
        let said = ask(&link, "true", Duration::from_secs(60), 4096);
        assert_eq!(said.as_deref(), Ok("end 0\n"));
    }
}
