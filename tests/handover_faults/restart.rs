//! #1991: `spyc attach` while a session is between spycs, the old one's MCP
//! socket removed by an upgrade in place and the new one's not yet bound,
//! never attaches the terminal there: a terminal attached then would type
//! into a spyc as it restarts. The old image is held at `upgrade.exec`
//! (`SPYC_PAUSE`), its jars let go and its socket removed, just before it
//! `exec`s the new one: the knobs reach it, as they never reach the new
//! image (#1793).

use super::*;

/// #1991: the session's spyc upgrades in place, held between its images.
/// `spyc attach`, run from the path the session runs from, which a newer
/// install has replaced, then gets no answer on that socket; its start time
/// still says the session is behind. It must not attach while the spyc
/// stands there: it waits for the new image, and attaches to it once it
/// runs.
#[test]
fn an_attach_while_the_session_is_between_spycs_waits_for_the_new_one() {
    let _turn = Turn::take();
    let mut u = Unreached::new(Gap::Restart);
    let mut at = u.attach_from(&u.installed);
    let client = at.pid();
    let seen = watch(&u.socket, &mut at, &[ASKED, WAITING]);
    let asked = seen == Seen::Said(ASKED);
    let seen = if asked {
        at.type_keys(b"y\r");
        watch(&u.socket, &mut at, &[WAITING])
    } else {
        seen
    };
    assert!(
        u.between_still(),
        "premise: the session's spyc stood between its images throughout"
    );
    assert_ne!(
        seen,
        Seen::Attached,
        "spyc attach attached its terminal while the session's spyc stood between its images, \
         its MCP socket gone (asked to upgrade: {asked}): {}",
        said(&at)
    );
    assert_ne!(
        seen,
        Seen::Ended,
        "spyc attach ended rather than wait for the new spyc: {}",
        said(&at)
    );
    assert_eq!(seen, Seen::Said(WAITING), "{}", said(&at));
    drop(u.gate.take());
    at.wait_drawn("alpha-files.txt");
    assert_eq!(
        pid_of(&u.socket, "owner_pid"),
        Some(client),
        "spyc attach drew the session but isn't its client"
    );
    assert_eq!(
        answered_pid(&u.socket, "program_pid"),
        u.own,
        "the upgrade in place kept the session's spyc's pid"
    );
    no_check_fired(&u.world, "after the attach");
}

/// What `spyc attach` says, words run together, while it waits for the
/// session's spyc: that it upgrades, by its own word, or that it may.
const WAITING: &str = "waiting";

/// What it asks before it upgrades the session's spyc.
const ASKED: &str = "Upgradeit?[Y/n]";

/// What it says when it ends unattached and the session may be upgrading.
const AGAIN: &str = "againinamoment";

/// What it says when the session ended and its tabs run on in their jars.
const RESTORE: &str = "`spyc-r`bringsitback";

/// How the session's spyc is out of reach at its MCP socket.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Gap {
    /// Upgrading in place, held at `upgrade.exec`: the old image removed
    /// the socket, and the new one isn't there to bind its own.
    Restart,
    /// Running on, its socket file removed (#2052).
    Lost,
    /// Reached and behind: the test's FIFO made, so that the upgrade an
    /// attach asks for is held at `upgrade.exec`.
    Offered,
}

/// A session `^d` made, its spyc run from a copy in the test's `bin/` that
/// a newer install has since replaced, and that spyc out of reach at its
/// MCP socket as its [`Gap`] says.
struct Unreached {
    /// The FIFO's write end, holding the old image at `upgrade.exec` until
    /// it is dropped.
    gate: Option<Gate>,
    world: World,
    installed: PathBuf,
    socket: PathBuf,
    name: String,
    own: i32,
}

impl Unreached {
    fn new(gap: Gap) -> Self {
        let mut world = World::new();
        // Its FIFO is made once the session runs (`SPYC_PAUSE_DIR`).
        std::fs::create_dir(world.root.join("sp")).unwrap();
        let fifo = world.root.join("sp/upgrade.exec");
        if gap != Gap::Lost {
            // `upgrade.left-loop` holds it only once a test makes its FIFO
            // (`left_loop`); so do `spyc attach`'s `look.2` and
            // `upgrade.connected`.
            world.spyc_pausing =
                Some("upgrade.left-loop,upgrade.exec,look.2,upgrade.connected".to_string());
        }
        CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
        let installed = install(&world, "bin");
        let (mut a, jars) = plain(&world, &installed, ("ha", "alpha"), Runs::Tabs, None);
        let before = running(&world, &[(a.pid(), jars)]);
        a.type_keys(b"\x04\x04");
        assert!(a.exit().success(), "the ^d failed: {}", a.tail());
        eventually(
            "the session's jar runs",
            || world.sessions().len() == 1,
            String::new,
        );
        let socket = world.sessions().remove(0);
        let own = answered_pid(&socket, "program_pid");
        let taken: Vec<PathBuf> = before.jars.keys().cloned().collect();
        wait_owned(&world, &taken, own);
        let name = socket.file_stem().unwrap().to_string_lossy().into_owned();
        // A newer install: another file at the path spyc runs from.
        let file = std::fs::File::open(&installed).unwrap();
        file.set_modified(std::time::SystemTime::now() + Duration::from_secs(3600))
            .unwrap();
        let mut gate = None;
        match gap {
            Gap::Restart => {
                mkfifo(&fifo);
                upgrade(&world, &name, own);
                eventually(
                    "the upgrading spyc stands at upgrade.exec",
                    || {
                        gate = gate.take().or_else(|| opened_to_write(&fifo));
                        gate.is_some()
                    },
                    || log_of(&world, own),
                );
            }
            Gap::Lost => {
                std::fs::remove_file(world.state().join(format!("spyc/mcp-{own}.sock")))
                    .expect("the live spyc's MCP socket");
            }
            Gap::Offered => mkfifo(&fifo),
        }
        let unreached = Self {
            gate,
            world,
            installed,
            socket,
            name,
            own,
        };
        assert!(
            alive(own) && unreached.mcp().exists() == (gap == Gap::Offered),
            "premise: the session's spyc runs, its MCP socket gone unless offered an upgrade"
        );
        unreached
    }

    /// The FIFO that holds the session's spyc at `upgrade.left-loop` once
    /// its loop has ended, its MCP socket still bound and answering nothing,
    /// made before it gets there.
    fn left_loop(&self) -> PathBuf {
        let fifo = self.world.root.join("sp/upgrade.left-loop");
        mkfifo(&fifo);
        fifo
    }

    /// Hold the session's spyc at `upgrade.left-loop` (its FIFO made by
    /// [`Self::left_loop`]): the gate's write end, which lets it go once
    /// dropped.
    fn hold_left_loop(&self, fifo: &Path) -> Gate {
        let mut held = None;
        eventually(
            "the upgrading spyc has left its loop, its socket not yet removed",
            || {
                held = held.take().or_else(|| opened_to_write(fifo));
                held.is_some()
            },
            || log_of(&self.world, self.own),
        );
        held.expect("the wait ends once the FIFO is open")
    }

    /// Wait for the session's spyc to stand at `upgrade.exec`, and hold it.
    fn hold(&mut self) {
        let fifo = self.world.root.join("sp/upgrade.exec");
        let gate = &mut self.gate;
        eventually(
            "the upgrading spyc stands at upgrade.exec",
            || {
                *gate = gate.take().or_else(|| opened_to_write(&fifo));
                gate.is_some()
            },
            || log_of(&self.world, self.own),
        );
    }

    /// Let the spyc held at `upgrade.exec` go into its new image, held
    /// before it binds by a wrapper put where it runs from: the wrapper's
    /// FIFO's write end, which lets it go once dropped.
    #[cfg(target_os = "linux")]
    fn exec_unbound(&mut self) -> Gate {
        let real = self.installed.with_file_name("spyc.real");
        std::fs::rename(&self.installed, &real).unwrap();
        let bind = self.world.root.join("sp/new.bind");
        mkfifo(&bind);
        write_program(
            &self.installed,
            format!(
                "#!/bin/sh\nread _ < '{}'\nexec '{}' \"$@\"\n",
                bind.display(),
                real.display()
            ),
        )
        .unwrap();
        drop(self.gate.take());
        let mut held = None;
        eventually(
            "the new image stands in its wrapper, unbound",
            || {
                held = held.take().or_else(|| opened_to_write(&bind));
                held.is_some()
            },
            || log_of(&self.world, self.own),
        );
        held.expect("the wait ends once the FIFO is open")
    }

    /// Whether the session's spyc stands between its images with its new
    /// one unbound: its pid runs, its jar names it and holds no exit, and
    /// no MCP socket is there.
    #[cfg(target_os = "linux")]
    fn unbound(&self) -> bool {
        alive(self.own)
            && !self.mcp().exists()
            && pid_of(&self.socket, "program_pid") == Some(self.own)
            && described(&self.socket, "exit").is_none()
    }

    fn mcp(&self) -> PathBuf {
        self.world
            .state()
            .join(format!("spyc/mcp-{}.sock", self.own))
    }

    /// What the session's spyc leaves in spyc's state to say it restarts.
    fn marker(&self) -> PathBuf {
        self.world
            .state()
            .join(format!("spyc/mcp-{}.restarting", self.own))
    }

    /// Take away the word the session's spyc left that it restarts, held at
    /// `upgrade.exec`: as a spyc that leaves none (3.0.0) looks, whose
    /// restart nothing tells from a lost socket.
    fn unmark(&self) {
        if let Err(e) = std::fs::remove_file(self.marker()) {
            assert_eq!(e.kind(), std::io::ErrorKind::NotFound, "{e}");
        }
    }

    /// Whether the session's spyc still stands between its images: alive,
    /// held at `upgrade.exec`, its MCP socket absent.
    fn between_still(&self) -> bool {
        self.gate.is_some() && alive(self.own) && !self.mcp().exists()
    }

    /// `spyc attach` of the session, run from `exe`, each with a home of
    /// its own.
    fn attach_from(&self, exe: &Path) -> Spyc {
        self.attach_with(exe, &[])
    }

    /// The same with `-d`, which takes the session from another terminal.
    fn take_from(&self, exe: &Path) -> Spyc {
        self.attach_with(exe, &["-d"])
    }

    fn attach_with(&self, exe: &Path, flags: &[&str]) -> Spyc {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static HOMES: AtomicUsize = AtomicUsize::new(0);
        let n = HOMES.fetch_add(1, Ordering::Relaxed);
        let home = self.world.home(&format!("attach-home-{n}"), 0);
        Spyc::start(
            &self.world,
            exe,
            (&home, &self.world.root),
            &[&["attach", self.name.as_str()][..], flags].concat(),
            None,
        )
    }
}

/// Ask the spyc `own` of the session `name` to upgrade in place, as
/// another hand would, and see it accept.
fn upgrade(world: &World, name: &str, own: i32) {
    let token = std::fs::read_to_string(world.state().join("spyc/jar-tokens").join(name))
        .expect("the session's token");
    let reply = ask_spyc(
        world,
        own,
        "spyc/upgrade",
        serde_json::json!({ "token": token.trim() }),
    );
    assert!(
        reply.get("error").is_none(),
        "the upgrade was refused: {reply}"
    );
}

/// Send `sig` to the process `pid`, one of the test's own.
fn signal(pid: i32, sig: rustix::process::Signal) {
    let pid = rustix::process::Pid::from_raw(pid).expect("a test process's pid");
    rustix::process::kill_process(pid, sig).expect("signal a test process");
}

/// Stop the process `pid`, one of the test's own, and on Linux wait until
/// `/proc` shows it stopped. While its STOP is still pending, a signal sent
/// after it can act first: Linux takes a pending TERM (15) before a pending
/// STOP (19). On macOS, which has no `/proc`, it only sends the STOP.
fn stop(pid: i32) {
    signal(pid, rustix::process::Signal::STOP);
    #[cfg(target_os = "linux")]
    eventually(
        &format!("process {pid} is stopped"),
        || {
            std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
                stat.rsplit_once(')')
                    .is_some_and(|(_, rest)| rest.trim_start().starts_with(['T', 't']))
            })
        },
        String::new,
    );
}

/// Make the FIFO `fifo`.
fn mkfifo(fifo: &Path) {
    let made = std::process::Command::new(crate::fork_lock::tool("mkfifo"))
        .arg(fifo)
        .fork_status()
        .unwrap();
    assert!(made.success(), "mkfifo {}", fifo.display());
}

/// A copy of this build's spyc and spyc-jar in `dir` under the test's root.
fn install(world: &World, dir: &str) -> PathBuf {
    let bin = world.root.join(dir);
    std::fs::create_dir(&bin).unwrap();
    let installed = bin.join("spyc");
    copy_program(env!("CARGO_BIN_EXE_spyc"), &installed).unwrap();
    copy_program(env!("CARGO_BIN_EXE_spyc-jar"), bin.join("spyc-jar")).unwrap();
    let _ = std::process::Command::new(&installed)
        .arg("--version")
        .fork_output();
    installed
}

/// What `spyc attach` was seen to do.
#[derive(Debug, PartialEq, Eq)]
enum Seen {
    /// It is the session's client.
    Attached,
    /// It ended.
    Ended,
    /// It said this.
    Said(&'static str),
    /// The client it was to leave be is no longer the session's.
    TookOver,
}

/// What `spyc attach` `at` does first, of attaching to the session at
/// `socket`, ending, or saying one of `says`: waited for under the hang
/// guard ([`eventually`]), never decided by a clock, and judged by the
/// caller. Ended, what it showed is read to its end first (#1493).
fn watch(socket: &Path, at: &mut Spyc, says: &[&'static str]) -> Seen {
    watch_keeping(socket, at, says, None)
}

/// [`watch`], with `kept`, when there is one, the session's client to
/// leave be: once it has ended, or another is the client, that is seen
/// first.
fn watch_keeping(
    socket: &Path,
    at: &mut Spyc,
    says: &[&'static str],
    mut kept: Option<&mut Spyc>,
) -> Seen {
    let client = at.pid();
    let shown = Arc::clone(&at.seen);
    let mut seen = None;
    eventually(
        "spyc attach attaches, ends, or says what the test looks for",
        || {
            let owner = pid_of(socket, "owner_pid");
            let lost = kept.as_mut().is_some_and(|k| {
                k.child.try_wait().unwrap().is_some()
                    || owner.is_some_and(|o| o != k.pid() && o != client)
            });
            seen = if owner == Some(client) {
                Some(Seen::Attached)
            } else if lost {
                Some(Seen::TookOver)
            } else if at.child.try_wait().unwrap().is_some() {
                Some(Seen::Ended)
            } else {
                let now = squeezed(&at.text());
                says.iter()
                    .copied()
                    .find(|s| now.contains(s))
                    .map(Seen::Said)
            };
            seen.is_some()
        },
        || squeezed(&String::from_utf8_lossy(&shown.lock().unwrap())),
    );
    let seen = seen.expect("the wait ends once something is seen");
    if seen == Seen::Ended {
        at.read_to_end();
    }
    seen
}

/// The last of what `at` showed, words run together.
fn said(at: &Spyc) -> String {
    let s = squeezed(&at.text());
    let n = s.len().saturating_sub(600);
    let n = (n..s.len()).find(|&i| s.is_char_boundary(i)).unwrap_or(0);
    s[n..].to_string()
}

/// #1991: the wait for the session's spyc runs out with it still between
/// its images, its jar running it and its MCP socket gone. `spyc attach`
/// then attaches nothing and asks nothing, since a prompt answered `n`
/// would attach the terminal mid-restart: it ends, saying to attach again
/// in a moment. Answered `n` should it ask. The spyc left no word that it
/// restarts ([`Unreached::unmark`]), so the clock bounds the wait.
#[test]
fn an_attach_whose_wait_runs_out_attaches_nothing_and_asks_nothing() {
    let _turn = Turn::take();
    let u = Unreached::new(Gap::Restart);
    u.unmark();
    let mut at = u.attach_from(&u.installed);
    let seen = watch(&u.socket, &mut at, &[ASKED]);
    let asked = seen == Seen::Said(ASKED);
    let seen = if asked {
        at.type_keys(b"n\r");
        watch(&u.socket, &mut at, &[])
    } else {
        seen
    };
    assert!(
        u.between_still(),
        "premise: the session's spyc stood between its images throughout"
    );
    assert_ne!(
        seen,
        Seen::Attached,
        "spyc attach attached its terminal while the session's spyc stood between its images \
         (asked to upgrade: {asked}): {}",
        said(&at)
    );
    assert!(
        !asked,
        "spyc attach asked to upgrade a spyc it couldn't reach: {}",
        said(&at)
    );
    assert_eq!(seen, Seen::Ended, "{}", said(&at));
    assert!(said(&at).contains(AGAIN), "{}", said(&at));
}

/// #1991: `spyc attach` from another install than the session's spyc runs
/// from, which it never offers to upgrade, attaches nothing while that
/// spyc stands between its images either: it waits for it, and attaches to
/// it once it runs.
#[test]
fn an_attach_from_another_install_waits_for_a_restart_too() {
    let _turn = Turn::take();
    let mut u = Unreached::new(Gap::Restart);
    let other = install(&u.world, "bin2");
    let mut at = u.attach_from(&other);
    let client = at.pid();
    let seen = watch(&u.socket, &mut at, &[WAITING]);
    assert!(
        u.between_still(),
        "premise: the session's spyc stood between its images"
    );
    assert_eq!(
        seen,
        Seen::Said(WAITING),
        "spyc attach from another install didn't wait for the session's spyc between its \
         images: {}",
        said(&at)
    );
    drop(u.gate.take());
    at.wait_drawn("alpha-files.txt");
    assert_eq!(
        pid_of(&u.socket, "owner_pid"),
        Some(client),
        "spyc attach drew the session but isn't its client"
    );
    no_check_fired(&u.world, "after the attach");
}

/// #1991: a session's spyc that runs on with its MCP socket gone (#2052)
/// can't be told by `spyc attach` from one between its images, so it never
/// says the spyc is restarting: it says it can't be reached at its socket
/// and may be restarting. It attaches nothing and leaves the spyc running.
#[test]
fn a_spyc_that_lost_its_socket_isnt_said_to_be_restarting() {
    let _turn = Turn::take();
    let u = Unreached::new(Gap::Lost);
    let mut at = u.attach_from(&u.installed);
    let seen = watch(&u.socket, &mut at, &[ASKED]);
    let seen = if seen == Seen::Said(ASKED) {
        at.type_keys(b"y\r");
        watch(&u.socket, &mut at, &[])
    } else {
        seen
    };
    let shown = squeezed(&at.text());
    assert!(
        !shown.contains("isupgrading"),
        "spyc attach said a spyc that runs on is restarting: {}",
        said(&at)
    );
    assert!(
        shown.contains("can'tbereachedatitsMCPsocket") && shown.contains("mayberestarting"),
        "{}",
        said(&at)
    );
    assert_ne!(seen, Seen::Attached, "{}", said(&at));
    assert!(alive(u.own), "the session's spyc ended");
}

/// #1991: the wait for a session's spyc between its images that left no word
/// that it restarts ([`Unreached::unmark`]) is bounded: held there, `spyc
/// attach` ends unattached, saying to attach again in a moment. Answered `y`
/// should it ask. A wait with no bound runs into the hang guard.
#[test]
fn the_wait_for_a_spyc_that_left_no_word_it_restarts_is_bounded() {
    let _turn = Turn::take();
    let u = Unreached::new(Gap::Restart);
    u.unmark();
    let mut at = u.attach_from(&u.installed);
    let seen = watch(&u.socket, &mut at, &[ASKED]);
    let seen = if seen == Seen::Said(ASKED) {
        at.type_keys(b"y\r");
        watch(&u.socket, &mut at, &[])
    } else {
        seen
    };
    assert_eq!(
        seen,
        Seen::Ended,
        "spyc attach didn't end while the session's spyc stood between its images: {}",
        said(&at)
    );
    assert!(said(&at).contains(AGAIN), "{}", said(&at));
}

/// #1991: the session's spyc dies while `spyc attach` waits for it between
/// its images. Its jar's exit ends the wait, not the clock: `spyc attach`
/// asks nothing and ends, never saying the session may be upgrading.
#[test]
fn a_death_during_the_wait_ends_it_by_the_jar() {
    let _turn = Turn::take();
    let u = Unreached::new(Gap::Restart);
    let mut at = u.attach_from(&u.installed);
    let first = watch(&u.socket, &mut at, &[WAITING, ASKED]);
    assert_eq!(first, Seen::Said(WAITING), "{}", said(&at));
    let pid = rustix::process::Pid::from_raw(u.own).unwrap();
    rustix::process::kill_process(pid, rustix::process::Signal::KILL).unwrap();
    let next = watch(&u.socket, &mut at, &[ASKED]);
    assert_ne!(
        next,
        Seen::Said(ASKED),
        "spyc attach asked to upgrade a spyc that died: {}",
        said(&at)
    );
    assert!(
        !said(&at).contains(AGAIN),
        "the death was found by the clock, not the jar: {}",
        said(&at)
    );
}

/// #2273: the same for the upgrade `spyc attach` asked for: the spyc dies
/// between its images, its word that it restarts left behind it, and the
/// wait for the new one ends by the jar.
#[test]
fn a_death_during_the_upgrade_it_asked_for_ends_the_wait() {
    let _turn = Turn::take();
    let mut u = Unreached::new(Gap::Offered);
    let mut at = u.attach_from(&u.installed);
    let offered = watch(&u.socket, &mut at, &[ASKED]);
    assert_eq!(offered, Seen::Said(ASKED), "{}", said(&at));
    at.type_keys(b"y\r");
    u.hold();
    let waits = watch(&u.socket, &mut at, &[WAITING]);
    assert_eq!(waits, Seen::Said(WAITING), "{}", said(&at));
    signal(u.own, rustix::process::Signal::KILL);
    at.exit();
    assert!(u.marker().exists(), "premise: the dead spyc left its word");
    assert!(
        !said(&at).contains(AGAIN),
        "the death was found by the clock, not the jar: {}",
        said(&at)
    );
}

/// #1991: `spyc attach` asks the session's spyc to upgrade, which accepts,
/// and the new image doesn't show within the wait: the spyc is held between
/// its images, its jar running it. `spyc attach` then attaches nothing,
/// since a terminal attached there would type into a spyc as it restarts:
/// it ends, saying to attach again in a moment. The spyc left no word that
/// it restarts ([`Unreached::unmark`]).
#[test]
fn an_accepted_upgrade_whose_new_spyc_doesnt_show_attaches_nothing() {
    let _turn = Turn::take();
    let mut u = Unreached::new(Gap::Offered);
    let mut at = u.attach_from(&u.installed);
    let offered = watch(&u.socket, &mut at, &[ASKED]);
    assert_eq!(offered, Seen::Said(ASKED), "{}", said(&at));
    at.type_keys(b"y\r");
    u.hold();
    u.unmark();
    let seen = watch(&u.socket, &mut at, &[]);
    assert!(
        u.between_still(),
        "premise: the session's spyc stood between its images throughout"
    );
    assert_ne!(
        seen,
        Seen::Attached,
        "spyc attach attached its terminal while the spyc whose upgrade it asked for stood \
         between its images: {}",
        said(&at)
    );
    assert_eq!(seen, Seen::Ended, "{}", said(&at));
    assert!(said(&at).contains(AGAIN), "{}", said(&at));
}

/// #1991: `spyc attach` reached the session's spyc, found it behind and asks
/// whether to upgrade it; meanwhile another hand upgrades it, and it stands
/// between its images. Answered `n`, `spyc attach` looks again just before it
/// attaches, and while the spyc stands there it attaches nothing: it waits,
/// then ends, saying to attach again in a moment, the spyc having left no
/// word that it restarts ([`Unreached::unmark`]).
#[test]
fn an_attach_answered_n_as_the_session_went_between_spycs_attaches_nothing() {
    let _turn = Turn::take();
    let mut u = Unreached::new(Gap::Offered);
    let mut at = u.attach_from(&u.installed);
    let offered = watch(&u.socket, &mut at, &[ASKED]);
    assert_eq!(offered, Seen::Said(ASKED), "{}", said(&at));
    upgrade(&u.world, &u.name, u.own);
    u.hold();
    u.unmark();
    at.type_keys(b"n\r");
    let seen = watch(&u.socket, &mut at, &[]);
    assert!(
        u.between_still(),
        "premise: the session's spyc stood between its images throughout"
    );
    assert_ne!(
        seen,
        Seen::Attached,
        "answered n once the session's spyc stood between its images, spyc attach attached \
         its terminal there: {}",
        said(&at)
    );
    assert_eq!(seen, Seen::Ended, "{}", said(&at));
    let shown = squeezed(&at.text());
    assert!(
        shown.contains(WAITING) && shown.contains(AGAIN),
        "spyc attach didn't wait for the session's spyc, or ended without saying to attach \
         again: {}",
        said(&at)
    );
}

/// #1991: `spyc attach` reached the session's spyc, then waits for the client attached
/// elsewhere to let go; meanwhile the session upgrades, and its spyc stands between its
/// images. Once the client has gone, `spyc attach` looks again before it attaches: it
/// waits for the new image, and attaches to it once it runs. Linux only: the test tells
/// that the client's TERM is pending from `/proc`. On macOS the look just before
/// attaching, which closes this window and the question's, is covered by
/// `an_attach_answered_n_as_the_session_went_between_spycs_attaches_nothing`.
#[cfg(target_os = "linux")]
#[test]
fn an_attach_that_took_a_client_over_as_the_session_went_between_spycs_waits_for_the_new_one() {
    use rustix::process::Signal;
    let _turn = Turn::take();
    let mut u = Unreached::new(Gap::Offered);
    let other = install(&u.world, "bin2");
    let x = u.attach_from(&other);
    x.wait_drawn("alpha-files.txt");
    let xp = x.pid();
    eventually(
        "the first terminal is the client",
        || pid_of(&u.socket, "owner_pid") == Some(xp),
        String::new,
    );
    stop(xp);
    let mut at = u.take_from(&other);
    let client = at.pid();
    eventually(
        "spyc attach has told the attached terminal to go",
        || squeezed(&at.text()).contains("takingitover") && term_pending(xp),
        || said(&at),
    );
    stop(client);
    upgrade(&u.world, &u.name, u.own);
    u.hold();
    signal(xp, Signal::CONT);
    eventually(
        "the first terminal lets go",
        || pid_of(&u.socket, "owner_pid") != Some(xp),
        String::new,
    );
    signal(client, Signal::CONT);
    let seen = watch(&u.socket, &mut at, &[WAITING]);
    assert!(
        u.between_still(),
        "premise: the session's spyc stood between its images throughout"
    );
    assert_ne!(
        seen,
        Seen::Attached,
        "spyc attach took the attached terminal over and attached to the session while its \
         spyc stood between its images: {}",
        said(&at)
    );
    assert_eq!(seen, Seen::Said(WAITING), "{}", said(&at));
    drop(u.gate.take());
    at.wait_drawn("alpha-files.txt");
    assert_eq!(
        pid_of(&u.socket, "owner_pid"),
        Some(client),
        "spyc attach drew the session but isn't its client"
    );
}

/// Whether the process `pid` has a SIGTERM pending (Linux `/proc`).
#[cfg(target_os = "linux")]
fn term_pending(pid: i32) -> bool {
    let term = 1u64 << (rustix::process::Signal::TERM.as_raw() - 1);
    std::fs::read_to_string(format!("/proc/{pid}/status")).is_ok_and(|status| {
        status.lines().any(|line| {
            (line.starts_with("ShdPnd:") || line.starts_with("SigPnd:"))
                && line
                    .split_whitespace()
                    .nth(1)
                    .and_then(|mask| u64::from_str_radix(mask, 16).ok())
                    .is_some_and(|mask| mask & term != 0)
        })
    })
}

/// #1991: a terminal is attached, and the session's spyc loses its MCP socket
/// (#2052). Another `spyc attach`, from another install or the session's own,
/// waits for the spyc and ends when the wait runs out: it never takes the
/// attached terminal over, which would leave the session with no client at
/// all.
#[test]
fn an_attach_whose_wait_runs_out_leaves_the_attached_client_be() {
    let _turn = Turn::take();
    let u = Unreached::new(Gap::Offered);
    let other = install(&u.world, "bin2");
    let x = u.attach_from(&other);
    x.wait_drawn("alpha-files.txt");
    let xp = x.pid();
    eventually(
        "the first terminal is the client",
        || pid_of(&u.socket, "owner_pid") == Some(xp),
        String::new,
    );
    std::fs::remove_file(u.mcp()).expect("the live spyc's MCP socket");
    // With no `-d` it is told who has the session, not that a wait ran out.
    let mut at = u.attach_from(&other);
    assert_eq!(watch(&u.socket, &mut at, &[]), Seen::Ended, "{}", said(&at));
    let left = squeezed("is attached in another terminal");
    assert!(said(&at).contains(&left), "{}", said(&at));
    for exe in [&other, &u.installed] {
        let mut at = u.take_from(exe);
        let seen = watch(&u.socket, &mut at, &[ASKED]);
        let seen = if seen == Seen::Said(ASKED) {
            at.type_keys(b"y\r");
            watch(&u.socket, &mut at, &[])
        } else {
            seen
        };
        assert_eq!(seen, Seen::Ended, "from {}: {}", exe.display(), said(&at));
        assert_eq!(
            pid_of(&u.socket, "owner_pid"),
            Some(xp),
            "spyc attach from {}, whose wait ran out, took the attached terminal over: {}",
            exe.display(),
            said(&at)
        );
    }
}

/// #1991: the session's spyc has `exec`ed its new image, which hasn't bound
/// its MCP socket: a wrapper at the path it runs from holds it before the
/// real spyc starts, and no word is left that it restarts
/// ([`Unreached::unmark`]). `spyc attach` waits, attaches nothing, and ends,
/// saying to attach again in a moment; once the new spyc runs, an attach gets
/// in.
#[test]
fn an_attach_after_the_exec_before_the_bind_attaches_nothing() {
    let _turn = Turn::take();
    let mut u = Unreached::new(Gap::Restart);
    let other = install(&u.world, "bin2");
    let real = u.installed.with_file_name("spyc.real");
    std::fs::rename(&u.installed, &real).unwrap();
    let bind = u.world.root.join("sp/new.bind");
    mkfifo(&bind);
    write_program(
        &u.installed,
        format!(
            "#!/bin/sh\nread _ < {}\nexec {} \"$@\"\n",
            bind.display(),
            real.display()
        ),
    )
    .unwrap();
    drop(u.gate.take());
    let mut held = None;
    eventually(
        "the new image stands in its wrapper, unbound",
        || {
            held = held.take().or_else(|| opened_to_write(&bind));
            held.is_some()
        },
        || log_of(&u.world, u.own),
    );
    let runs = |u: &Unreached| {
        alive(u.own)
            && !u.mcp().exists()
            && pid_of(&u.socket, "program_pid") == Some(u.own)
            && described(&u.socket, "exit").is_none()
    };
    assert!(
        runs(&u),
        "premise: the spyc's pid runs, its jar naming it with no exit, and no MCP socket"
    );
    u.unmark();
    let mut at = u.attach_from(&other);
    let seen = watch(&u.socket, &mut at, &[]);
    assert!(runs(&u), "premise: the new image stood unbound throughout");
    assert_ne!(
        seen,
        Seen::Attached,
        "spyc attach attached after the exec, before the new spyc bound its socket: {}",
        said(&at)
    );
    assert_eq!(seen, Seen::Ended, "{}", said(&at));
    assert!(said(&at).contains(AGAIN), "{}", said(&at));
    drop(held.take());
    let again = u.attach_from(&other);
    again.wait_drawn("alpha-files.txt");
    assert_eq!(
        pid_of(&u.socket, "owner_pid"),
        Some(again.pid()),
        "an attach once the new spyc ran drew the session but isn't its client"
    );
}

/// #1991: the session's spyc's `exec` of its new image fails, the binary
/// gone, while `spyc attach` waits for it. The spyc ends and its tabs run on
/// in their jars: `spyc attach` ends unattached and says that `spyc -r`
/// brings the session back.
#[test]
fn an_attach_to_a_session_whose_exec_failed_names_spyc_r() {
    let _turn = Turn::take();
    let mut u = Unreached::new(Gap::Restart);
    let other = install(&u.world, "bin2");
    let mut at = u.attach_from(&other);
    let first = watch(&u.socket, &mut at, &[WAITING]);
    assert_eq!(first, Seen::Said(WAITING), "{}", said(&at));
    std::fs::remove_file(&u.installed).expect("the session's spyc's binary");
    drop(u.gate.take());
    let seen = watch(&u.socket, &mut at, &[]);
    assert_ne!(seen, Seen::Attached, "{}", said(&at));
    assert_eq!(seen, Seen::Ended, "{}", said(&at));
    assert!(
        squeezed(&at.text()).contains(RESTORE),
        "spyc attach ended without saying that the session's tabs run on and \
         `spyc -r` brings them back: {}",
        said(&at)
    );
}

/// #1991: `spyc attach`, answered `n` as the session went between its
/// images, waits for the new spyc just before it attaches; meanwhile
/// another terminal attaches to the new one, and stays the session's client as
/// `spyc attach` goes on: with `flags`, what it did, itself and that terminal.
/// Its stop only pins the order.
fn attached_during_the_last_wait(u: &mut Unreached, flags: &[&str]) -> (Seen, Spyc, Spyc) {
    use rustix::process::Signal;
    let other = install(&u.world, "bin2");
    let mut at = u.attach_with(&u.installed, flags);
    let client = at.pid();
    let offered = watch(&u.socket, &mut at, &[ASKED]);
    assert_eq!(offered, Seen::Said(ASKED), "{}", said(&at));
    upgrade(&u.world, &u.name, u.own);
    u.hold();
    at.type_keys(b"n\r");
    let waiting = watch(&u.socket, &mut at, &[WAITING]);
    assert_eq!(waiting, Seen::Said(WAITING), "{}", said(&at));
    stop(client);
    drop(u.gate.take());
    let x = u.attach_from(&other);
    x.wait_drawn("alpha-files.txt");
    let xp = x.pid();
    eventually(
        "the other terminal is the client",
        || pid_of(&u.socket, "owner_pid") == Some(xp),
        String::new,
    );
    signal(client, Signal::CONT);
    let seen = watch(&u.socket, &mut at, &[]);
    (seen, at, x)
}

/// With `-d` it takes that terminal's session, as it takes any client's, and
/// attaches.
#[test]
fn a_client_attached_during_the_last_wait_is_taken_over_with_the_flag() {
    let _turn = Turn::take();
    let mut u = Unreached::new(Gap::Offered);
    let (seen, at, _x) = attached_during_the_last_wait(&mut u, &["-d"]);
    assert_eq!(
        seen,
        Seen::Attached,
        "spyc attach didn't take over the terminal that attached while it waited: {}",
        said(&at)
    );
}

/// With no flag that terminal keeps the session: it is looked for after the
/// wait too, not only at the start.
#[test]
fn a_client_attached_during_the_last_wait_is_left_be_with_no_flag() {
    let _turn = Turn::take();
    let mut u = Unreached::new(Gap::Offered);
    let (seen, at, x) = attached_during_the_last_wait(&mut u, &[]);
    assert_left_to(&u, seen, &at, &x);
}

/// `at`, with no flag, left the session to the terminal `x`, and by its own
/// look.
fn assert_left_to(u: &Unreached, seen: Seen, at: &Spyc, x: &Spyc) {
    assert_eq!(seen, Seen::Ended, "{}", said(at));
    assert_eq!(pid_of(&u.socket, "owner_pid"), Some(x.pid()));
    // Its own look's words, not those of the jar's refusal of a second owner,
    // which comes once the tabs' SSH agent has moved.
    let wanted = format!(
        "{0} is attached in another terminal, or one whose link hangs: `spyc attach -d {0}`",
        u.name
    );
    assert!(said(at).contains(&squeezed(&wanted)), "{}", said(at));
}

/// `spyc attach` asks whether to upgrade the session's spyc; meanwhile another
/// terminal attaches, and stays the session's client as the question is answered
/// `n`: with `flags`, what it did, itself and that terminal.
fn attached_during_the_question(u: &Unreached, flags: &[&str]) -> (Seen, Spyc, Spyc) {
    let other = install(&u.world, "bin2");
    let mut at = u.attach_with(&u.installed, flags);
    let offered = watch(&u.socket, &mut at, &[ASKED]);
    assert_eq!(offered, Seen::Said(ASKED), "{}", said(&at));
    let x = u.attach_from(&other);
    x.wait_drawn("alpha-files.txt");
    let xp = x.pid();
    eventually(
        "the other terminal is the client",
        || pid_of(&u.socket, "owner_pid") == Some(xp),
        String::new,
    );
    at.type_keys(b"n\r");
    let seen = watch(&u.socket, &mut at, &[]);
    (seen, at, x)
}

/// A session is looked at again once the question is answered, though its spyc
/// never went: with `-d` a terminal that attached meanwhile is taken over.
#[test]
fn a_client_attached_during_the_question_is_taken_over_with_the_flag() {
    let _turn = Turn::take();
    let u = Unreached::new(Gap::Offered);
    let (seen, at, _x) = attached_during_the_question(&u, &["-d"]);
    assert_eq!(seen, Seen::Attached, "{}", said(&at));
}

/// With no flag that terminal keeps it.
#[test]
fn a_client_attached_during_the_question_is_left_be_with_no_flag() {
    let _turn = Turn::take();
    let u = Unreached::new(Gap::Offered);
    let (seen, at, x) = attached_during_the_question(&u, &[]);
    assert_left_to(&u, seen, &at, &x);
}

/// #1991: `spyc attach` reached the session's spyc and asks whether to
/// upgrade it; meanwhile another hand upgrades it, and its loop ends, its MCP
/// socket still bound until `finish` removes it (held at
/// `upgrade.left-loop`). Answered `n`, `spyc attach` looks again just before
/// it attaches, and the spyc answers nothing: no answer is no pass, and it
/// waits, never attaching to a spyc on its way out.
#[test]
fn a_last_look_the_spyc_doesnt_answer_attaches_nothing() {
    let _turn = Turn::take();
    let mut u = Unreached::new(Gap::Offered);
    let left = u.left_loop();
    let mut at = u.attach_from(&u.installed);
    let offered = watch(&u.socket, &mut at, &[ASKED]);
    assert_eq!(offered, Seen::Said(ASKED), "{}", said(&at));
    upgrade(&u.world, &u.name, u.own);
    let held = u.hold_left_loop(&left);
    assert!(
        alive(u.own) && u.mcp().exists(),
        "premise: the session's spyc runs, its loop ended, its MCP socket still there"
    );
    at.type_keys(b"n\r");
    let seen = watch(&u.socket, &mut at, &[WAITING]);
    let still = alive(u.own) && u.mcp().exists();
    drop(held);
    u.hold();
    drop(u.gate.take());
    assert!(
        still,
        "premise: the session's spyc stood with its loop ended, its socket bound, throughout"
    );
    assert_ne!(
        seen,
        Seen::Attached,
        "spyc attach took no answer from a spyc whose loop had ended to upgrade for a pass, \
         and attached its terminal there: {}",
        said(&at)
    );
    assert_eq!(seen, Seen::Said(WAITING), "{}", said(&at));
}

/// #1991: the session's spyc's loop has ended and it stays there, its MCP
/// socket bound and answering nothing (held at `upgrade.left-loop`).
/// `spyc attach` waits for it once, bounded, then ends unattached, saying
/// the spyc doesn't answer and to attach again in a moment. A wait with no
/// bound runs into the hang guard.
#[test]
fn an_attach_to_a_spyc_that_never_answers_ends_after_one_wait() {
    let _turn = Turn::take();
    let mut u = Unreached::new(Gap::Offered);
    let other = install(&u.world, "bin2");
    let left = u.left_loop();
    upgrade(&u.world, &u.name, u.own);
    let held = u.hold_left_loop(&left);
    assert!(
        alive(u.own) && u.mcp().exists(),
        "premise: the session's spyc runs, its loop ended, its MCP socket still there"
    );
    let mut at = u.attach_from(&other);
    let seen = watch(&u.socket, &mut at, &[]);
    let still = alive(u.own) && u.mcp().exists();
    drop(held);
    u.hold();
    drop(u.gate.take());
    assert!(
        still,
        "premise: the session's spyc stood with its loop ended, its socket bound, throughout"
    );
    assert_ne!(seen, Seen::Attached, "{}", said(&at));
    assert_eq!(seen, Seen::Ended, "{}", said(&at));
    let shown = squeezed(&at.text());
    assert!(
        shown.contains(WAITING)
            && shown.contains("doesn'tansweratitsMCPsocket")
            && shown.contains(AGAIN),
        "spyc attach didn't wait for the spyc, say it doesn't answer, or say to attach again: {}",
        said(&at)
    );
}

/// #1991: after the last wait, `spyc attach` takes over a terminal that
/// attached meanwhile; as it does, the session is out of reach again (its new
/// image's socket file removed, as #2052's case looks). `spyc attach` looks
/// again after each takeover: it waits once more, and never attaches there.
/// Linux only: the test tells that the other terminal's TERM is pending from
/// `/proc`.
#[cfg(target_os = "linux")]
#[test]
fn a_takeover_after_the_last_wait_looks_again() {
    use rustix::process::Signal;
    let _turn = Turn::take();
    let mut u = Unreached::new(Gap::Offered);
    let other = install(&u.world, "bin2");
    let mut at = u.take_from(&u.installed);
    let client = at.pid();
    let offered = watch(&u.socket, &mut at, &[ASKED]);
    assert_eq!(offered, Seen::Said(ASKED), "{}", said(&at));
    upgrade(&u.world, &u.name, u.own);
    u.hold();
    at.type_keys(b"n\r");
    let waiting = watch(&u.socket, &mut at, &[WAITING]);
    assert_eq!(waiting, Seen::Said(WAITING), "{}", said(&at));
    stop(client);
    drop(u.gate.take());
    let x = u.attach_from(&other);
    x.wait_drawn("alpha-files.txt");
    let xp = x.pid();
    eventually(
        "the other terminal is the client",
        || pid_of(&u.socket, "owner_pid") == Some(xp),
        String::new,
    );
    stop(xp);
    signal(client, Signal::CONT);
    eventually(
        "spyc attach has told the other terminal to go",
        || squeezed(&at.text()).contains("takingitover") && term_pending(xp),
        || said(&at),
    );
    std::fs::remove_file(u.mcp()).expect("the new image's MCP socket");
    let waits = squeezed(&at.text()).matches(WAITING).count();
    signal(xp, Signal::CONT);
    let seen = watch(&u.socket, &mut at, &[]);
    assert_ne!(
        seen,
        Seen::Attached,
        "spyc attach took the other terminal over and attached without looking again: {}",
        said(&at)
    );
    assert!(
        squeezed(&at.text()).matches(WAITING).count() > waits,
        "spyc attach didn't wait again after its takeover: {}",
        said(&at)
    );
}

/// #1991: a terminal is attached, and the session's spyc's loop has ended
/// and stays there, its MCP socket bound and answering nothing (held at
/// `upgrade.left-loop`). Another `spyc attach`, from another install or
/// the session's own, waits for the spyc before it takes anything over,
/// and ends when the wait runs out: it never takes the attached terminal
/// over, which would leave the session with no client at all.
#[test]
fn an_attach_to_a_spyc_that_never_answers_leaves_the_attached_client_be() {
    let _turn = Turn::take();
    let mut u = Unreached::new(Gap::Offered);
    let other = install(&u.world, "bin2");
    let mut x = u.attach_from(&other);
    x.wait_drawn("alpha-files.txt");
    let xp = x.pid();
    eventually(
        "the first terminal is the client",
        || pid_of(&u.socket, "owner_pid") == Some(xp),
        String::new,
    );
    let left = u.left_loop();
    upgrade(&u.world, &u.name, u.own);
    let held = u.hold_left_loop(&left);
    let stuck = |u: &Unreached| alive(u.own) && u.mcp().exists();
    assert!(
        stuck(&u) && pid_of(&u.socket, "owner_pid") == Some(xp),
        "premise: the session's spyc runs, its loop ended, its MCP socket still there, \
         the first terminal its client"
    );
    for exe in [&other, &u.installed] {
        let mut at = u.take_from(exe);
        let seen = watch_keeping(&u.socket, &mut at, &[ASKED], Some(&mut x));
        let seen = if seen == Seen::Said(ASKED) {
            at.type_keys(b"n\r");
            watch_keeping(&u.socket, &mut at, &[], Some(&mut x))
        } else {
            seen
        };
        assert!(
            stuck(&u),
            "premise: the session's spyc stood with its loop ended, its socket bound, throughout"
        );
        assert_ne!(
            seen,
            Seen::TookOver,
            "spyc attach from {}, waiting for a spyc that doesn't answer, took the attached \
             terminal over: {}",
            exe.display(),
            said(&at)
        );
        assert_ne!(
            seen,
            Seen::Attached,
            "from {}: {}",
            exe.display(),
            said(&at)
        );
        assert_eq!(seen, Seen::Ended, "from {}: {}", exe.display(), said(&at));
        assert_eq!(
            pid_of(&u.socket, "owner_pid"),
            Some(xp),
            "spyc attach from {}, whose wait for a spyc that doesn't answer ran out, \
             took the attached terminal over: {}",
            exe.display(),
            said(&at)
        );
    }
    drop(held);
    u.hold();
    drop(u.gate.take());
}

/// Wait for `spyc attach` `at` to stand at the pause point whose FIFO is
/// `fifo`, and hold it there: the FIFO's write end, which lets it go once
/// dropped.
#[cfg(target_os = "linux")]
fn hold_at(fifo: &Path, at: &Spyc) -> Gate {
    let mut held = None;
    eventually(
        "spyc attach stands at its pause point",
        || {
            held = held.take().or_else(|| opened_to_write(fifo));
            held.is_some()
        },
        || said(at),
    );
    held.expect("the wait ends once the FIFO is open")
}

/// #1991: `spyc attach`'s last look has connected to the session's spyc and
/// not yet sent (held at `look.2`) when another hand's `:upgrade` in place
/// `exec`s the spyc, whose new image is held before it binds: the connection
/// goes with the old image, and the send fails. A look that fails in any way
/// is no pass: `spyc attach` waits, never attaching to a spyc between its
/// images. Linux only, where it was found.
#[cfg(target_os = "linux")]
#[test]
fn a_last_look_whose_send_fails_attaches_nothing() {
    let _turn = Turn::take();
    let mut u = Unreached::new(Gap::Offered);
    let other = install(&u.world, "bin2");
    let look = u.world.root.join("sp/look.2");
    mkfifo(&look);
    let mut at = u.attach_from(&other);
    let held = hold_at(&look, &at);
    assert!(
        alive(u.own) && u.mcp().exists() && pid_of(&u.socket, "owner_pid").is_none(),
        "premise: the session's spyc runs and listens, with no client"
    );
    upgrade(&u.world, &u.name, u.own);
    u.hold();
    let image = u.exec_unbound();
    assert!(
        u.unbound(),
        "premise: the session's spyc stands between its images, unbound"
    );
    drop(held);
    let seen = watch(&u.socket, &mut at, &[WAITING]);
    let between = u.unbound();
    drop(image);
    assert!(between, "premise: the new image stood unbound throughout");
    assert_ne!(
        seen,
        Seen::Attached,
        "spyc attach took a last look whose send failed, as the spyc exec'd, for a pass, \
         and attached its terminal between images: {}",
        said(&at)
    );
    assert_eq!(seen, Seen::Said(WAITING), "{}", said(&at));
}

/// #1991: `spyc attach`, run from the path the session runs from, asks to
/// upgrade the session's spyc, answered `y`; its request has connected and
/// not yet been sent (held at `upgrade.connected`) when another hand's
/// `:upgrade` in place `exec`s the spyc, its new image held before it
/// binds, and the send fails. The spyc never heard the question and is
/// between its images: no refusal, so `spyc attach` neither says it isn't
/// upgrading nor attaches; it ends, saying to attach again in a moment.
/// Linux only, as above.
#[cfg(target_os = "linux")]
#[test]
fn an_upgrade_whose_send_fails_is_no_refusal() {
    let _turn = Turn::take();
    let mut u = Unreached::new(Gap::Offered);
    let asked = u.world.root.join("sp/upgrade.connected");
    mkfifo(&asked);
    let mut at = u.attach_from(&u.installed);
    let offered = watch(&u.socket, &mut at, &[ASKED]);
    assert_eq!(offered, Seen::Said(ASKED), "{}", said(&at));
    at.type_keys(b"y\r");
    let held = hold_at(&asked, &at);
    upgrade(&u.world, &u.name, u.own);
    u.hold();
    let image = u.exec_unbound();
    assert!(
        u.unbound(),
        "premise: the session's spyc stands between its images, unbound"
    );
    drop(held);
    let seen = watch(&u.socket, &mut at, &[]);
    let between = u.unbound();
    drop(image);
    assert!(between, "premise: the new image stood unbound throughout");
    assert_ne!(seen, Seen::Attached, "{}", said(&at));
    assert_eq!(seen, Seen::Ended, "{}", said(&at));
    let shown = squeezed(&at.text());
    assert!(
        !shown.contains("isn'tupgrading"),
        "spyc attach took an upgrade it couldn't send for a refusal: {}",
        said(&at)
    );
    assert!(shown.contains(AGAIN), "{}", said(&at));
}

/// What `spyc attach` says once a spyc that says it restarts has taken past
/// the 20 s it waits for one that says nothing.
const STILL: &str = "stillrestarting";

/// `at` has attached to the session of `u`, whose new spyc runs: it drew
/// it, it is its client, and the word that the spyc restarts is gone, so a
/// socket that spyc loses later is not taken for a restart.
fn attached_to_the_new_spyc(u: &Unreached, at: &Spyc) {
    at.wait_drawn("alpha-files.txt");
    assert_eq!(
        pid_of(&u.socket, "owner_pid"),
        Some(at.pid()),
        "spyc attach drew the session but isn't its client"
    );
    assert!(
        !u.marker().exists(),
        "the new spyc runs, and spyc's state still says it restarts"
    );
    no_check_fired(&u.world, "after the attach");
}

/// #2273: the session's spyc takes longer to restart than `spyc attach`
/// waits for one it knows nothing of: held between its images, it says it
/// restarts, so `spyc attach` waits on, and attaches once the new image runs.
#[test]
fn an_attach_waits_for_as_long_as_the_spyc_restarts() {
    let _turn = Turn::take();
    let mut u = Unreached::new(Gap::Restart);
    let other = install(&u.world, "bin2");
    let mut at = u.attach_from(&other);
    let seen = watch(&u.socket, &mut at, &[WAITING]);
    assert_eq!(seen, Seen::Said(WAITING), "{}", said(&at));
    let seen = watch(&u.socket, &mut at, &[STILL]);
    assert!(
        u.between_still(),
        "premise: the session's spyc stood between its images throughout"
    );
    assert_eq!(
        seen,
        Seen::Said(STILL),
        "spyc attach didn't wait on for a spyc that was still restarting: {}",
        said(&at)
    );
    drop(u.gate.take());
    attached_to_the_new_spyc(&u, &at);
}

/// #2273: the same once the spyc has `exec`ed its new image, slow to bind
/// its MCP socket: `spyc attach` waits on for it. Linux only, as
/// [`Unreached::exec_unbound`] is.
#[cfg(target_os = "linux")]
#[test]
fn an_attach_waits_for_as_long_as_the_new_image_starts() {
    let _turn = Turn::take();
    let mut u = Unreached::new(Gap::Restart);
    let other = install(&u.world, "bin2");
    let image = u.exec_unbound();
    let mut at = u.attach_from(&other);
    let seen = watch(&u.socket, &mut at, &[WAITING]);
    assert_eq!(seen, Seen::Said(WAITING), "{}", said(&at));
    let seen = watch(&u.socket, &mut at, &[STILL]);
    assert!(
        u.unbound(),
        "premise: the new image stood unbound throughout"
    );
    assert_eq!(
        seen,
        Seen::Said(STILL),
        "spyc attach didn't wait on for a new image that was still starting: {}",
        said(&at)
    );
    drop(image);
    attached_to_the_new_spyc(&u, &at);
}

/// #2273: `spyc attach` asked for the upgrade itself, and the new spyc
/// takes longer than its wait to show: it waits on, and attaches to it.
#[test]
fn an_attach_waits_for_as_long_as_the_upgrade_it_asked_for_takes() {
    let _turn = Turn::take();
    let mut u = Unreached::new(Gap::Offered);
    let mut at = u.attach_from(&u.installed);
    let offered = watch(&u.socket, &mut at, &[ASKED]);
    assert_eq!(offered, Seen::Said(ASKED), "{}", said(&at));
    at.type_keys(b"y\r");
    u.hold();
    let seen = watch(&u.socket, &mut at, &[STILL]);
    assert!(
        u.between_still(),
        "premise: the session's spyc stood between its images throughout"
    );
    assert_eq!(
        seen,
        Seen::Said(STILL),
        "spyc attach didn't wait on for the upgrade it asked for: {}",
        said(&at)
    );
    drop(u.gate.take());
    attached_to_the_new_spyc(&u, &at);
}
