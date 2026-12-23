//! #2301, point 4: a tab's SSH-agent link (`pane::ssh_agent`) goes with the
//! tab. Closed, the tab's link is removed; at a spyc's start, a link a tab
//! that is gone left behind is removed, and a live tab's is kept, as is
//! one just given to a tab whose jar is still starting.

use super::jar_orphans::look;
use super::jar_start::{built_jar, jar_app, live_tab, short_dir, tabs};
use super::*;
use crate::pane::ssh_agent;
use std::path::{Path, PathBuf};

/// A spyc with jars in `dir`, whose tabs reach the agent at `agent` through
/// links in `dir/spyc/ssh-agents`: that directory.
fn linking_app(dir: &Path, agent: &Path) -> (App, PathBuf) {
    let mut app = jar_app(dir, built_jar(), crate::pane::jar::place::HOLD);
    let links = dir.join("spyc").join("ssh-agents");
    app.runtime.ssh.agent = Some(ssh_agent::checked(agent).unwrap());
    app.runtime.ssh.links = Some(links.clone());
    (app, links)
}

/// An agent's socket, listening, in a directory of this user's alone.
fn agent_in(dir: &tempfile::TempDir) -> (PathBuf, std::os::unix::net::UnixListener) {
    let agent = dir.path().join("a.sock");
    let listener = std::os::unix::net::UnixListener::bind(&agent).unwrap();
    (agent, listener)
}

fn private_tmp() -> tempfile::TempDir {
    use std::os::unix::fs::PermissionsExt;
    tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap()
}

/// Give `link` itself, not what it points at, the times of one made long ago.
fn made_long_ago(link: &Path) {
    let then = rustix::fs::Timespec {
        tv_sec: LONG_AGO.as_secs().try_into().unwrap(),
        tv_nsec: 0,
    };
    rustix::fs::utimensat(
        rustix::fs::CWD,
        link,
        &rustix::fs::Timestamps {
            last_access: then,
            last_modification: then,
        },
        rustix::fs::AtFlags::SYMLINK_NOFOLLOW,
    )
    .unwrap();
}

/// [`made_long_ago`]'s time, since the epoch.
const LONG_AGO: std::time::Duration = std::time::Duration::from_secs(1_000_000_000);

/// Whether `link` was made since [`made_long_ago`].
fn is_young(link: &Path) -> bool {
    let made = link.symlink_metadata().unwrap().modified().unwrap();
    made > std::time::SystemTime::UNIX_EPOCH + LONG_AGO
}

fn active_id(app: &mut App) -> String {
    tabs(app).active_info().id.clone()
}

/// A closed tab's program has ended, and nothing reaches the agent through
/// its link again: the link goes.
#[test]
fn a_closed_tabs_link_is_removed() {
    let dir = short_dir();
    let agents = private_tmp();
    let (agent, _l) = agent_in(&agents);
    crate::state::with_state_root(dir.path(), || {
        let (mut app, links) = linking_app(dir.path(), &agent);
        live_tab(&mut app, dir.path());
        let link = ssh_agent::tab_link(&links, &active_id(&mut app));
        assert!(
            link.symlink_metadata().is_ok(),
            "premise: the tab has a link"
        );
        app.close_active_tab_now();
        assert!(
            link.symlink_metadata().is_err(),
            "a closed tab's link is left behind"
        );
    });
}

/// #1865: a cleaner of the temporary directory the links are in, as macOS's
/// is, takes a link nothing has used for days, its tab's program running on.
/// An attach makes it again, whether the terminal names the agent spyc has
/// already or none.
#[test]
fn a_removed_link_is_made_again_on_an_attach() {
    let dir = short_dir();
    let agents = private_tmp();
    let (agent, _l) = agent_in(&agents);
    crate::state::with_state_root(dir.path(), || {
        let (mut app, links) = linking_app(dir.path(), &agent);
        live_tab(&mut app, dir.path());
        app.runtime.own_jar = Some(crate::pane::jar::session::OwnJar::named(
            "ANISE",
            dir.path().join("ANISE.sock"),
        ));
        let real = ssh_agent::checked(&agent).unwrap();
        let link = ssh_agent::tab_link(&links, &active_id(&mut app));
        // As `spyc attach` does before it attaches.
        let session = ssh_agent::session_link(&links, "ANISE");
        ssh_agent::point(&session, &real).unwrap();
        std::fs::remove_file(&link).unwrap();
        app.follow_attached_agent();
        assert_eq!(
            ssh_agent::pointed_at(&link).as_ref(),
            Some(&real),
            "a running tab's link stays gone after an attach with the same agent"
        );
        // From a terminal with no agent, and the session's link cleaned too.
        std::fs::remove_file(&session).unwrap();
        std::fs::remove_file(&link).unwrap();
        app.follow_attached_agent();
        assert_eq!(
            ssh_agent::pointed_at(&link).as_ref(),
            Some(&real),
            "a running tab's link stays gone after an attach with no agent"
        );
        app.close_active_tab_now();
    });
}

/// #1865: with no attach for days, a running tab's link is made again every
/// twelve hours, so no cleaner finds it unused: by the wall clock too, as a
/// Mac asleep stops the other. Its wake is armed only while there is an agent
/// and a running tab, and draws nothing; a tab whose program has ended gets
/// no link.
#[test]
fn a_live_tabs_link_is_freshened() {
    use crate::app::ssh_links::FRESHEN;
    let dir = short_dir();
    let agents = private_tmp();
    let (agent, _l) = agent_in(&agents);
    crate::state::with_state_root(dir.path(), || {
        let (mut app, links) = linking_app(dir.path(), &agent);
        let real = ssh_agent::checked(&agent).unwrap();
        let mut ctx = RunCtx::for_test();
        let (start, wall) = (ctx.last_refresh, std::time::SystemTime::now());
        let hour = FRESHEN / 12;
        app.settle_ssh_links(start, wall, &mut ctx);
        assert_eq!(ctx.scheduler.next(), None, "a wake armed with no tab");

        live_tab(&mut app, dir.path());
        let link = ssh_agent::tab_link(&links, &active_id(&mut app));
        app.settle_ssh_links(start, wall, &mut ctx);
        assert_eq!(ctx.scheduler.next(), Some(start + FRESHEN));
        made_long_ago(&link);
        app.settle_ssh_links(start + hour * 11, wall + hour * 11, &mut ctx);
        assert!(!is_young(&link), "made again before its time");
        assert_eq!(ctx.scheduler.next(), Some(start + FRESHEN));

        let due = start + FRESHEN;
        app.settle_ssh_links(due, wall + FRESHEN, &mut ctx);
        assert!(is_young(&link), "a running tab's link is left to age");
        assert_eq!(ssh_agent::pointed_at(&link).as_ref(), Some(&real));
        assert_eq!(ctx.scheduler.next(), Some(due + FRESHEN));

        // Asleep for two days, which `Instant` on macOS doesn't count, and
        // the link gone meanwhile.
        std::fs::remove_file(&link).unwrap();
        let (woke, wall) = (due + hour, wall + FRESHEN * 5);
        app.settle_ssh_links(woke, wall, &mut ctx);
        assert_eq!(ssh_agent::pointed_at(&link).as_ref(), Some(&real));
        assert_eq!(ctx.scheduler.next(), Some(woke + FRESHEN));
        assert!(!ctx.draw.is_dirty(), "it draws");

        super::jar_start::end(&mut app);
        super::jar_start::eventually("the tab's program has ended", || {
            app.drain_pane_output();
            tabs(&mut app).active().is_closed()
        });
        std::fs::remove_file(&link).unwrap();
        app.settle_ssh_links(woke + FRESHEN, wall + FRESHEN, &mut ctx);
        assert_eq!(ctx.scheduler.next(), None, "a wake armed for an ended tab");
        assert!(
            link.symlink_metadata().is_err(),
            "an ended tab is given a link"
        );
    });
}

/// With no agent there is no link to keep, so nothing is armed.
#[test]
fn no_agent_arms_no_wake_for_the_links() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        app.runtime.ssh.links = Some(dir.path().join("spyc").join("ssh-agents"));
        live_tab(&mut app, dir.path());
        let mut ctx = RunCtx::for_test();
        app.settle_ssh_links(ctx.last_refresh, std::time::SystemTime::now(), &mut ctx);
        assert_eq!(ctx.scheduler.next(), None);
        app.close_active_tab_now();
    });
}

/// A link whose tab's jar is gone, left by a spyc that crashed or quit, is
/// removed once a spyc's start settles; a live tab's link and a session's
/// link (`spyc attach`'s) are kept.
#[test]
fn a_link_left_by_a_gone_tab_is_removed_at_start() {
    let dir = short_dir();
    let agents = private_tmp();
    let (agent, _l) = agent_in(&agents);
    crate::state::with_state_root(dir.path(), || {
        let (mut app, links) = linking_app(dir.path(), &agent);
        let real = ssh_agent::checked(&agent).unwrap();
        let gone = ssh_agent::tab_link(&links, "0193d6a8-7c2e-7b4a-9f10-2e5c4a1b9d07");
        ssh_agent::point(&gone, &real).unwrap();
        let session = ssh_agent::session_link(&links, "WORK");
        ssh_agent::point(&session, &real).unwrap();
        // Made long before this start, as a crashed spyc's link was.
        for made in [&gone, &session] {
            made_long_ago(made);
        }
        live_tab(&mut app, dir.path());
        let live = ssh_agent::tab_link(&links, &active_id(&mut app));
        look(&mut app);
        assert!(
            gone.symlink_metadata().is_err(),
            "a gone tab's link is left at start"
        );
        assert!(live.symlink_metadata().is_ok(), "a live tab's link removed");
        assert!(
            session.symlink_metadata().is_ok(),
            "a session's link removed"
        );
        app.close_active_tab_now();
    });
}

/// A restarted or restored tab keeps its id and its agent, so its link
/// names that agent already, and may be old. Given to the tab again, while
/// its jar is still starting, the link is young: another spyc's start,
/// sweeping then, leaves it for the program it was just given to (#2301,
/// the refuter's F1 and F2).
#[test]
fn a_link_given_again_to_a_starting_tab_outlives_another_spycs_sweep() {
    let dir = short_dir();
    let agents = private_tmp();
    let (agent, _l) = agent_in(&agents);
    crate::state::with_state_root(dir.path(), || {
        let (mut starting, links) = linking_app(dir.path(), &agent);
        let id = "0193d6a8-7c2e-7b4a-9f10-2e5c4a1b9d07";
        let link = ssh_agent::tab_link(&links, id);
        ssh_agent::point(&link, &ssh_agent::checked(&agent).unwrap()).unwrap();
        // Made by the tab's last run, long before this start.
        made_long_ago(&link);
        assert_eq!(
            starting.tab_ssh_agent(id),
            Some(link.clone()),
            "premise: the tab is given its link"
        );
        let place = starting.runtime.jar_place.as_ref().unwrap();
        let jar = place
            .sockets()
            .join(format!("{}.sock", crate::pane::jar::place::short_name(id)));
        assert!(
            jar.symlink_metadata().is_err(),
            "premise: the tab's jar hasn't started"
        );
        let (mut other, _) = linking_app(dir.path(), &agent);
        look(&mut other);
        assert!(
            link.symlink_metadata().is_ok(),
            "a link just given to a starting tab is swept"
        );
    });
}

/// #2329: a tab's jar can take longer to start than a sweep waits, as one a
/// loaded Mac scans first does, and another spyc starting then removes the
/// link as a gone tab's. It is made again as the start lands.
#[test]
fn a_link_is_made_young_again_when_its_tabs_start_lands() {
    use super::jar_start::{eventually, gated_jar, land};
    let dir = short_dir();
    let agents = private_tmp();
    let (agent, _l) = agent_in(&agents);
    crate::state::with_state_root(dir.path(), || {
        let (mut app, links) = linking_app(dir.path(), &agent);
        app.runtime.jar_place.as_mut().unwrap().binary = gated_jar(dir.path());
        assert!(app.open_pane_tab_in("cat", dir.path()));
        eventually("the jar began", || dir.path().join("began").exists());
        let link = ssh_agent::tab_link(&links, &active_id(&mut app));
        made_long_ago(&link);
        let (mut other, _) = linking_app(dir.path(), &agent);
        look(&mut other);
        assert!(
            link.symlink_metadata().is_err(),
            "premise: the sweep takes a link its tab's start has outlasted"
        );
        std::fs::write(dir.path().join("go"), "").unwrap();
        land(&mut app);
        assert_eq!(
            ssh_agent::pointed_at(&link),
            Some(ssh_agent::checked(&agent).unwrap()),
            "the tab started, and its link is still gone"
        );
        app.close_active_tab_now();
    });
}
