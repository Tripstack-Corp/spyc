//! A tab whose connection to its jar on another host ended, taken back by itself
//! ([`Why::Back`], #2350): the jar let spyc go while the link stood still, or
//! `ssh` ended with the link. Both are one road. Its worker asks the host what
//! became of the jar, once the host is connected, and takes the jar while it runs
//! by the token the tab has kept. It starts nothing, and leaves the jar to
//! an owner that took it meanwhile.
//!
//! While a host can't be reached each of its tabs waits for one try at it
//! (`remote::away`), and says why. Where `ssh` would ask for something it
//! says that, and the user's `^a R` has the host tried again.

use std::time::Instant;

use spyc_jar::client::Refusal;
use spyc_jar::proto::reason;

use super::super::{ADOPT_WAIT, Signals, Watch};
use super::{Failure, FarStart, FarTab, Jarred, Link, Lost, Pace, Reached, Ready, Why, ssh};

/// Whether trying a host again may mend `failure`: a connection that couldn't
/// be made, or went, or that the user ended, or a command the host ended.
pub(super) const fn passing(failure: &Failure) -> bool {
    matches!(
        failure,
        Failure::CantConnect(_) | Failure::Lost { .. } | Failure::Ended { .. } | Failure::CutOff
    )
}

/// Whether `e` is a jar's answer to a hello that didn't come whole in its time,
/// as a link that stands still cuts one: it refuses nobody.
pub(super) fn hello_cut_short(e: &anyhow::Error) -> bool {
    e.downcast_ref::<Refusal>()
        .is_some_and(|refusal| refusal.reason == reason::INVALID)
}

/// What a tab says as its link to `host` has dropped.
pub(super) fn dropped(host: &str) -> String {
    format!(
        "The link to {host} dropped. Unless this tab's program has ended, it runs on there, and \
         the tab takes it back by itself once {host} answers. What you type here meanwhile is \
         kept, and sent once it is back. ^a x ends the program and closes the tab."
    )
}

/// What a tab says once the user has disconnected `host`, on which its program
/// `may_run`.
fn cut_off(host: &str, may_run: bool) -> String {
    let program = if may_run {
        "Unless this tab's program has ended, it runs on there, and the tab takes it back once"
    } else {
        "This tab's program starts there once"
    };
    format!(
        "You disconnected {host}. {program} you connect {host} again: ^a R here does that, as do \
         :remote connect {host} and c in Space h."
    )
}

impl Signals {
    /// Whether this jar is on another host.
    pub fn runs_far(&self) -> bool {
        self.0.far.is_some()
    }

    /// The process group its program leads, by that host's own number.
    pub fn leads(&self) -> Option<u32> {
        Some(self.0.leads).filter(|group| *group != 0)
    }

    /// Whether the connection to a jar on another host ended, spyc not having
    /// ended it: its tab is to be taken back.
    pub fn link_lost(&self) -> bool {
        self.0.lost.load(std::sync::atomic::Ordering::Acquire)
    }
}

impl FarTab {
    /// Note whether its host is out of reach for the start under way; whether
    /// that is news.
    fn is_away(&self, away: bool) -> bool {
        let mut jar = self.lock();
        let news = jar.away != away;
        jar.away = away;
        jar.away_changed |= news;
        news
    }

    /// Note whether that is because the user disconnected its host.
    fn is_cut_off(&self, cut_off: bool) {
        let mut jar = self.lock();
        jar.away_changed |= jar.cut_off != cut_off;
        jar.cut_off = cut_off;
    }

    /// Whether [`super::FarJar::away`] changed since last asked.
    pub fn take_away_change(&self) -> bool {
        std::mem::take(&mut self.lock().away_changed)
    }

    /// Its program was just taken back, `pace` being the pause a next
    /// take-back begins with should the connection end as soon.
    pub(super) fn taken_back(&self, pace: Pace) {
        self.lock().taken = Some((Instant::now(), pace));
    }
}

impl FarStart<'_> {
    /// Before a take-back: the pause to go on with. A jar that takes spyc and
    /// loses it at once is asked for no more often than any other try.
    pub(super) fn first_pause(&self) -> anyhow::Result<Pace> {
        let taken = self.tab.jar().taken;
        match taken {
            Some((at, mut pace)) if self.reason == Why::Back && at.elapsed() < Pace::MOST => {
                pace.wait(self.watch)?;
                Ok(pace)
            }
            _ => Ok(Pace::new()),
        }
    }

    /// The host, connected first when it has to be: by one try for all its tabs,
    /// `told` of so many that failed. `None` once the tab has closed. A new tab
    /// nothing of which can run there has a try of its own, and fails with it.
    pub(super) fn reach_host(
        &self,
        told: &mut u64,
        said: &mut String,
    ) -> Option<Result<(Link, Ready), Failure>> {
        let (hosts, host) = (ssh::hosts(), &self.tab.machine());
        if self.reason == Why::New && !self.tab.jar().may_run() {
            return Some(hosts.reach(host));
        }
        if self.reason == Why::Back
            && hosts.connected(host).is_none()
            && self.tab.is_away(true)
            && !hosts.is_cut_off(host)
        {
            self.say(said, dropped(&self.tab.host));
        }
        // The name may come to stand for another machine meanwhile, and the
        // tab's is then known by something else.
        let same = || self.tab.machine() == *host;
        let wanted = || self.watch.is_none_or(Watch::wanted) && same();
        let reached = hosts.reach_again(host, told, wanted).filter(|_| same());
        if !same() {
            // How many tries it has heard of was of the other's.
            *told = 0;
        }
        self.tab.is_away(!matches!(reached, Some(Ok(_))));
        let cut_off = matches!(reached, Some(Err(Failure::CutOff)));
        self.tab.is_cut_off(cut_off);
        reached
    }

    /// Say `line` on the tab's screen, once in a row.
    pub(super) fn say(&self, said: &mut String, line: String) {
        if *said != line {
            if let Some(watch) = self.watch {
                watch.say(&line);
            }
            *said = line;
        }
    }

    /// The host can't be reached: a new tab, nothing of which can run there,
    /// fails, as does one no try will reach the host for; any other says so,
    /// and what it waits for.
    pub(super) fn unreached(&self, e: &Failure, said: &mut String) -> anyhow::Result<()> {
        let host = &self.tab.host;
        let jar = self.tab.jar();
        if !jar.may_run() && (self.reason == Why::New || !passing(e)) {
            anyhow::bail!("{host}: {e}");
        }
        if *e == Failure::CutOff {
            self.say(said, cut_off(host, jar.may_run()));
            return Ok(());
        }
        let dropped = if self.reason == Why::Back {
            format!("The link to {host} dropped, and it")
        } else {
            host.clone()
        };
        let program = if jar.may_run() {
            "Its program may still run there, so nothing is started until it answers"
        } else {
            "Its program starts there once it can be"
        };
        let next = if e.would_ask() {
            format!(
                "ssh would ask you for something there, and spyc never asks for it here: log in to \
                 {host} with ssh in a terminal, or unlock your key, then press ^a R to try again"
            )
        } else {
            "trying it again…".into()
        };
        self.say(
            said,
            format!("{dropped} can't be reached ({e}). {program}; {next}"),
        );
        Ok(())
    }

    /// The stand-in for a tab whose host no try will reach, `e` saying why:
    /// its program isn't said to have ended.
    pub(super) fn left_for(&self, e: &Failure) -> Jarred {
        self.left(&format!(
            "{} can't be used ({e}), so nothing was started, and what this tab ran there may \
             still run.\n^a R tries again; ^a x closes this tab.",
            self.tab.host
        ))
    }

    /// A tab left `detached`, `why` on its screen.
    pub(super) fn left(&self, why: &str) -> Jarred {
        super::super::ended(why, Lost::Held, self.size)
    }
}

impl Reached<'_> {
    /// Whether an owner that gives no word of itself is another's: the jar let
    /// this spyc's own connection go before this take-back, which has left
    /// none of its own there.
    pub(super) fn taken_meanwhile(&self) -> bool {
        self.start.reason == Why::Back && self.start.tab.jar().trouble.is_empty()
    }

    /// What spyc's connections know the machine by that this start has reached.
    pub(super) fn machine(&self) -> String {
        ssh::hosts().known_as(&self.start.tab.host, &self.link.alias)
    }

    /// Whether to go on waiting for the jar to take this spyc: while ssh lives,
    /// and no longer than for any jar.
    pub(super) fn waits_for_its_jar(&self) -> impl Fn() -> bool + use<'_> {
        let until = Instant::now() + ADOPT_WAIT;
        move || Instant::now() < until && ssh::hosts().connected(&self.machine()).is_some()
    }
}
