//! The `spyc` that follows its `spyc-jar` to a host (#2874). A tab needs the jar
//! alone, so a host is ready once that is there; `spyc`, thirty times as large,
//! comes behind it through the same connection, on a thread of its own, and what
//! needs it there waits for it ([`Behind::there`]).
//!
//! **Keys go first.** ssh carries every channel of a connection in one stream, so
//! what is sent is what a key typed after it waits for. The far side says how much
//! it has as it comes, and no more is under way than keeps that answer within
//! [`Room::SPARE`] of what the link itself takes: less as it is used for anything
//! else, more as it is free.
//!
//! **A copy that is cut** leaves its part under a name of its own (`$p`), that
//! nothing runs, and the next one goes on from there. Its SHA-256 is that of the
//! whole program before it takes the program's name; else the part goes and the
//! copy starts over. One spyc at a time writes it: another waits for as long as it
//! grows or is checked, and takes over one that has stood still for [`STANDS`]
//! seconds.
//!
//! **A host that allows one session at a time** has no room for it beside the
//! tabs: there `spyc` goes before the host is ready
//! ([`super::bootstrap`]).
//!
//! The thread ends with the connection, and nothing waits for it: not a quit, an
//! `:upgrade` nor a disconnect.
//!
//! **A copy that stands still** is given up ([`Waits::push`]), and tried again like one
//! that failed. One whose bytes still come never is, however slow. What hangs of it on
//! the host ends with its `ssh` ([`bootstrap::ENDS_WITH_ITS_LINK`]).

use std::collections::VecDeque;
use std::fs::File;
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::os::unix::fs::FileExt as _;
use std::process::{Child, Stdio};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use super::bootstrap::{self, Ready, Wanted};
use super::given_up::{self, Silence, Waits};
use super::ssh::{Hosts, Link, Master, OUTPUT_MAX, Ssh, answer, hosts, last_line};
use super::standing::{self, Busy};
use super::{Failure, Source};
use crate::pane::jar::steps::Doing;

/// How long, in seconds, a part that another spyc writes may stand still before it
/// is taken over.
const STANDS: u32 = 10;
/// The same, while the part is whole and that spyc's script hashes it and has it
/// written to the disk.
const CHECKS: u32 = 120;
/// How often the far side's answers are looked at while a copy goes.
const LOOK: Duration = Duration::from_millis(5);
/// How long, in seconds, the far side pauses between two of them: it starts two
/// programs for each, whatever the size of the copy. Much longer, and one comes too
/// late to tell what a key waits for.
const SAYS: &str = "0.02";
/// The pauses between two tries of a copy that failed over a connection that
/// stands, each twice the last.
const FIRST_PAUSE: Duration = Duration::from_secs(5);
const LONGEST_PAUSE: Duration = Duration::from_mins(10);

/// How much of it is there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Part {
    pub sent: u64,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum How {
    There,
    Comes(Part),
    /// The last try failed: why. Another is made in time, or as someone asks.
    Failed(String),
    /// None is made any more: why.
    Over(String),
}

/// Whether a host has `spyc`, for all who need it there.
#[derive(Debug)]
pub(super) struct Behind {
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Debug)]
struct State {
    how: How,
    /// How many tries have failed.
    failures: u64,
    /// Someone asks for it, so the next try needs no pause.
    asked: bool,
    /// How many wait for it.
    waiting: usize,
}

impl Behind {
    /// Of a host that has it, or of which nothing is known yet.
    pub(super) const fn new() -> Self {
        Self {
            state: Mutex::new(State {
                how: How::There,
                failures: 0,
                asked: false,
                waiting: 0,
            }),
            changed: Condvar::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether a thread is at it.
    fn comes(&self) -> bool {
        matches!(self.lock().how, How::Comes(_) | How::Failed(_))
    }

    /// Have a copy that failed tried again now.
    fn hurry(&self) {
        self.lock().asked = true;
        self.changed.notify_all();
    }

    /// The host has it.
    pub(super) fn is_there(&self) {
        self.is(How::There);
    }

    /// The host lacks it, and it can't be sent: `why`.
    pub(super) fn never(&self, why: String) {
        self.is(How::Over(why));
    }

    fn is(&self, how: How) {
        let mut state = self.lock();
        if matches!(how, How::Failed(_)) {
            state.failures += 1;
            // Whoever asked has this answer; the next one has another try.
            state.asked = false;
        }
        state.how = how;
        drop(state);
        self.changed.notify_all();
    }

    /// How much of it is there, while someone waits for it.
    pub(super) fn waited_for(&self) -> Option<Part> {
        let state = self.lock();
        match state.how {
            How::Comes(part) if state.waiting > 0 => Some(part),
            _ => None,
        }
    }

    /// Wait until the host has it, for as long as it is `wanted`. A copy that
    /// failed is tried again at once, and fails this once it fails too.
    pub(super) fn there(&self, wanted: impl Fn() -> bool) -> Result<(), String> {
        let mut state = self.lock();
        if state.how == How::There {
            return Ok(());
        }
        let before = state.failures;
        state.asked = true;
        state.waiting += 1;
        self.changed.notify_all();
        let went = loop {
            match &state.how {
                How::There => break Ok(()),
                How::Over(why) => break Err(why.clone()),
                How::Failed(why) if state.failures > before => break Err(why.clone()),
                _ if !wanted() => break Err("it isn't wanted any more".into()),
                _ => {}
            }
            // Its reader may go without a word here.
            let waited = self.changed.wait_timeout(state, WANTED);
            state = waited.unwrap_or_else(PoisonError::into_inner).0;
        };
        state.waiting -= 1;
        drop(state);
        went
    }

    /// Wait out `pause`, or until someone asks for it.
    fn pauses(&self, pause: Duration) {
        let unasked = |state: &mut State| !state.asked;
        let waited = (self.changed).wait_timeout_while(self.lock(), pause, unasked);
        drop(waited);
    }
}

impl Hosts {
    /// Wait until the host that `link` goes to has `spyc`, for as long as that is
    /// `wanted`. Blocks.
    fn spyc_there(&self, link: &Link, wanted: impl Fn() -> bool) -> Result<(), String> {
        let masters = self.masters.lock().unwrap_or_else(PoisonError::into_inner);
        let master = masters.values().find(|m| m.has(link));
        let behind = master.map(|m| Arc::clone(&m.behind));
        drop(masters);
        // With none, the connection has gone, as what is asked there finds out.
        behind.map_or(Ok(()), |behind| behind.there(wanted))
    }

    /// Wait until host `name`, which is connected, has `spyc`. Blocks.
    pub fn wait_for_spyc(&self, name: &str) -> Result<(), String> {
        let link = self.connected(name).map(|(link, _)| link);
        link.map_or(Ok(()), |link| self.spyc_there(&link, || true))
    }

    /// Whether `spyc` is still on its way to host `name`, as far as can be told with
    /// no wait.
    pub fn spyc_follows(&self, name: &str) -> bool {
        let masters = standing::free(self.masters.try_lock());
        masters.is_some_and(|masters| masters.get(name).is_some_and(|m| m.behind.comes()))
    }

    /// [`Self::spyc_follows`] for a test, which shares the connections with the tests
    /// beside it: it waits for them, so `false` says that none follows.
    #[cfg(test)]
    pub fn spyc_follows_for_sure(&self, name: &str) -> bool {
        let masters = self.masters.lock().unwrap_or_else(PoisonError::into_inner);
        masters.get(name).is_some_and(|m| m.behind.comes())
    }

    /// The first host by name whose `spyc` someone waits for, or `of` alone, and how
    /// much of it is there. `Err` while another thread starts or ends a connection.
    pub fn spyc_waited_for(&self, of: Option<&str>) -> Result<Option<(String, Part)>, Busy> {
        let masters = standing::free(self.masters.try_lock()).ok_or(Busy)?;
        let waited =
            |(name, m): (&String, &Arc<Master>)| Some((name.clone(), m.behind.waited_for()?));
        let first = masters
            .iter()
            .filter(|(name, _)| of.is_none_or(|of| of == name.as_str()))
            .filter_map(waited)
            .min_by(|a, b| a.0.cmp(&b.0));
        drop(masters);
        Ok(first)
    }
}

/// The start of a script that runs the `spyc` of the host `at`, reached by `link`,
/// as `./$j` ([`bootstrap::in_its_entry`]): once it is there, for as long as it is
/// `wanted`. Blocks.
pub(super) fn entry_of_spyc(
    link: &Link,
    at: &Ready,
    wanted: impl Fn() -> bool,
) -> Result<String, Failure> {
    hosts().spyc_there(link, wanted).map_err(|why| {
        Failure::Other(format!(
            "that needs spyc's own program there, which didn't arrive: {why}"
        ))
    })?;
    bootstrap::in_its_entry(&format!("{}/spyc", at.entry), &at.spyc_sha256)
}

/// How often one who waits looks whether it is still wanted.
const WANTED: Duration = Duration::from_millis(100);

const CUT: &str = "the connection was lost while spyc's program was on its way there";

/// How much may be under way: so much that its answers come within [`Self::SPARE`]
/// of what the link itself takes. It doubles with each round of answers until one is
/// late, and from then on grows by little.
#[derive(Debug)]
struct Room {
    window: u64,
    /// Below this it doubles: what it was when an answer was late.
    goal: u64,
    /// What an answer took with nothing else of the copy under way.
    alone: Duration,
    /// Whether that is being asked, and since when it is or was.
    asks: bool,
    asked: Instant,
    /// Nothing sent before this makes it less again.
    lessened: Instant,
}

impl Room {
    /// What a key typed behind it may wait for it, about.
    const SPARE: Duration = Duration::from_millis(25);
    const LEAST: u64 = 4 << 10;
    const MOST: u64 = 4 << 20;
    /// The most sent at a time, which is what ssh sends in one packet.
    const BLOCK: u64 = 32 << 10;
    /// What it grows by with each round of answers, at least.
    const STEP: u64 = 8 << 10;
    /// How often one block goes alone, as the link may have become another one.
    const AGAIN: Duration = Duration::from_secs(15);

    const fn new(now: Instant) -> Self {
        Self {
            window: Self::LEAST,
            goal: Self::MOST,
            alone: Duration::ZERO,
            asks: true,
            asked: now,
            lessened: now,
        }
    }

    /// The `n` bytes sent at `sent` `came`, and have their answer `now`.
    fn heard(&mut self, n: u64, sent: Instant, came: Instant, now: Instant) {
        let took = came.saturating_duration_since(sent);
        if self.asks {
            // The least window lets a block go once all before it has its answer.
            // Of one alone nothing says when it came before that, and a guess that is
            // too short has every later one taken for late.
            if sent >= self.asked {
                (self.alone, self.asks) = (now.saturating_duration_since(sent), false);
                (self.asked, self.lessened) = (now, now);
            }
        } else if now.saturating_duration_since(self.asked) >= Self::AGAIN {
            (self.goal, self.window) = (self.window, Self::LEAST);
            (self.asked, self.asks) = (now, true);
        } else if took <= self.alone + Self::SPARE {
            let more = if self.window < self.goal {
                n
            } else {
                Self::STEP.max(self.window / 32) * n / self.window
            };
            self.window = (self.window + more).min(Self::MOST);
        } else if sent >= self.lessened {
            // Late with next to nothing under way: the link's own doing.
            if self.window == Self::LEAST {
                self.alone = took;
            }
            let wanted = (self.alone + Self::SPARE / 2).as_secs_f64();
            let less = self.window as f64 * wanted / took.as_secs_f64();
            self.window = (less as u64).clamp(Self::LEAST, Self::MOST);
            (self.goal, self.lessened) = (self.window, now);
        }
    }

    /// How much more may go with `under_way` on its way, a block at most; `None`
    /// for none.
    fn more(&self, under_way: u64) -> Option<u64> {
        let block = (self.window / 16).clamp(Self::LEAST, Self::BLOCK);
        (under_way + block <= self.window).then_some(block)
    }
}

/// What of a copy is under way, and how much of it may be.
#[derive(Debug)]
struct UnderWay {
    room: Room,
    /// Where each block ends, its length and when it went.
    blocks: VecDeque<(u64, u64, Instant)>,
    /// How much the far side had when it last said so, and when that was.
    has: (u64, Instant),
    /// How much more that was than the time before, and how long after it.
    more: (u64, Duration),
}

impl UnderWay {
    /// Nothing yet of a copy whose far side has `has`.
    const fn new(has: u64, now: Instant) -> Self {
        Self {
            room: Room::new(now),
            blocks: VecDeque::new(),
            has: (has, now),
            more: (0, Duration::ZERO),
        }
    }

    fn goes(&mut self, end: u64, len: u64, now: Instant) {
        self.blocks.push_back((end, len, now));
    }

    /// The far side says that it has `n`. It says so at times of its own, so a block
    /// came at some time since it last did: when it would have with all that came
    /// since then coming evenly.
    fn says(&mut self, n: u64, now: Instant) {
        let (had, last) = std::mem::replace(&mut self.has, (n, now));
        let since = now.saturating_duration_since(last);
        self.more = (n.saturating_sub(had), since);
        while let Some((end, len, sent)) = self.blocks.pop_front_if(|(end, ..)| *end <= n) {
            let before = (end - len / 2).saturating_sub(had);
            let came = last + since.mul_f64(before as f64 / self.more.0.max(1) as f64);
            self.room.heard(len, sent, came, now);
        }
    }

    /// How much may go `now` after `sent`, if anything. As much is taken to have come
    /// since the far side last said as had by then in as long, and no more than that:
    /// else a link stands empty until it says so.
    fn more(&self, sent: u64, now: Instant) -> Option<u64> {
        let ((has, last), (more, over)) = (self.has, self.more);
        let since = now.saturating_duration_since(last).as_secs_f64();
        let part = (since / over.as_secs_f64().max(0.001)).min(1.0);
        let there = has + (more as f64 * part) as u64;
        self.room.more(sent.saturating_sub(there))
    }
}

/// The script that takes the rest of `spyc` from its standard input into the entry
/// spyc wants: it says `have <n>`, then `<n>` every [`SAYS`], and `placed`; `other
/// <n>` meanwhile while another spyc writes it or the part is copied, and `taken` once another has taken
/// over.
///
/// The entry is there, its `spyc-jar` in it. One `cat` takes all that comes, until
/// its input ends, and a loop beside it says how much there is: a host can take
/// 10 ms to start a program, so none is started for so many bytes. The loop ends with
/// `r`, which goes as the `cat` has ended, with the lock, or with the script, and only
/// says that the part was taken over: what this `cat` writes from then on is a file
/// with no name. Where `sleep` takes no fraction, as in a small busybox, it pauses by
/// `usleep`, or for a second where there is none: a key may then wait 2 s for the copy,
/// which is better than a processor of the host kept busy for all of it. No `dd` will do:
/// uutils' empties the part when nothing comes, and with `conv=notrunc` keeps what came
/// until it has a whole block, which spyc sends only once it hears of what came. The
/// `-` says nothing to `cat`: a test's stand-in knows this one by it.
///
/// The size is `ls`'s, as a `wc -c` may read all of the file for it. A lock that
/// can't be made and isn't there is an entry that can't be written. `w` in it says
/// that the part doesn't grow as it is checked. Who goes on with a part does so with a
/// copy of it, as a `cat` of the one before may write to that file yet; and always, as
/// the lock one spyc takes away may be made next by another that never waited. A slow
/// disk takes its time for that, so a word comes first, `other <n>`: a host is ready at
/// the first one. Where the disk has no room for it, the copy starts over, with all the
/// room that the part and what there was of its copy took.
fn script(wanted: &Wanted, size: u64) -> String {
    let (checked, sha256) = (bootstrap::entry_checked(wanted), &wanted.spyc_sha256);
    let (file_check, on_disk) = (bootstrap::CHECK_FILE, bootstrap::ON_DISK);
    let link = bootstrap::ENDS_WITH_ITS_LINK;
    format!(
        "{link}{checked}; {file_check}; p=\"$e/.spyc.part\"; t=\"$p\"; l=\"$e/.spyc.sends\"; \
         sz() {{ set -- $(ls -ln \"$p\" 2>/dev/null) 0 0 0 0 0; n=$5; }}; \
         is() {{ test -f \"$1\" || return 1; x=; fk \"$1\"; test -z \"$x\" \
         && set -- $($H \"$1\") - && test \"$1\" = {sha256}; }}; \
         k=0; j=0; sz; w=$n; until mkdir \"$l\" 2>/dev/null; do \
         is \"$e/spyc\" && {{ echo placed; exit 0; }}; \
         if test -d \"$l\"; then j=0; else j=$((j+1)); fi; \
         test $j -lt 3 || {{ mkdir \"$l\" && rmdir \"$l\"; exit 4; }}; \
         echo \"other $w\"; sleep 1; sz; \
         if test \"$n\" = \"$w\"; then k=$((k+1)); else k=0; fi; w=$n; \
         if test -e \"$l/w\"; then m={CHECKS}; else m={STANDS}; fi; \
         test $k -lt $m || {{ mv \"$l\" \"$l.$$\" 2>/dev/null && rm -rf \"$l.$$\"; k=0; }}; done; \
         true > \"$l/$$\" && true > \"$l/w\" || exit 4; mine() {{ test -e \"$l/$$\"; }}; cl() {{ mine && rm -rf \"$l\"; dn; }}; \
         trap cl EXIT; trap \"exit 1\" HUP INT PIPE TERM; \
         is \"$e/spyc\" && {{ echo placed; exit 0; }}; \
         if test -e \"$p\" || test -L \"$p\"; then x=; fk \"$p\"; test -z \"$x\" || rm -f \"$p\"; fi; \
         if test -s \"$p\"; then sz; echo \"other $n\"; c=\"$l/p$$\"; \
         {{ cp \"$p\" \"$c\" && mine && mv -f \"$c\" \"$p\"; }} 2>/dev/null || {{ rm -f \"$c\"; mine || exit 8; rm -f \"$p\"; }}; fi; \
         mine || exit 8; sz; test \"$n\" -le {size} || {{ rm -f \"$p\"; n=0; }}; \
         rm -f \"$l/w\"; echo \"have $n\"; if test \"$n\" -lt {size}; then true > \"$l/r\" || exit 4; \
         {{ z=\"sleep {SAYS}\"; while mine; do test -e \"$l/r\" && kill -0 $$ || exit 0; \
         sz; echo \"$n\" || exit 0; {{ $z || {{ z=\"usleep 20000\"; $z; }} || {{ z=\"sleep 1\"; $z; }}; }} >/dev/null; done; echo taken; }} </dev/null 2>/dev/null & \
         cat - 2>/dev/null >> \"$p\"; s=$?; mine && rm -f \"$l/r\"; wait; mine || exit 8; \
         test $s = 0 || {{ rm -f \"$p\"; exit 5; }}; sz; test \"$n\" -ge {size} || exit 6; fi; \
         true > \"$l/w\"; is \"$p\" || {{ mine || exit 8; rm -f \"$p\"; exit 9; }}; chmod 555 \"$p\" || exit 4; {on_disk}; \
         mine || exit 8; mv -f \"$p\" \"$e/spyc\" || exit 4; echo placed"
    )
}

/// What the far side has said last.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Said {
    /// Another spyc writes it, which has so much, or that much is being copied there.
    Another(u64),
    /// It has so much, and takes the rest.
    Has(u64),
    /// Another spyc has taken it over from this one.
    Taken,
    Placed,
}

fn said(out: &str) -> Option<Said> {
    let (whole, _) = out.rsplit_once('\n')?;
    // An empty one only tells the script that its link stands.
    let last = whole.lines().rfind(|line| !line.is_empty())?;
    if last == "placed" {
        return Some(Said::Placed);
    }
    if last == "taken" {
        return Some(Said::Taken);
    }
    if let Some(n) = last.strip_prefix("other ") {
        return n.parse().ok().map(Said::Another);
    }
    let n = last.strip_prefix("have ").unwrap_or(last);
    n.parse().ok().map(Said::Has)
}

/// How long a copy has stood still, by what the far side says. It says how much there
/// is however long that stays the same, so only another number tells that more came.
/// Who waits for another spyc's copy gives that up by itself, and each word of it is an
/// answer.
struct Still {
    silence: Silence,
    last: Option<Said>,
}

impl Still {
    fn begins(waits: Waits) -> Self {
        Self {
            silence: Silence::of_a_copy(STEP, waits),
            last: None,
        }
    }

    /// The far side said `now` last, `anew` or still.
    fn hears(&mut self, now: Option<Said>, anew: bool) {
        let more = match now {
            Some(Said::Another(_)) => anew,
            _ => now.is_some() && now != self.last,
        };
        if more {
            self.silence.goes_on();
            self.last = now;
        }
    }
}

const STEP: &str = "sending spyc";

/// A copy under way: its `ssh`, and what that has said.
pub(super) struct Copying {
    master: Arc<Master>,
    waits: Waits,
    child: Child,
    out: File,
    err: File,
    wanted: Wanted,
    whole: File,
    size: u64,
}

impl Copying {
    /// Begin to send what `source` is, to the entry in `wanted`.
    pub(super) fn begin(
        master: &Arc<Master>,
        ssh: &Ssh,
        wanted: Wanted,
        source: &Source,
    ) -> Result<Self, Failure> {
        let (whole, size) = source.whole()?;
        let files = || -> std::io::Result<_> {
            Ok((crate::child_io::output()?, crate::child_io::output()?))
        };
        let ((out, out_theirs), (err, err_theirs)) =
            files().map_err(|e| Failure::Other(format!("files for ssh: {e}")))?;
        let mut command = (master.link(ssh))
            .script_command(&script(&wanted, size))
            .map_err(Failure::Other)?;
        command
            .stdin(Stdio::piped())
            .stdout(out_theirs)
            .stderr(err_theirs);
        let child = crate::fork_lock::forking(|| command.spawn())
            .map_err(|e| Failure::Other(format!("run {}: {e}", ssh.program.display())))?;
        Ok(Self {
            master: Arc::clone(master),
            waits: ssh.waits,
            child,
            out,
            err,
            wanted,
            whole,
            size,
        })
    }

    /// Fail once the start on this thread has no tab any more (`super::given_up`), the
    /// connection is being ended or the far side was silent for too long. The thread
    /// that follows a start has no tab to ask.
    fn still_needed(&self, silence: &mut Silence) -> Result<(), Failure> {
        if !spyc_jar::client::rest::still_wanted() || self.master.ended_here() {
            return Err(Failure::Lost {
                step: STEP,
                said: String::new(),
            });
        }
        silence.no_answer().map_or(Ok(()), Err)
    }

    /// Wait for its first word, as long as for any other answer. `Err` if it ended with
    /// none, or this thread wants it no more.
    pub(super) fn begun(&mut self) -> Result<(), Failure> {
        let mut silence = Silence::begins(STEP, self.waits, None);
        loop {
            let ended = self.child.try_wait().ok().flatten().is_some();
            if said(&self.heard().1).is_some() {
                return Ok(());
            }
            if ended {
                return Err(self.why());
            }
            self.still_needed(&mut silence)?;
            std::thread::sleep(LOOK);
        }
    }

    /// Where its last word ends in all that it has said, and the last part of that.
    fn heard(&self) -> (u64, String) {
        let len = self.out.metadata().map_or(0, |m| m.len());
        let mut tail = [0; 256];
        let read = self
            .out
            .read_at(&mut tail, len.saturating_sub(256))
            .unwrap_or(0);
        let text = String::from_utf8_lossy(&tail[..read]).into_owned();
        let empty = text.len() - text.trim_end_matches('\n').len();
        (len - empty.saturating_sub(1) as u64, text)
    }

    /// Send it, `tell` hearing how much is there. Whether it is placed: not where
    /// another spyc went on with it. `Err` once it can't go on or stands still, or this
    /// thread wants it no more.
    fn go(&mut self, mut tell: impl FnMut(u64)) -> Result<bool, Failure> {
        let mut to = self.child.stdin.take();
        // Where the next block starts, and those before it.
        let mut sent: Option<(u64, UnderWay)> = None;
        let (mut heard, mut still) = (0, Still::begins(self.waits));
        let mut buf = vec![0; Room::BLOCK as usize];
        loop {
            // Looked at first, so what it said last is read.
            let ended = self.child.try_wait().ok().flatten().is_some();
            let (len, text) = self.heard();
            let (anew, now) = (len != heard, said(&text));
            heard = len;
            still.hears(now, anew);
            match now {
                Some(Said::Placed) => {
                    drop(to.take());
                    let _ = self.child.wait();
                    return Ok(true);
                }
                Some(Said::Another(n)) => {
                    tell(n);
                    std::thread::sleep(WANTED);
                }
                // What it takes it writes for nobody, until this ends.
                Some(Said::Taken) => to = None,
                Some(Said::Has(n)) if anew => {
                    if let Some((_, under_way)) = &mut sent {
                        under_way.says(n, Instant::now());
                    } else {
                        (self.whole.seek(SeekFrom::Start(n)))
                            .map_err(|e| Failure::Other(format!("read spyc: {e}")))?;
                        sent = Some((n, UnderWay::new(n, Instant::now())));
                    }
                    tell(n);
                }
                Some(Said::Has(_)) | None => {}
            }
            if ended {
                let handed_on = self.child.wait().is_ok_and(|s| s.code() == Some(8));
                return if handed_on {
                    Ok(false)
                } else {
                    Err(self.why())
                };
            }
            self.still_needed(&mut still.silence)?;
            while let (Some((at, under_way)), Some(pipe)) = (&mut sent, &mut to) {
                if *at >= self.size {
                    // The far side takes what comes until it ends.
                    to = None;
                    break;
                }
                let Some(block) = under_way.more(*at, Instant::now()) else {
                    break;
                };
                let most = block.min(self.size - *at) as usize;
                let read = (self.whole.read(&mut buf[..most]))
                    .map_err(|e| Failure::Other(format!("read spyc: {e}")))?;
                // A cut link closes it: the `ssh` says why.
                if read == 0 || pipe.write_all(&buf[..read]).is_err() {
                    to = None;
                    break;
                }
                *at += read as u64;
                under_way.goes(*at, read as u64, Instant::now());
            }
            std::thread::sleep(LOOK);
        }
    }

    /// Why its `ssh`, which has ended, didn't place it.
    fn why(&mut self) -> Failure {
        let code = self.child.wait().ok().and_then(|status| status.code());
        let read = |file: &mut File| {
            let bytes = crate::child_io::written(file, OUTPUT_MAX).unwrap_or_default();
            String::from_utf8_lossy(&bytes).into_owned()
        };
        let err = last_line(&read(&mut self.err));
        let store = || self.wanted.store.clone();
        match code {
            Some(4 | 5) => Failure::CantWrite {
                dir: store(),
                said: if err.is_empty() {
                    "spyc wasn't written whole".into()
                } else {
                    err
                },
            },
            Some(7) => Failure::Untrusted(last_line(answer(&read(&mut self.out)))),
            Some(9) => Failure::Other("what arrived isn't spyc's program: it is sent again".into()),
            _ => Failure::Lost {
                step: STEP,
                said: err,
            },
        }
    }
}

impl Drop for Copying {
    fn drop(&mut self) {
        // Its group's number is its own only until it is waited for.
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = given_up::end_group(&mut self.child);
        }
        let _ = self.child.wait();
    }
}

/// Begin the copy of `source` to the entry in `wanted`, unless one is under way;
/// [`follow`] goes on with it. `Err` where the host has no room for it beside
/// another session.
pub(super) fn begin(
    master: &Arc<Master>,
    ssh: &Ssh,
    wanted: &Wanted,
    source: &Source,
) -> Result<Option<Copying>, Failure> {
    if master.behind.comes() {
        master.behind.hurry();
        return Ok(None);
    }
    let mut copy = Copying::begin(master, ssh, wanted.clone(), source)?;
    match copy.begun() {
        // What else is wrong shows in a try of its own, on the thread.
        Err(Failure::Lost { step, said }) if master.alive() => Err(Failure::Lost { step, said }),
        _ => Ok(Some(copy)),
    }
}

/// Send all of it now, to a host whose one session `copy` has, or say in the host's
/// state why it didn't go. Blocks.
pub(super) fn first(
    master: &Arc<Master>,
    ssh: &Ssh,
    mut copy: Copying,
    source: &Source,
) -> Result<(), Failure> {
    let (wanted, size) = (copy.wanted.clone(), copy.size);
    let reads = copy.whole.try_clone();
    let what = bootstrap::sending("spyc", size);
    let shown = reads.map(|reads| master.steps.begin_copy(what, reads, size));
    while !copy.go(|_| ())? {
        copy = Copying::begin(master, ssh, wanted.clone(), source)?;
    }
    shown.into_iter().for_each(Doing::done);
    master.behind.is_there();
    Ok(())
}

/// Go on with `copy`, and with others after it, until the host has `spyc` or the
/// connection goes: on a thread of its own.
pub(super) fn follow(master: Arc<Master>, ssh: Ssh, copy: Copying, source: Source) {
    let behind = Arc::clone(&master.behind);
    let (wanted, size) = (copy.wanted.clone(), copy.size);
    behind.is(How::Comes(Part { sent: 0, size }));
    let begun = std::thread::Builder::new().name("spyc-follows".into());
    let follows = move || {
        let (mut copy, mut pause) = (Some(copy), FIRST_PAUSE);
        loop {
            let went = copy.take().map_or_else(
                || Copying::begin(&master, &ssh, wanted.clone(), &source),
                Ok,
            );
            let tell = |sent| master.behind.is(How::Comes(Part { sent, size }));
            let went = went.and_then(|mut copy| copy.go(tell));
            let why = match went {
                Ok(true) => return master.behind.is(How::There),
                // Another spyc writes it now: wait for that one.
                Ok(false) => continue,
                Err(why) => why,
            };
            if !master.alive() {
                master.behind.never(CUT.into());
                return;
            }
            master.behind.is(How::Failed(why.to_string()));
            master.behind.pauses(pause);
            pause = pause.saturating_mul(2).min(LONGEST_PAUSE);
            master.behind.is(How::Comes(Part { sent: 0, size }));
        }
    };
    if let Err(e) = begun.spawn(follows) {
        behind.never(format!("no thread for it: {e}"));
    }
}

#[cfg(test)]
#[path = "behind_tests.rs"]
mod tests;
