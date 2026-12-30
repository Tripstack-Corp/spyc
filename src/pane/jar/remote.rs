//! A tab's jar on another host (#2182): started there through the one ssh
//! connection spyc keeps to that host (`crate::remote`), reached here through
//! a Unix-socket forward that connection carries, and taken back by its token.
//!
//! [`FarTab`] is what the tab keeps, whatever its pane shows: its host, the
//! directory its program starts in there, and the jar its last start named
//! ([`FarJar`]). A session's save and `^a R` read that, so neither can take a
//! remote tab for a local one.
//!
//! A start is sent once. Its name, its jar's socket there and its token are
//! this side's, chosen and kept before it is sent, so an answer lost with the
//! link leaves something to ask the host about (`remote::far_jar`). From then
//! on [`FarStart::run_far_start`] asks, for as long as the tab is open: it takes
//! the jar while it runs, and starts another only on the host's word that the
//! last one never was or has gone (SPYC-TRAP `remote-start-once`). A host that
//! can't say so of a program that ran, as another machine behind its name
//! can't, leaves the tab in doubt ([`Doubt`]), and only the user's word
//! starts another.
//!
//! Nothing this machine shows of a forward says whether the jar behind it
//! runs, and no pid of another host is read or signalled here: the program is
//! signalled through its jar. This spyc's own MCP socket is never named there;
//! the tab's agent has one of its own on its host ([`tools`]).

use std::ffi::OsString;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::{Duration, Instant};

use spyc_jar::client::{Client, Refusal};
use spyc_jar::proto::{Msg, reason};

use super::take::{self, Holder};
use super::{Jarred, Lost, Place, WRITE_STALL, Watch, far_name, link, place, quit_ended, tokens};
use crate::handover_fault::{self, Point};
use crate::pane::pty_host::PtyHost;
use crate::remote::far_jar::{self, Began, Word};
use crate::remote::given_up::Wanting;
use crate::remote::{Failure, ForwardRequest, ForwardSpec, Link, Ready, ssh};
use crate::state::sessions::{SavedProgramState, SavedRemote};

mod back;
mod doubt;
mod end;
pub mod folder;
mod forwards;
mod images;
pub mod kept;
pub mod mark;
mod pace;
mod tools;

use back::passing;
pub use doubt::{Doubt, PROGRAM_NOT_TOLD, held_for_its_prompt};
pub use end::end_there;
pub use images::GivenUp;
use pace::{Pace, wanted};

/// A tab whose program runs on another host.
#[derive(Debug, Clone)]
pub struct FarTab {
    /// Its tab's id, which a restart keeps: what its last start is kept by.
    pub id: String,
    /// Its host's name in `[remote.hosts]`.
    pub host: String,
    /// The directory there its program starts in: `~`, one under it, or an
    /// absolute one.
    pub cwd: String,
    /// Where its forwards, tokens and marks are, when not this user's own
    /// place: a test's.
    pub place: Option<Place>,
    jar: Arc<Mutex<FarJar>>,
    /// The connection its start has made, until the tab's pane has it.
    made: Arc<Mutex<Made>>,
    /// On what a closed tab leaves to end: the login of its host, which goes on
    /// for that end when the tab's own start gives it up.
    login: Option<Arc<Wanting<'static>>>,
    /// What its agent reaches spyc by.
    tools: tools::Tools,
}

/// A start's connection to its jar, and whether the tab has been let go to
/// another spyc.
#[derive(Debug, Default)]
struct Made {
    let_go: bool,
    link: Weak<link::Link>,
}

/// The jar a remote tab's last start named.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FarJar {
    /// Its socket there; empty before any start.
    pub socket: String,
    /// Its instance, as the jar says it; empty until spyc has heard it.
    pub instance: String,
    /// Its host said it has gone, or that the start never was.
    pub gone: bool,
    /// spyc has asked it to run its program, or may have: a jar no owner
    /// asks ends having run nothing.
    asked: bool,
    /// Its jar was heard, or a save says its program ran: a host with no
    /// record of it has lost it, not never had it.
    heard: bool,
    /// Why its host couldn't say that it has gone.
    pub doubt: Option<Doubt>,
    /// The doubt `^a R` last asked the user about, for a yes to answer that one
    /// alone.
    asked_about: Option<Doubt>,
    /// Why spyc last failed to reach it while its host said it ran.
    trouble: String,
    /// Its start under way waits for its host, which can't be reached.
    away: bool,
    /// It waits because the user disconnected its host.
    cut_off: bool,
    /// `away` or `cut_off` changed since the tab last looked.
    away_changed: bool,
    /// When its program was last taken back, and the pause a next take-back
    /// begins with should its connection end as soon.
    taken: Option<(Instant, Pace)>,
    /// Nothing more is started for this pane of the tab: it closed, or
    /// another took its place.
    closed: bool,
    /// What it may run is the next pane's to end.
    passed_on: bool,
    /// Its closed project is open again: the end of it stops ([`end`]).
    reopened: bool,
}

impl FarJar {
    /// Whether its program may run there now.
    pub const fn may_run(&self) -> bool {
        !self.socket.is_empty() && !self.gone
    }

    /// Whether its host can't be reached for the start under way.
    pub const fn away(&self) -> bool {
        self.away
    }

    /// Whether that is because the user disconnected its host.
    pub const fn cut_off(&self) -> bool {
        self.away && self.cut_off
    }

    /// The name its start was sent under.
    fn name(&self) -> &str {
        self.socket
            .rsplit_once('/')
            .map_or(self.socket.as_str(), |(_, file)| file)
            .trim_end_matches(".sock")
    }

    /// Whether its start was sent to this boot of this machine, as its name
    /// says ([`new_name`]).
    fn was_sent_to(&self, at: &Ready) -> bool {
        self.name().starts_with(&at.here)
    }
}

/// The directory a remote tab starts in when none is named: the far home.
pub const FAR_HOME: &str = "~";

impl FarTab {
    /// A new tab, `id`, on `host`, in `cwd` there.
    pub fn new(id: &str, host: &str, cwd: Option<&str>) -> Self {
        Self {
            id: id.to_string(),
            host: host.to_string(),
            cwd: cwd
                .filter(|cwd| !cwd.is_empty())
                .map_or_else(|| FAR_HOME.to_string(), str::to_string),
            place: None,
            jar: Arc::default(),
            made: Arc::default(),
            login: None,
            tools: tools::Tools::default(),
        }
    }

    /// The tab `id` a saved session records as `saved`, in the far directory
    /// `cwd`, its program `ran` so.
    pub fn from_saved(id: &str, saved: &SavedRemote, cwd: &Path, ran: SavedProgramState) -> Self {
        let tab = Self::new(id, &saved.host, cwd.to_str());
        *tab.lock() = FarJar {
            socket: saved.socket.clone(),
            instance: saved.instance.clone(),
            gone: ran == SavedProgramState::Ended,
            asked: true,
            heard: ran == SavedProgramState::Running || !saved.instance.is_empty(),
            ..FarJar::default()
        };
        tab
    }

    /// What a saved session records of it: no jar once that has gone.
    pub fn saved(&self) -> SavedRemote {
        let jar = self.jar();
        let host = self.host.clone();
        if !jar.may_run() {
            return SavedRemote {
                host,
                ..SavedRemote::default()
            };
        }
        SavedRemote {
            host,
            instance: jar.instance,
            socket: jar.socket,
        }
    }

    /// The tab for a pane that takes this one's place, which is to end what
    /// this one may run: this one starts nothing from here on.
    #[must_use]
    pub fn pass_on(&self) -> Self {
        let mut jar = self.lock();
        jar.closed = true;
        jar.passed_on = true;
        let next = FarJar {
            closed: false,
            passed_on: false,
            ..jar.clone()
        };
        drop(jar);
        self.tools.close();
        Self {
            jar: Arc::new(Mutex::new(next)),
            made: Arc::default(),
            tools: self.tools.anew(),
            ..self.clone()
        }
    }

    /// The tab is another spyc's from here on: its start sends nothing more,
    /// and what that start has just taken is let go, now or as it is made.
    /// Whether a connection was ended here.
    pub fn lets_far_start_go(&self) -> bool {
        let _ = self.pass_on();
        let mut made = self.made.lock().unwrap_or_else(PoisonError::into_inner);
        made.let_go = true;
        let link = made.link.upgrade();
        drop(made);
        link.map(|link| super::Signals(link).sever()).is_some()
    }

    /// Its start has made `jarred`, which goes at once if the tab has.
    fn far_start_made(&self, jarred: &Jarred) {
        let Some(signals) = &jarred.signals else {
            return;
        };
        let mut made = self.made.lock().unwrap_or_else(PoisonError::into_inner);
        made.link = Arc::downgrade(&signals.0);
        if made.let_go {
            let _step = handover_fault::step();
            signals.sever();
            handover_fault::reached(Point::StartForgotten);
        }
    }

    /// Whether a start of it was kept here and not yet known to have
    /// gone: a program its save doesn't name may run on its host.
    pub fn start_kept(&self) -> bool {
        let tokens = match &self.place {
            Some(place) => Ok(place.tokens.clone()),
            None => place::tokens_dir(),
        };
        tokens.is_ok_and(|tokens| mark::beside(&tokens, &self.id, &self.host).is_some())
    }

    /// The tab closes: nothing is started for it from here on. What it may
    /// run there, for [`end_there`]; `None` when that is nothing, or another
    /// pane's to end.
    pub fn close(&self) -> Option<Self> {
        let mut jar = self.lock();
        jar.closed = true;
        let ends = jar.may_run() && !jar.passed_on;
        drop(jar);
        self.tools.close();
        ends.then(|| Self {
            login: Some(Arc::new(ssh::hosts().wanting(&self.host))),
            ..self.pass_on().with_tools(None)
        })
    }

    /// At a quit, leave what this closed tab may run to the next spyc, its host
    /// not reached: no login goes on to end it.
    pub fn leave(&mut self) {
        self.login = None;
    }

    /// This closed tab as it is remembered once it has ended: that wants no login.
    #[must_use]
    pub fn remembered(&self) -> Self {
        let mut tab = self.clone();
        tab.leave();
        tab
    }

    /// Whether [`Self::leave`] left it.
    pub const fn is_left(&self) -> bool {
        self.login.is_none()
    }

    /// Name the jar at `socket` as its own, on disk and then here, unless the
    /// tab has closed.
    fn names_far_jar(&self, place: &Place, socket: &str, command: &str) -> anyhow::Result<()> {
        let mut jar = self.lock();
        anyhow::ensure!(!jar.closed, "its tab closed, so nothing was started");
        mark::keep(place, &mark::Mark::of_start(self, socket, command))?;
        *jar = FarJar {
            socket: socket.to_string(),
            ..FarJar::default()
        };
        drop(jar);
        Ok(())
    }

    /// Its jar has gone: its token and its mark go, and the tab names none.
    fn forget_far_jar(&self, place: &Place) {
        let _step = handover_fault::step();
        let socket = self.jar_gone();
        tokens::forget(place, &forwards::token_of(place, &self.host, &socket));
        let _ = crate::state::private::remove(&forwards::listens(place, &self.host, &socket));
        handover_fault::reached(Point::StartForgotten);
        mark::forget(place, &self.id, &self.host, &socket);
    }

    /// Its jar has gone, as the tab has it now: the jar's socket there. What
    /// is kept of it on disk goes with the tab's next start.
    pub fn jar_gone(&self) -> String {
        let mut jar = self.lock();
        jar.gone = true;
        let socket = jar.socket.clone();
        drop(jar);
        self.tools.close();
        socket
    }

    /// Its program's exit came over its own connection, and the jar goes.
    pub fn saw_far_end(&self) {
        if let Ok(place) = self.this_place() {
            self.forget_far_jar(&place);
        }
        self.lock().gone = true;
    }

    /// Where its forwards, tokens and marks are.
    fn this_place(&self) -> anyhow::Result<Place> {
        self.place.clone().map_or_else(Place::for_this_user, Ok)
    }

    /// An owner's hello follows, which may start the program: noted first,
    /// unless the tab has closed.
    fn asks(&self) -> anyhow::Result<()> {
        let mut jar = self.lock();
        anyhow::ensure!(
            !jar.closed,
            "its tab closed, so its program wasn't asked for"
        );
        jar.asked = true;
        drop(jar);
        Ok(())
    }

    /// Go by what its last start kept, which a save may be older than.
    fn read_mark(&self, place: &Place) {
        if let Some(kept) = mark::of(place, &self.id, &self.host) {
            let mut jar = self.lock();
            if jar.socket != kept.socket {
                *jar = FarJar {
                    socket: kept.socket,
                    instance: kept.instance,
                    asked: true,
                    closed: jar.closed,
                    ..FarJar::default()
                };
            }
        }
    }

    /// `^a R` asks about `doubt`, or its question was turned down: a yes starts
    /// another program for that doubt alone, not for one found since.
    pub fn asks_about(&self, doubt: Option<Doubt>) {
        self.lock().asked_about = doubt;
    }

    /// Its jar, as last known.
    pub fn jar(&self) -> FarJar {
        self.lock().clone()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, FarJar> {
        self.jar.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The directory there its program starts in, `home` being the far one.
    fn far_dir(&self, home: &str) -> anyhow::Result<PathBuf> {
        let under_home = match self.cwd.strip_prefix('~') {
            _ if self.cwd.starts_with('/') => return Ok(PathBuf::from(&self.cwd)),
            Some("") => "",
            Some(rest) if rest.starts_with('/') => rest.trim_start_matches('/'),
            _ => anyhow::bail!(
                "{} isn't a directory on {} spyc can name: give one from / or from ~/",
                self.cwd,
                self.host
            ),
        };
        anyhow::ensure!(
            home.starts_with('/'),
            "{} gives no home directory, so name one from /",
            self.host
        );
        Ok(Path::new(home).join(under_home))
    }
}

/// Why a remote tab's start runs, which decides what it does with a jar that
/// still runs there and what it does once that has gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// A new tab: its host is reached now, or the tab says why not.
    New,
    /// A restored one: its jar is taken back while it runs, else its program
    /// starts again there.
    Restored,
    /// One a handover gave this spyc: its program is taken back, and nothing
    /// is started in its place once it has gone. A start the last spyc never
    /// got to is made.
    TakenOver,
    /// One opened from what its host lists: taken back while it runs, and never
    /// started, whatever its tab's mark names by now.
    Found,
    /// A restored one whose command gives its agent a prompt: taken back while
    /// it runs, and never started, which would send the prompt again.
    OnlyBack,
    /// The connection to its jar ended ([`back`]): its program is taken back,
    /// and nothing is started in its place.
    Back,
    /// `^a R`: its program is ended there, and starts again.
    Again,
}

/// A remote tab's start, on its worker.
pub struct FarStart<'a> {
    pub tab: &'a FarTab,
    pub reason: Why,
    /// The program, for the far `/bin/sh`; empty, the far user's shell.
    pub command: &'a str,
    pub size: (u16, u16),
    pub place: Place,
    /// Whether the tab still wants it, and its screen; `None` once closed.
    pub watch: Option<&'a Watch>,
}

/// What a start does next.
enum Next {
    /// Send a start.
    Start,
    /// Ask the host what became of the last one.
    Ask,
    /// The tab's program, or a stand-in saying why it can't be had.
    Done(Box<Jarred>),
}

impl FarStart<'_> {
    /// The tab's program on its host, started once, or a stand-in saying why
    /// there is none. It waits on the host for as long as the tab is open
    /// once a program of the tab's may run there, or is to be started again.
    pub fn run_far_start(&self) -> anyhow::Result<Jarred> {
        let _asking = self.watch.map(Watch::waits_while_open);
        let mut pace = self.first_pause()?;
        let (mut said, mut told) = (String::new(), 0);
        // Whether the jar asked about is one this start sent for.
        let mut own = false;
        if !matches!(self.reason, Why::New | Why::Found) {
            self.tab.read_mark(&self.place);
        }
        if self.reason == Why::Back {
            self.tab.lock().trouble.clear();
        }
        let jar = self.tab.jar();
        if jar.gone && !jar.socket.is_empty() {
            self.tab.forget_far_jar(&self.place);
        }
        let mut next = match self.instead_of_starting(jar.heard) {
            _ if jar.may_run() => Next::Ask,
            // Its host isn't needed to say so.
            Some(left) => return Ok(left),
            None => Next::Start,
        };
        loop {
            wanted(self.watch)?;
            let (link, at) = match self.reach_host(&mut told, &mut said) {
                Some(Ok(reached)) => reached,
                Some(Err(e)) => {
                    self.unreached(&e, &mut said)?;
                    if !passing(&e) {
                        return Ok(self.left_for(&e));
                    }
                    continue;
                }
                None => continue,
            };
            let host = Reached {
                start: self,
                link,
                at,
            };
            let went = match next {
                // Another spyc's start of this tab, sent since, is found here.
                Next::Start if !own && self.found_since() => host.ask_host(own),
                Next::Start => {
                    own = true;
                    host.send_start()
                }
                Next::Ask => host.ask_host(own),
                Next::Done(jarred) => {
                    if jarred.signals.is_some() {
                        self.tab.taken_back(pace);
                    }
                    return Ok(*jarred);
                }
            };
            next = match went {
                Ok(Next::Ask) => {
                    pace.wait(self.watch)?;
                    Next::Ask
                }
                Ok(next) => next,
                Err(Unsettled::Fails(e)) => return Err(e),
                Err(Unsettled::Unknown(why) | Unsettled::Unheard(why)) => {
                    self.say(
                        &mut said,
                        format!(
                            "Its program may be running on {}: {why}. Nothing is started until \
                             {} says; asking it again…",
                            self.tab.host, self.tab.host
                        ),
                    );
                    pace.wait(self.watch)?;
                    Next::Ask
                }
            };
        }
    }

    /// The stand-in for a tab whose program isn't started once it has gone;
    /// `ran` when it is known to have run.
    fn instead_of_starting(&self, ran: bool) -> Option<Jarred> {
        match self.reason {
            Why::Found | Why::TakenOver if ran || self.reason == Why::Found => {
                let why = doubt::ended_before(&self.tab.host);
                Some(super::ended_unknown(&why, self.size))
            }
            Why::Back => {
                let why = doubt::ended_meanwhile(&self.tab.host);
                Some(super::ended_unknown(&why, self.size))
            }
            Why::OnlyBack => Some(doubt::held(held_for_its_prompt(self.command), self.size)),
            _ => None,
        }
    }

    /// Whether a start of this tab was kept since its last jar went: one the
    /// spyc that handed the tab over sent as it left.
    fn found_since(&self) -> bool {
        if self.reason != Why::New {
            self.tab.read_mark(&self.place);
        }
        self.tab.jar().may_run()
    }
}

/// Why a step came to nothing.
enum Unsettled {
    /// The tab's start fails: nothing of it runs.
    Fails(anyhow::Error),
    /// Its program may run there: why it can't be told.
    Unknown(String),
    /// So may it, the host itself not answering.
    Unheard(String),
}

impl From<anyhow::Error> for Unsettled {
    fn from(e: anyhow::Error) -> Self {
        Self::Fails(e)
    }
}

/// A start with its host reached.
struct Reached<'a> {
    start: &'a FarStart<'a>,
    link: Link,
    at: Ready,
}

impl Reached<'_> {
    /// Send the tab's start, its name and token kept first.
    fn send_start(&self) -> Result<Next, Unsettled> {
        let tab = self.start.tab;
        // Refused before anything is named or kept.
        let cwd = tab.far_dir(&self.at.home)?;
        let name = new_name(&self.at.here, &tab.id)?;
        let socket = format!("{}/{name}.sock", self.at.sockets.trim_end_matches('/'));
        forwards::fits_there(&tab.host, &self.at, &socket)?;
        self.forward_of(&socket)?;
        let token = tokens::new()?;
        self.keep_named(&socket, &token)?;
        let env = far_env(self.tools().as_deref(), &tab.id);
        let input = self.start_bytes(&name, &socket, token, cwd, &env);
        crate::pause::at("remote.start-named");
        match far_jar::start(&self.link, &self.at, &name, &input) {
            Began::Ready(instance) => {
                let mut jar = tab.lock();
                jar.instance = instance;
                jar.heard = true;
                drop(jar);
                crate::pause::at("remote.started");
                self.take_far_jar(true)
            }
            Began::Refused(why) => {
                self.start.tab.forget_far_jar(&self.start.place);
                Err(Unsettled::Fails(anyhow::anyhow!(
                    "{} didn't start it: {}",
                    tab.host,
                    spyc_jar::clean::shown(&why, spyc_jar::client::SHOWN_AT_MOST)
                )))
            }
            // SPYC-TRAP(remote-start-once): the start was sent, so its host
            // is asked for it; it isn't said not to have started.
            Began::Unheard(why) => Err(Unsettled::Unheard(shown(&why))),
        }
    }

    /// Name the jar at `socket` as the tab's, on disk and then in the tab,
    /// unless the tab has closed: what closes it ends what it finds named.
    fn keep_named(&self, socket: &str, token: &[u8]) -> anyhow::Result<()> {
        let _step = handover_fault::step();
        let (tab, place) = (self.start.tab, &self.start.place);
        let token_of = forwards::token_of(place, &tab.host, socket);
        tokens::save(place, &token_of, token)?;
        handover_fault::reached(Point::StartAsked);
        let kept = tab.names_far_jar(place, socket, self.start.command);
        if kept.is_err() {
            tokens::forget(place, &token_of);
            handover_fault::reached(Point::StartForgotten);
        }
        kept
    }

    /// The start `spyc-jar --wire 1 --detach --env` reads.
    fn start_bytes(
        &self,
        name: &str,
        socket: &str,
        token: Vec<u8>,
        cwd: PathBuf,
        env: &[(OsString, OsString)],
    ) -> Vec<u8> {
        let (rows, cols) = self.start.size;
        let command = if self.start.command.trim().is_empty() {
            LOGIN_SHELL
        } else {
            self.start.command
        };
        // SPYC-TRAP(jar-token-stdin): on ssh's standard input, never an
        // argument.
        let mut input = spyc_jar::cli::Start {
            token,
            socket: PathBuf::from(socket),
            cwd: Some(cwd),
            rows,
            cols,
            hold: Some(self.start.place.hold),
            exit_linger: None,
            argv: far_jar::noting_itself(&self.at, name, command),
        }
        .encode();
        input.extend(spyc_jar::cli::Start::env_bytes(env));
        input
    }

    /// Ask the host about the jar the tab names; `own` when this start sent
    /// for it.
    fn ask_host(&self, own: bool) -> Result<Next, Unsettled> {
        let jar = self.start.tab.jar();
        let word = far_jar::ask(&self.link, &self.at, jar.name(), &jar.socket)
            .map_err(|e| Unsettled::Unheard(e.to_string()))?;
        match word {
            Word::Unknown(why) => Err(Unsettled::Unknown(shown(&why))),
            Word::Left(pid) => Ok(self.in_doubt(Doubt::Left(pid), jar.asked_about)),
            Word::Elsewhere => Ok(self.in_doubt(Doubt::Elsewhere, jar.asked_about)),
            // SPYC-TRAP(remote-gone-on-evidence): no record of a program that
            // ran, or of a start sent to another machine or boot, isn't its end.
            Word::Never if jar.heard || !jar.was_sent_to(&self.at) => {
                Ok(self.in_doubt(Doubt::NoRecord, jar.asked_about))
            }
            Word::Runs(instance) => {
                if let (Some(instance), false) = (&instance, jar.instance.is_empty())
                    && *instance != jar.instance
                {
                    return Ok(Next::Done(Box::new(self.start.left(&format!(
                        "The jar at {} on {} is another jar, not this tab's, so nothing was \
                         taken back or started.\n^a x closes this tab.",
                        jar.socket, self.start.tab.host
                    )))));
                }
                let mut now = self.start.tab.lock();
                if let Some(instance) = instance {
                    now.instance = instance;
                }
                now.heard = true;
                (now.doubt, now.asked_about) = (None, None);
                if now.reopened {
                    return Ok(Next::Ask);
                }
                let ends = self.start.reason == Why::Again && !own && jar.asked_about.is_none();
                now.gone |= ends && !jar.asked;
                drop(now);
                // One in doubt that runs after all is taken back: the user
                // was asked about another, not about ending this one.
                if ends {
                    return if jar.asked {
                        self.end_far_program()
                    } else {
                        // It holds its program for an owner that won't come,
                        // and goes having run nothing.
                        self.start.tab.forget_far_jar(&self.start.place);
                        Ok(Next::Start)
                    };
                }
                self.take_far_jar(own)
            }
            word @ (Word::Gone | Word::Never) => {
                // SPYC-TRAP(remote-gone-on-evidence): the host's word, and
                // only it, lets the jar and its token go.
                self.start.tab.forget_far_jar(&self.start.place);
                let ran = word == Word::Gone;
                if !own && let Some(left) = self.start.instead_of_starting(ran) {
                    return Ok(Next::Done(Box::new(left)));
                }
                if own && jar.asked {
                    let trouble = if jar.trouble.is_empty() {
                        String::new()
                    } else {
                        format!(" ({})", jar.trouble)
                    };
                    return Ok(Next::Done(Box::new(super::ended(
                        &format!(
                            "This tab's program on {} ended, or never ran, before the tab reached \
                             it{trouble}.\n^a R starts it again; ^a x closes this tab.",
                            self.start.tab.host,
                        ),
                        Lost::Gone,
                        self.start.size,
                    ))));
                }
                Ok(Next::Start)
            }
        }
    }

    /// Its host can't say that its last program has gone: the tab stays, still
    /// naming that program, unless the user has said yes to just this doubt.
    fn in_doubt(&self, doubt: Doubt, before: Option<Doubt>) -> Next {
        let tab = self.start.tab;
        if self.start.reason == Why::Again && before.is_some_and(|said| said.same(doubt)) {
            tab.forget_far_jar(&self.start.place);
            return Next::Start;
        }
        let mut jar = tab.lock();
        (jar.doubt, jar.asked_about) = (Some(doubt), None);
        drop(jar);
        let why = doubt.screen(&tab.host);
        Next::Done(Box::new(super::ended(
            &why,
            Lost::Unreached,
            self.start.size,
        )))
    }

    /// Take the tab's jar as its owner; `own` when this start sent for it,
    /// so that its program has said nothing a tab has seen.
    fn take_far_jar(&self, own: bool) -> Result<Next, Unsettled> {
        let tab = self.start.tab;
        wanted(self.start.watch)?;
        let jar = tab.jar();
        let forward = self.forward_of(&jar.socket)?;
        let _asking = self.start.watch.map(Watch::reads_while_wanted);
        let token_of = forwards::token_of(&self.start.place, &tab.host, &jar.socket);
        let Some(token) = tokens::load(&self.start.place, &token_of) else {
            return Ok(self.done(&format!(
                "This spyc keeps no token for this tab's jar on {}, so it can't take its program \
                 back, and nothing was started.\n^a x closes this tab.",
                tab.host
            )));
        };
        self.forward(&forward, &jar.socket)
            .map_err(Unsettled::Unknown)?;
        let tools = if own { self.tools_open() } else { self.tools() };
        tab.asks()?;
        let (place, waits) = (&self.start.place, self.waits_for_its_jar());
        let (mut client, welcome) =
            match place::connect_owner_asking(place, &forward, &token, waits) {
                Ok(answered) => answered,
                Err(e) => return self.not_taken(&e, &forward),
            };
        if matches!(self.start.reason, Why::Restored | Why::OnlyBack)
            && !own
            && quit_ended::ended_by_quit(&mut client, 0).map_err(|e| self.unanswered(&e))?
        {
            return Ok(Next::Ask);
        }
        let jarred = self
            .connected(client, welcome, &forward, own)
            .and_then(|jarred| Self::names_tools(tools, &jarred).map(|()| jarred))
            .map_err(|e| self.unanswered(&e))?;
        tab.far_start_made(&jarred);
        Ok(Next::Done(Box::new(jarred)))
    }

    /// The jar `client` just became the owner of, as a tab's.
    fn connected(
        &self,
        client: Client,
        welcome: Msg,
        forward: &Path,
        own: bool,
    ) -> anyhow::Result<Jarred> {
        let (place, size) = (&self.start.place, self.start.size);
        let host = Some(self.start.tab.host.as_str());
        let jarred = if own {
            let Msg::Welcome {
                base,
                child_pid: pid,
                ..
            } = welcome
            else {
                anyhow::bail!("expected a welcome, got {welcome:?}");
            };
            let from = super::Resume {
                pid,
                replay: base,
                offsets: super::offsets::Offsets::new(base),
                gate: super::ReplayGate::open(),
                far: host.map(str::to_string),
            };
            super::connect(client, from, forward, size, place.repaint_hold)?
        } else {
            take::take(client, welcome, place, forward, size, None, host)?
        };
        // The forward is a path of this machine's: no save or restart reads it
        // as the tab's jar, which [`FarTab`] names.
        Ok(Jarred {
            socket: None,
            process: None,
            ..jarred
        })
    }

    /// Why the jar didn't take this spyc as its owner, `e` its answer or that
    /// there was none.
    fn not_taken(&self, e: &anyhow::Error, forward: &Path) -> Result<Next, Unsettled> {
        let host = &self.start.tab.host;
        if back::hello_cut_short(e) {
            return Err(Unsettled::Unheard(
                "the link stood still as its jar there was asked".into(),
            ));
        }
        if let Some(refusal) = e.downcast_ref::<Refusal>() {
            if refusal.reason != reason::OWNER_PRESENT {
                return Ok(self.done(&format!(
                    "This tab's jar on {host} refused this spyc ({}), so its program was neither \
                     taken back nor started again, and may run on there.\n^a x ends it, if the \
                     jar lets it, and closes this tab.",
                    spyc_jar::clean::shown(&refusal.why, spyc_jar::client::SHOWN_AT_MOST)
                )));
            }
            let holder = take::holder_far(forward);
            if holder == Some(Holder::Unnamed) && self.taken_meanwhile() {
                return Ok(self.done(&format!(
                    "A terminal (spyc attach) has this tab's program on {host}, so it wasn't \
                     taken back.\n^a x closes this tab."
                )));
            }
            if matches!(holder, Some(Holder::Other(_))) {
                if self.start.reason == Why::Found {
                    self.start.tab.is_anothers();
                }
                return Ok(self.done(&format!(
                    "Another spyc has this tab's program on {host}, so it was neither taken back \
                     nor started again.\n^a x closes this tab."
                )));
            }
            return Err(Unsettled::Unknown(
                "an earlier connection to its jar there hasn't closed yet".into(),
            ));
        }
        if let Some(met) = spyc_jar::client::met_in(e) {
            return Ok(self.done(&link::met_screen(met)));
        }
        let mut trouble = format!("its jar there can't be reached through ssh ({e:#})");
        // Taken here and closed with no answer, as when sshd won't forward.
        if super::end_held::closed_unanswered(e) {
            let _ = write!(
                trouble,
                ": does {host}'s sshd allow forwarding (AllowTcpForwarding, \
                 AllowStreamLocalForwarding)?"
            );
        }
        self.start.tab.lock().trouble.clone_from(&trouble);
        Err(Unsettled::Unknown(trouble))
    }

    fn unanswered(&self, e: &anyhow::Error) -> Unsettled {
        let trouble = format!("its jar there stopped answering ({e:#})");
        self.start.tab.lock().trouble.clone_from(&trouble);
        Unsettled::Unheard(trouble)
    }

    /// End the program in the tab's jar there, as its owner, and ask after it.
    fn end_far_program(&self) -> Result<Next, Unsettled> {
        mark::takes_a_far_start(Some(&self.start.place))?;
        let jarred = match self.take_far_jar(false)? {
            Next::Done(jarred) if jarred.signals.is_some() => jarred,
            other => return Ok(other),
        };
        // Open again by now: that tab takes it back.
        if let Some(signals) = &jarred.signals
            && self.start.tab.jar().reopened
        {
            signals.close_and_wait(Instant::now() + WRITE_STALL);
            return Ok(Next::Ask);
        }
        let mut host = PtyHost::around_jar(*jarred, self.start.size)?;
        host.end_unless_restarted(END_GRACE);
        host.close_jar_and_wait(Instant::now() + WRITE_STALL);
        Ok(Next::Ask)
    }

    fn done(&self, why: &str) -> Next {
        Next::Done(Box::new(self.start.left(why)))
    }

    /// Where the forward to the jar at `socket` there listens here.
    fn forward_of(&self, socket: &str) -> anyhow::Result<PathBuf> {
        forwards::ready(&self.start.place, &self.start.tab.host, socket)
    }

    /// Have the master forward `local` here to `socket` there; one it
    /// forwards already stays, unless what it listens on here has been tidied
    /// away, as macOS does in `$TMPDIR` after three days.
    fn forward(&self, local: &Path, socket: &str) -> Result<(), String> {
        let spec = forwards::spec(local, socket)?;
        let ask = |request| {
            (self.link.ask_forward(request, ForwardSpec::Local(&spec))).map_err(|e| e.to_string())
        };
        ask(ForwardRequest::Forward)?;
        if local.symlink_metadata().is_err() {
            ask(ForwardRequest::Cancel)?;
            ask(ForwardRequest::Forward)?;
        }
        Ok(())
    }
}

/// Another machine's words, cleaned for a tab's screen.
fn shown(said: &str) -> String {
    spyc_jar::clean::shown(said, spyc_jar::client::SHOWN_AT_MOST)
}

/// How long a program asked to end there has before it is killed.
const END_GRACE: Duration = Duration::from_millis(250);

/// The far user's own shell, as a login one.
const LOGIN_SHELL: &str = "exec \"${SHELL:-/bin/sh}\" -l";

/// The variables a program there gets from here, beside what its host gives
/// it: what its terminal is, and, when spyc's `tools` have a socket there, that
/// one and the tab's id. No path of this machine's goes, nor its ssh agent.
// SPYC-TRAP(remote-env-is-the-hosts): a local path on another host names
// nothing, or something else.
fn far_env(tools: Option<&str>, tab: &str) -> Vec<(OsString, OsString)> {
    let tools = tools.map(|there| [("SPYC_MCP_SOCK", there), ("SPYC_PANE_ID", tab)]);
    [("TERM", "xterm-256color"), ("COLORTERM", "truecolor")]
        .into_iter()
        .chain(tools.into_iter().flatten())
        .map(|(k, v)| (OsString::from(k), OsString::from(v)))
        .collect()
}

/// A start's name: 16 hex digits no other start has, `here`, the boot of the
/// machine it is sent to (`Ready::here`), first, and then what a program there
/// knows its own tab's jar by ([`far_name::far_name`]).
fn new_name(here: &str, tab: &str) -> anyhow::Result<String> {
    let random = String::from_utf8(tokens::new()?)?;
    Ok(far_name::far_name(here, tab, &random))
}

#[cfg(test)]
#[path = "remote_tests.rs"]
mod tests;
