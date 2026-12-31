//! The `:command` registry — the single source of truth for the colon-command
//! surface (names, executable handler, completion visibility).
//!
//! Lives in the `app` layer (not `state`) because a [`CommandSpec`] carries an
//! `App`-level handler fn-pointer ([`CmdHandler::App`]) for the terminal-
//! touching commands. The Model (`AppState::dispatch_command`) consults only
//! [`command_layer`], whose signature is `App`-free, so the dependency stays
//! one-way (Model → routing metadata; App → handlers).
//!
//! **The compile-time guarantee:** a `CmdHandler::App` entry can't be
//! constructed without naming its handler fn, so a registered command with no
//! implementation is a *build error* — not the runtime "unknown command" flash
//! it used to be (which bit `:undo` in v1.41.1).
//!
//! Extracted from `app/state.rs` (MVU last-mile, Part A).

use super::{
    App, Effect, activity_diagnostics, agent_board, clipboard, commands, events, lua, make_menu,
    menu_hints, pane_tabs, project_move, projects, remote_hosts, remote_tabs, stderr_log,
};

/// Which dispatch layer owns a named `:command`. An `App`-free routing
/// discriminant consulted by the Model (`AppState::dispatch_command`); the
/// concrete behaviour lives in [`CmdHandler`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CmdLayer {
    /// Resolved entirely by `AppState::dispatch_command` (pure-domain —
    /// `Handled` / `OpenPager` / `Quit` / `Post`).
    Pure,
    /// `AppState::dispatch_command` returns `NotHandled`; the terminal-
    /// touching handler runs at the App layer ([`CmdHandler::App`]).
    App,
}

/// The executable handler for a registered `:command`.
pub enum CmdHandler {
    /// Handled by `AppState::dispatch_command` (the pure method). Those arms
    /// are already test-guarded by `command_table_dispatches_without_unknown`,
    /// so no fn-pointer is needed here.
    Pure,
    /// Handled by this fn at the App layer. Receives the trimmed argument
    /// string (everything after the command name); returns the effects to run.
    App(fn(&mut App, &str) -> Vec<Effect>),
}

impl CmdHandler {
    const fn layer(&self) -> CmdLayer {
        match self {
            Self::Pure => CmdLayer::Pure,
            Self::App(_) => CmdLayer::App,
        }
    }
}

/// A registered `:command` base name.
///
/// **THE single source of truth for the `:command` surface**. Replaces the
/// former hand-synced trio that bred the "unknown command" footgun (bit `:undo`
/// in v1.41.1, `:limit`): the `NotHandled` allowlist in
/// [`AppState::dispatch_command`], the matchers in `App::dispatch_command`, and
/// the old `SPYC_COMMANDS` completion list. Now the routing, the App-layer
/// handlers, and tab-completion all DERIVE from this table. With the handler
/// fn-pointer carried inline, a missing App-layer arm is a compile error.
///
/// Special prefixes `!` / `;` (free-form shell args) are intentionally absent:
/// they're symbol-dispatched in both layers and don't name-complete.
pub struct CommandSpec {
    pub name: &'static str,
    pub handler: CmdHandler,
    /// Offered in `:`-command tab-completion. (Every command is today; the
    /// flag lets a future internal-only command opt out without a 2nd list.)
    pub completion: bool,
}

impl CommandSpec {
    /// The dispatch layer owning this command (derived from its handler).
    pub const fn layer(&self) -> CmdLayer {
        self.handler.layer()
    }
}

const fn pure(name: &'static str) -> CommandSpec {
    CommandSpec {
        name,
        handler: CmdHandler::Pure,
        completion: true,
    }
}

const fn app(name: &'static str, handler: fn(&mut App, &str) -> Vec<Effect>) -> CommandSpec {
    CommandSpec {
        name,
        handler: CmdHandler::App(handler),
        completion: true,
    }
}

/// The command registry. Sorted by `name` for deterministic completion
/// output (enforced by `command_table_is_sorted_and_unique`).
pub const COMMAND_TABLE: &[CommandSpec] = &[
    app("about", commands::cmd_about),
    app("activity", commands::cmd_activity),
    app("agent", commands::cmd_agent),
    app("archive", commands::cmd_archive),
    app("attach", project_move::cmd_attach),
    app("bnext", commands::cmd_bnext),
    app("board", agent_board::files::cmd_board),
    app("bprev", commands::cmd_bprev),
    pure("cd"),
    app("chmod", commands::cmd_chmod),
    app("copy-answer", clipboard::answer::cmd_copy_answer),
    app("date", commands::cmd_date),
    app("detach", project_move::cmd_detach),
    app("diff", App::cmd_diff),
    app("dump-scrollback", commands::cmd_dump_scrollback),
    app("events", events::cmd_events),
    app("exec", commands::cmd_exec),
    app("fg", commands::cmd_fg),
    app("filetype", commands::cmd_filetype),
    app("graveyard", commands::cmd_graveyard),
    app("grep", commands::cmd_grep),
    app("hints", menu_hints::cmd_hints),
    app("hooks", commands::cmd_hooks),
    app("images", commands::cmd_images),
    pure("limit"),
    app("log", events::cmd_events),
    app("longlist", commands::cmd_longlist),
    app("lua", lua::cmd_lua),
    app("make", make_menu::cmd_make),
    pure("marks"),
    app("mouse", commands::cmd_mouse),
    pure("name"),
    app("notify", commands::cmd_notify),
    app("order", projects::cmd_order),
    app("pane-info", activity_diagnostics::pane_info::cmd_pane_info),
    app("pane-to-task", commands::cmd_pane_to_task),
    app("pause", commands::cmd_pause),
    pure("project"),
    app("prompt", App::cmd_prompt),
    pure("q"),
    pure("quit"),
    app("remote", remote_hosts::cmd_remote),
    app("resume", commands::cmd_resume),
    pure("set"),
    app("setenv", commands::cmd_setenv),
    app("skill", App::cmd_skill),
    pure("sort"),
    app(
        "start-held",
        super::session_restore::start_held::cmd_start_held,
    ),
    pure("startdir"),
    app("startup-tabs", App::cmd_startup_tabs),
    app("stderr", stderr_log::cmd_stderr),
    app("tab", remote_tabs::cmd_tab),
    app("tab-order", pane_tabs::order::cmd_tab_order),
    app("task", commands::cmd_task),
    app("task-drop", commands::cmd_task_drop),
    app("task-to-pane", commands::cmd_task_to_pane),
    app("undo", commands::cmd_undo),
    app("unsetenv", commands::cmd_unsetenv),
    app("upgrade", super::detach::cmd_upgrade),
    pure("version"),
    pure("whoami"),
    app("why-git", commands::cmd_why_git),
    app("why-status", commands::cmd_why_status),
    app("yank-lines", commands::cmd_yank_lines),
];

/// The registered spec for `name` (the first whitespace-delimited word of a
/// typed `:command`), or `None` if `name` is not registered.
pub fn lookup(name: &str) -> Option<&'static CommandSpec> {
    COMMAND_TABLE.iter().find(|c| c.name == name)
}

/// The layer owning `name`, or `None` if `name` is not registered.
pub fn command_layer(name: &str) -> Option<CmdLayer> {
    lookup(name).map(CommandSpec::layer)
}

/// What a flash says of `input`, typed at `:` and in no table: named without
/// its settings' values, as it may be a shell command with its `!` forgotten,
/// or up to its variable where `:setenv` was meant.
pub fn unknown_command(input: &str) -> String {
    let shown = match input.split_once(char::is_whitespace) {
        Some((command, rest)) if means_setenv(command) => {
            format!("{command} {}", setenv_name(rest))
        }
        _ => crate::shell::assignments::without_values(input),
    };
    format!("unknown command: {shown}")
}

/// What follows `:setenv` in `rest`, up to its variable's name: `NAME`, or
/// `-p NAME`. All after the name is the value, or may be one typed with no
/// `=` before it.
pub fn setenv_name(rest: &str) -> String {
    let rest = rest.trim_start();
    let (flag, rest) = match rest.strip_prefix("-p") {
        Some(rest) if rest.is_empty() || rest.starts_with(char::is_whitespace) => ("-p ", rest),
        _ => ("", rest),
    };
    let ends = |c: char| c == '=' || c.is_whitespace();
    let name = rest.trim_start().split(ends).next().unwrap_or_default();
    format!("{flag}{name}").trim_end().to_string()
}

/// Whether `command`, which is no command, was typed for `:setenv` or
/// `:unsetenv`: one of them but for case and two letters, or the shell's
/// `export`.
fn means_setenv(command: &str) -> bool {
    let command = command.to_lowercase();
    command == "export"
        || ["setenv", "unsetenv"]
            .iter()
            .any(|meant| letters_apart(&command, meant) <= 2)
}

/// How many letters to add, drop or change to make `a` into `b`.
fn letters_apart(a: &str, b: &str) -> usize {
    let mut row: Vec<usize> = (0..=b.chars().count()).collect();
    for (i, a) in a.chars().enumerate() {
        let mut across = std::mem::replace(&mut row[0], i + 1);
        for (j, b) in b.chars().enumerate() {
            let changed = across + usize::from(a != b);
            across = row[j + 1];
            row[j + 1] = changed.min(across + 1).min(row[j] + 1);
        }
    }
    row.last().copied().unwrap_or_default()
}

/// Split a trimmed `:command` into `(name, args)`: the command name up to the
/// first ASCII space and the trimmed remainder (`""` when there are no args).
///
/// Splits on a literal space — not arbitrary whitespace — to exactly preserve
/// the former `strip_prefix("name ")` matching: a tab-separated `fg\t3` is one
/// unregistered token (→ "unknown command"), not `fg` + `3`.
pub fn split_name_args(input: &str) -> (&str, &str) {
    match input.split_once(' ') {
        Some((name, rest)) => (name, rest.trim()),
        None => (input, ""),
    }
}

/// Completion-visible command names, in table (sorted) order.
pub fn completion_command_names() -> impl Iterator<Item = &'static str> {
    COMMAND_TABLE
        .iter()
        .filter(|c| c.completion)
        .map(|c| c.name)
}

#[cfg(test)]
mod tests {
    /// Whether `text` names the `:` command `name` itself, not a longer one
    /// that starts with it (`:task` is not `:task-to-pane`).
    fn names_command(text: &str, name: &str) -> bool {
        let needle = format!(":{name}");
        text.match_indices(&needle).any(|(i, _)| {
            !text[i + needle.len()..]
                .starts_with(|c: char| c.is_alphanumeric() || c == '-' || c == '_')
        })
    }

    /// A `:` command usually has no default key, so a user finds it in the docs
    /// or not at all: each one is named, as `:name`, on a user-facing page.
    #[test]
    fn every_command_is_documented_for_users() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let pages: Vec<String> = crate::guard_support::markdown_files(root)
            .into_iter()
            .filter(|f| {
                matches!(
                    f.as_str(),
                    "FEATURES.md" | "CONFIGURATION.md" | "docs/KEYBINDINGS.md"
                ) || f.starts_with("docs/features/")
                    || f.starts_with("docs/config/")
            })
            .collect();
        assert!(
            pages.len() >= 10,
            "found only {pages:?}; the walk is broken"
        );
        let text: String = pages
            .iter()
            .map(|f| std::fs::read_to_string(root.join(f)).expect("readable page"))
            .collect::<Vec<_>>()
            .join("\n");
        let missing: Vec<&str> = super::COMMAND_TABLE
            .iter()
            .map(|c| c.name)
            .filter(|name| !names_command(&text, name))
            .collect();
        assert!(
            missing.is_empty(),
            "`:` commands no user page names: {missing:?}. Say what each does on its \
             docs/features/ or docs/config/ page (or FEATURES.md, CONFIGURATION.md, \
             docs/KEYBINDINGS.md), written as `:name`."
        );
    }

    /// Commands `?` has no row for, each with the key whose row there says
    /// what the command does too.
    const LEFT_TO_THEIR_KEY: &[(&str, &str)] =
        &[("images", "^a g"), ("longlist", "L"), ("quit", "Q")];

    /// `?` names each `:` command, or the key that does the same.
    #[test]
    fn every_command_is_in_the_help_overlay() {
        let rows = crate::ui::help::rows_as_text();
        let in_help = |name: &str| rows.iter().any(|row| names_command(row, name));
        let left = |name: &str| {
            LEFT_TO_THEIR_KEY
                .iter()
                .any(|(command, _)| *command == name)
        };
        let missing: Vec<&str> = super::COMMAND_TABLE
            .iter()
            .map(|c| c.name)
            .filter(|name| !in_help(name) && !left(name))
            .collect();
        assert!(
            missing.is_empty(),
            "`:` commands the `?` overlay (src/ui/help.rs) has no row for: {missing:?}. Add one, \
             or put the command in LEFT_TO_THEIR_KEY with the key that does the same."
        );
        for (name, key) in LEFT_TO_THEIR_KEY {
            assert!(super::lookup(name).is_some(), ":{name} is no command");
            assert!(!in_help(name), "`?` names :{name}, so it isn't left out");
            assert!(
                crate::ui::help::key_column().any(|(_, keys)| keys.split("  ").any(|k| k == *key)),
                "`?` has no row for {key}, which :{name} is left to"
            );
        }
    }

    #[test]
    fn a_command_is_not_named_by_a_longer_one() {
        assert!(names_command("run `:task 3`", "task"));
        assert!(names_command("**:task**", "task"));
        assert!(!names_command("run `:task-to-pane`", "task"));
        assert!(!names_command("`:quit`", "q"));
        assert!(names_command("`:q` / `:quit`", "q"));
    }

    #[test]
    fn command_table_is_sorted_and_unique() {
        let names: Vec<&str> = super::COMMAND_TABLE.iter().map(|c| c.name).collect();
        let mut sorted = names.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(
            sorted, names,
            "COMMAND_TABLE must be sorted by name and free of duplicates so \
             tab-completion produces deterministic output",
        );
    }
}
