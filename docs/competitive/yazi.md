# 1d. Yazi — the file-manager lane (adjacent axis, not agent-competitive)

Part of the [competitive review](../COMPETITIVE_REVIEW.md).

The review's other pages cover the *agent-manager* lane. spyc also lives in a
second lane — the **TUI file commander** — and its closest neighbour there is
**[Yazi](https://github.com/sxyazi/yazi)** (~41.3k★ as of 2026-08-12, Rust; latest
stable **still v26.5.6 / 2026-05-05** — re-verified 2026-08-12, so no significant
release since the 2026-05-28 pass despite the star growth — this
fold tracks *spyc-side* changes: Lua scripting, mermaid rendering, and
agent-awareness all shipped since). `ROADMAP.md` already cites Yazi as the
gold-standard "reputable, install-and-rely-on TUI tool" we benchmark launch
hygiene against, and carries four Yazi-inspired entries (bulk rename, cwd
export, visual-mode range pick, structured event stream). Yazi is **not in the
agent-manager game** — no MCP, no agent concept — so it doesn't move the wedge;
it sets the bar for the *file-manager half* of spyc's identity. spyc's one-line
distinction: a two-pane file commander whose distinguishing feature is a local
MCP socket the bottom-pane agent (Claude Code / Codex / Gemini) calls into —
**the file commander is the noun the agent operates on. Yazi is not in this
game.**

## Yazi's headline recent move: PR #4005 — drag and drop

Merged 2026-05-28 via **kitty's OSC 72 DnD protocol**: drag files out to other
apps, drop files in from external apps; kitty 0.47.0+ only (the only terminal
implementing OSC 72 today); exposes Lua-facing `rt.tty` queue/flush APIs + DnD
event bindings, ships a preset `dnd.lua` plugin (~50 files across
`yazi-tty`/`yazi-term`/`yazi-shim`/`yazi-scheduler`/`yazi-plugin`/`yazi-binding`/`yazi-actor`).

**Implication for spyc:** `ROADMAP.md`'s "drag and drop" entry predates the
OSC 72 spec and is stale in two ways — OSC 52 is *clipboard*, not DnD (it was a
placeholder); OSC 72 is the actual protocol but **kitty-only**, and spyc's macOS
users are predominantly iTerm2/Ghostty/Terminal.app, so the kitty-gated payoff is
small. Defer native DnD until ≥1 more terminal ships OSC 72; the path-paste
fallback is an independent, cheap win that can ship on its own.

## Feature-by-feature standing

Columns: **Yazi** = ships it; **spyc** = ships it / on roadmap / out of scope.
Roadmap pointers cite `ROADMAP.md` by file only (line numbers go stale fast).

**Core capabilities**

| Capability                             | Yazi    | spyc                                   |
|----------------------------------------|---------|----------------------------------------|
| Async I/O, multithreaded scheduler     | Yes     | Heavy work is off-thread (git-status walk, file ops, previews/git-view, fs-watch, pager streams, watcher-triggered listing refresh); the on-navigation `Listing::read` stays synchronous — background loading for 100K+ dirs is roadmapped, 50k-entry cap today |
| Image preview (kitty/iTerm2/sixel)     | Yes     | No *general* image preview, but **mermaid diagrams render as terminal-graphics images** in the pager (v1.58.11) |
| Code preview / syntax highlighting     | Yes     | Yes (tree-sitter, v1.50.61) |
| Markdown rendered preview              | No (?)  | Yes (v1.26.0); fenced `mermaid` blocks render as diagrams (v1.58.11) |
| Multi-tab                              | Yes     | Yes                                    |
| Trash bin                              | Yes (single tier) | Yes — two-tier: in-app **graveyard** (compressed, undo-able) cascading to system trash (`src/state/graveyard.rs`) |
| Archive extraction                     | Yes     | Not implemented                        |
| Bulk rename via `$EDITOR`              | Yes     | Roadmap                                |
| Visual-mode range select               | Yes     | Roadmap                                |
| Cwd export on quit                     | Yes (`y` wrapper) | Roadmap (Foundations queue)  |
| Drag and drop (OSC 72)                 | Yes (PR #4005) | Roadmap, stale — see above    |
| `fzf`/`fd`/`ripgrep`/`zoxide` integration | Yes  | `F` finder, `:grep`, frecency `J` (homegrown) |
| Mouse support                          | Yes     | Yes — **default on** (`[mouse] capture`): wheel scrolls whatever is under the pointer, left/middle/right buttons, drag-select in four surfaces, `:mouse on\|off\|auto` *(row corrected 2026-08-12 — the previous "explicit non-goal" predated the mouse campaign)* |

**Extensibility**

| Capability                             | Yazi    | spyc                                   |
|----------------------------------------|---------|----------------------------------------|
| Lua scripting / plugins                | Yes — plugins + package manager (BETA) | **Lua scripting shipped** (`map KEY lua <name>`, `init.lua` platform, `spyc.on` events, full-`Action` `spyc.action`; off-thread worker, `src/lua/`, v1.84–1.89). No plugin *package manager* (deliberate). |
| Theme system / "Flavors"               | Yes (BETA) | Themes in `.spycrc.toml` + nerd-font/mono toggle; no installable-theme package system |
| Custom previewers / fetchers           | Yes (Lua) | Not exposed (spyc's Lua drives nav/actions/reads, not previewers) |
| Keymap customization                   | Yes (`keymap.toml`) | Yes (`.spycrc.toml`)         |
| Package manager for plugins/themes     | Yes     | No — Lua *scripting*, not a plugin/theme package ecosystem |

**Automation / external integration**

| Capability                             | Yazi    | spyc                                   |
|----------------------------------------|---------|----------------------------------------|
| Event publish (`ya pub`)               | Yes     | **Explicit non-goal** — wider attack surface, off thesis |
| Event subscribe (`--local-events`/`--remote-events`) | Yes | **Partial** — `spyc.on(startup\|dir_changed\|project_changed\|agent_status)` Lua event hooks (in-process, v1.89); a subscriber socket on the MCP UDS stays roadmap |
| Cross-instance state distribution      | Yes ("Data Distribution Service") | Per-PID MCP socket; instances coexist but don't share state |
| MCP server (agent-callable)            | **No**  | **Yes — core thesis** |
| Virtual filesystem for remote files    | Yes     | Out of scope                           |

**Distribution / hygiene** (all spyc entries are the 2.0 "Launch plan")

| Capability                             | Yazi    | spyc                                   |
|----------------------------------------|---------|----------------------------------------|
| Pre-built binaries on tagged release   | Yes     | Roadmap for 2.0  |
| Homebrew tap                           | Yes     | Roadmap for 2.0  |
| Signed artifacts                       | Partial | Minisign roadmap |
| Docs site                              | Yes (yazi-rs.github.io) | Single-file `*.md` — deferred |
| Migration page from peer tools         | Yes (per-tool keymap tables) | Roadmap |
| GitHub presence                        | Yes (~39.9k★) | Private `Tripstack-Corp/spyc` (dev + CI on GitHub); goes public at the 2.0 launch |

## Where Yazi clearly leads

1. **Image preview.** Yazi treats it as a headline feature with multiple
   protocols; spyc has none (mermaid aside). A real gap for image-heavy users —
   acknowledge it plainly in the eventual migration page.
2. **Plugin ecosystem.** Yazi's Lua plugins + package manager mean third parties
   ship previewers, fetchers, themes. spyc's non-goal stance is a deliberate
   trade — frame the *value of not having* a plugin API (single-binary
   stability, no plugin-API churn).
3. **Mass.** ~39.9k★ vs. our pre-launch numbers. Not a feature, but it changes
   the "is this safe to install?" calculus — the 2.0 launch-hygiene pass is the
   response.
4. **Drag and drop (as of today).** kitty-only and Lua-gated, but they're first
   in this corner of the design space.

## Where spyc clearly leads

1. **MCP bridge.** Yazi's automation story is `ya pub` / event streams into
   custom shell scripts; spyc speaks MCP — the protocol Claude Code / Codex
   already speak. No glue code on the user's side.
2. **Two-pane agent pairing as a first-class layout** (Yazi approximates it via
   plugins; spyc ships it as the default UX).
3. **Picks / inventory as a structured selection model** the agent reads via
   `get_spyc_context` — selection becomes a data structure the agent acts on,
   not just highlighted rows.
4. **Session save/restore for both Claude and Codex** — resume a spyc and the
   agent panes resume too. Out of Yazi's scope by design.
5. **Git-aware listings + frecency `J`** as built-ins (Yazi gets them via
   plugins / external tools).
6. **Two-tier delete (graveyard → system trash)** — compressed, undo-able from
   inside spyc (`p`/`P`), FIFO-cascading to trash at a cap. "I deleted the wrong
   thing" is one keystroke from recovery with no Finder context switch.
7. **Live agent-status awareness** — per-pane working/blocked/done dot from an
   MCP/hook self-report channel + desktop notifications on the transition. Yazi
   has no agent concept at all. Charter `docs/archive/AGENT_AWARENESS_PLAN.md`.

## Where we deliberately differ

- **Plugin *package ecosystem*.** spyc shipped Lua *scripting* — but not a
  plugin *marketplace* like Yazi's. The extensibility surface is in-process
  scripting + the MCP bridge, not a third-party plugin API to version.
- ~~**Mouse beyond current** — non-goal; keyboard-first by thesis.~~ **No longer a
  non-goal** (corrected 2026-08-12): real mouse reporting shipped and is *default
  on* — wheel, buttons, drag-select, `:mouse` controls. Keyboard-first remains the
  thesis (every mouse action has a keyboard path), but "mouse is a non-goal" is a
  stale claim. `ROADMAP.md`'s non-goal entry and `DESIGN.md`'s "mouse is a
  courtesy" line were corrected in the same pass — the surviving non-goal is a
  mouse-**first** UI, not mouse support.
- **Event publishing (`ya pub` equivalent)** — non-goal; the consumer ecosystem
  we care about is agent-flavoured, not a generic automation bus, and accepting
  arbitrary publishes from anywhere on the box isn't worth the attack surface.
- **Virtual filesystem for remote files** — out of scope; ssh + local mount is
  the supported workflow.
- **Localization** — English-only by stated non-goal.

## Recommendations (Yazi-specific)

1. **Update `ROADMAP.md` (drag and drop):** replace OSC 52 with OSC 72, cite
   Yazi PR #4005, note it's kitty-only today and defer until ≥1 more terminal
   adopts OSC 72; keep the path-paste fallback as an independent cheap win.
2. **Add an "image preview" row to the migration page** with honest framing:
   "Yazi has it; spyc doesn't; if you live in image-heavy directories, Yazi may
   suit you better." Hiding the gap burns trust faster than naming it.
3. **Lead the migration page's differentiator paragraph with MCP/Claude
   pairing**, then picks-as-data-structure, then session save/restore — the
   three things Yazi cannot match without changing what it is.
4. **Extensibility stays scripting + MCP, not a plugin marketplace.**
5. **Re-run this fold** when Yazi cuts its next significant release or a second
   terminal adopts OSC 72 (whichever comes first). The four Yazi-inspired
   `ROADMAP.md` entries stay as the per-feature design notes; this section is
   the synoptic view.

## Sources

- **Yazi (§1d):** [repo](https://github.com/sxyazi/yazi) + [docs site](https://yazi-rs.github.io)
  (the canonical feature list; the README bullets are a subset) · PR #4005
  (OSC 72 drag-and-drop, merged 2026-05-28). Snapshot last refreshed 2026-07-01,
  spyc-side; Yazi still v26.5.6. Full standalone history archived at
  `docs/archive/YAZI_COMPETITIVE_REVIEW.md`.
