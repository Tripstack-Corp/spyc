//! The address of a host spyc isn't connected to, as far as this machine can
//! tell.
//!
//! That is what `ssh -G` says it would connect to, and a name there looked up. The
//! address of a connected one is its connection's own (`super::said`).
//!
//! `ssh -G` connects to nothing, though it runs what a `Match exec` in the user's
//! configuration names, as every `ssh` does. It is ended at a limit of time, or as
//! spyc ends ([`end_all`]). The wait for a name has a limit too: a look-up can't be
//! ended, so its thread is left to finish, a few at most. Through a proxy or a jump
//! host a name is looked up over there, so here it stays what `ssh` says.

use std::net::{IpAddr, ToSocketAddrs as _};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use super::Ssh;
use super::own_session::Place;
use super::said::parsed;

/// How long `ssh -G` has, and how long a look-up is waited for.
const WAIT: Duration = Duration::from_secs(5);
/// How often `ssh -G` is looked at.
const POLL: Duration = Duration::from_millis(10);
/// The most of its output that is read.
const MOST: u64 = 1 << 20;

/// The most look-ups under way at once, those no longer waited for among them.
const LOOK_UPS: usize = 16;
static UNDER_WAY: AtomicUsize = AtomicUsize::new(0);

/// Where `ssh` goes for a host: by its name, where it goes by one, cleaned as a row
/// shows it, and to the IP address, where that is known.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct At {
    pub name: Option<String>,
    pub ip: Option<IpAddr>,
}

/// As a test writes one: an address, or else a name.
#[cfg(test)]
impl From<&str> for At {
    fn from(text: &str) -> Self {
        let ip = parsed(text);
        let name = ip.is_none().then(|| text.to_string());
        Self { name, ip }
    }
}

/// The host an `alias` such as `me@web.example` names itself, whatever `ssh` makes of
/// it; `None` for a short name of the user's configuration and for a URI.
pub fn host_in(alias: &str) -> Option<&str> {
    let (_, host) = alias.rsplit_once('@')?;
    (!host.is_empty() && !alias.contains("://")).then_some(host)
}

/// [`host_in`] where that is a name and no IP address, as a row shows it.
pub fn name_in(alias: &str) -> Option<String> {
    let name = host_in(alias).filter(|host| parsed(host).is_none());
    name.map(spyc_jar::clean::shown_name)
}

/// Where `ssh` as the user runs it would connect to for `alias`; `None` when `ssh`
/// doesn't say.
pub fn of_alias(alias: &str) -> Option<At> {
    let ssh = Ssh::system(Ssh::this_users_control_dir());
    asked(&ssh, alias, WAIT, look_up)
}

/// [`of_alias`] by `ssh`, a name found by `look_up`, each given `wait`.
pub fn asked(
    ssh: &Ssh,
    alias: &str,
    wait: Duration,
    look_up: impl FnOnce(&str) -> Vec<IpAddr> + Send + 'static,
) -> Option<At> {
    let goes = Goes::read(&configured(ssh, alias, wait)?)?;
    if let Some(ip) = parsed(&goes.host) {
        return Some(At {
            name: None,
            ip: Some(ip),
        });
    }
    let found = (!goes.proxied).then(|| looked_up(&goes.host, wait, look_up));
    let mut found = found.into_iter().flatten();
    Some(At {
        name: Some(spyc_jar::clean::shown_name(&goes.host)),
        ip: found
            .find(|ip| goes.family.takes(ip))
            .map(|ip| ip.to_canonical()),
    })
}

/// The addresses of `name`, in the order the system gives them.
fn look_up(name: &str) -> Vec<IpAddr> {
    (name, 0)
        .to_socket_addrs()
        .into_iter()
        .flatten()
        .map(|at| at.ip())
        .collect()
}

/// The addresses `ssh` may connect to (`AddressFamily`).
#[derive(Clone, Copy)]
enum Family {
    Any,
    V4,
    V6,
}

impl Family {
    const fn takes(self, at: &IpAddr) -> bool {
        match self {
            Self::Any => true,
            Self::V4 => at.is_ipv4(),
            Self::V6 => at.is_ipv6(),
        }
    }
}

/// What `ssh -G` says of the way to a host.
struct Goes {
    host: String,
    proxied: bool,
    family: Family,
}

impl Goes {
    fn read(said: &str) -> Option<Self> {
        let value = |keyword: &str| {
            let mut lines = said.lines().filter_map(|line| line.split_once(' '));
            let (_, value) = lines.find(|(k, _)| k.eq_ignore_ascii_case(keyword))?;
            Some(value.trim()).filter(|v| !v.is_empty())
        };
        let through = |keyword| value(keyword).is_some_and(|v| !v.eq_ignore_ascii_case("none"));
        Some(Self {
            host: value("hostname")?.to_string(),
            proxied: through("proxyjump") || through("proxycommand"),
            family: match value("addressfamily") {
                Some("inet") => Family::V4,
                Some("inet6") => Family::V6,
                _ => Family::Any,
            },
        })
    }
}

/// What `ssh -G alias` prints; `None` when it hasn't ended within `wait`, and it is
/// ended then, with what it runs.
fn configured(ssh: &Ssh, alias: &str, wait: Duration) -> Option<String> {
    let (mut out, theirs) = crate::child_io::output().ok()?;
    let mut command = ssh.base_command();
    command
        .args(["-G", alias])
        .stdout(theirs)
        .stderr(Stdio::null());
    let _counted = Asking::one_more()?;
    // A master's place, so that a signal that ends spyc ends this too.
    let place = Place::take().ok()?;
    place.starts(&mut command);
    let child = crate::fork_lock::forking(|| command.spawn()).ok()?;
    let asking = place.lead(child);
    let until = Instant::now() + wait;
    while asking.alive() && Instant::now() < until && !ENDING.load(Ordering::SeqCst) {
        std::thread::sleep(POLL);
    }
    let answered = !asking.alive();
    asking.end();
    if !answered {
        return None;
    }
    let said = crate::child_io::written(&mut out, MOST).ok()?;
    Some(String::from_utf8_lossy(&said).into_owned())
}

/// Set as spyc ends: no `ssh -G` starts after it, and those that run are ended.
static ENDING: AtomicBool = AtomicBool::new(false);
/// How many `ssh -G` run or are about to.
static ASKING: AtomicUsize = AtomicUsize::new(0);
/// How long spyc's end waits for them: longer than one that won't go is given
/// before it is killed (`own_session`).
const END_WAIT: Duration = Duration::from_secs(3);

/// End every `ssh -G` that still runs, with what it runs, as spyc ends. The worker
/// that asked ends each.
pub fn end_all() {
    ENDING.store(true, Ordering::SeqCst);
    let until = Instant::now() + END_WAIT;
    while ASKING.load(Ordering::SeqCst) > 0 && Instant::now() < until {
        std::thread::sleep(POLL);
    }
}

/// One counted in [`ASKING`], until this drops.
struct Asking;

impl Asking {
    /// `None` once spyc is ending. Counted before that is looked at, as
    /// [`end_all`] looks at the count once it is set: one of the two sees the other.
    fn one_more() -> Option<Self> {
        ASKING.fetch_add(1, Ordering::SeqCst);
        let counted = Self;
        (!ENDING.load(Ordering::SeqCst)).then_some(counted)
    }
}

impl Drop for Asking {
    fn drop(&mut self) {
        ASKING.fetch_sub(1, Ordering::SeqCst);
    }
}

/// A look-up under way, until this drops.
struct UnderWay;

impl UnderWay {
    /// `None` with [`LOOK_UPS`] under way.
    fn one_more() -> Option<Self> {
        let begun = Self;
        let before = UNDER_WAY.fetch_add(1, Ordering::SeqCst);
        (before < LOOK_UPS).then_some(begun)
    }
}

impl Drop for UnderWay {
    fn drop(&mut self) {
        UNDER_WAY.fetch_sub(1, Ordering::SeqCst);
    }
}

/// What `look_up` finds for `name` within `wait`; nothing after it, or with too many
/// under way.
fn looked_up(
    name: &str,
    wait: Duration,
    look_up: impl FnOnce(&str) -> Vec<IpAddr> + Send + 'static,
) -> Vec<IpAddr> {
    let Some(under_way) = UnderWay::one_more() else {
        return Vec::new();
    };
    let (found, finds) = mpsc::channel();
    let name = name.to_string();
    let thread = crate::threads::refusable(std::thread::Builder::new());
    let started = thread.spawn(move || {
        let _under_way = under_way;
        let _ = found.send(look_up(&name));
    });
    if started.is_err() {
        return Vec::new();
    }
    finds.recv_timeout(wait).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: Duration = Duration::from_secs(60);

    /// An `ssh` that answers `-G` with `said`.
    fn ssh(dir: &std::path::Path, said: &str) -> Ssh {
        let program = dir.join("ssh");
        let text = dir.join("said");
        std::fs::write(&text, said).unwrap();
        let script = format!("#!/bin/sh\nexec cat '{}'\n", text.display());
        crate::fork_lock::write_program(&program, script).unwrap();
        Ssh {
            program,
            ..Ssh::system(dir.join("ctl"))
        }
    }

    /// What is said of a host for which `ssh -G` says `said`, each name at `found`.
    fn shown(said: &str, found: &[&str]) -> Option<String> {
        let dir = tempfile::tempdir().unwrap();
        let found: Vec<IpAddr> = found.iter().map(|at| at.parse().unwrap()).collect();
        let at = asked(&ssh(dir.path(), said), "box", LONG, move |_| found)?;
        let ip = at.ip.map(|ip| ip.to_string());
        Some(match (at.name, ip) {
            (Some(name), Some(ip)) => format!("{name} ({ip})"),
            (name, ip) => name.or(ip).unwrap_or_default(),
        })
    }

    /// An address in the configuration is the answer. A name is looked up, and the
    /// first address `ssh` may use taken; one not found is said alone.
    #[test]
    fn a_host_is_at_its_hostname_or_where_that_is_found() {
        let found = ["2001:db8::9", "192.0.2.9", "192.0.2.10"];
        let of = |said: &str| shown(said, &found);
        assert_eq!(of("hostname 192.0.2.31\n").as_deref(), Some("192.0.2.31"));
        let long = "hostname 2001:DB8:0:0::7\n";
        assert_eq!(of(long).as_deref(), Some("2001:db8::7"));
        let name = "user me\nhostname box.example\nproxycommand none\naddressfamily ";
        let any = of(&format!("{name}any\n"));
        assert_eq!(any.as_deref(), Some("box.example (2001:db8::9)"));
        let v4 = of(&format!("{name}inet\n"));
        assert_eq!(v4.as_deref(), Some("box.example (192.0.2.9)"));
        assert_eq!(shown(name, &[]).as_deref(), Some("box.example"));
        assert_eq!(of("user me\n"), None);
    }

    /// The host after the user is the name that was given; the last `@` is before it.
    #[test]
    fn a_name_is_read_from_an_alias_that_gives_one() {
        for (alias, host, name) in [
            ("me@web.example", Some("web.example"), Some("web.example")),
            (
                "me@corp@web.example",
                Some("web.example"),
                Some("web.example"),
            ),
            ("me@192.0.2.7", Some("192.0.2.7"), None),
            ("me@2001:db8::7", Some("2001:db8::7"), None),
            ("me@fe80::1%en0", Some("fe80::1%en0"), None),
            ("web", None, None),
            ("me@", None, None),
            ("ssh://me@web.example:2222", None, None),
        ] {
            assert_eq!(host_in(alias), host, "{alias}");
            assert_eq!(name_in(alias).as_deref(), name, "{alias}");
        }
        let shown = name_in("me@x\u{202e}y").expect("a name");
        assert!(!shown.chars().any(spyc_jar::clean::unseen), "{shown:?}");
    }

    /// A name behind a proxy isn't looked up here.
    #[test]
    fn a_name_behind_a_proxy_is_said_and_not_looked_up() {
        for proxy in ["proxyjump jump", "proxycommand nc %h %p"] {
            let said = format!("hostname inner\n{proxy}\n");
            assert_eq!(shown(&said, &["192.0.2.9"]).as_deref(), Some("inner"));
        }
    }

    /// A name's escapes are shown as text.
    #[test]
    fn a_hostname_with_escapes_is_shown_cleaned() {
        let shown = shown("hostname x\u{1b}[31m\u{202e}y\n", &[]).expect("a name");
        let acts = |c: char| c.is_control() || spyc_jar::clean::unseen(c);
        assert!(!shown.chars().any(acts), "{shown:?}");
        assert!(shown.contains("[31m"), "{shown:?}");
    }

    /// A look-up that never ends is left at the limit, and an `ssh -G` that never
    /// does is ended there.
    #[test]
    fn what_never_answers_is_given_up() {
        let (hold, held) = mpsc::channel::<()>();
        let never = move |_: &str| {
            let _ = held.recv();
            vec![IpAddr::from([192, 0, 2, 9])]
        };
        let found = looked_up("box.example", Duration::from_millis(200), never);
        assert_eq!(found, [] as [IpAddr; 0]);
        drop(hold);

        let dir = tempfile::tempdir().unwrap();
        let ssh = ssh(dir.path(), "");
        let noted = dir.path().join("pid");
        let note = format!("echo $$ > '{}'", noted.display());
        let script = format!("#!/bin/sh\n{note}\nexec sleep 600\n");
        crate::fork_lock::write_program(&ssh.program, script).unwrap();
        assert!(configured(&ssh, "box", Duration::from_secs(3)).is_none());
        let pid = std::fs::read_to_string(&noted).unwrap();
        assert!(!crate::running::runs(pid.trim().parse::<i32>().unwrap()));
    }
}
