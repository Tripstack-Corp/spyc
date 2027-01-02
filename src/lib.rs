//! spyc — a terminal workspace for coding agents, built around a vi-keyboard-driven file commander, in the lineage of keyboard-driven file managers like spy.
//!
//! This is the crate's **library** root: it owns all the modules and the
//! [`run`] entry point. `src/main.rs` is a thin binary shim that calls
//! `spyc::run()`. The split exists so the crate also builds as a library,
//! which the `cargo-fuzz` targets in `fuzz/` link against (libFuzzer targets
//! are separate binaries). Runtime behaviour is unchanged.

// Standard error is written through `stderr_capture::say`.
#![warn(clippy::print_stderr)]

mod agent;
/// Read-only, consumer-owned telemetry for one Antigravity (agy) session.
pub use agent::agy_metrics;
/// Read-only, consumer-owned telemetry for one Claude Code session.
pub use agent::claude_metrics;
/// Read-only, consumer-owned telemetry for one pinned Codex rollout.
pub use agent::codex_metrics;
mod app;
/// Archive browsing — see `docs/archive/ARCHIVE_BROWSING_PLAN.md`.
///
/// Public, unlike the rest of the tree, so the round-trip tests in `tests/` —
/// which link the crate as a library — can drive a real archive all the way
/// through index → listing → materialize.
pub mod archive;
mod child_io;
mod clipboard;
mod config;
mod context;
mod crash_report;
mod debug_log;
mod envset;
mod fork_lock;
mod fs;
pub mod fuzz;
mod fuzz_support;
mod git;
#[cfg(test)]
mod guard_support;
mod handover_fault;
mod key_trace;
mod keymap;
mod licences;
mod lua;
mod mcp;
mod mcp_cmd;
mod merge_driver;
mod notifications;
mod pane;
mod paths;
#[cfg(test)]
mod patience;
mod pause;
#[doc(hidden)]
pub mod perf;
mod proc_cwd;
mod proc_group;
mod project_id;
mod reads_here;
pub mod remote;
mod running;
mod shell;
mod signals_elsewhere;
mod skill;
mod state;
mod stderr_capture;
mod sysinfo;
mod taskfile;
mod term_out;
mod term_title;
mod terminal;
#[cfg(test)]
mod test_jars;
#[cfg(test)]
mod test_jars_tests;
#[cfg(test)]
mod test_noted;
#[cfg(test)]
mod test_programs;
mod threads;
mod ui;
mod version_order;
mod wiring;
mod words;

/// Human-readable build identity, e.g. `1.59.0 (25abd0a)`.
///
/// The crate version plus the short git SHA baked in at build time
/// (`build.rs`). The SHA changes every commit, so this is the signal that tells
/// an MCP client whether the running spyc predates a tool it expects —
/// surfaced over MCP via the `initialize` `serverInfo` and `get_spyc_context`.
pub const VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), " (", env!("SPYC_GIT_SHA"), ")");

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use anyhow::Result;
use clap::Parser;

use crate::app::App;
pub use crate::terminal::{
    Tui, force_full_repaint, mouse_capture_is_on, resume_tui, set_mouse_capture, suspend_tui,
};
use crate::terminal::{install_signal_handlers, restore_terminal, setup_terminal};
#[cfg(test)]
pub(crate) use crate::terminal::{mouse_test_lock, set_mouse_capture_for_test};

/// spyc — terminal workspace for coding agents, built around a shared file commander
#[derive(Parser)]
// `version = VERSION`, not clap's bare `version`: the bare form prints
// `CARGO_PKG_VERSION` alone, which on the CURRENT stream is the SAME string for
// every build of a whole minor cycle. The SHA is the only thing distinguishing
// them, and it is what RELEASE_ENGINEERING.md offers in place of the retired
// bump-every-PR rule.
#[command(
    name = "spyc",
    version = VERSION,
    about = "Terminal workspace for coding agents, built around a shared file commander"
)]
struct Cli {
    /// Open the saved-session restore picker on startup
    #[arg(short, long)]
    resume: bool,

    /// Run a `:` command once spyc has started: after `init.lua` loads, a `-r`
    /// session is picked, and any startup question is answered. Repeatable,
    /// each run once the one before it has taken effect; the leading `:` is
    /// optional:
    ///   spyc -c "sort mtime" -c "limit *.rs"
    #[arg(short = 'c', long = "cmd", value_name = "CMD")]
    cmd: Vec<String>,

    /// On quit, write the directory the file list shows to PATH, for a shell
    /// function to `cd` into: the path alone, with no newline. Without the
    /// flag, `$SPYC_CWD_FILE` names the file.
    #[arg(long, value_name = "PATH")]
    cwd_file: Option<PathBuf>,

    /// Write debug log to an owner-only spyc-debug-<ts>.log in the state dir
    #[arg(short, long)]
    debug: bool,

    /// Trace every key event + dispatch decision to an owner-only
    /// spyc-key-trace-<ts>.log in the state dir. Useful for diagnosing
    /// "input doesn't work when done too quickly" reports.
    /// Equivalent to setting SPYC_KEY_TRACE=1.
    #[arg(long)]
    key_trace: bool,

    /// Trace the agent status-reporter to mcp.log: each `--report-status` hook
    /// invocation, bounded event metadata and routing env (SPYC_MCP_SOCK /
    /// SPYC_PANE_ID), never hook arguments, prompts or responses. Every
    /// agent's reporter traces while this spyc runs, through a flag file in the
    /// state dir, so the hook commands stay the same. Off by default (the
    /// reporter fires every agent turn). Diagnose with
    /// `grep report-status <state-dir>/mcp.log`.
    #[arg(long)]
    status_trace: bool,

    /// Run as MCP server (stdio JSON-RPC)
    #[arg(long)]
    mcp: bool,

    /// Report this pane's agent activity to the running spyc and exit. Invoked
    /// by the status hooks spyc installs for each agent; reads `SPYC_MCP_SOCK` +
    /// `SPYC_PANE_ID` from the environment. One of: working | blocked | idle |
    /// waiting | done.
    #[arg(long, value_name = "STATE")]
    report_status: Option<String>,

    /// Run as Claude Code's statusline: forward the plan's rate limits and the
    /// context window to the spyc this pane runs in, then run the statusline
    /// command given after `--` on the same input. spyc's wiring writes it into
    /// claude's `statusLine`; not for direct use.
    #[arg(long, hide = true)]
    statusline: bool,

    /// The statusline command `--statusline` wraps.
    #[arg(last = true, hide = true, value_name = "COMMAND")]
    wrapped: Vec<String>,

    /// Print extended build info (sha, build time, rustc, TERM, os) and exit.
    /// Standalone, NOT a modifier for --version: clap handles --version itself
    /// and exits before this is read, so `--version --verbose` prints the plain
    /// version line.
    #[arg(long)]
    verbose: bool,

    /// The spyc this one took its session from, by `^d` or `:detach`: its
    /// jars are waited for as it lets them go (`pane::jar::take`). Given by
    /// the handover; not for direct use.
    #[arg(long, hide = true, value_name = "PID")]
    handed_over_by: Option<u32>,

    /// The id of the save that handover made, which this spyc restores. Given
    /// by the handover; not for direct use.
    #[arg(long, hide = true, value_name = "ID")]
    handed_over_session: Option<u64>,

    /// Print a fully-commented default `.spycrc.toml` to stdout and exit.
    /// With no `~/.spycrc.toml` yet, start one with:
    ///   spyc --print-config > ~/.spycrc.toml
    /// That replaces a file already there: if you have one, print to another
    /// file and copy what you want from it.
    #[arg(long)]
    print_config: bool,

    /// Print the licences of everything built into spyc and exit.
    #[arg(long)]
    licenses: bool,

    /// Install spyc's agent skill and exit — the usage guide that teaches an
    /// agent spyc's worktree / search / git tools. Written to every host that
    /// supports personal skills: `$CLAUDE_CONFIG_DIR/skills/spyc/` (Claude Code,
    /// default `~/.claude/skills/`),
    /// `$CODEX_HOME/skills/spyc/` (codex, default `~/.codex/skills/`) and
    /// `~/.gemini/config/skills/spyc/` (Antigravity). Re-run to
    /// update; spyc also offers an update on startup when its embedded copy has
    /// moved on. Manage it in-app with `:skill`.
    #[arg(long)]
    install_skill: bool,

    /// Wire spyc into each agent's own user configuration and exit: its MCP
    /// entry and status hooks, for `claude`, `codex` and `agy` (a
    /// comma-separated list; none means all three). Undo with
    /// `--remove-agents`.
    #[arg(
        long,
        value_name = "AGENTS",
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "all"
    )]
    install_agents: Option<String>,

    /// Remove what `--install-agents` wrote, leaving the rest of each file, and
    /// exit.
    #[arg(
        long,
        value_name = "AGENTS",
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "all"
    )]
    remove_agents: Option<String>,

    /// List this user's jars and exit: each pane's program, by its tab and
    /// project, with its owner, and the sockets whose jars are gone.
    #[arg(long)]
    jars: bool,

    /// The same for another spyc to read, a JSON object a line.
    #[arg(long, hide = true)]
    jars_json: bool,

    /// What the spyc of another machine runs here to list a folder
    /// (`remote::far_list`).
    #[arg(long, hide = true, value_name = "HEX")]
    far_list: Option<String>,

    /// The same, to say the names below a folder (`remote::far_find`).
    #[arg(long, hide = true, value_name = "HEX")]
    far_find: Option<String>,

    /// What it runs here to have files told of: what of them, and the mark its
    /// question begins after (`remote::far_tell`).
    #[arg(long, hide = true, num_args = 2, value_names = ["WHAT", "MARK"])]
    far_tell: Option<Vec<String>>,

    /// Disable the embedded Lua engine for this session — no worker thread, and
    /// `map KEY lua` / init.lua won't run. The startup equivalent of `:lua off`.
    #[arg(long)]
    no_lua: bool,

    /// Colour depth: `auto` (default — truecolor when $COLORTERM advertises it
    /// or the terminal answers that it draws 24-bit colour, else 256-colour),
    /// `truecolor`, or `256`. Force `256` on terminals that
    /// can't parse 24-bit SGR (notably macOS's bundled GNU screen 4.00.03, which
    /// otherwise drops every colour). Overrides `[layout] color_depth`, and
    /// either depth overrides $NO_COLOR, which otherwise means no colour.
    #[arg(long, value_name = "MODE")]
    color: Option<String>,

    /// Internal git merge driver for spyc's version-line conflicts. git invokes
    /// it via `.gitattributes` as `spyc --merge-driver %O %A %B`; not for direct
    /// use. Resolves the `Cargo.toml` / `Cargo.lock` version-bump conflicts that
    /// every concurrent PR collides on; exits non-zero on any real conflict.
    #[arg(long, num_args = 3, value_names = ["BASE", "CURRENT", "OTHER"], hide = true)]
    merge_driver: Option<Vec<String>>,

    #[command(subcommand)]
    sub: Option<Sub>,
}

#[derive(clap::Subcommand, Debug)]
enum Sub {
    /// Attach this terminal to a session. With no name, the one that is
    /// detached or whose terminal has closed, or a choice of several. One that
    /// another terminal has moves here only with `-d`.
    Attach {
        /// The session's name, as spyc shows it (e.g. `CORIANDER_CLOVE`).
        name: Option<String>,
        /// Take the session from the terminal it is attached or open in, as
        /// `^d` there would, and say so there. A terminal whose SSH link hangs,
        /// or whose computer sleeps, still has it.
        #[arg(short, long)]
        detach: bool,
        /// Attach from inside spyc too: a pane, or a shell a spyc started,
        /// which would show the session inside itself.
        #[arg(long)]
        force: bool,
    },
    /// End a session that runs in a jar of its own, as `:q` in it would,
    /// its tabs with it. It says what ends and asks first. Run it from a
    /// terminal outside spyc: from a spyc pane, or a shell a spyc started, it
    /// refuses.
    Shutdown {
        /// The session's name. With none, the one running, or a choice.
        name: Option<String>,
        /// Don't ask.
        #[arg(short, long)]
        yes: bool,
    },
    /// Print a session's event log, as `:events` shows it. With no name, the
    /// one session running, or a choice of every session with a log.
    Events {
        /// The session's name.
        name: Option<String>,
        /// Only the last N lines.
        #[arg(short = 'n', long = "lines", value_name = "N")]
        last: Option<usize>,
        /// Go on printing what comes after, until interrupted.
        #[arg(short, long)]
        follow: bool,
    },
}

/// Names the cwd file when `--cwd-file` isn't given.
const CWD_FILE_ENV: &str = "SPYC_CWD_FILE";

/// The file a quit writes its directory to: `--cwd-file`, else a non-empty
/// `$SPYC_CWD_FILE`. A relative path is anchored at `launch_dir`, since spyc's
/// own cwd follows the column the user browses.
fn cwd_file_target(cli: &Cli, env: Option<&OsStr>, launch_dir: &Path) -> Option<PathBuf> {
    let path = cli
        .cwd_file
        .clone()
        .or_else(|| env.filter(|v| !v.is_empty()).map(PathBuf::from))?;
    Some(launch_dir.join(path))
}

/// A one-shot command (`--print-config`, `--licenses`, `--install-skill`,
/// `--jars`, `--install-agents`, `--remove-agents`), run instead of the TUI. `None` when
/// none was asked for.
fn run_setup_command(cli: &Cli) -> Option<Result<()>> {
    match &cli.sub {
        Some(Sub::Attach {
            name,
            detach,
            force,
        }) => {
            let cwd_file = cwd_file_target(
                cli,
                std::env::var_os(CWD_FILE_ENV).as_deref(),
                &paths::start_dir().unwrap_or_default(),
            );
            return Some(pane::jar::attach::run(
                name.as_deref(),
                *detach,
                *force,
                cwd_file,
            ));
        }
        Some(Sub::Shutdown { name, yes }) => {
            return Some(pane::jar::shutdown::run(name.as_deref(), *yes));
        }
        Some(Sub::Events { name, last, follow }) => {
            return Some(state::event_log::print_cli(name.as_deref(), *last, *follow));
        }
        None => {}
    }
    if cli.print_config {
        print!("{}", config::DEFAULT_TEMPLATE);
        return Some(Ok(()));
    }
    if cli.licenses {
        return Some(licences::print());
    }
    if cli.install_skill {
        return Some(install_skill());
    }
    if cli.jars {
        pane::jar::listing::print();
        return Some(Ok(()));
    }
    if cli.jars_json {
        return Some(pane::jar::listed::print());
    }
    if let Some(list) = cli.install_agents.as_deref() {
        return Some(wiring::run_cli(true, list));
    }
    cli.remove_agents
        .as_deref()
        .map(|list| wiring::run_cli(false, list))
}

fn install_skill() -> Result<()> {
    let done = skill::install_to(skill::hosts(), skill::Install::All)?;
    for (host, dir) in done.done {
        println!(
            "\u{1f336}\u{fe0f} installed the spyc skill v{} for {} \u{2192} {}",
            skill::embedded_version(),
            host.label(),
            dir.display(),
        );
    }
    for (host, dir, why) in done.kept {
        println!("{}", why.says(host, &dir));
    }
    let left = skill::copy_left(skill::default_claude_dir().as_deref(), &skill::hosts());
    for line in skill::no_claude_folder().into_iter().chain(left) {
        println!("{line}");
    }
    Ok(())
}

/// Panics off the UI thread the user hasn't been told about yet, oldest first.
/// The loop flashes them (`App::show_worker_panics`), and `run` prints what is
/// left once spyc has restored the terminal. A test keeps its own, per thread.
#[cfg(not(test))]
static WORKER_PANICS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

#[cfg(test)]
thread_local! {
    static WORKER_PANICS: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn with_worker_panics<R>(f: impl FnOnce(&mut Vec<String>) -> R) -> R {
    #[cfg(not(test))]
    {
        f(&mut WORKER_PANICS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner))
    }
    #[cfg(test)]
    {
        WORKER_PANICS.with_borrow_mut(f)
    }
}

/// Note a panic on `thread` at `location`, to say once spyc can.
fn note_worker_panic(thread: Option<&str>, location: Option<String>, message: &str) {
    let thread = thread.unwrap_or("a background thread");
    let at = location.map_or_default(|location| format!(" at {location}"));
    with_worker_panics(|notes| notes.push(format!("{thread} panicked{at}: {message}")));
}

/// The panics noted off the UI thread since the last take, oldest first.
pub(crate) fn take_worker_panics() -> Vec<String> {
    with_worker_panics(std::mem::take)
}

/// Restore the terminal when a panic ends the TUI, and note any other panic for
/// spyc to say once it can.
fn install_panic_hook() {
    // Restore the terminal on panic so the user's shell isn't left in raw
    // mode / alt screen. This runs before the default handler which prints
    // the panic message to stderr.
    let default_hook = std::panic::take_hook();
    let ui = std::thread::current().id();
    terminal::this_thread_runs_the_tui();
    std::panic::set_hook(Box::new(move |info| {
        let ends_the_tui = terminal::panic_ends_the_tui(std::thread::current().id(), ui);
        if ends_the_tui {
            terminal::restore_on_panic();
        } else {
            note_worker_panic(
                std::thread::current().name(),
                info.location().map(ToString::to_string),
                crash_report::panic_message(info),
            );
            // The input reader's end ends the TUI (`app::proc`'s
            // `ReaderDeath`): its report is written now, its message and link
            // to the stderr log, which spyc names as it quits.
            if std::thread::current().name() == Some(terminal::INPUT_READER) {
                crash_report::report(info);
            }
        }

        // Dump to the debug log if active.
        if debug_log::enabled() {
            let bt = std::backtrace::Backtrace::force_capture();
            debug_log::log(&format!("PANIC: {info}\n{bt}"));
        }

        // Let the default handler print to stderr. A panic off the UI thread
        // is noted instead, for the loop to show and `run` to print at exit:
        // printed now, it would draw over the TUI still running.
        if ends_the_tui {
            default_hook(info);
            crash_report::report(info);
        }
    }));
}

/// Take the terminal, and link to spyc's own jar when it runs in one. spyc in
/// its own jar may start with no terminal attached, and then nothing answers
/// its probes: `false` with it, and they wait for the first attach.
fn take_terminal() -> Result<(Tui, Option<pane::jar::session::OwnJar>, bool)> {
    // A wait for its own jar that the person stopped (#1923), or a jar of its
    // own that won't take it: spyc goes having started nothing.
    let own_jar = pane::jar::session::link_own().unwrap_or_else(|stopped| {
        crate::stderr_capture::say(stopped.line());
        std::process::exit(stopped.status())
    });
    let probe = own_jar
        .as_ref()
        .is_none_or(pane::jar::session::OwnJar::attached);
    if let Some(jar) = own_jar.as_ref().filter(|_| probe) {
        // The line it left, if any, was shown before the upgrade spyc comes from.
        jar.follow_terminal();
    }
    Ok((terminal_or_why(setup_terminal())?, own_jar, probe))
}

/// The terminal `setup` took, or why spyc couldn't take one: with none
/// attached (`ENXIO` opening `/dev/tty`, `ENOTTY` from one that isn't),
/// that it needs one to show anything or ask.
fn terminal_or_why<T>(setup: Result<T>) -> Result<T> {
    use rustix::io::Errno;
    setup.map_err(|e| {
        let none = e
            .chain()
            .filter_map(|c| c.downcast_ref::<std::io::Error>())
            .filter_map(std::io::Error::raw_os_error)
            .any(|code| code == Errno::NXIO.raw_os_error() || code == Errno::NOTTY.raw_os_error());
        if none {
            e.context("spyc needs a terminal: run it from one")
        } else {
            e
        }
    })
}

#[cfg(test)]
mod terminal_tests {
    /// With no terminal to open (`/dev/tty` answers `ENXIO` in a process
    /// with none), spyc says it needs one to ask anything, not only the
    /// system's error.
    #[test]
    fn no_terminal_says_one_is_needed_to_ask() {
        let none = std::io::Error::from_raw_os_error(rustix::io::Errno::NXIO.raw_os_error());
        let said = format!(
            "{:#}",
            super::terminal_or_why::<()>(Err(none.into())).unwrap_err()
        );
        assert!(said.contains("needs a terminal"), "{said}");
    }
}

/// What `--verbose` says of this build and the terminal.
fn print_build() {
    println!("\u{1f336}\u{fe0f} spyc {}", env!("CARGO_PKG_VERSION"));
    println!("  git:     {}", env!("SPYC_GIT_SHA"));
    println!("  built:   {}", env!("SPYC_BUILD_TIME"));
    println!("  rustc:   {}", env!("SPYC_RUSTC_VERSION"));
    println!("  TERM:    {}", std::env::var("TERM").unwrap_or_default());
    println!(
        "  COLOR:   {}",
        std::env::var("COLORTERM").unwrap_or_default()
    );
    println!(
        "  os:      {} {}",
        std::env::consts::OS,
        std::env::consts::ARCH
    );
}

/// Binary entry point. `src/main.rs` is a thin shim that just calls this;
/// all the real startup logic lives here so the crate can also be a library.
pub fn run() -> Result<()> {
    // First of all: a debug spyc started with a knob in its environment
    // `exec`s itself without it (`spyc_jar::knobs`).
    let args = spyc_jar::knobs::take(std::env::args_os().collect())
        .map_err(|e| anyhow::anyhow!("restart without the debug knobs: {e}"))?;
    // Read before anything changes directory, as the path may be relative, or
    // is installed over it.
    let _ = app::detach::BinaryStamp::running();
    install_panic_hook();

    let cli = Cli::parse_from(args);

    // Ahead of the state directory, which they neither read nor close to
    // others: they change nothing on the host they run on.
    if let Some(path) = cli.far_list.as_deref() {
        return remote::far_list::print(path);
    }
    if let Some(folder) = cli.far_find.as_deref() {
        return remote::far_find::print(folder);
    }
    if let Some(words) = cli.far_tell.as_deref() {
        return remote::far_tell::print(words);
    }

    // Before anything reads or writes spyc's state: a state directory, or a
    // folder in it, that isn't this user's stops spyc here.
    if let Err(e) = state::private::settle_root() {
        crate::stderr_capture::say(format_args!("spyc: {e:#}"));
        std::process::exit(1);
    }

    // Disable the embedded Lua engine if requested (no worker thread spawned).
    lua::set_enabled(!cli.no_lua);

    if let Some(done) = run_setup_command(&cli) {
        return done;
    }

    if cli.mcp {
        let root = std::env::current_dir()?;
        return mcp::run(root);
    }
    // Git merge-driver subprocess (invoked by git via `.gitattributes`, see
    // `merge_driver`). Exit non-zero on a real conflict so git reports it.
    if let Some(args) = cli.merge_driver.as_deref() {
        if let [base, current, other] = args {
            let clean = merge_driver::run_merge_driver(base, current, other)?;
            if !clean {
                std::process::exit(1);
            }
            return Ok(());
        }
        anyhow::bail!("--merge-driver expects 3 paths (%O %A %B)");
    }
    // Agent status hook reporter: a tiny one-shot that pings the running spyc.
    // Best-effort — never errors out (it runs inside the agent's lifecycle
    // hook, and must not block/break the agent if spyc is gone).
    if let Some(state) = cli.report_status.as_deref() {
        mcp::report_status_to_socket(state, cli.status_trace);
        return Ok(());
    }
    // Claude Code's statusline, once spyc's wiring wraps it. It exits 0 once
    // the wrapped command has run, so the wrapper's fallback runs that command
    // only for a spyc that predates `--statusline`.
    if cli.statusline {
        std::process::exit(mcp::statusline::run(
            cli.wrapped.first().map(String::as_str),
        ));
    }
    if cli.verbose {
        print_build();
        return Ok(());
    }

    // Install the version-line merge driver for a repo whose .gitattributes
    // names it (idempotent, best-effort), so a Cargo.toml version-line conflict
    // resolves on rebase. No-op anywhere else, or when already configured.
    if let Ok(cwd) = paths::start_dir() {
        merge_driver::install_beside_start(cwd);
    }
    if let Some(p) = debug_log::init(cli.debug) {
        crate::stderr_capture::say(format_args!("spyc: debug log → {p}"));
    }
    if let Some(p) = key_trace::init(cli.key_trace) {
        crate::stderr_capture::say(format_args!("spyc: key trace → {p}"));
    }
    if let Some(pid) = cli.handed_over_by {
        pane::jar::took_over_from(pid);
    }
    if cli.status_trace {
        mcp::start_status_trace();
    }
    // Before the TUI starts: a stray ^C during a child takeover (less/editor/;)
    // must not bring spyc down with the child.
    install_signal_handlers();
    // Parse `--color` before touching the terminal so a typo errors cleanly
    // instead of after entering raw mode / the alt screen.
    let color_mode = match cli.color.as_deref() {
        Some(s) => s
            .parse::<config::ColorMode>()
            .map_err(|e| anyhow::anyhow!(e))?,
        None => config::ColorMode::default(),
    };
    let cwd_file = cwd_file_target(
        &cli,
        std::env::var_os(CWD_FILE_ENV).as_deref(),
        &paths::start_dir().unwrap_or_default(),
    );
    let (mut terminal, own_jar, probe) = take_terminal()?;
    if let Some(jar) = &own_jar {
        jar.keep_name_in_state();
    }
    // Detect the terminal's graphics protocol (Kitty/iTerm2/Sixel/halfblocks +
    // font cell size) for inline diagram rendering, and for `--color auto` with
    // no `$COLORTERM` whether it draws 24-bit colour (#2185), here, before the input
    // reader spawns, because the probe reads the terminal's replies from stdin
    // (the #444 no-live-cursor-read rule), and before `App::new`: what was
    // typed before its replies was typed blind and is dropped, and keys typed
    // while the app is built (a slow `-r` restore) are the input reader's.
    // `terminal::reattach` probes again on each attach, the reader parked.
    // Best-effort.
    let (picker, colour, _) = terminal::ask_at_start(probe, color_mode);
    let stderr_log = stderr_capture::start(stderr_capture::upgraded_in_place());
    crate::pause::at("app.new");
    let _gone = AppGone;
    let mut app = App::new(cli.resume, own_jar.is_some(), color_mode, &colour);
    app.set_cwd_file(cwd_file);
    app.set_stderr_log(stderr_log);
    app.queue_startup_commands(cli.cmd);
    app.set_picker(picker);
    app.set_shift_esc(crate::terminal::keyboard_enhancement_supported());
    app.set_own_jar(own_jar, color_mode);
    app.set_handed_save(cli.handed_over_session);
    let result = app.run(&mut terminal);
    finish(&mut app, &mut terminal, result)
}

/// Dropped after the `App`, as `run` returns or a panic unwinds it. The
/// remote hosts' connections end here when a panic kept [`finish`] from ending
/// them. A test holds spyc there, its tabs gone and its process not yet
/// (#2556).
struct AppGone;

impl Drop for AppGone {
    fn drop(&mut self) {
        remote::ssh::hosts().end_all();
        remote::alone::end_all();
        // A copy still runs then, and the process ends under it.
        if std::thread::panicking() {
            fs::ops::end_running();
        }
        crate::pause::at("app.gone");
    }
}

/// After the loop: restore the terminal, then either hand the session over
/// (`^d` in a plain spyc, `app::detach`) or end every tab, and report.
fn finish(app: &mut App, terminal: &mut Tui, result: Result<()>) -> Result<()> {
    use std::io::Write as _;
    crate::pause::at("upgrade.left-loop");
    mcp::cleanup_socket();
    // Restore the terminal BEFORE teardown so `run_teardown`'s "waiting for …"
    // lines land on the normal screen instead of behind the alt-screen. A
    // restore error is deferred so teardown still runs unconditionally (pane
    // children are always SIGTERM-graced on exit).
    let lost = App::lost_its_terminal(&result);
    let taken = app.taken_from_here().filter(|_| !lost);
    let restore = if lost {
        terminal::restore_screen(terminal)
    } else if let Some((said, typed)) = &taken {
        terminal::taken::leave(said, *typed);
        Ok(true)
    } else {
        restore_terminal(terminal)
    };
    crate::pause::at("terminal.restored");
    if lost {
        // The restore's error is the lost terminal's own.
        end_without_terminal(app, &result);
        app.end_remote_hosts();
        return result;
    }
    let handover = app.take_handover();
    // What is said from here could wait without end on a terminal that doesn't
    // read. An upgrade in place hands it on all the same.
    let unread = matches!(restore, Ok(false)) && !handover.as_ref().is_some_and(|h| h.in_place);
    if unread {
        stderr_capture::without_terminal();
    }
    if let Some(handover) = handover {
        mcp::stop_status_trace();
        if taken.is_none() && !unread {
            let _ = stderr_capture::finish();
        }
        fs::ops::end_running();
        // Whatever the terminal answered: a session not handed over ends its
        // tabs as they drop.
        let restore = put_back(restore);
        return app.hand_over(&handover).and(restore);
    }
    app.end_loop(&result);
    fs::ops::end_running();
    // The remote hosts' connections end with this spyc, however it ends, once
    // its remote tabs have: a quit ends each through its host. A handover's go
    // in `hand_over`.
    app.end_remote_hosts();
    say_worker_panics();
    mcp::stop_status_trace();
    // A print that fails panics: a terminal gone since the restore must not
    // turn a quit into a crash.
    if !unread && let Some(path) = stderr_capture::finish() {
        let _ = writeln!(
            std::io::stderr(),
            "spyc: stderr from this run \u{2192} {}",
            path.display()
        );
    }
    if let Some(summary) = &app.exit_summary {
        let _ = writeln!(std::io::stdout(), "\u{1f336}\u{fe0f} {summary}");
    }
    put_back(restore)?;
    result
}

/// What came of putting the terminal back. One that has gone gets no more
/// prints: ratatui's own, as the `Tui` drops, would panic.
fn put_back(restore: Result<bool>) -> Result<()> {
    if restore.is_err() {
        stderr_capture::without_terminal();
    }
    restore.map(|_| ())
}

/// The end of a run whose terminal was lost, a closed window or a dropped SSH
/// link: a normal end over SSH (#2243), never a crash's status or report.
/// Every jar is left running ([`App::end_loop`]), and what spyc has left to
/// say goes to the run's log.
fn end_without_terminal(app: &mut App, result: &Result<()>) {
    // SPYC-TRAP(lost-terminal-writes-nowhere): before anything prints. A
    // print to the closed terminal panics, the panic hook's own then aborts,
    // and the `Tui`'s drop prints after `finish` returns.
    stderr_capture::without_terminal();
    app.end_loop(result);
    fs::ops::end_running();
    say_worker_panics();
    mcp::stop_status_trace();
}

/// Print the panics noted off the UI thread, each on standard error.
fn say_worker_panics() {
    use std::io::Write as _;
    for note in take_worker_panics() {
        let _ = writeln!(std::io::stderr(), "spyc: {note}");
    }
}

#[cfg(test)]
mod worker_panic_tests {
    /// A panic off the UI thread is noted with its thread and place, and
    /// taken once.
    #[test]
    fn a_noted_panic_names_its_thread_and_place_and_is_taken_once() {
        super::note_worker_panic(
            Some("spyc-input-reader"),
            Some("src/x.rs:1:2".into()),
            "boom",
        );
        super::note_worker_panic(None, None, "bang");
        assert_eq!(
            super::take_worker_panics(),
            vec![
                "spyc-input-reader panicked at src/x.rs:1:2: boom".to_string(),
                "a background thread panicked: bang".to_string(),
            ]
        );
        assert_eq!(super::take_worker_panics(), [] as [String; 0]);
    }
}

#[cfg(test)]
mod version_flag_tests {
    /// `--version` must carry the git SHA.
    ///
    /// RELEASE_ENGINEERING.md offers exact build identity via the SHA as the
    /// replacement for the retired bump-every-PR rule, and on the CURRENT
    /// stream `CARGO_PKG_VERSION` is identical for every build of a whole minor
    /// cycle — so clap's bare `version` leaves two builds months apart
    /// indistinguishable. This shipped broken once: the SHA reached `VERSION`
    /// (which MCP reports, so `get_spyc_context` showed it) while `--version`
    /// kept printing the bare package version, and the docs claimed otherwise.
    #[test]
    fn the_version_flag_carries_the_git_sha() {
        use clap::CommandFactory as _;
        let rendered = super::Cli::command()
            .get_version()
            .expect("clap knows a version")
            .to_string();
        assert_eq!(rendered, super::VERSION, "--version must print VERSION");
        assert!(
            rendered.contains(env!("CARGO_PKG_VERSION")),
            "keeps the package version: {rendered}"
        );
        assert!(
            rendered.contains(env!("SPYC_GIT_SHA")),
            "must name the build's SHA: {rendered}"
        );
        assert!(
            rendered.len() > env!("CARGO_PKG_VERSION").len(),
            "the bare package version is not enough: {rendered}"
        );
    }
}

#[cfg(test)]
mod command_line_tests {
    //! What `spyc --help` says, and `--cwd-file` and `$SPYC_CWD_FILE` (#63), parsed as
    //! `spyc` parses its command line. The variable is handed in, never read from the process.

    use super::{Cli, cwd_file_target};
    use clap::Parser as _;
    use std::ffi::OsStr;
    use std::path::{Path, PathBuf};

    const LAUNCH: &str = "/launched/here";

    fn target(args: &[&str], env: Option<&str>) -> Option<PathBuf> {
        let cli = Cli::try_parse_from(args).expect("spyc parses its command line");
        cwd_file_target(&cli, env.map(OsStr::new), Path::new(LAUNCH))
    }

    #[test]
    fn the_flag_wins_over_the_variable() {
        assert_eq!(
            target(&["spyc", "--cwd-file", "/from/flag"], Some("/from/env")),
            Some(PathBuf::from("/from/flag"))
        );
    }

    #[test]
    fn the_variable_names_the_file_when_the_flag_is_absent() {
        assert_eq!(
            target(&["spyc"], Some("/from/env")),
            Some(PathBuf::from("/from/env"))
        );
        assert_eq!(
            target(&["spyc"], Some("")),
            None,
            "an empty variable is unset"
        );
        assert_eq!(target(&["spyc"], None), None);
    }

    /// spyc's own cwd follows the column the user browses, so a relative path
    /// left relative would land wherever they quit from.
    #[test]
    fn a_relative_path_is_anchored_where_spyc_was_launched() {
        assert_eq!(
            target(&["spyc", "--cwd-file", "out/cwd"], None),
            Some(Path::new(LAUNCH).join("out/cwd"))
        );
        assert_eq!(
            target(&["spyc"], Some("env/cwd")),
            Some(Path::new(LAUNCH).join("env/cwd"))
        );
    }

    /// `spyc --help` lists every state `--report-status` takes.
    #[test]
    fn the_help_names_every_state_a_hook_can_report() {
        use crate::pane::AgentActivity as State;
        use clap::CommandFactory as _;
        let help = Cli::command().render_long_help().to_string();
        let (_, said) = help
            .split_once("--report-status <STATE>")
            .expect("the flag");
        let (said, _) = said.split_once("\n\n").expect("the end of its text");
        for state in [
            State::Working,
            State::Blocked,
            State::Idle,
            State::Done,
            State::Waiting,
            State::Error,
            State::Unknown,
        ] {
            let name = state.name();
            let takes = State::reportable(name).is_some();
            assert_eq!(said.contains(name), takes, "{name}: {said}");
        }
    }

    /// `spyc --help` names the flag and the variable behind it.
    #[test]
    fn the_help_names_the_flag_and_its_variable() {
        use clap::CommandFactory as _;
        let help = Cli::command().render_long_help().to_string();
        assert!(help.contains("--cwd-file"), "{help}");
        assert!(help.contains("SPYC_CWD_FILE"), "{help}");
    }
}

#[cfg(test)]
mod deadline_guard;

#[cfg(test)]
mod hang_sampler_guard;

#[cfg(test)]
mod fn_size_guard;

#[cfg(test)]
mod link_guard;

#[cfg(test)]
mod module_doc_guard;

#[cfg(test)]
mod pid_guard;

#[cfg(test)]
mod running_guard;

#[cfg(test)]
mod running_tests;

#[cfg(test)]
mod test_program_guard;

#[cfg(test)]
mod lifeline_guard;

#[cfg(test)]
mod shown_guard;

#[cfg(test)]
mod claude_fixture_guard;
#[cfg(test)]
mod comment_label_guard;

#[cfg(test)]
mod label_guard;

#[cfg(test)]
mod message_guard;

#[cfg(test)]
mod mcp_answer_guard;

#[cfg(test)]
mod size_guard;

#[cfg(test)]
mod ssh_guard;

#[cfg(test)]
mod style_guard;

#[cfg(test)]
mod thread_guard;

#[cfg(test)]
mod test_programs_guard;

#[cfg(test)]
mod version_guard;

#[cfg(test)]
mod ci_platform_guard;
#[cfg(test)]
mod private_state_guard;

#[cfg(test)]
mod knob_guard;

#[cfg(test)]
mod pages_artifact_guards {
    use std::path::{Path, PathBuf};

    fn repo() -> &'static Path {
        Path::new(env!("CARGO_MANIFEST_DIR"))
    }

    fn workflows() -> Vec<PathBuf> {
        let mut found: Vec<PathBuf> = std::fs::read_dir(repo().join(".github/workflows"))
            .expect("read .github/workflows")
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "yml" || e == "yaml"))
            .collect();
        found.sort();
        found
    }

    /// Line range of the workflow step containing `uses_idx`, as `[start, end)`.
    ///
    /// A step is its `- ` bullet plus every line indented past it, so the span
    /// ends at the next bullet at the same indent or at any dedent.
    fn step_span(lines: &[&str], uses_idx: usize) -> (usize, usize) {
        let indent_of = |l: &str| l.len() - l.trim_start().len();
        let mut start = uses_idx;
        while start > 0 && !lines[start].trim_start().starts_with("- ") {
            start -= 1;
        }
        let indent = indent_of(lines[start]);
        let mut end = start + 1;
        while end < lines.len() {
            let line = lines[end];
            if !line.trim().is_empty() && indent_of(line) <= indent {
                break;
            }
            end += 1;
        }
        (start, end)
    }

    /// `actions/upload-pages-artifact` v4 began excluding dotfiles from the
    /// tarball (`--exclude=.[^/]*`), so the archive's `.nojekyll` reaches Pages
    /// only while the step opts back in with `include-hidden-files: true`.
    ///
    /// No linter can see this: the workflow stays valid YAML, every action
    /// input is legal, and `apt.yml` never runs on a PR — it fires on release.
    /// The v3 -> v5 bump (#444) passed a fully green check set while silently
    /// dropping the file, and Pages has no rollback.
    #[test]
    fn every_pages_upload_keeps_hidden_files() {
        let mut checked = 0;
        for path in workflows() {
            let src = std::fs::read_to_string(&path).expect("read workflow");
            let lines: Vec<&str> = src.lines().collect();
            for (i, line) in lines.iter().enumerate() {
                if !line.contains("uses:") || !line.contains("actions/upload-pages-artifact") {
                    continue;
                }
                checked += 1;
                let (start, end) = step_span(&lines, i);
                let value = lines[start..end]
                    .iter()
                    .find_map(|l| l.trim().strip_prefix("include-hidden-files:"))
                    .map(|v| v.trim().trim_matches(|c| c == '"' || c == '\''));
                assert_eq!(
                    value,
                    Some("true"),
                    "{}: the upload-pages-artifact step must set \
                     `include-hidden-files: true` (found {value:?}). Without it the \
                     action drops every dotfile from the artifact, which silently \
                     removes the archive's .nojekyll from the deployed site.",
                    path.display(),
                );
            }
        }
        // A rename of the action would otherwise leave this guard passing while
        // inspecting nothing — the fail-open shape src/guard_support.rs exists
        // to document.
        assert!(
            checked > 0,
            "no upload-pages-artifact step found in any workflow — this guard \
             is inspecting nothing; retarget it or delete it"
        );
    }

    /// The other half of the pair above: the flag is only load-bearing while
    /// something in the archive actually starts with a dot. If that write goes
    /// away this fails, so the flag's continued value gets a human decision
    /// rather than quietly becoming cargo cult.
    #[test]
    fn the_apt_archive_still_writes_the_dotfile_the_flag_protects() {
        let apt = std::fs::read_to_string(repo().join(".github/workflows/apt.yml"))
            .expect("read apt.yml");
        assert!(
            apt.lines().any(|l| l.trim() == "touch .nojekyll"),
            "apt.yml no longer writes .nojekyll — decide whether \
             `include-hidden-files: true` on the upload step is still needed, \
             then update or drop this guard and its pair"
        );
    }
}

#[cfg(test)]
mod changelog_guards {
    use std::path::Path;

    fn read(file: &str) -> String {
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(file)).expect(file)
    }

    /// `git cliff --prepend` replaces CHANGELOG.md's header only where it is
    /// `.config/cliff.toml`'s exactly; anywhere else the release writes a second one.
    #[test]
    fn the_changelog_starts_with_the_header_git_cliff_replaces() {
        let cliff: toml::Table =
            toml::from_str(&read(".config/cliff.toml")).expect(".config/cliff.toml parses");
        let header = cliff["changelog"]["header"]
            .as_str()
            .expect("a [changelog] header");
        assert!(
            header.len() > 20,
            "header too short to mean anything: {header:?}"
        );
        assert!(
            read("CHANGELOG.md").starts_with(header),
            "CHANGELOG.md must open with .config/cliff.toml's header, character for character"
        );
    }
}
