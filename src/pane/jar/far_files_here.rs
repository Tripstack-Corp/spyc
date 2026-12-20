//! A test's far side: this machine's `/bin/sh` under a `HOME` of the test's
//! own, running the scripts a host runs through its master.

use std::path::{Path, PathBuf};
use std::process::Command;

use super::Shell;

/// The far side as this machine's `/bin/sh` with `home` as its `HOME` and
/// `env` beside it; `cut` passes on only the first half of a push's input,
/// as a link that ends mid-push does.
#[derive(Debug)]
pub struct Here {
    pub home: PathBuf,
    pub env: Vec<(&'static str, String)>,
    pub cut: bool,
}

impl Here {
    pub fn at(home: &Path) -> Self {
        std::fs::create_dir_all(home).unwrap();
        Self {
            home: home.to_path_buf(),
            env: Vec::new(),
            cut: false,
        }
    }
}

impl Shell for Here {
    fn sh(&self, script: &str, input: &[u8], cap: u64) -> anyhow::Result<Vec<u8>> {
        let input = if self.cut {
            &input[..input.len() / 2]
        } else {
            input
        };
        let mut command = self.command(script)?;
        let (mut out, theirs) = crate::child_io::output()?;
        command.stdin(crate::child_io::input(input)?).stdout(theirs);
        let status = crate::fork_lock::Fork::fork_spawn(&mut command)?.wait()?;
        drop(command);
        anyhow::ensure!(status.success(), "the far script failed ({status})");
        Ok(crate::child_io::written(&mut out, cap)?)
    }

    fn command(&self, script: &str) -> anyhow::Result<Command> {
        anyhow::ensure!(!script.contains('\''), "a far command with a quote");
        anyhow::ensure!(!script.contains('!'), "a far command with a `!`");
        let mut command = Command::new("/bin/sh");
        command
            .arg("-c")
            .arg(script)
            .env("HOME", &self.home)
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("CODEX_HOME");
        for (key, value) in &self.env {
            command.env(key, value);
        }
        Ok(command)
    }
}

/// How often a test looks again for what a follower sent.
pub const LOOK_AGAIN: std::time::Duration = std::time::Duration::from_millis(10);

/// The next thing `rx` gives, waited for through `crate::patience`: a hang
/// guard bounds the wait, and what arrives concludes it.
pub fn next<T>(rx: &std::sync::mpsc::Receiver<T>) -> T {
    let mut patience = crate::patience::Patience::new("a far follower's next word");
    loop {
        match rx.try_recv() {
            Ok(value) => return value,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => panic!("its sender has gone"),
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
        }
        patience.tick(String::new);
        std::thread::sleep(LOOK_AGAIN);
    }
}
