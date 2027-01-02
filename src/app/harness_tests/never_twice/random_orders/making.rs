//! How each move is made: the key's or the command's own entry into the `App`,
//! and for what befalls a jar or a program, the signal.

use super::super::super::{jar_paste, jar_signals, projects_open};
use super::super::*;
use super::moves::Move::{self, *};
use super::world::{Kind, Owed, Typed, World, entry_slot, roll, wait};
use crate::app::detach::SavedReleased;
use crate::handover_fault::Point;
use crate::mcp_cmd::{McpResponse, ReleaseAnswer};
use crate::pane::tabs::PendingResumeSend;
use rustix::process::{Pid, Signal, kill_process};
use std::sync::Arc;
use std::sync::atomic::Ordering;

fn kill(pid: i32) {
    let _ = kill_process(Pid::from_raw(pid).unwrap(), Signal::KILL);
    wait("what was killed to have gone", || !runs(pid));
}

impl World {
    pub fn make(&mut self, mv: Move) {
        match mv {
            Open => self.open(Kind::Plain),
            OpenStubborn => self.open(Kind::Stubborn),
            OpenClaude => self.open(Kind::Claude),
            OpenFails => self.with_no_place(|w| w.open(Kind::Plain)),
            Type => self.type_word(false),
            Paste => self.type_word(true),
            CtrlZ => {
                self.keys([KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL)]);
                self.signals_arrive();
            }
            Exits => self.exits(),
            Restart => self.restart('y'),
            RestartNo => self.restart('n'),
            RestartFails => self.restart_with_no_jar(),
            RestartRefused => self.restart_refused(),
            RestartWithThreads(left) => {
                crate::threads::with_threads(left, || self.restart('y'));
                self.settle();
            }
            RestartStops => self.restart_that_stops(),
            RestartJarDies => self.restart_whose_jar_dies(),
            ResumeTyped => self.resume_typed(),
            Close => self.close('y'),
            CloseNo => self.close('n'),
            NextTab => jar_start::tabs(self.app()).next(),
            ToTask => {
                self.app().demote_pane_to_task();
                self.answer('y');
                self.over_once_gone();
            }
            ToPane => {
                self.app().promote_task_to_pane(None);
                self.signals_arrive();
            }
            TaskAndBack => self.task_and_back(false),
            TaskAndBackOverACrash => self.task_and_back(true),
            Pause | Resume => {
                let app = self.app();
                let fx = match mv {
                    Pause => app.pause_task(None),
                    _ => app.resume_task(None),
                };
                jar_signals::run(app, fx);
                self.signals_arrive();
            }
            Fg => {
                self.app().foreground_task(None);
                self.signals_arrive();
            }
            Bg => self.app().background_capture(),
            NextProject => self.next_project(),
            CloseProject => self.close_project(),
            Reopen => self.reopen(),
            Detach => self.detach(),
            Upgrade => self.upgrade(),
            DetachTab => self.detach_tab(),
            Attach => self.attach(),
            SwitchSpyc => std::mem::swap(&mut self.app, &mut self.other),
            Hold => {
                std::fs::write(self.dir.join("gate"), "").unwrap();
                self.held = true;
            }
            Release => self.release(),
            LateStart => self.next_start_is_late(),
            Lapse => self.lapse(),
            SpycKilled => self.killed_and_restored(),
            Copied => self.copy = Some(self.copied()),
            CopiedAgain => self.third = Some(self.copied()),
            CopyRestored => self.killed_and_copy_restored(),
            JarKilled => self.jar_killed(),
            Killed => {
                let slot = self.front().expect("a tab").slot;
                // One that a restart ends may have gone since `can` saw it run.
                if let Some(pid) = self.slots[slot].runs() {
                    kill(pid);
                    self.unseen = true;
                }
            }
        }
    }

    fn open(&mut self, kind: Kind) {
        let command = self.new_program(kind);
        let app = self.app();
        let cwd = app.state.cur_real_dir().to_path_buf();
        assert!(app.open_pane_tab_in(&command, &cwd), "the tab opens");
    }

    /// `f` and what it starts, while no jar has a place.
    fn with_no_place(&mut self, f: impl FnOnce(&mut Self)) {
        let nowhere = vec![self.dir.join("missing").join("spyc")];
        let place = self.app().runtime.jar_place.as_mut().unwrap();
        let dirs = std::mem::replace(&mut place.dirs, nowhere);
        f(self);
        self.settle();
        self.app().runtime.jar_place.as_mut().unwrap().dirs = dirs;
    }

    /// Type `keys` at the pane: whether spyc said something of one.
    fn keys(&mut self, keys: impl IntoIterator<Item = KeyEvent>) -> bool {
        let app = self.app();
        app.clear_pager();
        app.set_pane_focus(true);
        app.snapshot_pane_routing();
        let mut said = false;
        for key in keys {
            let fx = app.handle_key(key).unwrap();
            jar_signals::run(app, fx);
            said |= app.flash_text().is_some();
        }
        said
    }

    fn line(&mut self, line: &str) -> bool {
        let codes = line.chars().map(KeyCode::Char).chain([KeyCode::Enter]);
        self.keys(codes.map(KeyEvent::from))
    }

    fn type_word(&mut self, paste: bool) {
        let front = self.front().expect("a tab");
        let word = self.word();
        let told = if paste {
            let app = self.app();
            app.clear_pager();
            jar_paste::paste(app, &format!("{word}\n"));
            app.flash_text().is_some()
        } else {
            self.line(&word)
        };
        let slot = &mut self.slots[front.slot];
        // Held for the program that starts, if one does; for one this spyc had
        // and takes back, it is there to read them.
        let start = slot.starts().len();
        let starts = front.starting && (!slot.landed || slot.may > start || slot.runs().is_none());
        slot.typed.push(Typed {
            word,
            owed: if told || starts {
                Owed::AtMostOnce
            } else {
                Owed::Read
            },
            start,
            on_its_way: true,
        });
    }

    fn word(&mut self) -> String {
        self.words += 1;
        format!("w{}", self.words)
    }

    /// Type a line of the runner's own into the tab of `slot`, wherever it is,
    /// to be read after all that was typed before it.
    pub fn fence(&mut self, slot: usize) {
        let word = self.word();
        let tabs = self.app.iter_mut().chain(&mut self.other);
        let entry = tabs
            .flat_map(|a| a.runtime.every_tab_set_mut())
            .flat_map(|(_, t)| t.tabs_mut())
            .find(|e| entry_slot(e) == Some(slot))
            .expect("the slot's tab");
        entry
            .pane
            .send_bytes(format!("{word}\r").as_bytes())
            .unwrap();
        let slot = &mut self.slots[slot];
        slot.typed.push(Typed {
            word,
            owed: Owed::Read,
            start: slot.starts().len(),
            on_its_way: true,
        });
    }

    fn exits(&mut self) {
        let slot = self.front().expect("a tab").slot;
        let pid = self.slots[slot].runs().expect("it runs");
        self.other_input = true;
        if !self.line("exit") {
            wait(
                "the program to read `exit`, or its terminal to close",
                || {
                    !runs(pid)
                        || (self.app().runtime.project().pane_tabs.as_ref())
                            .is_none_or(|t| t.active().host.closed_atomic.load(Ordering::Acquire))
                },
            );
        }
        self.unseen = true;
    }

    /// Answer the question that is up, when one is.
    fn answer(&mut self, c: char) -> bool {
        let app = self.app();
        if !matches!(app.state.mode, Mode::Prompting(_)) {
            return false;
        }
        // A task in front has the keys till `^z`, and the pager a finished one
        // is read in keeps them.
        app.background_capture();
        app.clear_pager();
        // Read once a frame has shown the question.
        let read = app.runtime.inputs_read.load(Ordering::SeqCst);
        app.note_frame_drawn(read);
        app.runtime.inputs_read.fetch_add(1, Ordering::SeqCst);
        app.runtime.inputs_handled = read + 1;
        let fx = app.handle_key(key(c)).unwrap();
        jar_signals::run(app, fx);
        assert!(
            matches!(app.state.mode, Mode::Normal),
            "the question stays: {:?}",
            app.question_up()
        );
        true
    }

    fn restart(&mut self, answer: char) {
        let n = self.front().expect("a tab").slot;
        self.app().restart_active_tab();
        if !self.answer(answer) || answer == 'y' {
            let slot = &mut self.slots[n];
            slot.landed = false;
            slot.may = slot.may.max(slot.starts().len()) + 1;
            slot.over = None;
        }
    }

    /// `spyc-jar` has gone, which nothing looks for before the program ends.
    fn restart_with_no_jar(&mut self) {
        let missing = self.dir.join("no-such-jar");
        let place = self.app().runtime.jar_place.as_mut().unwrap();
        let binary = std::mem::replace(&mut place.binary, missing);
        self.restart('y');
        self.settle();
        self.app().runtime.jar_place.as_mut().unwrap().binary = binary;
    }

    fn restart_refused(&mut self) {
        let front = self.front().expect("a tab");
        let n = front.slot;
        let slot = &self.slots[n];
        let (may, landed, over) = (slot.may, slot.landed, slot.over);
        let ran = slot.runs().filter(|_| !front.starting && !front.closed);
        self.with_no_place(|w| w.restart('y'));
        if let Some(pid) = ran {
            assert!(runs(pid), "a refused restart ended slot {n}'s program");
            let slot = &mut self.slots[n];
            (slot.may, slot.landed, slot.over) = (may, landed, over);
        }
    }

    fn restart_that_stops(&mut self) {
        let n = self.front().expect("a tab").slot;
        let program = format!("{}/", self.slots[n].dir.display());
        crate::pane::launch::stops::ask(&program);
        self.restart('y');
        self.settle();
        if crate::pane::launch::stops::made(&program) {
            // One that ended before it noted its start is known by the tab alone.
            let tab = jar_start::tabs(self.app()).active();
            let told = (tab.host.forget.left_to_end()).and_then(|left| left.program);
            let slot = &self.slots[n];
            wait(
                "the program told to end, and what it left, to have gone",
                || {
                    slot.runs().is_none()
                        && told.is_none_or(|p| {
                            (crate::proc_group::left_of_exactly(p.pid, p.started, p.exact).pids)
                                .is_empty()
                        })
                },
            );
        }
    }

    fn restart_whose_jar_dies(&mut self) {
        let n = self.front().expect("a tab").slot;
        let socket = self.active_socket();
        // It ends by itself as its program does.
        let Some(jar) = jar_says(&socket, "pid") else {
            return;
        };
        let jar: i32 = jar.parse().unwrap();
        self.app().restart_active_tab();
        if !restart_asked(self.app()) {
            return;
        }
        let at = self.dir.join("signal-looked");
        fifo(&at);
        self.answer('y');
        let holding = reached(&at);
        let slot = &mut self.slots[n];
        slot.may += 1;
        slot.over = None;
        killed_holding(Pid::from_raw(jar).unwrap(), holding);
        self.outlives_its_jar(n);
    }

    /// Slot `n`'s jar was killed: its program has the hangup, and runs on if it
    /// ignores that. macOS wakes no stopped program for it, so one runs on there
    /// until it is continued or killed.
    fn outlives_its_jar(&mut self, n: usize) {
        let slot = &mut self.slots[n];
        let Some(pid) = slot.runs() else { return };
        if slot.kind == Kind::Stubborn {
            slot.outlived = Some(pid);
        } else if cfg!(target_os = "macos") && stopped(Pid::from_raw(pid).unwrap()) {
            slot.outlived = Some(pid);
            self.slept_on += 1;
        } else {
            wait("the hangup to end the program", || !runs(pid));
        }
    }

    fn active_socket(&mut self) -> PathBuf {
        let tab = jar_start::tabs(self.app()).active();
        tab.jar_socket().expect("a tab in a jar").to_path_buf()
    }

    /// The tab made a task, and the last task a tab again. A spyc `killed` in
    /// between has saved the task, whose record doesn't say which tab it was.
    fn task_and_back(&mut self, killed: bool) {
        self.make(ToTask);
        self.settle();
        if killed {
            self.save();
            self.killed_and_restored();
            self.settle();
            // `SpycKilled` by itself looks at the tabs that came back.
            self.same = None;
        }
        self.make(ToPane);
    }

    fn resume_typed(&mut self) {
        let n = self.front().expect("a tab").slot;
        self.other_input = true;
        while let Some(
            PendingResumeSend::Text { after, .. } | PendingResumeSend::Enter { after, .. },
        ) = &jar_start::tabs(self.app())
            .active_info()
            .pending_resume_send
        {
            let due = *after;
            self.app().send_pending_resumes(due);
        }
        self.fence(n);
    }

    fn close(&mut self, answer: char) {
        self.app().close_active_tab();
        self.answer(answer);
        self.over_once_gone();
    }

    /// A tab the user closed is over: it starts nothing more.
    fn over_once_gone(&mut self) {
        let mut named = Vec::new();
        for app in self.app.iter().chain(&self.other) {
            let roll = roll(app);
            named.extend(roll.projects.concat());
            named.extend(roll.tasks);
        }
        for (n, slot) in self.slots.iter_mut().enumerate() {
            if !named.contains(&n) && slot.over.is_none() {
                slot.over = Some(slot.may);
            }
        }
    }

    /// Until each program has had the signal spyc says it sent it.
    fn signals_arrive(&self) {
        let app = self.app.as_ref().expect("a spyc");
        if app.flash_text().is_some_and(|said| said.contains("failed")) {
            return;
        }
        let tabs = (app.runtime.every_tab_set())
            .flat_map(|(_, t)| t.tabs())
            .filter(|e| !e.pane.starting() && !e.pane.is_closed())
            .filter_map(|e| Some((entry_slot(e)?, e.info.suspended, &e.pane.host)));
        let tasks = (app.runtime.background_tasks.tasks.iter())
            .filter(|t| t.jar_start.is_none())
            .filter_map(|t| Some((super::world::slot_of(&t.cmd_display)?, t.paused, &t.host)));
        for (slot, stops, host) in tabs.chain(tasks) {
            let Some(pid) = self.slots[slot].runs() else {
                continue;
            };
            wait("a program to have its signal", || {
                stopped(Pid::from_raw(pid).unwrap()) == stops
                    || !runs(pid)
                    || host.closed_atomic.load(Ordering::Acquire)
            });
        }
    }

    fn next_project(&mut self) {
        let app = self.app();
        let ids: Vec<_> = app.state.open_projects().map(|p| p.id).collect();
        let at = ids.iter().position(|id| *id == app.state.active).unwrap();
        app.switch_project(ids[(at + 1) % ids.len()]);
    }

    fn close_project(&mut self) {
        let app = self.app();
        let session = app.state.session_id;
        let open = app.state.open_projects().count();
        let tabs = (app.runtime.project().pane_tabs.as_ref())
            .map_or_default(|t| t.tabs().iter().filter_map(entry_slot).collect());
        app.clear_pager();
        app.set_pane_focus(false);
        app.close_project();
        self.answer('y');
        if self.app().state.open_projects().count() < open {
            self.closed = Some((session, tabs));
            self.over_once_gone();
        }
    }

    fn reopen(&mut self) {
        let started: Vec<usize> = self.slots.iter().map(|s| s.starts().len()).collect();
        let app = self.app();
        app.clear_pager();
        app.set_pane_focus(false);
        projects_open::leader(app, 'j');
        let row = |app: &App| {
            let pager = app.view.project().pager.as_ref()?;
            let row =
                (pager.lines.iter().map(ToString::to_string)).find(|r| r.contains("closed"))?;
            row.split_once('[')?.1.chars().next()
        };
        app.land_closed_rows(|app| row(app).is_some());
        let digit = row(app).expect("the closed project's row");
        let open = app.state.open_projects().count();
        let fx = app.handle_key(key(digit)).unwrap();
        jar_signals::run(app, fx);
        let fx = app.land_open_folders();
        jar_signals::run(app, fx);
        let said = app.flash_text().unwrap_or_default().to_string();
        let opened = app.state.open_projects().count() - open;
        // A tab's start is still being ended.
        if self.held && opened == 0 && said.contains("try again in a moment") {
            return;
        }
        assert_eq!(opened, 1, "it reopens: {said:?}");
        let (_, tabs) = self.closed.take().expect("a closed project");
        for n in tabs {
            let slot = &mut self.slots[n];
            slot.may = started[n] + 1;
            slot.over = None;
            slot.landed = false;
        }
    }

    /// The question whether to leave with input unread, answered `y`: what it
    /// says may be lost the user was told of.
    fn leaves_input_unread(&mut self) -> bool {
        let Some(crate::app::unseen_ends::QuestionUp::Says(question)) = self.app().question_up()
        else {
            return false;
        };
        for slot in &mut self.slots {
            let mut names = std::fs::read_dir(&slot.dir).unwrap().flatten();
            let named = names.any(|f| {
                f.file_type().is_ok_and(|t| t.is_symlink())
                    && question.contains(&*f.file_name().to_string_lossy())
            });
            if named || question.contains(" more haven't read") {
                for t in &mut slot.typed {
                    t.owed = Owed::AtMostOnce;
                }
            }
        }
        self.answer('y')
    }

    fn detach(&mut self) {
        self.app().detach();
        // From spyc's own jar only the terminal goes.
        if std::mem::take(&mut self.app().runtime.detach_pending) {
            return;
        }
        self.leaves_input_unread();
        self.lets_go();
    }

    /// Carry out the handover `^d` asked for, when it did.
    fn lets_go(&mut self) {
        let app = self.app();
        if !std::mem::take(&mut app.runtime.handover_state.asked) {
            return;
        }
        app.see_closes_out("detach");
        let saved = app.save_released(Point::DetachSaved).unwrap();
        app.runtime.released = true;
        self.lets_jars_go(saved, Point::DetachReleased);
    }

    /// Let the jars go to the next spyc, which takes them: with what spyc says as
    /// it leaves.
    fn lets_jars_go(&mut self, saved: SavedReleased, point: Point) {
        let app = self.app();
        let before = app.state.events.len();
        app.release_jars(saved, point);
        let events = app.state.events.iter().skip(before);
        let said = events.map(|e| e.text.clone()).collect();
        self.handed_over(said);
    }

    fn upgrade(&mut self) {
        let old = self.dir.join("old");
        let app = self.app();
        app.runtime.started_from = crate::app::detach::BinaryStamp::of(&old);
        app.agree_to_installed();
        app.upgrade();
        if self.leaves_input_unread() {
            let app = self.app();
            app.runtime.upgrade_pending = false;
            app.agree_to_installed();
            app.upgrade();
        }
        crate::mcp::leaving_for_upgrade(false);
        let app = self.app();
        let Some(handover) = app.take_handover() else {
            return self.lets_go();
        };
        app.see_closes_out("upgrade");
        self.lets_jars_go(handover.saved, Point::UpgradeReleased);
    }

    fn next_start_is_late(&mut self) {
        let tab = jar_start::tabs(self.app()).active_info().id.clone();
        let (late, held) = std::sync::mpsc::channel::<()>();
        let waits = Box::new(move || {
            let _ = held.recv();
        });
        let before = &crate::app::pane_starts::BEFORE_LAUNCH;
        before.lock().unwrap().push((tab, waits));
        self.late = Some(late);
    }

    fn detach_tab(&mut self) {
        let app = self.app.as_mut().expect("a spyc");
        let Some(index) = app.tab_to_move("") else {
            return;
        };
        self.sessions += 1;
        let name = format!("MOVED{}", self.sessions);
        let entry = &jar_start::tabs(app).tabs()[index];
        let slot = entry_slot(entry).expect("a tab of the order's");
        let info = &entry.info;
        let (id, owner) = (info.id.clone(), info.claim_owner.clone());
        let moved = {
            let _step = crate::handover_fault::step();
            let moved = app.moved_tab_manifest(&id, &owner, &name).unwrap();
            crate::state::sessions::save_session_durably(&moved).unwrap();
            crate::handover_fault::reached(Point::MoveTabSaved);
            app.let_tab_go(&id, owner, &name);
            moved.id
        };
        self.slots[slot].landed = false;
        self.other = Some(self.takes_own_session(&name, Some(moved)));
    }

    fn attach(&mut self) {
        let mut other = self.other.take().expect("another spyc");
        if let McpResponse::Error { message } = other.release_session(ReleaseAnswer::written()) {
            self.app().state.flash_error(message);
            self.other = Some(other);
            return;
        }
        assert!(other.let_released_jars_go(), "its jars are let go");
        let id = other.state.session_id;
        let name = other.state.session_name.clone().unwrap();
        self.same = Some(self.with_the_tabs_of(&other));
        if self.closed.as_ref().is_some_and(|(of, _)| *of == id) {
            self.closed = None;
        }
        self.leave(other);
        let moved = (crate::state::sessions::load_manifests().into_iter())
            .find(|m| Some(m.id) == id)
            .expect("the session it left");
        self.app().take_tabs(&name, &moved);
    }

    /// The tabs there are to be once those of `other` are in the project in view.
    fn with_the_tabs_of(&self, other: &App) -> super::world::Roll {
        let app = self.app.as_ref().expect("a spyc");
        let theirs = roll(other);
        let mut all = super::world::Roll {
            projects: Vec::new(),
            tasks: roll(app).tasks,
        };
        for p in app.state.open_projects() {
            let tabs = app
                .runtime
                .projects
                .get(&p.id)
                .and_then(|r| r.pane_tabs.as_ref());
            let mut here: Vec<usize> =
                tabs.map_or_default(|t| t.tabs().iter().filter_map(entry_slot).collect());
            if p.id == app.state.active {
                here.extend(theirs.projects.concat());
            }
            if !here.is_empty() {
                all.projects.push(here);
            }
        }
        all.tasks.extend(theirs.tasks);
        all
    }

    fn lapse(&mut self) {
        let socket = self.active_socket();
        let host = &jar_start::tabs(self.app()).active().host;
        host.lapse_jar();
        self.cut = Some(Arc::clone(&host.closed_atomic));
        // One that has ended by itself, as its program did, has too.
        wait("the jar to have let spyc go", || {
            owner_none(&socket) || jar_says(&socket, "pid").is_none()
        });
        self.unseen = true;
    }

    fn jar_killed(&mut self) {
        let n = self.front().expect("a tab").slot;
        let socket = self.active_socket();
        self.unseen = true;
        // It ends by itself as its program does.
        let Some(jar) = jar_says(&socket, "pid") else {
            return;
        };
        let ends = Arc::clone(&jar_start::tabs(self.app()).active().host.closed_atomic);
        self.cut = Some(ends);
        kill(jar.parse().unwrap());
        self.outlives_its_jar(n);
    }
}
