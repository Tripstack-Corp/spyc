//! Claude Code's cells. Its context is a token count, never a percentage: the
//! transcript carries no window size, and the statusline input that does is
//! the user's.

use crate::agent::claude_credential::Credential;
use crate::agent::claude_metrics::subagents::{ENDED_SHOWN, Subagent};
use crate::agent::claude_metrics::{Plan, Sample, Snapshot, ToolStatus};
use jiff::Timestamp;

use ratatui::text::Span;

use super::{
    AgentRows, Field, HudView, MAX_CELL, Metrics, Palette, Reported, Row, Tally, Trailer, resets,
    safe_label, short_count, tools_row,
};

/// The most subagents the `agents` row names, room allowing; the rest it counts.
const NAMED_SUBAGENTS: usize = 4;

pub(super) fn rows(
    snapshot: Option<&Snapshot>,
    tail_only: bool,
    reported: Reported<'_>,
    view: &HudView<'_>,
    p: Palette,
) -> AgentRows {
    let Some(s) = snapshot else {
        let mut usage = p.unavailable(view.availability, "transcript");
        // Claude Code's own share needs no transcript.
        if let Some(percent) = reported.context_percent {
            let share = Field(vec![p.label("--"), Span::raw(" "), p.meter(percent)]);
            usage.cells.insert(1, share);
        }
        usage.cells.extend(plan(reported, view, p));
        return AgentRows {
            usage,
            tools: Row::new(vec![
                Field(vec![p.heading("tools")]),
                Field(vec![p.label("--")]),
            ]),
            mode: Row::new(vec![
                Field(vec![p.heading("agents")]),
                Field(vec![p.label("--")]),
                p.pair("background", p.label("--")),
            ]),
        };
    };
    // A read that began part-way through can only have seen fewer.
    let at_least = if tail_only { "≥" } else { "" };
    AgentRows {
        usage: usage(s, at_least, reported, view, p),
        tools: tools(s, tail_only, p),
        mode: mode_row(s, at_least, p),
    }
}

fn mode_row(s: &Snapshot, at_least: &str, p: Palette) -> Row {
    let mut cells = vec![
        Field(vec![p.heading("agents")]),
        Field(vec![p.strong(&format!("{at_least}{}", s.subagent_calls))]),
        p.pair(
            "background",
            p.value(&format!("{at_least}{}", s.background_calls)),
        ),
    ];
    if let Some(cell) = todo_cell(s.plan.as_ref(), at_least, p) {
        cells.push(cell);
    }
    cells.extend(script_cells(s, at_least, p));
    Row::new(cells)
}

/// Code Mode's scripts: how many started, `✗` for those that threw and `◐`
/// for those still running, then how many calls each made on average.
/// Omitted, not `--`, outside Code Mode until a script has run.
fn script_cells(s: &Snapshot, at_least: &str, p: Palette) -> Vec<Field> {
    let scripts = &s.scripts;
    let code_mode = s.mode.as_ref().and_then(|mode| mode.value.code_mode);
    if code_mode != Some(true) && scripts.started == 0 {
        return Vec::new();
    }
    let mut count = p.pair(
        "scripts",
        p.strong(&format!("{at_least}{}", scripts.started)),
    );
    // `◐` is ambiguous in width: a font that draws it wide spills it over
    // the next cell, so a space follows it rather than its count.
    for (n, mark, colour) in [
        (scripts.failed, "✗", p.bad),
        (scripts.running, "◐ ", p.active),
    ] {
        if n > 0 {
            count.0.push(Span::raw(" "));
            count.0.push(p.tint(&format!("{mark}{n}"), colour));
        }
    }
    let mut cells = vec![count];
    if scripts.started > 0 {
        let started = u64::from(scripts.started);
        let tenths = (u64::from(scripts.calls) * 10 + started / 2) / started;
        cells.push(p.pair(
            "calls/script",
            p.value(&format!("{}.{}", tenths / 10, tenths % 10)),
        ));
    }
    cells
}

/// `TodoWrite`'s list, or `TaskCreate`/`TaskUpdate`'s tasks — named `todo`, not
/// `plan`, since that already names the account's rate-limit windows here.
/// Omitted, not `--`, until one has been seen: most sessions use neither tool.
fn todo_cell(plan: Option<&Sample<Plan>>, at_least: &str, p: Palette) -> Option<Field> {
    let plan = &plan?.value;
    let total = plan
        .pending
        .saturating_add(plan.in_progress)
        .saturating_add(plan.completed);
    if total == 0 {
        return None;
    }
    let mut field = p.pair(
        "todo",
        p.strong(&format!("{at_least}{}/{total}", plan.completed)),
    );
    if plan.in_progress > 0 {
        field
            .0
            .push(p.label(&format!(" ({} active)", plan.in_progress)));
    }
    Some(field)
}

fn usage(
    s: &Snapshot,
    at_least: &str,
    reported: Reported<'_>,
    view: &HudView<'_>,
    p: Palette,
) -> Row {
    // Occupancy holds until the next request, so an idle session's is current.
    let mut context = vec![
        s.context_tokens
            .as_ref()
            .map_or_else(|| p.label("--"), |c| p.strong(&short_count(c.value))),
    ];
    if let Some(percent) = reported.context_percent {
        context.push(Span::raw(" "));
        context.push(p.meter(percent));
    }
    let t = s.totals;
    let sent = t.context();
    let hit = t
        .cache_read
        .saturating_mul(100)
        .checked_div(sent)
        .map_or_else(|| p.label("--"), |pct| p.value(&format!("{pct}%")));
    let mut cells = vec![Field(vec![p.heading("context")]), Field(context)];
    cells.extend(plan(reported, view, p));
    cells.extend([
        p.pair(
            "out",
            p.value(&format!("{at_least}{}", short_count(t.output))),
        ),
        p.pair("hit", hit),
        p.pair(
            "compacted",
            p.value(&format!("{at_least}{}", s.compactions)),
        ),
    ]);
    Row::new(cells)
}

/// The plan's five-hour and seven-day windows, those Claude Code reported, each
/// with when it resets. Once that has passed the share is the old window's, so
/// it shows `--` until Claude Code reports the new one.
fn plan(reported: Reported<'_>, view: &HudView<'_>, p: Palette) -> Vec<Field> {
    let Some(plan) = reported.plan else {
        return Vec::new();
    };
    [("5h", plan.five_hour), ("7d", plan.seven_day)]
        .into_iter()
        .filter_map(|(name, window)| {
            let window = window?;
            let reset = window.resets_at.zip(view.now);
            if reset.is_some_and(|(at, now)| at <= now.as_second()) {
                return Some(p.pair(name, p.label("--")));
            }
            let mut field = p.pair(name, p.meter(window.used_percent));
            let label = reset
                .zip(view.local_tz)
                .and_then(|((at, now), tz)| resets::label(at, now, tz, view.resets));
            if let Some(label) = label {
                field.0.push(Span::raw(" "));
                field.0.push(p.label(&format!("\u{21bb}{label}")));
            }
            Some(field)
        })
        .collect()
}

/// Every tool called since the read began, most called first.
fn tools(s: &Snapshot, tail_only: bool, p: Palette) -> Row {
    let tallies: Vec<Tally> = s
        .tool_counts
        .iter()
        .map(|count| Tally {
            name: display_name(&count.name),
            calls: count.calls,
            failed: count.failed,
        })
        .collect();
    let mut running: Vec<String> = Vec::new();
    for tool in s.tools.iter().filter(|t| t.status == ToolStatus::Started) {
        let name = display_name(tool.name.as_deref().unwrap_or("tool"));
        if !running.contains(&name) {
            running.push(name);
        }
    }
    // A script's own calls are written only once it ends.
    if s.scripts.running > 0 && !running.iter().any(|name| name == "REPL") {
        running.push("REPL".to_owned());
    }
    let label = if tail_only { "recent" } else { "tools" };
    let mut row = tools_row(label, &tallies, Some(&running), p);
    // After the calls cell: how many of them the scripts made.
    if s.scripts.calls > 0 {
        let in_scripts = Field(vec![
            p.strong(&s.scripts.calls.to_string()),
            p.label(" in scripts"),
        ]);
        row.cells.insert(2.min(row.cells.len()), in_scripts);
    }
    row
}

/// The account the tab's Claude Code sends its requests with, after the
/// health cells on a full HUD's `agents` row: the saved login's organization,
/// or, when its status hook says another credential is in use, that one
/// (`auth api key`), since the login's organization isn't the one billed.
/// Omitted, not `--`, with neither, and where the name holds an address.
pub(super) fn organization(view: &HudView<'_>, p: Palette) -> Option<Field> {
    let Metrics::Claude {
        snapshot, reported, ..
    } = view.metrics
    else {
        return None;
    };
    match reported.credential {
        None | Some(Credential::Login) => {
            let name = snapshot?.organization.as_deref()?;
            // A personal login's is named after its email address.
            if name.contains('@') {
                return None;
            }
            Some(p.pair("org", p.value(&safe_label(name))).clip(MAX_CELL))
        }
        Some(other) => Some(p.pair("auth", p.value(other.label()))),
    }
}

/// The subagents a full HUD's `agents` row ends in: each one's type and the
/// tool it runs now, or how it ended, for a minute after
/// (`Explore · Grep │ Plan · done`), as many as fit, at most
/// [`NAMED_SUBAGENTS`], and the rest counted (`+2 more`).
pub(super) fn subagents(view: &HudView<'_>, p: Palette) -> Option<Trailer> {
    let s = snapshot(view)?;
    let shown: Vec<&Subagent> = s
        .subagents
        .iter()
        .filter(|agent| still_shown(agent, view.now))
        .collect();
    if shown.is_empty() {
        return None;
    }
    let mut items: Vec<Field> = Vec::new();
    for agent in &shown {
        let mut spans = vec![p.strong(agent.agent_type.as_deref().unwrap_or("agent"))];
        let failed = agent
            .call
            .as_ref()
            .is_some_and(|call| s.failed_agent_calls.contains(call));
        let state = match agent.ended {
            Some(_) if failed => Some(p.tint("failed", p.bad)),
            Some(_) => Some(p.label("done")),
            None => agent
                .tool
                .as_deref()
                .map(|tool| p.value(&display_name(tool))),
        };
        if let Some(state) = state {
            spans.push(p.label(" · "));
            spans.push(state);
        }
        items.push(Field(spans));
    }
    Some(Trailer::List {
        items,
        most: NAMED_SUBAGENTS,
        separator: Field(vec![p.label(" │ ")]),
        more: p.label("").style,
    })
}

/// The compact HUD's count of the subagents running.
pub(super) fn running_subagents(view: &HudView<'_>, p: Palette) -> Option<Field> {
    let running = snapshot(view)?
        .subagents
        .iter()
        .filter(|agent| agent.ended.is_none())
        .count();
    (running > 0).then(|| p.pair("subagents", p.strong(&running.to_string())))
}

const fn snapshot<'a>(view: &HudView<'a>) -> Option<&'a Snapshot> {
    match view.metrics {
        Metrics::Claude { snapshot, .. } => snapshot,
        _ => None,
    }
}

/// Running, or finished within [`ENDED_SHOWN`] of `now`.
fn still_shown(agent: &Subagent, now: Option<Timestamp>) -> bool {
    let shown = i64::try_from(ENDED_SHOWN.as_secs()).unwrap_or(i64::MAX);
    match (agent.ended, now) {
        (Some(end), Some(now)) => now.as_second().saturating_sub(end.as_second()) <= shown,
        _ => true,
    }
}

/// spyc's own MCP tools read `spyc:` rather than their full MCP name.
fn display_name(name: &str) -> String {
    name.strip_prefix("mcp__spyc__")
        .map_or_else(|| name.to_owned(), |rest| format!("spyc:{rest}"))
}

#[cfg(test)]
mod tests {
    use jiff::Timestamp;
    use ratatui::style::Modifier;
    use ratatui::text::Span;

    use super::super::{Attention, Hooks, HudView, Metrics, lines};
    use crate::agent::claude_metrics::{
        Availability, Compaction, Mode, Plan, Sample, Snapshot, Tool, ToolCount, ToolStatus, Usage,
    };
    use crate::config::AgentHudMode;
    use crate::ui::theme::Theme;

    fn at(second: i64) -> Timestamp {
        Timestamp::from_second(1_791_892_800 + second).unwrap()
    }

    fn count(name: &str, calls: u32, failed: u32) -> ToolCount {
        ToolCount {
            name: name.into(),
            calls,
            failed,
        }
    }

    /// The screenshot's session: a compaction behind it, a call running.
    fn session() -> Snapshot {
        Snapshot {
            context_tokens: Some(Sample {
                at: at(1),
                value: 336_600,
            }),
            totals: Usage {
                input: 1_000,
                cache_write: 2_400_000,
                cache_read: 118_500_000,
                output: 370_200,
            },
            messages: 900,
            compactions: 1,
            mode: Some(Sample {
                at: at(1),
                value: Mode {
                    model: Some("claude-opus-5-5".into()),
                    effort: Some("xhigh".into()),
                    permission_mode: Some("auto".into()),
                    code_mode: None,
                },
            }),
            tool_counts: vec![
                count("Bash", 182, 3),
                count("Read", 41, 0),
                count("Edit", 23, 1),
                count("mcp__spyc__report_status", 19, 0),
                count("Grep", 6, 0),
            ],
            tools: vec![Tool {
                name: Some("Bash".into()),
                status: ToolStatus::Started,
                at: at(1),
                background: false,
                in_script: false,
            }],
            subagent_calls: 1,
            background_calls: 5,
            tools_complete: true,
            ..Snapshot::default()
        }
    }

    fn view(snapshot: Option<&Snapshot>, tail_only: bool) -> HudView<'_> {
        HudView {
            session: Some("537fb604-0a1b-478f-be17-3c76df17b585"),
            dot: Some(Span::raw("●")),
            attention: Attention::Working,
            note: None,
            repository: Some("spyc"),
            branch: Some("main"),
            elapsed_secs: Some(32 * 60),
            metrics: Metrics::Claude {
                snapshot,
                tail_only,
                reported: super::super::Reported::default(),
            },
            availability: snapshot.map(|_| Availability::Available),
            now: Some(at(10)),
            local_tz: None,
            resets: crate::config::AgentHudResets::Clock,
            hooks: Hooks::Reported,
            mcp_connections: 1,
            introduce: false,
        }
    }

    fn rows(view: &HudView<'_>, width: u16) -> Vec<String> {
        lines(view, AgentHudMode::Full, width, &Theme::default())
            .iter()
            .map(ToString::to_string)
            .collect()
    }

    /// A subagent that ended shows how for a minute after, by the strip's
    /// clock, though no read has dropped it since; one running always shows.
    #[test]
    fn an_ended_subagent_leaves_the_row_a_minute_after_by_the_strips_clock() {
        use crate::agent::claude_metrics::subagents::Subagent;
        let agent = |kind: &str, ended: Option<Timestamp>| Subagent {
            id: kind.to_owned(),
            calls: crate::agent::turn_facts::TurnFacts::default(),
            agent_type: Some(kind.to_owned()),
            call: None,
            tool: None,
            ended,
        };
        let snapshot = Snapshot {
            subagents: vec![agent("Explore", Some(at(0))), agent("Plan", None)],
            ..session()
        };
        let mut shown = view(Some(&snapshot), false);
        shown.now = Some(at(60));
        assert!(rows(&shown, 200)[3].contains("Explore · done"));
        shown.now = Some(at(61));
        let row = rows(&shown, 200)[3].clone();
        assert!(!row.contains("Explore"), "{row}");
        assert!(row.contains("Plan"), "{row}");
    }

    /// `◐` is ambiguous in width: a terminal whose font draws it wider than a
    /// cell spills it over the next one. What follows the mark anywhere on the
    /// HUD is a space, never a count or a name it would cover.
    #[test]
    fn nothing_is_drawn_where_the_running_mark_spills() {
        use crate::agent::claude_metrics::Scripts;
        let mut snapshot = Snapshot {
            tools: Vec::new(),
            scripts: Scripts {
                started: 41,
                calls: 122,
                failed: 2,
                running: 1,
                ..Scripts::default()
            },
            ..session()
        };
        snapshot.mode.as_mut().unwrap().value.code_mode = Some(true);
        let shown = rows(&view(Some(&snapshot), false), 200);
        let marks = shown
            .iter()
            .flat_map(|row| row.match_indices('◐').map(move |(at, _)| (row, at)));
        assert!(
            marks.clone().count() >= 2,
            "premise: the mark on both rows: {shown:?}"
        );
        for (row, at) in marks {
            let next = row[at + '◐'.len_utf8()..].chars().next();
            assert!(
                next.is_none_or(|c| c == ' '),
                "{next:?} is drawn where the mark spills: {row:?}"
            );
        }
    }

    /// A Code Mode session's scripts: how many, how many threw or still run,
    /// and how many calls each made, on the mode row; a running script on
    /// the tools row.
    #[test]
    fn a_code_mode_session_shows_its_scripts() {
        use crate::agent::claude_metrics::Scripts;
        let mut snapshot = Snapshot {
            tools: Vec::new(),
            scripts: Scripts {
                started: 41,
                calls: 122,
                failed: 2,
                running: 1,
                ..Scripts::default()
            },
            ..session()
        };
        snapshot.mode.as_mut().unwrap().value.code_mode = Some(true);
        let shown = rows(&view(Some(&snapshot), false), 200);
        assert!(shown[3].contains("scripts 41 ✗2"), "{shown:?}");
        assert!(shown[3].contains("calls/script 3.0"), "{shown:?}");
        assert!(shown[2].contains("◐ REPL"), "{shown:?}");
        assert!(
            shown[2].starts_with("│ tools       271 calls      122 in scripts   ✗ 4 failed"),
            "{shown:?}"
        );

        snapshot.scripts = Scripts::default();
        let none_yet = rows(&view(Some(&snapshot), true), 200);
        assert!(none_yet[3].contains("scripts ≥0"), "{none_yet:?}");
        assert!(!none_yet[3].contains("calls/script"), "{none_yet:?}");
        assert!(!none_yet[2].contains("in scripts"), "{none_yet:?}");
        assert!(none_yet[2].contains("◌ none"), "{none_yet:?}");

        snapshot.mode.as_mut().unwrap().value.code_mode = Some(false);
        assert!(!rows(&view(Some(&snapshot), false), 200)[3].contains("scripts"));
    }

    #[test]
    fn the_full_strip_reads_as_aligned_columns() {
        let snapshot = session();
        assert_eq!(
            rows(&view(Some(&snapshot), false), 120),
            [
                "● working     df17b585       opus-5-5 xhigh   spyc ⎇ main    32m",
                "│ context     336.6k         out 370.2k       hit 98%        compacted 1",
                "│ tools       271 calls      ✗ 4 failed       ◐ Bash         Bash 182 ✗3 · ✓ Read 41 · Edit 23 ✗1",
                "│ agents      1              background 5     hooks ✓        mcp ✓",
            ]
        );
    }

    #[test]
    fn context_is_a_token_count_and_a_compaction_forgets_it() {
        let mut snapshot = session();
        let live = rows(&view(Some(&snapshot), false), 160);
        assert!(
            !live[1].contains("336.6k%"),
            "no window size, so no percentage"
        );
        snapshot.context_tokens = None;
        snapshot.compaction = Some(Sample {
            at: at(2),
            value: Compaction {
                trigger: Some("auto".into()),
                pre_tokens: Some(442_230),
            },
        });
        snapshot.compactions = 2;
        let compacted = rows(&view(Some(&snapshot), true), 160);
        assert!(
            compacted[1].starts_with("│ context     --             out ≥370.2k"),
            "lifetime totals survive; a tail-only read says they may be more: {compacted:?}"
        );
        assert!(compacted[1].ends_with("compacted ≥2"));
        assert!(compacted[2].starts_with("│ recent "), "{compacted:?}");
    }

    #[test]
    fn an_unavailable_transcript_says_why_and_shows_nothing_measured() {
        let mut missing = view(None, false);
        missing.availability = Some(Availability::Missing);
        let missing = rows(&missing, 120);
        assert!(missing[0].contains("model --"), "{missing:?}");
        assert!(missing[1].starts_with("│ context") && missing[1].ends_with("transcript missing"));
        assert!(missing[2].starts_with("│ tools") && missing[2].ends_with("--"));
        assert!(missing[3].contains("background --"), "{missing:?}");
        let awaiting = rows(&view(None, false), 120);
        assert!(awaiting[1].ends_with("awaiting metrics"));
    }

    #[test]
    fn a_stale_model_is_dimmed_not_labelled() {
        let snapshot = session();
        let mut late = view(Some(&snapshot), false);
        let model_style = |view: &HudView<'_>| {
            let line = lines(view, AgentHudMode::Compact, 120, &Theme::default()).swap_remove(0);
            assert!(!line.to_string().contains("stale"));
            line.spans
                .iter()
                .find(|s| s.content == "opus-5-5")
                .unwrap()
                .style
        };
        assert!(!model_style(&late).add_modifier.contains(Modifier::DIM));
        late.now = Some(at(62));
        assert!(model_style(&late).add_modifier.contains(Modifier::DIM));
    }

    #[test]
    fn the_todo_cell_shows_completed_over_total_and_in_progress_when_any() {
        let mut snapshot = session();
        snapshot.plan = Some(Sample {
            at: at(1),
            value: Plan {
                pending: 1,
                in_progress: 2,
                completed: 4,
            },
        });
        let full = rows(&view(Some(&snapshot), false), 200);
        assert!(full[3].contains("todo 4/7 (2 active)"), "{full:?}");
        snapshot.plan.as_mut().unwrap().value.in_progress = 0;
        let idle = rows(&view(Some(&snapshot), false), 200);
        assert!(
            idle[3].contains("todo 4/5") && !idle[3].contains("active"),
            "{idle:?}"
        );
        snapshot.plan.as_mut().unwrap().value = Plan::default();
        let empty = rows(&view(Some(&snapshot), false), 200);
        assert!(
            !empty[3].contains("todo"),
            "nothing reported is omitted, not shown as --: {empty:?}"
        );
        assert!(!rows(&view(None, false), 200)[3].contains("todo"));
    }

    #[test]
    fn the_tool_row_collapses_to_totals_the_running_call_and_the_most_called() {
        let theme = Theme::default();
        let mut snapshot = session();
        snapshot.tool_counts = vec![
            count("Read", 41, 0),
            count("Bash", 18, 2),
            count("Grep", 3, 0),
        ];
        snapshot.tools.push(Tool {
            name: Some("mcp__spyc__report_status".into()),
            status: ToolStatus::Started,
            at: at(2),
            background: false,
            in_script: false,
        });
        let line = lines(
            &view(Some(&snapshot), false),
            AgentHudMode::Full,
            160,
            &theme,
        )
        .swap_remove(2);
        let text = line.to_string();
        assert!(text.contains("62 calls"), "{text}");
        assert!(
            text.contains("◐ Bash +1"),
            "two running, the first named: {text}"
        );
        assert!(
            text.ends_with("✓ Read 41 · Bash 18 ✗2 · ✓ Grep 3"),
            "{text}"
        );
        let style = |content: &str| {
            line.spans
                .iter()
                .find(|s| s.content == content)
                .unwrap()
                .style
        };
        assert_eq!(style("✗ 2").fg, Some(theme.diff_del_fg));
        assert_eq!(style("◐ ").fg, Some(theme.prompt_prefix));
        assert_eq!(style("✓ ").fg, Some(theme.diff_add_fg));
        snapshot.tools.clear();
        let idle = rows(&view(Some(&snapshot), false), 160);
        assert!(
            idle[2].contains("◌ none") && !idle[2].contains('◐'),
            "{idle:?}"
        );
        snapshot.tool_counts.clear();
        let none = rows(&view(Some(&snapshot), false), 160);
        assert!(
            none[2].contains("0 calls") && none[2].contains("0 failed"),
            "{none:?}"
        );
    }

    /// Claude Code's own figures, when its statusline reported them: this
    /// session's context share beside the token count, then the plan's windows,
    /// each coloured by how close it is to its limit.
    #[test]
    fn reported_shares_follow_the_context_and_are_coloured_by_level() {
        use crate::agent::claude_statusline::{RateWindow, Statusline};
        let theme = Theme::default();
        let snapshot = session();
        let plan = Statusline {
            five_hour: Some(RateWindow {
                used_percent: 23,
                resets_at: None,
            }),
            seven_day: Some(RateWindow {
                used_percent: 85,
                resets_at: None,
            }),
            ..Statusline::default()
        };
        let mut v = view(Some(&snapshot), false);
        v.metrics = Metrics::Claude {
            snapshot: Some(&snapshot),
            tail_only: false,
            reported: super::super::Reported {
                context_percent: Some(55),
                plan: Some(&plan),
                credential: None,
            },
        };
        let line = lines(&v, AgentHudMode::Compact, 200, &theme).swap_remove(1);
        let text = line.to_string();
        assert!(text.starts_with("│ context     336.6k 55%"), "{text}");
        assert!(
            text.find("5h 23%").unwrap() < text.find("7d 85%").unwrap()
                && text.find("7d 85%").unwrap() < text.find("out ").unwrap(),
            "{text}"
        );
        let fg = |content: &str| {
            line.spans
                .iter()
                .find(|s| s.content == content)
                .unwrap()
                .style
                .fg
        };
        assert_eq!(fg("23%"), Some(theme.diff_add_fg));
        assert_eq!(fg("55%"), Some(theme.prompt_prefix));
        assert_eq!(fg("85%"), Some(theme.diff_del_fg));
        let plain = rows(&view(Some(&snapshot), false), 200);
        assert!(
            !plain[1].contains('%') || plain[1].contains("hit "),
            "{plain:?}"
        );
        assert!(
            !plain[1].contains("5h") && !plain[1].contains("7d"),
            "nothing reported, nothing shown"
        );
    }

    /// The usage row for plan windows resetting `five` and `seven` seconds
    /// after `at(0)`, read at `at(0)` in Toronto (UTC-4; `at(0)` is 8am there,
    /// on a Tuesday).
    fn plan_row(five: i64, seven: i64, resets: crate::config::AgentHudResets) -> String {
        use crate::agent::claude_statusline::{RateWindow, Statusline};
        let snapshot = session();
        let plan = Statusline {
            five_hour: Some(RateWindow {
                used_percent: 23,
                resets_at: Some(at(five).as_second()),
            }),
            seven_day: Some(RateWindow {
                used_percent: 85,
                resets_at: Some(at(seven).as_second()),
            }),
            ..Statusline::default()
        };
        let toronto = jiff::tz::TimeZone::fixed(jiff::tz::Offset::from_hours(-4).unwrap());
        let mut v = view(Some(&snapshot), false);
        v.now = Some(at(0));
        v.local_tz = Some(&toronto);
        v.resets = resets;
        v.metrics = Metrics::Claude {
            snapshot: Some(&snapshot),
            tail_only: false,
            reported: super::super::Reported {
                context_percent: None,
                plan: Some(&plan),
                credential: None,
            },
        };
        lines(&v, AgentHudMode::Compact, 200, &Theme::default())
            .swap_remove(1)
            .to_string()
    }

    const HOUR: i64 = 3600;
    const DAY: i64 = 24 * HOUR;

    #[test]
    fn each_plan_window_says_when_it_resets_in_local_clock_time() {
        let clock = crate::config::AgentHudResets::Clock;
        // 3:40pm today, and 9am Thursday.
        let text = plan_row(7 * HOUR + 40 * 60, 2 * DAY + HOUR, clock);
        assert!(text.contains("5h 23% ↻3:40pm"), "{text}");
        assert!(text.contains("7d 85% ↻Thu 9am"), "{text}");
    }

    #[test]
    fn a_countdown_says_how_long_until_each_window_resets() {
        let countdown = crate::config::AgentHudResets::Countdown;
        let text = plan_row(2 * HOUR + 5 * 60, 3 * DAY + 4 * HOUR, countdown);
        assert!(text.contains("5h 23% ↻2h05m"), "{text}");
        assert!(text.contains("7d 85% ↻3d4h"), "{text}");
    }

    /// Once a window has reset, its reported share belongs to the window
    /// before, so the strip stops claiming it.
    #[test]
    fn a_window_past_its_reset_shows_no_share() {
        let text = plan_row(-1, DAY, crate::config::AgentHudResets::Clock);
        assert!(text.contains("5h --"), "{text}");
        assert!(!text.contains("23%"), "{text}");
        assert!(text.contains("7d 85% ↻Wed 8am"), "{text}");
    }
}
