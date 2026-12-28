//! The spyc an agent's MCP proxy starts on. The rule: a call that changes
//! something never runs in a project the agent's pane doesn't belong to
//! (#2066), so a pane's proxy takes the spyc that has the pane and no other:
//! the owner its jar names, the spyc that launched it, or one rooted at the
//! agent's directory or above that says it holds the pane. The jar an agent is
//! told of may be another pane's, the one its spyc runs in, or the pane may
//! be that one and the jar its own ([`has_pane`]). One that runs and doesn't
//! answer in time, or has gone, says neither: none is taken then when the jar
//! isn't named for that pane, and beside a silent one that is, only a spyc
//! that says it holds the pane.
//! With no such spyc, the proxy answers in place, reading only, says which of the
//! two it is ([`Unfound`]) to a call that would change something, and looks
//! again at each request (`proxy::Start::Alone`), so it finds its spyc once
//! `spyc -r` has the tab.

use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};

use super::follow::{Outgoing, Upstream};
use super::protocol::PANE_ID_META;
use super::server::discover_spyc;
use super::{PaneEnv, mcp_log, reach};
use crate::pane::jar::{Whose, far_name, place};

/// How long a spyc asked whether it holds a pane has for each answer: past
/// the 5 s its loop has to give one.
const HOLDS_WAIT: Duration = Duration::from_secs(6);

/// Why no spyc was taken for a pane.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Unfound {
    /// None that answers has it.
    #[default]
    NoSpyc,
    /// The jar runs and didn't answer in time, so which one has it isn't known.
    SilentJar,
}

/// The spyc that has the pane `env` describes, whose agent runs in `cwd`; an
/// error while none does, or none can be told to. The jar is asked once: each
/// asking may take its whole wait, and an agent waits 10 s or so for a server
/// to start.
pub(super) fn spyc_of(env: &PaneEnv, cwd: &Path) -> Result<UnixStream, Unfound> {
    let pane = env.pane_id.as_deref();
    let holds = |sock: &Path| pane.is_some_and(|pane| holds_pane(sock, pane));
    let jar = env.jar.as_deref();
    let asked = jar.map(crate::pane::jar::whose);
    let silent = matches!(&asked, Some(Err(_))) && jar.is_some_and(|jar| !place::gone(jar));
    if let (Some(Err(e)), Some(jar)) = (&asked, jar) {
        let jar = jar.display();
        mcp_log(&format!("stdio: no answer from the jar {jar}: {e:#}"));
    }
    let whose = asked.and_then(Result::ok);
    let program = whose.as_ref().and_then(|whose| whose.runs);
    // A jar that isn't the pane's is another pane's, passed on, where the spyc
    // that has the pane named runs in it; or it is the program's own, and the
    // pane the one its spyc runs in, whose spyc would act in its own project.
    let another =
        (jar.zip(pane)).is_some_and(|(jar, pane)| isnt_the_panes(whose.as_ref(), jar, pane));
    let takes = |sock: &Path| (!another || runs_in(sock, program)) && holds(sock);
    let answered = whose.is_some();
    if let Some(owner) = whose.and_then(|whose| whose.owner)
        && has_pane(&owner, env, program, &holds)
    {
        mcp_log(&format!("stdio: the pane's jar names {}", owner.display()));
        return reach(&owner).map_err(|e| {
            mcp_log(&format!("stdio: {} is not reached: {e}", owner.display()));
            Unfound::NoSpyc
        });
    }
    // A jar that answers and names no owner may have left the launching spyc,
    // and that spyc's pid may be another's now: it is asked. So it is when the
    // owner named hasn't the pane, or the jar doesn't answer, but for the pane's
    // own jar once that has gone.
    let unowned = answered || silent || another;
    if let Some(sock) = &env.sock {
        mcp_log(&format!("stdio: trying env socket {}", sock.display()));
        if (!unowned || takes(sock))
            && let Ok(stream) = reach(sock)
        {
            mcp_log("stdio: connected via env socket, proxying");
            return Ok(stream);
        }
    }
    let unfound = if silent {
        Unfound::SilentJar
    } else {
        Unfound::NoSpyc
    };
    pane.and_then(|_| discover_spyc(cwd, &takes)).ok_or(unfound)
}

/// Whether the jar at `jar` isn't `pane`'s: `whose`, its answer, says so, or its
/// name isn't that pane's and it doesn't say. It gave no answer, has gone, as a
/// script's does before a program the script left running, or hasn't been told its
/// tab, as when its spyc ended just after the start.
pub(super) fn isnt_the_panes(whose: Option<&Whose>, jar: &Path, pane: &str) -> bool {
    whose.is_some_and(|whose| whose.isnt_of(pane))
        || (whose.is_none_or(Whose::tab_untold) && !named_for(jar, pane))
}

/// Whether the jar at `jar` is `pane`'s by its name, which a tab's id gives it
/// here and on another host.
fn named_for(jar: &Path, pane: &str) -> bool {
    let name = jar.file_stem().and_then(|name| name.to_str());
    name.is_some_and(|name| far_name::named_for(name, pane))
}

/// Whether `owner`, the spyc that owns the jar `env` names, which runs
/// `program`, has the pane `env` describes. The spyc that [`launched`] the agent does, or answers that
/// the pane has moved; another is asked. One that says no may be a spyc whose
/// pane the launching spyc runs in, its jar passed on to a tab with none of its
/// own by an earlier spyc. Or the jar is the tab's own and the pane isn't: a
/// tab spyc gives no id, in a spyc run in another's pane, names that pane. The
/// launching spyc holds the pane named in both, and runs in the jar in the
/// first alone.
fn has_pane(
    owner: &Path,
    env: &PaneEnv,
    program: Option<u32>,
    holds: &dyn Fn(&Path) -> bool,
) -> bool {
    let launcher = env.sock.as_deref();
    env.pane_id.is_none()
        || launched(owner, env)
        || holds(owner)
        || launcher.is_some_and(|sock| holds(sock) && !runs_in(sock, program))
}

/// Whether the spyc whose socket is `owner` launched the agent: its socket is
/// the one `env` names, or its pid is in the context file's name. A script's
/// tab is told its own spyc's context file, but no socket or pane, so in a
/// spyc run in another's pane it names that spyc's.
fn launched(owner: &Path, env: &PaneEnv) -> bool {
    let context = (env.context.as_deref())
        .and_then(|file| crate::context::context_file_pid(file.file_name()?.to_str()?));
    env.sock.as_deref() == Some(owner) || (context.is_some() && context == pid_of(owner))
}

/// The pid of the spyc whose socket is `sock`, which names it.
fn pid_of(sock: &Path) -> Option<u32> {
    let name = sock.file_stem()?.to_str()?;
    name.strip_prefix("mcp-")?.parse().ok()
}

/// Whether the spyc whose socket is `sock` runs in the jar whose program is
/// `program`, by its pid.
fn runs_in(sock: &Path, program: Option<u32>) -> bool {
    pid_of(sock).zip(program).is_some_and(|(pid, program)| {
        crate::proc_group::has_ancestor(pid, |above, _| above == program)
    })
}

/// Whether the spyc at `sock` says it holds `pane`: `get_spyc_context` on a
/// connection that names it answers with the caller's own tab.
fn holds_pane(sock: &Path, pane: &str) -> bool {
    let holds = asked_pane(sock, pane).is_some_and(|id| id == pane);
    if !holds {
        mcp_log(&format!(
            "stdio: {} doesn't hold pane {pane}",
            sock.display()
        ));
    }
    holds
}

/// The id of the tab the spyc at `sock` finds for a connection from `pane`.
fn asked_pane(sock: &Path, pane: &str) -> Option<String> {
    let mut spyc = Upstream::new(reach(sock).ok()?, HOLDS_WAIT).ok()?;
    let mut ask = |id: u32, method: &str, params: Value| {
        let msg = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        let out = Outgoing {
            text: &msg.to_string(),
            parsed: Some(&msg),
        };
        let reply = spyc.exchange(out, HOLDS_WAIT, &mut Vec::new()).ok()??;
        serde_json::from_str::<Value>(&reply).ok()
    };
    let bound = ask(1, "initialize", json!({"_meta": {PANE_ID_META: pane}}))?;
    bound.get("result")?;
    let context = ask(
        2,
        "tools/call",
        json!({"name": "get_spyc_context", "arguments": {}}),
    )?;
    let context = context["result"]["content"][0]["text"].as_str()?;
    let context: Value = serde_json::from_str(context).ok()?;
    context["pane"]["id"].as_str().map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use super::super::{framing, socket_path_for, state_dir};
    use super::*;

    /// A socket that counts its connections, each served by a function, until dropped.
    struct StandIn {
        socket: PathBuf,
        met: Arc<AtomicUsize>,
        stop: Arc<AtomicBool>,
    }

    impl StandIn {
        fn at(socket: PathBuf, serve: fn(UnixStream)) -> Self {
            let listener = UnixListener::bind(&socket).unwrap();
            let met = Arc::new(AtomicUsize::new(0));
            let stop = Arc::new(AtomicBool::new(false));
            let (counted, stopped) = (Arc::clone(&met), Arc::clone(&stop));
            std::thread::spawn(move || {
                for conn in listener.incoming().map_while(Result::ok) {
                    if stopped.load(Ordering::SeqCst) {
                        return;
                    }
                    counted.fetch_add(1, Ordering::SeqCst);
                    serve(conn);
                }
            });
            Self { socket, met, stop }
        }

        /// A jar that takes a connection and says nothing on it, in a folder of
        /// its own in `dir`: both are to be this user's alone.
        fn silent_jar(dir: &Path, name: &str) -> Self {
            let jars = dir.join("jars");
            let _ = std::fs::create_dir(&jars);
            std::fs::set_permissions(&jars, std::fs::Permissions::from_mode(0o700)).unwrap();
            Self::at(jars.join(format!("{name}.sock")), drop)
        }

        fn met(&self) -> usize {
            self.met.load(Ordering::SeqCst)
        }
    }

    impl Drop for StandIn {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            let _ = UnixStream::connect(&self.socket);
        }
    }

    /// A folder of this user's alone, as a jar's socket is trusted in.
    fn private_dir() -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix("ps")
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in("/tmp")
            .unwrap()
    }

    /// A spyc that says it holds the pane `named`.
    fn holds_named(conn: UnixStream) {
        let mut writer = conn.try_clone().unwrap();
        let mut reader = std::io::BufReader::new(conn);
        while let Ok(msg) = framing::read_lsp_message(&mut reader) {
            let msg: Value = serde_json::from_str(&msg).unwrap();
            let Some(id) = msg.get("id") else { continue };
            let context = json!({"pane": {"id": "named"}}).to_string();
            let result = json!({"content": [{"type": "text", "text": context}]});
            let reply = json!({"jsonrpc": "2.0", "id": id, "result": result});
            if framing::send_message(&mut writer, &reply.to_string()).is_err() {
                return;
            }
        }
    }

    /// Each asking of a jar that doesn't answer costs its whole wait. The spyc
    /// named and the one rooted at the agent's directory both say they hold the
    /// pane, and neither is taken.
    #[test]
    fn a_silent_jar_is_asked_once_in_a_look() {
        let (state, jars, project) = (private_dir(), private_dir(), private_dir());
        crate::state::with_state_root(state.path(), || {
            let pid = std::process::id();
            let sidecar = state_dir().unwrap().join(format!("mcp-{pid}.root"));
            std::fs::write(sidecar, project.path().to_str().unwrap()).unwrap();
            let spyc = StandIn::at(socket_path_for(pid).unwrap(), holds_named);
            let jar = StandIn::silent_jar(jars.path(), "0123456789abcdef");
            let env = PaneEnv {
                sock: Some(spyc.socket.clone()),
                pane_id: Some("named".into()),
                context: None,
                jar: Some(jar.socket.clone()),
            };
            assert!(spyc_of(&env, project.path()).is_err(), "a spyc was taken");
            assert_eq!(jar.met(), 1, "askings of the jar");
        });
    }

    /// A status report names the pane its environment does. Beside a jar that isn't
    /// known to be that pane's, silent or gone, it goes nowhere: the pane and the
    /// spyc named may be the ones the agent's own spyc runs in.
    #[test]
    fn a_report_beside_a_jar_not_known_as_the_panes_goes_nowhere() {
        let (state, jars, project) = (private_dir(), private_dir(), private_dir());
        crate::state::with_state_root(state.path(), || {
            let spyc = StandIn::at(jars.path().join("spyc.sock"), drop);
            let report = |jar: &Path| {
                let sock = spyc.socket.to_str().unwrap();
                super::super::report_stream(sock, Some("named"), project.path(), Some(jar))
            };
            let silent = StandIn::silent_jar(jars.path(), "0123456789abcdef");
            let own = StandIn::silent_jar(jars.path(), &place::short_name("named"));
            assert!(report(&own.socket).is_some(), "the pane's own jar, silent");
            assert!(report(&silent.socket).is_none(), "a silent jar");
            assert_eq!((own.met(), silent.met()), (1, 1), "each jar was asked");
            assert!(
                report(&jars.path().join("fedcba9876543210.sock")).is_none(),
                "one gone"
            );
        });
    }

    /// Its spyc tells a jar one thing at a time, and may end between two.
    #[test]
    fn a_jar_not_told_its_tab_is_the_panes_by_its_name() {
        let own = format!("/j/{}.sock", place::short_name("named"));
        let other = "/j/0123456789abcdef.sock";
        // On another host, and that of another tab started there.
        let far = |tab| {
            format!(
                "/j/{}.sock",
                far_name::far_name("9e107d", tab, "0123456789")
            )
        };
        let (far, others) = (far("named"), far("other"));
        let pane = ("is", "pane");
        for (jar, told, isnt) in [
            (&*far, &[][..], false),
            (&far, &[pane], false),
            (&far, &[pane, ("pane_id", "other")], true),
            (&far, &[("is", "capture")], true),
            (&others, &[], true),
            (&own, &[], false),
            (&own, &[pane], false),
            (&own, &[pane, ("pane_id", "other")], true),
            (other, &[], true),
            (other, &[pane], true),
            (other, &[pane, ("pane_id", "named")], false),
        ] {
            let fields = told.iter().map(|(k, v)| ((*k).into(), (*v).into()));
            let whose = Whose::from(fields.collect());
            let found = isnt_the_panes(Some(&whose), Path::new(jar), "named");
            assert_eq!(found, isnt, "{jar} {told:?}");
        }
        for (jar, isnt) in [
            (&*own, false),
            (other, true),
            (&far, false),
            (&others, true),
        ] {
            let found = isnt_the_panes(None, Path::new(jar), "named");
            assert_eq!(found, isnt, "{jar}, silent");
        }
    }
}
