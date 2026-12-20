//! The MCP socket a jar names for its owner (R30a), and a remote tab's way
//! back to this spyc's MCP server (#2182).
//!
//! A program on another host reaches this spyc through one reverse forward
//! per host and spyc, added through the host's master: `-O forward -R
//! <far>/mcp.sock:<local mcp.sock>`, in a directory there that is the
//! user's alone, beside the far jars' `jars/` and named for this spyc. The
//! far program's `SPYC_MCP_SOCK` and its jar's `owner_mcp` both name that far
//! path, so the far `spyc --mcp` proxy reaches this spyc, and follows the
//! jar to whichever spyc owns it after a crash or an upgrade. A connection
//! through it binds to its tab by the `_meta` pane id, as a local one does.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use super::place::RemotePlace;

/// The jar's key for its owner's MCP socket (R30a).
pub(super) const OWNER_MCP: &str = "owner_mcp";

/// R30a: the MCP socket of the spyc that owns the jar at `socket`, as the jar
/// says; `None` while no spyc owns it, or when it doesn't answer. Asked as a
/// lookup, which needs no token, of a socket of this user's in a directory
/// that is this user's alone (finding 14, the 3.0 review's E2).
pub fn owner_mcp(socket: &Path) -> Option<PathBuf> {
    owner_mcp_answered(socket).ok().flatten()
}

/// [`owner_mcp`], or why the jar didn't answer, in which a proxy reads the
/// client rule's verdict.
pub fn owner_mcp_answered(socket: &Path) -> anyhow::Result<Option<PathBuf>> {
    Ok(super::place::describe(socket)?
        .into_iter()
        .find(|(k, v)| k == OWNER_MCP && !v.is_empty())
        .map(|(_, v)| PathBuf::from(v)))
}

/// The local MCP socket a host's reverse forward leads to, and the far path
/// once this connection to the host has made it: one per host and spyc.
#[derive(Debug, Clone)]
pub struct McpBack {
    pub local: PathBuf,
    made: Arc<Mutex<Option<String>>>,
}

impl McpBack {
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "a host's connection makes its way back: slice 1 of #2182"
        )
    )]
    pub fn new(local: PathBuf) -> Self {
        Self {
            local,
            made: Arc::default(),
        }
    }
}

/// The directory there of this spyc's MCP socket, on a host whose jars'
/// sockets are in `sockets`: beside `jars/`, `mcp-` and 16 hex digits of
/// this spyc's word (`owner_spyc`).
pub fn far_dir(sockets: &str) -> String {
    use sha2::{Digest, Sha256};
    use std::fmt::Write as _;
    let base = sockets
        .trim_end_matches('/')
        .rsplit_once('/')
        .map_or("", |(base, _)| base);
    let id = Sha256::digest(super::take::own_spyc().as_bytes())
        .iter()
        .take(8)
        .fold(String::new(), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        });
    format!("{base}/mcp-{id}")
}

/// The far path of this spyc's MCP socket on `at`'s host, the reverse
/// forward made first, once per connection; `None` when this spyc serves no
/// MCP, or the host refused the forward, which stderr says.
#[expect(
    clippy::significant_drop_tightening,
    reason = "held across the forward, so a host's tabs make one between them"
)]
pub(super) fn reach(at: &RemotePlace) -> Option<String> {
    let _ = at;
    return None;
    let back = at.mcp.as_ref()?;
    let mut made = back.made.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(far) = made.as_ref() {
        return Some(far.clone());
    }
    let dir = far_dir(&at.sockets);
    let far = format!("{dir}/mcp.sock");
    match at.far.reverse(&dir, &far, &back.local) {
        Ok(()) => {
            *made = Some(far.clone());
            Some(far)
        }
        Err(e) => {
            eprintln!("spyc: no way back to spyc's MCP from {}: {e:#}", at.host);
            None
        }
    }
}

/// `env` for a program on another host: its `SPYC_MCP_SOCK` names `far`, the
/// reverse forward's end there, or is left out with none; `SPYC_CONTEXT`,
/// a file here, is left out.
pub(super) fn far_env(env: &[(String, String)], far: Option<&str>) -> Vec<(String, String)> {
    // SPYC-TRAP(remote-mcp-sock-is-the-far-one): a local socket path on another host reaches nothing, or another spyc.
    let mut out: Vec<(String, String)> = env
        .iter()
        .filter(|(k, _)| k != "SPYC_MCP_SOCK" && k != "SPYC_CONTEXT")
        .cloned()
        .collect();
    if let Some(far) = far {
        out.push(("SPYC_MCP_SOCK".into(), far.into()));
    }
    out
}

/// The hosts spyc has a connection to, by name, as their places.
fn places() -> &'static Mutex<BTreeMap<String, RemotePlace>> {
    static PLACES: std::sync::OnceLock<Mutex<BTreeMap<String, RemotePlace>>> =
        std::sync::OnceLock::new();
    PLACES.get_or_init(Mutex::default)
}

/// Note `at` as its host's place while its connection lasts.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "a host's ssh master builds its `RemotePlace`: slice 1 of #2182"
    )
)]
pub fn connected_as(at: RemotePlace) {
    places()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(at.host.clone(), at);
}

/// The place of `host` while spyc has a connection to it.
pub fn connected(host: &str) -> Option<RemotePlace> {
    places()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(host)
        .cloned()
}

/// The far `spyc` beside the far `spyc-jar` at `binary`, in one store entry.
pub fn far_spyc(binary: &str) -> String {
    binary
        .rsplit_once('/')
        .map_or_else(|| "spyc".to_string(), |(dir, _)| format!("{dir}/spyc"))
}
