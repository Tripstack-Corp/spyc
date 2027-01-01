//! Reconcile the one visible agent strip consumer, for a Codex, Claude Code
//! or Antigravity tab, through effects. Metric wakes supplement the display
//! without changing the agent's semantic activity, but for what a Claude Code
//! session file says of its turns (`agent_status/session_file.rs`).

use jiff::Timestamp;
use ratatui::layout::Rect;

use super::state::agent_hud::{Binding, ConsumerChange, Feed, Target, Update};
use super::{App, Deadline, Effect, RunCtx};
use crate::config::AgentHudMode;
use crate::pane::{TabEntry, TabInfo};
use crate::state::sessions::AgentKind;
use crate::ui::agent_hud::Strip;

pub(in crate::app) mod collector;
mod diagnostics;

/// What `learned.json` counts the strip's hint under.
const HINT: &str = "agent_hud";

impl App {
    /// The strip under the tab in view. An image shown over the window covers
    /// it and leaves its rows, or the agent would be told two sizes for a look.
    pub(super) fn active_strip(&self) -> Strip {
        let tabs = self.runtime.project().pane_tabs.as_ref();
        tabs.map_or(Strip::NONE, |tabs| {
            self.tab_strip(&tabs.tabs()[tabs.active_index()])
        })
    }

    /// The strip under the active project's tab `entry`, once it is in view:
    /// none where no program runs, as one that ended or a tab brought back so.
    pub(super) fn tab_strip(&self, entry: &TabEntry) -> Strip {
        if entry.pane.is_closed() || entry.pane.exit_status().is_some() {
            return Strip::NONE;
        }
        self.strip_for(entry.info.agent().kind(), entry.info.feeds_strip())
    }

    /// The strip under a program that runs as `kind`, its size decided before
    /// it starts. One nobody asked for shows only where something is `fed` to
    /// it: with no hooks and no conversation its rows would stay empty.
    pub(super) fn strip_for(&self, kind: AgentKind, fed: bool) -> Strip {
        match self.agent_hud_asked() {
            _ if feed(kind).is_none() => Strip::NONE,
            Some(mode) => Strip::Asked(mode),
            None if fed => Strip::Unasked,
            None => Strip::NONE,
        }
    }

    /// The mode the user named, by `:agent hud` or in a file of their own.
    pub(super) fn agent_hud_asked(&self) -> Option<AgentHudMode> {
        let project = self.state.active_project();
        project.pane.agent_hud.mode(project.config.pane.agent_hud)
    }

    /// The mode in force, whether or not the active pane can show it.
    pub(super) fn agent_hud_preference(&self) -> AgentHudMode {
        self.agent_hud_asked().unwrap_or_default()
    }

    /// How to turn the strip off, on its rule until the user names a mode,
    /// opens the strip's menu or turns hints off.
    pub(super) fn agent_hud_hint(&self) -> Option<&'static str> {
        let shown = self.agent_hud_asked().is_none()
            && self.key_hints().teaches()
            && self.state.learned.count(HINT) == 0;
        shown.then_some(":agent hud off hides this")
    }

    /// The hint has served: the write that records it.
    pub(super) fn learn_agent_hud(&mut self) -> Option<Effect> {
        self.learn(HINT)
    }

    /// Whether the active agent has nothing to show yet under a strip the user
    /// didn't ask for, whose rows then say what they will hold.
    pub(super) fn introduces_agent_hud(&self, info: &TabInfo) -> bool {
        let hud = &self.state.active_project().pane.agent_hud;
        let waiting = match self.active_agent_hud_update() {
            Some(Update::Codex(_)) => false,
            Some(update) => update.availability() == crate::agent::tail::Availability::Missing,
            None => hud.looked_again || self.agent_hud_target().is_none(),
        };
        waiting && self.agent_hud_asked().is_none() && info.statusline.is_none()
    }

    /// The strip's rows as the window shows them: none under an image.
    fn agent_hud_rect(&self) -> Option<Rect> {
        if self.view.image_view.is_some() {
            return None;
        }
        let (cols, rows) = self.view.term_size;
        self.frame_layout(Rect::new(0, 0, cols, rows)).agent_hud
    }

    pub(super) fn agent_hud_target(&self) -> Option<Target> {
        self.agent_hud_rect()?;
        let info = self.runtime.project().pane_tabs.as_ref()?.active_info();
        let feed = feed(info.agent().kind())?;
        let hud = &self.state.active_project().pane.agent_hud;
        let (session, home) = match feed {
            Feed::Codex => (&info.codex_session_id, info.codex_home.as_ref()),
            // The tab's own home, else spyc's; its launch record isn't read
            // here, and only a report or a restore pins a session to show.
            Feed::Claude => (
                &info.live_session_id,
                info.claude_home.as_ref().or(hud.claude_home.as_ref()),
            ),
            Feed::Agy => (&info.live_session_id, hud.agy_home.as_ref()),
        };
        let session = session
            .as_deref()
            .filter(|id| crate::state::sessions::is_uuid(id))?;
        let home = home.filter(|home| home.is_absolute())?;
        Some(Target {
            feed,
            pane_id: info.id.clone(),
            session_id: session.to_owned(),
            home: home.clone(),
        })
    }

    /// Whether terminal row `y` is one of the visible strip's rows.
    pub(super) fn on_agent_hud(&self, y: u16) -> bool {
        self.agent_hud_rect()
            .is_some_and(|strip| (strip.y..strip.bottom()).contains(&y))
    }

    /// A statusline report from `pane_id`'s Claude Code or Antigravity tab.
    /// Only a live tab running one of those agents keeps one.
    pub(super) fn land_statusline(
        &mut self,
        pane_id: &str,
        statusline: crate::agent::claude_statusline::Statusline,
    ) {
        let Some(tabs) = self.runtime.project_mut().pane_tabs.as_mut() else {
            return;
        };
        if let Some(entry) = tabs.tabs_mut().iter_mut().find(|e| e.info.id == pane_id)
            && !entry.pane.is_closed()
            && matches!(
                entry.info.agent().kind(),
                AgentKind::Claude | AgentKind::Agy
            )
        {
            entry.info.land_statusline(statusline, Timestamp::now());
        }
    }

    pub(super) fn active_agent_hud_update(&self) -> Option<&Update> {
        self.state
            .active_project()
            .pane
            .agent_hud
            .update_for(&self.agent_hud_target()?)
    }

    pub(super) fn execute_agent_hud(&mut self, binding: Option<Binding>) {
        if binding.as_ref() != self.state.active_project().pane.agent_hud.binding.as_ref() {
            return;
        }
        self.runtime.agent_hud = binding
            .map(|binding| collector::Collector::start(binding, self.runtime.pane_wake_tx.clone()));
    }

    pub(super) fn apply_agent_hud_updates(&mut self) -> bool {
        let target = self.agent_hud_target();
        let Some(collector) = self.runtime.agent_hud.as_mut() else {
            return false;
        };
        let Some(update) = collector.take() else {
            return false;
        };
        if !target.as_ref().is_some_and(|target| {
            self.state
                .active_project()
                .pane
                .agent_hud
                .binding
                .as_ref()
                .is_some_and(|b| target.matches(b) && update.is_for(b))
        }) {
            return false;
        }
        let work = collector.work();
        self.land_agent_hud_update(update, work, Timestamp::now())
    }

    pub(super) fn land_agent_hud_update(
        &mut self,
        update: Update,
        work: (u64, u64),
        now: Timestamp,
    ) -> bool {
        let Some(rect) = self.agent_hud_rect() else {
            return false;
        };
        let before = self.agent_hud_lines(rect);
        self.state
            .active_project_mut()
            .pane
            .agent_hud
            .accept(update, work, now);
        self.hear_session_file(now);
        before != self.agent_hud_lines(rect)
    }

    pub(super) fn settle_agent_hud(
        &mut self,
        now: std::time::Instant,
        ctx: &mut RunCtx,
    ) -> Vec<Effect> {
        let target = self.agent_hud_target();
        let change = self
            .state
            .active_project_mut()
            .pane
            .agent_hud
            .set_target(target)
            .or_else(|| self.collector_lag());
        if change.is_some() {
            ctx.draw.mark(3);
        }
        let wall = Timestamp::now();
        let rect = self.agent_hud_rect();
        // What can change the strip on its own since the last settle: a plan
        // window reset or a countdown ticked over, another minute of the
        // agent's, a sample gone stale, the system's zone. Its lines are laid
        // out, to compare, only then.
        let hud = &self.state.active_project().pane.agent_hud;
        let edge_passed = rect
            .and(hud.as_of)
            .and_then(|since| self.agent_hud_edge(since))
            .is_some_and(|edge| edge <= wall.as_second());
        let aged = hud.ages_by(wall);
        let tz = rect.and_then(|_| self.moved_local_tz());
        let before = rect
            .filter(|_| edge_passed || aged || tz.is_some())
            .map(|rect| (rect, self.agent_hud_lines(rect)));
        if let Some(tz) = tz {
            self.view.local_tz = tz;
        }
        self.state.active_project_mut().pane.agent_hud.as_of = Some(wall);
        if before.is_some_and(|(rect, lines)| lines != self.agent_hud_lines(rect)) {
            ctx.draw.mark(3);
        }
        let next = [
            self.state.active_project().pane.agent_hud.next_expiry(wall),
            rect.and_then(|_| self.agent_hud_edge(wall)),
        ]
        .into_iter()
        .flatten()
        .min();
        match next {
            Some(epoch) => {
                let delay = epoch.saturating_sub(wall.as_second()) as u64;
                if let Some(when) = now.checked_add(std::time::Duration::from_secs(delay)) {
                    ctx.scheduler.arm(Deadline::AgentHudExpiry, when);
                } else {
                    ctx.scheduler.disarm(Deadline::AgentHudExpiry);
                }
            }
            None => ctx.scheduler.disarm(Deadline::AgentHudExpiry),
        }
        change.map_or_else(Vec::new, |change| {
            vec![Effect::AgentHud(match change {
                ConsumerChange::Start(binding) => Some(binding),
                ConsumerChange::Stop => None,
            })]
        })
    }

    /// The process runs one collector and each project keeps its own
    /// binding, so after a switch the project in view can hold a binding the
    /// collector isn't following, its target unchanged since it was last in
    /// view: start one on it, or stop the one following a project out of view.
    ///
    /// The collector started may reuse a binding whose earlier collector was
    /// cancelled. That is safe because results reach the Model only through
    /// the collector in `runtime.agent_hud`, each with its own channel, so a
    /// dropped one's never land. Each return re-runs the bounded startup
    /// lookup off the loop thread, as a tab switch does.
    fn collector_lag(&self) -> Option<ConsumerChange> {
        let bound = self.state.active_project().pane.agent_hud.binding.as_ref();
        let followed = self.runtime.agent_hud.as_ref().map(|c| &c.binding);
        (bound != followed).then(|| {
            bound
                .cloned()
                .map_or(ConsumerChange::Stop, ConsumerChange::Start)
        })
    }

    /// When the strip next changes on its own but for a sample going stale: its
    /// plan cells, or the minutes its agent has run.
    fn agent_hud_edge(&self, now: Timestamp) -> Option<i64> {
        let edges = [self.agent_hud_reset_edge(now), self.agent_hud_minute(now)];
        edges.into_iter().flatten().min()
    }

    /// When the agent in view has run another whole minute.
    fn agent_hud_minute(&self, now: Timestamp) -> Option<i64> {
        let tabs = self.runtime.project().pane_tabs.as_ref()?;
        let started = i64::try_from(tabs.active_info().agent_epoch_secs()).ok()?;
        let minutes = now.as_second().saturating_sub(started).max(0) / 60;
        started.checked_add((minutes + 1) * 60)
    }

    /// When the strip's plan cells next change on their own: a window
    /// resetting, a countdown ticking over, or (in `countdown` mode) a pace
    /// run-out estimate changing or clearing.
    fn agent_hud_reset_edge(&self, now: Timestamp) -> Option<i64> {
        let style = self.state.active_project().config.pane.agent_hud_resets;
        self.agent_hud_reset_windows()
            .into_iter()
            .flat_map(|w| {
                let reset = crate::ui::agent_hud::resets::next_change(w.resets_at, now, style);
                let pace = (style == crate::config::AgentHudResets::Countdown)
                    .then_some(w.pace)
                    .flatten()
                    .and_then(|(used_x100, win_secs)| {
                        crate::ui::agent_hud::resets::next_pace_change(
                            used_x100,
                            w.resets_at,
                            win_secs,
                            now,
                        )
                    });
                [reset, pace]
            })
            .flatten()
            .min()
    }

    /// The system's zone, when it isn't the one the strip reads, so a laptop
    /// that changes zone reads its new local time. jiff caches the lookup, so
    /// this is cheap to repeat.
    fn moved_local_tz(&self) -> Option<jiff::tz::TimeZone> {
        let tz = jiff::tz::TimeZone::system();
        (tz != self.view.local_tz).then_some(tz)
    }

    pub(super) fn cmd_agent_hud(&mut self, args: &str) -> Vec<Effect> {
        let mut words = args.split_whitespace();
        let command = words.next();
        if words.next().is_some() {
            return self.agent_hud_usage();
        }
        if matches!(command, Some("info" | "dump")) {
            let mut pager = crate::ui::pager::PagerView::new_plain(
                "agent HUD sources",
                diagnostics::lines(self),
            );
            pager.saveable = true;
            self.set_pager(pager);
            return Vec::new();
        }
        let Some(mode) = command.and_then(AgentHudMode::parse) else {
            return self.agent_hud_usage();
        };
        self.state.say_agent_hud(mode);
        self.clear_pane_selection();
        self.state.flash_info(match mode {
            AgentHudMode::Off => {
                "agent HUD: off in every project; for good: [pane] agent_hud = \"off\" in ~/.spycrc.toml".to_owned()
            }
            _ => format!("agent HUD: {} in every project", mode.as_str()),
        });
        self.learn_agent_hud().into_iter().collect()
    }

    fn agent_hud_usage(&mut self) -> Vec<Effect> {
        self.state
            .flash_info("usage: :agent hud off|compact|full|info|dump");
        Vec::new()
    }
}

/// The agents whose session files can feed the strip.
pub(super) const fn feed(kind: AgentKind) -> Option<Feed> {
    match kind {
        AgentKind::Codex => Some(Feed::Codex),
        AgentKind::Claude => Some(Feed::Claude),
        AgentKind::Agy => Some(Feed::Agy),
        _ => None,
    }
}

#[cfg(test)]
thread_local! {
    static LINES_BUILT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The strip's lines are being laid out ([`lines_built`]).
#[cfg(test)]
pub(super) fn note_lines_built() {
    LINES_BUILT.set(LINES_BUILT.get() + 1);
}

/// How often this thread has laid the strip's lines out since it last asked.
#[cfg(test)]
fn lines_built() -> usize {
    LINES_BUILT.take()
}

#[cfg(test)]
mod tests;
