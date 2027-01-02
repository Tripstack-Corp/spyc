//! Agent activity source and hook-readiness diagnostics: `:why-status` (the
//! active tab) and `:activity dump` (every tab, in every project, each under
//! its project's heading while several are open) print one shared per-tab
//! report. `:dump-scrollback` writes the active tab's scrollback as text.
//! `:pane-info` (`pane_info`) says what the active tab runs.

use std::time::Instant;

use super::{App, Effect};
use crate::pane::{AgentActivity, PaneTabs, ReportedStatus, TabEntry, TabInfo};
use crate::state::sessions::AgentKind;

pub(super) mod pane_info;

fn is_agent(info: &TabInfo) -> bool {
    info.agent().kind() != AgentKind::Other
}

/// What sets a tab's dot.
enum Source<'a> {
    /// The process has exited.
    Exited,
    /// The live self-report.
    Report(&'a ReportedStatus),
    /// What the program said about itself (OSC 7501).
    Program(AgentActivity),
    /// What its screen shows, and the prompt it was known by.
    Scrape(AgentActivity, Option<&'static str>),
    Timing,
}

/// What the dot follows, asked in `effective_activity`'s order: Codex's or
/// agy's visible approval prompt outranks the report and the program's word.
fn dot_source(e: &TabEntry) -> Source<'_> {
    let info = &e.info;
    if e.pane.is_closed() {
        return Source::Exited;
    }
    let approval_shows = crate::agent::codex_approval::overrides_report(
        info.reported.as_ref(),
        info.scrape_status.map(|(status, _)| status),
        info.agent().kind(),
    );
    if !approval_shows {
        if let Some(report) = info.reported.as_ref().filter(|live| !live.said_idle) {
            return Source::Report(report);
        }
        if let Some(status) = info.program.activity() {
            return Source::Program(status);
        }
    }
    info.scrape_status.map_or(Source::Timing, |(status, hint)| {
        Source::Scrape(status, hint)
    })
}

/// The self-report the dot follows, if it follows one.
fn live_report(e: &TabEntry) -> Option<&ReportedStatus> {
    match dot_source(e) {
        Source::Report(report) => Some(report),
        _ => None,
    }
}

/// `:why-status` — the active tab's dot explained in the pager, as `:why-git`
/// does for git markers: the verdict first, then the tab's `:activity dump`
/// report, so it can be searched, copied and saved.
pub(super) fn cmd_why_status(app: &mut App, _args: &str) -> Vec<Effect> {
    let Some(tabs) = app.runtime.project().pane_tabs.as_ref() else {
        app.state
            .flash_info("why-status: no tab is open (^a c opens one)");
        return Vec::new();
    };
    let mut view = crate::ui::pager::PagerView::new_plain("why-status", why_status_lines(tabs));
    view.saveable = true;
    app.set_pager(view);
    Vec::new()
}

fn why_status_lines(tabs: &PaneTabs) -> Vec<String> {
    let index = tabs.active_index();
    let entry = &tabs.tabs()[index];
    let mut out = vec![
        format!("why-status @ {}", crate::sysinfo::format_now()),
        String::new(),
    ];
    out.extend(verdict(entry));
    out.push(String::new());
    out.extend(tab_report(index, entry, true, Instant::now()));
    out
}

/// The answer, before the evidence: the dot's state, what it follows, and how
/// long the pane has been quiet. A tab that isn't an agent has no dot, unless
/// its program reports its own status.
fn verdict(e: &TabEntry) -> Vec<String> {
    let info = &e.info;
    if !is_agent(info)
        && info.said_activity().is_none()
        && let Some(end) = &info.ended
    {
        return vec![format!("{end} (process-exit)")];
    }
    if !is_agent(info) && info.said_activity().is_none() {
        return vec![format!(
            "\"{}\" is not a known agent, so it has no dot",
            info.shown_label()
        )];
    }
    let source = match dot_source(e) {
        Source::Exited => "process-exit".to_string(),
        Source::Report(r) if r.file_lag.is_some() => "session file".to_string(),
        Source::Report(_) => "self-reported".to_string(),
        Source::Program(_) => "program-reported".to_string(),
        Source::Scrape(_, Some(hint)) => format!("scrape-fallback: {hint}"),
        Source::Scrape(_, None) => "scrape-fallback".to_string(),
        Source::Timing => "output-timing".to_string(),
    };
    let age = match info.last_output_at {
        Some(at) => format!("{:.1}s since last output", at.elapsed().as_secs_f32()),
        None => "no output yet".to_string(),
    };
    let note = live_report(e)
        .and_then(|r| r.note.as_deref())
        .map_or_default(|note| format!(" — {note}"));
    let state = info.end_words();
    let state = state.as_deref().unwrap_or_else(|| info.activity.name());
    let mut out = vec![format!("{state} ({source}){note}"), age];
    if info
        .running
        .is_some_and(|r| r.on_shared_daemon && !r.backgrounded)
    {
        out.push(
            "codex was started without --no-daemon: on codex's shared daemon its hooks can't \
             reach this tab, so the dot follows output. Start it with `codex --no-daemon` for \
             hook status; that session then isn't on the shared server, so `codex agents` and \
             `codex queue` can't reach it."
                .to_string(),
        );
    }
    out
}

/// Build the `:activity dump` report (see [`super::commands::cmd_activity`]). Reads the live
/// tabs + activity tallies, plus each agent dir's hook config (the one I/O — a
/// dot that can't report is the first thing to rule out) → plain lines.
pub(super) fn activity_dump_lines(app: &App) -> Vec<String> {
    let now = Instant::now();
    let mut out = vec![format!(
        "spyc {} (pid {}) — activity dump @ {}",
        crate::VERSION,
        std::process::id(),
        crate::sysinfo::format_now(),
    )];
    // `report_status:N` here is the key signal: how many status reports
    // (hook-driven OR agent-driven) actually reached spyc this session.
    let calls = &app.view.activity.mcp_tool_calls;
    let tally: Vec<String> = calls
        .iter()
        .filter(|(_, c)| **c > 0)
        .map(|(n, c)| format!("{n}:{c}"))
        .collect();
    out.push(format!(
        "mcp tool calls: {}",
        if tally.is_empty() {
            "(none yet)".to_string()
        } else {
            tally.join("  ")
        }
    ));
    out.push(format!(
        "mcp connections: {}",
        app.view.activity.mcp_connection_summary()
    ));
    for (conn, c) in &app.view.activity.mcp_connections {
        // In whichever project holds it (#99).
        let tab = c
            .pane_id
            .as_deref()
            .and_then(|id| app.runtime.tab_of_pane(id));
        let who = match (c.pane_id.as_deref(), tab) {
            (_, Some((n, t))) => format!("tab [{n}] \"{}\"", t.info.shown_label()),
            (Some(id), None) => format!("pane {id} (tab closed)"),
            (None, None) => "unattributed (an older proxy, or no live tab had its id)".into(),
        };
        // A tab's project is its connection's; one without a tab has the
        // project the server bound it to.
        let project = c
            .pane_id
            .as_deref()
            .and_then(|id| app.runtime.project_of_pane(id))
            .or(c.project);
        let named = project.map_or_else(String::new, |id| app.in_project_note(id));
        out.push(format!(
            "  #{conn}  {who}{named}  since {}  calls:{}",
            c.since, c.calls
        ));
    }
    out.push(String::new());

    let projects = app.tabs_by_project();
    let several = projects.len() > 1;
    for (heading, tabs) in projects {
        if several {
            out.push(heading);
        }
        let Some(tabs) = tabs else {
            out.push("(no panes open)".to_string());
            if several {
                out.push(String::new());
            }
            continue;
        };
        let active = tabs.active_index();
        for (i, e) in tabs.tabs().iter().enumerate() {
            out.extend(tab_report(i, e, i == active, now));
            out.push(String::new());
        }
    }
    out
}

/// One tab's report: what the dot shows, where that comes from, and the
/// evidence behind it. The hook facts get a line each, so "a reporter is
/// installed" and "a hook was seen to run" can't blur into one long line.
fn tab_report(i: usize, e: &TabEntry, is_active: bool, now: Instant) -> Vec<String> {
    let info = &e.info;
    let marker = if is_active { '*' } else { ' ' };
    let mut out = vec![
        format!(
            "{marker}[{}] \"{}\"{}  dot={}  agent={}  suspended={}  unseen_done={}",
            i + 1,
            info.shown_label(),
            info.end_words()
                .map_or_default(|end| format!("  ended={end}")),
            info.activity.name(),
            is_agent(info),
            info.suspended,
            info.unseen_done.map_or_else(
                || "no".to_string(),
                |at| format!("{}s ago, its dot stays teal", at.elapsed().as_secs())
            ),
        ),
        format!(
            "    command: {}",
            crate::shell::assignments::without_values(&info.command)
        ),
        format!("    cwd: {}", info.cwd.display()),
    ];
    if let Some(running) = info.running {
        let age = crate::sysinfo::epoch_secs().saturating_sub(running.started_epoch_secs);
        out.push(format!(
            "    running: {} (pid {}, started {age}s ago{})",
            crate::agent::profile_for(running.kind).name(),
            running.pid,
            match (running.backgrounded, running.on_shared_daemon) {
                (true, _) => ", in the background; the tab reads as its shell",
                (false, true) => ", without --no-daemon: hooks can't name this tab",
                (false, false) => "",
            },
        ));
    }
    if let Some(facts) = super::wiring::status_hooks_facts(info) {
        out.push("    hooks:".to_string());
        out.extend(facts.into_iter().map(|fact| format!("      {fact}")));
    }
    out.extend(source_lines(e, now));
    match info.last_output_at {
        Some(at) => out.push(format!(
            "    last_output: {:.1}s ago",
            at.elapsed().as_secs_f32()
        )),
        None => out.push("    last_output: none".to_string()),
    }
    out.push(format!(
        "    spawn: {:.0}s ago",
        info.spawn_at.elapsed().as_secs_f32()
    ));
    out.push(format!("    pane_id: {}", info.id));
    if let Some(s) = &info.live_session_id {
        out.push(format!("    live_session_id: {s}"));
    }
    if let Some(s) = &info.codex_session_id {
        out.push(format!("    codex_session_id: {s}"));
    } else if info.agent().kind() == AgentKind::Codex {
        out.push("    conversation: not known, so spyc can't resume it".to_string());
    }
    out
}

/// When a live report stops counting: never for a latched `Blocked`, after
/// the quiet window for agy's `working`, else at its TTL.
fn report_expiry(
    r: &crate::pane::ReportedStatus,
    info: &crate::pane::TabInfo,
    now: Instant,
) -> String {
    if r.status == AgentActivity::Blocked {
        "latched until answered/dismissed or a newer report".to_string()
    } else if let Some(quiet_exp) = r.working_quiet_expiry(info.last_output_at, info.agent().kind())
    {
        format!(
            "expires in {:.0}s of quiet ({:.0}s TTL backstop)",
            quiet_exp
                .min(r.expiry)
                .saturating_duration_since(now)
                .as_secs_f32(),
            r.expiry.saturating_duration_since(now).as_secs_f32(),
        )
    } else {
        format!(
            "expires in {:.0}s",
            r.expiry.saturating_duration_since(now).as_secs_f32()
        )
    }
}

/// Where the dot's state comes from, the last report received and whether it
/// still counts, and the hook events behind it.
fn source_lines(e: &TabEntry, now: Instant) -> Vec<String> {
    let info = &e.info;
    let closed = e.pane.is_closed();
    let reported = live_report(e);
    let mut out = vec![match dot_source(e) {
        Source::Exited => "    source: process-exit (no live agent)".to_string(),
        Source::Report(r) if let Some(lag) = r.file_lag => format!(
            "    source: SESSION-FILE status={} read {:.1}s ago, {:.2}s after its line's time, {}",
            r.status.name(),
            r.at.elapsed().as_secs_f32(),
            lag.as_secs_f32(),
            report_expiry(r, info, now),
        ),
        Source::Report(r) => format!(
            "    source: SELF-REPORT status={} set {:.1}s ago, {}",
            r.status.name(),
            r.at.elapsed().as_secs_f32(),
            report_expiry(r, info, now),
        ),
        Source::Program(s) => format!(
            "    source: PROGRAM-REPORT status={} (OSC 7501, {})",
            s.name(),
            if info.reported.is_some() {
                "since the last report"
            } else {
                "no live report"
            },
        ),
        Source::Scrape(s, hint) => format!(
            "    source: SCRAPE-FALLBACK status={}{}",
            s.name(),
            hint.map_or_else(String::new, |h| format!(" ({h})")),
        ),
        Source::Timing => "    source: output-timing (no live report)".to_string(),
    }];
    if let Some(note) = reported.and_then(|r| r.note.as_deref()) {
        out.push(format!("    note: {note}"));
    }
    if let Some(held) = info.held_waiting.as_ref().filter(|_| !closed) {
        out.push(format!(
            "    held: waiting set {:.1}s ago, shown once this turn ends{}",
            held.at.elapsed().as_secs_f32(),
            held.note
                .as_deref()
                .map_or_else(String::new, |n| format!(" — {n}")),
        ));
    }
    out.push(match &info.last_reported {
        Some(report) => format!(
            "    last_report: status={} received {:.1}s ago (hook or agent; {})",
            report.status.name(),
            report.at.elapsed().as_secs_f32(),
            match info.last_report_ignored {
                Some(reason) => format!("not applied: {reason}"),
                None if reported.is_some_and(|live| live.at == report.at) => {
                    "authoritative".into()
                }
                None if !closed && info.reported.as_ref().is_some_and(|live| live.said_idle) => {
                    "set aside: claude itself has said that it is idle".into()
                }
                None if !closed
                    && info
                        .reported
                        .as_ref()
                        .is_some_and(|live| live.at == report.at) =>
                {
                    "retained behind visible approval".into()
                }
                None => match report.retired_reason {
                    Some(crate::pane::RetiredReason::PaneQuiet(window)) => {
                        format!(
                            "no longer authoritative: pane quiet for {}s",
                            window.as_secs()
                        )
                    }
                    None => "no longer authoritative".into(),
                },
            },
        ),
        None => "    last_report: none received".to_string(),
    });
    if info.recent_hook_events.is_empty() {
        out.push("    hook_events: none received (older reporters may omit metadata)".to_string());
    } else {
        out.push("    hook_events: reported metadata (unverified; oldest first)".to_string());
        for (event, status, at) in &info.recent_hook_events {
            out.push(format!(
                "      event={} status={} tool={} turn={} call={} received {:.1}s ago",
                event.hook_event_name,
                status.name(),
                event.tool_name.as_deref().unwrap_or("not-reported"),
                event.turn_id.as_deref().unwrap_or("not-reported"),
                event.tool_use_id.as_deref().unwrap_or("not-reported"),
                at.elapsed().as_secs_f32(),
            ));
        }
    }
    out
}

impl App {
    /// `:dump-scrollback` diagnostic. Runs the same drain +
    /// snapshot path as `^a-v`, then writes the captured lines as
    /// plain text to `spyc-scrollback.txt` in the state directory. Tail it to
    /// confirm whether content visible on the live pane (HUD
    /// overlays, etc.) is actually reaching our terminal engine at
    /// snapshot time.
    pub fn dump_scrollback_snapshot(&mut self) {
        let Some(tabs) = self.runtime.project_mut().pane_tabs.as_mut() else {
            self.state
                .flash_error("dump-scrollback: no tab is open (^a c opens one)");
            return;
        };
        let active = tabs.active_mut();
        for _ in 0..3 {
            active.catch_up();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        active.catch_up();
        let lines = active.with_screen_mut(crate::ui::scrollback::lines_from_scrollback);
        let mut out = String::new();
        for line in &lines {
            for span in &line.spans {
                out.push_str(&span.content);
            }
            out.push('\n');
        }
        // Owner-only (0600) in the state dir: pane scrollback can contain
        // anything the agent printed. Truncated, so each dump is fresh.
        let name = "spyc-scrollback.txt";
        let display = crate::state::state_file_path(name)
            .map_or_else(|| name.to_string(), |p| p.display().to_string());
        match crate::state::open_state_file_truncate(name) {
            Some(mut f) => match std::io::Write::write_all(&mut f, out.as_bytes()) {
                Ok(()) => self
                    .state
                    .flash_info(format!("wrote {} lines to {display}", lines.len())),
                Err(e) => self
                    .state
                    .flash_error(format!("dump-scrollback: couldn't write the file: {e:#}")),
            },
            None => self
                .state
                .flash_error("dump-scrollback: no state folder for the output file".to_string()),
        }
    }
}
