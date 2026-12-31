//! `:start-held`, and its row in a held tab's menu (#2018): start every tab a
//! restore left unstarted (`TabInfo::held`) in the project in view, as `^a R`
//! starts one: a copy's, one held for the prompt its command may give, and one
//! that a restore left ended (#2788).
//!
//! It asks once, naming each command, since each may do again what the
//! original did or still does, or send its prompt again; nothing here can
//! tell which. A tab spyc has reason to think still runs without it (its jar
//! holds the program, or was lost with the program left) is never among them:
//! `^a R` asks about, or refuses, that one itself, and it is counted in what
//! this says. The answer starts the tabs the question named, each looked at
//! again first: one started, closed or changed since is left as it is.

use crossterm::event::{KeyCode, KeyEvent};

use super::super::pane_tabs::lacks_its_codex_home;
use super::super::{App, Effect, Mode, Prompt, PromptKind, TabEntry};

/// What a tab left ended may do once started, as its row says it.
const ENDED: &str = "may do again what it did";

/// A held tab the question names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldTab {
    /// The tab's id, by which the answer finds it.
    id: String,
    /// The command it starts.
    command: String,
    /// Whether a copy of a session held it.
    copied: bool,
    /// Whether its program had ended, and nothing else held it.
    ended: bool,
    /// Its row in the question, cleaned for the screen.
    pub row: String,
}

/// `:start-held`.
pub(in crate::app) fn cmd_start_held(app: &mut App, _: &str) -> Vec<Effect> {
    app.ask_to_start_held()
}

/// `n` things called `what`, in words.
fn counted(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// Why it asks before it starts `tabs`.
fn why_ask(tabs: &[HeldTab]) -> &'static str {
    let ended = |tab: &HeldTab| tab.ended;
    if tabs.iter().any(|tab| tab.copied) {
        "This is a copy of a session, and each may do again what its original did, \
         or still does."
    } else if tabs.iter().all(ended) {
        "Each has ended, and may do again what it did."
    } else if tabs.iter().any(ended) {
        "Each may do again what it did, or send again a prompt that was sent already."
    } else {
        "Each may send again a prompt that was sent already."
    }
}

impl App {
    /// Ask whether to start the held tabs of the project in view, or say that
    /// there are none to start.
    pub(in crate::app) fn ask_to_start_held(&mut self) -> Vec<Effect> {
        let tabs = self.held_to_start();
        if tabs.is_empty() {
            let left = self.left_running();
            self.state
                .flash_info(format!("start-held: no held tab to start here{left}"));
            return Vec::new();
        }
        let why = why_ask(&tabs);
        let question = format!("Start {}? {why}", counted(tabs.len(), "held tab"));
        let project = self.state.active;
        let question = Prompt::simple(PromptKind::StartHeld { project, tabs }, question);
        // A key typed ahead of it was meant for something else.
        self.state.mode = Mode::Prompting(question.answered_once_drawn());
        self.view.needs_full_repaint = true;
        Vec::new()
    }

    /// The answer: `y` starts the tabs the question named, and any other key
    /// none.
    pub(in crate::app) fn handle_start_held_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let asked = std::mem::replace(&mut self.state.mode, Mode::Normal);
        self.view.needs_full_repaint = true;
        let Mode::Prompting(Prompt {
            kind: PromptKind::StartHeld { project, tabs },
            ..
        }) = asked
        else {
            return Vec::new();
        };
        if !matches!(key.code, KeyCode::Char('y' | 'Y')) || project != self.state.active {
            self.state.flash_info("start-held: nothing was started");
            return Vec::new();
        }
        let started = self.start_held(&tabs);
        let left = self.left_running();
        let said = format!("starting {}{left}", counted(started, "held tab"));
        if started < tabs.len() {
            let not = tabs.len() - started;
            self.state.flash_error(format!(
                "start-held: {said}; {not} not started: ^a R on it says why"
            ));
        } else {
            self.state.flash_info(format!("start-held: {said}"));
        }
        Vec::new()
    }

    /// Start each of `asked` that is still held as it was, in its own slot,
    /// the tab in view and the focus staying; how many it started.
    fn start_held(&mut self, asked: &[HeldTab]) -> usize {
        let focus = self.state.active_project().focus;
        let mut started = 0;
        for tab in asked {
            // Looked at one by one: a start may take a while to answer.
            let now = self.held_to_start();
            if !(now.iter()).any(|t| t.id == tab.id && t.command == tab.command) {
                continue;
            }
            let Some(idx) = self.tab_position(&tab.id) else {
                continue;
            };
            // As `^a R` refuses one (`restart_active_tab_now`).
            let tabs = self.runtime.project().pane_tabs.as_ref();
            if tabs.is_some_and(|t| lacks_its_codex_home(&t.tabs()[idx].info)) {
                continue;
            }
            self.restart_tab_now(idx);
            // One on another host keeps its id through its start.
            started += usize::from(!self.held_to_start().iter().any(|t| t.id == tab.id));
        }
        self.state.active_project_mut().focus = focus;
        started
    }

    /// Number the question's rows again, in the tabs' order: a tab has moved
    /// while it is up.
    pub(in crate::app) fn renumber_held_question(&mut self) {
        let is_held = |mode: &Mode| matches!(mode, Mode::Prompting(p) if matches!(p.kind, PromptKind::StartHeld { .. }));
        if !is_held(&self.state.mode) {
            return;
        }
        let (now, here) = (self.held_to_start(), self.state.active);
        if let Mode::Prompting(Prompt {
            kind: PromptKind::StartHeld { project, tabs },
            ..
        }) = &mut self.state.mode
            && *project == here
        {
            let place = |tab: &HeldTab| now.iter().position(|t| t.id == tab.id);
            tabs.sort_by_key(|tab| place(tab).unwrap_or(now.len()));
            for tab in tabs {
                if let Some(at) = place(tab) {
                    tab.row.clone_from(&now[at].row);
                }
            }
        }
    }

    /// Where the tab `id` is in the project in view; `None` once the start of
    /// one that runs here has replaced it.
    fn tab_position(&self, id: &str) -> Option<usize> {
        let tabs = self.runtime.project().pane_tabs.as_ref()?;
        tabs.tabs().iter().position(|e| e.info.id == id)
    }

    /// The held tabs of the project in view that may be started together.
    fn held_to_start(&self) -> Vec<HeldTab> {
        let tabs = self.runtime.project().pane_tabs.as_ref();
        (tabs.into_iter().flat_map(|t| t.tabs().iter().enumerate()))
            .filter(|(idx, _)| !self.may_run_without_spyc(*idx))
            .filter_map(|(idx, entry)| held_tab(idx, entry))
            .collect()
    }

    /// What follows on the tabs of the project in view whose programs may
    /// still run without this spyc, when there are some.
    fn left_running(&self) -> String {
        let tabs = self.runtime.project().pane_tabs.as_ref();
        let all = tabs.map_or(0, |t| t.tabs().len());
        match (0..all).filter(|i| self.may_run_without_spyc(*i)).count() {
            0 => String::new(),
            1 => "; 1 tab's program may still run: ^a R there asks first".into(),
            n => format!("; {n} tabs' programs may still run: ^a R there asks first"),
        }
    }
}

/// The tab at `idx`, `entry`, as the question names it, when a restore held it or
/// left it ended.
fn held_tab(idx: usize, entry: &TabEntry) -> Option<HeldTab> {
    let info = &entry.info;
    let ended = !info.held() && entry.came_back_ended();
    if !info.held() && !ended {
        return None;
    }
    let far = info.far.as_ref().map(|far| far.host.as_str());
    let sends = crate::agent::behind_a_shell::command_gives_a_prompt(&info.command);
    let doubt = info.copy_of.as_deref().map_or_else(
        || {
            (if ended {
                ENDED
            } else {
                "sends any prompt again"
            })
            .to_owned()
        },
        |by| may_do_again(far.unwrap_or(by), sends),
    );
    let command = crate::shell::assignments::without_values(&info.command);
    Some(HeldTab {
        id: info.id.clone(),
        command: info.command.clone(),
        copied: info.copy_of.is_some(),
        ended,
        row: format!(
            "tab {}: {}   ({})",
            idx + 1,
            crate::app::startup_tabs::shown(&command),
            spyc_jar::clean::shown_name(&doubt)
        ),
    })
}

/// What a copy's tab, whose original ran on `host`, may do again once started,
/// and whether it `sends` a prompt.
fn may_do_again(host: &str, sends: bool) -> String {
    let host = spyc_jar::clean::shown_name(host);
    if sends {
        format!("may still run on {host}; sends any prompt again")
    } else {
        format!("may still run on {host}")
    }
}
