//! The static guard's lists: the writes kept with no point after them, the
//! probes, the modules that keep what a handover writes, the functions that
//! change a file or start a thread and why no handover's step meets them, the
//! code a listed starter is handed, and the names that are no write.

/// A write or release with no point after it, kept by its file and line,
/// and why.
pub(super) const KEPT: &[(&str, &str, &str)] = &[
    (
        "src/pane/jar/session.rs",
        "let _starting = starting(&sessions, place.hold.saturating_mul(2), &mut notes)?;",
        "the start lock's empty file, which no later spyc reads to find or take a \
         session",
    ),
    (
        "src/pane/jar/session.rs",
        "forget_name(&socket)?;",
        "a stale name kept for that socket's address, gone with its jar",
    ),
    (
        "src/pane/jar/session.rs",
        "let mut jar = crate::fork_lock::forking(|| command.spawn())",
        "the session's jar started: its point is its caller's \
         (`detach.jar-started`, `move.jar-started`), once `start` returns \
         with the jar live; until then `start_in` only waits for it",
    ),
];

/// The run-time check's own probes, writes with no point after them on
/// purpose, made only when `SPYC_HANDOVER_FAULT` asks in a debug build:
/// the static check reads past them.
pub(super) const PROBES: &[(&str, &str)] = &[
    (
        "src/app/detach.rs",
        "let _ = crate::state::sessions::save_session_durably(&self.build_manifest());",
    ),
    (
        "src/app/project_move/moved_start.rs",
        "let _ = crate::state::sessions::save_session_durably(saved);",
    ),
];

/// The modules that keep what a handover writes: no file may import one
/// whole.
pub(super) const WATCHED: &[&str] = &[
    "sessions", "manifest", "tokens", "session", "jar", "pty_host",
];

/// Names the guard reads as a call to a function that writes but which
/// are none: a method on a value of another type, or a local value by a
/// function's name. Each by its file, function and name, with what it is.
pub(super) const NAMES_NOT_WRITES: &[(&str, &str, &str, &str)] = &[
    (
        "src/agent/tail/watch.rs",
        "run",
        "update",
        "`update` is the reading its source folded, not `App::update`",
    ),
    (
        "src/agent/tail/watch.rs",
        "run_set",
        "update",
        "`update` is the reading its source folded, not `App::update`",
    ),
    (
        "src/agent/tail/watch.rs",
        "publish",
        "update",
        "`update` is the value published, not `App::update`",
    ),
    (
        "src/app/agent_hud/collector.rs",
        "take",
        "update",
        "`update` is the reading a tail folded, not `App::update`",
    ),
    (
        "src/config/project_file.rs",
        "look",
        "in_doubt",
        "`in_doubt` is whether a broken file may be this project's, not the far jar's `in_doubt`",
    ),
    (
        "src/app/archive/edits.rs",
        "stat_staged",
        "update",
        "`STAGED_STATS` is a test's `Cell` counter: `Cell::update`",
    ),
    (
        "src/app/git_state/walks.rs",
        "answer_each",
        "run",
        "`run` is a repository's `InTurn::run`, whose jobs only read, not `App::run`",
    ),
    (
        "src/app/detach.rs",
        "let_released_jars_go",
        "drop",
        "`drop(answer)` drops the release's `ReleaseAnswer` once its word is in, not a `PtyHost`",
    ),
    (
        "src/app/detach.rs",
        "prepare_handover",
        "drop",
        "`.map(drop)` drops the session jar's socket path `session::start` returns, \
         not a `PtyHost`",
    ),
    (
        "src/app/detach.rs",
        "prepare_handover",
        "new",
        "`anyhow::Error::new` wraps why the save failed, not `App::new`",
    ),
    (
        "src/app/project_move/moved_start.rs",
        "start_moved_session",
        "drop",
        "`.map(drop)` drops the session jar's socket path `session::start_noting` \
         returns, not a `PtyHost`",
    ),
    (
        "src/app/watch.rs",
        "spawn_watch_worker",
        "upgrade",
        "`worker` is the watcher's `Weak<Sender>` to its worker: `Weak::upgrade`, not `:upgrade`",
    ),
    (
        "src/archive/read/print.rs",
        "is_print_of",
        "update",
        "`PRINTS` is a test's `Cell` counter: `Cell::update`",
    ),
    (
        "src/archive/read/print.rs",
        "digest_more",
        "update",
        "`sum` is a SHA-256 taken on: `Digest::update`, not `App::update`",
    ),
    (
        "src/fs/disk_tree.rs",
        "walk",
        "run",
        "the `ignore` crate's parallel walker: `WalkParallel::run`",
    ),
    (
        "src/fs/mod.rs",
        "walk",
        "run",
        "`run` is the `ignore` crate's, on a walk of the tree",
    ),
    (
        "src/git/excludes.rs",
        "with_checker",
        "update",
        "`CHECKER_BUILDS` is a test's `Cell` counter: `Cell::update`",
    ),
    (
        "src/state/graveyard.rs",
        "read_entries",
        "update",
        "`DIR_SCANS` is a test's `Cell` counter: `Cell::update`",
    ),
    (
        "src/app/pane_starts.rs",
        "start_jarred_pane",
        "hand_over",
        "`taking` is a `Taking`: it hands the start the replaced tab's own \
         connection (`jar::OwnLink::hand_over`), not `App::hand_over`",
    ),
    (
        "src/mcp/parked.rs",
        "await_answer",
        "upgrade",
        "`line` is the thread's `Weak<Line>` to its connection: `Weak::upgrade`, not `:upgrade`",
    ),
    (
        "src/pane/jar/take.rs",
        "ask_jar",
        "upgrade",
        "`link` is the thread's `Weak<Link>` to its connection: `Weak::upgrade`, not `:upgrade`",
    ),
    (
        "src/pane/jar/watch.rs",
        "steps",
        "upgrade",
        "`tab` is the stand-in's `Weak<Starting>`: `Weak::upgrade`, not `:upgrade`",
    ),
    (
        "src/pane/jar/watch.rs",
        "told",
        "upgrade",
        "`tab` is the stand-in's `Weak<Starting>`: `Weak::upgrade`, not `:upgrade`",
    ),
    (
        "src/pane/jar/watch.rs",
        "told_before",
        "upgrade",
        "`tab` is the stand-in's `Weak<Starting>`: `Weak::upgrade`, not `:upgrade`",
    ),
    (
        "src/pane/jar/watch.rs",
        "told_to_end",
        "upgrade",
        "`tab` is the stand-in's `Weak<Starting>`: `Weak::upgrade`, not `:upgrade`",
    ),
    (
        "src/pane/jar/watch.rs",
        "told_to_end_at",
        "upgrade",
        "`tab` is the stand-in's `Weak<Starting>`: `Weak::upgrade`, not `:upgrade`",
    ),
    (
        "src/pane/jar/watch.rs",
        "end_unseen",
        "upgrade",
        "`tab` is the stand-in's `Weak<Starting>`: `Weak::upgrade`, not `:upgrade`",
    ),
    (
        "src/pane/jar/watch.rs",
        "unended",
        "upgrade",
        "`tab` is the stand-in's `Weak<Starting>`: `Weak::upgrade`, not `:upgrade`",
    ),
    (
        "src/pane/jar/watch.rs",
        "found_ended",
        "upgrade",
        "`tab` is the stand-in's `Weak<Starting>`: `Weak::upgrade`, not `:upgrade`",
    ),
    (
        "src/pane/jar/watch.rs",
        "has_found_ended",
        "upgrade",
        "`tab` is the stand-in's `Weak<Starting>`: `Weak::upgrade`, not `:upgrade`",
    ),
    (
        "src/pane/jar/watch.rs",
        "waits_for_its_jar",
        "upgrade",
        "`tab` is the stand-in's `Weak<Starting>`: `Weak::upgrade`, not `:upgrade`",
    ),
    (
        "src/pane/jar/watch.rs",
        "has_waited_for_its_jar",
        "upgrade",
        "`tab` is the stand-in's `Weak<Starting>`: `Weak::upgrade`, not `:upgrade`",
    ),
    (
        "src/pane/jar/watch.rs",
        "saw_exit",
        "upgrade",
        "`tab` is the stand-in's `Weak<Starting>`: `Weak::upgrade`, not `:upgrade`",
    ),
    (
        "src/pane/jar/watch.rs",
        "has_seen_exit",
        "upgrade",
        "`tab` is the stand-in's `Weak<Starting>`: `Weak::upgrade`, not `:upgrade`",
    ),
    (
        "src/pane/jar/watch.rs",
        "may_keep",
        "upgrade",
        "`tab` is the stand-in's `Weak<Starting>`: `Weak::upgrade`, not `:upgrade`",
    ),
    (
        "src/pane/jar/watch.rs",
        "keeps",
        "upgrade",
        "`tab` is the stand-in's `Weak<Starting>`: `Weak::upgrade`, not `:upgrade`",
    ),
    (
        "src/pane/tabs.rs",
        "replace_at",
        "sever_jar",
        "severs only a connection whose lease has ended: its jar has let this spyc go already",
    ),
    (
        "src/pane/pty_host/reader.rs",
        "ring",
        "upgrade",
        "the bell holds its channel's sender as a `Weak`: `Weak::upgrade`, not `:upgrade`",
    ),
    (
        "src/pane/jar/store.rs",
        "copy_hashing",
        "update",
        "`hasher` is a SHA-256 hasher: `Digest::update`",
    ),
    (
        "src/pane/mod.rs",
        "parser_worker",
        "publish",
        "`publish` is its own closure that wakes the loop, not `tail::watch::publish`",
    ),
    (
        "src/remote/standing.rs",
        "cuts",
        "look",
        "`self.away.look(name)` is `Away::look`, which reads how a host stands, not `WhoAsked::look`",
    ),
];

/// Every function in `src/` that starts a thread itself, other than
/// `spawn_worker`, with whether it reaches a marked write (`wrote`)
/// through the functions it calls, which the guard checks, and what its
/// thread writes, or why no handover's step meets it. A function listed
/// here starts no thread a step must avoid; one that starts a thread and
/// isn't, does, and so does each function that calls it.
pub(super) const NOT_HANDOVER_THREADS: &[(&str, &str, bool, &str)] = &[
    (
        "src/remote/address.rs",
        "looked_up",
        false,
        "looks up a remote host's name for `Space h` and sends its addresses over a channel: \
         no file",
    ),
    (
        "src/mcp/far.rs",
        "open",
        true,
        "takes the connections at a remote tab's door, on its start's worker: no file",
    ),
    (
        "src/mcp/far.rs",
        "accept",
        true,
        "answers one connection of a remote tab's agent, from the loop or by reading: no file",
    ),
    (
        "src/pane/jar/listed.rs",
        "all_at",
        false,
        "asks each jar here what it runs, for another spyc's list: no file",
    ),
    (
        "src/pane/jar/remote/images.rs",
        "drop",
        false,
        "has a host remove a closed tab's pasted images: no file here",
    ),
    (
        "src/pane/jar/remote/tools.rs",
        "drop",
        false,
        "has a host stop forwarding a closed tab's socket and removes it there: no file here",
    ),
    (
        "src/pane/in_hand.rs",
        "start",
        false,
        "a pane's reader or parser: reads its program's output, into memory",
    ),
    (
        "src/pane/in_turn.rs",
        "run",
        false,
        "looks at a repository, a tab's for its agent's `get_spyc_context` or a column's for its \
         git markers, and answers on a channel: no file",
    ),
    (
        "src/fs/ops/apart.rs",
        "end_running",
        false,
        "removes the folder each running copy makes its files in, as spyc ends, and says so \
         on a channel: beside the user's files",
    ),
    (
        "src/app/activity_diagnostics/pane_info.rs",
        "read_within",
        false,
        "asks one jar what its tab runs and sends the answer on a channel: no file",
    ),
    (
        "src/app/activity_diagnostics/pane_info.rs",
        "with_versions",
        false,
        "reads the versions of one tab's processes and sends them on a channel: no file written",
    ),
    (
        "src/app/activity_diagnostics/pane_info.rs",
        "answer_pane_info",
        false,
        "reads the tabs' jars within a bound and answers the MCP call: no file",
    ),
    (
        "src/term_out.rs",
        "writer",
        false,
        "writes spyc's output to its terminal, standard output: no file",
    ),
    (
        "src/git/dating.rs",
        "start",
        false,
        "dates the worktrees of a `W l` list: it reads, and writes nothing",
    ),
    (
        "src/git/dating.rs",
        "begin",
        false,
        "walks one worktree to date it: it reads, and writes nothing",
    ),
    (
        "src/remote/control.rs",
        "end_left",
        false,
        "asks the ssh masters a killed spyc left to exit, and removes their sockets",
    ),
    (
        "src/agent/tail/native.rs",
        "start",
        false,
        "follows an agent's session file: it reads, and writes nothing",
    ),
    (
        "src/agent/tail/watch.rs",
        "start",
        false,
        "watches an agent's session file: it reads, and writes nothing",
    ),
    (
        "src/agent/tail/watch.rs",
        "start_set",
        false,
        "watches an agent's session files: it reads, and writes nothing",
    ),
    (
        "src/app/agent_hud/collector.rs",
        "start",
        false,
        "collects an agent's HUD metrics: it reads, and writes nothing",
    ),
    (
        "src/app/bootstrap/launch.rs",
        "begin",
        false,
        "a start's look at its folder, begun before any handover: it reads the config files, and \
         removes the context files that spycs which ended left there",
    ),
    (
        "src/app/recently_closed/looks.rs",
        "begin",
        false,
        "looks at a closed project's folders for the switcher: it reads, and writes nothing",
    ),
    (
        "src/merge_driver.rs",
        "install_beside_start",
        false,
        "adds git's merge driver to the user's git config, begun before any handover",
    ),
    (
        "src/app/bootstrap.rs",
        "start_git_worker",
        false,
        "spyc's git reader, begun at its start, before any handover: it reads, and writes no file",
    ),
    (
        "src/app/find_picker.rs",
        "start_finder",
        false,
        "walks the tree for the find picker, or has a host do it: it reads, and writes nothing",
    ),
    (
        "src/app/git_view_session.rs",
        "open_git_view",
        false,
        "reads git for a pager",
    ),
    (
        "src/app/git_view_session/colouring.rs",
        "drop_off_loop",
        false,
        "frees a pager's rows or a git view's model, in memory",
    ),
    (
        "src/app/git_view_session/colouring.rs",
        "colour",
        false,
        "colours a pager's lines, in memory",
    ),
    (
        "src/app/pager_history.rs",
        "settle_closed_views",
        false,
        "drops the text the closed views let go of: no file",
    ),
    (
        "src/app/pager_stream.rs",
        "spawn_pager_stream",
        false,
        "streams a pager's text: it reads, and writes nothing",
    ),
    (
        "src/app/proc.rs",
        "spawn_input_reader",
        false,
        "reads the terminal's input",
    ),
    (
        "src/app/proc.rs",
        "watch_continues",
        false,
        "hears SIGCONT for the terminal",
    ),
    (
        "src/terminal/close_watch.rs",
        "watch_fd",
        false,
        "waits on the terminal for its close: it reads nothing, and writes nothing",
    ),
    (
        "src/app/run.rs",
        "run_setup",
        false,
        "spyc's start, before any handover: the loop's workers",
    ),
    (
        "src/app/process_cwd.rs",
        "on_a_thread",
        false,
        "asks where the process is: it reads, and writes nothing",
    ),
    (
        "src/paths.rs",
        "asked_within",
        false,
        "asks after the folder of a start: it reads, and writes nothing",
    ),
    (
        "src/app/watch.rs",
        "gather",
        false,
        "passes the watcher's events to the loop: it reads, and writes nothing",
    ),
    (
        "src/app/watch.rs",
        "spawn_watch_worker",
        false,
        "watches the listed directories: it reads, and writes nothing",
    ),
    (
        "src/app/wiring.rs",
        "wire_at_startup",
        false,
        "writes an agent's own configuration, no session or token",
    ),
    (
        "src/clipboard.rs",
        "drain_pipe",
        false,
        "the clipboard helper's output",
    ),
    (
        "src/clipboard/helper.rs",
        "start",
        false,
        "the clipboard helper's input",
    ),
    (
        "src/fs/disk_tree.rs",
        "scan_up_to",
        false,
        "walks the tree for sizes: it reads, and writes nothing",
    ),
    (
        "src/fs/disk_tree.rs",
        "walk",
        false,
        "walks the tree for sizes: it reads, and writes nothing",
    ),
    (
        "src/remote/behind.rs",
        "follow",
        false,
        "sends spyc's program to a host through its connection, which ends before a handover \
         begins: it writes there alone",
    ),
    (
        "src/remote/far_tell.rs",
        "look",
        false,
        "reads what a listing shows of files, on the host, and writes nothing",
    ),
    (
        "src/remote/far_tell.rs",
        "sizes",
        false,
        "walks a folder's tree for sizes, on the host: it reads, and writes nothing",
    ),
    (
        "src/fs/finder.rs",
        "find_paths_in",
        false,
        "walks the tree to find paths: it reads, and writes nothing",
    ),
    (
        "src/fs/finder.rs",
        "walk",
        false,
        "walks the tree to find paths: it reads, and writes nothing",
    ),
    (
        "src/fs/mod.rs",
        "walk",
        false,
        "walks the tree for a search: it reads, and writes nothing",
    ),
    (
        "src/fs/grep.rs",
        "search_to_vec_in",
        false,
        "searches file contents: it reads, and writes nothing",
    ),
    (
        "src/fs/grep.rs",
        "search",
        false,
        "searches file contents: it reads, and writes nothing",
    ),
    (
        "src/lua/worker.rs",
        "spawn_with_ceiling",
        false,
        "runs Lua, whose requests the loop applies (and drops during a handover)",
    ),
    (
        "src/mcp/follow.rs",
        "listen",
        false,
        "reads what a spyc sends an agent's MCP proxy, in `spyc --mcp`, not in spyc",
    ),
    (
        "src/mcp/follow.rs",
        "write_spyc",
        false,
        "writes what an agent's MCP proxy sends a spyc, to its socket, in `spyc --mcp`, not in spyc",
    ),
    (
        "src/mcp/parked.rs",
        "start_waiting",
        false,
        "waits for the loop's answer to an agent's `wait_for_scope_clear` and writes it to the agent's socket: no file",
    ),
    (
        "src/mcp/protocol.rs",
        "call_with_timeout",
        false,
        "an MCP call's answer, read",
    ),
    (
        "src/mcp/proxy.rs",
        "read_agent",
        false,
        "reads what an agent sends its MCP proxy, in `spyc --mcp`, not in spyc",
    ),
    (
        "src/mcp/server.rs",
        "start_socket_server",
        false,
        "spyc's MCP socket, started before any handover",
    ),
    (
        "src/mcp/statusline.rs",
        "start",
        false,
        "a statusline's reports, read",
    ),
    (
        "src/notifications.rs",
        "send",
        false,
        "a desktop notification",
    ),
    (
        "src/pane/jar/mod.rs",
        "reap",
        false,
        "reaps a tab's jar while spyc runs and says on `:stderr` one that ended other than well: it writes no file",
    ),
    (
        "src/pane/jar/mod.rs",
        "connect",
        false,
        "a tab's jar link: its thread reads the jar's frames and carries the program's bytes into the pane, and writes no file",
    ),
    (
        "src/pane/jar/take.rs",
        "ask_jar",
        false,
        "asks a jar to describe itself: it reads, and writes nothing",
    ),
    (
        "src/pane/jar/session.rs",
        "watch",
        false,
        "watches spyc's own jar for a terminal: it reads, and writes nothing",
    ),
    (
        "src/pane/jar/session/own_link.rs",
        "wait_for_link",
        false,
        "links to spyc's own jar while spyc waits for it at its start: it connects and reads, and writes nothing",
    ),
    (
        "src/pane/jar/session/own_link.rs",
        "hear",
        false,
        "hears ^C and a terminate signal while spyc waits for its own jar at its start: it writes nothing",
    ),
    (
        "src/pane/jar/exit_watch.rs",
        "on",
        false,
        "waits for a jar's process to end, then wakes the loop: it writes nothing",
    ),
    (
        "src/pane/jar/exit_watch.rs",
        "on_all_of",
        false,
        "waits for what a tab's program left running to end, then wakes the loop: it writes nothing",
    ),
    (
        "src/pane/jar/store.rs",
        "start_unless",
        false,
        "the store of spyc-jar binaries, started before any handover",
    ),
    (
        "src/pane/end_wake.rs",
        "wake_at_end",
        false,
        "waits for a tab's program of spyc's own to end, reaping nothing, and wakes the loop: it writes nothing",
    ),
    (
        "src/pane/closes.rs",
        "end_off_loop",
        true,
        "ends a closed tab's or capture's program, through its jar if it has one; a jar a handover let go is severed first, so it ends nothing of the session's. The write is the start mark of a jar whose lease ended before the close, saying it is asked (`start_mark::asking`)",
    ),
    (
        "src/pane/closes.rs",
        "end_far_off_loop",
        true,
        "ends the program of a closed tab on another host, through its jar there; a handover closes no tab, so its tabs' far jars are never asked. The writes are the closed tab's own token and mark, and its forward's start mark",
    ),
    (
        "src/pane/closes.rs",
        "end_far",
        true,
        "ends what a closed or quit tab may still run on another host, by that host's word; a handover closes no tab. The writes are the closed tab's own token and mark, and its forward's start mark",
    ),
    (
        "src/pane/closes.rs",
        "end_in_its_jar",
        true,
        "ends the program a closed tab's start was to take back, in its old jar; a tab open at a handover keeps its start, and its jar isn't asked. The write is that jar's start mark, saying it is asked (`start_mark::asking`)",
    ),
    (
        "src/pane/pty_host/input_writer.rs",
        "with_replies",
        false,
        "a program's input writer: carries its keys",
    ),
    (
        "src/pane/pty_host/reap.rs",
        "end_beside",
        false,
        "ends a closed tab's program of spyc's own that outlived its terminal, and reaps it: no jar's, and it writes nothing",
    ),
    (
        "src/pane/pty_host/reap.rs",
        "reap_beside",
        false,
        "waits for a killed program of spyc's own, to reap it: it writes nothing",
    ),
    (
        "src/pane/tabs/live_cwd.rs",
        "look_for_cwd",
        false,
        "reads a program's working directory",
    ),
    (
        "src/state/boards.rs",
        "spawn",
        false,
        "a project's board of agents' posts, which says where no program runs",
    ),
    (
        "src/state/event_log.rs",
        "spawn",
        false,
        "the session's event log, which says where no program runs",
    ),
    (
        "src/state/sessions/mod.rs",
        "save_aside",
        false,
        "a session's save, waited for: save_waited_for tells the check on the caller's own \
         thread once it returns",
    ),
];

/// Each parameter of a function in [`NOT_HANDOVER_THREADS`] that hands
/// its thread code to run (a closure, a function pointer or a trait
/// object), with the narrowest true claim of what that code does at
/// today's call sites. A listed starter's flag says what its own text
/// reaches; what it runs for a caller is this table's claim, read by a
/// reviewer against the callers.
pub(super) const HANDED_WORK: &[(&str, &str, &str, &str)] = &[
    (
        "src/app/activity_diagnostics/pane_info.rs",
        "with_versions",
        "fill",
        "`versions::fill`: reads the records and paths that tell a tab's versions",
    ),
    (
        "src/app/process_cwd.rs",
        "on_a_thread",
        "getcwd",
        "`getcwd`: it reads where the process is",
    ),
    (
        "src/paths.rs",
        "asked_within",
        "ask",
        "`getcwd`, or a look for the folder of a session taken over: each reads",
    ),
    (
        "src/remote/far_tell.rs",
        "look",
        "out",
        "runs on the caller's thread, not the one that looks at the disk: the standard output \
         of `spyc --far-tell`, on the host",
    ),
    (
        "src/remote/far_tell.rs",
        "sizes",
        "out",
        "runs on the caller's thread, not the one that looks at the disk: the standard output \
         of `spyc --far-tell`, on the host",
    ),
    (
        "src/pane/jar/store.rs",
        "start_unless",
        "look",
        "the state of a look for spyc-jar, this session's: locks and flags that its worker \
         reads and sets",
    ),
    (
        "src/remote/address.rs",
        "looked_up",
        "look_up",
        "asks the system's resolver for a remote host's addresses",
    ),
    (
        "src/git/dating.rs",
        "start",
        "say",
        "sends the time of a `W l` list's worktree over a channel, and wakes the loop",
    ),
    (
        "src/pane/in_hand.rs",
        "start",
        "run",
        "a pane's `reader_loop`, which reads its program's output, or its `parser_worker`, \
         which feeds it to the engine",
    ),
    (
        "src/pane/in_turn.rs",
        "run",
        "job",
        "a tab's look at its repository or the git worker's walk of a column's, which each \
         reads, and the answer it sends on a channel",
    ),
    (
        "src/agent/tail/watch.rs",
        "start",
        "source",
        "an agent's transcript, rollout or account reader, or `:stderr`'s: \
         `Refresh` reads its file and folds what changed",
    ),
    (
        "src/agent/tail/watch.rs",
        "start",
        "wake",
        "sends one wake to its subscriber: the loop, or the HUD collector's channel",
    ),
    (
        "src/agent/tail/watch.rs",
        "start_set",
        "source",
        "the subagents' reader: `Refresh` reads their files, `Watched` names \
         the paths to watch",
    ),
    (
        "src/agent/tail/watch.rs",
        "start_set",
        "wake",
        "sends one wake to the HUD collector's channel",
    ),
    (
        "src/app/find_picker.rs",
        "start_finder",
        "look",
        "walks the tree for `F`, or has a host do it and reads its answer, and sends the \
         names it finds",
    ),
    (
        "src/app/pager_stream.rs",
        "spawn_pager_stream",
        "produce",
        "reads for a pager and sends it what it read: `:grep`, the disk tree, \
         an agent's transcript or agy's thinking history",
    ),
    (
        "src/app/pager_stream.rs",
        "spawn_pager_stream",
        "build",
        "runs on the caller's thread, not the worker: builds the pager's stream \
         over the worker's channel",
    ),
    (
        "src/app/watch.rs",
        "gather",
        "rest",
        "sleeps 20 ms, so the watcher's events reach the loop together; a test's \
         waits for its word",
    ),
    (
        "src/clipboard.rs",
        "drain_pipe",
        "pipe",
        "a clipboard helper's stdout or stderr pipe: read to its end",
    ),
    (
        "src/fs/mod.rs",
        "walk",
        "each",
        "takes one path of the walk: puts it among those found, or searches the file, \
         and sends what it found over a channel",
    ),
    (
        "src/fs/disk_tree.rs",
        "scan_up_to",
        "tick",
        "runs on the caller's thread, not the walker: tells the disk tree's \
         pager the tree grew",
    ),
    (
        "src/lua/worker.rs",
        "spawn_with_ceiling",
        "wake",
        "sends one `Wake::Lua` to the loop per finished job",
    ),
    (
        "src/mcp/protocol.rs",
        "call_with_timeout",
        "f",
        "one MCP read tool's answer, on its connection's thread: \
         `search_paths`, `search_content`, `list_worktrees`, `git_status`, \
         `git_log` or `git_diff`",
    ),
    (
        "src/mcp/proxy.rs",
        "read_agent",
        "stdin",
        "the agent's standard input, or a test's stand-in for it: read a line at a time",
    ),
    (
        "src/pane/end_wake.rs",
        "wake_at_end",
        "wake",
        "a tab's `PaneWake` (`make_pane_wake`): sends one `Wake::Pane` to the loop",
    ),
    (
        "src/pane/jar/exit_watch.rs",
        "on",
        "wake",
        "a tab's `PaneWake` (`make_pane_wake`): sends one `Wake::Pane` to the loop",
    ),
    (
        "src/pane/tabs/live_cwd.rs",
        "look_for_cwd",
        "wake",
        "sends one `Wake::TabFolder` to the loop",
    ),
    (
        "src/pane/jar/exit_watch.rs",
        "on_all_of",
        "wake",
        "a tab's `PaneWake` (`make_pane_wake`): sends one `Wake::Pane` to the loop",
    ),
    (
        "src/pane/jar/session.rs",
        "watch",
        "wake",
        "sends one `Wake::OwnJar` to the loop per attach or detach",
    ),
    (
        "src/pane/pty_host/input_writer.rs",
        "with_replies",
        "writer",
        "the pty's or the jar's input end: takes the program's keys",
    ),
    (
        "src/pane/pty_host/input_writer.rs",
        "with_replies",
        "replies",
        "the jar's reply end: takes the answers to the program's queries",
    ),
    (
        "src/pane/pty_host/reap.rs",
        "end_beside",
        "program",
        "a dropped host's program of spyc's own (a `Child`): the thread looks \
         for its exit, kills its group once the grace has passed, and reaps it",
    ),
    (
        "src/pane/pty_host/reap.rs",
        "reap_beside",
        "program",
        "a dropped host's program of spyc's own (a `Child`): the thread only \
         calls its `wait`, which reaps it",
    ),
    (
        "src/state/boards.rs",
        "spawn",
        "clock",
        "reads the machine's clock",
    ),
    (
        "src/state/event_log.rs",
        "spawn",
        "earlier",
        "sends a session's earlier event lines to the loop, waking it",
    ),
    (
        "src/terminal/close_watch.rs",
        "watch_fd",
        "closed",
        "tells the loop the terminal closed, as a failed read does: the error, \
         the reader's flag and a wake (`app::proc::watch_for_close`)",
    ),
];

/// Claims that say nothing of what the code does.
pub(super) const VAGUE: &[&str] = &["work it is handed", "whatever", "anything", "any work"];

/// The traits a type may carry and still run no code of a caller's.
pub(super) const DATA_TRAITS: &[&str] = &[
    "Send",
    "Sync",
    "Clone",
    "Copy",
    "Sized",
    "Unpin",
    "Debug",
    "Display",
    "Default",
    "Eq",
    "PartialEq",
    "Hash",
    "Ord",
    "PartialOrd",
];

/// Every function in `src/` that changes a file and doesn't tell the
/// run-time check, and why what it changes is no handover's: a session,
/// a token, a session jar's socket and name, or a jar's connection.
pub(super) const NOT_HANDOVER: &[(&str, &str, &str)] = &[
    (
        "src/mcp/far.rs",
        "open",
        "closes a remote tab's new door, its own socket here, to other users, which no other spyc reads: \
         no session, token or session jar's socket",
    ),
    (
        "src/mcp/far.rs",
        "drop",
        "removes a remote tab's door as it closes, its own socket here, which no other spyc reads: \
         no session, token or session jar's socket",
    ),
    (
        "src/mcp/let_go.rs",
        "make_token",
        "the token `spyc attach -d` sends, which every spyc makes for itself as it starts to listen",
    ),
    (
        "src/mcp/let_go.rs",
        "forget_token",
        "the token `spyc attach -d` sends, which every spyc makes for itself as it starts to listen",
    ),
    (
        "src/terminal.rs",
        "own_terminal",
        "opens spyc's terminal again for the signal teardown's restore: a terminal, no file a handover writes",
    ),
    (
        "src/state/sessions/claim.rs",
        "claim_shown_in",
        "a take-over's claim on a saved session, at a person's answer: no handover takes one",
    ),
    (
        "src/state/sessions/claim.rs",
        "take_a_slot",
        "a take-over's claim on a saved session, at a person's answer: no handover takes one",
    ),
    (
        "src/state/sessions/claim.rs",
        "give_up_in",
        "a failed take-over giving up its claim: no handover takes one",
    ),
    (
        "src/state/handover_lock.rs",
        "hold",
        "makes the handover lock's file, of which a reader takes only the `flock` as a fact \
         (`handover_held`); the kernel lets the lock go when this spyc dies, so a file a \
         crash leaves says nothing",
    ),
    (
        "src/state/handover_lock.rs",
        "drop",
        "removes the handover lock's file as an `:attach` lets the lock go, as `let_go` does",
    ),
    (
        "src/state/handover_lock.rs",
        "let_go",
        "removes the handover lock's file as it lets the lock go; a reader takes only the \
         `flock` as a fact (`handover_held`), so the file there or gone says nothing",
    ),
    (
        "src/archive/write.rs",
        "repack",
        "an archive's repack, under the cache or the user's tree",
    ),
    (
        "src/archive/write.rs",
        "verify",
        "an archive's verification, in a throwaway directory",
    ),
    (
        "src/fork_lock.rs",
        "copy_program",
        "a test's program copied, in its own directory: test code only",
    ),
    (
        "src/fork_lock.rs",
        "write_program",
        "a test's program written, in its own directory: test code only",
    ),
    (
        "src/fork_lock.rs",
        "write_file",
        "a test's file written, in its own directory: test code only",
    ),
    (
        "src/fork_lock.rs",
        "append_file",
        "a test's program added to, in its own directory: test code only",
    ),
    (
        "src/fs/atomic.rs",
        "write_atomic_inner",
        "the write helper itself: a call to it counts as a write wherever it is",
    ),
    (
        "src/pane/launch_env.rs",
        "prepare",
        "a tab's launch record, in a private temporary directory",
    ),
    (
        "src/fs/trash/freedesktop.rs",
        "at",
        "the folders of a system trash, for what is purged from the graveyard",
    ),
    (
        "src/fs/trash/freedesktop.rs",
        "own",
        "the folders of a system trash, for what is purged from the graveyard",
    ),
    (
        "src/fs/trash/freedesktop.rs",
        "take",
        "what says where an item in the system trash was, for what is purged from the graveyard",
    ),
    (
        "src/fs/trash/freedesktop.rs",
        "write_new",
        "what says where an item in the system trash was, for what is purged from the graveyard",
    ),
    (
        "src/fs/trash/macos.rs",
        "move_one",
        "the mode of a folder on its way to the system trash, purged from the graveyard",
    ),
    (
        "src/state/graveyard.rs",
        "unpack_to_trash",
        "a graveyard entry restored into a temporary directory and handed to the trash",
    ),
    (
        "src/app/archive/kept.rs",
        "clean_all_staging",
        "an archive's staging, extraction or repack, under the cache or the user's tree",
    ),
    (
        "src/app/archive/kept.rs",
        "keep",
        "an archive's unwritten changes moved out of its staging, which no handover reads",
    ),
    (
        "src/app/archive/kept.rs",
        "keep_left",
        "an archive's unwritten changes moved out of its staging, which no handover reads",
    ),
    (
        "src/app/archive/kept.rs",
        "keep_left_saves",
        "an editor's save its dead spyc never took back, which no handover reads",
    ),
    (
        "src/app/archive/kept.rs",
        "keep_save",
        "an editor's save its dead spyc never took back, which no handover reads",
    ),
    (
        "src/app/archive/kept.rs",
        "settle_unwritten_notes",
        "the list of an archive's unwritten changes, beside its staging, which no handover reads",
    ),
    (
        "src/app/archive.rs",
        "sweep_trees",
        "an archive's staging, extraction or repack, under the cache or the user's tree",
    ),
    (
        "src/app/archive.rs",
        "set_aside",
        "an archive's staging, extraction or repack, under the cache or the user's tree",
    ),
    (
        "src/app/archive/command.rs",
        "discard_pending",
        "an archive's staging, extraction or repack, under the cache or the user's tree",
    ),
    (
        "src/app/archive/copy_out.rs",
        "drop",
        "an archive's staging, extraction or repack, under the cache or the user's tree",
    ),
    (
        "src/app/archive/edits.rs",
        "editor_target",
        "a member's copy for the user's editor, in a private folder under the state directory",
    ),
    (
        "src/app/archive/edits.rs",
        "put_back_edits",
        "an archive's staging, extraction or repack, under the cache or the user's tree",
    ),
    (
        "src/app/archive/edits.rs",
        "start",
        "an archive's staging, extraction or repack, under the cache or the user's tree",
    ),
    (
        "src/app/archive/given.rs",
        "take_save",
        "an archive's staging, extraction or repack, under the cache or the user's tree",
    ),
    (
        "src/app/archive/screen.rs",
        "screen_mount_paths",
        "an archive's staging, extraction or repack, under the cache or the user's tree",
    ),
    (
        "src/app/archive/screen.rs",
        "record_pending",
        "an archive's staging, extraction or repack, under the cache or the user's tree",
    ),
    (
        "src/app/archive/held.rs",
        "move_file",
        "an archive's staging, extraction or repack, under the cache or the user's tree",
    ),
    (
        "src/app/archive/held.rs",
        "delete_copies",
        "an archive's staging, extraction or repack, under the cache or the user's tree",
    ),
    (
        "src/app/archive/held.rs",
        "hold_edits",
        "an archive's staging, extraction or repack, under the cache or the user's tree",
    ),
    (
        "src/app/archive/held.rs",
        "move_aside",
        "an archive's staging, extraction or repack, under the cache or the user's tree",
    ),
    (
        "src/app/archive/held.rs",
        "keep_aside",
        "an archive's unwritten changes moved out of its staging, which no handover reads",
    ),
    (
        "src/app/archive/held.rs",
        "not_carried",
        "an archive's unwritten changes moved out of its staging, which no handover reads",
    ),
    (
        "src/app/archive/held.rs",
        "hold_more",
        "an archive's unwritten changes moved out of its staging, which no handover reads",
    ),
    (
        "src/app/archive/held.rs",
        "fill",
        "an archive's staging, extraction or repack, under the cache or the user's tree",
    ),
    (
        "src/app/archive/held.rs",
        "take_tree",
        "an archive's staging, extraction or repack, under the cache or the user's tree",
    ),
    (
        "src/app/archive/held.rs",
        "make_folders",
        "an archive's staging, extraction or repack, under the cache or the user's tree",
    ),
    (
        "src/app/archive/held.rs",
        "keep_saved",
        "an archive's unwritten changes moved out of its staging, which no handover reads",
    ),
    (
        "src/app/archive/extracted.rs",
        "list_files",
        "the list of what a read extracts, beside an archive's staging, which no handover reads",
    ),
    (
        "src/app/archive/held.rs",
        "do_away",
        "an archive's staging, extraction or repack, under the cache or the user's tree",
    ),
    (
        "src/app/archive/extracted.rs",
        "remove_unless_saved_in",
        "what was extracted of an archive now gone, which no handover reads",
    ),
    (
        "src/app/archive/extracted.rs",
        "start",
        "the list of what a read extracts, beside an archive's staging, which no handover reads",
    ),
    (
        "src/app/archive/extracted.rs",
        "unlist",
        "the list of what a read extracts, beside an archive's staging, which no handover reads",
    ),
    (
        "src/app/archive/writes.rs",
        "copy_one",
        "an archive's staging, extraction or repack, under the cache or the user's tree",
    ),
    (
        "src/app/archive/writes.rs",
        "drop",
        "an archive's staging, extraction or repack, under the cache or the user's tree",
    ),
    (
        "src/app/archive/writes.rs",
        "restore_late_edits",
        "an archive's staging, extraction or repack, under the cache or the user's tree",
    ),
    (
        "src/app/archive/kept.rs",
        "list_beside",
        "the list of an archive's unwritten changes, beside its staging, which no handover reads",
    ),
    (
        "src/app/archive_ops.rs",
        "run_archive_op",
        "an archive's staging, extraction or repack, under the cache or the user's tree",
    ),
    (
        "src/app/archive_ops.rs",
        "tree_for",
        "an archive's staging, extraction or repack, under the cache or the user's tree",
    ),
    (
        "src/app/archive_ops.rs",
        "filled",
        "an archive's staging, extraction or repack, under the cache or the user's tree",
    ),
    (
        "src/app/cwd_file.rs",
        "write_cwd_file",
        "the --cwd-file the calling shell asked for",
    ),
    (
        "src/app/effect/executor.rs",
        "restore_pending_pager_return",
        "a pager's output, saved where the user said",
    ),
    (
        "src/app/image_ops.rs",
        "viewer_scratch_path",
        "a scratch or chosen file for viewing or saving what is shown",
    ),
    (
        "src/app/image_ops.rs",
        "write_viewer_file",
        "a scratch or chosen file for viewing or saving what is shown",
    ),
    (
        "src/app/prompt.rs",
        "dispatch_prompt",
        "the file a prompt asks for (a new file or directory) in the user's tree",
    ),
    (
        "src/app/prompt.rs",
        "make_dir_typed",
        "the folder a prompt asks for in the user's tree",
    ),
    (
        "src/app/worktree_clean.rs",
        "archive_dirty",
        "a git worktree's files and its admin files",
    ),
    (
        "src/app/worktree_clean.rs",
        "staging_dir",
        "a git worktree's files and its admin files",
    ),
    (
        "src/archive/read/mod.rs",
        "stream_mount_telling",
        "an archive's staging, extraction or repack, under the cache or the user's tree",
    ),
    (
        "src/archive/read/mod.rs",
        "write_member",
        "an archive's staging, extraction or repack, under the cache or the user's tree",
    ),
    (
        "src/archive/read/mod.rs",
        "extract",
        "an archive's staging, extraction or repack, under the cache or the user's tree",
    ),
    (
        "src/archive/read/mod.rs",
        "contained_dest",
        "an archive's staging, extraction or repack, under the cache or the user's tree",
    ),
    (
        "src/archive/read/mod.rs",
        "create_parent",
        "an archive's staging, extraction or repack, under the cache or the user's tree",
    ),
    (
        "src/archive/read/mod.rs",
        "link_member",
        "an archive's staging, extraction or repack, under the cache or the user's tree",
    ),
    (
        "src/archive/read/take_out.rs",
        "take_out",
        "an archive's staging, extraction or repack, under the cache or the user's tree",
    ),
    (
        "src/archive/read/take_out.rs",
        "put",
        "an archive's staging, extraction or repack, under the cache or the user's tree",
    ),
    (
        "src/archive/read/take_out.rs",
        "read_streamed",
        "an archive's staging, extraction or repack, under the cache or the user's tree",
    ),
    (
        "src/archive/write.rs",
        "write_zip",
        "an archive's staging, extraction or repack, under the cache or the user's tree",
    ),
    (
        "src/archive/write.rs",
        "write_tar",
        "an archive's staging, extraction or repack, under the cache or the user's tree",
    ),
    (
        "src/config/project_file.rs",
        "create",
        "a project's .spycrc.toml",
    ),
    (
        "src/config/project_file.rs",
        "rename",
        "a project's .spycrc.toml",
    ),
    (
        "src/context.rs",
        "write_context_file",
        "an agent's context file, which says where no program runs",
    ),
    (
        "src/context.rs",
        "remove_context_file",
        "an agent's context file, which says where no program runs",
    ),
    (
        "src/context.rs",
        "sweep_orphan_context_files",
        "an agent's context file, which says where no program runs",
    ),
    ("src/crash_report.rs", "write_report", "a crash report"),
    (
        "src/fs/atomic.rs",
        "write_atomic",
        "the write helper itself: a call to it counts as a write wherever it is",
    ),
    (
        "src/fs/atomic.rs",
        "write_atomic_unsynced",
        "the write helper itself: a call to it counts as a write wherever it is",
    ),
    (
        "src/fs/atomic.rs",
        "write_atomic_with_permissions",
        "the write helper itself: a call to it counts as a write wherever it is",
    ),
    (
        "src/archive/read/take_out.rs",
        "make_folders",
        "the folder a copy out of an archive makes its files in",
    ),
    (
        "src/archive/read/take_out.rs",
        "open",
        "the mode of a folder that a copy out of an archive made",
    ),
    (
        "src/fs/ops.rs",
        "remove_tree",
        "the file commander's copy, move, remove or chmod of the user's files",
    ),
    (
        "src/fs/ops.rs",
        "copy_tree_recursive",
        "the file commander's copy, move, remove or chmod of the user's files",
    ),
    (
        "src/fs/ops.rs",
        "copy_file",
        "the file commander's copy, move, remove or chmod of the user's files",
    ),
    (
        "src/fs/ops.rs",
        "as_the_old_one",
        "the file commander's copy, move, remove or chmod of the user's files",
    ),
    (
        "src/fs/ops.rs",
        "copy_bytes",
        "the file commander's copy, move, remove or chmod of the user's files",
    ),
    (
        "src/fs/ops.rs",
        "rename_to",
        "the file commander's copy, move, remove or chmod of the user's files",
    ),
    (
        "src/fs/ops.rs",
        "take_new_form",
        "the file commander's copy, move, remove or chmod of the user's files",
    ),
    (
        "src/fs/ops.rs",
        "take_its_place",
        "the file commander's copy, move, remove or chmod of the user's files",
    ),
    (
        "src/fs/ops/kept.rs",
        "as_if_written_into",
        "the file commander's copy, move, remove or chmod of the user's files",
    ),
    (
        "src/fs/ops/own_source.rs",
        "remove_as_copied",
        "the file commander's copy, move, remove or chmod of the user's files",
    ),
    (
        "src/fs/ops/moved.rs",
        "file",
        "the file commander's copy, move, remove or chmod of the user's files",
    ),
    (
        "src/fs/ops/moved.rs",
        "make_folder",
        "the file commander's copy, move, remove or chmod of the user's files",
    ),
    (
        "src/fs/ops/moved.rs",
        "folder",
        "the file commander's copy, move, remove or chmod of the user's files",
    ),
    (
        "src/fs/ops/moved.rs",
        "close",
        "the file commander's copy, move, remove or chmod of the user's files",
    ),
    (
        "src/fs/ops/special.rs",
        "make_pipe",
        "the file commander's copy, move, remove or chmod of the user's files",
    ),
    (
        "src/fs/ops/apart.rs",
        "remove",
        "the folder a copy makes its files in, beside the user's",
    ),
    (
        "src/fs/ops/apart.rs",
        "for_a_tree",
        "the folder a copy makes its files in, beside the user's",
    ),
    (
        "src/fs/ops/apart.rs",
        "given_back",
        "the folder a copy makes its files in, beside the user's",
    ),
    (
        "src/fs/ops/apart.rs",
        "made_in",
        "the folder a copy makes its files in, beside the user's",
    ),
    (
        "src/fs/ops/apart.rs",
        "remove_file",
        "the folder a copy makes its files in, beside the user's",
    ),
    (
        "src/fs/ops/apart.rs",
        "remove_tree",
        "the folder a copy makes its files in, beside the user's",
    ),
    (
        "src/fs/ops/arrive.rs",
        "unpack_by",
        "a file put from the inventory, or what the graveyard restores, among the user's files",
    ),
    (
        "src/fs/ops/arrive.rs",
        "what_goes_where",
        "a file put from the inventory, or what the graveyard restores, among the user's files",
    ),
    (
        "src/fs/ops/arrive.rs",
        "move_new",
        "a file put from the inventory, or what the graveyard restores, among the user's files",
    ),
    (
        "src/fs/ops/arrive.rs",
        "rename_new",
        "a file put from the inventory, or what the graveyard restores, among the user's files",
    ),
    (
        "src/fs/ops.rs",
        "chmod_add_bits",
        "the file commander's copy, move, remove or chmod of the user's files",
    ),
    (
        "src/fuzz.rs",
        "archive_container",
        "the fuzz facade's scratch files",
    ),
    (
        "src/git/restore.rs",
        "restore_to_worktree",
        "a git worktree's files and its admin files",
    ),
    (
        "src/git/worktree.rs",
        "materialize_worktree_with",
        "a git worktree's files and its admin files",
    ),
    (
        "src/git/worktree.rs",
        "resolve_or_create_branch",
        "a git worktree's files and its admin files",
    ),
    (
        "src/git/worktree.rs",
        "write_admin_files",
        "a git worktree's files and its admin files",
    ),
    (
        "src/git/worktree.rs",
        "remove_inner",
        "a git worktree's files and its admin files",
    ),
    (
        "src/git/worktree.rs",
        "tear_down",
        "a git worktree's files and its admin files",
    ),
    (
        "src/git/worktree.rs",
        "finish_removal",
        "a git worktree's files and its admin files",
    ),
    (
        "src/git/worktree.rs",
        "restore_git_file",
        "a git worktree's files and its admin files",
    ),
    (
        "src/git/claim.rs",
        "whole",
        "a git worktree's lock file, among its admin files",
    ),
    (
        "src/git/claim.rs",
        "in_place",
        "a git worktree's lock file, among its admin files",
    ),
    (
        "src/git/claim.rs",
        "release",
        "a git worktree's lock file, among its admin files",
    ),
    (
        "src/mcp/mod.rs",
        "start_status_trace",
        "the status trace file a debug variable asks for",
    ),
    (
        "src/mcp/mod.rs",
        "stop_status_trace",
        "the status trace file a debug variable asks for",
    ),
    (
        "src/mcp/server.rs",
        "discover_among",
        "the MCP socket and its root marker, which every spyc makes for itself",
    ),
    (
        "src/mcp/server.rs",
        "write_root_marker",
        "the MCP socket and its root marker, which every spyc makes for itself",
    ),
    (
        "src/mcp/server.rs",
        "sweep_orphan_root_markers",
        "the MCP socket and its root marker, which every spyc makes for itself",
    ),
    (
        "src/mcp/server.rs",
        "start_socket_server",
        "the MCP socket and its root marker, which every spyc makes for itself",
    ),
    (
        "src/mcp/server.rs",
        "bind_owners_alone",
        "the MCP socket and its root marker, which every spyc makes for itself",
    ),
    (
        "src/mcp/server.rs",
        "cleanup_socket",
        "the MCP socket and its root marker, which every spyc makes for itself",
    ),
    (
        "src/mcp/behind.rs",
        "mark_in",
        "the empty file that says a spyc restarts, which says where no program runs or whose it is",
    ),
    (
        "src/mcp/behind.rs",
        "publish_behind",
        "the empty file that says a spyc restarts, which says where no program runs or whose it is",
    ),
    (
        "src/merge_driver.rs",
        "run_merge_driver",
        "git's merge driver: the merged file and the user's git config",
    ),
    (
        "src/merge_driver.rs",
        "ensure_installed",
        "git's merge driver: the merged file and the user's git config",
    ),
    (
        "src/pane/jar/place.rs",
        "prepare_sessions",
        "makes the sessions' socket directory, private: it writes no session, token or socket",
    ),
    (
        "src/pane/jar/place.rs",
        "prepare_dirs",
        "makes the jars' directories, private: it writes no session, token or socket",
    ),
    (
        "src/pane/jar/session.rs",
        "starting",
        "makes the empty lock file session jar starts take, which no later spyc reads to find \
         or take a session",
    ),
    (
        "src/pane/jar/session.rs",
        "forget_name",
        "removes the name an ended session went by: in `session::start` before a new jar binds \
         its address (in KEPT), and in the sweep, never inside a step of a handover",
    ),
    (
        "src/pane/jar/session/terminal_file.rs",
        "name_terminal",
        "says what terminal `spyc attach` is in, before it attaches or attaches again: read for \
         how to draw on it and what to say there, never to find or take a session",
    ),
    (
        "src/pane/jar/session/terminal_file.rs",
        "forget_terminal",
        "removes what terminal an ended session was attached to, read for how to draw on it",
    ),
    (
        "src/pane/jar/place.rs",
        "sweep_dir",
        "removes ended jars' sockets and locks, never inside a step of a handover (`jar::sweep_once` \
         waits for a jar outside one; `place::sweep` asserts it in debug builds)",
    ),
    (
        "src/pane/jar/place.rs",
        "record_shown_as",
        "marks a failed jar's record shown: it writes no session, token or socket",
    ),
    (
        "src/pane/jar/place.rs",
        "forget_shown",
        "removes a failed jar's record shown whole, and its mark: no session, token or socket",
    ),
    (
        "src/pane/jar/place.rs",
        "set_record_aside",
        "sets a failed jar's record aside before a new jar starts at its socket: no session, token or socket",
    ),
    (
        "src/pane/jar/place.rs",
        "forget_record",
        "removes a gone jar's record once shown, and a trim's leftover: no session, token or socket",
    ),
    (
        "src/pane/jar/remote.rs",
        "forget_far_jar",
        "removes the socket this spyc's ssh listened at for a remote tab's jar that has gone, which \
         no other spyc reads: no session, token or session jar's socket",
    ),
    (
        "src/pane/jar/remote/mark.rs",
        "keep",
        "names a remote tab's jar on its host before its start is sent, on that start's worker: \
         no session or token, and the next spyc reads it as well as the save",
    ),
    (
        "src/pane/jar/remote/mark.rs",
        "forget",
        "removes the name of a jar its host says has gone: no session, token or socket",
    ),
    (
        "src/pane/jar/start_mark.rs",
        "mark_held",
        "marks a jar's start, its take-back or a restore's asking of it, or puts back the mark \
         one of those replaced, beside its token: no session, token or socket, and a mark names \
         its spyc only while that spyc runs; what else it says is of a start a save has yet to list",
    ),
    (
        "src/pane/jar/start_mark.rs",
        "say_told",
        "a jar's start mark says its start failed, on that start's worker: no session, token or \
         socket, and nothing a handover keeps",
    ),
    (
        "src/pane/jar/start_mark.rs",
        "remove",
        "removes a jar's start mark once a save lists the jar, its start fails, or its token is \
         forgotten: no session, token or socket, and a mark left behind names its spyc only \
         while that spyc runs",
    ),
    (
        "src/pane/jar/start_token.rs",
        "now_at",
        "makes the empty lock file one start of a tab's jar at a time holds, which no spyc reads \
         to find or take a session",
    ),
    (
        "src/pane/jar/start_token.rs",
        "drop",
        "removes that lock file as the start ends: no session, token or socket",
    ),
    (
        "src/pane/jar/store.rs",
        "hold",
        "the lock file a spyc keeps on its store entry, which no handover writes",
    ),
    (
        "src/pane/jar/store.rs",
        "put",
        "the store of spyc-jar binaries",
    ),
    (
        "src/pane/jar/store.rs",
        "sweep_entries",
        "the store of spyc-jar binaries, and the copies beside the sockets",
    ),
    (
        "src/fs/saved.rs",
        "save_as",
        "a pager's output or a pane's text the user saves, in their own directory",
    ),
    (
        "src/pane/ssh_agent.rs",
        "prepare",
        "the per-tab SSH agent links",
    ),
    (
        "src/pane/ssh_agent.rs",
        "point",
        "the per-tab SSH agent links",
    ),
    (
        "src/pane/ssh_agent.rs",
        "remove_tab_link",
        "a closed tab's SSH agent link, its program ended",
    ),
    (
        "src/pane/ssh_agent.rs",
        "remove_gone",
        "the SSH agent links of tabs whose jars are gone",
    ),
    (
        "src/proc_group/boot.rs",
        "kept",
        "the boot's start every process start counts from, kept once per boot",
    ),
    (
        "src/proc_group/boot.rs",
        "prune",
        "boot files untouched for 90 days",
    ),
    (
        "src/proc_group/boot.rs",
        "root",
        "a unit test's temporary state root, made once per test process",
    ),
    ("src/skill/mod.rs", "install_in", "the agent skill's files"),
    ("src/skill/mod.rs", "remove_in", "the agent skill's files"),
    (
        "src/state/boards.rs",
        "tell_folder",
        "a project's board of agents' posts, which says where no program runs",
    ),
    (
        "src/state/boards/file.rs",
        "drop_leftovers",
        "a project's board of agents' posts, which says where no program runs",
    ),
    (
        "src/state/boards/file.rs",
        "append",
        "a project's board of agents' posts, which says where no program runs",
    ),
    (
        "src/state/boards/file.rs",
        "lock",
        "a project's board of agents' posts, which says where no program runs",
    ),
    (
        "src/state/boards/file.rs",
        "sweep",
        "a project's board of agents' posts, which says where no program runs",
    ),
    (
        "src/state/boards/file.rs",
        "replace",
        "a project's board of agents' posts, which says where no program runs",
    ),
    (
        "src/state/event_log.rs",
        "append",
        "the session's event log, which says where no program runs",
    ),
    (
        "src/state/event_log.rs",
        "keep_newer_half",
        "the session's event log, which says where no program runs",
    ),
    (
        "src/state/event_log.rs",
        "carry",
        "the session's event log, which says where no program runs",
    ),
    (
        "src/state/event_log.rs",
        "back",
        "the session's event log, which says where no program runs",
    ),
    (
        "src/state/name_hold.rs",
        "take",
        "makes the file a spyc's hold on its name locks, of which a draw takes only the `flock` \
         as a fact; the kernel lets the lock go when its spyc dies",
    ),
    (
        "src/state/name_hold.rs",
        "drop",
        "removes a name's lock file with its last holder; only the `flock` on it is a fact",
    ),
    (
        "src/state/frecency.rs",
        "save",
        "one of spyc's own state files (history, marks, picks, graveyard…), which say where no program runs",
    ),
    (
        "src/state/graveyard.rs",
        "archive",
        "one of spyc's own state files (history, marks, picks, graveyard…), which say where no program runs",
    ),
    (
        "src/state/graveyard.rs",
        "restore",
        "one of spyc's own state files (history, marks, picks, graveyard…), which say where no program runs",
    ),
    (
        "src/state/graveyard.rs",
        "delete_entry",
        "one of spyc's own state files (history, marks, picks, graveyard…), which say where no program runs",
    ),
    (
        "src/state/harpoon.rs",
        "lock_lists",
        "makes the harpoon lists' lock file, which is empty and says nothing",
    ),
    (
        "src/state/harpoon.rs",
        "save",
        "one of spyc's own state files (history, marks, picks, graveyard…), which say where no program runs",
    ),
    (
        "src/state/health.rs",
        "check_paired_dir",
        "one of spyc's own state files (history, marks, picks, graveyard…), which say where no program runs",
    ),
    (
        "src/state/health.rs",
        "check_sessions",
        "one of spyc's own state files (history, marks, picks, graveyard…), which say where no program runs",
    ),
    (
        "src/state/history.rs",
        "save",
        "one of spyc's own state files (history, marks, picks, graveyard…), which say where no program runs",
    ),
    (
        "src/state/inventory.rs",
        "yank_as",
        "one of spyc's own state files (history, marks, picks, graveyard…), which say where no program runs",
    ),
    (
        "src/state/inventory.rs",
        "put_item",
        "one of spyc's own state files (history, marks, picks, graveyard…), which say where no program runs",
    ),
    (
        "src/state/inventory.rs",
        "remove_pair",
        "one of spyc's own state files (history, marks, picks, graveyard…), which say where no program runs",
    ),
    (
        "src/state/inventory.rs",
        "record_mode",
        "one of spyc's own state files (history, marks, picks, graveyard…), which say where no program runs",
    ),
    (
        "src/state/learned.rs",
        "save",
        "one of spyc's own state files (history, marks, picks, graveyard…), which say where no program runs",
    ),
    (
        "src/state/marks.rs",
        "save",
        "one of spyc's own state files (history, marks, picks, graveyard…), which say where no program runs",
    ),
    (
        "src/state/mod.rs",
        "open_state_file",
        "opens one of spyc's own state files by name; no session or token is one",
    ),
    (
        "src/state/mod.rs",
        "open_state_file_new",
        "makes one of spyc's own state files new (a crash report); no session or token is one",
    ),
    (
        "src/state/pager_positions.rs",
        "save",
        "one of spyc's own state files (history, marks, picks, graveyard…), which say where no program runs",
    ),
    (
        "src/state/private.rs",
        "make_one",
        "the state directory's write helper itself: a call to it counts as a write wherever it is",
    ),
    (
        "src/state/private.rs",
        "open_root",
        "the state directory's write helper itself: a call to it counts as a write wherever it is",
    ),
    (
        "src/state/private.rs",
        "temp_dir",
        "the state directory's write helper itself: a call to it counts as a write wherever it is",
    ),
    (
        "src/state/remote_hosts.rs",
        "lock",
        "the empty file two spycs that change the hosts at once take turns by: it says nothing",
    ),
    (
        "src/state/remote_hosts.rs",
        "write",
        "the hosts added in spyc: how ssh reaches each, and nothing of what runs there",
    ),
    (
        "src/state/sessions/mod.rs",
        "save_in",
        "the body of a session save: save_session_in and save_waited_for tell once it returns",
    ),
    (
        "src/state/sessions/prune.rs",
        "prune_old",
        "part of a save, which tells the check once it has written",
    ),
    (
        "src/state/skill_prompt.rs",
        "decline",
        "one of spyc's own state files (history, marks, picks, graveyard…), which say where no program runs",
    ),
    (
        "src/state/skill_prompt.rs",
        "clear",
        "one of spyc's own state files (history, marks, picks, graveyard…), which say where no program runs",
    ),
    (
        "src/state/tab_consent.rs",
        "save",
        "one of spyc's own state files (history, marks, picks, graveyard…), which say where no program runs",
    ),
    (
        "src/state/wiring_consent.rs",
        "set",
        "one of spyc's own state files (history, marks, picks, graveyard…), which say where no program runs",
    ),
    (
        "src/stderr_capture.rs",
        "open_log",
        "the per-run standard-error log",
    ),
    (
        "src/stderr_capture.rs",
        "kept",
        "the per-run standard-error log",
    ),
    (
        "src/stderr_capture.rs",
        "prune",
        "the per-run standard-error log",
    ),
    (
        "src/ui/pager/construct.rs",
        "write_to_temp",
        "a scratch or chosen file for viewing or saving what is shown",
    ),
    (
        "src/wiring/file.rs",
        "write",
        "an agent's own configuration (its MCP entry and hooks)",
    ),
    (
        "src/pane/earlier.rs",
        "start_program",
        "starts a tab's program or its jar, which no handover does: it starts only the session's own jar (session::start_in, which tells)",
    ),
    (
        "src/pane/jar/ending.rs",
        "clear_for_start",
        "clears a tab's last jar's socket and token before that tab's jar starts, which no handover does: it starts only the session's own (session::start_in, which tells)",
    ),
    (
        "src/remote/control.rs",
        "end_at",
        "removes the control socket of an ssh master whose spyc was killed: no session, token, \
         session jar or jar connection",
    ),
    (
        "src/remote/ssh.rs",
        "spawn",
        "makes the directory of spyc's own ssh masters' control sockets and clears a socket an earlier spyc of this pid left there, on a `:remote connect` worker, which no handover's step starts: no session, token, session jar or jar connection",
    ),
    (
        "src/remote/ssh.rs",
        "end_by_pid",
        "removes the control socket of spyc's own ssh master, named for this spyc's pid, which no later spyc reads to find or take a session; `finish` ends the masters before a handover begins",
    ),
];
