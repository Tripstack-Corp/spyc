//! Help content — the `?` screen. Rendered via the pager so it scrolls
//! and supports search. Content is hardcoded so it always reflects what
//! the resolver actually binds; user bindings from `.spycrc` are appended,
//! and a row whose key one of them took says so.

use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};

use super::display_pad_right;
use crate::keymap::live_key::first_key;
use crate::keymap::view_keys::{KeyView, Shown};
use crate::keymap::{Action, BoundAction, Resolver, ResolverOutcome, UserKeymap};
use crate::ui::theme::Theme;

struct Section {
    title: &'static str,
    rows: &'static [(&'static str, &'static str)],
}

const SECTIONS: &[Section] = &[
    // Tier legend + the global (leader) menu lead the reference; the rest is
    // the frame (file-view) chords, then the pane (`^a`) chords. Hold any
    // prefix to get the which-key popup of what completes it.
    Section {
        title: "Key tiers",
        rows: &[
            (
                "GLOBAL",
                "Space (or ^a Space from the pane) — worktree, project, session",
            ),
            (
                "FRAME",
                "letter / g / H / [ ] chords — the file view (git, picks, sort, …)",
            ),
            (
                "PANE",
                "^a (^w) prefix — the pty pane + split (tabs, focus, zoom, send)",
            ),
            ("(hold a prefix)", "which-key popup lists what completes it"),
            (
                "(right-click)",
                "menu of what it lands on, each row with its key; on iTerm2, ⌃-right-click (keys: . and ^a .)",
            ),
        ],
    },
    Section {
        title: "Global menu (leader: Space, or ^a Space from the pane)",
        rows: &[
            ("Space w l|n|d", "worktree: list / new / delete"),
            ("Space p", "jump to PROJECT_HOME (overall project)"),
            ("Space P", "set PROJECT_HOME to current directory"),
            ("Space n", "open a directory as a project"),
            ("Space x", "close the project in view"),
            ("Space j", "list the projects, and reopen a closed one"),
            ("Space Space", "go to the project you were in last"),
            ("Space 1-9", "go to open project N"),
            ("Space ] [", "next / previous project, wrapping"),
            (
                "Space !",
                "go to the agent that needs you (^a ! from the pane)",
            ),
            (
                "Space b",
                "list every agent, what it needs and what it says, to go to one, and the threads on the project's board, to read one, take it off (x) or let more answers come (+)",
            ),
            (
                "Space h",
                "the remote hosts: a tab there, connect, disconnect, add",
            ),
            ("Space m", "make: a Makefile's targets, to run one"),
            ("Space s", "session info"),
            ("Space d", "detach (^a Space d from the pane)"),
            ("Space ?", "this help"),
            ("Space a", "about spyc (:about)"),
        ],
    },
    Section {
        title: "Navigation",
        rows: &[
            ("h  ←", "move left one column"),
            ("j  ↓", "move down one entry"),
            ("k  ↑", "move up one entry"),
            ("l  →", "move right one column"),
            ("gg", "top of the grid column the cursor is in"),
            ("G", "bottom of that column"),
            ("^B  PageUp", "previous page"),
            ("^F  PageDown", "next page"),
            ("0–9 <motion>", "count prefix (e.g. 5j, 10k)"),
        ],
    },
    Section {
        title: "Directories & files",
        rows: &[
            (
                "Enter",
                "enter dir / open file in the in-app pager (an image previews full-screen; or double-click it)",
            ),
            (
                "e  v",
                "enter dir / editor ($EDITOR) on file (suspends TUI)",
            ),
            ("V", "open $EDITOR in top pane (bottom pane stays visible)"),
            ("D", "open in pager (top pane, bottom pane stays visible)"),
            (
                ".",
                "menu for the entry under the cursor (↑↓←→ Enter pick a row, Esc closes; or right-click it)",
            ),
            ("u  -", "climb to parent"),
            (
                "Esc",
                "give up on a folder that is slow to open, or on connecting to a host",
            ),
            (
                "~  Home",
                "go to home directory ($HOME; in a list on a host, there)",
            ),
            (
                "J",
                "jump to a path (~, $VAR; ? history; offers the pane's last path)",
            ),
            (
                "F",
                "find file (project-wide fuzzy, gitignore-aware; on a host, below the folder shown)",
            ),
        ],
    },
    Section {
        title: "Picks (per-directory)",
        rows: &[
            ("t", "toggle pick on cursor entry"),
            ("T", "pick by glob pattern (prompt)"),
            ("^T", "pick all / clear all"),
            ("] p", "cursor to next picked entry (wraps)"),
            ("[ p", "cursor to prev picked entry (wraps)"),
        ],
    },
    Section {
        title: "Inventory & yank",
        rows: &[
            ("y y", "yank file(s) into inventory cache"),
            (
                "y f",
                "yank absolute path of entry or picks to clipboard (on a host, host:/path)",
            ),
            (
                "y d",
                "yank absolute path of the column's directory (on a host, host:/path)",
            ),
            ("y p", "yank visible pane output to clipboard"),
            ("y P", "yank last typed prompt to clipboard"),
            ("y a", "yank full pane scrollback to clipboard"),
            (
                ":yank-lines N",
                "yank the pane's newest N lines to clipboard",
            ),
            (
                ":copy-answer",
                "copy the agent's last answer to clipboard, as it wrote it",
            ),
            ("Y", "remove cursor file from inventory"),
            ("p", "put inventory files to current dir"),
            ("i", "toggle inventory view"),
            ("z", "clear inventory (moves to graveyard)"),
        ],
    },
    Section {
        title: "Inventory view (inside i)",
        rows: &[
            ("t  Space", "tag/untag items for partial put"),
            ("p", "put tagged (or all) to cwd"),
            ("x  d", "remove item (to graveyard)"),
            ("ESC  i", "return to directory view"),
        ],
    },
    Section {
        title: "Graveyard (soft-delete recovery, R-undo)",
        rows: &[
            (
                ":graveyard",
                "open graveyard view (map a key: command graveyard)",
            ),
            (":undo", "restore most-recent removal to original path"),
            ("p", "(in view) restore cursor entry to cwd"),
            ("P", "(in view) restore cursor entry to original path"),
            ("dd  x", "(in view) purge cursor entry to system trash"),
            ("Z", "(in view) purge ALL entries to system trash (confirm)"),
        ],
    },
    Section {
        title: "Ignore masks & filtering",
        rows: &[
            ("a", "toggle mask 1 (dotfiles by default)"),
            ("o", "toggle mask 2 (build artifacts by default)"),
            (
                "=",
                "limit — glob (! picks, git/g git changes, h harpoon, empty clears)",
            ),
        ],
    },
    Section {
        title: "File operations",
        rows: &[
            (
                "c",
                "copy selection to a destination (% = filename); asks before replacing, and takes \
                 a y once no key came for half a second",
            ),
            (
                "M",
                "move/rename selection (e.g. %.bak); asks before replacing, as c does",
            ),
            ("R  /  dd", "remove selection (confirm with y)"),
            ("Ndd", "remove cursor + N-1 entries below (e.g. 4dd)"),
            ("+", "make a new directory (prompt)"),
            ("O", "create new file in $EDITOR (prompt)"),
            ("L", "long listing; a directory's tree of sizes"),
            (":filetype", "the detected type of the selection"),
            (":chmod", "chmod +x on selection"),
        ],
    },
    Section {
        title: "Marks",
        rows: &[
            ("m{a-z}", "set mark at current dir + cursor"),
            ("'{a-z}", "jump to mark (chdir + focus)"),
            ("''", "jump back to previous directory (cd -)"),
            (":marks", "list the marks"),
            ("`", "jump to starting dir (set with gS or :startdir)"),
        ],
    },
    Section {
        title: "Harpoon (per-worktree pinned files, max 9)",
        rows: &[
            ("Ha", "append cursor file/dir to harpoon"),
            ("Hx", "remove cursor file/dir from harpoon"),
            ("H1..H9", "jump to harpoon slot N (chdir + focus)"),
            ("Hh", "open harpoon menu (j/k, K/J reorder, dd delete)"),
            ("=h", "limit listing to harpoon (incl. ancestor dirs)"),
        ],
    },
    Section {
        title: "Project home & session",
        rows: &[
            ("g w", "jump the focused column to its worktree / repo root"),
            ("g P", "set PROJECT_HOME to current directory"),
            ("g S", "set start dir (target of `) to current directory"),
            (
                ":project [.|<path>|clear|config|name [NEW]]",
                "manage PROJECT_HOME; config: its own config file; name: its name",
            ),
            (":startdir [.|<path>]", "manage start directory"),
            (
                ":order [N]",
                "move this project to place N; bare: the order",
            ),
            (
                ":name <NEW>",
                "rename the session (SPICE_SPICE style); or double-click its name",
            ),
            (":whoami", "show user@host"),
        ],
    },
    Section {
        title: "Sort",
        rows: &[
            ("S", "cycle sort: name → size → mtime → ext"),
            (
                ":sort <mode>|reverse|-",
                "set explicitly (name/size/mtime/ext) or toggle reverse",
            ),
        ],
    },
    Section {
        title: "Info",
        rows: &[
            (":date", "show date/time (UTC)"),
            ("g V", "show spyc version (also :version)"),
            ("I", "session info (pid, rss, counts)"),
            ("C", "toggle colors / mono"),
            (
                ":archive",
                "archive mount: info / list / write / discard / unmount / cancel (Enter on an archive mounts it)",
            ),
            (
                ":activity",
                "toggle activity monitor; :activity transparent|solid → overlay style; :activity dump → per-pane dot-status (why-status) report + MCP connections in a pager",
            ),
            (
                ":setenv [-p] NAME=VALUE",
                "set a variable for this project (-p saves it)",
            ),
            (":unsetenv NAME", "take a :setenv variable back"),
            (
                ":stderr",
                "what spyc's own stderr received, in a pager (the status bar's ⚠N counts unseen lines)",
            ),
            (
                ":events  :log",
                "the session's event log: every message the status line showed, with its time",
            ),
            (
                ":board  :board clear",
                "all that agents posted on this project's board, newest first; clear takes it off the disk, once you say y",
            ),
            (
                ":hints",
                "the menu hints that have faded; :hints reset brings them back, :hints off|on hides and shows every key hint for this run",
            ),
        ],
    },
    Section {
        title: "Pane path references",
        rows: &[
            ("g f", "jump to file path in pane output"),
            ("g F", "jump + open pager at line number"),
            (
                "J <host>:<path>",
                "show a remote host's file or folder (g f, g F, ^a u: a file in its tab)",
            ),
        ],
    },
    Section {
        title: "Git",
        rows: &[
            ("g d", "git diff HEAD (staged + unstaged + new)"),
            ("g D", "git diff --cached (staged changes only)"),
            ("g u", "git diff (unstaged — what changed since you staged)"),
            (
                "g m",
                "git diff since the branch left its base (+ uncommitted)",
            ),
            (
                "g M",
                "the same for the whole branch, wherever the cursor is",
            ),
            (
                ":diff [<base>]",
                "as g M, from a branch, tag or commit you name",
            ),
            ("g b", "git blame (cursor file)"),
            ("g r", "restore a deleted (struck-through) file from git"),
            ("] g", "cursor to next git-changed entry (wraps)"),
            ("[ g", "cursor to prev git-changed entry (wraps)"),
            ("W l", "list worktrees (N Enter to switch, s to sort)"),
            ("W n", "new worktree (prompt for branch)"),
            ("W d", "delete current worktree (confirm)"),
            (
                ":why-git",
                "where each column's git marks come from, in a pager",
            ),
        ],
    },
    Section {
        title: "Split pane (^a prefix, ^w also works)",
        rows: &[
            ("^\\  F10  ^a \\", "toggle the bottom pane (claude)"),
            ("F9", "open pane with claude --resume"),
            ("^a j / ^a k", "focus pane (down) / list (up)"),
            ("^a n  ^a ]", "next tab"),
            ("^a p  ^a [", "prev tab"),
            (
                "^a c",
                "new pane tab (prompt for command; opens in the project home, or on a host in the folder shown)",
            ),
            (
                "^a C",
                "new pane tab (prompt for command + cwd; on a host, :path is one here)",
            ),
            (
                "^a K  ^a x",
                "close active pane tab, ending its program (confirms if that still runs, or may: a tab with ?)",
            ),
            ("^a 1..9", "switch to tab N"),
            ("^a ^a", "jump to last-active tab"),
            ("^a r", "rename active tab"),
            (
                ":tab-order [N]",
                "move active tab to place N; bare: the tabs' order",
            ),
            (
                "^a R",
                "restart active tab in place, resuming its agent's conversation (confirms if its child is still running, or to send a prompt again)",
            ),
            (
                "^a F",
                "fork active tab: claude/codex branch its conversation into a new tab; a shell tab copies",
            ),
            (
                "●  ■  ○  ·",
                "agent tab dot: pulse ● working, red square ■ blocked, teal square ■ done (◊ in mono), blue ○ waiting on background work, dim · idle, ✕ failed or ended, ? an end spyc didn't see (:why-status explains it in a pager)",
            ),
            (
                ":hooks [on|on!|off|ask] [agent]",
                "wire claude/codex/agy into spyc (asked once per agent); on! also restarts+resumes a claude pane",
            ),
            (
                ":startup-tabs [forget]",
                "where launch's pane tabs come from; forget re-asks about a project .spycrc.toml's list",
            ),
            (
                ":mouse on|off|auto",
                "real mouse reporting (scroll what's under the pointer); off restores terminal text selection",
            ),
            (
                "Ctrl+drag (pane)",
                "select through spyc; release copies held text; Ctrl+click is consumed (iTerm2 needs Ctrl-click reporting)",
            ),
            (
                ":notify test",
                "fire every notification channel (bell + visual + desktop) to verify setup",
            ),
            (
                ":skill",
                "agent skill (claude, codex and agy skills dirs): status | update [replace [AGENT]] | remove | ask",
            ),
            (
                "^a +  ^a -",
                "grow / shrink the focused split (pane height / vsplit width)",
            ),
            ("^a z", "zoom the active region — list or bottom pane"),
            (
                "^s |  ^a |",
                "vertical split: open / close (cursor-file preview)",
            ),
            (
                "^s r",
                "vertical split: open the preview or second list closed last again, as it was",
            ),
            (
                "^s f  ^a f",
                "vertical split: flip height — full-height / top-only ([layout] vsplit_mode)",
            ),
            ("^a a  ^a h", "focus column a (left)"),
            ("^a b  ^a l", "focus column b (right)"),
            ("^a d", "toggle the fade on what lacks the keys"),
            ("^s n", "open a second file-commander (at PROJECT_HOME)"),
            ("^s x", "close the second file-commander"),
            (
                "^a v",
                "scroll pane history in the in-app pager (/ ? n/N, :N, V, ^v, y; T swaps capture/transcript, t toggles transcript tool calls; H transcript help)",
            ),
            (
                "Shift-PgUp",
                "the same, a page up, unless the program takes the key (Shift-PgDn pages down; many terminals keep it)",
            ),
            (
                ":dump-scrollback",
                "write the active tab's scrollback to spyc-scrollback.txt in the state dir",
            ),
            (
                "^a t",
                "open agy thinking history in the in-app pager (r reload, Esc close)",
            ),
            (
                "^a u",
                "quick select a URL/path/SHA/IP: label copies, CAPITAL opens, ^label types it",
            ),
            (
                "^a .",
                "menu for the active pane tab (or right-click the pane or a tab label)",
            ),
            (
                "^a g",
                "image gallery popup: received + unsent pastes (Enter view, q close)",
            ),
            (
                "^a s",
                "send selection paths to the pane (relative to its cwd; dirs end in /; on a host, host:/path)",
            ),
            (
                "^a ↓",
                "send a literal ^a to the pane (e.g. so Claude receives it)",
            ),
            (
                "^w ^w  ^w ↓",
                "send a literal ^w to the pane (a shell's word erase); [pane] ctrl_w_prefix = false sends a focused pane every ^w",
            ),
            (
                "^a Esc",
                "send a plain Esc to the pane, past the Claude vim-mode Esc guard",
            ),
            ("^a !", "go to the agent that needs you, in any project"),
            ("^a P", "pipe file contents of selection to pane"),
            ("^a i", "pipe inventory file contents to pane"),
            (
                "^a >",
                "send the lines held for a shell that would run them",
            ),
            ("^a Del", "drop the lines held for a shell"),
            (
                "^z",
                "suspend/resume the pane's child (💤); shell ^z forwards as usual",
            ),
            ("Ctrl+J", "newline in pane (multi-line input)"),
        ],
    },
    Section {
        title: "Pane default command (^a c)",
        rows: &[(
            "resolves",
            "$SPYC_PANE_CMD env → [pane] default_command in .spycrc.toml → \"claude\"",
        )],
    },
    Section {
        title: "Shell-out & commands",
        rows: &[
            (
                "!",
                "capture output → pager (PTY-backed; sudo/ssh prompts work)",
            ),
            ("!!", "repeat last captured command"),
            ("!?", "history editor — vi-edit, /search, :N jump, ^D del"),
            (
                "Esc ? / Esc Space",
                "open the prompt's history editor mid-prompt in !, ; or : (Normal mode)",
            ),
            (";", "interactive → runs in top pane (top, vim, htop, less)"),
            (
                "$",
                "drop into $SHELL in current dir (sets SPYC_SUBSHELL=1)",
            ),
            (
                ":",
                "command line (:cd, :sort, :grep, :limit, :lua, :set, :!, :;, :q)",
            ),
            (
                ":lua",
                "status|on|off|reload — engine control (init.lua: spyc.map/spyc.command/spyc.on events)",
            ),
            (
                ":prompt",
                "<name> — type a [prompts] template into the pane (bare: list them)",
            ),
        ],
    },
    Section {
        title: "Capture mode (! / !!) — substitution & runtime keys",
        rows: &[
            (
                "%",
                "cursor file (or all picks if any), shell-quoted, relative to the column's dir",
            ),
            ("%%", "literal percent sign"),
            (
                "^C",
                "interrupt the running capture (SIGINT to the command in front)",
            ),
            (
                "^\\",
                "hard-kill the running capture (SIGKILL to the command and its shell)",
            ),
            ("^Z", "send to background; resume later with :fg"),
        ],
    },
    Section {
        title: "Background tasks & buffer history",
        rows: &[
            ("^Z", "(in ! pager) send running task to the background"),
            (":fg", "resume the most-recent backgrounded task"),
            (":fg N", "resume task #N specifically"),
            (
                "g B",
                "open task viewer for the most-recent task (peek mode)",
            ),
            (":task N", "open task viewer for task #N"),
            (
                "[t  ]t",
                "(in pager) cycle task viewer prev/next by id (chord)",
            ),
            (
                ":exec",
                "run the executable under the cursor, output in the pager",
            ),
            (
                ":make [target]",
                "run a Makefile target in the pager; bare, the make menu",
            ),
            (
                ":cd <host>:<path>",
                "show a folder on another host in the list, to look only",
            ),
            (
                ":cd :<path>",
                "from a list on a host: a folder on this machine",
            ),
            (
                ":remote connect <host>",
                "connect to a remote host, and put this build there",
            ),
            (
                ":remote disconnect <host>",
                "end that connection; its tabs stay, and their programs run on",
            ),
            (
                ":remote add <host> [ssh]",
                "put a host on this project's list; remove takes it off",
            ),
            (
                ":remote production <host>",
                "mark a host red, asked about first; off clears the mark",
            ),
            (
                ":remote list",
                "this project's hosts and the others, as Space h shows them",
            ),
            (
                ":tab @<host> [cmd]",
                "a pane tab whose program runs on that host",
            ),
            (
                ":tab [cmd]",
                "in a folder on a host: a pane tab there, in that folder",
            ),
            (":pause / :pause N", "pause a backgrounded task (SIGSTOP)"),
            (":resume / :resume N", "resume a paused task (SIGCONT)"),
            (
                ":task-drop / :task-drop N",
                "drop an ended or detached task (:resume takes it back)",
            ),
            (
                ":task-to-pane / :task-to-pane N",
                "promote a backgrounded task to a new pane tab",
            ),
            (
                ":pane-to-task / :pane-to-task N",
                "demote a pane tab (active or numbered) to a background task",
            ),
            (
                ":start-held",
                "start the tabs a restore left unstarted or ended (asks first)",
            ),
            (
                ":pane-info",
                "what the active tab runs: its command, jar and foreground process",
            ),
            (
                "S / C",
                "(in task viewer) pause / continue the underlying task",
            ),
            ("g p", "reopen the most-recently-closed pager buffer"),
            (":bprev / :bnext", "walk pager buffer history back/forward"),
            (
                "[b  ]b",
                "(in pager) walk buffer history back/forward (chord)",
            ),
            (
                "O / Tab / < >",
                "(in pager) the outline beside a markdown file or a diff: show or hide, to it and back, width",
            ),
            (
                "[[ ]] / [c ]c / za",
                "(in a diff) previous / next file, previous / next hunk, fold the file",
            ),
        ],
    },
    Section {
        title: "Claim marks (left of a row)",
        rows: &[
            (
                "[=]",
                "an agent claimed the file, or one in the folder (register_scope)",
            ),
            (
                "[#]",
                "several agents did; click the mark, or look at the status bar or the menu (.), for who",
            ),
            (
                "[ ]",
                "none did; the column stays while the project has an agent's tab",
            ),
        ],
    },
    Section {
        title: "Files not on this Mac",
        rows: &[(
            "[⇣]",
            "after a name: in iCloud only, so opening it downloads it, and :grep passes over it",
        )],
    },
    Section {
        title: "Divider glyphs",
        rows: &[
            ("[N+]", "task #N has new unread output"),
            ("[N●]", "task #N is currently running"),
            ("[N⏸]", "task #N is paused (SIGSTOP)"),
            ("[N✓]", "task #N exited cleanly (status 0)"),
            ("[N✗]", "task #N exited with error / signal"),
            (
                "[N?]",
                "task #N's exit is unknown: its jar lost or never learned it",
            ),
            ("[SCROLL]", "lower pane is in scrollback view (^a v)"),
            ("[ZOOM]", "the active region is zoomed (^a z)"),
        ],
    },
    Section {
        title: "Search",
        rows: &[
            ("/", "incremental search (substring, or glob if * ? [)"),
            ("n", "repeat search forward"),
            ("N", "repeat search backward"),
            ("F", "project-wide fuzzy filename finder (gitignore-aware)"),
            (
                ":grep <pat>",
                "project-wide content search (embedded ripgrep)",
            ),
        ],
    },
    Section {
        title: "Meta",
        rows: &[
            ("?  F1", "this help"),
            (
                "(hold a chord)",
                "which-key popup of a prefix's keys ([layout] chord_hint_delay_ms; 0 disables)",
            ),
            (
                ":agent hud off|compact|full",
                "strip under Codex, Claude Code and Antigravity tabs (full by default; or right-click it)",
            ),
            (
                ":agent hud info|dump",
                "saveable metric sources, freshness and tool tally (or double-click the strip)",
            ),
            ("^L", "redraw, look for new files, git changes"),
            ("^R", "reload config (auto-reloads on save)"),
            (
                "Q  :q  ZZ",
                "quit, ending this spyc's tabs, tasks and running ! command",
            ),
            (
                "^d  Space d  :detach",
                "detach (^d twice): spyc runs on, spyc attach returns (Esc stops its wait)",
            ),
            (
                ":detach project [NAME]",
                "move this project, or the open one named, to a session of its own",
            ),
            (
                ":detach tab [N]",
                "the same for the active tab, or tab N; its project stays",
            ),
            (
                ":attach",
                "list the other running sessions, with their projects",
            ),
            (
                ":attach project NAME",
                "bring session NAME's projects here, ending that session",
            ),
            (
                ":attach tab NAME",
                "bring session NAME's tabs into this project, ending that session",
            ),
            (":upgrade", "move the session to the spyc installed since"),
            (
                "q",
                "doesn't quit: flashes a hint (kept for macro recording)",
            ),
            ("Esc (×2)", "cancel prompt (Esc→Normal→Esc→cancel)"),
        ],
    },
    Section {
        title: "CLI Flags",
        rows: &[
            ("-r --resume", "pick a saved session to restore"),
            (
                "attach [NAME]",
                "attach this terminal to a running session (spyc attach); -d takes it from another",
            ),
            (
                "shutdown [NAME]",
                "end a session that runs in a jar of its own, with its tabs and tasks",
            ),
            (
                "--jars",
                "list your jars: each pane's program and its owner",
            ),
            (
                "--install-agents",
                "wire claude, codex and agy into spyc (--remove-agents undoes it)",
            ),
            ("-d --debug", "write owner-only debug log in the state dir"),
            ("-h --help", "show usage"),
            ("-V --version", "show version"),
            ("spyc --help", "the rest of the flags"),
        ],
    },
];

/// The sections whose rows a binding doesn't touch: another view's own keys,
/// and rows that name no key.
const NOT_THE_LISTS: [&str; 7] = [
    "Key tiers",
    "Inventory view (inside i)",
    "Pane default command (^a c)",
    "Capture mode (! / !!) — substitution & runtime keys",
    "Claim marks (left of a row)",
    "Divider glyphs",
    "CLI Flags",
];

/// Every row's key column with its section's title, for the guard that every
/// default binding is in this overlay (`keymap::resolver::tests::documented`).
#[cfg(test)]
pub fn key_column() -> impl Iterator<Item = (&'static str, &'static str)> {
    SECTIONS
        .iter()
        .flat_map(|s| s.rows.iter().map(|(keys, _)| (s.title, *keys)))
}

/// Every row as one line of text, for the guard that this overlay names every
/// `:` command (`app::command_table::tests`).
#[cfg(test)]
pub fn rows_as_text() -> Vec<String> {
    SECTIONS
        .iter()
        .flat_map(|s| s.rows)
        .map(|(keys, desc)| format!("{keys}  {desc}"))
        .collect()
}

/// Floor for the key column: keeps the description stripe visually
/// consistent even when every visible key is short (default bindings
/// only). Widens automatically when any row — user binding or built-in —
/// needs more room.
const MIN_KEY_W: usize = 24;

/// Build help content formatted to fit within `col_w` per column.
/// Descriptions longer than the available width are wrapped at word
/// boundaries with continuations indented to the description column. The view
/// it was opened from comes first, with the keys that work there (`here`).
pub fn build_lines(
    theme: &Theme,
    user_keymap: &UserKeymap,
    col_w: usize,
    here: Option<(KeyView, Vec<Shown>)>,
) -> Vec<Line<'static>> {
    let mut out: Vec<Line<'static>> = Vec::new();
    let key_style = Style::default().fg(theme.pick).add_modifier(Modifier::BOLD);
    let desc_style = Style::default().fg(theme.status_path);
    let section_style = Style::default()
        .fg(theme.status_user)
        .add_modifier(Modifier::BOLD);

    let user_bindings: Vec<_> = user_keymap.iter().collect();
    let key_w = max_key_width(&user_bindings);

    if let Some((view, keys)) = here {
        let title = format!("Keys here: {}", view.describe());
        out.push(Line::from(Span::styled(title, section_style)));
        for (key, row) in keys {
            let desc = row.does.describe();
            emit_row(&mut out, &key, desc, col_w, key_w, key_style, desc_style);
        }
    }

    for section in SECTIONS {
        if !out.is_empty() {
            out.push(Line::from(""));
        }
        out.push(Line::from(Span::styled(section.title, section_style)));
        for (keys, desc) in section.rows {
            // A row that starts so is another view's.
            let desc = if NOT_THE_LISTS.contains(&section.title) || desc.starts_with("(in ") {
                (*desc).to_string()
            } else {
                format!("{desc}{}", taken_note(keys, user_keymap))
            };
            emit_row(&mut out, keys, &desc, col_w, key_w, key_style, desc_style);
        }
    }

    if !user_bindings.is_empty() {
        out.push(Line::from(""));
        out.push(Line::from(Span::styled(
            "Custom (.spycrc.toml)",
            section_style,
        )));
        for binding in &user_bindings {
            let chord = binding.chord.display();
            let action = binding.action.describe();
            emit_row(
                &mut out, &chord, &action, col_w, key_w, key_style, desc_style,
            );
        }
    }

    out
}

/// What a row for `keys` adds when a binding of the user's took one of them,
/// or the first key of a chord: which, so the row isn't read as still true.
fn taken_note(keys: &str, user: &UserKeymap) -> String {
    let (mut rebound, mut unbound) = (Vec::new(), Vec::new());
    // Alternatives are two spaces apart, some with a slash between, which is
    // the search key where it stands alone.
    let alternatives: Vec<&str> = keys.split("  ").collect();
    for one in &alternatives {
        if *one == "/" && alternatives.len() > 1 {
            continue;
        }
        let Some((written, press)) = first_key(one) else {
            continue;
        };
        let Some(bound) = user.find(&press) else {
            continue;
        };
        let default = Resolver::new().feed(press, &UserKeymap::default());
        match bound {
            BoundAction::Plain(a) if default == ResolverOutcome::Action(a.clone()) => {}
            BoundAction::Plain(Action::Noop) => unbound.push(written),
            _ => rebound.push(written),
        }
    }
    // One chord key can begin several of them.
    unbound.dedup();
    rebound.dedup();
    let note = |verb: &str, keys: &[&str]| {
        if keys.is_empty() {
            String::new()
        } else {
            format!(" (you {verb} {})", keys.join(", "))
        }
    };
    note("rebound", &rebound) + &note("unbound", &unbound)
}

/// Widest key string across all built-in rows plus the user's custom
/// bindings, clamped to `MIN_KEY_W` as a floor.
fn max_key_width(user_bindings: &[&crate::keymap::user::UserBinding]) -> usize {
    let builtin = SECTIONS
        .iter()
        .flat_map(|s| s.rows.iter())
        .map(|(k, _)| super::display_width(k));
    let user = user_bindings
        .iter()
        .map(|b| super::display_width(&b.chord.display()));
    builtin.chain(user).max().unwrap_or(0).max(MIN_KEY_W)
}

/// Push a help row (key + description) into `out`. Wraps the description
/// onto continuation lines when it would overflow `col_w`; continuations
/// indent to the description column so the table stays readable.
fn emit_row(
    out: &mut Vec<Line<'static>>,
    keys: &str,
    desc: &str,
    col_w: usize,
    key_w: usize,
    key_style: Style,
    desc_style: Style,
) {
    let prefix_w = 2 + key_w + 2;
    let desc_w = col_w.saturating_sub(prefix_w).max(10);
    let chunks = wrap_description(desc, desc_w);
    let mut iter = chunks.into_iter();
    let first = iter.next().unwrap_or_default();
    out.push(Line::from(vec![
        Span::raw("  "),
        Span::styled(display_pad_right(keys, key_w), key_style),
        Span::raw("  "),
        Span::styled(first, desc_style),
    ]));
    for cont in iter {
        out.push(Line::from(vec![
            Span::raw(" ".repeat(prefix_w)),
            Span::styled(cont, desc_style),
        ]));
    }
}

/// Split `text` into chunks no wider than `max`. Breaks at word boundaries
/// when possible; a single word longer than `max` is hard-split. A thin
/// adapter over the shared [`crate::ui::wrap::word_wrap_ranges`] — same greedy
/// word-wrap the markdown renderer uses — materializing each byte range as an
/// owned `String` for the help table's description column.
fn wrap_description(text: &str, max: usize) -> Vec<String> {
    crate::ui::wrap::word_wrap_ranges(text, max)
        .into_iter()
        .map(|(s, e)| text[s..e].to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The description `?` gives the row for `keys` in the section titled
    /// `title`, with `keymap` in force.
    fn described(keymap: &[&str], title: &str, keys: &str) -> String {
        let bindings = keymap
            .iter()
            .map(|line| crate::config::dsl::parse(line).unwrap().unwrap())
            .collect();
        let keymap = UserKeymap::from_bindings(bindings);
        let lines: Vec<String> = build_lines(&Theme::default(), &keymap, 400, None)
            .iter()
            .map(ToString::to_string)
            .collect();
        let section = lines.iter().position(|l| l == title).expect("the section");
        lines[section..]
            .iter()
            .find_map(|l| l.strip_prefix(&format!("  {keys}  ")))
            .unwrap_or_else(|| panic!("{keys} is in {title}"))
            .trim()
            .to_string()
    }

    /// #909: a row whose key a binding of the user's took says so, and only
    /// that one: not a key of another view, nor one bound to what it did.
    #[test]
    fn a_row_whose_key_the_user_rebound_says_so() {
        let (files, git) = ("Directories & files", "Git");
        let plain = described(&[], files, "e  v");
        assert!(!plain.contains("bound"), "{plain:?}");

        let rebound = described(&["map e git_blame"], files, "e  v");
        assert_eq!(rebound, format!("{plain} (you rebound e)"));

        let diff = described(&[], git, "g d");
        let unbound = described(&["unmap g"], git, "g d");
        assert_eq!(unbound, format!("{diff} (you unbound g)"));

        let same = described(&["map v enter_or_edit"], files, "e  v");
        assert_eq!(same, plain, "v does what it did");

        let inventory = "Inventory view (inside i)";
        let taken = described(&["map <Space> down"], inventory, "t  Space");
        assert_eq!(taken, described(&[], inventory, "t  Space"));
        let leader = "Global menu (leader: Space, or ^a Space from the pane)";
        let taken = described(&["map <Space> down"], leader, "Space s");
        assert_eq!(taken, "session info (you rebound Space)");
    }

    /// The marks a tab shows beside its name: a failed or ended program has its own.
    #[test]
    fn the_dots_row_names_the_marks_of_an_ended_program() {
        let split = "Split pane (^a prefix, ^w also works)";
        let said = described(&[], split, "●  ■  ○  ·");
        for mark in ["✕ failed or ended", "? an end spyc didn't see"] {
            assert!(said.contains(mark), "no {mark:?}: {said}");
        }
    }

    #[test]
    fn short_description_not_wrapped() {
        assert_eq!(wrap_description("short", 40), vec!["short".to_string()]);
    }

    #[test]
    fn wraps_at_word_boundary() {
        let out = wrap_description("one two three four five six seven", 10);
        assert!(out.iter().all(|c| c.len() <= 10), "got {out:?}");
        assert_eq!(out.join(" "), "one two three four five six seven");
    }

    #[test]
    fn hard_splits_long_word() {
        let out = wrap_description("supercalifragilistic", 6);
        assert!(out.iter().all(|c| c.len() <= 6));
        assert_eq!(out.join(""), "supercalifragilistic");
    }

    #[test]
    fn preserves_single_word_exactly_fits() {
        let out = wrap_description("abcdef", 6);
        assert_eq!(out, vec!["abcdef".to_string()]);
    }
}
