//! The client rule (SPYC-TRAP `jar-client-rule`), kept once for every
//! client. A client that meets a critical kind it doesn't know closes its
//! connection, every half of it, so an owner's lease goes as at any close,
//! and says which kind it met: the error it reads is an [`UnknownKind`].
//! The jar reads the connection as an ordered stream: it acts on every whole
//! frame the client sent before the close, and the lease goes when its
//! reader reaches the end of what was sent. The close also stops an outbox's
//! pings, and drops what it still had queued. After such a close it doesn't
//! connect again on its own or on a timer; it may when a person asks, or when
//! a request it can't serve otherwise needs the connection. A retry before
//! any welcome isn't covered.
//!
//! The fact lives on what held the connection (a tab's link, a proxy, an
//! attach client), never in a record of the process's: a new jar is a new
//! fact. Each holder reads the verdict with [`met_in`].

use std::os::unix::net::UnixStream;

/// What ended a connection to a jar under the rule: the jar sent a critical
/// frame of `kind`, which this client doesn't know.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnknownKind {
    pub kind: u8,
}

impl std::fmt::Display for UnknownKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "the jar sent a critical frame of kind {}, which this client doesn't know",
            self.kind
        )
    }
}

impl std::error::Error for UnknownKind {}

/// Close `stream`, whose jar sent the critical `kind`, every half of it,
/// and every clone with it; the error that names the kind.
pub(super) fn closed(stream: &UnixStream, kind: u8) -> UnknownKind {
    let _ = stream.shutdown(std::net::Shutdown::Both);
    UnknownKind { kind }
}

/// The critical kind the client rule closed the connection `e` came from
/// on, when it did: what the connection's holder keeps as its fact.
pub fn met_in(e: &anyhow::Error) -> Option<UnknownKind> {
    e.chain()
        .find_map(|cause| cause.downcast_ref::<UnknownKind>())
        .copied()
}
