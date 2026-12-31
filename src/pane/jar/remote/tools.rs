//! spyc's tools for the agent of a remote tab (#2182): a door here for that tab
//! alone (`mcp::far`), and a socket on its host whose connections ssh brings to
//! it.
//!
//! The socket there is in a directory the far user alone can enter, which goes
//! with the connection (`remote::tools_dir`). The tab's program is told of it as
//! `SPYC_MCP_SOCK`, and the jar is told too, so that a proxy or a hook of the
//! program's finds the next one after a link that dropped. The door closes with
//! the tab, its program or its passing to another pane or spyc, and from then
//! on nothing that still reaches the far socket is answered.
//!
//! No tab fails by this: with no socket to be had there, as where sshd allows no
//! second session, the tab starts with no tools and spyc's MCP log says why. It is
//! tried once in a start, before the jar there is sent for, and again when the
//! tab is next taken back.

use std::ffi::OsString;
use std::path::Path;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, PoisonError};

use super::super::{OWNER_MCP, tokens};
use super::images::Images;
use super::{FarTab, Jarred, Link, Msg, Reached, forwards, ssh};
use crate::mcp::far::{Door, FarCaller, no_tools};
use crate::mcp_cmd::McpRequest;
use crate::remote::{ForwardRequest, ForwardSpec};

/// The variables a program there gets from here, beside what its host gives
/// it: what its terminal is, and, when spyc's `tools` have a socket there, that
/// one and the tab's id. No path of this machine's goes, nor its ssh agent.
// SPYC-TRAP(remote-env-is-the-hosts): a local path on another host names
// nothing, or something else.
pub(super) fn far_env(tools: Option<&str>, tab: &str) -> Vec<(OsString, OsString)> {
    let tools = tools.map(|there| [("SPYC_MCP_SOCK", there), ("SPYC_PANE_ID", tab)]);
    [("TERM", "xterm-256color"), ("COLORTERM", "truecolor")]
        .into_iter()
        .chain(tools.into_iter().flatten())
        .map(|(k, v)| (OsString::from(k), OsString::from(v)))
        .collect()
}

/// What a remote tab has of its agent's tools.
#[derive(Debug, Clone, Default)]
pub(super) struct Tools {
    /// Where the agent's requests go; `None` in a spyc that serves none.
    to_loop: Option<Sender<McpRequest>>,
    open: Arc<Mutex<Option<Open>>>,
    /// What was pasted into it for that agent.
    pub(super) images: Images,
}

/// A tab's door, and the socket on its host that leads to it.
#[derive(Debug)]
struct Open {
    door: Option<Door>,
    link: Link,
    host: String,
    /// The forward, and its socket there.
    spec: String,
    there: String,
}

impl Drop for Open {
    /// Close the door, then have the socket on the host go, off this thread:
    /// the loop's may be this one.
    fn drop(&mut self) {
        self.door = None;
        let host = std::mem::take(&mut self.host);
        let (link, spec) = (self.link.clone(), std::mem::take(&mut self.spec));
        let there = std::mem::take(&mut self.there);
        let closing = move || {
            // A connection that has gone took both with it.
            let machine = ssh::hosts().known_as(&host, &link.alias);
            if ssh::hosts().connected(&machine).is_none() {
                return;
            }
            let _ = link.ask_forward(ForwardRequest::Cancel, ForwardSpec::Remote(&spec));
            let _ = link.run_script(&format!("rm -f \"{there}\""), b"", "closing a tab's tools");
        };
        let _ = std::thread::Builder::new()
            .name("far-tools-close".into())
            .spawn(closing);
    }
}

impl Tools {
    /// None open yet, for the same loop.
    pub(super) fn anew(&self) -> Self {
        Self {
            to_loop: self.to_loop.clone(),
            open: Arc::default(),
            images: Images::default(),
        }
    }

    fn put(&self, open: Option<Open>) {
        let mut now = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        let was = std::mem::replace(&mut *now, open);
        drop(now);
        drop(was);
    }

    /// Close the door, if one is open, and have the images there go.
    pub(super) fn close(&self) {
        self.put(None);
        self.images.close();
    }

    /// The socket there, when it is in `dir`: one of the connection that
    /// `dir` is, not of one that has gone.
    fn open_in(&self, dir: &str) -> Option<String> {
        let open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        let there = open.as_ref().map(|open| open.there.clone());
        drop(open);
        there.filter(|there| Path::new(there).parent() == Some(Path::new(dir)))
    }
}

impl FarTab {
    /// The tab, its agent's requests going to the loop by `to_loop`.
    #[must_use]
    pub fn with_tools(mut self, to_loop: Option<Sender<McpRequest>>) -> Self {
        self.tools.to_loop = to_loop;
        self
    }
}

impl Reached<'_> {
    /// The tab's socket for spyc's tools on its host: the one there is, else
    /// one made now. `None` when it can't have one.
    pub(super) fn tools(&self) -> Option<String> {
        let tab = self.start.tab;
        let to_loop = tab.tools.to_loop.clone()?;
        match self.open_tools(to_loop) {
            Ok(there) => Some(there),
            Err(why) => {
                tab.tools.put(None);
                no_tools(&tab.id, &tab.host, &format!("{why:#}"));
                None
            }
        }
    }

    /// The tab's socket for spyc's tools, when the start that has just sent for
    /// its jar opened one: no new try, however long that would take, as the jar
    /// waits for its tab only so long before it goes.
    pub(super) fn tools_open(&self) -> Option<String> {
        let tab = self.start.tab;
        (tab.tools).open_in(&ssh::hosts().tools_dir_now(&self.machine())?)
    }

    fn open_tools(&self, to_loop: Sender<McpRequest>) -> anyhow::Result<String> {
        let tab = self.start.tab;
        let new = format!("m{}", some_hex()?);
        let dir = ssh::hosts()
            .tools_dir(&self.machine(), &self.link, &self.at, &new)
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        if let Some(there) = tab.tools.open_in(&dir) {
            return Ok(there);
        }
        let there = format!("{dir}/{}", some_hex()?);
        forwards::fits_there(&tab.host, &self.at, &there)?;
        let here = forwards::ready(&self.start.place, &tab.host, &there)?;
        let spec = forwards::spec_back(&there, &here).map_err(anyhow::Error::msg)?;
        let who = FarCaller {
            pane_id: tab.id.clone(),
            host: tab.host.clone(),
            cwd: tab
                .far_dir(&self.at.home)
                .ok()
                .and_then(|dir| dir.into_os_string().into_string().ok()),
        };
        let door = Door::open(&here, who, to_loop)?;
        self.link
            .ask_forward(ForwardRequest::Forward, ForwardSpec::Remote(&spec))
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let open = Open {
            door: Some(door),
            link: self.link.clone(),
            host: tab.host.clone(),
            spec,
            there: there.clone(),
        };
        // Held as it is kept, so a close meanwhile finds it or is seen here.
        let jar = tab.lock();
        anyhow::ensure!(!jar.closed, "its tab closed");
        tab.tools.put(Some(open));
        drop(jar);
        Ok(there)
    }

    /// Tell the tab's jar, just taken, of the socket `there`: its program's
    /// proxy and hooks ask the jar for it.
    pub(super) fn names_tools(there: Option<String>, jarred: &Jarred) -> anyhow::Result<()> {
        if let (Some(value), Some(signals)) = (there, &jarred.signals) {
            let key = OWNER_MCP.into();
            signals.0.out.send(&Msg::SetInfo { key, value })?;
        }
        Ok(())
    }
}

/// Eight hex digits no other name has.
fn some_hex() -> anyhow::Result<String> {
    let mut random = tokens::new()?;
    random.truncate(8);
    Ok(String::from_utf8(random)?)
}
