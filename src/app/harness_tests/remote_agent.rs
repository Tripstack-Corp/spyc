//! A remote agent tab's paste and `^a g` (#2182, slice 6), through the App's
//! routes, with the far side a test's own `sh` (`far_files::here`)
//! registered as the tab's host.

use std::path::Path;
use std::sync::Arc;

use super::*;
use crate::app::image_ops::{self, ClipboardCaptureOp, ImageOutcome};
use crate::app::{PaneInput, PaneTarget};
use crate::fork_lock::Fork as _;
use crate::pane::jar::remote::RemoteJar;
use crate::pane::jar::remote::far_files::{self, here::Here};

const PNG_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

/// A Claude tab whose program, the tab says, runs on `host`.
fn remote_claude(app: &mut App, cwd: &Path, host: &str) -> String {
    let command = fake_agent(cwd, "claude").display().to_string();
    assert!(app.open_pane_tab_in_home(&command, cwd, Some(&cwd.join("home"))));
    agent_argv(cwd, "claude");
    let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
    tabs.active_entry_mut().pane.host.set_remote_jar(RemoteJar {
        host: host.into(),
        socket: "/far/sockets/0123456789abcdef.sock".into(),
        instance: "i-1".into(),
    });
    app.state.active_project_mut().focus = state::Focus::Pane;
    tabs.active_info().id.clone()
}

fn png() -> Vec<u8> {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD
        .decode(PNG_B64)
        .unwrap()
}

#[test]
fn a_remote_agents_paste_key_is_not_forwarded_and_its_image_is_sent_to_its_host() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let cwd = tmp.path().canonicalize().unwrap();
        let mut app = App::test_app(cwd.clone());
        let tab = remote_claude(&mut app, &cwd, "buildbox-key");
        app.state
            .active_project_mut()
            .config
            .pane
            .preview_pasted_images = false;
        let paste = KeyEvent::new(KeyCode::Char('v'), KeyModifiers::CONTROL);
        let effects = app.handle_key(paste).unwrap();
        assert_eq!(effects.pane_key(), None, "the far agent got its paste key");
        let [Effect::CaptureClipboardImage(op)] = effects.as_slice() else {
            panic!("{effects:?}");
        };
        assert_eq!(op.tab_id, tab);
        assert_eq!(op.far.as_deref(), Some("buildbox-key"));
        let effects = app.handle_key(key('v')).unwrap();
        assert_eq!(effects.pane_key(), Some(key('v')));
        assert!(effects.clipboard_capture_tab().is_none());
    });
}

#[test]
fn a_pasted_image_is_pushed_into_its_hosts_xfer_directory() {
    let tmp = tempfile::tempdir().unwrap();
    let far = Here::at(&tmp.path().join("far-home"));
    let home = far.home.clone();
    far_files::set_connected("buildbox-push", Arc::new(far));
    let op = ClipboardCaptureOp {
        tab_id: "4d5e6f70-0000-4000-8000-000000000001".into(),
        epoch: 3,
        far: Some("buildbox-push".into()),
    };
    let outcome = crate::app::remote_agent::far_paste(op, Ok(Some((png(), (1, 1)))));
    let ImageOutcome::PushedFar {
        tab_id,
        epoch,
        host,
        path,
        ..
    } = outcome
    else {
        panic!("not a push");
    };
    assert_eq!(
        (tab_id.as_str(), epoch, host.as_str()),
        ("4d5e6f70-0000-4000-8000-000000000001", 3, "buildbox-push")
    );
    let xfer = home.join(".cache/spyc/xfer/4d5e6f70-0000-4000-8000-000000000001");
    assert_eq!(Path::new(&path).parent(), Some(xfer.as_path()));
    assert_eq!(Path::new(&path).extension(), Some("png".as_ref()), "{path}");
    assert_eq!(std::fs::read(&path).unwrap(), png());
}

#[test]
fn a_remote_paste_with_no_image_or_no_connection_says_so_and_pushes_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let far = Here::at(&tmp.path().join("far-home"));
    let home = far.home.clone();
    far_files::set_connected("buildbox-empty", Arc::new(far));
    let op = |host: &str| ClipboardCaptureOp {
        tab_id: "t-1".into(),
        epoch: 0,
        far: Some(host.into()),
    };
    let said = |outcome| match outcome {
        ImageOutcome::Failed(why) => why,
        _ => panic!("not a failure"),
    };
    let empty = said(crate::app::remote_agent::far_paste(
        op("buildbox-empty"),
        Ok(None),
    ));
    assert!(
        empty.contains("buildbox-empty") && empty.contains("no image"),
        "{empty}"
    );
    let gone = said(crate::app::remote_agent::far_paste(
        op("buildbox-never-connected"),
        Ok(Some((png(), (1, 1)))),
    ));
    assert!(
        gone.contains("buildbox-never-connected") && gone.contains("no connection"),
        "{gone}"
    );
    assert!(!home.join(".cache").exists(), "something was pushed");
}

/// The bytes of the one paste `effects` sends to the active tab.
fn pasted(effects: &[Effect]) -> Option<(&[u8], &str)> {
    match effects {
        [
            Effect::SendToPane {
                target: PaneTarget::Active,
                input: PaneInput::Paste { bytes, text },
                ..
            },
        ] => Some((bytes, text)),
        _ => None,
    }
}

#[test]
fn a_pushed_image_types_its_far_path_into_its_tab_and_joins_its_unsent_images() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let cwd = tmp.path().canonicalize().unwrap();
        let mut app = App::test_app(cwd.clone());
        let tab = remote_claude(&mut app, &cwd, "buildbox-land");
        let path = "/home/far/.cache/spyc/xfer/t/paste-1.png";
        app.file_image_outcome(ImageOutcome::PushedFar {
            tab_id: tab.clone(),
            epoch: 0,
            encoded: png(),
            dims: (1, 1),
            host: "buildbox-land".into(),
            path: path.into(),
        });
        let (_, effects) = app.apply_image_outcomes();
        let bracketed = app
            .runtime
            .project()
            .pane_tabs
            .as_ref()
            .unwrap()
            .active()
            .bracketed_paste_enabled();
        let (bytes, text) = pasted(&effects).unwrap_or_else(|| panic!("{effects:?}"));
        assert_eq!(bytes, far_files::typed_path(path, bracketed).unwrap());
        assert_eq!(text, path);
        assert_eq!(
            app.state
                .active_project()
                .pane
                .pending_images
                .get(&tab)
                .map_or(0, Vec::len),
            1,
            "the image isn't with the unsent ones"
        );
    });
}

#[test]
fn a_pushed_image_for_a_tab_left_meanwhile_is_not_typed_anywhere() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let cwd = tmp.path().canonicalize().unwrap();
        let mut app = App::test_app(cwd.clone());
        let _ = remote_claude(&mut app, &cwd, "buildbox-left");
        app.file_image_outcome(ImageOutcome::PushedFar {
            tab_id: "a-tab-that-isnt-in-view".into(),
            epoch: 0,
            encoded: png(),
            dims: (1, 1),
            host: "buildbox-left".into(),
            path: "/home/far/x.png".into(),
        });
        let (_, effects) = app.apply_image_outcomes();
        assert!(effects.typed_input().is_none(), "{effects:?}");
        assert!(
            app.state
                .flash
                .as_ref()
                .map(|f| f.text.clone())
                .is_some_and(|f| f.contains("/home/far/x.png") && f.contains("not typed")),
            "{:?}",
            app.state.flash.as_ref().map(|f| f.text.clone())
        );
    });
}

#[test]
fn the_gallery_of_a_remote_agent_reads_its_transcript_on_its_host() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let cwd = tmp.path().canonicalize().unwrap();
        let far = Here::at(&tmp.path().join("far-home"));
        let project = far
            .home
            .join(".claude/projects")
            .join(crate::state::sessions::project_slug(&cwd));
        std::fs::create_dir_all(&project).unwrap();
        let line = serde_json::json!({
            "type": "user",
            "timestamp": "2026-12-19T10:00:00Z",
            "message": {"content": [
                {"type": "text", "text": "far side"},
                {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": PNG_B64}},
            ]},
        });
        std::fs::write(project.join("s-1.jsonl"), format!("{line}\n")).unwrap();
        far_files::set_connected("buildbox-gallery", Arc::new(far));
        let mut app = App::test_app(cwd.clone());
        let _ = remote_claude(&mut app, &cwd, "buildbox-gallery");
        let effects = app.open_image_gallery();
        let op = effects
            .transcript_index()
            .expect("a transcript read")
            .clone();
        assert_eq!(op.query.far.as_deref(), Some("buildbox-gallery"));
        app.file_image_outcome(image_ops::index_transcript(op));
        app.apply_image_outcomes();
        let gallery = app.view.image_gallery.as_ref().unwrap();
        assert_eq!(
            gallery.received.len(),
            1,
            "{:?}",
            app.state.flash.as_ref().map(|f| f.text.clone())
        );
        assert_eq!(gallery.received[0].prompt_excerpt, "far side");
        let bytes = crate::state::transcript_images::load(
            gallery.transcript_path.as_deref().unwrap(),
            &gallery.received[0],
        )
        .unwrap();
        assert_eq!(bytes, png());
    });
}

/// The tab's session is found wherever its host filed it: a remote tab's
/// program runs in a directory there that needn't be this tab's here.
#[test]
fn the_gallery_of_a_remote_agent_finds_its_session_in_its_hosts_directory() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let cwd = tmp.path().canonicalize().unwrap();
        let far = Here::at(&tmp.path().join("far-home"));
        let project = far.home.join(".claude/projects/-srv-app");
        std::fs::create_dir_all(&project).unwrap();
        let line = serde_json::json!({
            "type": "user",
            "timestamp": "2026-12-19T10:00:00Z",
            "message": {"content": [
                {"type": "text", "text": "far side"},
                {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": PNG_B64}},
            ]},
        });
        std::fs::write(
            project.join(format!("{SESSION}.jsonl")),
            format!("{line}\n"),
        )
        .unwrap();
        far_files::set_connected("buildbox-gallery-dir", Arc::new(far));
        let mut app = App::test_app(cwd.clone());
        let _ = remote_claude(&mut app, &cwd, "buildbox-gallery-dir");
        let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
        tabs.active_entry_mut().info.live_session_id = Some(SESSION.into());
        let effects = app.open_image_gallery();
        let op = effects
            .transcript_index()
            .expect("a transcript read")
            .clone();
        app.file_image_outcome(image_ops::index_transcript(op));
        app.apply_image_outcomes();
        let gallery = app.view.image_gallery.as_ref().unwrap();
        assert_eq!(
            gallery.received.len(),
            1,
            "{:?}",
            app.state.flash.as_ref().map(|f| f.text.clone())
        );
    });
}

#[test]
fn the_gallery_of_a_remote_agent_whose_host_isnt_connected_says_so() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let cwd = tmp.path().canonicalize().unwrap();
        let mut app = App::test_app(cwd.clone());
        let _ = remote_claude(&mut app, &cwd, "buildbox-gallery-gone");
        let effects = app.open_image_gallery();
        let op = effects
            .transcript_index()
            .expect("a transcript read")
            .clone();
        let ImageOutcome::Indexed(result) = image_ops::index_transcript(op) else {
            panic!("not an index");
        };
        let why = result.path.unwrap_err();
        assert!(
            why.contains("buildbox-gallery-gone") && why.contains("no connection"),
            "{why}"
        );
    });
}

/// What the scrollback in view shows once its stream has landed, or the
/// flash that closed it.
fn scrollback_text(app: &mut App) -> Result<String, String> {
    let mut patience = crate::patience::Patience::new("the transcript scrollback to land");
    loop {
        app.drain_pager_stream();
        match app.view.project().scroll_pager.as_ref() {
            Some(view) if !view.lines.is_empty() => {
                return Ok(view
                    .lines
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("\n"));
            }
            Some(_) => {}
            None => return Err(app.flash_text().unwrap_or_default().to_string()),
        }
        patience.tick(String::new);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// `^a v` in a remote Claude tab shows the transcript its host keeps, read
/// through the host's connection, and never one this machine has under the
/// same session.
#[test]
fn ctrl_a_v_in_a_remote_claude_tab_reads_its_transcript_on_its_host() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let cwd = tmp.path().canonicalize().unwrap();
        let record = |text: &str| {
            let line = serde_json::json!({
                "type": "user", "sessionId": SESSION, "timestamp": "2026-12-19T10:00:00Z",
                "message": {"role": "user", "content": [{"type": "text", "text": text}]},
            });
            format!("{line}\n")
        };
        // The host files the session under its own directory, not this tab's.
        let far = Here::at(&tmp.path().join("far-home"));
        let there = far.home.join(".claude/projects/-srv-app");
        std::fs::create_dir_all(&there).unwrap();
        std::fs::write(
            there.join(format!("{SESSION}.jsonl")),
            record("asked on the far host"),
        )
        .unwrap();
        far_files::set_connected("buildbox-scroll", Arc::new(far));
        // This machine has the same session too, which must not be shown.
        let here = tmp.path().join("local-claude");
        let local = here
            .join("projects")
            .join(crate::state::sessions::project_slug(&cwd));
        std::fs::create_dir_all(&local).unwrap();
        std::fs::write(
            local.join(format!("{SESSION}.jsonl")),
            record("asked on this machine"),
        )
        .unwrap();

        let mut app = App::test_app(cwd.clone());
        let _ = remote_claude(&mut app, &cwd, "buildbox-scroll");
        let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
        let info = &mut tabs.active_entry_mut().info;
        info.live_session_id = Some(SESSION.into());
        app.state.active_project_mut().pane.agent_hud.claude_home = Some(here);
        app.open_pane_scroll_pager();
        let shown = scrollback_text(&mut app).unwrap_or_else(|flash| panic!("closed: {flash}"));
        assert!(shown.contains("asked on the far host"), "{shown}");
        assert!(!shown.contains("asked on this machine"), "{shown}");
    });
}

/// `^a v` in a remote tab whose host spyc has no connection to says so,
/// and shows no transcript of this machine's.
#[test]
fn ctrl_a_v_in_a_remote_claude_tab_with_no_connection_reads_nothing_here() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let cwd = tmp.path().canonicalize().unwrap();
        let here = tmp.path().join("local-claude");
        let local = here
            .join("projects")
            .join(crate::state::sessions::project_slug(&cwd));
        std::fs::create_dir_all(&local).unwrap();
        let line = serde_json::json!({
            "type": "user", "sessionId": SESSION, "timestamp": "2026-12-19T10:00:00Z",
            "message": {"role": "user", "content": [{"type": "text", "text": "asked on this machine"}]},
        });
        std::fs::write(local.join(format!("{SESSION}.jsonl")), format!("{line}\n")).unwrap();
        let mut app = App::test_app(cwd.clone());
        let _ = remote_claude(&mut app, &cwd, "buildbox-scroll-gone");
        let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
        let info = &mut tabs.active_entry_mut().info;
        info.live_session_id = Some(SESSION.into());
        app.state.active_project_mut().pane.agent_hud.claude_home = Some(here);
        app.open_pane_scroll_pager();
        let flash = scrollback_text(&mut app).expect_err("a transcript was shown");
        assert!(flash.contains("buildbox-scroll-gone"), "{flash}");
    });
}

const SESSION: &str = "7b1c2d3e-4f50-4a61-8b72-9c8d0e1f2a3b";

/// One assistant record of `SESSION` whose model is `model`.
fn assistant(model: &str) -> String {
    let line = serde_json::json!({
        "type": "assistant", "sessionId": SESSION, "timestamp": "2026-12-19T10:00:00Z",
        "isSidechain": false,
        "message": {"id": format!("m-{model}"), "model": model, "role": "assistant",
                    "usage": {"input_tokens": 10, "cache_creation_input_tokens": 0,
                              "cache_read_input_tokens": 0, "output_tokens": 2,
                              "service_tier": "standard"},
                    "content": []},
    });
    format!("{line}\n")
}

/// A far side holding `SESSION`'s transcript under its Claude Code home,
/// connected as `host`; the transcript's path.
fn far_session(root: &Path, host: &str, first: &str) -> std::path::PathBuf {
    let far = Here::at(&root.join("far-home"));
    let project = far.home.join(".claude/projects/-work-app");
    std::fs::create_dir_all(&project).unwrap();
    let path = project.join(format!("{SESSION}.jsonl"));
    std::fs::write(&path, first).unwrap();
    far_files::set_connected(host, Arc::new(far));
    path
}

fn binding() -> crate::agent::claude_metrics::Binding {
    crate::agent::claude_metrics::Binding {
        pane_id: "p-1".into(),
        session_id: SESSION.into(),
        claude_home: "/a/local/home/never/read".into(),
        generation: 1,
    }
}

/// The next update `hud` gives, waiting on its wakes.
fn next(
    hud: &mut crate::app::remote_agent::FarHud,
    woken: &std::sync::mpsc::Receiver<()>,
) -> crate::agent::claude_metrics::Update {
    let mut patience = crate::patience::Patience::new("the far HUD's next update");
    loop {
        if let Some(update) = hud.take() {
            return update;
        }
        patience.tick(String::new);
        let _ = woken.recv_timeout(crate::patience::SAY_EVERY);
    }
}

fn append(path: &Path, text: &str) {
    use std::io::Write as _;
    std::fs::File::options()
        .append(true)
        .open(path)
        .unwrap()
        .write_all(text.as_bytes())
        .unwrap();
}

#[test]
fn a_remote_agents_hud_follows_its_far_transcript_as_it_grows() {
    let tmp = tempfile::tempdir().unwrap();
    let path = far_session(tmp.path(), "buildbox-hud", &assistant("claude-opus-5-5"));
    let (wakes, woken) = std::sync::mpsc::channel();
    let mut hud = crate::app::remote_agent::FarHud::start(binding(), "buildbox-hud", move || {
        let _ = wakes.send(());
    })
    .unwrap_or_else(|why| panic!("{why:?}"));
    let first = next(&mut hud, &woken);
    assert_eq!(
        first.availability,
        crate::agent::claude_metrics::Availability::Available
    );
    assert_eq!(first.snapshot.messages, 1);
    append(&path, &assistant("claude-sonnet-5-5"));
    let second = next(&mut hud, &woken);
    assert_eq!(second.snapshot.messages, 2);
}

#[test]
fn a_remote_agents_hud_whose_link_goes_keeps_its_metrics_marked_stale() {
    let tmp = tempfile::tempdir().unwrap();
    let path = far_session(
        tmp.path(),
        "buildbox-hud-lost",
        &assistant("claude-opus-5-5"),
    );
    let (wakes, woken) = std::sync::mpsc::channel();
    let mut hud =
        crate::app::remote_agent::FarHud::start(binding(), "buildbox-hud-lost", move || {
            let _ = wakes.send(());
        })
        .unwrap_or_else(|why| panic!("{why:?}"));
    assert_eq!(next(&mut hud, &woken).snapshot.messages, 1);
    // The far side's follower is this machine's `tail`: ending it is the
    // link ending under it.
    let ended = std::process::Command::new("pkill")
        .args(["-f", &path.display().to_string()])
        .fork_status()
        .unwrap();
    assert!(ended.success(), "no far follower ran");
    let stale = next(&mut hud, &woken);
    assert_eq!(
        stale.availability,
        crate::agent::claude_metrics::Availability::Stale
    );
    assert_eq!(stale.snapshot.messages, 1, "a lost link emptied the HUD");
    assert!(hud.take().is_none(), "stale was said twice");
}

#[test]
fn a_remote_agents_hud_with_no_connection_or_no_transcript_says_which() {
    let tmp = tempfile::tempdir().unwrap();
    let _ = far_session(tmp.path(), "buildbox-hud-gone", "");
    far_files::forget("buildbox-hud-gone");
    let why = crate::app::remote_agent::FarHud::start(binding(), "buildbox-hud-gone", || {})
        .err()
        .expect("a HUD with no connection");
    assert_eq!(why, crate::agent::claude_metrics::Availability::WatchFailed);
    let other = Here::at(&tmp.path().join("other-home"));
    far_files::set_connected("buildbox-hud-none", Arc::new(other));
    let why = crate::app::remote_agent::FarHud::start(binding(), "buildbox-hud-none", || {})
        .err()
        .expect("a HUD with no transcript");
    assert_eq!(why, crate::agent::claude_metrics::Availability::Missing);
}
