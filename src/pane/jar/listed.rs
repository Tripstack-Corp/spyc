//! This user's pane jars as one spyc tells another over `ssh`
//! (`spyc --jars-json`, #2182): a JSON object a line, then `end` and how many,
//! so a reply cut short is known for one. A host is asked by the build spyc put
//! there itself, so both ends are of one version (`remote::programs`).
//!
//! What a host says of its jars is data. Each line is read into [`Listed`],
//! nothing in it is shown before it is cleaned, and none of it says that a
//! program has gone: only what may be opened, which the take of the jar decides.

use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::owner_word::Read;
use super::place::{self, SocketState, socket_state};
use super::take;

/// How long one jar is given to describe itself.
const DESCRIBE: Duration = Duration::from_secs(1);

/// The most jars read of one reply.
const MOST: usize = 1000;

/// One jar, as it describes itself.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Listed {
    pub socket: String,
    pub instance: String,
    /// `pane`, `task` or `capture`; empty for a jar never told.
    pub is: String,
    pub label: String,
    pub command: String,
    pub project: String,
    pub pane_id: String,
    pub cwd: String,
    /// Its program has ended.
    pub ended: bool,
    /// Its owner's own word, empty for an owner that gave none; `None` with no
    /// owner.
    pub owner: Option<String>,
    /// It gave no answer, so nothing but its socket is known.
    pub silent: bool,
}

/// Who has a jar on another host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Has {
    Nobody,
    /// This spyc: a tab of its own, or one on its way out.
    This,
    /// Another spyc on this machine, by its pid when it gave one.
    Another(Option<u32>),
    /// A spyc on another machine.
    Elsewhere,
    /// One that gave no word: a terminal (`spyc attach`), or an owner just gone.
    Unnamed,
}

impl Listed {
    fn at(socket: &Path) -> Self {
        let at = socket.display().to_string();
        let Ok(fields) = place::describe_within(socket, DESCRIBE) else {
            return Self {
                socket: at,
                silent: true,
                ..Self::default()
            };
        };
        let field = |key: &str| fields.iter().find(|(k, _)| k == key).map(|(_, v)| v);
        let get = |key: &str| field(key).cloned().unwrap_or_default();
        let owned = get("owner").starts_with("connected");
        Self {
            socket: at,
            instance: get("instance"),
            is: get("is"),
            label: get("label"),
            command: get("command"),
            project: get("project"),
            pane_id: get("pane_id"),
            cwd: get("cwd"),
            ended: field("exit").is_some(),
            owner: owned.then(|| get(take::OWNER_SPYC)),
            silent: false,
        }
    }

    pub fn has(&self) -> Has {
        match self.owner.as_deref() {
            None => Has::Nobody,
            Some("") => Has::Unnamed,
            Some(word) => match take::whose(word) {
                Read::Me => Has::This,
                Read::Another(pid) => Has::Another(pid),
                Read::Elsewhere => Has::Elsewhere,
            },
        }
    }
}

/// `spyc --jars-json`.
pub fn print() -> anyhow::Result<()> {
    let dir = place::socket_dirs(
        std::env::var_os("XDG_RUNTIME_DIR"),
        std::env::var_os("TMPDIR"),
        rustix::process::getuid().as_raw(),
    )
    .pop()
    .unwrap_or_default();
    let mut said = 0;
    for socket in place::sockets_in(&dir)? {
        if matches!(
            socket_state(&socket),
            SocketState::Stale | SocketState::Missing
        ) {
            continue;
        }
        println!("{}", serde_json::to_string(&Listed::at(&socket))?);
        said += 1;
    }
    println!("end {said}");
    Ok(())
}

/// The jars `reply` lists; why not, for one that isn't whole.
pub fn read(reply: &str) -> Result<Vec<Listed>, String> {
    let mut jars = Vec::new();
    let mut sockets = std::collections::HashSet::new();
    for line in reply.lines() {
        if let Some(said) = line.strip_prefix("end ") {
            return if said.trim().parse() == Ok(jars.len()) {
                Ok(jars)
            } else {
                Err("its answer isn't whole".into())
            };
        }
        if jars.len() == MOST {
            return Err(format!("it says more than {MOST} programs run there"));
        }
        let odd = || "its answer isn't one spyc can read".to_string();
        let mut jar: Listed = serde_json::from_str(line).map_err(|_| odd())?;
        // A row is its socket, so a second of one would hide those after it.
        if !sockets.insert(jar.socket.clone()) {
            return Err(odd());
        }
        // It is saved with the tab: nothing but what a jar's could be.
        if jar.instance.len() > 16 || !jar.instance.bytes().all(|b| b.is_ascii_hexdigit()) {
            jar.instance.clear();
        }
        jars.push(jar);
    }
    Err("its answer isn't whole".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A reply is taken whole or not at all: one cut short, one that counts
    /// wrong and one that isn't JSON say nothing of what runs there.
    #[test]
    fn only_a_whole_reply_is_read() {
        let jar = Listed {
            socket: "/run/x/0123456789abcdef.sock".into(),
            label: "a \u{1b}[2J\nb".into(),
            owner: Some("7#1@elsewhere".into()),
            ..Listed::default()
        };
        let line = serde_json::to_string(&jar).unwrap();
        assert_eq!(line.lines().count(), 1, "a label broke the line");
        assert_eq!(read(&format!("{line}\nend 1\n")), Ok(vec![jar.clone()]));
        assert_eq!(read("end 0\n"), Ok(Vec::new()));
        for bad in [
            String::new(),
            format!("{line}\n"),
            format!("{line}\nend 2\n"),
            "failed it is not this build\n".into(),
            "[1]\nend 1\n".into(),
        ] {
            assert!(read(&bad).is_err(), "{bad:?} was read");
        }
        assert!(read(&format!("{}end 1001\n", format!("{line}\n").repeat(1001))).is_err());
        assert_eq!(jar.has(), Has::Elsewhere);
        assert_eq!(Listed::default().has(), Has::Nobody);
    }

    /// This spyc's own word is known for its own, whatever host it comes from.
    #[test]
    fn this_spycs_own_word_is_known() {
        let by = |word: &str| Listed {
            owner: Some(word.into()),
            ..Listed::default()
        };
        assert_eq!(by(take::own_spyc()).has(), Has::This);
        assert_eq!(by("").has(), Has::Unnamed);
        let (_, host) = take::own_spyc().split_once('@').unwrap();
        assert_eq!(by(&format!("1#2@{host}")).has(), Has::Another(Some(1)));
    }

    /// A host that names a jar twice is not one to go by, and an instance no jar
    /// has is none.
    #[test]
    fn a_jar_is_listed_once_by_an_instance_a_jar_could_have() {
        let line = |instance: &str| {
            let jar = Listed {
                socket: "/run/x/0123456789abcdef.sock".into(),
                instance: instance.into(),
                ..Listed::default()
            };
            serde_json::to_string(&jar).unwrap()
        };
        assert!(read(&format!("{0}\n{0}\nend 2\n", line("1f"))).is_err());
        let instance = |said: &str| {
            let mut jars = read(&format!("{}\nend 1\n", line(said))).unwrap();
            jars.remove(0).instance
        };
        assert_eq!(instance("00000000deadbeef"), "00000000deadbeef");
        for odd in ["\u{1b}[2J", "deadbeef\n", &"f".repeat(4096)] {
            assert_eq!(instance(odd), "", "{odd:?}");
        }
    }
}
