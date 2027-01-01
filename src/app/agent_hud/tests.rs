//! Real pane geometry/input and application consumer lifecycle, with synthetic children.

use super::*;
use crate::agent::codex_metrics::{self, Availability, Mode, Sample, Snapshot, Source, Tokens};
use crate::app::{ForegroundExec, state};
use crate::pane::{
    AgentActivity, Pane, PaneTabs,
    engine::TerminalScreen,
    tabs::{TabEntry, TabInfo},
};
use ratatui::{
    Terminal, TerminalOptions, Viewport,
    backend::{CrosstermBackend, TestBackend},
};
use serde_json::json;
use std::{
    io::Write,
    path::Path,
    sync::mpsc,
    time::{Duration, Instant},
};

const THREAD: &str = "01a133b2-dc16-74c8-af3c-123456789abc";

fn entry(app: &mut App, cwd: &Path, home: &Path, command: &str) -> TabEntry {
    let wake = app.make_pane_wake();
    let pane = Pane::spawn(
        command,
        24,
        100,
        cwd,
        &app.view.project().context_path,
        wake,
    )
    .unwrap();
    let mut info = TabInfo::new("codex", cwd);
    info.codex_home = Some(home.to_owned());
    info.codex_session_id = Some(THREAD.to_owned());
    info.spawn_epoch_secs = 0;
    info.activity = AgentActivity::Idle;
    TabEntry::new(pane, info)
}

fn fixture(cwd: &Path, home: &Path) -> App {
    let mut app = App::test_app(std::env::current_dir().unwrap());
    app.view.term_size = (100, 32);
    app.state.active_project_mut().config.mouse.capture = false;
    app.state.active_project_mut().pane.pane_height_pct = 50;
    app.runtime.project_mut().pane_tabs = Some(PaneTabs::new(entry(&mut app, cwd, home, "cat")));
    app
}

fn rollout(home: &Path, total: u64) -> std::path::PathBuf {
    let day = home.join("sessions/2026/10/13");
    std::fs::create_dir_all(&day).unwrap();
    let path = day.join(format!("rollout-2026-10-13T12-00-00-{THREAD}.jsonl"));
    let header = json!({"type":"session_meta","payload":{"id":THREAD}});
    std::fs::write(&path, format!("{header}\n")).unwrap();
    append_usage(&path, total, "2026-10-13T12:00:00Z");
    path
}

fn append_usage(path: &Path, total: u64, stamp: &str) {
    let record = json!({"type":"token_usage_record","timestamp":stamp,"payload":{"thread_id":THREAD,"session_id":THREAD,"turn_id":"turn-a","usage":{"total_tokens":total}}});
    writeln!(
        std::fs::OpenOptions::new().append(true).open(path).unwrap(),
        "{record}"
    )
    .unwrap();
}

fn terminal_and_foreground() -> (crate::Tui, ForegroundExec) {
    let terminal = Terminal::with_options(
        CrosstermBackend::new(crate::term_out::TermOut::default()),
        TerminalOptions {
            viewport: Viewport::Fixed(Rect::new(0, 0, 100, 32)),
        },
    )
    .unwrap();
    let fg = ForegroundExec {
        park: std::sync::Arc::default(),
        acked: std::sync::Arc::default(),
        reader_done: std::sync::Arc::default(),
        reader: std::thread::current(),
    };
    (terminal, fg)
}

fn tick(app: &mut App, ctx: &mut RunCtx) {
    let (mut terminal, fg) = terminal_and_foreground();
    app.drain_landed_work(ctx, &mut terminal, &fg);
    app.settle_before_recv(ctx, &mut terminal, &fg);
}

fn codex_request(update: &Update) -> Option<u64> {
    match update {
        Update::Codex(u) => u.snapshot.request.as_ref()?.value.total,
        Update::Claude(_) | Update::Agy(_) => None,
    }
}

fn wait_metrics(app: &mut App, ctx: &mut RunCtx, expected: u64) {
    let end = Instant::now() + Duration::from_secs(10);
    while Instant::now() < end {
        tick(app, ctx);
        if app.active_agent_hud_update().and_then(codex_request) == Some(expected) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("HUD did not land request {expected}");
}

fn paint(app: &mut App, width: u16, height: u16) -> (crate::app::FrameLayout, Vec<String>) {
    app.view.term_size = (width, height);
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| app.render(frame)).unwrap();
    let layout = app.frame_layout(Rect::new(0, 0, width, height));
    let rows = layout.agent_hud.map_or_else(Vec::new, |rect| {
        (rect.y..rect.bottom())
            .map(|y| {
                (rect.x..rect.right())
                    .map(|x| terminal.backend().buffer().cell((x, y)).unwrap().symbol())
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .collect()
    });
    (layout, rows)
}

fn wait_screen(app: &mut App, text: &str) {
    let mut patience = crate::patience::Patience::new(format!("the child to paint {text}"));
    while !app
        .runtime
        .project()
        .pane_tabs
        .as_ref()
        .unwrap()
        .active()
        .with_screen(|s| s.contents().contains(text))
    {
        app.drain_pane_output();
        patience.tick(|| format!("child never painted {text}"));
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn agent_hud_real_loop_rebinds_same_cwd_homes_and_stops_without_a_consumer() {
    let _lock = crate::mouse_test_lock();
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let a = tmp.path().join("home-a");
        let b = tmp.path().join("home-b");
        rollout(&a, 11);
        let path_b = rollout(&b, 99);
        let mut app = fixture(tmp.path(), &a);
        let mut ctx = RunCtx::for_test();
        tick(&mut app, &mut ctx);
        assert!(
            app.runtime.agent_hud.is_none(),
            "a pane too short for the default strip must not create a collector"
        );
        app.cmd_agent_hud("compact");
        tick(&mut app, &mut ctx);
        assert!(
            app.runtime.agent_hud.is_some(),
            "visible HUD must start collection through the executor"
        );
        wait_metrics(&mut app, &mut ctx, 11);
        let old = app
            .state
            .active_project()
            .pane
            .agent_hud
            .update
            .clone()
            .unwrap();
        let second = entry(&mut app, tmp.path(), &b, "cat");
        app.runtime
            .project_mut()
            .pane_tabs
            .as_mut()
            .unwrap()
            .push(second);
        assert!(
            app.active_agent_hud_update().is_none(),
            "tab switch must not paint the prior home"
        );
        wait_metrics(&mut app, &mut ctx, 99);
        let now = Timestamp::now();
        assert!(!app.land_agent_hud_update(old, (0, 0), now));
        assert_eq!(
            app.active_agent_hud_update().and_then(codex_request),
            Some(99)
        );
        append_usage(&path_b, 77, "2026-10-13T12:00:01Z");
        wait_metrics(&mut app, &mut ctx, 77);
        for disabled in 0..4 {
            match disabled {
                0 => app.state.active_project_mut().pane.pane_hidden = true,
                1 => app.state.active_project_mut().pane.zoom = state::ZoomTarget::TopList,
                2 => app.view.term_size = (100, 12),
                _ => {
                    app.runtime
                        .project_mut()
                        .pane_tabs
                        .as_mut()
                        .unwrap()
                        .active_info_mut()
                        .agent_hint = Some(AgentKind::Agy);
                }
            }
            tick(&mut app, &mut ctx);
            assert!(
                app.runtime.agent_hud.is_none()
                    && app.state.active_project().pane.agent_hud.update.is_none()
            );
            app.state.active_project_mut().pane.pane_hidden = false;
            app.state.active_project_mut().pane.zoom = state::ZoomTarget::None;
            app.view.term_size = (100, 32);
            app.runtime
                .project_mut()
                .pane_tabs
                .as_mut()
                .unwrap()
                .active_info_mut()
                .agent_hint = None;
            wait_metrics(&mut app, &mut ctx, 77);
        }
        let protocol = crate::app::image_ops::raster_to_protocol(
            image::DynamicImage::new_rgba8(1, 1),
            &ratatui_image::picker::Picker::halfblocks(),
            1,
            1,
        )
        .unwrap();
        app.view.image_view = Some(crate::app::ImageView {
            protocol,
            encoded: Vec::new().into(),
            ext: "png",
            dims: (1, 1),
            origin: crate::app::image_ops::ImageOrigin::Pending { seq: 0 },
            dark: false,
            flash: None,
        });
        tick(&mut app, &mut ctx);
        assert!(app.runtime.agent_hud.is_none() && app.agent_hud_target().is_none());
        app.view.image_view = None;
        wait_metrics(&mut app, &mut ctx, 77);
        let binding = app
            .state
            .active_project()
            .pane
            .agent_hud
            .binding
            .clone()
            .unwrap();
        app.cmd_agent_hud("off");
        tick(&mut app, &mut ctx);
        assert!(app.runtime.agent_hud.is_none());
        // A delayed start effect cannot resurrect a cancelled incarnation.
        let (mut terminal, fg) = terminal_and_foreground();
        app.run_effects(vec![Effect::AgentHud(Some(binding))], &mut terminal, &fg);
        assert!(app.runtime.agent_hud.is_none());
        app.cmd_agent_hud("full");
        wait_metrics(&mut app, &mut ctx, 77);
        let closing = entry(&mut app, tmp.path(), &b, "true");
        app.runtime
            .project_mut()
            .pane_tabs
            .as_mut()
            .unwrap()
            .push(closing);
        let mut patience = crate::patience::Patience::new(
            "the wait in agent_hud_real_loop_rebinds_same_cwd_homes_and_stops_without_a_consumer",
        );
        while !app
            .runtime
            .project()
            .pane_tabs
            .as_ref()
            .unwrap()
            .active()
            .is_closed()
        {
            app.drain_pane_output();
            patience.tick(String::new);
            std::thread::sleep(Duration::from_millis(10));
        }
        tick(&mut app, &mut ctx);
        assert!(
            app.runtime.agent_hud.is_none() && app.agent_hud_target().is_none(),
            "closed panes cannot retain a HUD consumer"
        );
        app.runtime.project_mut().pane_tabs = None;
        tick(&mut app, &mut ctx);
        assert!(
            app.runtime.agent_hud.is_none()
                && app.state.active_project().pane.agent_hud.binding.is_none()
        );
    });
}

/// The strip follows the project in view. Each project keeps its own binding
/// and the process runs one collector, so coming back to a project whose
/// binding is unchanged must still put the collector back on it, or its strip
/// shows nothing new.
#[test]
fn agent_hud_follows_the_project_switched_to() {
    let _lock = crate::mouse_test_lock();
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let (a, b) = (tmp.path().join("home-a"), tmp.path().join("home-b"));
        let path_a = rollout(&a, 11);
        rollout(&b, 99);
        let mut app = fixture(tmp.path(), &a);
        let mut ctx = RunCtx::for_test();
        app.cmd_agent_hud("compact");
        wait_metrics(&mut app, &mut ctx, 11);
        let x = app.state.active;
        // Every project's column stays in the process's own cwd: the loop
        // moves the cwd to the column in view, and a temp dir there would be
        // gone under the tests running beside this one.
        let here = std::env::current_dir().unwrap();
        let y = app.add_test_project(&here);
        app.as_project(y, |app| {
            let tab = entry(app, tmp.path(), &b, "cat");
            app.runtime.project_mut().pane_tabs = Some(PaneTabs::new(tab));
            app.state.active_project_mut().pane.pane_height_pct = 50;
            app.state.active_project_mut().config.mouse.capture = false;
            app.cmd_agent_hud("compact");
        });

        app.switch_project(y);
        wait_metrics(&mut app, &mut ctx, 99);
        app.switch_project(x);
        tick(&mut app, &mut ctx);
        let followed = app.runtime.agent_hud.as_ref().map(|c| c.binding.clone());
        assert_eq!(
            followed,
            app.state.active_project().pane.agent_hud.binding,
            "the collector follows the project left"
        );
        append_usage(&path_a, 55, "2026-10-13T12:00:01Z");
        wait_metrics(&mut app, &mut ctx, 55);
    });
}

/// A switch to a project with no strip stops collection: nothing in view
/// reads what the other project's agent writes.
#[test]
fn agent_hud_collection_stops_on_a_project_with_no_strip() {
    let _lock = crate::mouse_test_lock();
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let home = tmp.path().join("home");
        rollout(&home, 11);
        let mut app = fixture(tmp.path(), &home);
        let mut ctx = RunCtx::for_test();
        app.cmd_agent_hud("compact");
        wait_metrics(&mut app, &mut ctx, 11);
        // The project's column stays in the process's own cwd, as above.
        let bare = app.add_test_project(&std::env::current_dir().unwrap());
        app.switch_project(bare);
        tick(&mut app, &mut ctx);
        assert!(
            app.runtime.agent_hud.is_none(),
            "collection outlives the project left"
        );
    });
}

/// A dim rule separates the agent's last row from the strip, so the strip
/// reads as spyc's text rather than more of the agent's footer.
#[test]
fn a_rule_separates_the_agent_from_the_strip() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = fixture(tmp.path(), tmp.path());
        for (mode, rows_below) in [(AgentHudMode::Compact, 2), (AgentHudMode::Full, 4)] {
            app.state.active_project_mut().config.pane.agent_hud = Some(mode);
            let (layout, rows) = paint(&mut app, 100, 32);
            let strip = layout.agent_hud.unwrap();
            assert_eq!(rows.len(), rows_below + 1, "{mode:?}: {rows:?}");
            assert_eq!(rows[0], "─".repeat(usize::from(strip.width)), "{mode:?}");
            assert!(rows[1].contains("56789abc"), "{mode:?}: {rows:?}");
        }
    });
}

#[test]
fn agent_hud_real_frame_resizes_child_and_preserves_chrome_across_modes() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = fixture(tmp.path(), tmp.path());
        app.state.active_project_mut().config.pane.agent_hud = Some(AgentHudMode::Compact);
        assert_eq!(paint(&mut app, 100, 32).1.len(), 3);
        app.state.active_project_mut().config.pane.agent_hud = Some(AgentHudMode::Full);
        assert_eq!(paint(&mut app, 100, 32).1.len(), 5);
        for status in [
            crate::config::StatusPosition::Top,
            crate::config::StatusPosition::Bottom,
        ] {
            app.state.active_project_mut().config.layout.status_position = status;
            for zoom in [
                state::ZoomTarget::None,
                state::ZoomTarget::BottomPane,
                state::ZoomTarget::TopList,
            ] {
                app.state.active_project_mut().pane.zoom = zoom;
                for split in [
                    None,
                    Some(state::VSplit {
                        width_pct: 50,
                        mode: state::VsplitMode::FullHeight,
                        focus: state::Side::Left,
                    }),
                    Some(state::VSplit {
                        width_pct: 50,
                        mode: state::VsplitMode::TopOnly,
                        focus: state::Side::Left,
                    }),
                ] {
                    app.state.active_project_mut().vsplit = split;
                    for (width, height) in [(100, 32), (40, 24), (20, 16), (100, 12)] {
                        app.state.active_project_mut().config.pane.agent_hud =
                            Some(AgentHudMode::Off);
                        let (off, _) = paint(&mut app, width, height);
                        for mode in [AgentHudMode::Compact, AgentHudMode::Full] {
                            app.state.active_project_mut().config.pane.agent_hud = Some(mode);
                            let (on, rows) = paint(&mut app, width, height);
                            assert_eq!(
                                (
                                    on.status,
                                    on.list,
                                    on.prompt,
                                    on.divider,
                                    on.right,
                                    on.vdivider
                                ),
                                (
                                    off.status,
                                    off.list,
                                    off.prompt,
                                    off.divider,
                                    off.right,
                                    off.vdivider
                                )
                            );
                            if let Some(strip) = on.agent_hud {
                                let child = on.pane.unwrap();
                                assert!(child.height >= 6);
                                assert_eq!(child.bottom(), strip.y);
                                assert_eq!(child.height + strip.height, off.pane.unwrap().height);
                                assert_eq!(
                                    app.runtime
                                        .project()
                                        .pane_tabs
                                        .as_ref()
                                        .unwrap()
                                        .active()
                                        .with_screen(TerminalScreen::size),
                                    (child.height, child.width)
                                );
                                assert!(rows[1].contains("56789abc") || width < 22);
                                if strip.width >= 40 {
                                    assert!(rows[2].starts_with("│ context"));
                                    assert!(rows[2].ends_with("awaiting metrics"));
                                }
                            } else {
                                assert_eq!(on.pane, off.pane);
                            }
                        }
                    }
                }
            }
        }
        app.state.active_project_mut().pane.zoom = state::ZoomTarget::BottomPane;
        app.state.active_project_mut().vsplit = None;
        app.view.theme.mono = true;
        app.state.active_project_mut().config.pane.agent_hud = Some(AgentHudMode::Full);
        let mut pager =
            crate::ui::pager::PagerView::new_plain("scroll", vec!["native history".to_owned()]);
        pager.mount = crate::ui::pager::Mount::LowerPane;
        app.view.project_mut().scroll_pager = Some(pager);
        let (layout, rows) = paint(&mut app, 100, 32);
        assert_eq!(rows.len(), 5);
        assert!(rows[4].starts_with("│ mode") && rows[4].contains("hooks off"));
        assert!(rows[3].starts_with("│ recent") && rows[3].ends_with("--"));
        assert!(
            app.agent_hud_lines(layout.agent_hud.unwrap())
                .iter()
                .flat_map(|l| &l.spans)
                .all(|s| s.style.fg == Some(ratatui::style::Color::Reset))
        );
        app.view.project_mut().pager = Some(crate::ui::pager::PagerView::new_plain(
            "top",
            vec!["top overlay".to_owned()],
        ));
        assert_eq!(
            paint(&mut app, 100, 32).1.len(),
            5,
            "top pager must retain the strip below"
        );
    });
}

#[test]
fn agent_hud_only_changed_visible_fields_request_a_repaint() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = fixture(tmp.path(), tmp.path());
        app.state.active_project_mut().config.pane.agent_hud = Some(AgentHudMode::Compact);
        let mut ctx = RunCtx::for_test();
        app.settle_agent_hud(Instant::now(), &mut ctx);
        let Some(Binding::Codex(binding)) =
            app.state.active_project().pane.agent_hud.binding.clone()
        else {
            panic!("a Codex tab binds a Codex consumer");
        };
        let at = "2026-10-13T12:00:00Z".parse().unwrap();
        let mut update = codex_metrics::Update {
            binding,
            availability: Availability::Available,
            tail_only: false,
            snapshot: Snapshot::default(),
        };
        assert!(app.land_agent_hud_update(Update::Codex(Box::new(update.clone())), (1, 1), at));
        update.snapshot.model_context_window = Some(Sample {
            at,
            source: Source::LegacyTokenCount,
            value: 900_000,
        });
        assert!(!app.land_agent_hud_update(Update::Codex(Box::new(update.clone())), (2, 2), at));
        update.snapshot.mode = Some(Sample {
            at,
            source: Source::TurnContext,
            value: Mode {
                approval: Some("on-request".into()),
                sandbox: Some("workspace-write".into()),
                ..Mode::default()
            },
        });
        // Compact shows the model, which this report doesn't name, and not the mode.
        assert!(!app.land_agent_hud_update(Update::Codex(Box::new(update.clone())), (3, 3), at));
        update.snapshot.mode.as_mut().unwrap().value.approval = Some("never".into());
        assert!(!app.land_agent_hud_update(Update::Codex(Box::new(update.clone())), (4, 4), at));
        update.snapshot.request = Some(Sample {
            at,
            source: Source::UsageRecord,
            value: Tokens {
                total: Some(0),
                ..Tokens::default()
            },
        });
        assert!(
            app.land_agent_hud_update(Update::Codex(Box::new(update.clone())), (5, 5), at),
            "reported zero differs from unknown"
        );
        app.state.active_project_mut().config.pane.agent_hud = Some(AgentHudMode::Full);
        update.snapshot.mode.as_mut().unwrap().value.approval = Some("on-request".into());
        assert!(
            app.land_agent_hud_update(Update::Codex(Box::new(update)), (6, 6), at),
            "full mode exposes approval"
        );
        app.cmd_agent_hud("info");
        assert!(app.view.project().pager.as_ref().unwrap().saveable);
        assert_eq!(
            app.runtime
                .project()
                .pane_tabs
                .as_ref()
                .unwrap()
                .active_info()
                .activity,
            AgentActivity::Idle
        );
    });
}

#[test]
fn agent_hud_collector_has_no_idle_reads_and_cancels_pending_startup() {
    let tmp = tempfile::tempdir().unwrap();
    let path = rollout(tmp.path(), 5);
    let binding = Binding::Codex(codex_metrics::Binding {
        pane_id: "a".into(),
        thread_id: THREAD.into(),
        codex_home: tmp.path().to_owned(),
        generation: 1,
    });
    let (tx, rx) = mpsc::channel();
    let mut collector = collector::Collector::start(binding.clone(), Some(tx));
    let mut patience = crate::patience::Patience::new(
        "the wait in agent_hud_collector_has_no_idle_reads_and_cancels_pending_startup",
    );
    while collector.take().is_none_or(|u| codex_request(&u).is_none()) {
        patience.tick(String::new);
        rx.recv_timeout(Duration::from_secs(1)).unwrap();
    }
    while rx.recv_timeout(Duration::from_millis(50)).is_ok() {}
    let work = collector.work();
    assert!(rx.recv_timeout(Duration::from_millis(250)).is_err());
    assert_eq!(collector.work(), work);
    drop(collector);
    append_usage(&path, 9, "2026-10-13T12:00:01Z");
    // A callback already in flight may finish; the detached worker must exit.
    while rx.recv_timeout(Duration::from_secs(5)).is_ok() {}
    assert!(matches!(
        rx.try_recv(),
        Err(mpsc::TryRecvError::Disconnected)
    ));
    let (tx, rx) = mpsc::channel();
    let pending = collector::Collector::start(binding, Some(tx));
    let start = Instant::now();
    drop(pending);
    assert!(start.elapsed() < Duration::from_millis(100));
    while rx.recv_timeout(Duration::from_secs(5)).is_ok() {}
    assert!(matches!(
        rx.try_recv(),
        Err(mpsc::TryRecvError::Disconnected)
    ));
}

/// With no thread to be had for the lookup, the strip says the file can't be
/// watched, as for a watch that fails (#2688).
#[test]
fn agent_hud_collector_with_no_thread_to_be_had_is_unavailable() {
    let binding = Binding::Codex(codex_metrics::Binding {
        pane_id: "a".into(),
        thread_id: THREAD.into(),
        codex_home: "/nowhere".into(),
        generation: 1,
    });
    crate::threads::with_no_threads(|| {
        let mut collector = collector::Collector::start(binding, None);
        let Some(Update::Codex(update)) = collector.take() else {
            panic!("nothing is said of it");
        };
        assert_eq!(update.availability, Availability::WatchFailed);
    });
}

#[test]
fn agent_hud_typing_and_paste_reach_the_child_unchanged() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        for mode in [AgentHudMode::Off, AgentHudMode::Compact, AgentHudMode::Full] {
            let got = tmp.path().join(mode.as_str());
            let script = tmp.path().join(format!("{}.sh", mode.as_str()));
            std::fs::write(&script,format!("stty -echo -icanon -icrnl -inlcr -igncr min 1 time 0\nprintf 'ready'\ndd bs=1 count=7 of={} 2>/dev/null\nexec tail -f /dev/null\n",got.display())).unwrap();
            let command = format!("/bin/sh {}", script.display());
            let mut app = fixture(tmp.path(), tmp.path());
            app.runtime.project_mut().pane_tabs = Some(PaneTabs::new(entry(
                &mut app,
                tmp.path(),
                tmp.path(),
                &command,
            )));
            app.state.active_project_mut().config.pane.agent_hud = Some(mode);
            app.state.active_project_mut().focus = state::Focus::Pane;
            app.snapshot_pane_routing();
            paint(&mut app, 100, 32);
            wait_screen(&mut app, "ready");
            let mut effects = app
                .handle_key(crossterm::event::KeyEvent::new(
                    crossterm::event::KeyCode::Char('j'),
                    crossterm::event::KeyModifiers::NONE,
                ))
                .unwrap();
            effects.extend(app.handle_paste("hello".into()));
            effects.extend(
                app.handle_key(crossterm::event::KeyEvent::new(
                    crossterm::event::KeyCode::Enter,
                    crossterm::event::KeyModifiers::NONE,
                ))
                .unwrap(),
            );
            let (mut terminal, fg) = terminal_and_foreground();
            app.run_effects(effects, &mut terminal, &fg);
            let mut patience = crate::patience::Patience::new(
                "the wait in agent_hud_typing_and_paste_reach_the_child_unchanged",
            );
            while std::fs::read(&got).ok().is_none_or(|b| b.len() < 7) {
                patience.tick(String::new);
                std::thread::sleep(Duration::from_millis(10));
            }
            assert_eq!(std::fs::read(got).unwrap(), b"jhello\r");
        }
    });
}

#[test]
fn agent_hud_mouse_rows_never_reach_child_and_geometry_changes_wait_for_owned_drags() {
    use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
    let _lock = crate::mouse_test_lock();
    crate::set_mouse_capture_for_test(true);
    let _capture = std::mem::DropGuard::new((), |()| crate::set_mouse_capture_for_test(false));
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let script = tmp.path().join("mouse.sh");
        std::fs::write(&script, "stty -echo -icanon min 1 time 0\nprintf '\\033[?1002h\\033[?1006h\\033[Hdrag this text'\nexec tail -f /dev/null\n").unwrap();
        let mut app = fixture(tmp.path(), tmp.path());
        let child = entry(
            &mut app,
            tmp.path(),
            tmp.path(),
            &format!("/bin/sh {}", script.display()),
        );
        app.runtime.project_mut().pane_tabs = Some(PaneTabs::new(child));
        wait_screen(&mut app, "drag this text");
        let pane = paint(&mut app, 100, 32).0.pane.unwrap();
        app.snapshot_pane_routing();
        let event = |kind, x, y, modifiers| MouseEvent {
            kind,
            column: x,
            row: y,
            modifiers,
        };
        app.handle_mouse(event(
            MouseEventKind::Down(MouseButton::Left),
            pane.x,
            pane.y,
            KeyModifiers::CONTROL,
        ));
        assert!(app.view.pane_selection_snapshot.is_some());
        // Config reload and command changes share the same geometry, which
        // waits for the drag's release (#1098).
        app.state.active_project_mut().config.pane.agent_hud = Some(AgentHudMode::Compact);
        let held = paint(&mut app, 100, 32).0;
        assert_eq!(held.pane, Some(pane), "the strip waits for the release");
        assert!(held.agent_hud.is_none());
        let mut copied = None;
        for kind in [
            MouseEventKind::Drag(MouseButton::Left),
            MouseEventKind::Up(MouseButton::Left),
        ] {
            let effects = app.handle_mouse(event(kind, pane.x + 8, pane.y, KeyModifiers::NONE));
            assert!(
                !effects
                    .iter()
                    .any(|e| matches!(e, Effect::SendToPane { .. }))
            );
            copied = copied.or_else(|| {
                effects.into_iter().find_map(|e| match e {
                    Effect::CopyToClipboard { text, .. } => Some(text),
                    _ => None,
                })
            });
        }
        assert_eq!(copied.as_deref(), Some("drag this"));
        let hud = paint(&mut app, 100, 32).0.agent_hud.unwrap();
        for y in hud.y..hud.bottom() {
            for kind in [
                MouseEventKind::Down(MouseButton::Left),
                MouseEventKind::Drag(MouseButton::Left),
                MouseEventKind::Up(MouseButton::Left),
                MouseEventKind::ScrollUp,
            ] {
                let effects = app.handle_mouse(event(kind, hud.x + 3, y, KeyModifiers::NONE));
                assert!(
                    !effects
                        .iter()
                        .any(|e| matches!(e, Effect::SendToPane { .. })),
                    "HUD row {y} leaked to child"
                );
            }
        }
        app.view.chrome_selection = None;
        let child = app.frame_layout(Rect::new(0, 0, 100, 32)).pane.unwrap();
        let mut sent = Vec::new();
        for kind in [
            MouseEventKind::Down(MouseButton::Left),
            MouseEventKind::Up(MouseButton::Left),
        ] {
            let effects = app.handle_mouse(event(kind, child.x + 3, child.y, KeyModifiers::NONE));
            sent.push(
                effects
                    .iter()
                    .any(|e| matches!(e, Effect::SendToPane { .. })),
            );
        }
        assert_eq!(
            sent,
            [false, true],
            "an ordinary click reaches the agent on its release"
        );
    });
}

#[test]
fn agent_hud_cached_branch_must_belong_to_the_panes_repository() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = fixture(tmp.path(), tmp.path());
        app.state.active_project_mut().config.pane.agent_hud = Some(AgentHudMode::Compact);
        let column = app.state.cur_mut();
        column.listing.dir = tmp.path().to_owned();
        column.git_cache.current_repo_root = Some(tmp.path().to_owned());
        column.git_cache.head_branch_cache = Some((
            "/unrelated".into(),
            std::time::SystemTime::UNIX_EPOCH,
            "foreign-branch".into(),
        ));
        let rect = app
            .frame_layout(Rect::new(0, 0, 100, 32))
            .agent_hud
            .unwrap();
        assert!(
            !app.agent_hud_lines(rect)[0]
                .to_string()
                .contains("foreign-branch")
        );
        app.state.cur_mut().git_cache.head_branch_cache = Some((
            tmp.path().to_owned(),
            std::time::SystemTime::UNIX_EPOCH,
            "local-branch".into(),
        ));
        assert!(
            app.agent_hud_lines(rect)[0]
                .to_string()
                .contains("local-branch")
        );
    });
}

#[test]
fn agent_hud_waiting_attention_preserves_the_semantic_state_without_requesting_help() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = fixture(tmp.path(), tmp.path());
        app.state.active_project_mut().config.pane.agent_hud = Some(AgentHudMode::Compact);
        app.runtime
            .project_mut()
            .pane_tabs
            .as_mut()
            .unwrap()
            .active_info_mut()
            .activity = AgentActivity::Waiting;
        let rect = app
            .frame_layout(Rect::new(0, 0, 100, 32))
            .agent_hud
            .unwrap();
        let lines = app.agent_hud_lines(rect);
        let theme = &app.view.theme;
        assert!(lines[0].to_string().starts_with("○ waiting"));
        // The tab's own dot and colour: calm, never the needs-you red.
        let word = lines[0]
            .spans
            .iter()
            .find(|s| s.content == "waiting")
            .unwrap();
        assert_eq!(word.style.fg, Some(theme.dir));
        assert_ne!(word.style.fg, Some(theme.diff_del_fg));
        assert!(!lines[0].to_string().contains("needs you"));
    });
}

const SESSION: &str = "c1a0de00-0000-4000-8000-000000000001";

fn claude_entry(app: &mut App, cwd: &Path, session: Option<&str>) -> TabEntry {
    let wake = app.make_pane_wake();
    let pane = Pane::spawn("cat", 24, 100, cwd, &app.view.project().context_path, wake).unwrap();
    let mut info = TabInfo::new("claude", cwd);
    info.live_session_id = session.map(str::to_owned);
    info.spawn_epoch_secs = 0;
    info.activity = AgentActivity::Idle;
    TabEntry::new(pane, info)
}

/// A transcript under a project the pane's cwd doesn't name: Claude Code files
/// a session by the directory it started in.
fn transcript(home: &Path) -> std::path::PathBuf {
    let project = home.join("projects/-somewhere-else");
    std::fs::create_dir_all(&project).unwrap();
    let path = project.join(format!("{SESSION}.jsonl"));
    std::fs::write(&path, "").unwrap();
    path
}

fn append_message(path: &Path, id: &str, cache_read: u64) {
    let record = json!({"type": "assistant", "sessionId": SESSION,
        "timestamp": "2026-10-13T12:00:00Z", "effort": "xhigh",
        "message": {"id": id, "model": "claude-opus-5-5", "content": [],
                    "usage": {"input_tokens": 1, "cache_creation_input_tokens": 10,
                              "cache_read_input_tokens": cache_read, "output_tokens": 5}}});
    writeln!(
        std::fs::OpenOptions::new().append(true).open(path).unwrap(),
        "{record}"
    )
    .unwrap();
}

fn wait_hud_line(app: &mut App, ctx: &mut RunCtx, row: usize, text: &str) -> Vec<String> {
    wait_hud_row(app, ctx, row, &format!("{text:?}"), |line| {
        line.contains(text)
    })
}

/// Tick until HUD row `row` satisfies `holds`, described as `what`.
fn wait_hud_row(
    app: &mut App,
    ctx: &mut RunCtx,
    row: usize,
    what: &str,
    holds: impl Fn(&str) -> bool,
) -> Vec<String> {
    let mut patience = crate::patience::Patience::new(format!("HUD row {row} to show {what}"));
    loop {
        tick(app, ctx);
        let rect = app
            .frame_layout(Rect::new(0, 0, 100, 32))
            .agent_hud
            .unwrap();
        let lines: Vec<String> = app
            .agent_hud_lines(rect)
            .iter()
            .map(ToString::to_string)
            .collect();
        if lines.get(row).is_some_and(|line| holds(line)) {
            return lines;
        }
        patience.tick(|| format!("HUD row {row} never showed {what}: {lines:?}"));
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn agent_hud_follows_a_claude_tabs_reported_session_in_its_home() {
    // The real loop settles the process-global mouse mode.
    let _lock = crate::mouse_test_lock();
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let home = tmp.path().join("claude-home");
        let path = transcript(&home);
        append_message(&path, "msg-1", 100);
        let mut app = App::test_app(std::env::current_dir().unwrap());
        app.view.term_size = (100, 32);
        app.state.active_project_mut().config.mouse.capture = false;
        app.state.active_project_mut().pane.pane_height_pct = 50;
        app.state.active_project_mut().pane.agent_hud.claude_home = Some(home);
        let unreported = claude_entry(&mut app, tmp.path(), None);
        app.runtime.project_mut().pane_tabs = Some(PaneTabs::new(unreported));
        app.cmd_agent_hud("full");
        let mut ctx = RunCtx::for_test();
        let lines = wait_hud_line(&mut app, &mut ctx, 1, "awaiting metrics");
        assert!(
            app.runtime.agent_hud.is_none(),
            "no session reported yet, so nothing to read: {lines:?}"
        );

        let reported = claude_entry(&mut app, tmp.path(), Some(SESSION));
        app.runtime
            .project_mut()
            .pane_tabs
            .as_mut()
            .unwrap()
            .push(reported);
        let lines = wait_hud_line(&mut app, &mut ctx, 1, " 111 ");
        assert!(lines[0].contains("opus-5-5 xhigh"), "{lines:?}");
        assert!(
            lines[1].contains("out 5 ") && lines[1].contains("hit 90%"),
            "{lines:?}"
        );
        append_message(&path, "msg-2", 2_000);
        wait_hud_line(&mut app, &mut ctx, 1, " 2.0k ");

        let info = app
            .runtime
            .project_mut()
            .pane_tabs
            .as_mut()
            .unwrap()
            .active_info_mut();
        info.activity = AgentActivity::Waiting;
        let mut report = crate::pane::tabs::ReportedStatus::new(
            AgentActivity::Waiting,
            Instant::now(),
            Instant::now() + Duration::from_secs(60),
        );
        report.note = Some("CI on #641".into());
        info.reported = Some(report);
        let lines = wait_hud_line(&mut app, &mut ctx, 0, "CI on #641");
        assert!(lines[0].starts_with("○ waiting"), "{lines:?}");
        assert!(
            lines[0].ends_with("CI on #641"),
            "the note trails the row: {lines:?}"
        );

        app.cmd_agent_hud("info");
        let info: Vec<String> = app
            .view
            .project()
            .pager
            .as_ref()
            .unwrap()
            .lines
            .iter()
            .map(ToString::to_string)
            .collect();
        for expected in [
            format!("reported session: {SESSION}"),
            "context (latest request's input and cache): 2011 tokens".to_owned(),
            "totals over 2 distinct messages".to_owned(),
        ] {
            assert!(
                info.iter().any(|line| line.contains(&expected)),
                "{expected:?} missing from {info:?}"
            );
        }

        // Another config directory names other files: the consumer starts over.
        let binding = app.state.active_project().pane.agent_hud.binding.clone();
        app.state.active_project_mut().pane.agent_hud.claude_home =
            Some(tmp.path().join("other-home"));
        let lines = wait_hud_line(&mut app, &mut ctx, 1, "transcript missing");
        assert_ne!(
            app.state.active_project().pane.agent_hud.binding,
            binding,
            "{lines:?}"
        );
    });
}

const AGY_SESSION: &str = "a6900000-0000-4000-8000-000000000001";

fn agy_entry(app: &mut App, cwd: &Path, session: Option<&str>) -> TabEntry {
    let wake = app.make_pane_wake();
    let pane = Pane::spawn("cat", 24, 100, cwd, &app.view.project().context_path, wake).unwrap();
    let mut info = TabInfo::new("agy", cwd);
    info.live_session_id = session.map(str::to_owned);
    info.spawn_epoch_secs = 0;
    info.activity = AgentActivity::Idle;
    TabEntry::new(pane, info)
}

fn agy_transcript(home: &Path) -> std::path::PathBuf {
    let dir = home.join(format!(
        ".gemini/antigravity-cli/brain/{AGY_SESSION}/.system_generated/logs"
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("transcript.jsonl");
    std::fs::write(&path, "").unwrap();
    path
}

fn append_agy_model_change(path: &Path, model: &str) {
    let record = json!({
        "type": "USER_INPUT",
        "created_at": "2026-10-13T12:00:00Z",
        "content": format!("<USER_SETTINGS_CHANGE>\nThe user changed setting `Model Selection` from prev to {model}. No need to respond to this message directly.</USER_SETTINGS_CHANGE>")
    });
    writeln!(
        std::fs::OpenOptions::new().append(true).open(path).unwrap(),
        "{record}"
    )
    .unwrap();
}

fn append_agy_message(path: &Path, step: u64, cache_read: u64) {
    let record = json!({
        "type": "PLANNER_RESPONSE",
        "step_index": step,
        "created_at": "2026-10-13T12:00:00Z",
        "input_tokens": 11,
        "cache_read_tokens": cache_read,
        "output_tokens": 5,
        "tool_calls": []
    });
    writeln!(
        std::fs::OpenOptions::new().append(true).open(path).unwrap(),
        "{record}"
    )
    .unwrap();
}

#[test]
fn agent_hud_follows_an_agy_tabs_reported_session_in_its_home() {
    let _lock = crate::mouse_test_lock();
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let home = tmp.path().join("agy-home");
        let path = agy_transcript(&home);
        append_agy_model_change(&path, "gemini-2.5-pro");
        append_agy_message(&path, 1, 100);

        let mut app = App::test_app(std::env::current_dir().unwrap());
        app.view.term_size = (100, 32);
        app.state.active_project_mut().config.mouse.capture = false;
        app.state.active_project_mut().pane.pane_height_pct = 50;
        app.state.active_project_mut().pane.agent_hud.agy_home = Some(home);
        let unreported = agy_entry(&mut app, tmp.path(), None);
        app.runtime.project_mut().pane_tabs = Some(PaneTabs::new(unreported));
        app.cmd_agent_hud("full");
        let mut ctx = RunCtx::for_test();
        let lines = wait_hud_line(&mut app, &mut ctx, 1, "awaiting metrics");
        assert!(
            app.runtime.agent_hud.is_none(),
            "no session reported yet, so nothing to read: {lines:?}"
        );

        let reported = agy_entry(&mut app, tmp.path(), Some(AGY_SESSION));
        app.runtime
            .project_mut()
            .pane_tabs
            .as_mut()
            .unwrap()
            .push(reported);
        let lines = wait_hud_line(&mut app, &mut ctx, 1, " 111 ");
        assert!(lines[0].contains("gemini-2.5-pro"), "{lines:?}");
        assert!(
            lines[1].contains("out 5 ") && lines[1].contains("hit 90%"),
            "{lines:?}"
        );
        append_agy_message(&path, 2, 2_000);
        wait_hud_line(&mut app, &mut ctx, 1, " 2.0k ");

        let info = app
            .runtime
            .project_mut()
            .pane_tabs
            .as_mut()
            .unwrap()
            .active_info_mut();
        info.activity = AgentActivity::Waiting;
        let mut report = crate::pane::tabs::ReportedStatus::new(
            AgentActivity::Waiting,
            Instant::now(),
            Instant::now() + Duration::from_secs(60),
        );
        report.note = Some("indexing codebase".into());
        info.reported = Some(report);
        let lines = wait_hud_line(&mut app, &mut ctx, 0, "indexing codebase");
        assert!(lines[0].starts_with("○ waiting"), "{lines:?}");
        assert!(
            lines[0].ends_with("indexing codebase"),
            "the note trails the row: {lines:?}"
        );

        app.cmd_agent_hud("info");
        let info: Vec<String> = app
            .view
            .project()
            .pager
            .as_ref()
            .unwrap()
            .lines
            .iter()
            .map(ToString::to_string)
            .collect();
        for expected in [
            format!("reported session: {AGY_SESSION}"),
            "context (latest request's input and cache read): 2011 tokens".to_owned(),
            "totals over 2 distinct messages".to_owned(),
        ] {
            assert!(
                info.iter().any(|line| line.contains(&expected)),
                "{expected:?} missing from {info:?}"
            );
        }

        // Another config directory names other files: the consumer starts over.
        let binding = app.state.active_project().pane.agent_hud.binding.clone();
        app.state.active_project_mut().pane.agent_hud.agy_home =
            Some(tmp.path().join("other-home"));
        let lines = wait_hud_line(&mut app, &mut ctx, 1, "transcript missing");
        assert_ne!(
            app.state.active_project().pane.agent_hud.binding,
            binding,
            "{lines:?}"
        );
    });
}

/// Saving the rc for any other reason keeps what `:agent hud` chose; changing
/// `agent_hud` in it is the newer word.
#[test]
fn a_config_reload_keeps_the_hud_choice_unless_it_changes_agent_hud() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(tmp.path().to_path_buf());
        app.cmd_agent_hud("full");
        let mut unrelated = app.state.active_project().config.clone();
        unrelated.pane.preview_pasted_images = !unrelated.pane.preview_pasted_images;
        app.adopt_config(unrelated);
        assert_eq!(app.agent_hud_preference(), AgentHudMode::Full);
        let mut edited = app.state.active_project().config.clone();
        edited.pane.agent_hud = Some(AgentHudMode::Compact);
        app.adopt_config(edited);
        assert_eq!(app.agent_hud_preference(), AgentHudMode::Compact);
        assert!(app.state.active_project().pane.agent_hud.choice.is_none());
    });
}

/// A double-click on the strip opens its dump; one click opens nothing, and
/// neither copies the row or reaches the child.
#[test]
fn agent_hud_double_click_opens_the_dump_and_a_single_click_does_not() {
    use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
    let _lock = crate::mouse_test_lock();
    crate::set_mouse_capture_for_test(true);
    let _capture = std::mem::DropGuard::new((), |()| crate::set_mouse_capture_for_test(false));
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = fixture(tmp.path(), tmp.path());
        app.state.active_project_mut().config.mouse.capture = true;
        app.cmd_agent_hud("full");
        let hud = paint(&mut app, 100, 32).0.agent_hud.unwrap();
        app.snapshot_pane_routing();
        // One time for every press: a double-click is two presses close in time.
        let now = std::time::Instant::now();
        let press = |app: &mut App, kind| {
            app.handle_mouse_at(
                MouseEvent {
                    kind,
                    column: hud.x + 3,
                    row: hud.y + 1,
                    modifiers: KeyModifiers::NONE,
                },
                now,
            )
        };
        let mut effects = press(&mut app, MouseEventKind::Down(MouseButton::Left));
        effects.extend(press(&mut app, MouseEventKind::Up(MouseButton::Left)));
        assert!(
            app.view.project().pager.is_none(),
            "one click opens nothing"
        );
        effects.extend(press(&mut app, MouseEventKind::Down(MouseButton::Left)));
        effects.extend(press(&mut app, MouseEventKind::Up(MouseButton::Left)));
        let pager = app
            .view
            .project()
            .pager
            .as_ref()
            .expect("a double-click opens the dump");
        assert!(pager.lines[0].to_string().starts_with("agent HUD: full"));
        assert!(
            !effects.iter().any(|e| matches!(
                e,
                Effect::SendToPane { .. } | Effect::CopyToClipboard { .. }
            )),
            "{effects:?}"
        );
        app.view.project_mut().pager = None;
        paint(&mut app, 100, 32);
        let mut drag = press(&mut app, MouseEventKind::Down(MouseButton::Left));
        drag.extend(app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Drag(MouseButton::Left),
            column: hud.x + 9,
            row: hud.y + 1,
            modifiers: KeyModifiers::NONE,
        }));
        drag.extend(app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Left),
            column: hud.x + 9,
            row: hud.y + 1,
            modifiers: KeyModifiers::NONE,
        }));
        assert!(
            drag.iter()
                .any(|e| matches!(e, Effect::CopyToClipboard { .. })),
            "a drag across the strip copies its text: {drag:?}"
        );
        assert!(!drag.iter().any(|e| matches!(e, Effect::SendToPane { .. })));
    });
}

/// A tab shows its own context share only for its own session, and the plan's
/// windows from its own report.
#[test]
fn statusline_reports_reach_the_strip_and_the_dump() {
    use crate::agent::claude_statusline::{ContextWindow, RateWindow, Statusline};
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(std::env::current_dir().unwrap());
        app.view.term_size = (120, 32);
        app.state.active_project_mut().config.mouse.capture = false;
        app.state.active_project_mut().pane.pane_height_pct = 50;
        app.state.active_project_mut().pane.agent_hud.claude_home =
            Some(tmp.path().join("claude-home"));
        let older = claude_entry(&mut app, tmp.path(), None);
        let older_id = older.info.id.clone();
        app.runtime.project_mut().pane_tabs = Some(PaneTabs::new(older));
        let mine = claude_entry(&mut app, tmp.path(), Some(SESSION));
        let mine_id = mine.info.id.clone();
        app.runtime
            .project_mut()
            .pane_tabs
            .as_mut()
            .unwrap()
            .push(mine);
        app.cmd_agent_hud("full");
        let window = |used_percent| RateWindow {
            used_percent,
            resets_at: Some(1_791_900_000),
        };
        app.land_statusline(
            &mine_id,
            Statusline {
                session_id: Some(SESSION.into()),
                context: Some(ContextWindow {
                    size: 1_000_000,
                    used_percent: Some(34),
                }),
                five_hour: Some(window(10)),
                seven_day: Some(window(20)),
                ..Statusline::default()
            },
        );
        app.land_statusline(
            &older_id,
            Statusline {
                five_hour: Some(window(23)),
                seven_day: Some(window(61)),
                ..Statusline::default()
            },
        );
        // Explicit times: two landings can share a clock tick.
        for (id, second) in [(&mine_id, 0), (&older_id, 1)] {
            let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
            let entry = tabs
                .tabs_mut()
                .iter_mut()
                .find(|e| &e.info.id == id)
                .unwrap();
            entry.info.statusline.as_mut().unwrap().1 =
                Timestamp::from_second(1_791_892_800 + second).unwrap();
        }
        app.land_statusline("no-such-pane", Statusline::default());
        let codex = entry(&mut app, tmp.path(), tmp.path(), "cat");
        let codex_id = codex.info.id.clone();
        app.runtime
            .project_mut()
            .pane_tabs
            .as_mut()
            .unwrap()
            .push(codex);
        app.land_statusline(&codex_id, Statusline::default());
        let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
        assert!(
            tabs.active_info().statusline.is_none(),
            "only a Claude Code tab keeps a report"
        );
        tabs.switch_to(1);
        let rect = app
            .frame_layout(Rect::new(0, 0, 120, 32))
            .agent_hud
            .unwrap();
        let usage = app.agent_hud_lines(rect)[1].to_string();
        assert!(usage.contains("34%"), "its own session's share: {usage}");
        assert!(
            usage.contains("5h 10%") && usage.contains("7d 20%"),
            "its own plan: {usage}"
        );
        let info = app
            .runtime
            .project_mut()
            .pane_tabs
            .as_mut()
            .unwrap()
            .active_info_mut();
        info.live_session_id = Some("c1a0de00-0000-4000-8000-000000000002".into());
        let usage = app.agent_hud_lines(rect)[1].to_string();
        assert!(
            !usage.contains("34%"),
            "another session's share is not this one's: {usage}"
        );
        app.cmd_agent_hud("info");
        let dump: Vec<String> = app
            .view
            .project()
            .pager
            .as_ref()
            .unwrap()
            .lines
            .iter()
            .map(ToString::to_string)
            .collect();
        for expected in [
            "statusline (spyc --statusline): reported at",
            "context window: 1000000 tokens; 34% used",
            "five-hour: 10% used; resets at",
            "seven-day: 20% used",
        ] {
            assert!(
                dump.iter().any(|l| l.contains(expected)),
                "{expected:?} missing from {dump:?}"
            );
        }
    });
}

/// Tabs can run under different accounts: one started before a `/login` to
/// another keeps reporting the old account's windows. The statusline input
/// names no account, so a tab shows the plan windows of its own report, never
/// a newer one another tab sent, and a tab with no report shows none.
#[test]
fn a_tab_never_shows_another_tabs_plan_windows() {
    use crate::agent::claude_statusline::{RateWindow, Statusline};
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(std::env::current_dir().unwrap());
        app.view.term_size = (120, 32);
        app.state.active_project_mut().config.mouse.capture = false;
        app.state.active_project_mut().pane.pane_height_pct = 50;
        app.state.active_project_mut().pane.agent_hud.claude_home =
            Some(tmp.path().join("claude-home"));
        let shown = claude_entry(&mut app, tmp.path(), Some(SESSION));
        let shown_id = shown.info.id.clone();
        app.runtime.project_mut().pane_tabs = Some(PaneTabs::new(shown));
        let other = claude_entry(&mut app, tmp.path(), None);
        let other_id = other.info.id.clone();
        let silent = claude_entry(&mut app, tmp.path(), None);
        let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
        tabs.push(other);
        tabs.push(silent);
        app.cmd_agent_hud("full");
        let window = |used_percent| RateWindow {
            used_percent,
            resets_at: None,
        };
        app.land_statusline(
            &shown_id,
            Statusline {
                five_hour: Some(window(10)),
                seven_day: Some(window(20)),
                ..Statusline::default()
            },
        );
        app.land_statusline(
            &other_id,
            Statusline {
                five_hour: Some(window(63)),
                seven_day: Some(window(78)),
                ..Statusline::default()
            },
        );
        // The shown tab's report is the older one. Explicit times: two
        // landings can share a clock tick.
        for (id, second) in [(&shown_id, 0), (&other_id, 1)] {
            let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
            let entry = tabs
                .tabs_mut()
                .iter_mut()
                .find(|e| &e.info.id == id)
                .unwrap();
            entry.info.statusline.as_mut().unwrap().1 =
                Timestamp::from_second(1_791_892_800 + second).unwrap();
        }
        let rect = app
            .frame_layout(Rect::new(0, 0, 120, 32))
            .agent_hud
            .unwrap();
        let usage_of = |app: &mut App, tab: usize| {
            let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
            tabs.switch_to(tab);
            app.agent_hud_lines(rect)[1].to_string()
        };
        let usage = usage_of(&mut app, 0);
        assert!(
            usage.contains("5h 10%") && usage.contains("7d 20%"),
            "its own account's windows: {usage}"
        );
        assert!(
            !usage.contains("63%") && !usage.contains("78%"),
            "another tab's windows: {usage}"
        );
        let usage = usage_of(&mut app, 2);
        assert!(
            !usage.contains("5h") && !usage.contains("7d"),
            "a tab that never reported has no windows of its own: {usage}"
        );
        usage_of(&mut app, 0);
        app.cmd_agent_hud("info");
        let dump: Vec<String> = app
            .view
            .project()
            .pager
            .as_ref()
            .unwrap()
            .lines
            .iter()
            .map(ToString::to_string)
            .collect();
        assert!(
            dump.iter().any(|l| l.contains("five-hour: 10% used"))
                && !dump.iter().any(|l| l.contains("five-hour: 63% used")),
            "the dump names this tab's windows: {dump:?}"
        );
    });
}

#[test]
fn agent_hud_retries_missing_agy_transcript_on_status_report() {
    let _lock = crate::mouse_test_lock();
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let home = tmp.path().join("agy-home");
        let mut app = App::test_app(std::env::current_dir().unwrap());
        app.view.term_size = (100, 32);
        app.state.active_project_mut().config.mouse.capture = false;
        app.state.active_project_mut().pane.pane_height_pct = 50;
        app.state.active_project_mut().pane.agent_hud.agy_home = Some(home.clone());
        let entry = agy_entry(&mut app, tmp.path(), Some(AGY_SESSION));
        app.runtime.project_mut().pane_tabs = Some(PaneTabs::new(entry));
        app.cmd_agent_hud("full");
        let mut ctx = RunCtx::for_test();

        let lines = wait_hud_line(&mut app, &mut ctx, 1, "transcript missing");
        assert_eq!(
            app.active_agent_hud_update().map(Update::availability),
            Some(Availability::Missing),
            "{lines:?}"
        );

        let path = agy_transcript(&home);
        append_agy_model_change(&path, "gemini-2.5-pro");
        append_agy_message(&path, 1, 100);

        let resp = app.execute_mcp_command(crate::mcp_cmd::McpCommand::ReportStatus {
            pane_id: None,
            pane: None,
            status: "working".into(),
            ttl_ms: None,
            note: None,
            session_id: Some(AGY_SESSION.into()),
            claude_home: None,
            claude_credential: None,
            hook_event: None,
        });
        assert!(matches!(resp, crate::mcp_cmd::McpResponse::Ok { .. }));

        let lines = wait_hud_line(&mut app, &mut ctx, 1, " 111 ");
        assert!(lines[0].contains("gemini-2.5-pro"), "{lines:?}");
        assert_eq!(
            app.active_agent_hud_update().map(Update::availability),
            Some(Availability::Available)
        );
    });
}

/// A strip showing plan resets wakes spyc for the next reset, and a countdown
/// also each time its label ticks over; a hidden strip asks for nothing.
#[test]
fn plan_resets_wake_the_strip_only_when_its_cells_change() {
    use crate::agent::claude_statusline::{RateWindow, Statusline};
    use crate::config::AgentHudResets;
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(std::env::current_dir().unwrap());
        app.view.term_size = (120, 32);
        app.state.active_project_mut().config.mouse.capture = false;
        app.state.active_project_mut().pane.pane_height_pct = 50;
        app.state.active_project_mut().pane.agent_hud.claude_home =
            Some(tmp.path().join("claude-home"));
        let tab = claude_entry(&mut app, tmp.path(), Some(SESSION));
        let id = tab.info.id.clone();
        app.runtime.project_mut().pane_tabs = Some(PaneTabs::new(tab));
        app.cmd_agent_hud("compact");
        // Its first minute is a day off, so that only the plan can wake the strip.
        let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
        tabs.active_info_mut().spawn_epoch_secs = crate::sysinfo::epoch_secs() + 86_400;
        let now = Timestamp::now().as_second();
        let five = now + 3 * 3600 + 125;
        let window = |used_percent, at| RateWindow {
            used_percent,
            resets_at: Some(at),
        };
        app.land_statusline(
            &id,
            Statusline {
                five_hour: Some(window(23, five)),
                // Half past an hour, so its own hourly tick is ~30 minutes off.
                seven_day: Some(window(61, now + 3 * 86_400 + 1800)),
                ..Statusline::default()
            },
        );
        // Seconds until the strip's own wake, if it armed one.
        let wake_in = |app: &mut App| {
            let mut ctx = RunCtx::for_test();
            let start = Instant::now();
            app.settle_agent_hud(start, &mut ctx);
            ctx.scheduler
                .next()
                .map(|at| at.duration_since(start).as_secs())
        };
        let clock = wake_in(&mut app).expect("a reset to wake for");
        assert!(
            (3 * 3600 + 120..=3 * 3600 + 125).contains(&clock),
            "the five-hour reset: {clock}s"
        );
        app.state.active_project_mut().config.pane.agent_hud_resets = AgentHudResets::Countdown;
        let countdown = wake_in(&mut app).expect("a tick to wake for");
        assert!((1..=60).contains(&countdown), "the next tick: {countdown}s");
        app.cmd_agent_hud("off");
        assert_eq!(wake_in(&mut app), None, "no strip, no wake");
    });
}

/// The strip is settled on every wake, many times a second while an agent
/// writes. With no sample gone stale, no window reset and no zone change since
/// the last, its lines can't differ, so none are laid out to compare.
#[test]
fn a_wake_that_changes_nothing_in_the_strip_lays_out_no_line() {
    use crate::agent::claude_statusline::{RateWindow, Statusline};
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(std::env::current_dir().unwrap());
        app.view.term_size = (120, 32);
        app.state.active_project_mut().pane.pane_height_pct = 50;
        app.state.active_project_mut().pane.agent_hud.claude_home =
            Some(tmp.path().join("claude-home"));
        let tab = claude_entry(&mut app, tmp.path(), Some(SESSION));
        let id = tab.info.id.clone();
        app.runtime.project_mut().pane_tabs = Some(PaneTabs::new(tab));
        app.cmd_agent_hud("compact");
        let window = RateWindow {
            used_percent: 23,
            resets_at: Some(Timestamp::now().as_second() + 86_400),
        };
        let statusline = Statusline {
            five_hour: Some(window),
            ..Statusline::default()
        };
        app.land_statusline(&id, statusline);
        let mut ctx = RunCtx::for_test();
        let now = ctx.last_refresh;
        app.settle_agent_hud(now, &mut ctx);
        assert!(ctx.scheduler.next().is_some(), "premise: the strip is up");
        lines_built();
        app.settle_agent_hud(now, &mut ctx);
        assert_eq!(lines_built(), 0);
    });
}

/// Settle the strip on its tab and start its collector, so that a later settle
/// repaints for what it is about and not for a new tab.
fn follow_the_tab(app: &mut App) {
    let mut ctx = RunCtx::for_test();
    let now = ctx.last_refresh;
    for effect in app.settle_agent_hud(now, &mut ctx) {
        let Effect::AgentHud(binding) = effect else {
            panic!("the strip asks only for its collector");
        };
        app.execute_agent_hud(binding);
    }
    let mut ctx = RunCtx::for_test();
    let effects = app.settle_agent_hud(now, &mut ctx);
    assert!(effects.is_empty() && !ctx.draw.is_dirty(), "settled");
}

/// Whether the next settle repaints.
fn settle_repaints(app: &mut App) -> bool {
    let mut ctx = RunCtx::for_test();
    let now = ctx.last_refresh;
    app.settle_agent_hud(now, &mut ctx);
    ctx.draw.is_dirty()
}

#[test]
fn a_sample_gone_stale_repaints_the_strip_once() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = fixture(tmp.path(), tmp.path());
        app.state.active_project_mut().config.pane.agent_hud = Some(AgentHudMode::Compact);
        follow_the_tab(&mut app);
        let Some(Binding::Codex(binding)) =
            app.state.active_project().pane.agent_hud.binding.clone()
        else {
            panic!("a Codex tab binds a Codex consumer");
        };
        let at = Timestamp::from_second(Timestamp::now().as_second() - 90).unwrap();
        let snapshot = Snapshot {
            request: Some(Sample {
                at,
                source: Source::UsageRecord,
                value: Tokens {
                    total: Some(7),
                    ..Tokens::default()
                },
            }),
            ..Snapshot::default()
        };
        let update = codex_metrics::Update {
            binding,
            availability: Availability::Available,
            tail_only: false,
            snapshot,
        };
        // Landed while fresh, and settled again only now.
        app.land_agent_hud_update(Update::Codex(Box::new(update)), (1, 1), at);
        assert!(settle_repaints(&mut app));
        assert!(!settle_repaints(&mut app));
    });
}

#[test]
fn a_new_time_zone_repaints_the_strip_once() {
    use crate::agent::claude_statusline::{RateWindow, Statusline};
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(std::env::current_dir().unwrap());
        app.view.term_size = (120, 32);
        app.state.active_project_mut().pane.pane_height_pct = 50;
        app.state.active_project_mut().pane.agent_hud.claude_home =
            Some(tmp.path().join("claude-home"));
        let tab = claude_entry(&mut app, tmp.path(), Some(SESSION));
        let id = tab.info.id.clone();
        app.runtime.project_mut().pane_tabs = Some(PaneTabs::new(tab));
        app.cmd_agent_hud("compact");
        let window = RateWindow {
            used_percent: 23,
            resets_at: Some(Timestamp::now().as_second() + 3 * 3600),
        };
        let statusline = Statusline {
            five_hour: Some(window),
            ..Statusline::default()
        };
        app.land_statusline(&id, statusline);
        follow_the_tab(&mut app);
        // As if the system's zone had been one no place is in, until now.
        app.view.local_tz = jiff::tz::TimeZone::fixed(jiff::tz::offset(-17));
        assert!(settle_repaints(&mut app));
        assert!(!settle_repaints(&mut app));
    });
}

/// A reset passing between two settles is what changes the strip, so it alone
/// must repaint it: the five-hour share stops being claimed.
#[test]
fn a_plan_reset_passing_repaints_the_strip() {
    use crate::agent::claude_statusline::{RateWindow, Statusline};
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(std::env::current_dir().unwrap());
        app.view.term_size = (120, 32);
        app.state.active_project_mut().config.mouse.capture = false;
        app.state.active_project_mut().pane.pane_height_pct = 50;
        app.state.active_project_mut().pane.agent_hud.claude_home =
            Some(tmp.path().join("claude-home"));
        let tab = claude_entry(&mut app, tmp.path(), Some(SESSION));
        let id = tab.info.id.clone();
        app.runtime.project_mut().pane_tabs = Some(PaneTabs::new(tab));
        app.cmd_agent_hud("compact");
        let now = Timestamp::now().as_second();
        app.land_statusline(
            &id,
            Statusline {
                five_hour: Some(RateWindow {
                    used_percent: 23,
                    resets_at: Some(now - 10),
                }),
                ..Statusline::default()
            },
        );
        follow_the_tab(&mut app);
        // As if the last settle came before the reset.
        app.state.active_project_mut().pane.agent_hud.as_of =
            Some(Timestamp::from_second(now - 20).unwrap());
        let rect = app
            .frame_layout(Rect::new(0, 0, 120, 32))
            .agent_hud
            .unwrap();
        assert!(app.agent_hud_lines(rect)[1].to_string().contains("5h 23%"));
        let mut ctx = RunCtx::for_test();
        app.settle_agent_hud(Instant::now(), &mut ctx);
        assert!(ctx.draw.is_dirty(), "the reset repaints");
        let usage = app.agent_hud_lines(rect)[1].to_string();
        assert!(usage.contains("5h --"), "{usage}");
    });
}

/// Claude Code reports its session at startup but writes the transcript only
/// with the first prompt, so the first lookup can miss a file that then exists.
#[test]
fn agent_hud_retries_missing_claude_transcript_on_status_report() {
    let _lock = crate::mouse_test_lock();
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let home = tmp.path().join("claude-home");
        std::fs::create_dir_all(home.join("projects")).unwrap();
        let mut app = App::test_app(std::env::current_dir().unwrap());
        app.view.term_size = (100, 32);
        app.state.active_project_mut().config.mouse.capture = false;
        app.state.active_project_mut().pane.pane_height_pct = 50;
        app.state.active_project_mut().pane.agent_hud.claude_home = Some(home.clone());
        let entry = claude_entry(&mut app, tmp.path(), Some(SESSION));
        app.runtime.project_mut().pane_tabs = Some(PaneTabs::new(entry));
        app.cmd_agent_hud("full");
        let mut ctx = RunCtx::for_test();

        let lines = wait_hud_line(&mut app, &mut ctx, 1, "transcript missing");
        assert_eq!(
            app.active_agent_hud_update().map(Update::availability),
            Some(Availability::Missing),
            "{lines:?}"
        );
        app.cmd_agent_hud("info");
        let dump = app.view.project_mut().pager.take().unwrap().lines;
        assert!(
            dump.iter()
                .any(|l| l.to_string().contains("next status report")),
            "the dump says a report retries it"
        );

        let path = transcript(&home);
        append_message(&path, "msg-1", 100);

        let resp = app.execute_mcp_command(crate::mcp_cmd::McpCommand::ReportStatus {
            pane_id: None,
            pane: None,
            status: "working".into(),
            ttl_ms: None,
            note: None,
            session_id: Some(SESSION.into()),
            claude_home: None,
            claude_credential: None,
            hook_event: None,
        });
        assert!(matches!(resp, crate::mcp_cmd::McpResponse::Ok { .. }));

        let lines = wait_hud_line(&mut app, &mut ctx, 1, " 111 ");
        assert!(lines[0].contains("opus-5-5 xhigh"), "{lines:?}");
        assert_eq!(
            app.active_agent_hud_update().map(Update::availability),
            Some(Availability::Available)
        );
    });
}

// ── #919: the subagents a Claude tab runs, on the `agents` row ──

/// A Claude tab in `tmp`, reading the session at `home`, its HUD in `mode`.
fn claude_app(tmp: &Path, home: &Path, mode: &str) -> App {
    let mut app = App::test_app(std::env::current_dir().unwrap());
    app.view.term_size = (100, 32);
    app.state.active_project_mut().config.mouse.capture = false;
    app.state.active_project_mut().pane.pane_height_pct = 50;
    app.state.active_project_mut().pane.agent_hud.claude_home = Some(home.to_owned());
    let entry = claude_entry(&mut app, tmp, Some(SESSION));
    app.runtime.project_mut().pane_tabs = Some(PaneTabs::new(entry));
    app.cmd_agent_hud(mode);
    app
}

fn append(path: &Path, record: &serde_json::Value) {
    writeln!(
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap(),
        "{record}"
    )
    .unwrap();
}

/// The session's `subagents/` directory, beside its transcript, as Claude
/// Code files a subagent's records.
fn subagents_dir(transcript: &Path) -> std::path::PathBuf {
    let dir = transcript.with_extension("").join("subagents");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The main thread's `Agent` call `call`, its prompt private.
fn agent_call(transcript: &Path, call: &str) {
    append(
        transcript,
        &json!({"type": "assistant", "sessionId": SESSION, "timestamp": "2026-10-13T12:00:00Z",
            "message": {"id": format!("msg-{call}"), "model": "claude-opus-5-5",
                "content": [{"type": "tool_use", "id": call, "name": "Agent",
                    "input": {"description": "private-task", "prompt": "private-prompt"}}]}}),
    );
}

/// The `Agent` call's result in the main thread, failed or not.
fn agent_result(transcript: &Path, call: &str, failed: bool) {
    append(
        transcript,
        &json!({"type": "user", "sessionId": SESSION, "timestamp": "2026-10-13T12:05:00Z",
            "message": {"content": [{"type": "tool_result", "tool_use_id": call,
                "is_error": failed, "content": "private-result"}]}}),
    );
}

/// Subagent `id`'s metadata: its type, the call that started it, its private
/// description, and whether it has finished.
fn subagent_meta(dir: &Path, id: &str, kind: &str, call: &str, finished: bool) {
    let mut meta = json!({"agentType": kind, "toolUseId": call,
        "description": "private-description", "isBuiltIn": true});
    if finished {
        meta["finished"] = json!(true);
    }
    std::fs::write(dir.join(format!("agent-{id}.meta.json")), meta.to_string()).unwrap();
}

/// Subagent `id` calls `tool` (call `tool_id`), its input private.
fn subagent_calls(dir: &Path, id: &str, tool_id: &str, tool: &str) {
    append(
        &dir.join(format!("agent-{id}.jsonl")),
        &json!({"type": "assistant", "isSidechain": true, "agentId": id, "sessionId": SESSION,
            "timestamp": "2026-10-13T12:01:00Z",
            "message": {"id": format!("msg-{tool_id}"), "model": "claude-opus-5-5",
                "content": [{"type": "tool_use", "id": tool_id, "name": tool,
                    "input": {"pattern": "private-pattern"}}]}}),
    );
}

/// Subagent `id`'s call `tool_id` returns.
fn subagent_result(dir: &Path, id: &str, tool_id: &str) {
    append(
        &dir.join(format!("agent-{id}.jsonl")),
        &json!({"type": "user", "isSidechain": true, "agentId": id, "sessionId": SESSION,
            "timestamp": "2026-10-13T12:02:00Z",
            "message": {"content": [{"type": "tool_result", "tool_use_id": tool_id,
                "content": "private-output"}]}}),
    );
}

/// Claude Code's account record for organization `org`, beside the history
/// and identity the strip never reads.
fn claude_config(org: &str) -> String {
    json!({"numStartups": 3, "projects": {"/private-project": {"history": []}},
        "oauthAccount": {"emailAddress": "private@example.com",
            "organizationName": org, "organizationRole": "user"}})
    .to_string()
}

/// The full strip names the organization the tab's Claude Code is logged
/// into, read from its configuration directory, follows a `/login` to another
/// and a logout, and never shows the rest of the file.
#[test]
fn the_strip_names_the_organization_the_tab_is_logged_into() {
    let _lock = crate::mouse_test_lock();
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let home = tmp.path().join("claude-home");
        let main = transcript(&home);
        append_message(&main, "msg-1", 100);
        let config = home.join(".claude.json");
        std::fs::write(&config, claude_config("Acme Corp")).unwrap();
        let mut app = claude_app(tmp.path(), &home, "full");
        let mut ctx = RunCtx::for_test();
        wait_hud_line(&mut app, &mut ctx, 3, "org Acme Corp");

        // Claude Code replaces the file rather than writing it in place.
        let replacement = home.join(".claude.json.tmp");
        std::fs::write(&replacement, claude_config("Beta Labs")).unwrap();
        std::fs::rename(&replacement, &config).unwrap();
        let lines = wait_hud_line(&mut app, &mut ctx, 3, "org Beta Labs");
        assert!(
            lines.iter().all(|line| !line.contains("private")),
            "{lines:?}"
        );
        app.cmd_agent_hud("info");
        let dump: Vec<String> = app
            .view
            .project()
            .pager
            .as_ref()
            .unwrap()
            .lines
            .iter()
            .map(ToString::to_string)
            .collect();
        assert!(
            dump.iter()
                .any(|line| line.starts_with("organization") && line.ends_with(": Beta Labs")),
            "{dump:?}"
        );
        // The page prints the home it reads, which may be under `/private/tmp`.
        let home = home.display().to_string();
        assert!(
            (dump.iter()).all(|line| !line.replace(&home, "").contains("private")),
            "{dump:?}"
        );
        app.cmd_agent_hud("full");

        std::fs::write(&config, json!({"numStartups": 4}).to_string()).unwrap();
        wait_hud_row(&mut app, &mut ctx, 3, "no org once logged out", |row| {
            row.contains("hooks") && !row.contains("org ")
        });
    });
}

/// A status report from Claude Code's hook that names a credential other
/// than the saved login puts it in the organization's place on the strip and
/// in the dump; one naming the login brings the organization back, and a
/// report that names none leaves the last word standing.
#[test]
fn the_strip_names_another_credential_in_place_of_the_organization() {
    use crate::agent::claude_credential::Credential;
    let _lock = crate::mouse_test_lock();
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let home = tmp.path().join("claude-home");
        let main = transcript(&home);
        append_message(&main, "msg-1", 100);
        std::fs::write(home.join(".claude.json"), claude_config("Acme Corp")).unwrap();
        let mut app = claude_app(tmp.path(), &home, "full");
        let mut ctx = RunCtx::for_test();
        wait_hud_line(&mut app, &mut ctx, 3, "org Acme Corp");

        let report = |app: &mut App, credential| {
            let resp = app.execute_mcp_command(crate::mcp_cmd::McpCommand::ReportStatus {
                pane_id: None,
                pane: None,
                status: "working".into(),
                ttl_ms: None,
                note: None,
                session_id: Some(SESSION.into()),
                claude_home: None,
                claude_credential: credential,
                hook_event: None,
            });
            assert!(matches!(resp, crate::mcp_cmd::McpResponse::Ok { .. }));
        };
        report(&mut app, Some(Credential::ApiKey));
        let lines = wait_hud_line(&mut app, &mut ctx, 3, "auth api key");
        assert!(!lines[3].contains("Acme"), "{lines:?}");
        app.cmd_agent_hud("info");
        let dump: Vec<String> = app
            .view
            .project()
            .pager
            .as_ref()
            .unwrap()
            .lines
            .iter()
            .map(ToString::to_string)
            .collect();
        assert!(
            dump.iter()
                .any(|line| line == "credential (status hook): api key"),
            "{dump:?}"
        );
        app.cmd_agent_hud("full");

        report(&mut app, None);
        wait_hud_line(&mut app, &mut ctx, 3, "auth api key");
        report(&mut app, Some(Credential::Login));
        wait_hud_line(&mut app, &mut ctx, 3, "org Acme Corp");
    });
}

/// A running subagent shows on the full HUD's `agents` row as its type and the
/// tool it runs now, follows it from tool to tool, and once it has finished
/// says so. Its description, prompt and tool input never reach the strip.
#[test]
fn a_running_subagent_shows_its_type_and_the_tool_it_runs() {
    let _lock = crate::mouse_test_lock();
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let home = tmp.path().join("claude-home");
        let main = transcript(&home);
        append_message(&main, "msg-1", 100);
        let mut app = claude_app(tmp.path(), &home, "full");
        let mut ctx = RunCtx::for_test();
        wait_hud_line(&mut app, &mut ctx, 1, " 111 ");

        agent_call(&main, "toolu_a1");
        let dir = subagents_dir(&main);
        subagent_meta(&dir, "a1", "Explore", "toolu_a1", false);
        subagent_calls(&dir, "a1", "toolu_g1", "Grep");
        // The transcript and the subagents are two feeds, each landing on its
        // own: the subagent can show before the `Agent` call is counted.
        wait_hud_row(
            &mut app,
            &mut ctx,
            3,
            "the subagent with its call counted",
            |row| {
                let words: Vec<&str> = row.split_whitespace().collect();
                row.contains("Explore · Grep") && words.windows(2).any(|w| w == ["agents", "1"])
            },
        );

        subagent_result(&dir, "a1", "toolu_g1");
        subagent_calls(&dir, "a1", "toolu_r1", "Read");
        wait_hud_line(&mut app, &mut ctx, 3, "Explore · Read");

        subagent_result(&dir, "a1", "toolu_r1");
        subagent_meta(&dir, "a1", "Explore", "toolu_a1", true);
        agent_result(&main, "toolu_a1", false);
        let lines = wait_hud_line(&mut app, &mut ctx, 3, "Explore · done");
        assert!(
            lines.iter().all(|line| !line.contains("private")),
            "{lines:?}"
        );
    });
}

/// A subagent whose `Agent` call came back as an error ended `failed`.
#[test]
fn a_subagent_whose_call_failed_reads_failed() {
    let _lock = crate::mouse_test_lock();
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let home = tmp.path().join("claude-home");
        let main = transcript(&home);
        append_message(&main, "msg-1", 100);
        agent_call(&main, "toolu_a1");
        let dir = subagents_dir(&main);
        subagent_calls(&dir, "a1", "toolu_b1", "Bash");
        subagent_meta(&dir, "a1", "general-purpose", "toolu_a1", true);
        agent_result(&main, "toolu_a1", true);
        let mut app = claude_app(tmp.path(), &home, "full");
        let mut ctx = RunCtx::for_test();
        wait_hud_line(&mut app, &mut ctx, 3, "general-purpose · failed");
    });
}

/// Past the subagents the row has room to name, it says how many more run, so
/// it never runs off the strip.
#[test]
fn past_what_fits_the_row_counts_the_rest() {
    let _lock = crate::mouse_test_lock();
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let home = tmp.path().join("claude-home");
        let main = transcript(&home);
        append_message(&main, "msg-1", 100);
        let dir = subagents_dir(&main);
        for n in 1..=5 {
            let call = format!("toolu_a{n}");
            agent_call(&main, &call);
            subagent_meta(&dir, &format!("a{n}"), "Explore", &call, false);
            subagent_calls(&dir, &format!("a{n}"), &format!("toolu_g{n}"), "Grep");
        }
        let mut app = claude_app(tmp.path(), &home, "full");
        let mut ctx = RunCtx::for_test();
        let lines = wait_hud_line(&mut app, &mut ctx, 3, " more");
        let named = lines[3].matches("Explore · Grep").count();
        assert!(named >= 1, "{lines:?}");
        assert!(
            lines[3].ends_with(&format!("+{} more", 5 - named)),
            "{lines:?}"
        );
    });
}

/// A subagent that finished over a minute ago has left the row; one still
/// running stays.
#[test]
fn a_subagent_that_ended_a_minute_ago_has_left_the_row() {
    let _lock = crate::mouse_test_lock();
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let home = tmp.path().join("claude-home");
        let main = transcript(&home);
        append_message(&main, "msg-1", 100);
        let dir = subagents_dir(&main);
        agent_call(&main, "toolu_a1");
        subagent_calls(&dir, "a1", "toolu_g1", "Grep");
        subagent_meta(&dir, "a1", "Explore", "toolu_a1", true);
        let two_minutes_ago = std::time::SystemTime::now() - Duration::from_secs(120);
        for name in ["agent-a1.meta.json", "agent-a1.jsonl"] {
            std::fs::File::options()
                .write(true)
                .open(dir.join(name))
                .unwrap()
                .set_modified(two_minutes_ago)
                .unwrap();
        }
        agent_call(&main, "toolu_a2");
        subagent_meta(&dir, "a2", "Plan", "toolu_a2", false);
        subagent_calls(&dir, "a2", "toolu_b2", "Bash");
        let mut app = claude_app(tmp.path(), &home, "full");
        let mut ctx = RunCtx::for_test();
        let lines = wait_hud_line(&mut app, &mut ctx, 3, "Plan · Bash");
        assert!(!lines[3].contains("Explore"), "{lines:?}");
    });
}

/// The compact HUD has no `agents` row; it counts the subagents running, not
/// one that has finished.
#[test]
fn the_compact_hud_counts_the_running_subagents() {
    let _lock = crate::mouse_test_lock();
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let home = tmp.path().join("claude-home");
        let main = transcript(&home);
        append_message(&main, "msg-1", 100);
        let dir = subagents_dir(&main);
        for n in 1..=2 {
            let call = format!("toolu_a{n}");
            agent_call(&main, &call);
            subagent_meta(&dir, &format!("a{n}"), "Explore", &call, false);
            subagent_calls(&dir, &format!("a{n}"), &format!("toolu_g{n}"), "Grep");
        }
        agent_call(&main, "toolu_a3");
        subagent_meta(&dir, "a3", "Plan", "toolu_a3", true);
        let mut app = claude_app(tmp.path(), &home, "compact");
        let mut ctx = RunCtx::for_test();
        wait_hud_line(&mut app, &mut ctx, 1, "subagents 2");
    });
}

#[test]
fn agy_statusline_reports_reach_the_strip_and_the_dump() {
    use crate::agent::agy_statusline::{ARGON_BUCKET, AgyStatusline, AgySubagent, QuotaBucket};
    use crate::agent::claude_statusline::{ContextWindow, Statusline};
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(std::env::current_dir().unwrap());
        app.view.term_size = (200, 32);
        app.state.active_project_mut().config.mouse.capture = false;
        app.state.active_project_mut().pane.pane_height_pct = 50;
        app.state.active_project_mut().pane.agent_hud.agy_home = Some(tmp.path().to_path_buf());
        let tab = agy_entry(&mut app, tmp.path(), Some(SESSION));
        let pane_id = tab.info.id.clone();
        app.runtime.project_mut().pane_tabs = Some(PaneTabs::new(tab));
        app.cmd_agent_hud("full");

        let future_reset = Timestamp::now().as_second() + 2 * 3600;
        app.land_statusline(
            &pane_id,
            Statusline {
                context: Some(ContextWindow {
                    size: 1_048_576,
                    used_percent: Some(18),
                }),
                agy: Some(AgyStatusline {
                    model: Some("Gemini 4 Neon (High)".into()),
                    effort: Some("high".into()),
                    plan_tier: Some("Google AI Pro".into()),
                    approval_mode: Some("auto".into()),
                    quotas: vec![
                        QuotaBucket {
                            key: "gemini-5h".into(),
                            used_percent_x100: 2495,
                            resets_at: Some(future_reset),
                            disabled: false,
                        },
                        QuotaBucket {
                            key: ARGON_BUCKET.into(),
                            used_percent_x100: 6250,
                            resets_at: Some(future_reset + 86_400),
                            disabled: false,
                        },
                    ],
                    subagents: vec![AgySubagent {
                        name: "research".into(),
                        running: true,
                    }],
                    task_count: 1,
                    ..AgyStatusline::default()
                }),
                ..Statusline::default()
            },
        );
        let mut ctx = RunCtx::for_test();
        app.settle_agent_hud(std::time::Instant::now(), &mut ctx);
        let rect = app
            .frame_layout(ratatui::layout::Rect::new(0, 0, 200, 32))
            .agent_hud
            .unwrap();
        let rendered: Vec<String> = app
            .agent_hud_lines(rect)
            .iter()
            .map(ToString::to_string)
            .collect();
        assert!(rendered[0].contains("Gemini 4 Neon (High)"), "{rendered:?}");
        assert!(rendered[1].contains("18%"), "{rendered:?}");
        assert!(rendered[1].contains("5h 25%"), "{rendered:?}");
        assert!(rendered[1].contains("argon 63%"), "{rendered:?}");
        assert!(rendered[3].contains("background 1"), "{rendered:?}");
        assert!(rendered[3].contains("plan Google AI Pro"), "{rendered:?}");
        assert!(rendered[3].contains("research · running"), "{rendered:?}");

        // `:agent hud dump` includes exact 2dp quotas and statusline metadata.
        app.cmd_agent_hud("dump");
        let dump = app
            .view
            .project()
            .pager
            .as_ref()
            .unwrap()
            .lines
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(dump.contains("24.95% used (75.05% left)"), "{dump}");
        assert!(dump.contains("62.50% used (37.50% left)"), "{dump}");
        assert!(dump.contains("plan tier: Google AI Pro"), "{dump}");

        // Visible argon (>=50%) arms a reset window; hidden argon (<50%) does not.
        assert_eq!(app.agent_hud_reset_windows().len(), 2);
        app.land_statusline(
            &pane_id,
            Statusline {
                agy: Some(AgyStatusline {
                    model: Some("Gemini 4 Neon (High)".into()),
                    quotas: vec![
                        QuotaBucket {
                            key: "gemini-5h".into(),
                            used_percent_x100: 2495,
                            resets_at: Some(future_reset),
                            disabled: false,
                        },
                        QuotaBucket {
                            key: ARGON_BUCKET.into(),
                            used_percent_x100: 1000,
                            resets_at: Some(future_reset + 86_400),
                            disabled: false,
                        },
                    ],
                    ..AgyStatusline::default()
                }),
                ..Statusline::default()
            },
        );
        assert_eq!(app.agent_hud_reset_windows().len(), 1);
    });
}

#[test]
fn agy_orchestrator_transcript_step_and_dump_surface_active_model() {
    use crate::agent::agy_statusline::AgyStatusline;
    use crate::agent::claude_statusline::Statusline;

    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(std::env::current_dir().unwrap());
        app.view.term_size = (200, 32);
        app.state.active_project_mut().config.mouse.capture = false;
        app.state.active_project_mut().pane.pane_height_pct = 50;
        app.state.active_project_mut().pane.agent_hud.agy_home = Some(tmp.path().to_path_buf());
        let tab = agy_entry(&mut app, tmp.path(), Some(AGY_SESSION));
        let pane_id = tab.info.id.clone();
        app.runtime.project_mut().pane_tabs = Some(PaneTabs::new(tab));
        app.cmd_agent_hud("full");

        let path = agy_transcript(tmp.path());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "").unwrap();

        app.land_statusline(
            &pane_id,
            Statusline {
                agy: Some(AgyStatusline {
                    model: Some("Orchestrator (Carbon)".into()),
                    ..AgyStatusline::default()
                }),
                ..Statusline::default()
            },
        );
        let mut ctx = RunCtx::for_test();
        let pending = wait_hud_line(&mut app, &mut ctx, 0, "Orchestrator (Carbon)");
        assert!(pending[0].contains("Orchestrator (Carbon)"), "{pending:?}");

        let step = serde_json::json!({
            "type": "PLANNER_RESPONSE",
            "step_index": 1,
            "created_at": "2026-10-14T08:00:01Z",
            "model": "gemini-4-hydrogen-high",
            "input_tokens": 100,
            "cache_read_tokens": 50,
            "output_tokens": 25
        });
        std::fs::write(&path, format!("{step}\n")).unwrap();
        let routed = wait_hud_line(&mut app, &mut ctx, 0, "Orch → exec Hydrogen (High)");
        assert!(
            routed[0].contains("Orch → exec Hydrogen (High)"),
            "{routed:?}"
        );

        app.cmd_agent_hud("dump");
        let dump = app
            .view
            .project()
            .pager
            .as_ref()
            .unwrap()
            .lines
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            dump.contains("orchestrator (Orchestrator (Carbon)): active Gemini 4 Hydrogen (High) [gemini-4-hydrogen-high]; role executor"),
            "{dump}"
        );
        assert!(
            dump.contains("active step model (planner response): gemini-4-hydrogen-high"),
            "{dump}"
        );
    });
}

/// The minutes the agent has run move on with nothing else happening: a frame
/// is asked for as the next one is up, and once (#2795).
#[test]
fn the_minutes_an_agent_has_run_move_on_by_themselves() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = fixture(tmp.path(), tmp.path());
        app.state.active_project_mut().config.pane.agent_hud = Some(AgentHudMode::Compact);
        let started = crate::sysinfo::epoch_secs() - 90;
        let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
        tabs.active_info_mut().spawn_epoch_secs = started;
        follow_the_tab(&mut app);

        let mut ctx = RunCtx::for_test();
        let now = ctx.last_refresh;
        app.settle_agent_hud(now, &mut ctx);
        let due = ctx.scheduler.at(Deadline::AgentHudExpiry);
        let left = due.expect("a wake for the next minute").duration_since(now);
        assert!(left <= Duration::from_secs(30), "{left:?}");

        // As the last look left it, 40 seconds ago, in the minute before.
        let before = Timestamp::from_second(Timestamp::now().as_second() - 40).unwrap();
        app.state.active_project_mut().pane.agent_hud.as_of = Some(before);
        assert!(settle_repaints(&mut app));
        assert!(!settle_repaints(&mut app));
    });
}
