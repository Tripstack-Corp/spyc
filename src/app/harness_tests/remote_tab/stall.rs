//! A link to the host that stands still for longer than a jar waits for a silent
//! owner, its ssh connection living on: each jar there lets spyc go, and spyc
//! takes its tab back by itself (#2182).

use spyc_jar::client::{Client, Outbox, Receiver};
use spyc_jar::proto::Role;

use super::*;

/// The jar of the active tab, on this machine as its host is.
pub(super) fn far_socket(app: &mut App) -> PathBuf {
    let far = tabs(app).active_info().far.as_ref().expect("a remote tab");
    far.jar().socket.into()
}

pub(super) fn jar_says(socket: &std::path::Path, key: &str) -> Option<String> {
    let fields = spyc_jar::client::describe(socket).ok()?;
    let said = fields.into_iter().find(|(k, _)| k == key);
    said.map(|(_, value)| value)
}

/// Wait until the active tab's jar has let spyc go for its silence.
pub(super) fn let_go(app: &mut App) -> PathBuf {
    let socket = far_socket(app);
    eventually("the jar to let its silent owner go", || {
        jar_says(&socket, spyc_jar::state::OWNER_LEFT).as_deref() == Some("silent")
    });
    socket
}

/// A terminal takes the active tab's program from the jar at `socket`, as
/// `spyc attach` does: what it reads, and what it sends by.
pub(super) fn taken_by_a_terminal(app: &mut App, socket: &std::path::Path) -> (Receiver, Outbox) {
    let far = tabs(app).active_info().far.clone().expect("a remote tab");
    let wait = Duration::from_secs(20);
    let (client, _) = Client::connect(socket, Role::Owner, wait, &far.token()).unwrap();
    client.split_queued(Duration::from_secs(1), wait).unwrap()
}

/// What the loop does each time round.
pub(super) fn turn(app: &mut App) {
    app.drain_pane_output();
    app.retake_lapsed_tabs();
    app.apply_pane_starts();
}

/// A tab whose program keeps what is typed: its pid, and where it keeps it. The loop
/// goes round meanwhile, so a tab whose connection ends is taken back.
pub(super) fn keeping_in_the_loop(scene: &Scene, app: &mut App) -> (i32, PathBuf) {
    let typed = opens_a_keeper(scene, app);
    let mut patience = crate::patience::Patience::new("the program to have what was typed");
    while lines_in(&typed) != ["before"] {
        turn(app);
        patience.tick(|| {
            let (flash, shows) = (app.flash_text().map(str::to_string), shown(app));
            let tab = tabs(app).active();
            format!(
                "it has {:?}; connected {}, starting {}, {} bytes held, spyc says {flash:?}, the \
                 tab {shows:?}",
                lines_in(&typed),
                tab.jarred() && !tab.is_closed(),
                tab.starting(),
                tab.held_bytes()
            )
        });
        std::thread::sleep(Duration::from_millis(20));
    }
    (scene.start(1), typed)
}

/// [`keeping_in_the_loop`], with the loop at rest until the program has it.
pub(super) fn keeping(scene: &Scene, app: &mut App) -> (i32, PathBuf) {
    let typed = opens_a_keeper(scene, app);
    eventually("the program to have what was typed", || {
        lines_in(&typed) == ["before"]
    });
    (scene.start(1), typed)
}

/// A tab whose program keeps what is typed, "before" typed into it: where it keeps it.
fn opens_a_keeper(scene: &Scene, app: &mut App) -> PathBuf {
    let typed = scene.dir.path().join("typed");
    let noting = scene.noting();
    let program = noting.replace("exec cat", &format!("exec tee {}", typed.display()));
    app.dispatch_command(&format!("tab @{} {program}", scene.name));
    land(app);
    type_into(app, b"before\r");
    typed
}

pub(super) fn lines_in(file: &std::path::Path) -> Vec<String> {
    let text = std::fs::read_to_string(file).unwrap_or_default();
    text.lines().map(str::to_string).collect()
}

/// The tab is back with its program, by itself: what was typed on the way is
/// said to be lost or arrives, and what waited behind it arrives once.
#[test]
fn a_tab_whose_link_stood_still_is_taken_back() {
    let Some(mut scene) = Scene::new("rt-stall") else {
        return;
    };
    scene.keepalive = 60;
    scene.run(|scene| {
        let mut app = scene.app();
        let (pid, typed) = keeping_in_the_loop(scene, &mut app);
        let link = scene.ssh.stall_link();
        type_into(&mut app, b"on its way\r");
        let_go(&mut app);
        type_into(&mut app, b"waiting\r");
        drop(link);
        eventually("the tab to be back with its program", || {
            turn(&mut app);
            tabs(&mut app).active().jarred() && lines_in(&typed).iter().any(|l| l == "waiting")
        });
        type_into(&mut app, b"after\r");
        // The terminal shows it before the program has it.
        eventually("the program to have the last line", || {
            turn(&mut app);
            lines_in(&typed).iter().any(|l| l == "after")
        });
        let mut lines = lines_in(&typed);
        if lines.get(1).is_some_and(|l| l == "on its way") {
            lines.remove(1);
        } else {
            let said = app.flash_text().unwrap_or_default();
            assert!(
                said.contains("may not have reached the program"),
                "a lost line went unsaid: {said:?}, {lines:?}"
            );
        }
        assert_eq!(lines, ["before", "waiting", "after"]);
        assert_eq!(scene.start(1), pid, "another copy was started");
        assert!(alive(pid));
        scene.close(&mut app);
    });
}

/// What spyc's ssh listens on here tidied away, as macOS does in `$TMPDIR`
/// after three days: it is made again for the tab's next take-back.
#[test]
fn a_forward_whose_socket_was_tidied_away_is_made_again() {
    let Some(scene) = Scene::new("rt-tidied") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let pid = scene.tab(&mut app);
        let far = tabs(&mut app).active_info().far.clone();
        std::fs::remove_file(far.expect("a remote tab").listens()).expect("its socket here");
        let (manifest, _) = saved(&mut app);
        tabs(&mut app).active().host.sever_jar();
        std::mem::forget(app);
        let mut app = scene.app();
        app.restore_session(&manifest);
        lands_jarred(&mut app);
        assert_eq!(scene.start(1), pid);
        scene.close(&mut app);
    });
}

/// A terminal that took the program while the link stood still keeps it: the
/// tab says so, and is let go.
#[test]
fn a_program_taken_while_the_link_stood_still_is_left_to_its_owner() {
    let Some(mut scene) = Scene::new("rt-stall-taken") else {
        return;
    };
    scene.keepalive = 60;
    scene.run(|scene| {
        let mut app = scene.app();
        let (pid, typed) = keeping_in_the_loop(scene, &mut app);
        let link = scene.ssh.stall_link();
        let socket = let_go(&mut app);
        let (_reads, other) = taken_by_a_terminal(&mut app, &socket);
        drop(link);
        eventually("the tab to say that another has its program", || {
            turn(&mut app);
            shown(&mut app).contains("program on rt-stall-taken is open in another terminal")
        });
        assert!(!tabs(&mut app).active().jarred());
        let asks = app.unseen_everywhere().unwrap_or_default();
        assert!(!asks.contains("unavailable"), "its host answers: {asks}");
        let input = b"theirs\r".to_vec();
        other
            .send(&spyc_jar::proto::Msg::Input { bytes: input })
            .unwrap();
        eventually("the other's typing to arrive", || {
            lines_in(&typed) == ["before", "theirs"]
        });
        assert_eq!(scene.start(1), pid, "another copy was started");
        app.close_active_tab_now();
        app.see_closes_out("test");
        assert!(alive(pid), "the tab's close ended a program that isn't its");
        let kill = spyc_jar::proto::JarSignal::Kill as i32;
        let _ = other.send(&spyc_jar::proto::Msg::Signal { signal: kill });
        scene.all_ended();
    });
}
