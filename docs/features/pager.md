# The pager and git views

Part of spyc's [feature reference](../../FEATURES.md). The built-in pager, its buffer history, and the git views that open in it.

## In-app pager

A built-in pager for viewing files and command output without leaving
spyc.

- **Syntax highlighting** — source files are highlighted with
  language-aware colouring (hundreds of languages supported), up to 5 MB. A
  line of more than 8 KB, as a minified file has, stays plain
- **Large files open at once** — the first screen shows while the rest is
  read behind it, and the title counts the lines `so far`. What takes the
  whole file says so and goes on by itself where it can: `G` goes to the
  end so far and then to the end, in a selection too, `:N` goes to its line
  once that is in, a search says `no matches so far` and goes to its first hit
  as it comes, and `y`, `Y` and a drag to the last line say that they wait and
  copy once the rest is in. What you do next in that file changes nothing of
  the copy; leave the file and the pager or the status bar says `nothing was
  copied`. Moving on ends a
  wait of `G`, `:N` or a search; a selection begun after `:N` waits with it and
  starts on that line, and `Esc` drops the selection. Colours, rendered Markdown and laid-out
  JSON follow. A file is shown up to 64 MB or a million lines; past that its
  title says `truncated`, its last line where, and `p` has all of it. One that
  is cut or written over while spyc reads it can show some of its old lines and
  some of its new ones: the title then says `changed as it was read`, and
  opening the file again reads it anew
- **A line taller than the screen** — a minified file's only one, say — is
  read like any other text: `j`, `k`, the page keys, `G` and the wheel go
  through it, and a search goes to each match in it, and to one in a line
  below it
- ANSI colour preservation — captured command output looks exactly right
- **Streaming output** — `!` commands show output live with an
  hourglass timer, stderr merged so build progress appears in real-time
- **/ search** forward / **? search** backward within pager content,
  each landing on the nearest match from the current scroll; **n / N**
  repeat in / against the search direction (vim/less semantics)
- **:N** jump to line N
- **l** toggle line numbers (on by default)
- **w** toggle whitespace markers (·, ^M, $) — including a `→` marker
  on each tab, which moves nothing.
- **Tabs** are drawn as spaces and copied as tabs, so a recipe out of a
  Makefile pastes as one: with `y`, a selection or a drag. A selection that
  starts or ends inside a tab's columns takes the whole tab. A file's tab goes
  to the next stop of 8 columns and one in a `:grep` hit to the next of 4;
  elsewhere, as in a diff, each takes `[pager] tab_width` columns (default 4).
  Two views have no tabs to copy: a rendered Markdown page (`m` shows the
  source) and a pane's captured scrollback, where the terminal has already
  made them spaces.
- **Hidden characters are marked**, in files, command output and diffs:
  one that turns the text round it about (`<U+202E>`), a zero-width one
  (`<U+200B>`), a stray control character (`^[`) and a carriage return
  inside a line (`^M`) are drawn as their names, in reverse, so code can't
  read as something it isn't. A yank, a save and a search see the
  characters themselves. A family emoji, a flag and a Persian or Hindi word
  keep the joiners they are drawn with. The carriage return of a Windows line
  break shows only with `w`, in a file whose syntax is coloured, or in a
  side-by-side diff where one side has it and the other doesn't. The file's
  name in the title is marked the same way, and so is a message or a search
  under the text
- **W** toggle line wrap (default on for content; off for picker UIs)
- **m** toggle rendered ↔ source for Markdown, and laid out ↔ as written
  for a `.json` file
- **f** toggle full-width mode vs. centred overlay
- **v** open pager content in `$EDITOR`
- **p** open the file in `$PAGER`
- **s** save pager content to a file
- **y** yank pager content to the system clipboard (always operates
  on the *source* — yanking a rendered Markdown view gives you back
  the markdown text, not the styled rendering); **Y** yanks the view
  as shown
- **V** vi-style **visual line mode** to yank a line range, with a
  double-tap to arm. The first `V` drops a line cursor at the top
  visible line (the whole candidate row highlights); move it with
  `j` / `k` (or `h` `l`, `w` / `b`, `0` / `$`, `g` / `G`) to the *exact* line the
  selection should start on, then a second `V` anchors the selection
  there. From the armed selection `j` / `k` / `^d` / `^u` / `^f` /
  `^b` / `g` / `G` / `Home` / `End` extend it (auto-scrolling), the
  status footer shows `L{lo}-L{hi}` and the line count, `y` yanks the
  inclusive range to the clipboard and exits, `Esc` / `V` cancel.
- **^v** **visual block (columnar) mode** — vi's rectangle. The first
  `^v` places a cursor; move it to a corner and press `^v` again to
  start the block (or `V` to select lines), or `Esc` to cancel.
  `j` / `k` extend rows, `h` / `l` extend columns; `y` yanks the
  rectangle (each row gives the characters in the column range, a
  shorter row fewer of them). `^v`
  toggles back off; `V` while in block drops down to line mode
  (vim parity). Footer reads
  `-- VISUAL BLOCK --  L{lo}-L{hi} C{lo}-C{hi}  ({rows}×{cols})`
- A binary file opens as a hex dump, and so does UTF-16 text
- A text file that **isn't all UTF-8** (an old Latin-1 or Windows-1252 file, a
  log with a bad byte) opens with `�` where those bytes are and `not UTF-8` in
  its title. `v` and `p` open the file itself, so its bytes stay as they are; a
  yank copies the `�` and says so. In a narrow window a long file name is
  shortened to leave room for both notes.
- **H** / **F1** the pager's own help
- **Markdown viewer** — `.md`/`.markdown` files open in rendered
  mode by default: headings styled, lists with bullets, fenced
  code blocks highlighted by language, blockquotes with a
  left rule, links shown with the destination URL, inline
  bold/italic/strikethrough preserved. Press `m` to toggle to the
  raw source view (itself highlighted as markdown); press `m`
  again to flip back. Yank
  and save always emit the source.
  Also rendered: **GFM alerts** (`> [!NOTE]`, `[!TIP]`, `[!IMPORTANT]`,
  `[!WARNING]`, `[!CAUTION]`) as coloured labels; **YAML front matter** as its
  own dim block, line for line, so a `SKILL.md` or agent memory file reads
  correctly; **table alignment** from the delimiter row (`|--:|:--|`); and
  ` ```mermaid ` blocks as diagrams (`o` / `i`). Code fences resolve the
  language by name or extension, so ` ```rust ` and ` ```rs ` highlight alike,
  and an attribute suffix (` ```rust,ignore `) doesn't defeat it.
- **Markdown outline folding** — in a rendered view, `za` folds or unfolds the
  section you're reading, `zM` collapses everything and `zR` expands it again;
  `[[` / `]]` jump between headings. vim's own fold keys, so the muscle memory
  carries over. A collapsed heading is marked `▸ N lines`, and a fold takes its
  nested subsections with it — `##` swallows the `###`s beneath it and stops at
  the next `##`. Turns a long README or ARCHITECTURE.md into a table of contents
  you can open one branch at a time.
- **Directory tree** — the tree of sizes `L` shows for a directory takes the
  same keys, with `zr` / `zm` to open or close one level at a time
  ([browsing](browsing.md)).
- Page-up/down, half-page, and vi-style scrolling

## Pager buffer history

Closed pager views are saved to a history stack (up to 10). Navigate
with `:bprev`/`:bnext` from the main prompt, `[b`/`]b` (chord)
while in the pager, or **`gp`** to reopen the most-recent closed
buffer in one keystroke. The help overlay is excluded from the
stack. Walking off the end keeps the current pager open with a
flash instead of silently closing. Scroll positions are preserved.

The closed views of all projects together take no more than 128 MB of memory.
Past that the file closed longest ago is let go of, and read again from the
disk, at the place you left it, when you come back to it: its title says so if
the file has changed since, or if it can't be read any more, and then the file
is tried again the next time you come back. Keys pressed before that place is in
wait and act from there; `Esc`, `q` and `[b` don't wait, so a disk that doesn't
answer holds nothing up. Its folds and its search are gone then. Output and other views that have no file go only once no
file is left to go, and say that their text is gone. A view of less than 1 MB is
always kept.

## Git views — diff / show / blame

Git views built into spyc rather than run through `git`:
syntax-highlighted, with intra-line change
highlighting on modified lines — every changed region is marked, so an
unchanged token between two changed ones is never swept in. `[diff]
intraline` picks the granularity: `"char"` (default) marks just the
characters that differ, `"word"` marks the whole changed token the way
`git --word-diff` does. A submodule shows as the commit it was at and the
one it's at now, never the uncommitted changes inside it; one a merge left in
conflict names each side's commit. A line's end counts as in `git diff`: a file
whose line endings are all that changed is listed, and a last line without a
newline has `\ No newline at end of file` below it.

- **gd** — diff vs HEAD for the selection (cursor file or picks):
  staged + unstaged + new files, everything different from HEAD
- **gD** — staged-only diff (`git diff --cached`): what would commit
- **gu** — unstaged diff (plain `git diff`): the index vs the working
  tree — only what changed *since* you staged. The view you want after
  staging a checkpoint and continuing to edit (e.g. while an agent keeps
  working): `gD` shows the checkpoint, `gu` shows everything since
- **gm** — the selection's changes since the branch left its base:
  everything it committed, plus what it hasn't committed yet (staged,
  unstaged and new files), and none of the work that landed on the base
  after it forked. The base is the repo's integration branch (`main`, or
  whatever `origin/HEAD` names). The title names it and the commit the
  branch left it at. A file renamed in one of the branch's commits shows
  as a deletion and an addition, and one you've put back as it was when
  the branch forked isn't listed
- **gM** — the same for the whole repository, wherever the cursor is:
  "what has this branch changed since it left its base?"
- **`:diff [<base>]`** — `gM` against a base you name, from anywhere
  in it: "what has this branch changed?" `<base>` is any branch, tag or
  commit (`:diff origin/main`, `:diff HEAD~3`); with none, the repo's base
  branch. A local branch that has an `origin/` copy is compared with both,
  and the later fork wins, so a branch rebased onto `origin/main` doesn't
  show other people's work that local `main` hasn't pulled yet. The git
  segment's menu (right-click the branch on the status bar) offers `gM`
- **gb** — blame the cursor file (selection ignored)
- **|** inside a diff / show view toggles **side-by-side ⇄ unified**
  layout. Side-by-side is the default, falling back to unified when
  the viewport is too narrow; a no-op for blame. Side by side, a line stops
  after 512 rows and says so there; unified has all of it
- All pager keys work: `/` search, `:N` jump, visual yank,
  buffer history
- A view opens plain, its added and removed lines tinted, and its syntax
  colours and changed-word marks follow a part at a time, the part on the
  screen first. You can move, search, select and copy meanwhile: a part
  that lands moves nothing. A new layout (`|`, `f`, another size of the
  terminal) waits for a selection you have begun, which keeps the lines it
  was begun on, and shows once that is over. A view closed before it has all
  its colours comes back from the buffer history (`[b`, `gp`) as it was
- A view that takes more than a quarter second to build opens on a
  loader: a large pepper with heat running along it, what the build is
  doing ("reading the changes", then "laying out 312 / 1204 files" with
  a bar), and how long it has run. The view replaces it when it is ready,
  and `Esc` or `q` closes it and stops the build

Quick Select's uppercase **Git SHA** label opens the same `show` view
for that commit (see [Quick Select](pane.md#quick-select--labelled-overlay-picker)).
