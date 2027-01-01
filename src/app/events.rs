//! `:events` (and `:log`): the session's event log. Every flash, and each
//! event of the session's life spyc notes, is noted in the Model
//! (`state::events`), stamped with the time on the loop's pass before it
//! waits, and appended to the session's file,
//! `<state>/events/<SESSION>.log`, by a writer thread
//! (`crate::state::event_log`). A crash, a handover or an upgrade loses none of
//! it: the next spyc on the session reads the file's lines back. The pager
//! shows the log newest last, and keeps up with it while it is in view.

use std::fmt::Write as _;
use std::sync::mpsc::Sender;

use super::state::{Event, EventKind, EventLog, Origin};
use super::{App, Effect, Wake};
use crate::state::event_log::{Earlier, Write};
use crate::ui::pager::PagerView;

/// How long a flush waits for the writer: an append to a local file.
const FLUSH_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// The writer, the session name it was last told, and its thread, which a
/// spyc on its way out waits for so nothing noted is lost.
pub(super) struct EventWriter {
    tx: Sender<Write>,
    told: Option<String>,
    /// Whether the next name told carries the lines written under the last.
    carry: bool,
    /// Whether the next name told is one `:name` gave the session.
    joined: bool,
    /// Whether a `^d` tries a name, and the name told before it.
    trying: bool,
    tried_from: Option<String>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl App {
    /// Start the writer, once `run` can wake the loop.
    pub(super) fn start_event_log(&mut self) {
        let Some(root) = crate::state::state_root() else {
            return;
        };
        let landed = self
            .runtime
            .events_earlier
            .sender_waking(self.loop_waker(Wake::PaneStart));
        let (tx, thread) = crate::state::event_log::spawn(root.join("events"), move |lines| {
            let _ = landed.send(lines);
        });
        self.runtime.event_writer = Some(EventWriter {
            tx,
            told: None,
            carry: true,
            joined: false,
            trying: false,
            tried_from: None,
            thread,
        });
    }

    /// On the way out (quit, handover, upgrade): write what was noted since
    /// the last pass, and wait for the writer to finish. Once a run.
    pub(crate) fn close_event_log(&mut self) {
        self.settle_events();
        if let Some(EventWriter { tx, thread, .. }) = self.runtime.event_writer.take() {
            drop(tx);
            if let Some(thread) = thread {
                let _ = thread.join();
            }
        }
    }

    /// Write what was noted so far, and wait for the writer to have written
    /// it: another spyc about to write to the same file (a handover's) then
    /// writes after it. The wait is bounded; the writer answers in order.
    pub(crate) fn flush_events(&mut self) {
        self.settle_events();
        let Some(writer) = &self.runtime.event_writer else {
            return;
        };
        let (done, written) = std::sync::mpsc::channel();
        if writer.tx.send(Write::Flush(done)).is_ok() {
            let _ = written.recv_timeout(FLUSH_WAIT);
        }
    }

    /// The session leaves its log behind at its next name when the log was
    /// written under `shared`, another session's name too: a carry would
    /// move that session's lines to this one's (#1742).
    pub(super) fn leave_event_log(&mut self, shared: &str) {
        if let Some(writer) = &mut self.runtime.event_writer
            && writer.told.as_deref() == Some(shared)
        {
            writer.carry = false;
        }
    }

    /// `:name` gives the session its next name: lines already in that name's
    /// log are another session's (#2158), where those a start or a restore
    /// finds are this session's own from before, unless another running spyc
    /// goes by the name ([`Self::alone_in_name`]).
    pub(super) const fn join_event_log(&mut self) {
        if let Some(writer) = &mut self.runtime.event_writer {
            writer.joined = true;
        }
    }

    /// A `^d` starts the session's jar under `name`: when the log is under
    /// another, `name`'s is written from the session's own events, which the
    /// spyc in that jar reads back, and written to until the try fails
    /// ([`Self::back_event_log`]). Nothing noted is put in a log twice, and
    /// no other session's lines are taken along (#1742).
    pub(super) fn try_event_log(&mut self, name: &str) {
        let held = self.state.events.own_lines();
        if let Some(writer) = &mut self.runtime.event_writer
            && writer.told.as_deref() != Some(name)
        {
            let _ = writer.tx.send(Write::Try(name.to_string(), held));
            let before = writer.told.replace(name.to_string());
            if !writer.trying {
                writer.trying = true;
                writer.tried_from = before;
            }
        }
        // What the try noted goes to the tried name's log, and back with it.
        self.settle_events();
    }

    /// The `^d`'s try of a name failed: the log is the one it was before.
    pub(super) fn back_event_log(&mut self) {
        self.settle_events();
        if let Some(writer) = &mut self.runtime.event_writer
            && writer.trying
        {
            let _ = writer.tx.send(Write::Back);
            writer.trying = false;
            writer.told = writer.tried_from.take();
        }
    }

    /// Stamp what was noted since the last pass, keep it, and have it
    /// written. Whether the frame changed.
    pub(crate) fn settle_events(&mut self) -> bool {
        let pending = self.state.events.take_pending();
        // Before the name's log is written to.
        self.settle_name_hold();
        let alone = self.alone_in_name();
        // A `^d` trying names tells the writer itself.
        if let Some(writer) = &mut self.runtime.event_writer
            && self.runtime.handover_state.first_name.is_none()
            && let Some(name) = self.state.session_name.as_deref()
            && writer.told.as_deref() != Some(name)
        {
            let name = name.to_string();
            let told = if writer.carry {
                Write::Session {
                    name: name.clone(),
                    own: self.state.events.own_lines(),
                    joined: writer.joined || !alone,
                }
            } else {
                Write::Switch(name.clone())
            };
            let _ = writer.tx.send(told);
            writer.told = Some(name);
            writer.carry = true;
            writer.joined = false;
        }
        if pending.is_empty() {
            return false;
        }
        let at = jiff::ZonedDateTime::now()
            .strftime("%Y-%m-%d %H:%M:%S")
            .to_string();
        let stamped: Vec<Event> = pending
            .into_iter()
            .map(|event| Event {
                at: at.clone(),
                ..event
            })
            .collect();
        if let Some(writer) = &self.runtime.event_writer
            && writer.told.is_some()
        {
            let _ = writer
                .tx
                .send(Write::Append(stamped.iter().map(Event::to_line).collect()));
        }
        self.state.events.keep(stamped);
        self.refresh_events_pager()
    }

    /// The session's events from before this spyc, read back from its file.
    /// Whether the frame changed.
    pub(crate) fn apply_earlier_events(&mut self) -> bool {
        let landed = self.runtime.events_earlier.drain();
        if landed.is_empty() {
            return false;
        }
        for Earlier { lines, others } in landed {
            let events = lines
                .iter()
                .filter_map(|l| Event::from_line(l))
                .map(|event| Event { others, ..event })
                .collect();
            self.state.events.earlier(events);
        }
        self.refresh_events_pager()
    }

    /// Rebuild an `:events` pager in view that shows an older log, staying at
    /// the bottom if it was there.
    fn refresh_events_pager(&mut self) -> bool {
        let session = self.state.session_display().to_string();
        let log = &self.state.events;
        let Some(view) = self.view.project_mut().pager.as_mut() else {
            return false;
        };
        if view
            .events_log
            .is_none_or(|generation| generation == log.generation)
        {
            return false;
        }
        let height = match view.last_viewport_h.get() {
            0 => 40,
            h => h,
        };
        let at_bottom = view.scroll >= view.scroll_max(height);
        let fresh = events_view(log, &session);
        view.replace_lines(fresh.lines);
        view.title = fresh.title;
        view.events_log = fresh.events_log;
        view.clamp_state_to_lines();
        if at_bottom {
            view.scroll_to_bottom_auto();
        } else {
            view.clamp_scroll_auto();
        }
        true
    }

    /// Where the tab `pane_id` is: its project and number, and its ids. A tab
    /// that's gone keeps its pane id.
    pub(super) fn tab_origin(&self, pane_id: &str) -> Origin {
        let project = self
            .runtime
            .project_of_pane(pane_id)
            .and_then(|id| self.state.project(id));
        Origin {
            project: project.map(super::state::Project::label),
            project_id: project.map(|p| p.id.to_string()),
            tab: self.runtime.tab_of_pane(pane_id).map(|(number, _)| number),
            pane_id: Some(pane_id.to_string()),
            conn: None,
        }
    }

    /// Who an MCP request came from: the tab `pane_id`, else the active
    /// project, with the connection `conn`; `None` when it names neither.
    pub(super) fn asker_origin(&self, pane_id: Option<&str>, conn: Option<u64>) -> Option<Origin> {
        if pane_id.is_none() && conn.is_none() {
            return None;
        }
        let mut origin = pane_id.map_or_else(|| self.state.origin(), |id| self.tab_origin(id));
        origin.conn = conn;
        Some(origin)
    }

    /// Run `f` with what it notes and flashes coming from `origin`, when
    /// there is one: a tab's doing, which the event log and the status row
    /// then say is that tab's.
    pub(super) fn noting_from<R>(
        &mut self,
        origin: Option<Origin>,
        f: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let Some(origin) = origin else {
            return f(self);
        };
        let outer = self.state.events.source.replace(origin);
        let out = f(self);
        self.state.events.source = outer;
        out
    }

    /// What the session's event log calls the tab `pane_id` names: its label,
    /// or what it is when it names none.
    pub(super) fn tab_label_of(&self, pane_id: Option<&str>) -> String {
        let Some(id) = pane_id else {
            return "an agent outside any tab".into();
        };
        self.runtime
            .every_tab_set()
            .flat_map(|(_, tabs)| tabs.tabs().iter())
            .find(|e| e.info.id == id)
            .map_or_else(|| "a tab that's gone".into(), |e| e.info.shown_label())
    }

    /// `:events`: the log in the pager, newest last.
    pub(super) fn open_events(&mut self) -> Vec<Effect> {
        let mut view = events_view(&self.state.events, self.state.session_display());
        view.scroll_to_bottom_auto();
        self.set_pager(view);
        Vec::new()
    }
}

/// The kind an agent's turn is noted as, when it is: one that needs the user,
/// finished, or failed.
pub(super) const fn noted_turn(new: crate::pane::AgentActivity) -> Option<EventKind> {
    use crate::pane::AgentActivity::{Blocked, Done, Error};
    match new {
        Blocked | Done => Some(EventKind::Info),
        Error => Some(EventKind::Error),
        _ => None,
    }
}

/// The note a spyc's start is: the first event of its log.
pub(super) fn started_note() -> String {
    format!(
        "spyc {} started, pid {}",
        crate::VERSION,
        std::process::id()
    )
}

/// `:events` / `:log`.
pub(super) fn cmd_events(app: &mut App, _args: &str) -> Vec<Effect> {
    app.open_events()
}

/// The pager for `log`: one line an event, as `spyc events` prints it
/// (`crate::state::event_log::shown`).
fn events_view(log: &EventLog, session: &str) -> PagerView {
    let mut title = format!("events \u{2014} {session}");
    let _ = match log.len() {
        1 => write!(title, " \u{2014} 1 event"),
        n => write!(title, " \u{2014} {n} events"),
    };
    let mut text = String::new();
    for event in log.iter() {
        let _ = writeln!(
            text,
            "{}",
            crate::state::event_log::shown(&event.to_line(), true)
        );
    }
    if log.is_empty() {
        text.push_str("no events yet this session\n");
    }
    let mut view = PagerView::new_styled(title, super::util::buffer_to_lines(text.as_bytes()));
    view.events_log = Some(log.generation);
    view.saveable = true;
    view
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(app: &App) -> String {
        let view = app.view.project().pager.as_ref().expect("a pager");
        view.lines
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// A flash gone from the status row stays in `:events`, and one that comes
    /// while the log is open joins it there.
    #[test]
    fn a_flash_stays_in_the_log_and_an_open_log_keeps_up() {
        let tmp = tempfile::tempdir().unwrap();
        let mut app = App::test_app(tmp.path().to_path_buf());
        app.state.flash_error("detach: spyc's jar didn't answer");
        app.state.flash_info("saved: notes.md");
        app.state.flash = None;
        app.settle_events();
        app.dispatch_command("events");
        let text = shown(&app);
        assert!(text.contains("detach: spyc's jar didn't answer"), "{text}");
        assert!(text.contains("saved: notes.md"), "{text}");

        app.state.flash_info("a later flash");
        assert!(app.settle_events(), "the open log is redrawn");
        assert!(shown(&app).contains("a later flash"));
        app.dispatch_command("log");
        assert!(shown(&app).contains("a later flash"), ":log is :events");
    }

    fn noted(app: &App) -> Vec<String> {
        app.state.events.iter().map(|e| e.text.clone()).collect()
    }

    /// `:q` is noted, and a hint about where focus went isn't.
    #[test]
    fn a_quit_is_noted_and_a_focus_hint_is_not() {
        let tmp = tempfile::tempdir().unwrap();
        let mut app = App::test_app(tmp.path().to_path_buf());
        app.state.flash_hint("focus: claude");
        app.dispatch_command("q");
        app.settle_events();
        let noted = noted(&app);
        assert!(noted.iter().any(|e| e.starts_with("quit:")), "{noted:?}");
        assert!(!noted.iter().any(|e| e.contains("focus:")), "{noted:?}");
    }

    /// An agent's MCP connection is noted as it comes and goes.
    #[test]
    fn an_mcp_connection_is_noted_as_it_comes_and_goes() {
        use crate::mcp_cmd::McpCommand;
        let tmp = tempfile::tempdir().unwrap();
        let mut app = App::test_app(tmp.path().to_path_buf());
        app.execute_mcp_command(McpCommand::ConnectionInitialized {
            conn: 7,
            pane_id: None,
        });
        app.execute_mcp_command(McpCommand::ConnectionClosed { conn: 7 });
        app.settle_events();
        let noted = noted(&app);
        assert!(
            noted.contains(&"MCP: an agent outside any tab connected".to_string())
                && noted.contains(&"MCP: an agent outside any tab disconnected".to_string()),
            "{noted:?}"
        );
    }

    /// The session's earlier events, read back from its file, come first.
    #[test]
    fn earlier_events_come_first() {
        let tmp = tempfile::tempdir().unwrap();
        let mut app = App::test_app(tmp.path().to_path_buf());
        app.state.flash_info("this spyc's");
        app.settle_events();
        app.runtime.events_earlier.land(Earlier {
            lines: vec!["2026-11-18 09:00:00  E  the last spyc's".to_string()],
            others: false,
        });
        app.apply_earlier_events();
        let texts: Vec<_> = app.state.events.iter().map(|e| e.text.clone()).collect();
        assert_eq!(texts, ["the last spyc's", "this spyc's"]);
    }

    /// A search of the open log stays on its event as older ones come in front of
    /// it and as the oldest drop off.
    #[test]
    fn a_search_of_the_open_log_stays_on_its_event() {
        let tmp = tempfile::tempdir().unwrap();
        let mut app = App::test_app(tmp.path().to_path_buf());
        for text in ["a needle", "hay", "another needle", "more hay"] {
            app.state.flash_info(text);
        }
        app.settle_events();
        app.dispatch_command("events");
        let view = app.view.project_mut().pager.as_mut().expect("a pager");
        view.scroll_to_top();
        view.begin_search();
        "needle".chars().for_each(|c| view.search_push_char(c));
        assert!(view.commit_search(20), "premise: a hit");
        let on = |app: &App| {
            let view = app.view.project().pager.as_ref().expect("a pager");
            let line = view.current_match_line();
            line.map_or_else(|| "nothing".into(), |line| view.lines[line].to_string())
        };
        assert!(on(&app).contains("a needle"), "premise: {}", on(&app));
        let line = |n: usize| format!("2026-11-18 09:00:00  I  older {n}");
        app.runtime.events_earlier.land(Earlier {
            lines: (0..crate::app::state::events::KEPT).map(line).collect(),
            others: false,
        });
        app.apply_earlier_events();
        assert!(on(&app).contains("a needle"), "{}", on(&app));
        app.state.flash_info("the newest");
        app.settle_events();
        assert!(on(&app).contains("a needle"), "{}", on(&app));
        let view = app.view.project_mut().pager.as_mut().expect("a pager");
        view.search_repeat(20);
        assert!(on(&app).contains("another needle"), "{}", on(&app));
    }

    /// A line another session wrote, as its spyc writes it.
    fn others(n: u32) -> String {
        format!("2026-11-18 09:00:0{n}  I  the other session's {n}")
    }

    fn log_of(name: &str) -> std::path::PathBuf {
        let root = crate::state::state_root().expect("the test's state directory");
        root.join(format!("events/{name}.log"))
    }

    /// `name`'s log as another running session writes it.
    fn another_writes(name: &str, line: String) {
        let path = log_of(name);
        let dir = path.parent().expect("the events directory");
        crate::state::event_log::append(dir, &path, &[line]).expect("write the other's line");
    }

    fn read(name: &str) -> String {
        std::fs::read_to_string(log_of(name)).unwrap_or_default()
    }

    /// The session goes by `name`, and its writer has seen to it.
    fn renamed(app: &mut App, name: &str) {
        app.name_session(name.into());
        app.flush_events();
        app.apply_earlier_events();
    }

    /// A spyc whose session goes by `FIRST_NAME`, one event of its own in
    /// that name's log.
    fn with_a_log(test: impl FnOnce(&mut App)) {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            app.state.session_name = Some("FIRST_NAME".into());
            app.start_event_log();
            app.settle_events();
            app.state.note_event("this session's own");
            app.flush_events();
            assert!(read("FIRST_NAME").contains("this session's own"));
            test(&mut app);
        });
    }

    /// #2158: a session that took, by `:name`, a name another running
    /// session goes by leaves that session's log where it is when it takes
    /// the next, whoever wrote there first, and takes its own lines along.
    #[test]
    fn leaving_a_shared_name_takes_only_the_sessions_own_events() {
        for other_first in [true, false] {
            with_a_log(|app| {
                if other_first {
                    another_writes("SAME_NAME", others(1));
                }
                renamed(app, "SAME_NAME");
                if !other_first {
                    another_writes("SAME_NAME", others(1));
                }
                renamed(app, "OTHER_NAME");
                let (same, other) = (read("SAME_NAME"), read("OTHER_NAME"));
                assert!(
                    same.contains("the other session's 1"),
                    "the other session's log went (other first: {other_first}): {same:?}"
                );
                assert!(
                    !other.contains("the other session's"),
                    "the other session's lines were taken along: {other:?}"
                );
                for own in ["this session's own", "session name: SAME_NAME"] {
                    assert_eq!(
                        other.matches(own).count(),
                        1,
                        "{own:?} isn't in the session's log once: {other:?}"
                    );
                }
                assert!(
                    !read("FIRST_NAME").contains("this session's own"),
                    "the log the session was alone in stayed behind"
                );
            });
        }
    }

    /// #2158: a session that comes back under its name, by `spyc -r` or in
    /// its own jar, while another running one goes by it too leaves that
    /// one's log where it is at its next `:name`, and takes none of its lines.
    #[test]
    fn a_session_back_under_a_shared_name_leaves_the_others_log() {
        with_a_log(|app| {
            let other = crate::state::name_hold::NameHold::given("SAME_NAME");
            assert!(other.is_some(), "premise: another spyc goes by the name");
            another_writes("SAME_NAME", others(1));
            app.state.session_name = Some("SAME_NAME".into());
            app.flush_events();
            app.apply_earlier_events();
            app.state.note_event("since it came back");
            app.flush_events();
            renamed(app, "OTHER_NAME");
            let (same, other) = (read("SAME_NAME"), read("OTHER_NAME"));
            assert!(
                same.contains("the other session's 1"),
                "the other session's log went: {same:?}"
            );
            assert!(
                !other.contains("the other session's") && other.contains("since it came back"),
                "not this session's own lines alone: {other:?}"
            );
        });
    }

    /// While another spyc has the name's lock to itself, as it takes the name
    /// or lets it go, one that comes back under the name counts the lines
    /// there as another's.
    #[test]
    fn a_name_whose_lock_another_has_alone_may_be_shared() {
        use rustix::fs::{FlockOperation, OFlags, flock};
        with_a_log(|app| {
            let root = crate::state::state_root().expect("the test's state directory");
            let path = root.join("names/SAME_NAME.lock");
            let lock = crate::state::private::open_file(&path, OFlags::empty()).unwrap();
            flock(&lock, FlockOperation::NonBlockingLockExclusive).unwrap();
            another_writes("SAME_NAME", others(1));
            app.state.session_name = Some("SAME_NAME".into());
            app.flush_events();
            app.apply_earlier_events();
            renamed(app, "OTHER_NAME");
            assert!(read("SAME_NAME").contains("the other session's 1"));
            assert!(!read("OTHER_NAME").contains("the other session's"));
        });
    }

    /// #2158: a `^d` that tries another name writes there what this session
    /// noted, and none of what it read back from the shared name's log.
    #[test]
    fn a_try_leaves_out_lines_another_session_wrote() {
        with_a_log(|app| {
            another_writes("SAME_NAME", others(1));
            renamed(app, "SAME_NAME");
            assert!(
                noted(app).contains(&"the other session's 1".to_string()),
                "premise: `:events` shows the name's log: {:?}",
                noted(app)
            );
            app.runtime.handover_state.first_name = Some("SAME_NAME".into());
            app.try_event_log("TRIED_NAME");
            app.flush_events();
            let tried = read("TRIED_NAME");
            assert!(tried.contains("this session's own"), "{tried:?}");
            assert!(
                !tried.contains("the other session's"),
                "the other session's lines went to the tried name: {tried:?}"
            );
        });
    }

    /// A session restored under its name reads its own past back from that
    /// name's log, though a `:name` came before: a `^d`'s try takes it along.
    #[test]
    fn a_restore_after_a_rename_reads_its_own_log_back() {
        with_a_log(|app| {
            renamed(app, "SECOND_NAME");
            another_writes("SAVED_NAME", "2026-11-18 09:00:00  I  its past".into());
            app.state.session_name = Some("SAVED_NAME".into());
            app.flush_events();
            app.apply_earlier_events();
            app.runtime.handover_state.first_name = Some("SAVED_NAME".into());
            app.try_event_log("TRIED_NAME");
            app.flush_events();
            let tried = read("TRIED_NAME");
            assert!(tried.contains("its past"), "{tried:?}");
        });
    }

    /// A rename of a session alone in its log carries all of it, with what an
    /// earlier spyc of the session wrote there, and leaves no file behind.
    #[test]
    fn a_rename_of_a_session_alone_in_its_log_carries_all_of_it() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(&tmp.path().join("state"), || {
            another_writes(
                "FIRST_NAME",
                "2026-11-18 09:00:00  I  an earlier spyc's".into(),
            );
            let mut app = App::test_app(tmp.path().to_path_buf());
            app.state.session_name = Some("FIRST_NAME".into());
            app.start_event_log();
            app.settle_events();
            for n in 0..3 {
                app.state.note_event(&format!("own {n}"));
                app.settle_events();
            }
            for name in ["SECOND_NAME", "THIRD_NAME"] {
                renamed(&mut app, name);
            }
            let log = read("THIRD_NAME");
            for line in [
                "an earlier spyc's",
                "own 0",
                "own 2",
                "session name: SECOND_NAME",
            ] {
                assert_eq!(log.matches(line).count(), 1, "{line:?}: {log:?}");
            }
            for left in ["FIRST_NAME", "SECOND_NAME"] {
                assert!(!log_of(left).exists(), "{left}'s log stayed behind");
            }
        });
    }
}
