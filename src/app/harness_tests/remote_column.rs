//! A file column on a remote host through the App (#2182, ruling 67), on a
//! real OpenSSH host (`tests/common/ssh_host.rs`) whose far spyc is this
//! build: `:cd host:dir` lists the far directory there, `p` puts the
//! inventory into it and never over a file already there, and a listing
//! after the host's master has ended connects again, as a remote tab does.
//! It skips, saying why, where OpenSSH can't run; on CI's Linux jobs it
//! fails instead.

use std::path::PathBuf;
use std::sync::Arc;

use super::jar_start::{built_jar, end, eventually, jar_app, short_dir};
use super::*;
use crate::app::inventory_ops::{InventoryOp, YankSource, run_inventory_op};
use crate::app::state::remote_dir::local_path;
use crate::fork_lock::Fork as _;
use crate::pane::jar::remote::ssh_tests::ssh_host::SshHost;
use crate::remote::{Alive, Failure, Sources, Ssh, Target, Via};

/// The host's name, as `[remote.hosts]` gives it; spyc's registry of hosts
/// is the process's, so no other test names it.
const HOST: &str = "far-column";

/// This build's binaries, for this machine's own target only.
fn this_build(target: Target) -> Result<Sources, Failure> {
    let own = Target::own().expect("premise: the tests run on a target spyc ships for");
    if target != own {
        return Err(Failure::NotCarried {
            target,
            looked: PathBuf::from("/nowhere"),
        });
    }
    let jar = built_jar();
    let out = std::process::Command::new(&jar)
        .arg("build-info")
        .fork_output()
        .expect("the test's spyc-jar says its build");
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let mut lines = text.lines().map(str::to_string);
    Ok(Sources {
        spyc: jar.with_file_name("spyc"),
        build: (
            lines.next().unwrap_or_default(),
            lines.next().unwrap_or_default(),
        ),
        jar,
    })
}

/// Land the far listings until column `a` shows `want`.
fn shows(app: &mut App, want: &std::path::Path) {
    eventually("the far listing to land", || {
        app.apply_remote_files();
        app.state.cur().listing.dir == want
    });
}

/// Run `effects` past the remote screen, which takes them all.
fn screened(app: &mut App, effects: Vec<Effect>) {
    for effect in effects {
        assert!(
            app.screen_remote_effect(effect).is_none(),
            "an effect went to this machine"
        );
    }
}

#[test]
fn a_column_browses_a_far_directory_puts_into_it_and_lists_it_again_after_a_lost_master() {
    let Some(ssh) = SshHost::start() else {
        return;
    };
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let client = ssh.client();
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        app.state
            .active_project_mut()
            .config
            .remote
            .hosts
            .insert(HOST.into(), client.host.to_string());
        app.runtime.project_mut().remote_via = Some(Via {
            ssh: Ssh {
                program: client.program,
                args: client.args,
                env: client.env,
                control_dir: dir.path().join("ctl"),
                alive: Alive {
                    interval_secs: 1,
                    count: 2,
                },
            },
            sources: Arc::new(this_build),
        });

        // The far side is this machine: a directory the test made.
        let far = dir.path().join("far");
        std::fs::create_dir_all(far.join("src")).unwrap();
        std::fs::write(far.join("notes.txt"), b"far notes\n").unwrap();
        let far = std::fs::canonicalize(&far).unwrap();
        let far_str = far.to_str().expect("a plain path").to_string();
        let want = local_path(HOST, &far_str).unwrap();

        // Not connected yet: the listing connects the host first.
        let effects = app.dispatch_command(&format!("cd {HOST}:{far_str}"));
        screened(&mut app, effects);
        shows(&mut app, &want);
        let rows: Vec<String> = app.state.cur().rows.iter().map(|r| r.display.clone()).collect();
        assert!(rows.contains(&"src/".to_string()), "{rows:?}\n{}", ssh.said());
        assert!(rows.contains(&"notes.txt".to_string()), "{rows:?}");
        assert_eq!(app.shown_column_dir(), format!("{HOST}:{far_str}"));

        // `p`: a local file in the inventory is written into the far
        // directory, and leaves the inventory.
        let local = dir.path().join("here.txt");
        std::fs::write(&local, b"from here\n").unwrap();
        app.file_inventory_outcome(run_inventory_op(InventoryOp::Yank {
            sources: vec![YankSource::plain(local.clone())],
        }));
        let effects = app.apply(&crate::keymap::Action::Drop).unwrap();
        screened(&mut app, effects);
        eventually("the put to land", || app.apply_inventory_outcomes());
        assert_eq!(
            std::fs::read(far.join("here.txt")).unwrap(),
            b"from here\n",
            "{:?}",
            app.flash_text()
        );
        assert!(app.state.inventory.is_empty());

        // Again, over the file now there: refused, the far file kept.
        std::fs::write(&local, b"second\n").unwrap();
        app.file_inventory_outcome(run_inventory_op(InventoryOp::Yank {
            sources: vec![YankSource::plain(local)],
        }));
        let effects = app.apply(&crate::keymap::Action::Drop).unwrap();
        screened(&mut app, effects);
        eventually("the refused put to land", || app.apply_inventory_outcomes());
        assert_eq!(std::fs::read(far.join("here.txt")).unwrap(), b"from here\n");
        assert_eq!(app.state.inventory.len(), 1);
        let flash = app.flash_text().unwrap_or_default().to_string();
        assert!(flash.contains("already exists"), "{flash}");

        // The master ends: the next listing connects the host again.
        let first = crate::remote::ssh::hosts()
            .current(HOST)
            .expect("the host's master runs");
        first.end();
        std::fs::write(far.join("later.txt"), b"").unwrap();
        assert!(app.apply(&crate::keymap::Action::Redraw).is_ok());
        eventually("the listing after the lost master", || {
            app.apply_remote_files();
            app.state
                .cur()
                .rows
                .iter()
                .any(|r| r.display == "later.txt")
        });
        let again = crate::remote::ssh::hosts().current(HOST);
        assert!(
            again.is_some_and(|m| !Arc::ptr_eq(&m, &first)),
            "listed without a new master"
        );
        end(&mut app);
        if let Some(master) = crate::remote::ssh::hosts().current(HOST) {
            master.end();
        }
    });
}
