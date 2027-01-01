//! A jar for tests that speaks the protocol and does nothing else. It
//! welcomes one owner, naming whatever pid the test gives as its program,
//! hands the test each frame it receives, and answers a `Kill` or a
//! `Terminate` with the program's exit, as a jar whose program died does.
//! Given a bystander's pid, it shows whether spyc asked the jar for a signal
//! or sent one to the number (SPYC-TRAP `jar-signals-through-the-jar`).
//! A [`MetJar`] is a later jar, for the client rule (SPYC-TRAP
//! `jar-client-rule`).

use std::io::Write as _;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Condvar, Mutex, PoisonError, mpsc};
use std::time::Duration;

use spyc_jar::client::Client;
use spyc_jar::proto::{self, JarSignal, Msg, Role};

use super::{ReplayGate, Resume, connect, offsets, test_dir};
use crate::pane::pty_host::PtyHost;

/// How long a bound socket may take to connect to, and a [`MetJar`]'s peer to
/// say more.
pub const WAIT: Duration = Duration::from_secs(5);

/// How long [`FakeJar::heard`] waits for a frame between its patience's ticks.
const HEARD_POLL: Duration = Duration::from_millis(200);

/// What the jar heard next from its owner.
#[derive(Debug)]
pub enum Heard {
    Frame(Msg),
    /// The connection closed.
    Closed,
}

/// The jar's side of the one connection, and its directory.
pub struct FakeJar {
    frames: mpsc::Receiver<Msg>,
    to_owner: UnixStream,
    reading: Reading,
    /// How many more `Input` frames with bytes the jar refuses, and why.
    refusing: Refusing,
    /// The refusal of another request the jar sends among an `Input`
    /// frame's answers, if any.
    stray: Stray,
    /// Whether its answers to `Input` frames wait for the test.
    answering: Answering,
    /// The link it is at the end of.
    link: FarEnd,
    /// What the owner named itself as (`owner_spyc`), kept apart from
    /// `frames` (#2182).
    named: mpsc::Receiver<String>,
    /// The thread reading the connection, which holds two of its ends.
    reader: std::thread::JoinHandle<()>,
    /// Written once the jar has gone, so the reading thread, waiting for
    /// the owner to send, stops.
    wake: UnixStream,
    /// Listening, so the jar counts as running. Dropped before the
    /// directory, whose sweep then finds no jar to end.
    _listener: UnixListener,
    dir: test_dir::TestDir,
}

impl FakeJar {
    /// The next frame that isn't a ping, waited for as [`Self::heard`] waits.
    pub fn next(&self) -> Msg {
        match self.heard() {
            Heard::Frame(m) => m,
            Heard::Closed => panic!("the owner's connection closed, and no frame came"),
        }
    }

    pub fn send(&mut self, msg: &Msg) {
        proto::write_msg(&mut self.to_owner, msg).expect("the owner is connected");
    }

    /// Read `bytes_a_second` from here on, as at the end of a link that
    /// carries no more: a frame is answered, and the next read, once its
    /// last byte would have come.
    pub fn reads_at(&self, bytes_a_second: u64) {
        self.link.rate.store(bytes_a_second, SeqCst);
    }

    /// Hold every answer back from here on until a ping right behind a
    /// snapshot is read, then send them all: as a jar whose answers wait
    /// behind its output on a link busy both ways, so they come together.
    pub fn answers_behind_output(&self) {
        self.link
            .late
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .on = true;
    }

    /// The jar goes, as when it is killed with what the owner sent unread:
    /// it reads nothing more, and once its reading thread has let go, its end
    /// of the connection is closed ([`crate::fork_lock::hang_up`]), so the
    /// owner hears its end and a write it makes then fails (#2187): no program
    /// another test started keeps the end, since the jar accepted it through
    /// [`crate::fork_lock::accept_unforked`].
    pub fn vanish(self) {
        drop(self.vanish_leaving_files());
    }

    /// End the owner's lease as a jar does, which shuts its writing half alone:
    /// the owner reads the end, and what it writes still waits for this jar,
    /// or is read, until the owner closes its own end.
    pub fn ends_the_lease(&self) {
        let shut = self.to_owner.shutdown(std::net::Shutdown::Write);
        shut.expect("the owner is connected");
    }

    /// Send `bytes` as they are: part of a frame, or several.
    pub fn send_raw(&mut self, bytes: &[u8]) {
        let sent = self.to_owner.write_all(bytes);
        sent.expect("the owner is connected");
    }

    /// [`Self::vanish`], its files left in what this returns, for the owner to
    /// look at.
    pub fn vanish_leaving_files(mut self) -> test_dir::TestDir {
        self.reading.end();
        let _ = self.wake.write_all(&[1]);
        let _ = self.reader.join();
        crate::fork_lock::hang_up(self.to_owner);
        self.dir
    }

    /// Refuse the next `n` `Input` frames that carry bytes, with `reason`,
    /// as a jar refuses one while its inbox is past its cap
    /// (`reason::INVALID`) or once the owner's lease has gone: the test
    /// hears none of them. Every other frame is taken.
    pub fn refuse_inputs(&self, n: usize, reason: u16) {
        self.refuse_inputs_after(0, n, reason);
    }

    /// [`Self::refuse_inputs`], once `skip` such frames have been taken.
    pub fn refuse_inputs_after(&self, skip: usize, n: usize, reason: u16) {
        self.refusing.reason.store(usize::from(reason), SeqCst);
        self.refusing.skip.store(skip, SeqCst);
        self.refusing.left.store(n, SeqCst);
    }

    /// Stop reading once the frame being read is in, as a jar that reads
    /// slowly: what the owner sends then waits in its socket, and past what
    /// that holds, in its outbox. [`Reading::go_on`] reads again.
    pub fn hold(&self) -> Reading {
        self.reading.set(true);
        self.reading.clone()
    }

    /// Stop reading once `n` more `Input` frames with bytes are taken or
    /// refused, the last one's answer sent: what the owner sends next stays in
    /// its socket, and past what that holds, in its outbox.
    pub fn hold_after_answering(&self, n: usize) {
        self.reading.lock().left = n;
    }

    /// Send a refusal with `reason` behind the `skip + 1`th `Input` frame
    /// with bytes, before the pong of the ping after it, as a jar's upgrade
    /// thread sends its own refusal whenever its park ends, out of the order
    /// of the connection's frames. The frame is taken all the same.
    pub fn stray_refusal_after(&self, skip: usize, reason: u16) {
        self.stray.reason.store(usize::from(reason), SeqCst);
        self.stray.skip.store(skip, SeqCst);
        self.stray.armed.store(true, SeqCst);
    }

    /// Hold back the jar's answer to each `Input` frame from here on, the
    /// pong of the ping behind it, as a jar a long way off does, until
    /// [`Self::answer_one`] or [`Self::answer_all`]. Other pings are answered
    /// at once.
    pub fn hold_answers(&self) {
        self.answering.lock().held = true;
    }

    /// Wait until [`Self::hold_answers`] holds an answer back: the jar has
    /// read an `Input` frame and the ping behind it, and said what else it
    /// says of the frame.
    pub fn until_an_answer_is_held(&self) {
        crate::patience::until("the jar to hold back an answer", HEARD_POLL, || {
            self.answering.lock().owed.is_some()
        });
    }

    /// Send one answer [`Self::hold_answers`] holds back, or the next one,
    /// when the jar hasn't read its ping yet.
    pub fn answer_one(&mut self) {
        let owed = {
            let mut answers = self.answering.lock();
            let owed = answers.owed.take();
            if owed.is_none() {
                answers.let_go += 1;
            }
            owed
        };
        if let Some(n) = owed {
            self.send(&Msg::Pong { n });
        }
    }

    /// Hold no more answers back, the one held sent.
    pub fn answer_all(&mut self) {
        let owed = {
            let mut answers = self.answering.lock();
            answers.held = false;
            answers.owed.take()
        };
        if let Some(n) = owed {
            self.send(&Msg::Pong { n });
        }
    }

    /// The next frame that isn't a ping, or that the owner's connection has
    /// closed: waited for through [`crate::patience`], whose hang guard is
    /// no verdict, so only a frame or the close decides.
    pub fn heard(&self) -> Heard {
        self.heard_for("a frame")
    }

    /// [`Self::heard`], its hang guard naming `frame`, the frame waited for.
    pub fn heard_for(&self, frame: &str) -> Heard {
        let mut patience =
            crate::patience::Patience::new(format!("{frame}, or the owner's connection to close"));
        loop {
            match self.frames.recv_timeout(HEARD_POLL) {
                Ok(Msg::Ping { .. }) | Err(mpsc::RecvTimeoutError::Timeout) => {}
                Ok(m) => return Heard::Frame(m),
                Err(mpsc::RecvTimeoutError::Disconnected) => return Heard::Closed,
            }
            patience.tick(|| "only pings, or nothing, the connection open".to_string());
        }
    }

    /// What the owner named itself as (`owner_spyc`, #2182), waited for
    /// through [`crate::patience`], whose hang guard is no verdict; empty
    /// when the connection closed before it did.
    pub fn named(&self) -> String {
        let mut patience = crate::patience::Patience::new("the owner to name itself");
        loop {
            match self.named.recv_timeout(HEARD_POLL) {
                Ok(name) => return name,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return String::new(),
            }
            patience.tick(|| "no owner_spyc, the connection open".to_string());
        }
    }

    /// Every frame still to come, pings aside, until the connection ends:
    /// waited for under the hang guard, which a ping ticks too, since an
    /// owner that pings and never closes is the hang it guards.
    pub fn rest(&self) -> Vec<Msg> {
        let mut got = Vec::new();
        let mut patience = crate::patience::Patience::new("the fake jar's connection to end");
        loop {
            match self.frames.recv_timeout(HEARD_POLL) {
                Ok(Msg::Ping { .. }) | Err(mpsc::RecvTimeoutError::Timeout) => {}
                Ok(m) => got.push(m),
                Err(mpsc::RecvTimeoutError::Disconnected) => return got,
            }
            patience.tick(|| format!("{} frames came, the connection open", got.len()));
        }
    }
}

/// The `Input` frames a [`FakeJar`] is to refuse.
#[derive(Clone, Default)]
struct Refusing {
    skip: Arc<AtomicUsize>,
    left: Arc<AtomicUsize>,
    reason: Arc<AtomicUsize>,
}

impl Refusing {
    /// The refusal for `m`, when it is an `Input` frame with bytes and one
    /// is left to refuse.
    fn of(&self, m: &Msg) -> Option<Msg> {
        let Msg::Input { bytes } = m else {
            return None;
        };
        if bytes.is_empty() || self.left.load(SeqCst) == 0 {
            return None;
        }
        if self
            .skip
            .try_update(SeqCst, SeqCst, |n| n.checked_sub(1))
            .is_ok()
        {
            return None;
        }
        self.left
            .try_update(SeqCst, SeqCst, |n| n.checked_sub(1))
            .ok()?;
        Some(Msg::Refused {
            reason: u16::try_from(self.reason.load(SeqCst)).unwrap_or(proto::reason::INVALID),
            why: "the program isn't reading its input".into(),
        })
    }
}

/// The refusal of another request a [`FakeJar`] is to send behind an
/// `Input` frame it takes.
#[derive(Clone, Default)]
struct Stray {
    armed: Arc<AtomicBool>,
    skip: Arc<AtomicUsize>,
    reason: Arc<AtomicUsize>,
}

impl Stray {
    /// The refusal to send behind `m`, when it is the `Input` frame with
    /// bytes the refusal is to follow: sent once.
    fn after(&self, m: &Msg) -> Option<Msg> {
        let Msg::Input { bytes } = m else {
            return None;
        };
        if bytes.is_empty() || !self.armed.load(SeqCst) {
            return None;
        }
        if self
            .skip
            .try_update(SeqCst, SeqCst, |n| n.checked_sub(1))
            .is_ok()
        {
            return None;
        }
        self.armed.swap(false, SeqCst).then(|| Msg::Refused {
            reason: u16::try_from(self.reason.load(SeqCst)).unwrap_or(proto::reason::UPGRADE_BUSY),
            why: "upgrade refused: not every thread reached a safe point".into(),
        })
    }
}

/// The answers to `Input` frames a [`FakeJar`] holds back.
#[derive(Clone, Default)]
struct Answering(Arc<Mutex<HeldAnswers>>);

#[derive(Default)]
struct HeldAnswers {
    held: bool,
    /// The frame read last was an `Input`: a ping read next asks for its
    /// answer, since the writer queues the two with nothing between them.
    after_input: bool,
    /// The ping whose pong is held back: one at most, as the writer waits for
    /// it before its next frame.
    owed: Option<u64>,
    /// How many answers the test let go before their ping was read.
    let_go: usize,
}

impl Answering {
    fn lock(&self) -> std::sync::MutexGuard<'_, HeldAnswers> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether `m`, the frame just read, is a ping whose pong is held back.
    fn holds(&self, m: &Msg) -> bool {
        let mut answers = self.lock();
        let was_input = std::mem::replace(&mut answers.after_input, matches!(m, Msg::Input { .. }));
        let Msg::Ping { n } = m else {
            return false;
        };
        if !answers.held || !was_input {
            return false;
        }
        if answers.let_go > 0 {
            answers.let_go -= 1;
            return false;
        }
        answers.owed = Some(*n);
        true
    }
}

/// Whether a [`FakeJar`] reads: held, it reads nothing more; gone, its
/// reading thread lets go of the connection.
#[derive(Clone, Default)]
pub struct Reading(Arc<(Mutex<Hold>, Condvar)>);

#[derive(Default)]
struct Hold {
    held: bool,
    gone: bool,
    /// The `Input` frames still to answer before it is held; 0 for no end.
    left: usize,
    /// One was read, and the ping behind it, which asks for its answer, wasn't.
    unasked: bool,
}

impl Reading {
    fn lock(&self) -> std::sync::MutexGuard<'_, Hold> {
        self.0.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Held from here on when `m`, answered, is the last of the frames that
    /// [`FakeJar::hold_after_answering`] counts.
    fn count(&self, m: &Msg) {
        let mut hold = self.lock();
        match m {
            Msg::Input { bytes } if !bytes.is_empty() => hold.unasked = true,
            Msg::Ping { .. } if std::mem::take(&mut hold.unasked) && hold.left > 0 => {
                hold.left -= 1;
                hold.held |= hold.left == 0;
            }
            _ => {}
        }
    }

    /// Read again, and go on reading.
    pub fn go_on(&self) {
        self.set(false);
    }

    pub(super) fn set(&self, held: bool) {
        self.0.0.lock().unwrap_or_else(PoisonError::into_inner).held = held;
        self.0.1.notify_all();
    }

    /// The jar has gone: its reading thread stops at its next step.
    fn end(&self) {
        self.0.0.lock().unwrap_or_else(PoisonError::into_inner).gone = true;
        self.0.1.notify_all();
    }

    fn gone(&self) -> bool {
        self.0.0.lock().unwrap_or_else(PoisonError::into_inner).gone
    }

    /// Wait while held: whether the jar reads on, `false` once it has gone.
    pub(super) fn wait_while_held(&self) -> bool {
        let hold = self.0.0.lock().unwrap_or_else(PoisonError::into_inner);
        !self
            .0
            .1
            .wait_while(hold, |h| h.held && !h.gone)
            .unwrap_or_else(PoisonError::into_inner)
            .gone
    }
}

/// Wait for the owner to send on `conn`, or to close it: `false` once
/// `woken` is written, the jar gone ([`FakeJar::vanish`]).
fn owner_sends(conn: &UnixStream, woken: &UnixStream) -> bool {
    use rustix::event::{PollFd, PollFlags};
    loop {
        let mut fds = [
            PollFd::new(conn, PollFlags::IN),
            PollFd::new(woken, PollFlags::IN),
        ];
        match rustix::event::poll(&mut fds, None) {
            Ok(_) => return fds[1].revents().is_empty(),
            Err(rustix::io::Errno::INTR) => {}
            Err(_) => return false,
        }
    }
}

/// A host whose program runs in a fake jar that names `pid` as its program.
pub fn host_in_fake_jar(pid: u32) -> (FakeJar, PtyHost) {
    host_in_fake_jar_at(pid, 0)
}

/// [`host_in_fake_jar`], the jar one on another host, a host of its own: what
/// spyc learns of one host's link reaches no other test's.
pub fn host_in_far_jar(pid: u32) -> (FakeJar, PtyHost) {
    static HOSTS: AtomicUsize = AtomicUsize::new(0);
    host_in_far_jar_on(pid, &format!("box{}", HOSTS.fetch_add(1, SeqCst)))
}

/// [`host_in_far_jar`], on the host named `far`.
pub fn host_in_far_jar_on(pid: u32, far: &str) -> (FakeJar, PtyHost) {
    fake_jar_with(pid, 0, |socket| host_from(socket, 0, 0, Some(far)))
}

/// [`host_in_fake_jar`], taken back from a jar whose head is `head`: the
/// bytes the test sends before it are the replay.
pub fn host_in_fake_jar_at(pid: u32, head: u64) -> (FakeJar, PtyHost) {
    fake_jar_with(pid, head, |socket| host_at(socket, head))
}

/// A [`FakeJar`] that names `pid` as its program and whose head is `head`,
/// and its one owner, what `owner` makes of the jar's socket: a host, or a
/// bare client a test drives itself. The owner asks for the jar's log, from
/// its head at the latest.
pub fn fake_jar_with<T>(pid: u32, head: u64, owner: impl FnOnce(&Path) -> T) -> (FakeJar, T) {
    let dir = test_dir::TestDir::new("jf");
    let socket = dir.path().join("fake.sock");
    let listener = UnixListener::bind(&socket).expect("bind the fake jar's socket");
    let accepting = listener.try_clone().expect("clone the listener");
    let (tx, frames) = mpsc::channel();
    let (named_tx, named) = mpsc::channel();
    let (conn_tx, conn_rx) = mpsc::channel();
    let reading = Reading::default();
    let held = reading.clone();
    let (wake, woken) = UnixStream::pair().expect("the fake jar's wake");
    // Held by the reading thread too, so a test dropping the jar wakes
    // nothing: only a vanish does.
    let kept = wake.try_clone().expect("clone the wake");
    let refusing = Refusing::default();
    let refuses = refusing.clone();
    let stray = Stray::default();
    let strays = stray.clone();
    let answering = Answering::default();
    let answers = answering.clone();
    let link = FarEnd::default();
    let far = link.clone();
    let reader = std::thread::spawn(move || {
        let _kept = kept;
        let Ok(mut conn) = crate::fork_lock::accept_unforked(&accepting) else {
            return;
        };
        drop(accepting);
        let Ok(Some(Msg::Hello { .. })) = proto::read_msg(&mut conn) else {
            return;
        };
        let welcome = Msg::Welcome {
            version: proto::VERSION,
            child_pid: pid,
            head,
            base: 0,
            rows: 24,
            cols: 80,
        };
        if proto::write_msg(&mut conn, &welcome).is_err() {
            return;
        }
        let Ok(mut answer) = conn.try_clone() else {
            return;
        };
        if conn_tx
            .send(conn.try_clone().expect("clone the connection"))
            .is_err()
        {
            return;
        }
        loop {
            if !held.wait_while_held() || !owner_sends(&conn, &woken) {
                break;
            }
            let Ok(Some(m)) = proto::read_msg(&mut conn) else {
                break;
            };
            far.crosses(&m);
            if held.gone() {
                break;
            }
            if answers.holds(&m) || far.answers_late(&m, &mut answer) {
                continue;
            }
            let taken = answered(&m, &mut answer, &refuses, &strays);
            held.count(&m);
            if !taken {
                continue;
            }
            // A spyc names itself as it takes a jar (#2182): kept apart, so a
            // test reading frames reads what it sent after.
            if let Msg::SetInfo { key, value } = &m
                && key == "owner_spyc"
            {
                let _ = named_tx.send(value.clone());
                continue;
            }
            if tx.send(m).is_err() {
                break;
            }
        }
    });
    let owner = owner(&socket);
    // The thread sends it once the owner is welcome, or ends.
    let to_owner = conn_rx.recv().expect("the fake jar's connection");
    let jar = FakeJar {
        frames,
        to_owner,
        reading,
        refusing,
        stray,
        answering,
        link,
        named,
        reader,
        wake,
        _listener: listener,
        dir,
    };
    let asked = jar.next();
    assert!(
        matches!(asked, Msg::Replay { from } if from <= head),
        "premise: the owner asks for its log: {asked:?}"
    );
    (jar, owner)
}

/// The link a [`FakeJar`] is at the end of.
#[derive(Clone, Default)]
struct FarEnd {
    /// The bytes a second it carries to the jar; 0 for no limit.
    rate: Arc<AtomicU64>,
    late: Arc<Mutex<Late>>,
}

/// Answers held back by [`FakeJar::answers_behind_output`].
#[derive(Default)]
struct Late {
    on: bool,
    owed: Vec<u64>,
    after_snapshot: bool,
}

impl FarEnd {
    /// Wait as long as `m` takes to cross the link.
    fn crosses(&self, m: &Msg) {
        let per_second = self.rate.load(SeqCst);
        if per_second > 0 {
            let crossing = proto::encode(m).len() as f64 / per_second as f64;
            std::thread::sleep(Duration::from_secs_f64(crossing));
        }
    }

    /// Whether `m`, the frame just read, is a ping answered late: held back,
    /// or sent with every answer held before it.
    fn answers_late(&self, m: &Msg, answer: &mut UnixStream) -> bool {
        let mut late = self.late.lock().unwrap_or_else(PoisonError::into_inner);
        let after_snapshot =
            std::mem::replace(&mut late.after_snapshot, matches!(m, Msg::StoreSnapshot(_)));
        let Msg::Ping { n } = m else {
            return false;
        };
        if !late.on {
            return false;
        }
        late.owed.push(*n);
        if after_snapshot {
            for n in std::mem::take(&mut late.owed) {
                let _ = proto::write_msg(answer, &Msg::Pong { n });
            }
        }
        true
    }
}

/// What the fake jar sends back for `m`, as a jar would: the program's exit
/// for a kill, a pong for each ping in the order of the frames, and a
/// refusal or a stray one when the test asked for them. `false` when `m`
/// was refused, so it goes no further.
fn answered(m: &Msg, answer: &mut UnixStream, refuses: &Refusing, strays: &Stray) -> bool {
    if let Msg::Signal { signal } = m
        && let Some(JarSignal::Kill | JarSignal::Terminate) = JarSignal::from_wire(*signal)
    {
        let _ = proto::write_msg(
            answer,
            &Msg::Exited {
                code: 9,
                signaled: true,
            },
        );
    }
    if let Msg::Ping { n } = m {
        let _ = proto::write_msg(answer, &Msg::Pong { n: *n });
    }
    if let Some(refusal) = refuses.of(m) {
        let _ = proto::write_msg(answer, &refusal);
        return false;
    }
    if let Some(refusal) = strays.after(m) {
        let _ = proto::write_msg(answer, &refusal);
    }
    true
}

/// An owner's connection to the jar at `socket`, and its welcome, waited for
/// through [`crate::patience`]: the jar's accept waits for every start of a
/// program another test has begun ([`crate::fork_lock::accept_unforked`]).
pub fn welcomed_at(socket: &Path) -> (Client, Msg) {
    let mut patience = crate::patience::Patience::new("the fake jar's welcome");
    Client::connect_while(socket, Role::Owner, WAIT, b"token", || {
        patience.tick(String::new);
        true
    })
    .expect("the fake jar answers")
}

/// A host whose program runs in the jar at `socket`, taken as its owner
/// takes a new one: its log asked for from the start. A jar whose head is
/// `head` replays the bytes before it.
pub fn host_at(socket: &Path, head: u64) -> PtyHost {
    host_from(socket, 0, head, None)
}

/// [`host_at`], its log asked for from `from`, where a snapshot was taken,
/// the jar on the host `far`, if any.
pub fn host_from(socket: &Path, from: u64, head: u64, far: Option<&str>) -> PtyHost {
    let (client, welcome) = welcomed_at(socket);
    let Msg::Welcome { child_pid, .. } = welcome else {
        panic!("no welcome: {welcome:?}");
    };
    let fresh = Resume {
        pid: child_pid,
        replay: from,
        offsets: offsets::Offsets::new(from),
        gate: if head == 0 {
            ReplayGate::open()
        } else {
            ReplayGate::until(head)
        },
        far: far.map(str::to_string),
        ended_away: false,
    };
    let jarred = connect(
        client,
        fresh,
        socket,
        (24, 80),
        super::repaint::REPAINT_HOLD,
    )
    .expect("take the fake jar");
    PtyHost::around_jar(jarred, (24, 80)).expect("a host around the fake jar")
}

/// The critical kind a [`MetJar`] sends: in the range kept for kinds no
/// release knows.
pub const MET_KIND: u8 = 250;

/// A later jar running a task or a capture (`is`): it welcomes its owner
/// and, once asked for its log, sends a critical kind no version-1 client
/// knows. It describes itself to each lookup as a jar does, its owner
/// `connected` while that owner's connection is open and `none` once the
/// owner has closed it. It has no lock file, so a look at it asks whether it
/// answers, on a connection that sends nothing.
pub struct MetJar {
    socket: PathBuf,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl MetJar {
    pub fn at(socket: &Path, is: &'static str) -> Self {
        Self::owned_by(socket, is, "")
    }

    /// [`Self::at`], naming `owner_pid` as its owner's pid.
    pub fn owned_by(socket: &Path, is: &'static str, owner_pid: &'static str) -> Self {
        let listener = UnixListener::bind(socket).expect("bind the later jar's socket");
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let thread = std::thread::spawn(move || {
            let mut owner: Option<UnixStream> = None;
            for conn in listener.incoming() {
                if stopped.load(SeqCst) {
                    break;
                }
                let Ok(mut conn) = conn else { continue };
                let _ = conn.set_read_timeout(Some(WAIT));
                let Ok(Some(Msg::Hello { role, .. })) = proto::read_msg(&mut conn) else {
                    continue;
                };
                if proto::write_msg(&mut conn, &welcome(4242)).is_err() {
                    continue;
                }
                if role == Role::Owner {
                    while let Ok(Some(msg)) = proto::read_msg(&mut conn) {
                        if matches!(msg, Msg::Replay { .. }) {
                            use std::io::Write as _;
                            let _ = conn.write_all(&[0, 0, 0, 2, MET_KIND, proto::CRITICAL]);
                            owner = Some(conn);
                            break;
                        }
                    }
                    continue;
                }
                if !matches!(proto::read_msg(&mut conn), Ok(Some(Msg::Describe))) {
                    continue;
                }
                let held = if owner.as_ref().is_some_and(still_open) {
                    "connected"
                } else {
                    "none"
                };
                let fields = [
                    ("is", is),
                    ("label", "later"),
                    ("agent", "none"),
                    ("project", "p"),
                    ("program_pid", "4242"),
                    ("pid", "4343"),
                    ("owner", held),
                    ("owner_pid", owner_pid),
                ]
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .to_vec();
                let _ = proto::write_msg(&mut conn, &Msg::Description { fields });
            }
        });
        Self {
            socket: socket.to_path_buf(),
            stop,
            thread: Some(thread),
        }
    }
}

impl Drop for MetJar {
    fn drop(&mut self) {
        self.stop.store(true, SeqCst);
        let _ = UnixStream::connect(&self.socket);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// A welcome naming `pid` as the jar's program.
const fn welcome(pid: u32) -> Msg {
    Msg::Welcome {
        version: proto::VERSION,
        child_pid: pid,
        head: 0,
        base: 0,
        rows: 24,
        cols: 80,
    }
}

/// Whether the client's end of `conn` is still open: what the client sent
/// is read past, without waiting, to the connection's end or to nothing
/// more yet.
fn still_open(conn: &UnixStream) -> bool {
    use std::io::Read as _;
    if conn.set_nonblocking(true).is_err() {
        return true;
    }
    let mut reader = conn;
    let mut buf = [0u8; 4096];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => return false,
            Ok(_) => {}
            Err(e) => return e.kind() == std::io::ErrorKind::WouldBlock,
        }
    }
}

/// A host on `jar`, once the client rule has closed its connection on the
/// kind the jar sent: the task or capture it held ended `detached`, its
/// program running on in the jar. The host is kept, as spyc keeps an ended
/// task's.
pub fn host_met_by(jar: &MetJar) -> PtyHost {
    use crate::pane::pty_host::PtyEvent;
    let mut host = host_at(&jar.socket, 0);
    let rx = host.event_rx.take().expect("the host's output");
    loop {
        match rx.recv() {
            Ok(PtyEvent::Closed) => break,
            Ok(PtyEvent::Bytes(_)) => {}
            Err(e) => panic!("the host's output ended with no close: {e}"),
        }
    }
    let status = host.child.try_wait().expect("the host's exit");
    assert_eq!(
        status.as_ref().and_then(portable_pty::ExitStatus::signal),
        Some(super::Lost::Held.label()),
        "premise: the host ended detached"
    );
    host
}
