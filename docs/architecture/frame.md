# Architecture: Frame

Part of [ARCHITECTURE.md](../../ARCHITECTURE.md): the file view, the pager and git.

## Files handed to an external viewer live in a private scratch dir

<!-- SPYC-TRAP: viewer-temp-symlink -->
`image_ops::viewer_scratch_path` is the only way spyc builds a path for a
file it hands to the OS image viewer (`o` on a diagram or an agent image).
It creates ONE per-process directory via `tempfile` — random name, `O_EXCL`,
mode 0700 — and returns paths inside it. Never join `env::temp_dir()`
directly and never use a predictable file name there.

`fs::write` follows symlinks. Both call sites previously wrote to a fully
predictable path (`spyc-agent-image-1.png`, `spyc-mermaid-<hash-of-source>.png`)
directly under `env::temp_dir()`. On macOS `$TMPDIR` is per-user and mode 700,
so nothing could be planted; on Linux it is the shared world-writable `/tmp`,
where any local user can pre-create that exact name as a symlink to a file of
the user's and turn the keypress into an arbitrary-file overwrite. The sticky
bit does not help — it prevents deleting or renaming *other people's* files,
not creating a name that does not exist yet. The 0700 directory also stops the
images (often screenshots) being world-readable while they sit there.

The directory deliberately outlives the process: the external viewer opens the
file after spyc has moved on. That is what lets the file *name* stay stable per
content, so re-opening the same diagram reuses its file rather than littering.

## Watcher event filtering (read-only access events)

<!-- SPYC-TRAP: fs-watch-readonly-access -->
The watch worker's notify callback drops read-only access events —
`Access(Open(_))`, `Access(Read)`, `Access(Close(Read))` — before they
reach the loop (`app/watch.rs`, `is_readonly_access`), and asks notify for
none of them (`listening_for`). Load-bearing on
Linux: notify's own inotify mask includes `IN_OPEN`, so
every file *open* fires an event. spyc's own git-status + gitignore-excludes
machinery opens every `.gitignore` in the tree to build the ignore stack;
under the recursive listing watch those opens fire `Access(Open)` events,
which drive a refresh that opens them again — a self-sustaining storm
(~21 k events/s in a small repo, enough to starve the input path). macOS
FSEvents never reports opens, so it's invisible in local dev — the reason
this went unnoticed until a WSL user hit it. `Access(Close(Write))` (a real
write completion) and every Create / Modify / Remove event still pass
through. Removing the filter silently reintroduces the storm on Linux/WSL.

The callback drops a write to this spyc's own debug log too
(`is_of_the_own_log`). With `--debug` spyc logs each event it hears, and the
state directory can be below a folder it watches: each line would then be the
event that writes the next one. The log is known by its device and inode, as a
copy of it has the same name and is a file like any other. So is another spyc's
log: two spycs that log and watch each other's folder do wake each other.

inotify's queue holds 16,384 events and drops what comes past them, saying only
that it did. spyc then reads both columns again and counts the trees it watches
whole again. Opens can fill that queue as the trees are counted or walked for
git, and each answer could then ask for the next, so they are never asked for.

## Repaint strategy: event-driven, dirty-frame

- Pages are counted from the top (#679): the first starts at row 0
  and each starts where the one before it ends. A page holds as many
  columns as fit and a column is as wide as its longest name, so pages
  differ in length, and `ui::list_view::Pages` finds their starts by
  walking from the top, once per listing and list size and only as far
  as asked. A row's page therefore never depends on how the cursor got
  there, and PageDown / PageUp step through the same pages. Snapping
  `view_top` to a multiple of the current page's length instead
  alternated between two starts whenever neighbouring pages differed,
  and could settle on one that didn't hold the cursor.

## Mermaid / image rendering

The pager renders ` ```mermaid ` blocks as real images, all pure-Rust
(no Node/Chromium/C deps): `mermaid-rs-renderer` (mermaid → SVG) →
`resvg` (SVG → raster) → `ratatui-image` (terminal graphics:
Kitty/iTerm2/Sixel/halfblocks). The render is far too heavy for the
loop (parse → layout → SVG → raster → font load), so it runs on a
detached worker like the graveyard ops (`src/app/mermaid_ops.rs`):
`Effect::RenderMermaid` → worker → `runtime.image_results` →
`Message::Wake(Wake::Image)` → `apply_image_outcomes` (pre-recv drain)
installs a `ViewState.image_view: Option<ImageView>` overlay or opens
the PNG in the OS viewer. Two modes: `Open` (`o`, temp PNG +
`open::that_detached` — any local terminal) and `View` (`i`, a
terminal-sized `Protocol` for a full-screen in-spyc overlay — graphics
terminals only; the `Picker` is detected at startup and on attach; `None`
disables the in-terminal path). The overlay is modal with its own
verbs (save / copy-image / copy-source / light-dark / base64); image
copy uses `arboard` (spyc's text clipboard stays shell-based).

Graphics gotchas, each of which cost real debugging time:

<!-- SPYC-TRAP: iterm-osc1337 -->
- **iTerm2 (3.5+) answers the Kitty graphics probe**, so
  the image probe detects it as Kitty — but only iTerm2's
  *native* OSC 1337 actually paints. `terminal::ask` forces the
  Iterm2 protocol when `TERM_PROGRAM`/`LC_TERMINAL` says iTerm, whether or
  not the terminal answered in time. Detect
  at startup, before the input reader spawns, and on attach with it parked
  (the cursor-read SSH rule).
- **DEC 2026 synchronized update swallows inline-image escapes** —
  iTerm2 drops OSC 1337 emitted inside `\x1b[?2026h…l`. The per-frame
  sync wrap (above) is therefore skipped while `image_view.is_some()`, and
  for the one frame that sends a pasted image's preview.
- **Kitty's protocol keeps an image by its id**, so a preview's data goes once
  and its placeholder cells as often as they change. The protocol has `ESC[2J`
  clear all images, but Kitty and Ghostty leave one that is placed for
  placeholder cells (`U=1`), in every release looked at (Kitty 0.28 to 0.42,
  Ghostty 1.0 to 1.3). Any other terminal, and tmux, which may be shown in
  another one without a word to spyc, is sent the data again after each clear;
  `^L` has it sent again to all of them, and so has a full-screen image, which
  is never deleted and may push the preview's out of a full store (320 MB in both).
  `terminal::held_images` lists what the
  terminal has, and whatever gives the terminal away deletes it first.
- **iTerm2 and Sixel have no such ids.** Their image is in its first cell, and
  goes again whenever that cell does: after a clear, and when the box moves.
- **`ratatui-image` renders nothing if the protocol is larger than the
  draw area** (silent), and **`Resize::Fit` only downscales** — so the
  vector SVG is rasterized at the terminal's pixel size and centred,
  rather than fitting a small natural raster into a large area.
- **Footer-only overlay verbs must not `needs_full_repaint`** — a full
  repaint clears the screen and re-blits the image (a visible flash);
  the input-arm diff draw updates just the footer cells and leaves the
  image untouched. Only verbs that change/remove the image repaint.

## Vertical (left/right) split

`^s |` (aliased `^a |`) opens a second column on the right hosting a
**live-reloading preview** of the cursor file, and closes it again; `^s f` flips
its height. Splitting the two keys apart is deliberate: height is a layout
preference (`[layout] vsplit_mode`, full-height by default), not a step on the
way to closing, so repeating the open key is a plain show/hide. The split's
*shape* is pure Model
(`AppState.vsplit: Option<VSplit { width_pct, mode: TopOnly | FullHeight,
focus: Side }>`); the preview's *content* is a `ViewState.right_pager:
Option<PagerView>` slot (`Mount::RightPane`), parallel to the top/scrollback
pagers; the reload's *worker* lives in `Runtime`. The three-disjoint-state
split holds — nothing about the split leaks an OS handle into the Model.

**Geometry is a pure post-pass.** `compute_layout` builds the single-column
frame unchanged; when a split is open, `carve_vsplit` (unit-tested, no TUI)
splits it into `left | vdivider | right`. *TopOnly* carves only the file-list
region (the PTY pane stays full-width below both columns); *FullHeight* runs the
divider the whole height and clamps the left chrome — including the pane — to the
left width, so the pane sits under the left column only. Both modes narrow
`top_unit` to the left column, which scopes the `V`/`;cmd` editor overlay to its
column for free. Zoom takes precedence: the carve is skipped while
`pane.zoom != None`. `vsplit_column_widths` (clamped to `[20,80]`, floored at a
20-col minimum, `None` when too narrow) is the single source of truth for both
the carve geometry and the markdown wrap width, so they can't drift.

<!-- SPYC-TRAP: pane-size-once -->
**A pane's size is worked out once, and its program told it once.** `fit_tabs`
(`app/pane_resize.rs`) tells the tabs' programs each new size, from the layout the
frame is drawn by (`split_layout`): zoom, then the split, then the agent's strip.
It covers every tab, in view or not, so one that comes into view is told nothing,
and a new, restarted or restored tab starts at the same size (`tab_start_size`),
its split restored before it. A program that already runs as it becomes a tab is
told that size there: one taken back from its jar (`pane/jar/take.rs`), one whose
pane changed while it started (`app/pane_starts.rs`), a task moved to a pane
(`app/tasks.rs`). A restored shell may be running an agent, which its record
doesn't say: one whose jar has the size an agent's strip leaves keeps it until a
look says what runs there (`TabInfo::size_kept`), or that agent would be told the
shell's size and its own again. Window resizes used to give a pane the window's full width and
the next frame the split's. Lines drawn for the first size wrapped on the second
until the program next looked at its size. Given its old size again after a wider
one, a program that prints full rows, leans on the wrap and draws only at a new
size saw no change, and stayed wrong. A curses program given the same came out
right.
`Pane::resize` holds the screen from before the program is told until the screen
has the size, so nothing drawn for a size is read onto another.

**A smaller size is held for a moment first** (`Pane::fit`, `pane/fit.rs`). As a pane
shrinks the engine drops the cells that no longer fit, and growing doesn't bring them
back. A program draws them again if it finds another size, but one whose pane is back at
its size by the time it looks finds none, and its rows stay empty (#2644). So a smaller
size is told once the pane has kept it for 40 ms, or 120 ms after the first of a run of
changes (`settle_pane_sizes`, `Deadline::PaneSize`). One undone sooner is told to nobody,
and the program draws nothing. Meanwhile the pane shows the rows that size will leave it
(`rows_above`), so a prompt on the last row stays, and a mouse event over the pane tells
the size at once, as it is at a cell of that. A tab taken back meanwhile starts at it.
A larger size loses nothing and is told at once.

**Focus is two axes, no `Focus` explosion.** `Focus::FileList` still means "the
commander region owns input"; the left/right axis rides `VSplit.focus: Side`.
`route_input` gains one bit — `right_column_focused` — that sends non-meta keys
to `right_pager` while meta chords (`^a …`) still escape to the resolver. The two
columns are addressed `a` (left) / `b` (right): **letters for file panes, numbers
for PTY tabs.**

**Live reload is off-thread** (`app/preview_ops.rs`), the graveyard/mermaid
pattern. The fs-event ingest matches the previewed file (`config::is_preview_path`,
exempt from the gitignore drop) and `kick_preview_reload` spawns a detached worker
that re-runs the pure `pager_handler::build_pager_view` (markdown render + syntect
— far too heavy for the loop) → `runtime.preview_results` → `Message::Wake(Wake::PreviewReload)`
→ `apply_preview_reloads` (pre-recv drain) installs the rebuilt view, preserving
scroll. The watch worker (`watch.rs`) adds the preview's *parent* dir
non-recursively — a file-level watch follows the old inode through an editor's
atomic rename and goes deaf — skipped when that parent already lies under the
recursive listing watch. A terminal resize re-kicks to re-wrap at the new width;
an in-flight guard plus a `preview_dirty` flag collapse a save/resize burst to a
single trailing re-render. A deleted preview file flashes in the footer and keeps
the last-good render.

**What was closed last on the right waits for `^s r`** in `ProjectView.closed_right`, a preview
or a second list, one slot a project, with the split's shape (`app/vsplit.rs`). A list is kept as
its folder and what it showed there, and opens as a session's column does
(`app/navigate/second.rs`), its picks by file, not by name (`Entry::is_still`). The user's list
that an agent's takes the place of waits there too (`WhoseB`). A closed preview isn't the `displaced_preview` that an agent's
second commander covers, which comes back by itself. Its text, if over 16 MB, is let go of as
the pager's history lets go of one, and read again by the same worker
(`pager_handler/closed.rs`). Any other shows at once, and a worker reads the file again
only if its size or time has changed. The slot isn't in the saved session.

Stage 1 shipped the preview-on-the-right; Stage 2 — a second *full
file-commander* on the right — has since landed: a second cwd + per-column git
(each `Commander` owns its `GitState`/`GitCache`), per-column tools
(grep/find/MCP-search/harpoon follow the focused column's worktree via
`tool_root`/`harpoon_root`), focus-aware MCP context, and **dual fs-watch** —
the watch worker (`watch.rs`) re-points a second recursive-tree + non-recursive
gitdir watch onto column `b`, and the fs-event predicates (`config::
listings_of` / `is_gitdir_status_path`) accept either column. A change flags
the column it was heard in (`Commander::heard`), and the debounced refresh reads
the focused column's folder and that of any other column flagged. Session restore reopens both
columns: the saved split persists `b`'s cwd (`SavedVsplit::right_cwd`) and `-r`
reopens the second commander there.

An inotify watch is of a folder, not of its path, so on Linux a listed folder that
is removed and made again would go unheard (#2646). The worker also watches the
nearest folder above each listing (`watch/above.rs`), alone, and looks once when the
listing or a folder on the way to it comes or goes. While the listing isn't there it
watches the folder above that one too, as a folder tells nobody of its own end while a
program stands beneath it. What else happens in them is dropped in the watcher's
callback, so an idle spyc is not woken.

## Git: 100% in-process gix

Production git is entirely in-process via `gix` (gitoxide) — status,
diff/show/blame models, worktrees, discovery. **No `git` subprocess
in production code**, and that's enforced: the
`no_subprocess_git_in_production` guard test in `src/git/mod.rs`
asserts zero `git`-binary spawns outside test fixtures. `src/git/` is
the single boundary owning every git operation (pure infra: paths in,
owned `Send` data out — no `App`, no ratatui); heavier model builds
run off-thread via the `pager_stream` seam.

**Hot-path rule:** the 1 Hz git mtime poll reads the cached
`current_gitdir` — no gix repo open on the poll. gix opens only on
chdir into a new repo and on HEAD change.

**The poll never looks at a repository on the loop.** Even a `stat` waits on a disk
that has stopped answering, and the panes, `Esc` and a quit with it. The poll, a
change heard under the gitdir, a project switch and a new column ask for a look
(`state/git_look.rs`): the lock, the key below and the branch, read on a thread
of its own (`app/git_look.rs`). A repository has one look out at a time, so a
lost disk holds one thread; what happens meanwhile asks for one more after it. A
look that finds what the columns show says nothing, so an idle spyc wakes once a
second in a repository, to ask. One that began before the column last heard from
the disk is dropped. `^L` and a listing read again put their walk off while a
look is out, as a walk there would hold the one git worker for every repository.
A landed walk and a listing read again show the branch the column holds and read
nothing. A look that no thread can be had for is left to the next poll.

A project, the worktree prompts, `:why-git` and the `pane` part of
`get_spyc_context` read their repository on a worker too.

> Before reworking this refresh/cache machinery, read
> `docs/archive/VSCODE_GIT_STUDY.md` — a comparative study of VSCode's git
> extension (no freshness cache, purely event-driven, re-walk-and-replace
> + a changed-file cap). It's left as a *consideration* that strengthens
> the deferred git-status-owner-thread consolidation, not a committed
> plan.

## A diff follows no link of the working tree

<!-- SPYC-TRAP: worktree-diff-follows-no-link -->
A link in the working tree is compared as git keeps it: its target's name. gix
reads a working-tree side by the entry kind it is told, and opens the path of a
plain blob, link or not. So the kind comes from the file itself
(`blob::worktree_kind`), and a path beyond a linked directory is one the working
tree lacks (`blob::beyond_a_link`). Told wrongly, a diff shows a file from outside
the repository as a change in it, and an agent on another host that may read the
repository alone would read that file.

## Git marker poll: one key function

<!-- SPYC-TRAP: git-poll-key-single-source -->
`git::status::poll_key` is the *only* place the 1 Hz marker poll's
freshness key is computed — `index`'s mtime plus the latest of
`head_ref_mtime` (the HEAD file **and** the resolved branch ref, since a
commit moves only the ref) and the shared `config` (which decides what
`status` reports — `core.bare = true` makes a dirty tree read clean —
while moving neither).

Both ends of the cache must use it: `AppState::take_look` compares the
live key against `git_poll_cache`, and the status walk that fills the
cache (`repo_status_stable`, off-thread) stamps its result with the key
it measured *before* walking. Two key functions that differ by any input
never compare equal, so the poll's short-circuit never fires and spyc
dispatches a full repo status walk **every second, forever** — silent
except for the CPU, since the markers it produces are correct.

That is not hypothetical: the config fold once lived only on the poll
side, so any repo whose `.git/config` was newer than its branch ref
(one `.git/config` write — spyc's own merge-driver install among them —
poisons every worktree sharing it) re-walked at 1 Hz for the life of the
session. A `:why-git` dump showed it as `generation: 3879` on the
affected column against `7` on a healthy one.

`:why-git`'s `on-disk` line calls the same fn, so the dump can't drift
from the mechanism it exists to explain.

The exclude files outside the worktree (`info/exclude` and the user's own)
decide what `status` reports too, and are not in the key: `core.excludesFile`
names any path, and one on a mount that doesn't answer would hold up the
thread that reads the key, keys and a quit with it (#2558). Nor is the user's
own configuration, which may come to name another such file. Each walk notes
the times of them all (`git::excludes::Stamp`), and a look that finds the key as it
was has the git worker look at them again. The worker walks if one changed and
otherwise answers nothing, so an idle spyc is not woken. A column has one
look out at a time, so one that never comes back is followed by no other.

The filter that drops the watcher's events under gitignored subtrees reads the
same files, so it runs on a worker too (`sources/ignored.rs`, #2614): on the
first thread, a file made in the listing was enough to freeze spyc while the
mount was gone. The loop takes at once every path kept whatever the files say,
at a listing's level or outside its tree, and the worker judges the rest, one
batch at a time. A build writes thousands of files while one is judged, so what
waits is a set of paths, and past a bound the folders they are in, which are
judged as the paths would be. Nothing is taken unjudged: that let a build's
events through, and each few thousand of them cost a walk. A kept folder counts
as changed, a refresh too many at worst.

A first thread that isn't held up by the judging takes each event as it comes,
a pass of the loop for each, and has the next batch judged the moment the last
is done: more CPU under a build than judging on the first thread cost. So the
watcher's events gather for 20 ms between one burst and the next (`watch.rs`,
`gather`), and batches start 100 ms apart. The first event after a quiet moment
waits for neither. A save is several events, and those after its first can wait
for both, about 0.12 s.

## Mouse routing

`src/app/mouse/`. The layer is split pure/impure on the `route.rs` / `focus.rs`
template, which is what makes the interesting half testable without a terminal.

**`mouse/route.rs` — the pure half.** A `Copy` `MouseSnapshot` plus a pure
`route_mouse` → `MouseSink`, and `region_at` hit-testing the pointer against
`compute_layout`'s `FrameLayout`. It resolves against **the pointer, never
keyboard focus** — that single choice is what makes the wheel scroll the thing
you are looking at rather than the thing that happens to be focused.

**`selection.rs` — four drag-select clusters** (pager text, chrome, pane text,
list rows), each a `begin` + `extend` + `finish` triple. The press *claims* the
drag; an unclaimed press leaves child-forwarding untouched, which is why an
ordinary drag inside a mouse-aware child still reaches the child. Ctrl+left press
claims the pane for spyc even when the child requested mouse reporting, and so
does a plain press over an agent whose profile leaves its drags to spyc
(`spyc_selects_drags`, #1098); that press is kept, and a release where it began
forwards press and release to the child as the click it was.
[Selection caveats](../config/mouse.md#selecting-text) define Ctrl+click behaviour.

Pane selection owns a bounded `pane::snapshot::ScreenSnapshot` captured under the
parser lock at press. The draw and clipboard extraction use that same immutable
grid throughout the gesture; the parser worker keeps consuming live output. The
host terminal cursor is suppressed during the drag; the widget's main-screen block
comes from the held grid. Render reuses its pane rect to validate the snapshot and
only compares copied bytes with the live grid after release.
Release resumes the live grid and copies from the held grid. A released highlight
is compared with the live text under the draw's parser lock, so output racing
release cannot put it over different text. The snapshot preserves the engine's
soft-wrap boundaries, Unicode cells and empty-cell copy policy. Capture is capped
at 262,144 cells and 16 MiB of text. Keys, paste, wheel and other button gestures
retire the held selection; frame preparation also retires it when its tab id or
the terminal's size changes or mouse capture is disabled. Within one terminal
size the pane's geometry can't change under a live drag: `frame_layout` returns
the layout captured at the press (`held_drag_layout`) until the release, so a HUD
strip, a flash or a tab bar waits and the pty isn't resized mid-selection. A drag
with no mouse event for `HELD_DRAG_LIMIT` (30 s) is dropped by
`settle_held_drag`, since a release lost to a focus change never arrives.

**`held_label.rs` — a label held to be dragged (#2871).** A project's or a tab's
label is drawn as held from `HELD_LABEL_DELAY` (0.2 s) after its press, or from
the drag's start. Whether it is shown is a flag on the `ProjectDrag` or `TabDrag`
itself, so it goes with the drag whatever ends it, and the renderer reads it as
data (`held_project`, `held_tab`). One deadline, `Deadline::HeldLabel`, armed only
while a label is held, wakes the loop for the delay and then for
`HELD_DRAG_LIMIT` after the drag's last mouse event, when `settle_held_label`
drops it as `settle_held_drag` drops a pane drag. The frame either asks for has
the draw reason `HELD_LABEL`.

**`scroll.rs` — wheel for children that ignore mouse reports.** A tick becomes
the agent's own verified scroll keybinding, and a sustained streak escalates to
page keys. The agent is the rate limiter, not spyc. Also drives codex's `^T`
overlay.

**`forward.rs`** forwards to a mouse-aware child, pairing press and release to
the *same* child, and owns `mouse_report`'s translation into the pane's
coordinate space.

**`tab_hit.rs`** is the divider tab bar's geometry. `tab_widths` is the **single
source of truth** for per-tab widths, consumed by both `render/chrome.rs` and
the hit-test. Derive them in two places and a click lands on the neighbouring
tab — but only after whichever tab drifted, so it reads as "clicks are off by
one sometimes" rather than as a width bug.

**`ui::status_segments`** is the status bar's. The pass that lays the bar out
(`StatusBar::build`) marks each segment's columns, and within the `projects`
segment each label's and the collapsed count's; the renderer records them with
the drawn row (`view.status_row`, beside `chrome_rows`), and the hit-test reads
that record. Recorded rather than recomputed because the bar's inputs (the
agent's status, the stderr count, the menu lesson) would each have to be
gathered a second time and kept in step. A label is found by its index in
switcher order, never by its text: two projects can share a name.

**`mod.rs`** holds the selection/streak data types and `handle_mouse`, the one
dispatch entry. Every button rides the same pure fn via a `Gesture`:

- **left** — focus the region, clicking *through* to a mouse-aware child. Reuses
  `set_pane_focus` / `vsplit_focus`, so zoom-refusal and split-column restore
  come free rather than being reimplemented for the mouse.
- **middle** — `Effect::PasteFromClipboard`. The read runs on a worker because
  `xclip -o` blocks until the selection owner transfers, and a wedged one on the
  loop thread is a total freeze. `apply_clipboard_pastes` then routes it through
  `handle_paste`, so bracketed-paste gating is inherited and focus is read at
  *landing* time, not at click time.
- **right** — the menu of the object under the pointer (`menus.rs`); where there
  is none, the leader's which-key popup, without the keyboard path's debounce.

Middle and right are never forwarded to a child.
