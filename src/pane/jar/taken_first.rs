//! A start whose jar didn't welcome it, and whose that jar is by then (#2435).
//!
//! From its socket's bind until its starter's hello a jar has no owner, and its
//! token is on disk. A take-back leaves it alone while its start holds the start
//! lock (`start_token::under_way`), but an older spyc doesn't look at that lock, and
//! can have the jar start the tab's program for it. The starter is then refused, and
//! the jar is no longer its own to end.

use std::path::Path;

use super::start_mark::Marked;
use super::start_token::StartToken;
use super::take::{self, Back};
use super::welcome::{
    jar_ended, owned, ran_nothing, said_of_start, start_refused, unwelcomed_after,
};
use super::{Jarred, Spec, Unwelcomed, reap, spec_for};
use crate::pane::earlier::Forget;

/// A start that has its jar running and no welcome from it.
pub(super) struct Unanswered<'a> {
    pub(super) jar: spyc_jar::spawn::Child,
    pub(super) token: StartToken<'a>,
    pub(super) marked: Marked,
}

impl Unanswered<'_> {
    /// What the start of `spec`'s tab in `cwd` comes to, its wait for the jar at
    /// `socket` having met `e`: the jar is ended, but for one another spyc has
    /// taken.
    pub(super) fn ends(
        mut self,
        mut e: anyhow::Error,
        (spec, socket, cwd): (&Spec, &Path, &Path),
        size: (u16, u16),
        forget: &Forget,
    ) -> anyhow::Result<Jarred> {
        // SPYC-TRAP(jar-taken-first): asked before the kill, which would end the
        // other spyc's program with the jar, or leave it running in none.
        if owned(&e) {
            if matches!(self.jar.try_wait(), Ok(None)) {
                return self.left_to_its_owner(spec, socket, size);
            }
            // It ended since, with the program it had started for its owner.
            e = unwelcomed_after(&e, socket);
        }
        let Self {
            mut jar,
            token,
            marked,
        } = self;
        // Gone before its token is given back.
        let _ = jar.kill();
        // Its own exit, however the start saw it go.
        let failed = jar.wait().ok().filter(|s| ran_nothing(*s));
        marked.jar_ended(forget, start_refused(&e) || failed.is_some());
        drop(token);
        Err(match failed {
            Some(status) if e.is::<Unwelcomed>() => jar_ended(status),
            _ => said_of_start(e, cwd),
        })
    }

    /// The jar is another spyc's, and so are its token and its mark: the tab comes to
    /// what a tab open there comes to as it is restored here, a stand-in that says
    /// which spyc has it, or its program once that spyc has let it go.
    fn left_to_its_owner(
        self,
        spec: &Spec,
        socket: &Path,
        size: (u16, u16),
    ) -> anyhow::Result<Jarred> {
        self.marked.keep();
        self.token.its_jar_runs();
        let process = reap(self.jar, socket.to_path_buf());
        let back = Spec {
            adopt: Some(socket.to_path_buf()),
            adopt_process: process,
            ..spec_for(Some(spec.place.clone()), &spec.name, None)?
        }
        .watched(spec.watch.clone());
        match take::back(&back, socket, size)? {
            Back::Taken(jarred) => Ok(*jarred),
            Back::Gone | Back::EndedByQuit => Err(Unwelcomed(None).into()),
        }
    }
}
