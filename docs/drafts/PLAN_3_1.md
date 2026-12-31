# spyc 3.1 plan

**Status: approved by the owner on 2026-12-24.** Written against `main` at `7d6a5b192`, before v3.0.1. It covers every issue on the [3.1 milestone](https://github.com/Tripstack-Corp/spyc/milestone/8) that day and the [performance plan](PERFORMANCE_3_1_PLAN.md) (P1 to P16), which keeps the detail of its own items.

## What 3.1 is for

3.0 made agents outlive spyc. 3.1 makes many of them easy to run, on this machine and on others, with a spyc that never gets in the way of typing.

What a user gets, most wanted first:

1. **One place to see every agent.** `Space b` opens a board of every agent in every project: who needs you, why and for how long. Enter goes there.
2. **Tabs on other machines.** `:tab @buildbox claude` starts an agent on a host you reach with ssh. It outlives the link, the laptop's sleep and spyc, and it has spyc's tools.
3. **No more freezes.** A slow folder, a minified file, a large diff or a chatty agent no longer stops spyc drawing or taking keys.
4. **The whole conversation in `^a v`**, opening at the newest message at once, with times beside the output.
5. **A better reader.** An outline beside a long markdown file or a large diff, CSV files as tables, photos the right way up and files that open whatever their encoding.
6. **One way to run a tab.** Every tab runs in a jar; the setting that turned jars off is gone.

If they are ready in time: images from programs in a tab (`chafa`, `yazi`) and a viewer of your choice for a type of file.

## Already decided

By the owner, unless marked.

| Decision | When |
|---|---|
| Remote tabs, the agent board and slow folders start together. Removing tabs without jars, images in tabs and history paging follow | 2026-12-22 |
| The board takes `Space b` | 2026-12-22 |
| The first 3.1 release candidate has remote connect, tabs, reconnect and the agent's tools. Remote files, images and the remote column come after it | 2026-12-22 |
| Each release archive carries the programs for the far machine and grows by about 56 MB | 2026-12-22 |
| Agents may leave messages for each other. Each one is sent only when the user presses Enter. *Replaced on 2026-12-28, below* | 2026-12-22 |
| `[pane] jars = false` goes in 3.1. Its users quit and start again once | 2026-12-22 |
| There is no 3.0.2: what is open after the last 3.0.1 batch moves to 3.1 | 2026-12-24 |
| rc.1 waits only for the first speed fixes, slow folders, the board and remote tabs | 2026-12-24 |
| The outline panel is open by default, with a setting for that and for its width, and it can be resized | 2026-12-24 |
| CSV files get a proper table view | 2026-12-24 |
| spyc itself doesn't run in a jar from the start in 3.1. It is looked at again for 3.2 ([why](#left-for-32)) | 2026-12-24 |
| Scheduled runs, forking from an earlier message and the other items first put off stay in 3.1, in a clean-up for rc.2 | 2026-12-24 |
| Performance: pane redraws paced at 8 ms with typed keys never held, highlighting stops at 8,192 bytes a line, files over 256 KiB open off the main thread | 2026-12-12 |
| SSH agent forwarding to a host is off by default and set per host | 2026-12-20 |
| Agents share a board, one for each project: they post whole results, read and answer by themselves, and the user reads along and can write. Nothing is delivered to an agent | 2026-12-28 |
| The board is kept on disk, per project | 2026-12-28 |
| spyc compresses its connection to a host ([#2833](https://github.com/Tripstack-Corp/spyc/issues/2833)). A design weighs how a busy tab out of view uses less of the link ([#2834](https://github.com/Tripstack-Corp/spyc/issues/2834)) | 2026-12-28 |
| Agents of different makers read each other's posts from the start, with a setting to turn it off. Watching the board comes in a later slice | 2026-12-28 |
| Eight items that weren't started move to 3.2 ([the list](#moved-to-32)), so 3.1 finishes what is under way and mends faults | 2026-12-29 |
| `^a v` keeps its limit of the newest 100,000 lines. Searching whole past conversations comes with [#2604](https://github.com/Tripstack-Corp/spyc/issues/2604) | 2026-12-29 |
| The full Git review workspace ([draft](GIT_REVIEW_WORKSPACE_PLAN.md)) is looked at later | 2026-12-24 |

Where the detailed plans made a recommendation and nobody has said otherwise, this plan follows it.

## The order

Three stages, each ending in something that can be released. In the tables:

- **Size** is changed lines with tests: S under 200, M 200 to 700, L over 700.
- **Refuter** says whether someone who didn't write the slice has to build it, try to break it and say what they ran.

### Before stage 1

- v3.0.1 is tagged and `main` becomes `3.1.0-CURRENT`.
- The issues left in 3.0.1 move to this milestone. It has 90 open today, about a third of them about tests, and its last batch closes some. Each is sorted into track H: fix, close or put off. **The sorting runs beside stage 1 and doesn't hold it**, except for anything that can lose work or start a program twice.
- `examples/perf_probe.rs` (the performance plan's Wave 0, S) lands first, so that every later change can show its numbers before and after.

### Stage 1, for rc.1

| Track | What lands |
|---|---|
| A. Speed | Wave 1: P1, P3, P5, P8, P9. Then P2 from Wave 2 |
| B. Folders | Opening a folder off the main thread ([#60](https://github.com/Tripstack-Corp/spyc/issues/60)) |
| C. Board | The board, why each agent needs you, and "seen" and "later" ([#2424](https://github.com/Tripstack-Corp/spyc/issues/2424), [#2425](https://github.com/Tripstack-Corp/spyc/issues/2425), [#2426](https://github.com/Tripstack-Corp/spyc/issues/2426)) |
| D. Remote | Connect, tabs, reconnect and the agent's tools |
| E. Jars | The test stand-in for a jar, which the removal in stage 2 needs. No change a user sees |
| G. Reader | Files that aren't UTF-8 ([#2486](https://github.com/Tripstack-Corp/spyc/issues/2486)), photo orientation ([#2484](https://github.com/Tripstack-Corp/spyc/issues/2484)) |
| H. Fixes | Trash on Linux ([#2628](https://github.com/Tripstack-Corp/spyc/issues/2628)), tabs that refuse a restart ([#2532](https://github.com/Tripstack-Corp/spyc/issues/2532), [#2563](https://github.com/Tripstack-Corp/spyc/issues/2563)) |

**rc.1 waits for A's Wave 1, B, C and D as listed.** Everything else in the table moves to stage 2 if it isn't ready.

### Stage 2, for rc.2

| Track | What lands |
|---|---|
| A. Speed | The rest of Wave 2, then Wave 3 (P6, P7, P10 to P13) |
| C. Board | Branch and background work on each row, the agent that claimed a file (status line and menu), the board the agents share |
| D. Remote | Files, images, the host list, a host's folder in a column |
| E. Jars | Tabs without jars removed ([#1612](https://github.com/Tripstack-Corp/spyc/issues/1612)) and what follows from it |
| F. Panes | `^a v` pages from disk ([#845](https://github.com/Tripstack-Corp/spyc/issues/845)), times ([#2288](https://github.com/Tripstack-Corp/spyc/issues/2288)), tab order and labels |
| G. Reader | The outline panel ([#2625](https://github.com/Tripstack-Corp/spyc/issues/2625)), then large diffs ([#2626](https://github.com/Tripstack-Corp/spyc/issues/2626)). CSV tables ([#288](https://github.com/Tripstack-Corp/spyc/issues/288), [#291](https://github.com/Tripstack-Corp/spyc/issues/291)) |
| Clean-up | [The list below](#the-rc2-clean-up), once the rest of the stage is in |

### Stage 3, for the final

What is left of the remote column, Wave 4 and the mark on claimed files in the list. **Nothing in stage 3 holds the release.** What isn't ready goes to 3.2.

A slice in the tracks below that no stage names goes in when its files are free, small ones first.

**If only five things ship:** the board, remote tabs, folders that don't freeze, Waves 1 and 2 and `^a v` paging.

## Tracks

### A. Speed

The [performance plan](PERFORMANCE_3_1_PLAN.md) is the detail: what is slow, the change and its test. Its claims were read again on `main` at `7d6a5b192`: fourteen of the sixteen still hold in full, and P4 and P5 are partly done. Nothing has been measured yet, so each item is measured before it is built and dropped if the gain isn't there.

| Item | What | Stage | Goes with |
|---|---|---|---|
| P1, P3 | Fewer locks and fewer needless redraws per wake | 1 | |
| P5 | One flush per frame. Output is already buffered and written by its own thread | 1 | Before iTerm2 images (track F), which send some frames outside the atomic wrap |
| P8 | Cheaper passes after each draw | 1 | [#923](https://github.com/Tripstack-Corp/spyc/issues/923): the agent strip reads only the fields it needs from a transcript |
| P9 | Pager scrolling that costs one screen, not the file | 1 | Before anything else in the pager's drawing code |
| P2 | Pane output in batches, redraws paced at 8 ms | 1 | Remote typing: measure both together, and test that a key is never held |
| P4 | No work on the main thread that can stall | 2 | The autosave's write already runs on a worker. Left: gathering what to save, reading `.gitignore` rules, looking for agents in shell tabs and counting files for a delete prompt |
| P6, P7 | Read the pane's screen without holding its lock, write cells directly | 2 | Before row times and images, which use the same code |
| P10 | Large and minified files open at once | 2 | After [#2486](https://github.com/Tripstack-Corp/spyc/issues/2486), before [#2485](https://github.com/Tripstack-Corp/spyc/issues/2485) and [#2487](https://github.com/Tripstack-Corp/spyc/issues/2487): all four change how a file opens |
| P11 | `!` output parsed as it arrives | 2 | |
| P12 | Diff highlighting off the main thread | 2 | Before [#2626](https://github.com/Tripstack-Corp/spyc/issues/2626) |
| P13 | Fast outline and headings | 2 | Before [#2625](https://github.com/Tripstack-Corp/spyc/issues/2625), which draws from the same list |
| P14 | Marks and picks that don't rebuild the list | 3 | Takes in [#61](https://github.com/Tripstack-Corp/spyc/issues/61): a refresh that finds nothing new rebuilds no rows |
| P15 | `F` ranks as it walks | 3 | |
| P16 | Less work for projects out of view, fewer jar acknowledgements | 3 | The acknowledgements need a refuter and the jar's back-pressure tests |

Two issues keep the gains:

- [#1813](https://github.com/Tripstack-Corp/spyc/issues/1813) (M): a checked-in budget file that counts rows rebuilt, frames drawn and bytes read. **Counts only, never times**: shared runners make times flaky.
- [#1814](https://github.com/Tripstack-Corp/spyc/issues/1814) (S): read the load and smoke harnesses against a benchmark's rules, then one fix for each fault found.

### B. Slow and large folders

Opening a folder reads the disk inside the Model today, so a dead network drive stops everything.

| Slice | Size | Refuter |
|---|---|---|
| B1. A test can hold a folder's read and count reads | S | no |
| B2. Opening a folder becomes a read, then an install that touches no disk | M | no |
| B3. The read runs on a worker ([#60](https://github.com/Tripstack-Corp/spyc/issues/60)). `Esc` gives up and stays where you were | L | yes |
| B4. Jumps, harpoon and column `b` open folders the same way | M | yes |

B1 and B2 are written on a branch whose tests haven't all passed yet. While a folder opens, **the file list holds the keys you type and applies them when it lands**, so `l` then `dd` can never delete in the folder you were leaving. Panes, projects and `^a` keep working.

### C. The agent board

| Slice | Issues | Size | Refuter |
|---|---|---|---|
| C1. The board and why each agent needs you | [#2424](https://github.com/Tripstack-Corp/spyc/issues/2424), [#2425](https://github.com/Tripstack-Corp/spyc/issues/2425) | L | yes |
| C2. The reason in a tab's menu and in `Space !` | [#2425](https://github.com/Tripstack-Corp/spyc/issues/2425) | S | no |
| C3. Mark a turn seen, or put an agent off until its state changes | [#2426](https://github.com/Tripstack-Corp/spyc/issues/2426) | M | yes |
| C4. Each row's branch and worktree | [#2424](https://github.com/Tripstack-Corp/spyc/issues/2424) | M | no |
| C5. Counts of background shells and helpers. Counts only, never their descriptions | [#2427](https://github.com/Tripstack-Corp/spyc/issues/2427) | S | no |
| C6. The latest turns at the foot of the board | [#2428](https://github.com/Tripstack-Corp/spyc/issues/2428) | M | no |
| C7. The agent that claimed a file: status line and menu first, then a mark in the list | [#2443](https://github.com/Tripstack-Corp/spyc/issues/2443) | M, M | no |
| C8. *Moved to 3.2.* A warning when Claude's memory file nears the length Claude stops reading at, once that limit is measured. Instruction files, codex and agy come later | [#1818](https://github.com/Tripstack-Corp/spyc/issues/1818) | S | no |
| C9. The board the agents share: posts with whole results, answers, notes of the user's, kept on disk for each project. In slices ([design](AGENT_BOARD.md)) | [#817](https://github.com/Tripstack-Corp/spyc/issues/817) | L | yes, security |
| C10. *Moved to 3.2.* A blocked agent's whole request on its row, off by default and kept in memory only | [#2442](https://github.com/Tripstack-Corp/spyc/issues/2442) | M | yes, privacy |

C1 is written on a branch: it has to be brought up to `main`, looked at on a real screen and refuted. C10 is the first step of [#2442](https://github.com/Tripstack-Corp/spyc/issues/2442). **Answering a permission prompt from the board isn't in 3.1**, and no post on it answers one (C9); a short spike on Claude Code's hook decides whether it can be done without typing keys into the agent.

### D. Remote tabs

The umbrella is [#2182](https://github.com/Tripstack-Corp/spyc/issues/2182). The jar's half and the ssh test harness are on `main`, most of the rest is written on branches, and it lands as slices a refuter can break. spyc runs the user's own `ssh` and has no network protocol of its own.

| Slice | Issues | Size | Refuter |
|---|---|---|---|
| D1. The test harness adds delay, a refusing host and a second user | [#2269](https://github.com/Tripstack-Corp/spyc/issues/2269), [#2283](https://github.com/Tripstack-Corp/spyc/issues/2283) | M | no |
| D2. Release archives carry the programs for the other targets | | M | no |
| D3. `:remote connect` | [#2284](https://github.com/Tripstack-Corp/spyc/issues/2284), [#2285](https://github.com/Tripstack-Corp/spyc/issues/2285), [#2293](https://github.com/Tripstack-Corp/spyc/issues/2293), [#2294](https://github.com/Tripstack-Corp/spyc/issues/2294), [#2295](https://github.com/Tripstack-Corp/spyc/issues/2295), [#2305](https://github.com/Tripstack-Corp/spyc/issues/2305) | L | yes |
| D4. `:tab @host`. The saved tab carries the mark that stops a 3.0 spyc starting a second copy here | [#2289](https://github.com/Tripstack-Corp/spyc/issues/2289), [#2346](https://github.com/Tripstack-Corp/spyc/issues/2346), [#2351](https://github.com/Tripstack-Corp/spyc/issues/2351), part of [#2200](https://github.com/Tripstack-Corp/spyc/issues/2200) | L | yes |
| D5. A tab comes back by itself after its link drops | [#2350](https://github.com/Tripstack-Corp/spyc/issues/2350) | L | yes |
| D6. The agent's spyc tools, through a socket for its host alone with a list of allowed calls | | L | yes, as a hostile host |
| **rc.1 to here.** D3 to D6 are about 4,600, 2,400, 1,600 and 2,700 lines, most of them written | | | |
| D7. `gf`, `J`, `^a s` and the other `^a` keys on the host's files | | L | yes |
| D8. Pasted images, the gallery, `^a v` and the agent strip | | L | yes |
| D9. `Space h`: a project's hosts and what still runs on each | | L | for taking over a jar |
| D10. ssh connections left by a killed spyc are ended | [#2278](https://github.com/Tripstack-Corp/spyc/issues/2278) | M | no |
| D11. *Moved to 3.2.* SSH agent forwarding | [#2303](https://github.com/Tripstack-Corp/spyc/issues/2303) | L | yes |
| D12. `:cd host:/dir` in a column. Closes [#2182](https://github.com/Tripstack-Corp/spyc/issues/2182) | | L | yes |

D1, D2 and D3 can start together; D4, D5 and D6 follow in turn. Typing that fell behind ([#2349](https://github.com/Tripstack-Corp/spyc/issues/2349)) is fixed in 3.0.1.

### E. Jars and sessions

| Slice | Issues | Size | Refuter |
|---|---|---|---|
| E1. A stand-in jar for tests, and the pane tests moved onto it | [#1612](https://github.com/Tripstack-Corp/spyc/issues/1612) | M, L | yes |
| E2. Every tab runs in a jar. With no usable `spyc-jar`, the tab says why and what to do | [#1612](https://github.com/Tripstack-Corp/spyc/issues/1612) | L, M | yes |
| E3. `^a R` names what the last program left running | [#1937](https://github.com/Tripstack-Corp/spyc/issues/1937) | S | yes |
| E4. One action starts every held tab of a project | [#2018](https://github.com/Tripstack-Corp/spyc/issues/2018) | S | yes |
| E5. `^d` waits for a tab that is starting | [#2414](https://github.com/Tripstack-Corp/spyc/issues/2414) | S | yes |
| E6. *Moved to 3.2.* New tabs take a fixed list of variables from the terminal that attaches last | [#1853](https://github.com/Tripstack-Corp/spyc/issues/1853) | M | yes |
| E7. A jar's scrollback and token stay out of core dumps | [#1855](https://github.com/Tripstack-Corp/spyc/issues/1855) | S | yes |
| E8. spyc runs in a jar from the start, so closing the terminal never ends it. **Not in 3.1**: see [Left for 3.2](#left-for-32) | [#1847](https://github.com/Tripstack-Corp/spyc/issues/1847) | L, six slices | yes, each |
| E9. By reading, a tab does inherit `CLAUDECODE`. One attended run shows what `claude` does with it, then close it or fix it | [#1815](https://github.com/Tripstack-Corp/spyc/issues/1815) | S | no |
| E10. A map of the states a tab can be in, from starting to ended, with every combination of its flags that the code can reach and shouldn't. No code changes; each one found is shown by a test or a run | | M | no |
| E11. A test that puts starts, exits, `^d`, attaches, crashes and restores in random orders and checks after each that no program ran twice, none is lost and no tab says something untrue. It uses E1's stand-in jar. One state type in place of the flags comes only after D4 and D5, in small steps | | M | yes |

E1 can start at once, since it changes only tests. **E2 waits for D4 and D5**, because both rewrite how a tab starts. Nothing in the plan waits for E8.

### F. Panes, history and bars

| Slice | Issues | Size | Refuter |
|---|---|---|---|
| F1. Lines can be added above the pager's view without moving it | [#845](https://github.com/Tripstack-Corp/spyc/issues/845) | M | no |
| F2. `^a v` on Claude opens at the newest message and pages back to the first; then codex and agy | [#845](https://github.com/Tripstack-Corp/spyc/issues/845) | L, M, M, M | yes, for Claude |
| F3. Times beside an agent's messages in `^a v`. *Moved to 3.2:* times beside other output, kept across a restart, and for output while spyc was away | [#2288](https://github.com/Tripstack-Corp/spyc/issues/2288) | M, M, L | yes |
| F4. *Moved to 3.2.* Images from programs in a tab: Kitty and Ghostty first, then iTerm2 and Sixel | [#2279](https://github.com/Tripstack-Corp/spyc/issues/2279) | M, M, L, M | yes |
| F5. *Moved to 3.2.* Project labels use the whole bar; then an optional second row | [#1975](https://github.com/Tripstack-Corp/spyc/issues/1975) | S, M | no |
| F6. Cropped tab labels stay different | [#483](https://github.com/Tripstack-Corp/spyc/issues/483) | S | no |
| F7. `:tab-order`, then drag a tab's label | [#1679](https://github.com/Tripstack-Corp/spyc/issues/1679) | M, S | yes, for the first |
| F8. A way into scrollback that people find | [#66](https://github.com/Tripstack-Corp/spyc/issues/66) | S | no |
| F9. Yank the last N lines of a pane | [#39](https://github.com/Tripstack-Corp/spyc/issues/39) | S | no |

The live time gutter in [#2288](https://github.com/Tripstack-Corp/spyc/issues/2288) waits until after 3.1: it takes six columns from the program. F7 waits for E2. The second bar row in F5 is off by default and needs a change to `DESIGN.md`, which rules out another status row.

### G. Reading files

| Slice | Issues | Size | Notes |
|---|---|---|---|
| G1. A file with bytes that aren't UTF-8 opens | [#2486](https://github.com/Tripstack-Corp/spyc/issues/2486) | S | First: people meet it today |
| G2. Photos the right way up | [#2484](https://github.com/Tripstack-Corp/spyc/issues/2484) | S | |
| G3. An outline panel on the right of a markdown file, for keys and mouse | [#2625](https://github.com/Tripstack-Corp/spyc/issues/2625) | L | After P9, P13 and F1. Its design is below |
| G4. The same panel lists a diff's files and hunks | [#2626](https://github.com/Tripstack-Corp/spyc/issues/2626) | L | After G3 and P12 |
| G5. Hidden characters are marked, and the file's name is cleaned in the title | [#2487](https://github.com/Tripstack-Corp/spyc/issues/2487) | M | Matters most for code an agent wrote |
| G6. *Moved to 3.2.* Choose the viewer for a type of file | [#2485](https://github.com/Tripstack-Corp/spyc/issues/2485) | M | Needs a design. A repository's own config can't set one, since a viewer is a command |
| G7. CSV and TSV files as tables | [#288](https://github.com/Tripstack-Corp/spyc/issues/288), [#291](https://github.com/Tripstack-Corp/spyc/issues/291) | L | After P10. Its design is below |
| G8. Keys for the view you are in, in the prompt row and first in `?` | [#96](https://github.com/Tripstack-Corp/spyc/issues/96), [#97](https://github.com/Tripstack-Corp/spyc/issues/97) | S, M | One list of keys feeds both |
| G9. `r`, `s` and `~` in the prompt's Normal mode | [#2054](https://github.com/Tripstack-Corp/spyc/issues/2054) | S | A good first issue |
| G10. `NO_COLOR` is honoured, and `--color` or the theme can still say otherwise | [#2601](https://github.com/Tripstack-Corp/spyc/issues/2601) | S | |

**The outline panel (G3, G4).** Open by default, at 15% of the window and never under about 24 columns. It hides itself when the text beside it would get too narrow. Two settings in `[pager]` say whether it starts open and how wide it is. These keys are free in the pager today:

| Key | Does |
|---|---|
| `O` | Show or hide the outline |
| `Tab` | Move between the text and the outline. In the outline, `j`, `k` and `Enter` pick a section |
| `<` and `>` | Make it narrower or wider, as dragging its edge does |

A width set by hand lasts until spyc quits; the setting is what it starts with. A markdown file with no headings, or a diff of one file with one hunk, shows no panel.

**CSV tables (G7).** `Enter` on a CSV or TSV file shows aligned columns under a header that stays put. You move by row and by column, search, and turn a wide record on its side to read one field per line. `m` shows the file as written. A large file is read off the main thread, and the table is usable before the end is reached. Sorting and filtering come after the first version.

[csvlens](https://github.com/YS-L/csvlens) is the reference: it is Rust, MIT licensed and on the same `ratatui` as spyc, and it already does the hard parts well. Its library takes over the terminal and runs its own loop, so spyc can't call it to draw inside the pager. spyc draws the table itself, on the `csv` crate, and can borrow from csvlens with its notice kept. The number formatting in tidy-viewer's core is worth borrowing the same way. Once G6 is in, anyone who wants csvlens itself can set it as their viewer.

### H. Fixes and upkeep

| Work | Issues | Size |
|---|---|---|
| H1. On Linux, a purged item can land in a trash folder under `/tmp` and be lost at a reboot. Reproduce it first, since it was found by reading | [#2628](https://github.com/Tripstack-Corp/spyc/issues/2628) | S |
| H2. Our own small trash module in place of the unmaintained `trash` crate: Finder's trash on macOS, the freedesktop rules on Linux. It can fix H1 too | [#2629](https://github.com/Tripstack-Corp/spyc/issues/2629) | M |
| H3. Tabs that refuse a restart though nothing of them runs | [#2532](https://github.com/Tripstack-Corp/spyc/issues/2532), [#2563](https://github.com/Tripstack-Corp/spyc/issues/2563) | M |
| H4. A restore that meets a jar as it ends. The jar, or whoever ends it, leaves word that the program ended. Credit jay23606, whose [#2528](https://github.com/Tripstack-Corp/spyc/pull/2528) found the way in | [#2522](https://github.com/Tripstack-Corp/spyc/issues/2522) | M |
| H5. A jar offered in the moment before a restore saves | [#2360](https://github.com/Tripstack-Corp/spyc/issues/2360) | S |
| H6. The header's `*` goes stale while you stay in one folder | [#2633](https://github.com/Tripstack-Corp/spyc/issues/2633) | S |
| H7. Narrow leftovers of the 3.0.1 checks. First, a paste that reaches a slow shell without its paste marks, so its lines would run one by one ([#2635](https://github.com/Tripstack-Corp/spyc/issues/2635)), and an old save that could start a second program ([#2571](https://github.com/Tripstack-Corp/spyc/issues/2571)) | [#2571](https://github.com/Tripstack-Corp/spyc/issues/2571), [#2617](https://github.com/Tripstack-Corp/spyc/issues/2617), [#2624](https://github.com/Tripstack-Corp/spyc/issues/2624), [#2627](https://github.com/Tripstack-Corp/spyc/issues/2627), [#2635](https://github.com/Tripstack-Corp/spyc/issues/2635) | S each |
| H8. *Moved to 3.2.* Names spyc didn't write get a type of their own, so the compiler refuses a raw one: consent questions first, then everywhere | [#1903](https://github.com/Tripstack-Corp/spyc/issues/1903), [#1904](https://github.com/Tripstack-Corp/spyc/issues/1904) | M, L |
| H9. Recorded Claude Code sessions as test fixtures, with made-up names and a guard against real ones | [#1812](https://github.com/Tripstack-Corp/spyc/issues/1812) | M |
| H10. Two tests that failed once | [#2631](https://github.com/Tripstack-Corp/spyc/issues/2631), [#2634](https://github.com/Tripstack-Corp/spyc/issues/2634) | S |

H3, H4, H5 and the session parts of H7 each need a refuter.
## What shares files

Most of the risk in running tracks side by side is here. The left one lands first.

| First | Then | Shared |
|---|---|---|
| P9, F1 | P13, G3, G4 | `src/ui/pager/` |
| G1, P10 | G5, G6, G7 | `src/app/pager_handler/file_view.rs` |
| P12 | G4 | `src/app/git_view_session.rs`, `src/ui/diff_render/` |
| F2 | F3 | `src/app/pane_scroll.rs` |
| P2, P6, P7 | F3, F4 | `src/pane/mod.rs`, `src/pane/engine_ghostty/` |
| H3 | D4, D5 | `src/app/pane_starts.rs`, `src/app/pane_restart.rs` |
| D4, D5 | E2 | `src/app/pane_starts.rs`, `src/app/pane_tabs.rs` |
| E2 | E3, F7 | the same |
| P14 | C7's mark in the list | `src/app/render/`, `src/app/state/listing.rs` |
| B2, B3 | P14 | `src/app/state/listing.rs` |
| P8 | D8 | `src/app/agent_hud.rs` |

The docs are shared by everyone. `AGENTS.md` and `FEATURES.md` have almost no room under their size caps, so the board's branch, which shortens the first, lands early.

## The rc.2 clean-up

The detailed plans put these off or closed them. The owner wants them done, so they come at the end of stage 2. Each has something to settle first, and that is why none of them holds up earlier work.

| Issue | What | Settle first | Size |
|---|---|---|---|
| [#1816](https://github.com/Tripstack-Corp/spyc/issues/1816) | Mark a tab whose agent is out of date | How to learn the running and the installed version without polling | M |
| [#1819](https://github.com/Tripstack-Corp/spyc/issues/1819) | Fork from an earlier message | Whether Claude Code's flag for it, which isn't in its help, is safe to rely on | M |
| [#1817](https://github.com/Tripstack-Corp/spyc/issues/1817) | Scheduled agent runs | What starts a run while spyc is closed, and what happens to one missed while the machine slept | L |
| [#1990](https://github.com/Tripstack-Corp/spyc/issues/1990) | A limit on the MCP proxy's queues | What to do at the limit without stalling the agent | S |
| [#1854](https://github.com/Tripstack-Corp/spyc/issues/1854) | A systemd scope for each jar | A systemd machine to test on, since CI has none | M |

If the answer to one of them is "this can't be done safely yet", that goes in the issue and the owner decides again. [#1854](https://github.com/Tripstack-Corp/spyc/issues/1854) and [#1990](https://github.com/Tripstack-Corp/spyc/issues/1990) touch jars, sessions or another machine, so each needs a refuter.

Two issues without a milestone sit close to this work. [#2604](https://github.com/Tripstack-Corp/spyc/issues/2604) (search past conversations) should follow F2, whose reader it needs. [#921](https://github.com/Tripstack-Corp/spyc/issues/921) (notes on diff lines, sent to the agent) should follow G4. Both are for 3.2.

## How the work lands

- **A failing test first**, seen to fail, then the fix.
- **A refuter for each slice marked yes.**
- Each performance change shows a test that counts something and its numbers from `perf_probe` before and after. No test in `make check` judges by time.
- Work that is cleared is joined into a batch, tested whole on Linux and macOS and merged as one PR, with a changelog line for each fix.
- Anything that changes the screen gets a build the owner can try before it merges.
- **Jar protocol version 1 is frozen.** Of everything here only F3 adds to it, as an extra message sent only to a spyc that asks for it.
- Three slices add a saved-session field: a remote tab's host (D4) and the project's host list (D9), which the owner has approved, and the remote column's folder (D12), which follows the detailed plan. Any other needs the owner's word.

## Left for 3.2

### Moved to 3.2

Decided on 2026-12-29. None of these was started.

- SSH agent forwarding to a host ([#2303](https://github.com/Tripstack-Corp/spyc/issues/2303), D11)
- Typed keys shown at once on a slow link ([#2302](https://github.com/Tripstack-Corp/spyc/issues/2302))
- A small helper on hosts in place of the whole of spyc ([#2298](https://github.com/Tripstack-Corp/spyc/issues/2298)) and using a host's own `spyc-jar` when it is the same file ([#2297](https://github.com/Tripstack-Corp/spyc/issues/2297))
- Images from programs in a tab ([#2279](https://github.com/Tripstack-Corp/spyc/issues/2279), F4)
- A viewer for each type of file ([#2485](https://github.com/Tripstack-Corp/spyc/issues/2485), G6)
- A blocked agent's whole request on the board ([#2442](https://github.com/Tripstack-Corp/spyc/issues/2442), C10)
- A warning when Claude's memory file gets too long ([#1818](https://github.com/Tripstack-Corp/spyc/issues/1818), C8)
- How a group of worktrees stands ([#2429](https://github.com/Tripstack-Corp/spyc/issues/2429)): a group is a folder of worktrees, `<repo>.worktrees/<group>/`

Decided on 2026-12-30. None of these was started either.

- Names spyc didn't write get a type of their own ([#1903](https://github.com/Tripstack-Corp/spyc/issues/1903) and [#1904](https://github.com/Tripstack-Corp/spyc/issues/1904), H8)
- An MCP proxy that doesn't need `initialize` ([#1974](https://github.com/Tripstack-Corp/spyc/issues/1974))
- Project labels that use the whole bar ([#1975](https://github.com/Tripstack-Corp/spyc/issues/1975), F5)
- New tabs take a fixed list of variables from the terminal that attaches last ([#1853](https://github.com/Tripstack-Corp/spyc/issues/1853), E6)
- Times beside other output than an agent's messages (the rest of [#2288](https://github.com/Tripstack-Corp/spyc/issues/2288), F3)
- A jar says how much typed input was lost ([#2620](https://github.com/Tripstack-Corp/spyc/issues/2620))
- Copying, moving and deleting on a host ([#2844](https://github.com/Tripstack-Corp/spyc/issues/2844), [#2845](https://github.com/Tripstack-Corp/spyc/issues/2845) and [#2846](https://github.com/Tripstack-Corp/spyc/issues/2846)), and PDF files in the pager ([#2847](https://github.com/Tripstack-Corp/spyc/issues/2847))

### spyc in a jar of its own

**Running spyc in a jar of its own from the start ([#1847](https://github.com/Tripstack-Corp/spyc/issues/1847)).** Tabs already do, so an agent never ends with the terminal. This is about spyc itself. Its design was accepted for 3.0.0 and not built.

| Terminal closes, or ssh drops | Today | With E8 |
|---|---|---|
| Agents and shells | Keep running | Keep running |
| spyc | Ends, unless you had detached with `^d` | Keeps running |
| Coming back | `spyc -r` restores the saved session around the running tabs | `spyc attach` brings back the same spyc |
| While you are away | Agents have no spyc tools, and no dot or notification is updated | All of it works |

*For:*

- Closing a window or losing a connection stops being something to think about.
- What a save doesn't hold survives too, such as the pagers you had open.
- One way of running to test, where today there are two.

*Against:*

- Every session has two more processes, and a file browser with no tabs pays for them too.
- Its costs aren't measured on a real build. By the design's reading: up to 50 ms more at start, a few wakes a second at idle where spyc has none, a resize that lands up to 250 ms late and slower output from commands run in the foreground, such as `$`.
- The pane's toggle key changes: `^\` would detach, and `F10` would toggle.
- It is six slices through starting, quitting, restoring and upgrading, each with a refuter, in the same code as remote tabs.
- On macOS 27, quitting the terminal app may end jars as well ([#1867](https://github.com/Tripstack-Corp/spyc/issues/1867)). If so, it gains nothing in the case that prompted it.

**Decided: not in 3.1, and the first work of 3.2.** It is a larger change to how spyc starts, so it has a release of its own to settle in. Until then, press `^d` once and then `spyc attach`: that session stays in its jar from then on. Before 3.2 starts, check [#1867](https://github.com/Tripstack-Corp/spyc/issues/1867) and measure the costs above on a real build.
