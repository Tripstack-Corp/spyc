//! Pane input execution and tracking of input accepted by the writer queue,
//! key releases for a program that asked for them (#1176) and lines sent to a
//! program held as they are (#2635, `held_lines`). What spyc types for the user
//! is kept from a question here, as it is about to go (`asks`).

pub(super) mod asks;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::effect::clear_blocked_for_input;
use super::key_dispatch::{PaneKeyAction, pane_suspend_key_action};
use super::{App, Effect, Mode, PaneInput, PaneTarget, PromptKind, route};
use crate::keymap::ResolverOutcome;

impl App {
    /// The `SendToPane` executor; child input always passes through `PtyHost`.
    pub(super) fn execute_pane_input(
        &mut self,
        target: PaneTarget,
        mut input: PaneInput,
        on_ok: Option<String>,
        err_prefix: Option<&'static str>,
    ) {
        if matches!(input, PaneInput::Held) {
            return self.send_held_lines();
        }
        let target = self.in_front_or_not(target);
        if self.input_would_answer(&target, &input) {
            return;
        }
        let result = match &target {
            PaneTarget::Active => self.runtime.project_mut().pane_tabs.as_mut().map(|tabs| {
                if let PaneInput::ConfirmedPipe { tab_id, .. } = &input
                    && *tab_id != tabs.active_info().id
                {
                    return Err(anyhow::anyhow!("pipe recipient changed; nothing was sent"));
                }
                // Said to have reached the program, so there must be one (#2498).
                if on_ok.is_some() && program_ended(tabs.active()) {
                    return Err(anyhow::anyhow!("the tab's program has ended"));
                }
                let result = input.send_to(tabs.active_mut());
                if result.is_ok() {
                    let info = tabs.active_info_mut();
                    let recovery = self.state.codex_recovery.get_mut(&info.id);
                    clear_blocked_for_input(info, &input, recovery);
                }
                result
            }),
            PaneTarget::Overlay => {
                let slot = if self.focused_side() == super::state::Side::Right
                    && self.runtime.project().top_overlay_right.is_some()
                {
                    self.runtime.project_mut().top_overlay_right.as_mut()
                } else {
                    self.runtime.project_mut().top_overlay.as_mut()
                };
                slot.map(|overlay| input.send_to(overlay))
            }
            PaneTarget::Tab(id) => self.send_to_tab(id, &mut input, on_ok.is_some()),
        };
        match result {
            Some(Ok(())) => {
                if matches!(target, PaneTarget::Active) {
                    if self.view.show_activity {
                        self.view.pane_send_at = Some(std::time::Instant::now());
                    }
                    self.track_accepted_pane_input(&input);
                }
                if let Some(message) = on_ok {
                    let held = self.held_as_sent(&target);
                    self.state.flash_info(held.unwrap_or(message));
                } else if matches!(target, PaneTarget::Active) {
                    self.say_held_without_room();
                }
            }
            Some(Err(error)) => {
                self.state.flash_error(format!(
                    "{}: {error:#}",
                    err_prefix.unwrap_or(
                        "couldn't send to \
                         the tab"
                    )
                ));
            }
            None => {}
        }
    }

    /// `target`, as the active one when it is the tab in front.
    fn in_front_or_not(&self, target: PaneTarget) -> PaneTarget {
        let tabs = self.runtime.project().pane_tabs.as_ref();
        match target {
            PaneTarget::Tab(id) if tabs.is_some_and(|t| t.active_info().id == id) => {
                PaneTarget::Active
            }
            target => target,
        }
    }

    /// Deliver `input` to the tab `id`, which isn't in front; `None` when it has
    /// gone. What is `said` to have reached its program needs one.
    fn send_to_tab(
        &mut self,
        id: &str,
        input: &mut PaneInput,
        said: bool,
    ) -> Option<anyhow::Result<()>> {
        let mut tabs = (self.runtime.every_tab_set_mut()).flat_map(|(_, tabs)| tabs.tabs_mut());
        let entry = tabs.find(|entry| entry.info.id == id)?;
        if said && program_ended(&entry.pane) {
            return Some(Err(anyhow::anyhow!("the tab's program has ended")));
        }
        let result = input.send_to(&mut entry.pane);
        if result.is_ok() {
            let recovery = self.state.codex_recovery.get_mut(id);
            clear_blocked_for_input(&mut entry.info, input, recovery);
        }
        Some(result)
    }

    /// What to say of input just sent to `target` that its program hasn't got
    /// yet, held behind lines that wait or till the program is ready.
    fn held_as_sent(&self, target: &PaneTarget) -> Option<String> {
        let tabs = self.runtime.project().pane_tabs.as_ref();
        let pane = tabs.filter(|_| matches!(target, PaneTarget::Active))?;
        if let Some(held) = pane.active().lines_held() {
            return Some(format!("held for the tab's program, {held} in all"));
        }
        let holds = pane.active().holds_input();
        holds.then(|| "held for the tab's program".into())
    }

    /// A key let go goes where its press would have: to the pane in front, for
    /// a program that asked for releases (kitty flag 2); anywhere else it is
    /// dropped. `Pane::send_key` drops it for a program that didn't ask.
    pub(super) fn handle_key_release(&mut self, key: KeyEvent) -> Vec<Effect> {
        if self.held_answer_let_go(key) {
            return Vec::new();
        }
        // The last key of a chord that just focused the pane is spyc's.
        let chords = (self.view.focus_chord_completed).is_some_and(|(_, code)| code == key.code);
        if chords {
            self.view.focus_chord_completed = None;
        }
        // A key whose press spyc took: a pane chord's keys, a binding's. The chord's
        // is noted here too, and this release is the only one it has.
        let took = self.view.keys_spyc_took.iter().position(|c| *c == key.code);
        if let Some(at) = took {
            self.view.keys_spyc_took.remove(at);
        }
        if chords || took.is_some() {
            return Vec::new();
        }
        let target = match route::route_input(self.route_snapshot(), route::InputKind::Key(key)) {
            route::InputSink::BottomPane => {
                let (is_shell, suspended) = self.active_tab_shell_and_suspended();
                if pane_suspend_key_action(key, is_shell, suspended) != PaneKeyAction::Forward {
                    return Vec::new();
                }
                PaneTarget::Active
            }
            route::InputSink::OverlayPty => PaneTarget::Overlay,
            _ => return Vec::new(),
        };
        vec![Effect::SendToPane {
            target,
            input: PaneInput::KeyRelease(key),
            on_ok: None,
            err_prefix: None,
        }]
    }

    /// Feed `key` to the resolver, noting it as spyc's when the resolver takes
    /// it (an action, a binding, a chord's prefix): its release is spyc's too.
    pub(super) fn feed_resolver_noting(&mut self, key: KeyEvent) -> ResolverOutcome {
        let outcome = self.state.feed_resolver(key);
        if matches!(
            outcome,
            ResolverOutcome::Action(_) | ResolverOutcome::User(_) | ResolverOutcome::Pending
        ) {
            self.took_key(key.code);
        }
        outcome
    }

    /// Note a key whose press spyc took, while a program wants releases: its
    /// release is spyc's too. A few at most, the oldest dropped: a release
    /// the terminal never sends can't hold one for ever.
    pub(super) fn took_key(&mut self, code: KeyCode) {
        const HELD: usize = 8;
        if !self.key_releases_wanted() || self.view.keys_spyc_took.contains(&code) {
            return;
        }
        if self.view.keys_spyc_took.len() == HELD {
            self.view.keys_spyc_took.remove(0);
        }
        self.view.keys_spyc_took.push(code);
    }

    /// Whether the active tab or an open top overlay holds a program that
    /// asked for key repeats and releases, whatever has focus; or spyc wants
    /// them itself, to tell the answer to its question from that key held
    /// (`key_dispatch/held_answer.rs`), or the `^c` that stopped `^d`'s wait
    /// (`detach/at_work.rs`).
    pub(super) fn key_releases_wanted(&self) -> bool {
        if self.asks_to_connect()
            || self.view.held_answer.is_some()
            || self.a_held_key_may_stop_it()
        {
            return true;
        }
        let project = self.runtime.project();
        let tab = project
            .pane_tabs
            .as_ref()
            .map(crate::pane::tabs::PaneTabs::active);
        let overlays = [&project.top_overlay, &project.top_overlay_right];
        tab.into_iter()
            .chain(overlays.into_iter().flatten())
            .any(|pane| pane.kitty_keyboard_flags() & KITTY_REPORT_EVENT_TYPES != 0)
    }

    /// The `SetKeyEventTypes` executor. The terminal records the new state only
    /// on success, as `SetMouseMode`'s does, so a failed write is retried.
    pub(super) fn set_key_event_types(&mut self, terminal: &mut crate::Tui, on: bool) {
        if let Err(e) = crate::terminal::set_key_event_types(terminal, on) {
            self.state
                .flash_error(format!("keys: could not set key reports: {e:#}"));
        }
    }

    /// Reconcile the terminal's key repeat and release reports with whether a
    /// program wants them; emits nothing when they agree. With none wanting
    /// them, the keys spyc took are forgotten: the terminal reports no
    /// release, so one noted would only swallow a later release of that key,
    /// pressed for a program that asked again.
    pub(super) fn settle_key_event_types(&mut self) -> Vec<Effect> {
        let wanted = self.key_releases_wanted();
        if !wanted {
            self.view.keys_spyc_took.clear();
        }
        key_event_types_change(
            crate::terminal::keyboard_enhancement_supported(),
            crate::terminal::key_event_types_on(),
            wanted,
        )
        .into_iter()
        .map(|on| Effect::SetKeyEventTypes { on })
        .collect()
    }

    fn track_accepted_pane_input(&mut self, input: &PaneInput) {
        match input {
            PaneInput::Paste { text } => {
                self.state
                    .active_project_mut()
                    .pane
                    .pane_prompt_buf
                    .push_str(text);
            }
            PaneInput::Key(key) => match key.code {
                KeyCode::Enter => {
                    let trimmed = super::util::strip_ansi_escapes(
                        &self.state.active_project().pane.pane_prompt_buf,
                    );
                    if !trimmed.is_empty() {
                        self.state.active_project_mut().pane.last_pane_prompt = Some(trimmed);
                    }
                    self.state.active_project_mut().pane.pane_prompt_buf.clear();
                    // With a modifier it is a new line (`encode_key`), which
                    // sends nothing.
                    if key.modifiers.is_empty() {
                        self.clear_pending_images_for_active_tab();
                    }
                }
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.state.active_project_mut().pane.pane_prompt_buf.clear();
                }
                KeyCode::Backspace => {
                    self.state.active_project_mut().pane.pane_prompt_buf.pop();
                }
                KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.state.active_project_mut().pane.pane_prompt_buf.push(c);
                }
                _ => {}
            },
            _ => {}
        }
    }

    pub(super) fn handle_pipe_confirm_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let Mode::Prompting(prompt) = std::mem::replace(&mut self.state.mode, Mode::Normal) else {
            return Vec::new();
        };
        let PromptKind::PipeConfirm {
            payload,
            tab_id,
            on_ok,
        } = prompt.kind
        else {
            return Vec::new();
        };
        if !matches!(key.code, KeyCode::Char('y' | 'Y'))
            || !key.modifiers.difference(KeyModifiers::SHIFT).is_empty()
        {
            self.state.flash_info("pipe cancelled; nothing was sent");
            return Vec::new();
        }
        vec![Effect::SendToPane {
            target: PaneTarget::Active,
            input: PaneInput::ConfirmedPipe {
                bytes: payload,
                tab_id,
            },
            on_ok: Some(on_ok.into()),
            err_prefix: Some("couldn't send to the tab"),
        }]
    }
}

/// Whether `pane`'s program has exited, rather than its connection to it.
fn program_ended(pane: &crate::pane::Pane) -> bool {
    use crate::pane::pty_host::ProgramEnd;
    (pane.exit_status()).is_some_and(|s| !matches!(ProgramEnd::of(s), ProgramEnd::Lost(_)))
}

/// The key event reports to set, given whether the terminal speaks the kitty
/// keyboard protocol, whether it reports them now and whether a program wants
/// them; `None` when nothing changes.
fn key_event_types_change(supported: bool, on: bool, wanted: bool) -> Option<bool> {
    let want = supported && wanted;
    (want != on).then_some(want)
}

/// Kitty keyboard flag 2: report key repeats and releases.
const KITTY_REPORT_EVENT_TYPES: u8 = 2;

#[cfg(test)]
mod tests {
    use super::*;

    /// Repeats and releases are asked of the terminal only while a program
    /// wants them, and never of a terminal without the kitty protocol.
    #[test]
    fn key_reports_follow_a_program_that_wants_them() {
        let cases = [
            ((true, false, true), Some(true)),
            ((true, true, false), Some(false)),
            ((true, true, true), None),
            ((true, false, false), None),
            ((false, false, true), None),
        ];
        for ((supported, on, wanted), change) in cases {
            assert_eq!(
                key_event_types_change(supported, on, wanted),
                change,
                "supported={supported} on={on} wanted={wanted}"
            );
        }
    }
    use crate::app::file_ops::FileOutcome;
    use crate::pane::jar::test_dir::TestDir;
    use std::time::{Duration, Instant};

    fn test_pane(dir: &TestDir) -> App {
        let mut app = App::test_app_in_jars(dir.to_path_buf(), dir);
        assert!(app.open_landed_tab_in("cat", dir));
        app
    }

    fn apply_pipe(app: &mut App, payload: Vec<u8>) -> Vec<Effect> {
        app.runtime.file_results.land((
            app.state.active,
            FileOutcome::PipedContent {
                payload,
                count: 1,
                skipped: 0,
            },
        ));
        app.apply_file_outcomes().1
    }

    fn execute(app: &mut App, effects: Vec<Effect>) {
        for effect in effects {
            let Effect::SendToPane {
                target,
                input,
                on_ok,
                err_prefix,
            } = effect
            else {
                panic!("expected input effect");
            };
            app.execute_pane_input(target, input, on_ok, err_prefix);
        }
    }

    #[test]
    fn large_file_pipes_require_confirmation_and_cancel_sends_nothing() {
        let tmp = TestDir::new("js");
        crate::state::with_state_root(tmp.path(), || {
            let mut app = test_pane(&tmp);
            for key in [KeyCode::Enter, KeyCode::Esc, KeyCode::Char('n')] {
                assert!(
                    apply_pipe(
                        &mut app,
                        vec![b'x'; crate::pane::pty_host::MAX_INPUT_BYTES + 1]
                    )
                    .is_empty()
                );
                assert!(
                    matches!(&app.state.mode, Mode::Prompting(p) if matches!(p.kind, PromptKind::PipeConfirm { .. }) && p.prefix.contains("MiB"))
                );
                let effects = app
                    .handle_key(KeyEvent::new(key, KeyModifiers::NONE))
                    .unwrap();
                assert!(effects.is_empty());
                assert_eq!(app.flash_text(), Some("pipe cancelled; nothing was sent"));
            }
        });
    }

    #[test]
    fn confirmed_pipe_refuses_a_changed_recipient() {
        let tmp = TestDir::new("js");
        crate::state::with_state_root(tmp.path(), || {
            let mut app = test_pane(&tmp);
            assert!(
                apply_pipe(
                    &mut app,
                    vec![b'x'; crate::pane::pty_host::MAX_INPUT_BYTES + 1]
                )
                .is_empty()
            );
            let effects = app
                .handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE))
                .unwrap();
            // Another MCP caller can change the active recipient despite a modal prompt.
            assert!(app.open_landed_tab_in("cat", tmp.path()));
            execute(&mut app, effects);
            assert!(app.flash_text().unwrap().contains("recipient changed"));
        });
    }

    /// Input given to a program that never reads (`tail` reads its file alone)
    /// doesn't wait for it: as the call returns the program runs on and every
    /// byte is still queued. Its jar stands still meanwhile, or it would take
    /// them all, sooner or later, for the program. A call that did wait would
    /// never return, so the hang guard ends the two under it.
    #[cfg(unix)]
    #[test]
    fn a_non_reading_real_pty_keeps_input_responsive_and_rejection_keeps_attention() {
        let tmp = TestDir::new("js");
        crate::state::with_state_root(tmp.path(), || {
            let mut app = crate::app::harness_tests::jar_start::jar_app(
                tmp.path(),
                crate::pane::jar::test_dir::built_jar(),
                crate::pane::jar::place::HOLD,
            );
            assert!(app.open_landed_tab_in(
                "/bin/sh -c 'stty raw -echo; printf NON_READING_READY; exec tail -f /dev/null'",
                tmp.path()
            ));
            crate::patience::until(
                "the program to have its terminal raw",
                Duration::from_millis(10),
                || {
                    let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
                    tabs.active_mut().drain_output();
                    let lines = tabs.active_mut().visible_lines();
                    lines.iter().any(|line| line.contains("NON_READING_READY"))
                },
            );
            let tabs = app.runtime.project().pane_tabs.as_ref().unwrap();
            let host = &tabs.active().host;
            let pid = host.process_id().unwrap();
            let jar = host.jar_facts().process.expect("its jar").pid;
            let [program, jar] =
                [pid, jar].map(|p| rustix::process::Pid::from_raw(p.cast_signed()).unwrap());
            crate::test_jars::signal_program(jar, rustix::process::Signal::STOP);
            let goes_on = std::mem::DropGuard::new((), |()| {
                crate::test_jars::signal_program(jar, rustix::process::Signal::CONT);
            });
            crate::patience::until("its jar to stand still", Duration::from_millis(5), || {
                crate::proc_group::has_stopped(host.jar_facts().process.unwrap().pid)
            });
            let all_returned = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let returned = std::mem::DropGuard::new(std::sync::Arc::clone(&all_returned), |all| {
                all.store(true, std::sync::atomic::Ordering::Release);
            });
            let guard = std::thread::spawn(move || {
                let _frees_the_call = std::mem::DropGuard::new((), |()| {
                    if std::thread::panicking() {
                        let kill = rustix::process::Signal::KILL;
                        crate::test_jars::signal_program(program, kill);
                        crate::test_jars::signal_program(jar, kill);
                    }
                });
                crate::patience::until(
                    "input to a program that reads none to return",
                    Duration::from_millis(10),
                    || all_returned.load(std::sync::atomic::Ordering::Acquire),
                );
            });
            app.execute_pane_input(
                PaneTarget::Active,
                PaneInput::Bytes(vec![b'x'; crate::pane::pty_host::MAX_INPUT_BYTES]),
                None,
                None,
            );
            let tabs = app.runtime.project().pane_tabs.as_ref().unwrap();
            let queued = tabs.active().host.input_queued();
            assert!(
                crate::running::runs(pid),
                "the call returned once the program had ended"
            );
            assert_eq!(
                queued,
                crate::pane::pty_host::MAX_INPUT_BYTES,
                "the call returned once its bytes had gone"
            );
            let now = Instant::now();
            {
                let info = app
                    .runtime
                    .project_mut()
                    .pane_tabs
                    .as_mut()
                    .unwrap()
                    .active_info_mut();
                info.command = "codex".into();
                info.reported = Some(crate::pane::ReportedStatus::new(
                    crate::pane::AgentActivity::Blocked,
                    now,
                    now + Duration::from_secs(60),
                ));
            }
            app.runtime
                .project_mut()
                .pane_tabs
                .as_mut()
                .unwrap()
                .active_info_mut()
                .reported
                .as_mut()
                .unwrap()
                .status = crate::pane::AgentActivity::Working;
            app.execute_pane_input(
                PaneTarget::Active,
                PaneInput::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
                None,
                None,
            );
            assert_eq!(
                app.runtime
                    .project()
                    .pane_tabs
                    .as_ref()
                    .unwrap()
                    .active_info()
                    .reported
                    .clone()
                    .unwrap()
                    .status,
                crate::pane::AgentActivity::Working,
                "rejected interrupt input cannot retire a working report"
            );
            assert!(app.flash_text().unwrap().contains("queue full"));
            app.runtime
                .project_mut()
                .pane_tabs
                .as_mut()
                .unwrap()
                .active_info_mut()
                .reported
                .as_mut()
                .unwrap()
                .status = crate::pane::AgentActivity::Blocked;
            app.state.active_project_mut().pane.pane_prompt_buf = "accepted".into();
            app.set_pane_focus(true);
            let paste = app.handle_paste("rejected paste".into());
            execute(&mut app, paste);
            assert_eq!(app.state.active_project().pane.pane_prompt_buf, "accepted");
            assert!(app.flash_text().unwrap().contains("queue full"));
            let enter = app
                .handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
                .unwrap();
            execute(&mut app, enter);
            assert_eq!(
                app.runtime
                    .project()
                    .pane_tabs
                    .as_ref()
                    .unwrap()
                    .active_info()
                    .reported
                    .clone()
                    .unwrap()
                    .status,
                crate::pane::AgentActivity::Blocked
            );
            assert_eq!(app.state.active_project().pane.pane_prompt_buf, "accepted");
            assert!(app.state.active_project().pane.last_pane_prompt.is_none());
            drop(goes_on);
            drop(returned);
            guard.join().expect("no input waited for the program");
            let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
            tabs.active_mut()
                .shutdown_reporting(Duration::from_millis(500), || {});
        });
    }

    #[cfg(unix)]
    #[test]
    fn a_confirmed_file_over_the_limit_arrives_complete_with_its_paste_envelope() {
        let tmp = TestDir::new("js");
        crate::state::with_state_root(tmp.path(), || {
            let source = tmp.path().join("large.txt");
            let received = tmp.path().join("received.txt");
            std::fs::write(
                &source,
                vec![b'x'; crate::pane::pty_host::MAX_INPUT_BYTES + 1],
            )
            .unwrap();
            let script = tmp.path().join("reader.sh");
            std::fs::write(
                &script,
                format!(
                    "stty raw -echo\nprintf READER_READY\nexec cat > '{}'\n",
                    received.display()
                ),
            )
            .unwrap();
            let mut app = App::test_app_in_jars(tmp.path().to_path_buf(), &tmp);
            assert!(app.open_landed_tab_in(&format!("/bin/sh '{}'", script.display()), tmp.path()));
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let pane = app
                    .runtime
                    .project_mut()
                    .pane_tabs
                    .as_mut()
                    .unwrap()
                    .active_mut();
                pane.drain_output();
                if pane
                    .visible_lines()
                    .iter()
                    .any(|line| line.contains("READER_READY"))
                {
                    break;
                }
                assert!(Instant::now() < deadline, "test reader never started");
                std::thread::sleep(Duration::from_millis(10));
            }
            let outcome =
                crate::app::file_ops::run_file_op(crate::app::file_ops::FileOp::PipeContent {
                    use_inventory: false,
                    inventory_ids: vec![],
                    paths: vec![source],
                });
            let FileOutcome::PipedContent { payload, .. } = &outcome else {
                panic!("pipe outcome");
            };
            let expected = payload.clone();
            let origin = app.state.active;
            app.runtime.file_results.land((origin, outcome));
            assert!(app.apply_file_outcomes().1.is_empty());
            assert!(!received.exists() || std::fs::metadata(&received).unwrap().len() == 0);
            let effects = app
                .handle_key(KeyEvent::new(KeyCode::Char('Y'), KeyModifiers::SHIFT))
                .unwrap();
            execute(&mut app, effects);
            assert_eq!(app.flash_text(), Some("sent 1 file to the tab"));
            // A pty moves the payload about a kilobyte per handoff, so its rate
            // is whatever CPU contention allows: guard on progress, not total
            // time. Delivery that stops is the failure.
            let (mut got, mut progressed) = (0, Instant::now());
            while got < expected.len() as u64 {
                let now = std::fs::metadata(&received).map_or(0, |m| m.len());
                if now > got {
                    (got, progressed) = (now, Instant::now());
                }
                assert!(
                    progressed.elapsed() < Duration::from_secs(10),
                    "large pipe stalled at {got} of {} bytes",
                    expected.len()
                );
                std::thread::sleep(Duration::from_millis(10));
            }
            assert_eq!(std::fs::read(received).unwrap(), expected);
            assert!(expected.starts_with(b"\x1b[200~[file: "));
            assert!(expected.ends_with(b"\x1b[201~"));
        });
    }

    #[test]
    fn accepted_input_commits_prompt_replay_only_after_delivery() {
        let tmp = TestDir::new("js");
        crate::state::with_state_root(tmp.path(), || {
            let mut app = test_pane(&tmp);
            app.set_pane_focus(true);
            let paste = app.handle_paste("hello".into());
            assert_eq!(app.state.active_project().pane.pane_prompt_buf, "");
            execute(&mut app, paste);
            assert_eq!(app.state.active_project().pane.pane_prompt_buf, "hello");
            let enter = app
                .handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
                .unwrap();
            assert_eq!(app.state.active_project().pane.pane_prompt_buf, "hello");
            execute(&mut app, enter);
            assert_eq!(app.state.active_project().pane.pane_prompt_buf, "");
            assert_eq!(
                app.state.active_project().pane.last_pane_prompt.as_deref(),
                Some("hello")
            );
        });
    }

    #[test]
    fn send_effect_uses_the_tested_input_executor() {
        // Pin the production seam exercised by the real-PTY regression.
        let source = crate::guard_support::production_half(include_str!("effect/executor.rs"));
        assert!(source.contains("self.execute_pane_input(target, input, on_ok, err_prefix)"));
    }
}
