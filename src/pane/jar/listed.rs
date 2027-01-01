//! This user's pane jars as one spyc tells another over `ssh`
//! (`spyc --jars-json`, #2182): a JSON object a line, then `end` and how many,
//! so a reply cut short is known for one. A host is asked by the build spyc put
//! there itself, so both ends are of one version (`remote::programs`).
//!
//! What a host says of its jars is data. Each line is read into [`Listed`],
//! nothing in it is shown before it is cleaned, and none of it says that a
//! program has gone: only what may be opened, which the take of the jar decides.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::owner_word::Read;
use super::place::{self, SocketState, socket_state};
use super::take;

/// How long one jar is given to describe itself.
const DESCRIBE: Duration = Duration::from_secs(1);

/// How long all of them are: the spyc that asked waits [`WAIT`], the way there and
/// back in it.
///
/// [`WAIT`]: crate::remote::programs::WAIT
const ALL: Duration = Duration::from_secs(8);

const _: () = assert!(ALL.as_secs() + DESCRIBE.as_secs() < crate::remote::programs::WAIT.as_secs());

/// How many are asked at once.
const AT_ONCE: usize = 16;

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
    /// The jar at `socket`, given `wait` to describe itself.
    fn at(socket: &Path, wait: Duration) -> Self {
        let at = socket.display().to_string();
        let Ok(fields) = place::describe_within(socket, wait) else {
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
    let jars = all_at(&place::sockets_in(&dir)?, DESCRIBE, ALL);
    for jar in &jars {
        println!("{}", serde_json::to_string(jar)?);
    }
    println!("end {}", jars.len());
    Ok(())
}

/// The jars at `sockets`, in their order, `each` given that long to answer. One that
/// isn't reached within `all` is listed as silent.
fn all_at(sockets: &[PathBuf], each: Duration, all: Duration) -> Vec<Listed> {
    let until = Instant::now() + all;
    let next = AtomicUsize::new(0);
    let jars = Mutex::new(Vec::new());
    let ask = || {
        while let place = next.fetch_add(1, Ordering::Relaxed)
            && let Some(socket) = sockets.get(place)
        {
            if matches!(
                socket_state(socket),
                SocketState::Stale | SocketState::Missing
            ) {
                continue;
            }
            let left = until.saturating_duration_since(Instant::now());
            let jar = Listed::at(socket, left.min(each));
            let mut jars = jars.lock().unwrap_or_else(PoisonError::into_inner);
            jars.push((place, jar));
        }
    };
    std::thread::scope(|threads| {
        for _ in 1..AT_ONCE.min(sockets.len()) {
            let thread = crate::threads::refusable(std::thread::Builder::new());
            // This thread asks too, so one refused only makes it slower.
            if thread.spawn_scoped(threads, ask).is_err() {
                break;
            }
        }
        ask();
    });
    let mut jars = jars.into_inner().unwrap_or_else(PoisonError::into_inner);
    jars.sort_by_key(|(place, _)| *place);
    jars.into_iter().map(|(_, jar)| jar).collect()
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
                Err("its answer was incomplete".into())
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
    Err("its answer was incomplete".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Jars that are there and give no answer are each listed: many are asked at
    /// once, and past the time for all none is waited for, with threads to be had
    /// or not.
    #[test]
    fn many_silent_jars_are_listed_in_time() {
        use crate::patience::{HANG_GUARD, Patience};
        /// Fewer than are asked at once.
        const TOGETHER: usize = 10;
        let dir = crate::pane::jar::test_dir::TestDir::new("jls");
        let jars = dir.path().join("jars");
        for dir in [dir.path(), &jars] {
            crate::state::private::make_dir(dir).unwrap();
        }
        let sockets: Vec<PathBuf> = (0..20)
            .map(|n| jars.join(format!("{n:016x}.sock")))
            .collect();
        let jar = |at| {
            let jar = std::os::unix::net::UnixListener::bind(at).unwrap();
            jar.set_nonblocking(true).unwrap();
            jar
        };
        let jars: Vec<_> = sockets.iter().map(jar).collect();
        let long = 2 * HANG_GUARD;
        for (all, refused) in [
            (long, false),
            (Duration::ZERO, false),
            (Duration::ZERO, true),
        ] {
            let asked = sockets.clone();
            let listing = std::thread::spawn(move || {
                let list = || all_at(&asked, long, all);
                if refused {
                    crate::threads::with_no_threads(list)
                } else {
                    list()
                }
            });
            // Each hangs up once so many have been asked, and none before.
            let mut held = Some(Vec::new());
            let mut patience = Patience::new("the jars to be listed");
            while !listing.is_finished() {
                for jar in jars.iter().filter(|_| all == long) {
                    if let (Ok((client, _)), Some(held)) = (jar.accept(), &mut held) {
                        held.push(client);
                    }
                }
                held = held.filter(|held| held.len() < TOGETHER);
                patience.tick(|| format!("asked at once: {:?}", held.as_ref().map(Vec::len)));
                std::thread::sleep(Duration::from_millis(1));
            }
            let listed = listing.join().unwrap();
            assert!(listed.iter().all(|jar| jar.silent));
            let at: Vec<PathBuf> = listed.iter().map(|jar| (&jar.socket).into()).collect();
            assert_eq!(at, sockets);
        }
    }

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
