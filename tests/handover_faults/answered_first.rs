//! What another process asks of a session's spyc, and spyc restarts or ends
//! for, is answered first (#2697): the answer held back in its socket thread
//! holds the upgrade or the end back with it. `release.rs` has the same of
//! `spyc/release`.

use super::*;

/// A session `^d` made, its spyc run from a copy a newer install has since
/// replaced, and the FIFO that holds that spyc's socket thread at a pause
/// point with an answer still to write.
struct Session {
    world: World,
    fifo: PathBuf,
    name: String,
    own: i32,
    before: Before,
}

impl Session {
    fn pausing_at(point: &str) -> Self {
        let (world, fifo) = World::pausing_spyc_at(point);
        CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
        let bin = world.root.join("bin");
        std::fs::create_dir(&bin).unwrap();
        let installed = bin.join("spyc");
        copy_program(env!("CARGO_BIN_EXE_spyc"), &installed).unwrap();
        copy_program(env!("CARGO_BIN_EXE_spyc-jar"), bin.join("spyc-jar")).unwrap();
        let _ = std::process::Command::new(&installed)
            .arg("--version")
            .fork_output();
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
        Self {
            world,
            fifo,
            name,
            own,
            before,
        }
    }

    fn params(&self) -> serde_json::Value {
        let token = self.world.state().join("spyc/jar-tokens").join(&self.name);
        let token = std::fs::read_to_string(token).expect("the session's token");
        serde_json::json!({ "token": token.trim() })
    }

    /// The reply to `method`; `None` when the connection ended without one.
    fn ask(&self, method: &str, params: &serde_json::Value) -> Option<serde_json::Value> {
        let asked = std::panic::AssertUnwindSafe(|| {
            ask_spyc(&self.world, self.own, method, params.clone())
        });
        std::panic::catch_unwind(asked).ok()
    }

    /// Whether spyc's loop has answered another connection a few times since,
    /// and so gone round.
    fn goes_round(&self, params: &serde_json::Value) -> bool {
        (0..3).all(|_| self.ask("spyc/unwritten", params).is_some())
    }

    /// Wait for the socket thread to stand with its answer unwritten; `None`
    /// when spyc went on without it, which ends that thread.
    fn held(&self) -> Option<Gate> {
        let mut gate = None;
        eventually(
            "spyc's socket thread stands at its answer",
            || {
                gate = gate.take().or_else(|| opened_to_write(&self.fifo));
                gate.is_some() || self.images() > 1 || !alive(self.own)
            },
            || log_of(&self.world, self.own),
        );
        gate
    }

    /// Whether spyc's clock ended the wait for the answer, as on a machine
    /// that stood still: the test then says nothing.
    fn clock_ran_out(&self) -> bool {
        self.events().contains("wasn't known to be written")
    }

    fn events(&self) -> String {
        let log = format!("spyc/events/{}.log", self.name);
        std::fs::read_to_string(self.world.state().join(log)).unwrap_or_default()
    }

    /// How many images of the session's spyc have started.
    fn images(&self) -> usize {
        let started = format!("started, pid {}", self.own);
        self.events().matches(&started).count()
    }

    fn upgrades(&self) {
        eventually(
            "the upgraded spyc starts in the session's jar",
            || self.images() >= 2,
            || self.events(),
        );
        let taken: Vec<PathBuf> = self.before.jars.keys().cloned().collect();
        wait_owned(&self.world, &taken, self.own);
        for (jar, program) in &self.before.jars {
            if let Err(why) = program_held(jar, *program) {
                panic!("after the upgrade: {why}");
            }
        }
        no_check_fired(&self.world, "after the upgrade");
    }
}

/// An accepted `spyc/upgrade` replaces spyc only once its answer is written:
/// held back, spyc runs on, and the asker then reads that it upgrades.
#[test]
fn an_accepted_upgrade_waits_until_its_answer_is_written() {
    let _turn = Turn::take();
    loop {
        let s = Session::pausing_at("upgrade.answer");
        assert_eq!(s.images(), 1, "premise: {}", s.events());
        let params = s.params();
        let (reply, round, images) = std::thread::scope(|scope| {
            let asking = scope.spawn(|| s.ask("spyc/upgrade", &params));
            let gate = s.held();
            let round = gate.is_some() && s.goes_round(&params);
            let images = s.images();
            drop(gate);
            (asking.join().unwrap(), round, images)
        });
        if s.clock_ran_out() {
            continue;
        }
        assert_eq!(
            reply.map(|r| r["result"]["upgrading"].clone()),
            Some(serde_json::json!(true)),
            "the asker of an accepted upgrade read no answer: {}",
            s.events()
        );
        assert!(
            round && images == 1,
            "it upgraded with its answer unwritten: {}",
            s.events()
        );
        s.upgrades();
        return;
    }
}

/// An asker that goes before its answer is written holds no upgrade up.
#[test]
fn an_accepted_upgrade_whose_asker_has_gone_goes_ahead() {
    let _turn = Turn::take();
    let s = Session::pausing_at("upgrade.answer");
    let sock = s.world.state().join(format!("spyc/mcp-{}.sock", s.own));
    let mut asker = std::os::unix::net::UnixStream::connect(sock).unwrap();
    let body = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "spyc/upgrade", "params": s.params()
    })
    .to_string();
    write!(asker, "Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
    let gate = s.held();
    assert!(gate.is_some(), "it upgraded first: {}", s.events());
    drop(asker);
    drop(gate);
    s.upgrades();
    // The write may still have found room in the socket: either is well.
    assert!(!s.clock_ran_out(), "it waited all the same: {}", s.events());
}

/// `spyc shutdown`'s ask is answered before spyc ends for it.
#[test]
fn a_shutdown_waits_until_its_answer_is_written() {
    let _turn = Turn::take();
    let s = Session::pausing_at("shutdown.answer");
    let params = s.params();
    let (reply, round, runs) = std::thread::scope(|scope| {
        let asking = scope.spawn(|| s.ask("spyc/shutdown", &params));
        let gate = s.held();
        let round = gate.is_some() && s.goes_round(&params);
        let runs = alive(s.own);
        drop(gate);
        (asking.join().unwrap(), round, runs)
    });
    assert!(
        reply.as_ref().is_some_and(|r| r.get("result").is_some()),
        "the asker of a shutdown read no answer: {reply:?}; {}",
        s.events()
    );
    assert!(
        round && runs,
        "it ended with its answer unwritten: {}",
        s.events()
    );
    eventually("the session's spyc ends", || !alive(s.own), || s.events());
    no_check_fired(&s.world, "after the shutdown");
}
