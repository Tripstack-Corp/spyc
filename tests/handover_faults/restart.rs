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
/// session's spyc.
const WAITING: &str = "waitingfor";

/// What it asks before it upgrades the session's spyc.
const ASKED: &str = "Upgradeit?[Y/n]";

/// What it says when it ends unattached and the session may be upgrading.
const AGAIN: &str = "againinamoment";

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
    gate: Option<std::fs::File>,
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
            world.spyc_pausing = Some("upgrade.exec".to_string());
        }
        CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
        let installed = install(&world, "bin");
        let (mut a, jars) = plain(&world, &installed, ("ha", "alpha"), Runs::Tabs, None);
        let before = running(&world, &[(a.pid(), jars)]);
        a.type_keys(b"\x04");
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
                let token =
                    std::fs::read_to_string(world.state().join("spyc/jar-tokens").join(&name))
                        .expect("the session's token");
                let reply = ask_spyc(
                    &world,
                    own,
                    "spyc/upgrade",
                    serde_json::json!({ "token": token.trim() }),
                );
                assert!(
                    reply.get("error").is_none(),
                    "the upgrade was refused: {reply}"
                );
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

    fn mcp(&self) -> PathBuf {
        self.world
            .state()
            .join(format!("spyc/mcp-{}.sock", self.own))
    }

    /// Whether the session's spyc still stands between its images: alive,
    /// held at `upgrade.exec`, its MCP socket absent.
    fn between_still(&self) -> bool {
        self.gate.is_some() && alive(self.own) && !self.mcp().exists()
    }

    /// `spyc attach` of the session, run from `exe`.
    fn attach_from(&self, exe: &Path) -> Spyc {
        let home = self.world.home("attach-home", 0);
        Spyc::start(
            &self.world,
            exe,
            (&home, &self.world.root),
            &["attach", &self.name],
            None,
        )
    }
}

/// Make the FIFO `fifo`.
fn mkfifo(fifo: &Path) {
    let made = std::process::Command::new("mkfifo")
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
}

/// What `spyc attach` `at` does first, of attaching to the session at
/// `socket`, ending, or saying one of `says`: waited for under the hang
/// guard ([`eventually`]), never decided by a clock, and judged by the
/// caller.
fn watch(socket: &Path, at: &mut Spyc, says: &[&'static str]) -> Seen {
    let client = at.pid();
    let shown = Arc::clone(&at.seen);
    let mut seen = None;
    eventually(
        "spyc attach attaches, ends, or says what the test looks for",
        || {
            seen = if pid_of(socket, "owner_pid") == Some(client) {
                Some(Seen::Attached)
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
    seen.expect("the wait ends once something is seen")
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
/// in a moment. Answered `n` should it ask.
#[test]
fn an_attach_whose_wait_runs_out_attaches_nothing_and_asks_nothing() {
    let _turn = Turn::take();
    let u = Unreached::new(Gap::Restart);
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
        !shown.contains("isrestarting"),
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

/// #1991: the wait for the session's spyc between its images is bounded:
/// held there, `spyc attach` ends unattached, saying to attach again in a
/// moment. Answered `y` should it ask. A wait with no bound runs into the
/// hang guard.
#[test]
fn the_wait_for_a_spyc_between_its_images_is_bounded() {
    let _turn = Turn::take();
    let u = Unreached::new(Gap::Restart);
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
/// #1991: `spyc attach` asks the session's spyc to upgrade, which accepts,
/// and the new image doesn't show within the wait: the spyc is held between
/// its images, its jar running it. `spyc attach` then attaches nothing,
/// since a terminal attached there would type into a spyc as it restarts:
/// it ends, saying to attach again in a moment.
#[test]
fn an_accepted_upgrade_whose_new_spyc_doesnt_show_attaches_nothing() {
    let _turn = Turn::take();
    let mut u = Unreached::new(Gap::Offered);
    let mut at = u.attach_from(&u.installed);
    let offered = watch(&u.socket, &mut at, &[ASKED]);
    assert_eq!(offered, Seen::Said(ASKED), "{}", said(&at));
    at.type_keys(b"y\r");
    u.hold();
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
