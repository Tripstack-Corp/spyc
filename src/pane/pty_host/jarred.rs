//! The jar side of a [`PtyHost`]: its socket, what its signals say (a
//! lapsed lease, silence, refusals), what the jar is told, and severing it
//! as a crash would.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::Duration;

use super::{InputWriter, PtyHost, Spawned};
use crate::pane::PaneWake;

/// What a host keeps of its program's jar.
pub(super) struct JarFields {
    pub(super) signals: Option<crate::pane::jar::Signals>,
    pub(super) snapshots: Option<crate::pane::jar::SnapshotSink>,
    pub(super) socket: Option<PathBuf>,
    pub(super) tokens: Option<PathBuf>,
    pub(super) adoption: Option<crate::pane::jar::Adoption>,
    pub(super) facts: crate::pane::jar::JarFacts,
    pub(super) start: Option<crate::pane::jar::Watch>,
}

/// A jarred program's stand-ins, as a host holds them.
pub(super) fn jar_parts(
    j: crate::pane::jar::Jarred,
) -> anyhow::Result<(Option<JarFields>, Spawned)> {
    let facts = crate::pane::jar::JarFacts::welcomed(&j);
    let reader = j.master.try_clone_reader()?;
    #[cfg(debug_assertions)]
    if j.signals.is_some() {
        spyc_jar::panic_at::reached(spyc_jar::panic_at::Point::TuiJarParts);
        if spyc_jar::panic_at::fails_at(spyc_jar::panic_at::Point::TuiJarPartsErr) {
            anyhow::bail!("a failure at tui.jar-parts.err, as asked");
        }
    }
    let input = if j.is_final() {
        InputWriter::nowhere()
    } else {
        InputWriter::with_replies(j.master.take_writer()?, Some(j.replies), facts)?
    };
    let fields = JarFields {
        signals: j.signals,
        snapshots: j.snapshots,
        socket: j.socket,
        tokens: j.tokens,
        adoption: j.adoption,
        facts,
        start: j.start,
    };
    Ok((Some(fields), (j.master, reader, input, j.child)))
}

impl PtyHost {
    /// A host around a program already running in a jar, or a stand-in's.
    pub(crate) fn around_jar(
        j: crate::pane::jar::Jarred,
        size: (u16, u16),
    ) -> anyhow::Result<Self> {
        let reads = if j.is_final() {
            None
        } else {
            Some(Self::reads()?)
        };
        let (jar, spawned) = jar_parts(j)?;
        let mut host = Self::running(reads, spawned, size, false);
        if let Some(jar) = jar {
            host.set_jar(jar);
        }
        Ok(host)
    }

    /// That jar as a process, whether it couldn't be reached, the program it
    /// runs as a welcome or a spawn's pid named it, and a kill gone to that.
    pub const fn jar_facts(&self) -> crate::pane::jar::JarFacts {
        self.jar_facts
    }

    /// Whether a kill went to the tab's program, its end unseen (#1792).
    pub const fn set_told_to_end(&mut self, told: bool) {
        self.jar_facts.told_to_end = told;
    }

    /// This stand-in's start was refused beside `program`, or what it left,
    /// found running (#1910), or ran it, failed and told it to end: the next
    /// start in its place looks for it.
    pub const fn keep_looking_for(&mut self, program: crate::pane::jar::JarProcess) {
        self.jar_facts.keep_looking_for(program);
    }

    /// This stand-in's tab ran `program`, in the jar `process`, and they have
    /// ended: the next save names them, so says that something ran (#2788).
    pub const fn had_run(
        &mut self,
        process: Option<crate::pane::jar::JarProcess>,
        program: Option<crate::pane::jar::JarProcess>,
    ) {
        self.jar_facts.process = process;
        if let Some(program) = program {
            self.keep_looking_for(program);
        }
    }

    /// This stand-in's restart never saw `program` end: the tab names what of
    /// it still runs, and starts by nothing it says (#2025).
    pub const fn left_unended(&mut self, program: crate::pane::jar::JarProcess) {
        self.jar_facts.left_unended(program);
    }

    /// Have `wake` called when the jar of this stand-in, which runs and
    /// couldn't be reached, ends (#1800): nothing else would tell the tab.
    /// Where the kernel won't watch it, `^a R` finds it gone.
    pub fn watch_unreached_jar(&mut self, wake: PaneWake) {
        let Some(jar) = self.jar_facts.process.filter(|_| self.jar_facts.unreached) else {
            return;
        };
        match crate::pane::jar::ExitWatch::on(jar, wake) {
            Ok(watch) => self.unreached_exit = Some(watch),
            Err(e) => crate::spyc_debug!("jar pid {}: its end isn't watched: {e}", jar.pid),
        }
    }

    /// Whether the jar this stand-in couldn't reach has ended since.
    pub fn unreached_jar_ended(&self) -> bool {
        self.unreached_exit
            .as_ref()
            .is_some_and(crate::pane::jar::ExitWatch::ended)
    }

    /// Have `wake` called once nothing runs any more of `program`, which this
    /// stand-in was put beside (#2815). Where the kernel won't watch it, `^a R`
    /// finds it gone.
    pub fn watch_what_left(&mut self, program: crate::pane::jar::JarProcess, wake: PaneWake) {
        match crate::pane::jar::ExitWatch::on_all_of(program, wake) {
            Ok(watch) => self.left_exit = Some((program, watch)),
            Err(e) => crate::spyc_debug!("pid {}: its end isn't watched: {e}", program.pid),
        }
    }

    /// Whether all that ran of the program this stand-in was put beside has
    /// ended.
    pub fn what_was_left_ended(&self) -> bool {
        (self.left_exit.as_ref()).is_some_and(|(_, watch)| watch.ended())
    }

    /// That program, once: its watch is over.
    pub fn take_what_was_left(&mut self) -> Option<crate::pane::jar::JarProcess> {
        self.left_exit.take().map(|(program, _)| program)
    }

    /// This stand-in's start failed before it looked for `earlier`: the next
    /// start in its place looks for it (#2494).
    pub const fn keep_earlier(&mut self, earlier: crate::pane::earlier::Earlier) {
        self.jar_facts.keep_earlier(earlier);
    }

    /// A test's tab whose jar no process names: one whose take-back read no
    /// peer pid, or whose start couldn't read the jar's start time (#1825).
    #[cfg(test)]
    pub const fn forget_jar_process(&mut self) {
        self.jar_facts.process = None;
    }

    /// The jar's socket, when the program runs in one (or did, for a
    /// detached tab).
    pub fn jar_socket(&self) -> Option<&Path> {
        self.jar_socket.as_deref()
    }

    /// The guard on the jar this start started (`PtySpec::keep_unfinished`),
    /// for that start to finish ([`Self::finish_start`]); disarmed otherwise.
    pub const fn take_unfinished(&mut self) -> crate::pane::jar::start_mark::Unfinished {
        std::mem::replace(
            &mut self.unfinished,
            crate::pane::jar::start_mark::Unfinished::NONE,
        )
    }

    /// The start that made this host is done, `unfinished` its guard: the jar
    /// it started is the host's, and a program it took back is ended by a
    /// later panic as any other.
    pub(crate) fn finish_start(&mut self, unfinished: crate::pane::jar::start_mark::Unfinished) {
        unfinished.finished();
        self.taking_back = false;
    }

    /// The program's jar, to ask of it what takes a while (an upgrade) off the
    /// loop; `None` without one.
    pub fn jar_signals(&self) -> Option<crate::pane::jar::Signals> {
        self.jar.clone()
    }

    /// The jar and the offset this host had read it to, when the jar ended
    /// this spyc's lease while its program runs on (#1431): what a capture or
    /// task takes it back from. `None` for an exit, no jar, or a jar the
    /// client rule closed the connection to, which spyc doesn't take back on
    /// its own (SPYC-TRAP `jar-client-rule`).
    pub fn lapsed_lease(&mut self) -> Option<(std::path::PathBuf, u64)> {
        let jar = self.jar.as_ref().filter(|jar| jar.met().is_none())?;
        let status = self.child.try_wait().ok().flatten()?;
        if status.signal() != Some(crate::pane::jar::Lost::Held.label()) {
            return None;
        }
        Some((self.jar_socket.clone()?, jar.reached()))
    }

    /// The jar that ended this spyc's lease with its program running, to end
    /// that program in once its tab, capture or task is closed. `None` for one
    /// spyc let go of itself (a take-back, a restart, a handover), or on
    /// another host. With `refused`, the connection took nothing more: it has
    /// ended, though a jar that answers nothing keeps it from saying how.
    pub fn let_go_by(&mut self, refused: bool) -> Option<crate::pane::jar::LeftJar> {
        let jar = self.jar.as_ref()?;
        if jar.severed() || jar.handed_over() {
            return None;
        }
        let tokens = self.jar_tokens.clone()?;
        let unsaid = refused && jar.met().is_none() && matches!(self.child.try_wait(), Ok(None));
        if !unsaid {
            self.lapsed_lease()?;
        }
        let socket = self.jar_socket.clone()?;
        let crate::pane::jar::JarFacts { process, .. } = self.jar_facts;
        let program = self.jar_facts.program().filter(|_| process.is_some());
        let mut left = crate::pane::jar::LeftJar::new(socket, process, program, tokens);
        left.asks = self.asks;
        Some(left)
    }

    /// Whether the connection to the jar, on another host, ended, spyc not
    /// having ended it (`jar::remote`): its tab is to be taken back.
    pub(crate) fn link_lost(&self) -> bool {
        let jar = self.jar.as_ref();
        jar.is_some_and(crate::pane::jar::Signals::link_lost)
    }

    /// What was typed once the jar's connection had ended and never went, in
    /// order, for the host that takes the jar back to send (#2535).
    pub(crate) fn take_unsent_input(&self) -> Vec<Vec<u8>> {
        self.input.take_unsent()
    }

    /// How many bytes [`Self::take_unsent_input`] gave up on, which nothing
    /// sends now.
    pub(crate) fn input_given_up(&self) -> usize {
        self.input.given_up.load(Ordering::Acquire)
    }

    /// Its input's worker gets no further from here on, until what this returns
    /// is dropped (`InputWriter::stalled`).
    #[cfg(test)]
    pub(crate) fn stall_input(&mut self) -> std::sync::mpsc::Sender<()> {
        let (input, go) = super::input_writer::InputWriter::stalled();
        self.input = input;
        go
    }

    /// How many bytes typed into this tab, on another host, never reached its
    /// program for sure, its connection failed; what is still on its way
    /// aside.
    pub(crate) fn undelivered_input(&self) -> usize {
        let jar = self.jar.as_ref();
        jar.map_or(0, crate::pane::jar::Signals::undelivered)
            + self.input.lost.load(Ordering::Acquire)
    }

    /// Count `bytes` typed into the tab that no program had.
    pub(crate) fn note_lost_input(&self, bytes: usize) {
        self.input.lost.fetch_add(bytes, Ordering::AcqRel);
    }

    /// Whether the user was told of fewer than `bytes` undelivered: they are
    /// now.
    pub(crate) fn tell_undelivered(&self, bytes: usize) -> bool {
        self.input.told.swap(bytes, Ordering::AcqRel) < bytes
    }

    /// Input still queued for a connection that has failed.
    pub(crate) fn input_queued(&self) -> usize {
        self.input.queued()
    }

    /// The critical kind the program's jar sent that spyc doesn't know, once
    /// the client rule closed the connection on it (SPYC-TRAP
    /// `jar-client-rule`): the tab's fact. A new jar is a new host's.
    pub fn jar_met(&self) -> Option<spyc_jar::client::UnknownKind> {
        self.jar.as_ref().and_then(crate::pane::jar::Signals::met)
    }

    /// Whether the program's jar has answered nothing for a while after a
    /// ping: the tab says so. Never without a jar.
    pub fn jar_silent(&self) -> bool {
        self.jar
            .as_ref()
            .is_some_and(crate::pane::jar::Signals::silent)
    }

    /// Whether [`Self::jar_silent`] changed since last asked.
    pub fn take_jar_silence_change(&self) -> bool {
        self.jar
            .as_ref()
            .is_some_and(crate::pane::jar::Signals::take_silence_change)
    }

    /// What the program's jar refused of this connection since last asked,
    /// for the user to hear; nothing without a jar.
    pub fn take_jar_notes(&self) -> Vec<String> {
        self.jar
            .as_ref()
            .map_or_default(crate::pane::jar::Signals::take_notes)
    }

    /// Tell the program's jar what it holds; nothing without one.
    pub fn tell_jar(&self, info: &[(&str, &str)]) {
        if let Some(jar) = &self.jar {
            jar.tell(info);
        }
    }

    /// Whether its program is stopped, once its take-back has found that
    /// (`jar::kitty_owner`): said once, and never after a signal sent since,
    /// which is later than that.
    pub fn found_suspended(&mut self) -> Option<bool> {
        use std::sync::mpsc::TryRecvError;
        let said = self
            .suspended
            .as_ref()
            .map(std::sync::mpsc::Receiver::try_recv);
        if !matches!(said, Some(Err(TryRecvError::Empty))) {
            self.suspended = None;
        }
        let said = said.and_then(Result::ok);
        if let Some(stopped) = said {
            self.stopped.store(stopped, Ordering::Release);
        }
        said
    }

    /// Whether the program is stopped, by `^z` or `:pause`, its jar given at most `wait`
    /// to say so of one just taken back. "Can't tell" is no.
    pub(super) fn is_stopped_within(&mut self, wait: Duration) -> bool {
        use std::sync::mpsc::RecvTimeoutError;
        let said = (self.suspended.as_ref()).map(|said| said.recv_timeout(wait));
        if let Some(Ok(stopped)) = said {
            self.stopped.store(stopped, Ordering::Release);
        }
        if !matches!(said, Some(Err(RecvTimeoutError::Timeout))) {
            self.suspended = None;
        }
        self.stopped.load(Ordering::Acquire)
    }

    /// Whether [`Self::found_suspended`] still waits for its jar's word.
    pub const fn awaits_its_jars_word(&self) -> bool {
        self.suspended.is_some()
    }

    /// The user has stopped or continued the program here.
    pub fn suspended_here(&mut self) {
        self.suspended = None;
    }

    /// Fire `wake` once its jar has said what it knows of the program, for a
    /// host no pane is made of.
    pub fn wake_on_its_jars_word(&self, wake: PaneWake) {
        if let Some(adoption) = &self.adoption {
            let _ = adoption.kitty_wake.set(wake);
        }
    }

    /// Take it for a program an earlier spyc had, as [`Self::adopted`] says.
    #[cfg(test)]
    pub const fn had_an_earlier_spyc(&mut self) {
        self.adopted = true;
    }

    /// Whether the program was taken back from its jar rather than started.
    pub const fn adopted(&self) -> bool {
        self.adopted
    }

    /// Whether its program had ended when this spyc took its jar back.
    pub const fn ended_away(&self) -> bool {
        self.ended_away
    }

    /// Whether its jar was given more input than a terminal surely holds,
    /// since it was last known to hold none: some may wait there, and the jar
    /// drops it as spyc goes (`pane::unread`). Of a program on another host
    /// that can't be told, and isn't said.
    pub(crate) fn input_outran_terminal(&self) -> bool {
        self.jar.is_some() && !self.runs_far() && self.input.given() > crate::pane::unread::SURE
    }

    /// How much input its jar was given since it was last known to hold none.
    pub(crate) fn input_given(&self) -> usize {
        self.input.given()
    }

    /// Whether its jar is on another host.
    pub(crate) fn runs_far(&self) -> bool {
        self.jar
            .as_ref()
            .is_some_and(crate::pane::jar::Signals::runs_far)
    }

    /// The process group the program leads, as [`Self::foreground_pgrp`] numbers
    /// groups: on another host, that host's own number, never looked up here.
    pub(crate) fn program_group(&self) -> Option<u32> {
        match self.jar.as_ref().filter(|jar| jar.runs_far()) {
            Some(jar) => jar.leads(),
            None => self.process_id(),
        }
    }

    /// A look at its program's terminal and at its jar.
    pub(crate) fn input_look(&self) -> crate::pane::unread::Look {
        crate::pane::unread::Look::at(self.jar_facts)
    }

    /// Whether its program's terminal hands it whole lines, so far as can be
    /// told: never of one on another host.
    pub(crate) fn reads_by_the_line(&self) -> bool {
        let here = self.process_id().filter(|_| !self.runs_far());
        here.is_some_and(crate::pane::unread::reads_by_the_line)
    }

    /// Whether input sent here may not have reached the program: spyc is still
    /// sending it to the jar, or the jar may hold some.
    pub(crate) fn input_on_its_way(&self) -> bool {
        (self.input_writing() && !self.runs_far())
            || !crate::pane::unread::unread([((), self)].into_iter()).is_empty()
    }

    /// Whether input waits in spyc's own queue that, with what the jar was given,
    /// is more than a terminal surely holds. As [`Self::input_outran_terminal`],
    /// never of a program on another host.
    pub(crate) fn input_queued_past_terminal(&self) -> bool {
        let waiting = self.input.waiting();
        self.jar.is_some()
            && !self.runs_far()
            && waiting > 0
            && self.input.given() + waiting > crate::pane::unread::SURE
    }

    /// Whether spyc is still sending the jar input.
    pub(crate) fn input_writing(&self) -> bool {
        self.jar.is_some() && self.input.writing()
    }

    /// End the jar's connection once what spyc queued for it is written, or
    /// at `until`: the program and its jar run on. What was lost with it, by
    /// kind (`Unsent::lost`); `None` without a jar.
    pub(crate) fn close_jar_and_wait(
        &self,
        until: std::time::Instant,
    ) -> Option<spyc_jar::client::Unsent> {
        self.jar
            .as_ref()
            .map(|jar| jar.close_and_wait(until).lost())
    }

    /// End the jar's connection as a crash of spyc would: the program and
    /// its jar run on.
    #[track_caller]
    pub(crate) fn sever_jar(&self) {
        if let Some(jar) = &self.jar {
            jar.sever();
        }
    }

    /// End the jar's connection as the jar does once spyc's lease is over.
    #[cfg(test)]
    pub(crate) fn lapse_jar(&self) {
        self.jar.as_ref().expect("a jar").lapse();
    }

    /// The jar's connection, for a test to end so (`lapse`) once a close has this host.
    #[cfg(test)]
    pub(crate) fn jars_connection(&self) -> crate::pane::jar::Signals {
        self.jar.clone().expect("a jar")
    }

    /// Hold what tells spyc that the jar's connection has ended
    /// (`jar::Signals::hold_end_note`).
    #[cfg(test)]
    pub(crate) fn hold_jars_end(&self) -> crate::pane::jar::fake::Reading {
        self.jar.as_ref().expect("a jar").hold_end_note()
    }

    /// How much spyc has queued for the jar and not written to it.
    pub(crate) fn jar_queued(&self) -> usize {
        self.jar
            .as_ref()
            .map_or(0, crate::pane::jar::Signals::queued)
    }

    /// Leave the start this host stands in for where it stands, as a crash
    /// of spyc does (`jar::Watch::leave`). Whether it stands in for one.
    pub(crate) fn leave_start(&self) -> bool {
        self.start
            .as_ref()
            .map(crate::pane::jar::Watch::leave)
            .is_some()
    }

    /// The program's connection to its jar, for the restart that replaces
    /// the tab to end the program over once nothing refuses it
    /// (`jar::OwnLink`); `None` without a jar, or once an exit or a loss came
    /// over it.
    pub fn own_link(&self) -> Option<crate::pane::jar::OwnLink> {
        let stopped = self.stopped.load(Ordering::Acquire);
        self.jar
            .as_ref()
            .and_then(|jar| crate::pane::jar::OwnLink::of(jar, self.asks, stopped))
    }

    /// Whether the tab's restart holds its jar's connection: the restart
    /// ends the program, if it goes ahead, and nothing here signals it.
    pub(super) fn handed_to_restart(&self) -> bool {
        self.jar
            .as_ref()
            .is_some_and(crate::pane::jar::Signals::handed_over)
    }

    /// Whether the tab's jar runs on for another spyc, and nothing runs here.
    pub const fn detached(&self) -> bool {
        self.jar_socket.is_some() && self.jar.is_none()
    }
}
