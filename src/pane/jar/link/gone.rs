//! A stand-in's parts, for a tab with no program here: its screen
//! ([`NoteReader`]), its PTY master ([`GoneMaster`]) and its program
//! ([`GoneChild`]), which [`super::stand_in`] puts together.

use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError, mpsc};

use portable_pty::{Child, ChildKiller, ExitStatus, MasterPty, PtySize};

use super::{Lost, Starting};

/// A stand-in's screen: its note, then, for one that stays open, each line
/// its [`super::Watch`] adds, until its master and every watch are dropped.
pub(super) struct NoteReader {
    pub note: Vec<u8>,
    pub pos: usize,
    pub held: Option<mpsc::Receiver<Vec<u8>>>,
}

impl Read for NoteReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        while self.pos >= self.note.len() {
            let Some(held) = &self.held else {
                return Ok(0);
            };
            match held.recv() {
                Ok(more) => {
                    self.note = more;
                    self.pos = 0;
                }
                Err(_) => return Ok(0),
            }
        }
        let n = out.len().min(self.note.len() - self.pos);
        out[..n].copy_from_slice(&self.note[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

pub(super) struct GoneMaster {
    pub size: Mutex<PtySize>,
    pub note: Mutex<Option<NoteReader>>,
    /// Keeps an open stand-in's reader waiting.
    pub _open: mpsc::Sender<Vec<u8>>,
}

impl MasterPty for GoneMaster {
    fn resize(&self, size: PtySize) -> anyhow::Result<()> {
        *self.size.lock().unwrap_or_else(PoisonError::into_inner) = size;
        Ok(())
    }
    fn get_size(&self) -> anyhow::Result<PtySize> {
        Ok(*self.size.lock().unwrap_or_else(PoisonError::into_inner))
    }
    fn try_clone_reader(&self) -> anyhow::Result<Box<dyn Read + Send>> {
        let note = self
            .note
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        Ok(match note {
            Some(note) => Box::new(note),
            None => Box::new(io::empty()),
        })
    }
    fn take_writer(&self) -> anyhow::Result<Box<dyn Write + Send>> {
        Ok(Box::new(io::sink()))
    }
    fn process_group_leader(&self) -> Option<libc::pid_t> {
        None
    }
    fn as_raw_fd(&self) -> Option<std::os::fd::RawFd> {
        None
    }
    fn tty_name(&self) -> Option<PathBuf> {
        None
    }
}

/// A stand-in's program: none, ended as `ended` says, or not yet.
#[derive(Debug)]
pub(super) struct GoneChild {
    pub ended: Option<Lost>,
    /// What a [`super::Watch`] sees go once the stand-in is killed, as a tab's
    /// close does at once (`Pane::shutdown_detached`), or dropped.
    pub tab: Option<Arc<Starting>>,
}

impl ChildKiller for GoneChild {
    fn kill(&mut self) -> io::Result<()> {
        self.tab = None;
        Ok(())
    }
    fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
        Box::new(Self {
            ended: self.ended,
            tab: None,
        })
    }
}

impl Child for GoneChild {
    fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        Ok(self.ended.map(|l| ExitStatus::with_signal(l.label())))
    }
    /// An open stand-in has nothing to wait for: it ends as never started.
    fn wait(&mut self) -> io::Result<ExitStatus> {
        Ok(ExitStatus::with_signal(
            self.ended.unwrap_or(Lost::Unstarted).label(),
        ))
    }
    fn process_id(&self) -> Option<u32> {
        None
    }
}
