//! Whose a jar is, as it tells an agent's MCP proxy: the spyc that owns it
//! and the tab it holds. The jar a proxy is given may not be the one of the
//! pane it is given (`mcp::pane_spyc`).

use std::path::{Path, PathBuf};

use spyc_jar::client::Outbox;
use spyc_jar::proto::Msg;

use super::{OWNER_MCP, place, take};

/// Tell the jar at the end of `out` which spyc owns it now; it forgets both
/// when this connection goes.
///
/// It names its owner's MCP socket to the pane's proxy and hooks, which follow
/// it to this spyc after a crash, a handover or an upgrade: not from another
/// host, so only when the jar is `here`. And it has the owner's own word
/// (#2182).
pub(super) fn name_owner(out: &Outbox, here: bool) -> anyhow::Result<()> {
    if let Some(mcp) = crate::mcp::socket_path().filter(|_| here) {
        out.send(&Msg::SetInfo {
            key: OWNER_MCP.into(),
            value: mcp.display().to_string(),
        })?;
    }
    out.send(&Msg::SetInfo {
        key: take::OWNER_SPYC.into(),
        value: take::own_spyc().into(),
    })?;
    Ok(())
}

/// What the jar at a proxy's `SPYC_JAR_SOCKET` says of itself.
pub struct Whose {
    /// The MCP socket of the spyc that owns it; `None` while none does.
    pub owner: Option<PathBuf>,
    /// The tab it holds; `None` for a capture's, or one not told yet.
    pane: Option<String>,
    /// What it holds: a pane, a task or a capture.
    is: Option<String>,
    /// The pid of the program it runs.
    pub runs: Option<u32>,
}

impl Whose {
    pub fn from(fields: Vec<(String, String)>) -> Self {
        let mut whose = Self {
            owner: None,
            pane: None,
            is: None,
            runs: None,
        };
        for (key, value) in fields.into_iter().filter(|(_, v)| !v.is_empty()) {
            match key.as_str() {
                OWNER_MCP => whose.owner = Some(value.into()),
                "pane_id" => whose.pane = Some(value),
                "is" => whose.is = Some(value),
                "program_pid" => whose.runs = value.parse().ok(),
                _ => {}
            }
        }
        whose
    }

    /// Whether it hasn't been told which tab it holds.
    pub const fn tab_untold(&self) -> bool {
        self.pane.is_none()
    }

    /// The tab it holds, or held before that was made a task.
    pub fn into_tab(self) -> Option<String> {
        self.pane
    }

    /// Whether it says it isn't the jar of `pane`: it holds another tab, or
    /// none. One that hasn't been told its tab yet doesn't say so.
    pub fn isnt_of(&self, pane: &str) -> bool {
        self.pane.as_deref().map_or_else(
            || self.is.as_deref().is_some_and(|is| is != "pane"),
            |own| own != pane,
        )
    }
}

/// Whose the jar at `socket` is, or why it didn't answer. Asked as a lookup,
/// as [`super::owner_mcp_answered`] is.
pub fn whose(socket: &Path) -> anyhow::Result<Whose> {
    Ok(Whose::from(place::describe(socket)?))
}

#[cfg(test)]
mod tests {
    use super::Whose;

    #[test]
    fn a_jar_says_whether_it_is_another_panes() {
        let cases: [(&[(&str, &str)], bool); 6] = [
            (&[("is", "pane"), ("pane_id", "named")], false),
            (&[("is", "task"), ("pane_id", "named")], false),
            (&[("is", "pane"), ("pane_id", "other")], true),
            (&[("is", "capture")], true),
            // Told nothing yet, or not all of it.
            (&[], false),
            (&[("is", "pane"), ("pane_id", "")], false),
        ];
        for (told, isnt) in cases {
            let fields = told.iter().map(|(k, v)| ((*k).into(), (*v).into()));
            assert_eq!(
                Whose::from(fields.collect()).isnt_of("named"),
                isnt,
                "{told:?}"
            );
        }
    }
}
