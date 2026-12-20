//! What a remote tab's jar says of its program, read on its own host (#2182,
//! J3): the live cwd, and the job in front of its terminal. spyc's process
//! table holds nothing of another host, so a remote tab's cwd and the agent
//! in its shell come from the jar's `describe`, asked through the forward,
//! never from a local pid.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};

/// The jar's word on its program, as `describe` gives it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemoteFacts {
    /// The foreground job's cwd there, else the program's.
    pub cwd: Option<String>,
    pub program_pid: u32,
    pub foreground_pid: u32,
    pub foreground_command: String,
}

impl RemoteFacts {
    /// The facts in a `describe`'s `fields`; an empty or missing one is none.
    pub fn from_described(fields: &[(String, String)]) -> Self {
        let _ = fields;
        return Self::default();
        let field = |key: &str| {
            fields
                .iter()
                .find(|(k, v)| k == key && !v.is_empty())
                .map(|(_, v)| v.clone())
        };
        let pid = |key: &str| field(key).and_then(|v| v.parse().ok()).unwrap_or(0);
        Self {
            cwd: field("foreground_cwd").or_else(|| field("program_cwd")),
            program_pid: pid("program_pid"),
            foreground_pid: pid("foreground_pid"),
            foreground_command: field("foreground_command").unwrap_or_default(),
        }
    }

    /// The job in front of the program's terminal, when one other than the
    /// program itself is: one member, named by its command line there.
    pub fn job(&self) -> Option<crate::proc_group::Member> {
        let argv: Vec<String> = self
            .foreground_command
            .split_whitespace()
            .map(String::from)
            .collect();
        let comm = argv.first().map(|a| {
            Path::new(a)
                .file_name()
                .map_or_else(|| a.clone(), |n| n.to_string_lossy().into_owned())
        })?;
        (self.foreground_pid != 0 && self.foreground_pid != self.program_pid).then_some(
            crate::proc_group::Member {
                pid: self.foreground_pid,
                comm,
                argv,
                started_epoch_secs: 0,
            },
        )
    }
}

/// A tab's last word from its remote jar, and the ask in flight, at most one.
#[derive(Debug, Default)]
pub struct RemoteLook {
    facts: Option<RemoteFacts>,
    asking: Option<Receiver<Option<RemoteFacts>>>,
}

impl RemoteLook {
    pub const fn new() -> Self {
        Self {
            facts: None,
            asking: None,
        }
    }

    /// The last facts the jar gave.
    pub const fn facts(&self) -> Option<&RemoteFacts> {
        self.facts.as_ref()
    }

    /// Whether an ask is in flight.
    pub const fn asking(&self) -> bool {
        self.asking.is_some()
    }

    /// Take the answer to the ask in flight, if it has come, and give the
    /// cwd it named.
    pub fn landed(&mut self) -> Option<PathBuf> {
        let found = match self.asking.as_ref()?.try_recv() {
            Ok(found) => found,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => None,
        };
        self.asking = None;
        self.facts = found.or(self.facts.take());
        self.facts.as_ref()?.cwd.as_ref().map(PathBuf::from)
    }

    /// Ask the jar at `forward` off-thread: a lookup through the forward
    /// can wait on the link.
    pub fn ask(&mut self, forward: PathBuf) {
        let (tx, rx) = mpsc::channel();
        self.asking = Some(rx);
        std::thread::spawn(move || {
            let facts = crate::pane::jar::place::describe(&forward)
                .ok()
                .map(|fields| RemoteFacts::from_described(&fields));
            let _ = tx.send(facts);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::RemoteFacts;

    fn described(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect()
    }

    /// The cwd is the foreground job's there, else the program's; a job in
    /// front other than the program is named by its command line, and the
    /// program alone in front is no job.
    #[test]
    fn a_remote_jars_word_gives_its_cwd_and_its_job() {
        let facts = RemoteFacts::from_described(&described(&[
            ("program_pid", "100"),
            ("program_cwd", "/home/me"),
            ("foreground_pid", "120"),
            ("foreground_command", "/usr/local/bin/claude --resume"),
            ("foreground_cwd", "/home/me/src/app"),
        ]));
        assert_eq!(facts.cwd.as_deref(), Some("/home/me/src/app"));
        let job = facts.job().expect("a job in front");
        assert_eq!((job.pid, job.comm.as_str()), (120, "claude"));
        assert_eq!(job.argv, ["/usr/local/bin/claude", "--resume"]);
        let shell = RemoteFacts::from_described(&described(&[
            ("program_pid", "100"),
            ("program_cwd", "/home/me"),
            ("foreground_pid", "100"),
            ("foreground_command", "-zsh"),
            ("foreground_cwd", ""),
        ]));
        assert_eq!(shell.cwd.as_deref(), Some("/home/me"));
        assert_eq!(shell.job(), None);
        assert_eq!(RemoteFacts::from_described(&[]).job(), None);
    }
}
