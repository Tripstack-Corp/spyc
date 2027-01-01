//! `:remote connect <name>`: connect to a host spyc knows (`app::remote_hosts`)
//! and ready it for remote tabs (#2182): spyc's one ssh connection to it,
//! the bootstrap and, when its store lacks this build, the push
//! (`crate::remote`). All of it runs on a worker: the command returns
//! `Effect::Remote`, the executor starts the worker, and its outcome
//! lands on the asking project's `remote_results` with a `Wake::Remote`;
//! [`App::apply_remote_outcomes`], in the loop's drain phase, drains every
//! project's and flashes each in the project that asked, which
//! `:events` keeps. A host a project is connecting already is asked once.
//! The masters are the process's (`crate::remote::ssh::hosts`) and end with
//! spyc ([`App::end_remote_hosts`]).

use super::landing::spawn_worker;
use super::{App, Effect, Wake};
use crate::remote::{Failure, Ready, Ssh, ssh};

/// A connect for the executor to start: the host's name and ssh alias, and
/// whether spyc asks for compression.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteConnect {
    pub name: String,
    pub alias: String,
    pub compression: bool,
}

/// What the executor does with a host, on a worker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Work {
    Connect(RemoteConnect),
    /// End the connection of the host of this name (`app::remote_hosts`).
    Disconnect(String),
    /// Read the names in the ssh configuration of the user with this home
    /// directory.
    SshNames(std::path::PathBuf),
    /// A step of an image pasted at an agent there (`app::far_images`).
    Image(super::far_images::ImageWork),
}

/// What a connect's worker lands: the host's name and how it went.
#[derive(Debug)]
pub struct RemoteLanded {
    pub name: String,
    pub outcome: Result<Ready, Failure>,
}

impl App {
    /// Connect to the host `name`, as the user asks, unless it is
    /// connecting already.
    pub(super) fn remote_connect(&mut self, name: &str) -> Vec<Effect> {
        let compression = self.state.active_project().config.remote.compresses(name);
        let Some(alias) = self.alias_of(name) else {
            self.no_such_host(name);
            return Vec::new();
        };
        ssh::hosts().ask_for(name);
        // The address the name stands for at this moment: a connect to one
        // it no longer does is refused (#2861).
        super::remote_tabs::note_way(name, &alias, compression);
        if !self
            .runtime
            .project_mut()
            .remote_connecting
            .insert(name.to_string())
        {
            self.state
                .flash_info(format!("remote {name}: already connecting"));
            return Vec::new();
        }
        self.state
            .flash_info(format!("remote {name}: connecting to {alias}"));
        vec![Effect::Remote(Work::Connect(RemoteConnect {
            name: name.to_string(),
            alias,
            compression,
        }))]
    }

    /// `Effect::Remote`'s executor half.
    pub(super) fn spawn_remote(&self, work: Work) {
        match work {
            Work::Connect(op) => self.spawn_remote_connect(op),
            Work::Disconnect(name) => self.spawn_remote_disconnect(name),
            Work::SshNames(home) => self.spawn_ssh_names(home),
            Work::Image(work) => self.spawn_image_there(work),
        }
    }

    /// The connect, on a worker.
    fn spawn_remote_connect(&self, op: RemoteConnect) {
        let sender = self
            .runtime
            .project()
            .remote_results
            .sender(self.runtime.pane_wake_tx.clone(), Wake::Remote);
        let cooking = self.start_cooking();
        let RemoteConnect {
            name,
            alias,
            compression,
        } = op;
        let stopped = name.clone();
        spawn_worker(
            sender,
            move || {
                let _cooking = cooking;
                let ssh = Ssh {
                    compression,
                    ..Ssh::system(Ssh::this_users_control_dir())
                };
                let outcome = crate::remote::connect(
                    crate::remote::ssh::hosts(),
                    &ssh,
                    &name,
                    &alias,
                    &crate::remote::binaries::for_target,
                );
                RemoteLanded { name, outcome }
            },
            move |message| RemoteLanded {
                name: stopped,
                outcome: Err(Failure::Other(format!("the connect stopped: {message}"))),
            },
        );
    }

    /// Pre-recv drain: flash each landed connect, every open project's, in
    /// the project that asked. Whether any landed.
    pub(super) fn apply_remote_outcomes(&mut self) -> bool {
        let mut landed = Vec::new();
        for (origin, project) in self.runtime.every_project_mut() {
            let drained = project.remote_results.drain();
            landed.extend(drained.into_iter().map(|outcome| (origin, outcome)));
        }
        let any = !landed.is_empty();
        for (origin, landed) in landed {
            self.land_in(origin, |app| app.apply_remote_outcome(landed));
        }
        any
    }

    fn apply_remote_outcome(&mut self, RemoteLanded { name, outcome }: RemoteLanded) {
        self.runtime.project_mut().remote_connecting.remove(&name);
        match outcome {
            Ok(ready) => {
                let mut line = ready_line(&name, &ready);
                if crate::remote::ssh::hosts().spyc_follows(&name) {
                    line.push_str("; spyc's own program follows");
                }
                self.state.flash_info(line);
            }
            Err(failure) => self.state.flash_error(format!("remote {name}: {failure}")),
        }
    }

    /// End every remote host's connection, each by its own pid, and every `ssh` that
    /// is still being asked for an address.
    pub fn end_remote_hosts(&self) {
        crate::remote::ssh::hosts().end_all();
        crate::remote::address::end_all();
    }
}

/// The flash for a host readied.
pub(super) fn ready_line(name: &str, ready: &Ready) -> String {
    let put = if ready.pushed { "put in" } else { "already in" };
    format!(
        "remote {name}: ready, {}, this build {put} {}",
        ready.target, ready.entry
    )
}

/// `:remote connect`: the command's effect, its refusals, and the flash of
/// a landed connect.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote::Target;

    fn with_app(body: impl FnOnce(&mut App)) {
        let tmp = tempfile::tempdir().expect("a directory");
        crate::state::with_state_root(tmp.path(), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            app.state
                .active_project_mut()
                .config
                .remote
                .hosts
                .insert("build".into(), "buildbox".into());
            body(&mut app);
        });
    }

    fn flash(app: &App) -> String {
        app.state
            .flash
            .as_ref()
            .map_or_else(String::new, |f| f.text.clone())
    }

    /// The one connect `fx` starts, if that is all it does.
    fn connect_of(fx: &[Effect]) -> Option<&RemoteConnect> {
        match fx {
            [Effect::Remote(Work::Connect(op))] => Some(op),
            _ => None,
        }
    }

    fn connect_build() -> RemoteConnect {
        RemoteConnect {
            name: "build".into(),
            alias: "buildbox".into(),
            compression: true,
        }
    }

    /// `compression = false` for a host reaches its connection, by
    /// `:remote connect` and by a tab there; a reload changes the way a tab
    /// that waits for the host takes next, unless its alias changed too.
    #[test]
    fn a_host_with_compression_off_is_connected_without_asking_for_it() {
        with_app(|app| {
            let hosts = crate::remote::ssh::hosts();
            let name = "compression-off";
            let config = |on: bool, alias: &str| {
                let mut config = crate::config::Config::default();
                config.remote.hosts.insert(name.into(), alias.into());
                if !on {
                    config.remote.uncompressed.insert(name.into());
                }
                config
            };
            app.adopt_config(config(false, "box"));
            let connect = app.dispatch_command(&format!("remote connect {name}"));
            let asks = connect_of(&connect).map(|op| op.compression);
            assert_eq!(asks, Some(false), "a connect");
            assert!(app.knows_host(name, true));
            assert_eq!(hosts.way_compresses(name), Some(false), "a tab");
            app.adopt_config(config(true, "box"));
            assert_eq!(hosts.way_compresses(name), Some(true), "after a reload");
            app.adopt_config(config(false, "another"));
            assert_eq!(hosts.way_compresses(name), Some(true), "another alias");
        });
    }

    /// A host named in `[remote.hosts]` is connected through its alias, once
    /// at a time: a second `:remote connect` while one runs starts nothing.
    #[test]
    fn a_named_host_is_connected_once_at_a_time() {
        with_app(|app| {
            assert_eq!(
                connect_of(&app.dispatch_command("remote connect build")),
                Some(&connect_build())
            );
            assert!(
                flash(app).contains("connecting to buildbox"),
                "{}",
                flash(app)
            );
            assert!(app.dispatch_command("remote connect build").is_empty());
            assert!(flash(app).contains("already connecting"), "{}", flash(app));
        });
    }

    /// A name `[remote.hosts]` doesn't hold, or a command that isn't
    /// `connect <host>`, starts nothing and says why.
    #[test]
    fn an_unknown_host_or_a_bad_command_starts_nothing() {
        with_app(|app| {
            assert!(app.dispatch_command("remote connect nowhere").is_empty());
            assert!(
                flash(app).contains("no host named nowhere in [remote.hosts]"),
                "{}",
                flash(app)
            );
            for bad in [
                "remote",
                "remote connect",
                "remote connect build extra",
                "remote up build",
            ] {
                assert!(app.dispatch_command(bad).is_empty(), "{bad}");
                assert!(
                    flash(app).contains("usage: :remote connect"),
                    "{bad}: {}",
                    flash(app)
                );
            }
        });
    }

    /// A landed connect is flashed, ready or failed, and the host may be
    /// connected again.
    #[test]
    fn a_landed_connect_is_flashed_and_the_host_is_free_again() {
        with_app(|app| {
            app.dispatch_command("remote connect build");
            app.runtime.project().remote_results.land(RemoteLanded {
                name: "build".into(),
                outcome: Ok(Ready {
                    target: Target::LinuxX86_64,
                    runtime: "/run/user/1000/spyc".into(),
                    state: "/home/me/.local/state/spyc".into(),
                    entry: "/home/me/.local/state/spyc/jar-bin/3.0.0-0123456789ab".into(),
                    jar: "/home/me/.local/state/spyc/jar-bin/3.0.0-0123456789ab/spyc-jar".into(),
                    jar_sha256: "0123456789ab".repeat(5) + "0123",
                    spyc_sha256: "0123456789ab".repeat(5) + "0123",
                    home: "/home/me".into(),
                    here: "9e107d".into(),
                    sockets: "/run/user/1000/spyc/jars".into(),
                    pushed: true,
                }),
            });
            assert!(app.apply_remote_outcomes());
            let shown = flash(app);
            assert!(
                shown.starts_with("remote build: ready, linux-x86_64")
                    && shown
                        .contains("put in /home/me/.local/state/spyc/jar-bin/3.0.0-0123456789ab"),
                "{shown}"
            );
            assert_eq!(
                connect_of(&app.dispatch_command("remote connect build")),
                Some(&connect_build())
            );
            app.runtime.project().remote_results.land(RemoteLanded {
                name: "build".into(),
                outcome: Err(Failure::Lost {
                    step: "sending spyc's build",
                    said: String::new(),
                }),
            });
            assert!(app.apply_remote_outcomes());
            assert_eq!(
                flash(app),
                "remote build: the connection was lost while sending spyc's build"
            );
            assert!(!app.apply_remote_outcomes(), "nothing more landed");
        });
    }
}
