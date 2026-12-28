//! spyc's tools for an agent in a tab on another host (#2182): a socket here
//! for each remote tab, which so far answers as the local server does.

use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;

use crate::mcp_cmd::McpRequest;

/// The tab a door is for, as this spyc knows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FarCaller {
    pub pane_id: String,
    pub host: String,
    /// The directory there its program started in, when that is known whole.
    pub cwd: Option<String>,
}

/// A remote tab's own socket here.
#[derive(Debug)]
pub struct Door {
    _path: PathBuf,
}

impl Door {
    pub fn open(path: &Path, _who: FarCaller, to_loop: Sender<McpRequest>) -> anyhow::Result<Self> {
        let listener = UnixListener::bind(path)?;
        std::thread::Builder::new()
            .name("far-agent-door".into())
            .spawn(move || {
                for stream in listener.incoming().map_while(Result::ok) {
                    let to_loop = to_loop.clone();
                    let serve = move || {
                        let _ = super::server::handle_socket_connection(
                            stream,
                            Path::new("/nowhere"),
                            &to_loop,
                        );
                    };
                    let _ = std::thread::Builder::new().spawn(serve);
                }
            })?;
        Ok(Self {
            _path: path.to_path_buf(),
        })
    }
}

/// Say in spyc's MCP log that the tab `who` names has no tools, and why.
pub fn no_tools(who: &str, host: &str, why: &str) {
    super::mcp_log(&format!("far: no tools for tab {who} on {host}: {why}"));
}
