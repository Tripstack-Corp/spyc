//! `:remote connect <name>`: connect to a host spyc knows (`app::remote_hosts`)
//! and ready it for remote tabs (#2182): spyc's one ssh connection to it,
//! the bootstrap and, when its store lacks this build, the push
//! (`crate::remote`). All of it runs on a worker: the command returns
//! `Effect::Remote`, the executor starts the worker, and its outcome
//! lands on the asking project's `remote_results` with a `Wake::Remote`;
//! [`App::apply_remote_outcomes`], in the loop's drain phase, drains every
//! project's and flashes each in the project that asked, which
//! `:events` keeps. A host a project is connecting already is asked once.
//! The user may give a connect up ([`App::gives_up_connects`]), as its project's
//! close does: its worker then ends what it waits for, and what it lands is ignored,
//! as the host may be connecting anew by then.
//! The masters are the process's (`crate::remote::ssh::hosts`) and end with
//! spyc ([`App::end_remote_hosts`]).

use std::sync::{Arc, Weak};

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

/// What a connect's worker lands: the host's name, which of its connects this was
/// (`ProjectRuntime::remote_connecting`) and how it went.
#[derive(Debug)]
pub struct RemoteLanded {
    pub name: String,
    pub asked: Weak<()>,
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
        let connecting = &mut self.runtime.project_mut().remote_connecting;
        if connecting.contains_key(name) {
            self.state
                .flash_info(format!("remote {name}: already connecting"));
            return Vec::new();
        }
        connecting.insert(name.to_string(), Arc::new(()));
        self.state.flash_info(format!(
            "remote {name}: connecting to {alias} (Esc gives up)"
        ));
        vec![Effect::Remote(Work::Connect(RemoteConnect {
            name: name.to_string(),
            alias,
            compression,
        }))]
    }

    /// Give up this project's connects under way, or the one of the host `only`. A
    /// login that another project or a tab waits for too goes on for them. Whether
    /// there was any.
    pub(super) fn gives_up_connects(&mut self, only: Option<&str>) -> bool {
        let connecting = &mut self.runtime.project_mut().remote_connecting;
        let given_up = connecting.extract_if(|name, _| only.is_none_or(|only| only == name));
        let mut names: Vec<String> = given_up.map(|(name, _)| name).collect();
        names.sort();
        if names.is_empty() {
            return false;
        }
        let names = names.join(", ");
        self.state
            .flash_info(format!("remote: cancelled connecting to {names}"));
        true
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
        let connecting = &self.runtime.project().remote_connecting;
        let asked = connecting.get(&name).map(Arc::downgrade);
        let asked = asked.unwrap_or_default();
        let stopped = (name.clone(), Weak::clone(&asked));
        spawn_worker(
            sender,
            move || {
                let _cooking = cooking;
                let wanted = Weak::clone(&asked);
                let _asking =
                    spyc_jar::client::rest::while_wanted(move || wanted.strong_count() > 0);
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
                RemoteLanded {
                    name,
                    asked,
                    outcome,
                }
            },
            move |message| RemoteLanded {
                name: stopped.0,
                asked: stopped.1,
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

    fn apply_remote_outcome(&mut self, landed: RemoteLanded) {
        let RemoteLanded {
            name,
            asked,
            outcome,
        } = landed;
        let connecting = &mut self.runtime.project_mut().remote_connecting;
        let under_way = connecting.get(&name);
        if !under_way.is_some_and(|this| asked.ptr_eq(&Arc::downgrade(this))) {
            return;
        }
        connecting.remove(&name);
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
    /// is still being asked something by itself.
    pub fn end_remote_hosts(&self) {
        crate::remote::ssh::hosts().end_all();
        crate::remote::alone::end_all();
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
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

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

    /// What tells the connect of `build` under way from its next.
    fn asked(app: &App) -> Weak<()> {
        Arc::downgrade(&app.runtime.project().remote_connecting["build"])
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

    /// `Esc` in the list gives up each connect of this project's under way, and the
    /// host can be connected at once. What the first then comes to is neither said
    /// nor taken for the second's.
    #[test]
    fn esc_gives_a_connect_up_and_its_late_end_is_not_the_next_ones() {
        with_app(|app| {
            let esc = || KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
            app.dispatch_command("remote connect build");
            let asked = asked(app);
            app.handle_key(KeyEvent::new(KeyCode::Char('5'), KeyModifiers::NONE))
                .expect("a count");
            app.handle_key(esc()).expect("Esc");
            assert!(app.runtime.connects_to("build"), "it was the count's");
            app.handle_key(esc()).expect("Esc");
            assert_eq!(flash(app), "remote: cancelled connecting to build");
            assert_eq!(asked.strong_count(), 0, "its worker goes on");
            app.dispatch_command("remote connect build");
            app.runtime.project().remote_results.land(RemoteLanded {
                name: "build".into(),
                outcome: Err(Failure::Other("the first".into())),
                asked,
            });
            app.apply_remote_outcomes();
            assert!(!flash(app).contains("the first"), "{}", flash(app));
            assert!(app.runtime.connects_to("build"), "the second was dropped");
            app.handle_key(esc()).expect("Esc");
            assert!(!app.runtime.connects_to("build"));
            app.state.flash = None;
            app.handle_key(esc()).expect("Esc");
            assert_eq!(flash(app), "", "nothing was left to give up");
        });
    }

    /// `Esc` in `Space h` gives up the connect of the host it is on, and the list
    /// stays; with none under way it closes the list.
    #[test]
    fn esc_in_the_picker_gives_up_its_hosts_connect() {
        with_app(|app| {
            let esc = || KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
            app.dispatch_command("remote connect build");
            app.open_remote_hosts();
            app.handle_key(esc()).expect("Esc");
            assert!(!app.runtime.connects_to("build"));
            assert!(app.view.project().pager.is_some(), "the list closed");
            app.handle_key(esc()).expect("Esc");
            assert!(app.view.project().pager.is_none(), "the list stayed");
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
                asked: asked(app),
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
                asked: asked(app),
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
