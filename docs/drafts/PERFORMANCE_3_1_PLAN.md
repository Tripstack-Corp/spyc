# spyc 3.1 Performance Improvement Plan

**Status: draft for review, candidate scope for 3.1.** Written 2026-12-12 against `main` at `af782e5` while the 3.0 jar train is in flight. This document proposes no 3.0.x changes and introduces no implemented commands, flags, or configuration keys. [`PLAN_3_1.md`](PLAN_3_1.md) says when each item is built and what it shares with the rest of 3.1. Read again on 2026-12-24 at `7d6a5b192`: the autosave's write (P4) and buffered terminal output (P5) have landed since, and line numbers have moved.

## Confirmed Decisions

The following design parameters were confirmed by the owner on 2026-12-12:

| Decision | Confirmed Choice |
|---|---|
| Draft home | `docs/drafts/PERFORMANCE_3_1_PLAN.md` (isolated branch `docs/3.1-performance-plan`) |
| `Wake::Pane` frame-pacing floor (`P2`) | `8 ms` (~120 Hz) for pane-output-only redraws (`reason == 1`); user input (`reason == 2`) always renders immediately at `0 ms` |
| `syntect` per-line length cap (`P10`) | `8_192` bytes (matches `bat` and eliminates regex backtracking on minified bundles while highlighting every human-written source line) |
| Large-file sync→async open threshold (`P10`) | `256 KiB` (instant synchronous open for normal source files; off-thread worker with cooking indicator for `256 KiB`–`5 MiB` files) |
| Release benchmark home | Dedicated `#[ignore]` release benchmark module plus `examples/perf_probe.rs` so every 3.1 PR records repeatable container/macOS `p50`/`p95` numbers in its PR body without tripping `deadline_guard` |
| Jar `Msg::Ack` coalescing (`P16`) | Hold until the 3.0 jar train finishes and verify against `tests/jar_process/output.rs` backpressure invariants before changing wire ack cadence |

---

## Executive Summary

spyc's MVU foundation is structurally healthy: idle CPU is 0 draws/sec, directory `j`/`k` navigation already reuses cached rows, `git` status walks and file/archive/graveyard operations already run off-thread, and `libghostty-vt` replaced `vt100` behind a clean seam. However, a full-stack audit of the hot paths at `af782e5` uncovered **16 concrete bottlenecks** that directly cause input stutter, redraw storms during agent streaming, multi-hundred-millisecond periodic freezes, and multi-second hangs when opening large or minified files.

Four structural themes explain nearly all user-felt lag:

1. **Broken lock-free boundaries & unpaced redraws.** `Pane::drain_output()` locks `Mutex<PaneEngine>` on every tab of every project on every event-loop wakeup (defeating its own `parser_gen` atomic), `parser_worker` wakes the loop per 8 KiB chunk without batching, `App::run` redraws `Wake::Pane` at 100–500+ FPS with no frame pacing, mouse `Drag`/`Scroll` bursts are never coalesced, and typing into a focused pane triggers **two** full frame renders per character.
2. **Per-cell FFI, grapheme segmentation, and unbuffered stdout.** At `200×60` (12,000 cells), `GhosttyScreen::fill_from_render_state` executes **72,000–108,000 FFI calls per dirty frame** while holding `Mutex<PaneEngine>` across both extraction and `PaneWidget::render` — ignoring `libghostty-vt`'s two-phase off-lock render state and `ghostty_render_state_row_iterator_next_dirty`. `PaneWidget::render` then runs `buf.set_string()` (UAX #29 grapheme segmentation + `unicode-width`) on all 12,000 cells, and `CrosstermBackend<io::Stdout>` flushes through Rust's 1 KiB `LineWriter` (40–150+ `write(2)` syscalls — and 40–150+ session-jar wire frames — per frame).
3. **Synchronous main-thread stalls disguised as settles.** `settle_autosave` synchronously scans `~/.claude/{projects,sessions}`, parses JSONL, runs `gix::discover`, and creates fresh `sysinfo::System` instances 2 s after any `cd`/tab/focus change; `drop_gitignored_fs_events` synchronously opens the repo and SHA-1-verifies the entire `.git/index` on every FSEvent batch; `settle_shell_agents` scans the OS process table at 1 Hz per outputting shell tab; `RemovePrompt` walks up to 50,000 files synchronously inside pure `AppState::apply`.
4. **Uncapped pager / syntax / diff / streaming work.** Opening files `<= 5 MiB` runs `syntect` synchronously on the main thread with no per-line length cap (catastrophic regex backtracking on minified JS/JSON/CSS) and highlights formatted `.json` **twice**; scrolling runs uncapped `visual_rows` **4–5× per keypress** and deep-clones visible lines **2×–4×** before `wrap_line_capped`; `!` captures re-parse up to 1 MiB of ANSI on every chunk and synchronously read/parse up to 64 MiB on exit; `GitViewStream` re-runs `imara-diff` intraline + O(K²) `overlay_range_bg` synchronously on every resize pixel.

---

## Prioritized Rollout Waves

Every wave respects spyc's MVU invariants (pure `&self` render, single `mpsc` channel, sync-only `std::thread`, 0 dps at idle, `TestBackend` + `insta` snapshot parity) and ships as small, independently verifiable PR slices.

| Wave | IDs | Focus | Expected User-Felt Impact | Risk |
|---|---|---|---|---|
| **Wave 1: High-ROI Surgical Wins** | `P1`, `P3`, `P5`, `P8`, `P9` | Lock-free pane atomics, accurate `ctx.draw.mark`, buffered `Stdout` + single-flush DEC 2026, `pin_emoji_widths`/`settle_agent_hud` fast paths, capped/cached pager `visual_rows` | Immediate 2×–5× drop in per-frame syscalls, mutex locks, and wasted redraws; eliminates double-draw typing and 1-byte-per-cell ASCII scan overhead | Low |
| **Wave 2: Input Smoothness & Stall Removal** | `P2`, `P4` | `parser_worker` chunk batching + `8 ms` `Wake::Pane` frame pacing, `Mouse(Drag)`/`Scroll`/`Resize` coalescing, off-thread `autosave_session` & `shell_agents` & `RemovePrompt`, index-free `git::excludes` | Eliminates 100–500 FPS streaming stutter, trackpad rubber-banding, and 20–300 ms periodic main-thread freezes during navigation/builds | Medium |
| **Wave 3: VT Engine & Pager/Diff Overhaul** | `P6`, `P7`, `P10`, `P11`, `P12`, `P13` | Two-phase off-lock `GhosttyRenderState` + dirty-row FFI, direct cell writes in `PaneWidget`, `8_192`-byte `syntect` cap + `256 KiB` off-thread open + single-pass JSON/Markdown, incremental `!` capture + off-thread spill, off-thread diff intraline + O(S+K) overlay, O(L+H) Markdown outline | 10×–30× reduction in VT frame CPU at `200×60`; eliminates multi-second hangs on minified files, large captures, big diffs, and large Markdown outlines | Medium |
| **Wave 4: Large-Tree & Multi-Project Scaling** | `P14`, `P15`, `P16` | Commander `geometry_generation` vs `style_generation` + cached `Grid`, incremental top-K `FindPicker`, multi-project settle dirty flags, jar output zero-copy + `Msg::Ack` coalescing | O(1) `t`/`Space` picks in 50k-file directories, eliminates 19.5M candidate re-ranks during `F` walks, cuts multi-project idle/streaming allocator churn | Low–Medium |

---

## Measurement & Verification Discipline

Two repository rules shape how every improvement below is tested:

1. **Watch every test fail first (`AGENTS.md`).** Before writing any optimization, land or run its failing regression test against unmodified `main`, confirm it fails for the exact hypothesized reason, implement the fix, and verify it passes.
2. **Respect `src/deadline_guard.rs` — no flaky wall-clock verdicts in `make check`.** Unit tests in the CI gate must never assert `elapsed < X ms` (which flakes under shared container load and trips `deadline_guard`). Every item therefore pairs:
   - **A deterministic structural regression test** (runs in `make check`): asserts an exact invariant — `Mutex` acquisitions, FFI call count, `write(2)` count, `git::excludes::checker_builds()`, `grid_at` calls, `visual_rows` character visits, `draw` count, or `Vec` growth — that fails deterministically today and passes after the fix.
   - **A release-mode micro-benchmark harness** (`#[ignore]` benchmarks plus a standalone `examples/perf_probe.rs`, run via `cargo run --release --example perf_probe` or `cargo test --release -- --ignored --nocapture` inside the Linux container or on macOS): prints repeatable `p50`/`p95`/`p99` microseconds per frame and allocations before and after each PR slice.

### Benchmark Harness Layout (`examples/perf_probe.rs`)

Wave 0 (first small PR of 3.1, ahead of Wave 1) adds `examples/perf_probe.rs` with zero new dependencies so every subsequent PR can paste a uniform before/after table into its PR body:

```rust
// examples/perf_probe.rs (release-only micro-benchmark runner; not part of `make check`)
use std::time::Instant;

fn bench(name: &str, iters: usize, mut f: impl FnMut()) {
    let mut samples_us = Vec::with_capacity(iters);
    for _ in 0..iters {
        let t0 = Instant::now();
        f();
        samples_us.push(t0.elapsed().as_nanos() as f64 / 1_000.0);
    }
    samples_us.sort_by(f64::total_cmp);
    let p50 = samples_us[iters / 2];
    let p95 = samples_us[(iters * 95) / 100];
    let p99 = samples_us[(iters * 99) / 100];
    println!("{name:<36} p50={p50:8.1}us  p95={p95:8.1}us  p99={p99:8.1}us");
}
```

Scenarios covered by `perf_probe`:
1. `vt_extract_1row_200x60` & `vt_extract_full_200x60` (`P6`)
2. `pane_widget_200x60` (`P7`)
3. `emoji_pin_ascii_200x60` & `downgrade_ansi256_200x60` (`P8`)
4. `pager_scroll_1mb_line` & `pager_render_200x60` (`P9`)
5. `syntax_minified_js_30kb` & `json_open_formatted_1mb` (`P10`)
6. `capture_stream_1mb_chunks` (`P11`)
7. `diff_intraline_overlay_1k_ranges` (`P12`)
8. `markdown_outline_10k_lines_500h` (`P13`)
9. `commander_pick_and_jk_10k_rows` (`P14`)
10. `find_picker_stream_50k_paths` (`P15`)

---

## Track A — Smooth User Inputs & Event-Loop Responsiveness

### P1: Lock-Free `Pane` Mode Atomics (`kitty_keyboard_flags`, `application_cursor`, `has_program_events`)

- **Verified Baseline:**
  - `src/pane/mod.rs:255-265` (`Pane::drain_output`) unconditionally calls `self.settle_kitty_answer()` even when `new == false`.
  - `src/pane/kitty.rs:69-98` (`take_kitty_answer`) unconditionally calls `self.kitty_keyboard_flags()` at line 91 — acquiring `self.lock_parser()` (`Mutex<PaneEngine>`) on **every tab of every open project on every single event-loop wakeup**, defeating the lock-free `parser_gen` atomic documented at `src/pane/mod.rs:91-94`.
  - `src/pane/kitty.rs:17-26` (`note_kitty_owner`) calls `take_kitty_answer()` (lock #1) then `kitty_keyboard_flags()` again (lock #2), and runs from both `drain_output()` and `prepare_panes()` -> `catch_up()`.
  - `src/app/pane_input.rs:157-169` (`settle_key_event_types`) calls `self.key_releases_wanted()` twice per wakeup (locks #3–#4 on active tab + overlay).
  - `src/pane/send.rs:72-95` (`Pane::send_key_now`) locks `Pane::parser` **3× per keystroke** (`application_cursor`, `kitty_keyboard_flags`, `encode_kitty_key`).
  - `src/app/streaming.rs:441` calls `take_program_events()` (`src/pane/mod.rs:493-495`), locking `Pane::parser` on every output tick even when no program events exist.
- **Hypothesis:**
  - With `T` tabs across `P` projects, mirroring `kitty_keyboard_flags` (`AtomicU8`), `application_cursor` (`AtomicBool`), and `has_program_events` (`AtomicBool`) inside `parser_worker` (under the lock it *already* holds during `Engine::process`) plus short-circuiting `take_kitty_answer` when `kitty_owner_asked.is_none() && kitty_owner_named.is_none()` reduces main-thread `Mutex<PaneEngine>` acquisitions from **`T + 2..6` per wakeup (and 3 per keystroke)** to **0 on quiet wakes and 0 on legacy keystrokes**, eliminating cross-tab stalls when a background tab's parser is busy.
- **Proposed MVU-Safe Change:**
  - Add `cached_kitty_flags: Arc<AtomicU8>`, `cached_app_cursor: Arc<AtomicBool>`, and `has_program_events: Arc<AtomicBool>` to `Pane`. Update all three inside `parser_worker` right before `parser_gen.fetch_add(1, Release)` (and after `end_kitty_keyboard` / `rebuild_parser_preserving_size`).
  - Read `kitty_keyboard_flags()` and `application_cursor()` via `Ordering::Acquire` atomics. Gate `take_program_events()` on `has_program_events.swap(false, AcqRel)`.
  - Deduplicate `let want = self.key_releases_wanted()` in `settle_key_event_types()`.
- **Deterministic Regression Test:**

```rust
// In src/pane/mod.rs (under #[cfg(test)])
#[test]
fn quiet_drain_and_legacy_key_never_contend_on_parser_mutex() {
    let mut pane = test_pane_with_cat(24, 80); // helper spawning idle `cat` tab
    // Hold the parser lock on this thread as `parser_worker` does during a heavy parse.
    let guard = pane.parser.lock().unwrap();
    // 1. Quiet drain_output must not block on `self.parser`.
    assert!(!pane.drain_output());
    // 2. Reading mode flags must be lock-free.
    assert_eq!(pane.kitty_keyboard_flags(), 0);
    assert!(!pane.application_cursor());
    // 3. Encoding a legacy key must not touch `self.parser` when kitty flags == 0.
    let key = crossterm::event::KeyEvent::from(crossterm::event::KeyCode::Char('a'));
    assert!(pane.kitty_key(key).is_none());
    drop(guard);
}
```
*(Before the fix, holding `pane.parser.lock()` immediately deadlocks this test — or, with a `#[cfg(test)]` `AtomicUsize` lock counter inside `Pane::lock_parser`, asserts `lock_count == 0` where unmodified `main` records `>= 3`.)*

---

### P2: `parser_worker` Chunk Batching, `8 ms` `Wake::Pane` Frame Pacing, and `Mouse(Drag)`/`Scroll`/`Resize` Coalescing

- **Verified Baseline:**
  - `src/pane/mod.rs:805-862` (`parser_worker`) receives one `PtyEvent::Bytes` chunk (<= 8 KiB), locks `parser`, calls `Engine::process`, releases the lock, and immediately calls `publish()` (`wake.fire()`), never draining queued chunks with `try_recv()`.
  - `src/app/run.rs:772-773` sets `wait = Some(Duration::ZERO)` whenever `ctx.draw.dirty` is `true`, even when the frame is dirty *only* from `Wake::Pane` (`reason == 1`). Under fast output (`cargo test`, streaming LLM responses), `render_frame` runs at 100–500+ FPS.
  - `src/app/sources.rs:36-61` (`coalesce_pending`) returns immediately on the **first** `Message::Input(ev)`. Trackpad inertia bursts (`MouseEventKind::ScrollUp`/`ScrollDown`), selection drags (`MouseEventKind::Drag(_)`), and window-edge drags (`Event::Resize(w, h)`) execute 1 event → 1 full `settle_before_recv` + `render_frame` per queued event, starving any keypress typed right behind them.
  - `src/app/sources.rs:123-126`: waking from idle on `Message::Wake(_)` synthesizes `Timeout` without rendering, running `settle_before_recv` + `sync_watch` + `maybe_write_context` **twice** before the first frame paints.
- **Hypothesis:**
  1. Draining up to 64 KiB of queued `PtyEvent::Bytes` per lock acquisition in `parser_worker` cuts `parser` lock/unlock frequency and `Wake::Pane` wakeups by **4×–8×** during bursts.
  2. Pacing `reason == 1` (`Wake::Pane`-only) draws to the confirmed **`8 ms` (~120 Hz)** floor via a one-shot `Deadline::PaneFrame` on `ctx.scheduler` — while **never** delaying `Message::Input` (`reason == 2`) or modal/layout changes (`reason == 3`) — caps streaming redraws at <= 125 FPS (matching ProMotion displays) with **0 ms added keystroke latency** and **0 dps at idle**.
  3. Coalescing consecutive `Event::Resize` (keep latest), `MouseEventKind::Drag(btn)` with matching modifiers (keep latest cell when spyc owns the drag), and same-direction `MouseEventKind::ScrollUp`/`ScrollDown` ticks over the same cell/region (accumulate count) reduces O(K) renders per trackpad flick / window resize to **1 render** and eliminates keystroke starvation behind pointer bursts.
- **Proposed MVU-Safe Change:**
  - `src/pane/mod.rs::parser_worker`: after `recv_timeout`, lock `parser` once and drain `try_recv()` for `PtyEvent::Bytes` until `Empty`, `Closed`, or `batch_bytes >= 64 * 1024`; call `publish()` once after the batch.
  - `src/app/run.rs` + `src/app/scheduler.rs`: add `const PANE_FRAME_PACE: Duration = Duration::from_millis(8)`, `Deadline::PaneFrame`, and `RunCtx::last_pane_draw: Option<Instant>`. When `ctx.draw.dirty && ctx.draw.reason == 1` and `now < next_pane_frame`, arm `Deadline::PaneFrame` and skip `render_frame` this iteration (keeping `ctx.draw.dirty = true`); when `Message::Input` arrives, `ctx.draw.mark(2)` promotes `reason` to `2` and draws immediately.
  - `src/app/sources.rs`: introduce a small `pending_input: VecDeque<Event>` on `RunCtx` so `coalesce_pending` can peek/collapse adjacent `Resize` and `Mouse(Drag | Scroll)` events without dropping a subsequent `Key` event or violating FIFO order.
- **Deterministic Regression Test:**

```rust
// In src/app/sources.rs (under #[cfg(test)])
#[test]
fn coalesce_collapses_resize_and_drag_bursts_without_dropping_following_key() {
    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
    let (tx, rx) = std::sync::mpsc::channel();
    let mut ctx = RunCtx::for_test();
    for col in 10..=40u16 {
        tx.send(Message::Input(Event::Mouse(MouseEvent {
            kind: MouseEventKind::Drag(MouseButton::Left),
            column: col,
            row: 5,
            modifiers: KeyModifiers::NONE,
        }))).unwrap();
    }
    tx.send(Message::Input(Event::Key(KeyEvent::from(KeyCode::Char('y'))))).unwrap();

    // First coalesced input must be the FINAL drag coordinate (col 40), not col 10.
    let first = coalesce_recv(
        rx.recv().map_err(|_| std::sync::mpsc::RecvTimeoutError::Disconnected),
        &rx,
        &mut ctx,
    );
    match first {
        Ok(Message::Input(Event::Mouse(m))) => assert_eq!(m.column, 40),
        other => panic!("expected collapsed drag at col 40, got {other:?}"),
    }
    // The keystroke right behind the 31 drags must be the VERY NEXT input (1 iteration, not 31).
    let second = coalesce_recv(
        rx.recv().map_err(|_| std::sync::mpsc::RecvTimeoutError::Disconnected),
        &rx,
        &mut ctx,
    );
    assert!(matches!(second, Ok(Message::Input(Event::Key(k))) if k.code == KeyCode::Char('y')));
}

// Pure frame-pacing policy test (in src/app/run.rs)
#[test]
fn pane_only_redraw_defers_within_8ms_window_while_input_draws_immediately() {
    let t0 = std::time::Instant::now();
    let t_early = t0 + std::time::Duration::from_millis(3);
    let pace = std::time::Duration::from_millis(8);
    assert!(!should_render_now(/*reason=*/ 1, Some(t0), t_early, pace));
    assert!(should_render_now(/*reason=*/ 2, Some(t0), t_early, pace)); // user input never waits
    assert!(should_render_now(/*reason=*/ 1, Some(t0), t0 + pace, pace));
}
```

---

### P3: Accurate Dirty-Frame Marking (`ctx.draw.mark`)

- **Verified Baseline:**
  - `src/app/run.rs:310-340`: `ctx.draw.mark(2)` runs **before** the arrow-key scroll throttle (`DispatchFlow::Continue` at line 339). Because `run.rs:815` preserves `ctx.draw`, the next iteration sees `ctx.draw.dirty == true`, sets `wait = ZERO`, and runs a full `render_frame()` for a throttled, discarded key.
  - `src/app/run.rs:310, 349`: forwarding a plain keystroke into a focused pane (`Effect::SendToPane`) unconditionally triggers an immediate full `render_frame()` with the **unchanged** pane grid, followed ~1–5 ms later by a **second** full `render_frame()` when the child's echo arrives via `Wake::Pane`.
  - `src/app/run.rs:310, 366-370`: `Event::FocusGained`/`Event::FocusLost` (`_ => {}`), swallowed mouse events, unpaired `Up`/`Drag`, `ScrollLeft`/`ScrollRight`, and same-cell mouse drags all force a full redraw.
  - `src/app/loop_steps.rs:94-105`: `drain_mcp_pending` sets `needs_draw = true` for **every** MCP message, including read-only `CallerContext`/`ListScopes`, `ToolCalled` when `!view.show_activity`, and unchanged `ReportStatus`/`Statusline`.
- **Hypothesis:**
  - Moving `ctx.draw.mark(2)` past no-op early-outs, skipping the pre-echo draw for pure `SendToPane`/`PaneForward` (when no spyc chrome — flash, chord hint, selection, focus, or esc-guard — changed), and returning `bool` (`visually_changed`) from `handle_mouse` and `handle_mcp_command` cuts full-frame renders by **50% during pane typing** and eliminates 100% of phantom redraws on throttled arrows, OS focus switches, and telemetry MCP calls.
- **Proposed MVU-Safe Change:**
  - Extract a pure `effects_dirty_local_frame(effects, chrome_changed)` check in `run.rs`: if every effect is `Effect::SendToPane` / `Effect::SendPaneBytes` and chrome state (mode, flash, chord hint, selection, focus) is unchanged, leave `ctx.draw.dirty` untouched and let the child's `Wake::Pane` echo paint once.
  - Move `ctx.draw.mark(2)` after the arrow throttle and inside the arms that actually change visible state.
  - Return `bool` from `route_mcp_request` / `handle_mcp_command`.
- **Deterministic Regression Test:**

```rust
// In src/app/run.rs (under #[cfg(test)])
#[test]
fn throttled_arrow_and_focus_events_do_not_dirty_frame() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(tmp.path().to_path_buf());
        let mut ctx = RunCtx::for_test();
        ctx.draw.dirty = false;
        assert!(!app.event_marks_dirty(&crossterm::event::Event::FocusGained));
        assert!(!app.event_marks_dirty(&crossterm::event::Event::FocusLost));
        let effects = vec![Effect::SendToPane(crossterm::event::KeyEvent::from(
            crossterm::event::KeyCode::Char('x'),
        ))];
        assert!(!app.effects_dirty_local_frame(&effects, /*chrome_changed=*/ false));
        assert!(app.effects_dirty_local_frame(&effects, /*chrome_changed=*/ true));
    });
}
```

---

### P4: Eliminate Synchronous Main-Thread Stalls (`autosave_session`, `git::excludes`, `shell_agents`, `RemovePrompt`)

- **Verified Baseline (four independent stall sources):**
  1. **`settle_autosave` (`src/app/session.rs:557-672`):**
     - *Every wakeup:* `has_restorable_state()` and `session_fingerprint()` iterate every open project calling `self.in_project(id, ...)` (`src/app/mcp_routing.rs:25-42`), triggering `settle_env()` -> `envset::follow()` (`OVERLAY` `RwLock` + `BTreeMap` clones) **4× per non-active project per wakeup**, plus `env.saved()` `BTreeMap` clones and O(Picks) hashing.
     - *Every 2 s debounce fire:* `autosave_session()` synchronously runs `proc_cwd::cwd_for_pid` (fresh `sysinfo::System::new()` on macOS), `find_claude_session_name` (`read_dir(~/.claude/projects)` + 64 KiB JSONL scan), `find_agy_sessions` (reads full `history.jsonl` + `gix::discover`), `pane.recent_lines(200)` (`Pane::parser` lock), `serde_json::to_string_pretty`, `write_atomic`, and `prune_old` (`read_dir` + `metadata` + JSON reads) on the main thread.
  2. **`drop_gitignored_fs_events` (`src/app/sources.rs:183-223`, `src/git/excludes.rs:39-80`):**
     - On every FSEvent batch, calls `git::excludes::with_checker` synchronously on the main thread — once per open column (2× in vsplit on the same repo), even when every pending event is cwd-level (`is_cwd_level`) and never queries `is_excluded`.
     - Inside `with_checker`, `src/git/excludes.rs:50` calls `repo.index_or_empty()`, reading and SHA-1-verifying the **entire `.git/index`** (5–50 MB in large repos), even though the comment on lines 47–49 notes gitignore rules do not need index entries.
  3. **`settle_shell_agents` (`src/app/shell_agents.rs:103-143`, `src/proc_group.rs:52-81, 515-533`):**
     - Synchronously scans OS process groups at 1 Hz per outputting shell tab (`sysinfo::System::new()` + `libproc` on macOS; full `/proc` `read_dir` + `/proc/<pid>/stat` for every PID on Linux).
  4. **`Action::RemovePrompt` (`src/app/state/apply.rs:298-310`, `src/app/state/mod.rs:837-862`):**
     - Synchronously executes `count_files_in_dir_capped(p, 50_000)` (up to 50,000 `read_dir`/`symlink_metadata` syscalls) inside pure `AppState::apply`.
- **Hypothesis:**
  - Moving `autosave_session`, `proc_group::members`, and `count_files_in_dir_capped` onto background workers via `landing.rs` + `Wake`, removing `in_project()` flips from `session_fingerprint`, and replacing `repo.index_or_empty()` with `gix::index::State::new(repo.object_hash())` + a cwd-level short-circuit (and ultimately worker-side gitignore filtering in `watch.rs`) eliminates all **20–300+ ms periodic freezes** and drops `CHECKER_BUILDS` on cwd-only FSEvent batches from `1–2` to **`0`**.
- **Proposed MVU-Safe Change:**
  - `src/git/excludes.rs:50`: replace `repo.index_or_empty().ok()?` with `gix::index::State::new(repo.object_hash())`. In `src/app/sources.rs:183-223`, deduplicate by `repo_root` and return early if no path under `listing_dir` fails `is_cwd_level` (follow-up slice: move exclude filtering into `src/app/watch.rs`'s worker thread).
  - `src/app/session.rs`: read `state.project(id)` / `runtime.project(id)` directly without `in_project()` / `settle_env()`; add `ProjectEnv::hash_saved(&self, &mut H)` with zero `BTreeMap` allocation; snapshot lightweight tab metadata (using cached `live_cwd` and cached `claude_session_name`) and run JSONL resolution + `write_atomic` + `prune_old` on a single-slot coalescing autosave worker thread (keeping synchronous save only on quit/detach).
  - `src/app/shell_agents.rs`: batch all due `(tab_id, fg_pgid)` probes into one off-thread `proc_group` snapshot per second, landing via `landing.rs` + `Wake`.
  - `src/app/state/apply.rs`: open `RemoveConfirm` immediately with `"counting…"` and emit `Effect::CountDeleteTargets` to update the count off-thread.
- **Deterministic Regression Test:**

```rust
// 1. In src/app/sources.rs (uses existing `crate::git::excludes::CHECKER_BUILDS`)
#[test]
fn cwd_level_fs_events_never_build_a_git_excludes_checker() {
    let repo = make_test_git_repo(); // existing test helper with .gitignore
    let mut app = App::test_app(repo.path().to_path_buf());
    app.state.cur_mut().git_cache.current_repo_root = Some(repo.path().to_path_buf());
    let mut pending = vec![notify::Event::new(notify::EventKind::Modify(
        notify::event::ModifyKind::Any,
    ))
    .add_path(repo.path().join("README.md"))]; // direct child → cwd-level

    crate::git::excludes::reset_checker_builds();
    app.drop_gitignored_fs_events(&mut pending);
    assert_eq!(
        crate::git::excludes::checker_builds(),
        0,
        "cwd-only FSEvents must not open the repo or build an exclude stack"
    );
    assert_eq!(pending.len(), 1);
}

// 2. In src/app/session.rs — verify session_fingerprint never mutates envset::OVERLAY
#[test]
fn session_fingerprint_does_not_switch_active_project_or_touch_envset() {
    let tmp = tempfile::tempdir().unwrap();
    let p2 = tmp.path().join("second");
    std::fs::create_dir(&p2).unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(tmp.path().to_path_buf());
        let id2 = app.add_test_project(&p2);
        app.as_project(id2, |a| {
            a.state.active_project_mut().env.set("FOO", "bar");
        });
        let before = crate::envset::follow_count_for_test();
        let _ = app.has_restorable_state();
        let _ = app.session_fingerprint();
        assert_eq!(
            crate::envset::follow_count_for_test(),
            before,
            "fingerprinting background projects must not call envset::follow"
        );
    });
}
```

---

## Track B — Screen & VT Pane Rendering Efficiency

### P5: Buffered Terminal Emission (`FrameStdout`) + Single-Flush DEC 2026

- **Verified Baseline:**
  - `src/terminal.rs:28, 449, 486`: `pub type Tui = Terminal<CrosstermBackend<io::Stdout>>`.
  - Rust's `io::Stdout` wraps `LineWriter<StdoutRaw>` with a **1,024-byte buffer** behind a reentrant mutex. `CrosstermBackend::draw` issues 2–4+ `queue!` writes per changed cell. A `200×60` TrueColor frame emits 40–150 KiB of SGR/cursor/glyph bytes → **40–150+ `write(1)` syscalls** and tens of thousands of stdout lock/unlocks per frame.
  - `src/app/run.rs:470, 507` uses `crossterm::execute!` (each flushing stdout!) separately for `BeginSynchronizedUpdate` and `EndSynchronizedUpdate` around `terminal.draw`, adding 2 more syscalls and holding the terminal's DEC 2026 sync latch open while spyc's CPU buffer build runs.
  - **Amplified in 3.0 session jars:** When `spyc` runs inside its own `spyc-jar`, every 1 KiB `write(1)` becomes a separate PTY read → `spyc-jar` wire frame → Unix socket send → `spyc attach` host write.
- **Hypothesis:**
  - Wrapping `io::Stdout` in a 128 KiB `FrameWriter<io::Stdout>` and emitting `BeginSynchronizedUpdate` + diff + `EndSynchronizedUpdate` in **one** `flush()` collapses every frame from **42–150+ `write(1)` syscalls** to **1 `write(1)` syscall**, cutting `frame_us - render_us` (diff + emission stall) and SSH / session-jar framing overhead dramatically.
- **Proposed MVU-Safe Change:**
  - Define `pub struct FrameWriter<W> { buf: Vec<u8>, out: W, defer_flush: bool }` (with `128 * 1024` initial capacity; `write` appends to `buf`, `flush` is deferred while `defer_flush` is set during `render_frame`, and `end_frame` writes all of `buf` under one `out.lock().write_all(&self.buf)` + `clear()`). Change `pub type Tui = Terminal<CrosstermBackend<FrameWriter<io::Stdout>>>`.
  - In `src/app/run.rs::render_frame`: call `begin_frame()`, queue `BeginSynchronizedUpdate`, run `terminal.draw(...)`, queue `EndSynchronizedUpdate`, and call `end_frame()` once.
- **Deterministic Regression Test:**

```rust
// In src/terminal.rs (under #[cfg(test)])
#[test]
fn buffered_frame_writer_emits_a_full_200x60_truecolor_frame_in_one_write() {
    struct CountingSink { writes: usize, bytes: usize }
    impl std::io::Write for CountingSink {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.writes += 1;
            self.bytes += buf.len();
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
    }
    let sink = CountingSink { writes: 0, bytes: 0 };
    let mut writer = FrameWriter::new(sink, 128 * 1024);
    let area = ratatui::layout::Rect::new(0, 0, 200, 60);
    let prev = ratatui::buffer::Buffer::empty(area);
    let mut next = ratatui::buffer::Buffer::empty(area);
    for y in 0..60 {
        for x in 0..200 {
            next[(x, y)]
                .set_char('a')
                .set_fg(ratatui::style::Color::Rgb(x as u8, y as u8, 128));
        }
    }
    writer.begin_frame();
    crossterm::queue!(writer, crossterm::terminal::BeginSynchronizedUpdate).unwrap();
    let mut backend = ratatui::backend::CrosstermBackend::new(writer);
    ratatui::backend::Backend::draw(&mut backend, prev.diff(&next).into_iter()).unwrap();
    crossterm::queue!(backend.writer_mut(), crossterm::terminal::EndSynchronizedUpdate).unwrap();
    backend.writer_mut().end_frame().unwrap();

    let sink = backend.writer_mut().into_inner();
    assert!(sink.bytes > 50_000, "sanity: 200x60 RGB frame exceeds 50 KiB");
    assert_eq!(sink.writes, 1, "whole frame + DEC 2026 brackets must issue 1 write");
}
```

---

### P6: Two-Phase Off-Lock `GhosttyRenderState`, Dirty-Row FFI (`next_dirty`), and Per-Cell FFI Pruning

- **Verified Baseline:**
  - `src/pane/engine_ghostty/mod.rs:380-502` (`fill_from_render_state`) executes while `Mutex<PaneEngine>` is held across the entire `tabs.active().with_screen(|screen| ...)` render block (`src/app/render/inner.rs:229-242`).
  - `crates/spyc-vt-sys/src/bindings.rs:3995-4004` explicitly documents that only `ghostty_render_state_begin_update(rs, t)` needs terminal access; `end_update` and row iteration exclusively read render-state memory and need **no terminal lock**.
  - `fill_from_render_state` ignores `GHOSTTY_RENDER_STATE_DATA_DIRTY`, never calls `ghostty_render_state_row_iterator_next_dirty(it, &mut y)` (`bindings.rs:4052`), and never calls `ghostty_render_state_clean(rs)` (`bindings.rs:4007`). Every dirty frame clears and re-extracts all 60 rows × 200 cols = 12,000 cells.
  - Per-cell loop (`engine_ghostty/mod.rs:432-491`) makes **6–9 FFI calls per cell** = **72,000–108,000 FFI calls per `200×60` frame**, including calling `ghostty_style_default()` (`default_style()`) on every unstyled blank cell and `content_tag_bg(raw)` on every populated cell.
  - In jarred tabs, `Snapshotter::tick` (`src/pane/jar/snapshots.rs:167-170`) also holds `Mutex<PaneEngine>` every 5 s while `ghostty_snapshot_encode_alloc` serializes up to 10,000 scrollback rows.
- **Hypothesis:**
  1. Splitting `GhosttyRenderMirror` (`rs`, `it`, `rc`, and a per-row `Vec<RowBuf>` `Frame`) onto pane-owned main-thread state refreshed during `prepare_panes(&mut self)` cuts `Mutex<GhosttyTerminal>` hold time during rendering from **1–3+ ms** to a single `ghostty_render_state_begin_update` (~5–15 µs) and makes `render_inner(&self)` completely lock-free.
  2. Using `ghostty_render_state_row_iterator_next_dirty` + `ghostty_render_state_clean` + row-level `GHOSTTY_ROW_DATA_STYLED` + pure-Rust `CellStyle::default()` (zero FFI `default_style()`) + `content_tag_bg` only when `gb.len == 0 && !styled` cuts FFI calls on a 1-row spinner/echo update at `200×60` from **~85,000 FFI calls** to **< 1,000 FFI calls** (~85× reduction), and cuts full-screen 60-row updates by **2×–3×**.
- **Proposed MVU-Safe Change:**
  - Keep `GhosttyEngine` (holding `GhosttyTerminal`) behind `Mutex` for `parser_worker`, and store `GhosttyRenderMirror` (`rs`, `it`, `rc`, `rows: Vec<RowBuf>`, `cursor`, `cursor_hidden`, `last_synced_gen`) on `Pane` (main-thread-owned, settled in `prepare_panes` via `pane.sync_render_frame()`).
  - Inside `sync_render_frame`: if `self.parser_gen == self.last_synced_gen` and live viewport, return immediately (0 locks, 0 FFI). Otherwise lock `parser` *only* for `ghostty_render_state_begin_update(rs, t)` + scalar cursor/mode reads, drop the lock immediately, then call `ghostty_render_state_end_update(rs)`, iterate dirty rows via `ghostty_render_state_row_iterator_next_dirty(it, &mut y)` updating only `rows[y]`, and call `ghostty_render_state_clean(rs)`.
  - Preserve `both_fills_agree_on_the_live_viewport` (testing both incremental partial updates and full updates against `fill_from_grid_ref`).
- **Deterministic Regression Test:**

```rust
// In src/pane/engine_ghostty/tests.rs
#[test]
fn single_row_update_only_extracts_dirty_rows_and_matches_grid_ref() {
    let mut engine = <GhosttyEngine as Engine>::new(60, 200, 0);
    // Initial full paint of 60 rows.
    for r in 0..60 {
        engine.process(format!("row {r:02} content\r\n").as_bytes());
    }
    engine.screen().ensure_frame(); // full sync + clean

    // Mutate only row 0 (e.g., spinner tick).
    engine.process(b"\x1b[1;1H\x1b[32m*\x1b[0m");
    let stats = engine.screen().ensure_frame_with_stats_for_test();
    assert!(
        stats.rows_extracted <= 2,
        "1-row spinner must not re-extract all 60 rows; got {}",
        stats.rows_extracted
    );
    assert!(
        stats.ffi_calls < 1_500,
        "expected <1500 FFI calls for 1-row update, got {}",
        stats.ffi_calls
    );
    // Differential fidelity invariant: partial mirror == full grid_ref cell-for-cell.
    assert_mirror_matches_grid_ref(&engine);
}
```

---

### P7: Direct Cell Writes & Single-Borrow Frame Access in `PaneWidget::render`

- **Verified Baseline:**
  - `src/pane/widget.rs:53-74` iterates `draw_rows × draw_cols` (12,000 cells at `200×60`):
    - Calls `screen.cell_style(row, col)` (`RefCell::borrow()` #1) and `screen.cell_text(row, col, &mut text)` (`RefCell::borrow()` #2 + `String` copy).
    - Calls `buf.set_string(x, y, ch, style)` -> `Buffer::set_stringn`, which runs `UnicodeSegmentation::graphemes(ch, true)` (UAX #29 iterator), `contains(char::is_control)`, `cell_width()`, `index_of()`, and `CompactString::new()` on **every single cell** (even plain spaces and ASCII).
    - Overwrites `Wide::Tail` cells with `" "` right after `Wide::Head` cleared them.
- **Hypothesis:**
  - Exposing a single-borrow row slice on `TerminalScreen` (or `&RowBuf` from `P6`'s mirror) and writing directly to `&mut buf.content[row_base + col]` via `cell.set_char(' ')` / `cell.set_symbol(ch)` + `cell.set_style(style)` eliminates **24,000 `RefCell` borrows**, **12,000 `String` copies**, and **12,000 UAX #29 grapheme segmentations** per `200×60` frame, cutting `PaneWidget::render` CPU time by **4×–8×** with byte-identical `TestBackend` output.
- **Proposed MVU-Safe Change:**
  - Add a default-implemented `render_rows(&self, draw_rows, draw_cols, f)` (or `row_cells(row)` slice accessor) on `TerminalScreen`, implemented zero-copy on `GhosttyScreen` / `ScreenSnapshot`.
  - In `PaneWidget::render`, slice `&mut buf.content[y_off..y_off + draw_cols]` once per row and set `cell.set_symbol(ch).set_style(style)` directly (matching existing `Wide::Tail` snapshot semantics; fast-pathing empty cells with `cell.set_char(' ').set_style(style)`).
- **Deterministic Parity Test & Release Micro-Benchmark:**

```rust
// In src/pane/widget.rs (under #[cfg(test)])
#[test]
fn direct_cell_widget_matches_set_string_reference_across_ascii_cjk_emoji_and_sgr() {
    let sample = b"\x1b[1;38;2;247;118;142mHello \xe6\x97\xa5\xe6\x9c\xac\xe8\xaa\x9e \xf0\x9f\x8c\xb6\xef\xb8\x8f\x1b[0m\r\n\x1b[2mdim\x1b[22m normal";
    let mut engine = <PaneEngine as EngineT>::new(4, 40, 0);
    engine.process(sample);
    let area = Rect::new(0, 0, 40, 4);
    let mut fast = Buffer::empty(area);
    let mut reference = Buffer::empty(area);
    PaneWidget {
        screen: engine.screen(),
        focused: true,
        dimmed: false,
        selection: Some(((0, 2), (1, 5))),
    }
    .render(area, &mut fast);
    render_reference_set_string(
        engine.screen(),
        true,
        false,
        Some(((0, 2), (1, 5))),
        area,
        &mut reference,
    );
    assert_eq!(fast, reference);
}

#[test]
#[ignore = "release micro-benchmark: cargo test --release pane_widget_200x60_bench -- --ignored --nocapture"]
fn pane_widget_200x60_bench() {
    let mut engine = <PaneEngine as EngineT>::new(60, 200, 0);
    for r in 0..60 {
        engine.process(
            format!(
                "\x1b[38;2;120;200;255mrow {r:02}: the quick brown fox jumps over the lazy dog 0123456789\x1b[0m\r\n"
            )
            .as_bytes(),
        );
    }
    let area = Rect::new(0, 0, 200, 60);
    let mut buf = Buffer::empty(area);
    let start = std::time::Instant::now();
    for _ in 0..1_000 {
        PaneWidget {
            screen: engine.screen(),
            focused: true,
            dimmed: false,
            selection: None,
        }
        .render(area, &mut buf);
    }
    eprintln!(
        "PaneWidget 200x60: {:.1} us/frame",
        start.elapsed().as_micros() as f64 / 1000.0
    );
}
```

---

### P8: Post-Render Passes & Per-Wake Chrome/HUD Trims

- **Verified Baseline:**
  1. **`settle_agent_hud` (`src/app/agent_hud.rs:118-216`):** On **every single event-loop wakeup** (even during 100+ Hz streaming), computes `frame_layout` **4–5×**, calls `TimeZone::system()`, allocates `Vec<i64>` in `sample_seconds()`, and unconditionally formats all 4 styled HUD `Line`s (`agent_hud_lines(rect)` at line 174) only to drop them 99.9% of the time — then `render_agent_hud_strip` formats them **again** during draw.
  2. **`emoji_diff::pin_emoji_widths` (`src/ui/emoji_diff.rs:26-36`):** Runs `cell.symbol().contains('\u{fe0f}')` (3-byte substring search) on all 12,000 cells of every frame, even 100% ASCII frames where no cell has `len() >= 4`.
  3. **`color_depth::downgrade_buffer` (`src/ui/color_depth.rs:66-127`):** No-op on `TrueColor`, but on `Ansi256` runs `nearest_cube_level` loops 3× per RGB cell across all 12,000 cells (36,000 checks) on the full pre-diff buffer without LUT or run memoization.
  4. **Chrome allocations & env lookups:** `display_tilde` (`src/paths.rs:57-76`) calls `std::env::var_os("HOME")` (global `ENV_LOCK`) 2× per frame; `project_chips` (`src/app/attention.rs:89-115`) builds a `HashMap` + `Vec` even when only 1 project is open; `path_folder_spans` (`src/app/render/chrome.rs:629-654`) is O(depth²); `fit_tabs` (`src/app/mouse/tab_hit.rs:56-163`) re-sums `total(&fits)` inside nested `while` loops; `draw_chrome_line` clones every chrome `Line<'static>`.
- **Hypothesis:**
  - Gating `settle_agent_hud` on actual deadline/target transitions + caching the HUD `Vec<Line<'static>>` in `ViewState` drops HUD settle work on non-boundary wakes from **4× `frame_layout` + 4-row full format** to **0**.
  - Adding `let sym = cell.symbol(); if sym.len() < 4 { continue; }` in `pin_emoji_widths` skips >99.9% of cells with one integer compare; a 256-byte `CUBE_LUT` + last-colour memo in `downgrade_buffer` speeds `Ansi256` frames by **5×–10×**; caching `home_dir` and short-circuiting single-project `project_chips` eliminates per-frame `ENV_LOCK` and `HashMap` churn.
- **Proposed MVU-Safe Change:**
  - In `settle_agent_hud`: compute `rect` once; check `reset_passed`, `aged` (via next-expiry check), and a 1-second-throttled TZ check *before* calling `agent_hud_lines(rect)`; cache rendered HUD lines in `ViewState` for pure `&self` `render_agent_hud_strip` (with fallback compute when cache is cold so direct `TestBackend` tests stay identical).
  - In `pin_emoji_widths`: prepend `sym.len() < 4` before `contains('\u{fe0f}')` (keeps `the_frame_loop_runs_the_pass` guard intact).
  - In `color_depth.rs`: `const CUBE_LUT: [u8; 256]` + memoize last `(rgb, indexed)` across cells; fix the misleading doc comment at line 64.
  - Cache `home_dir: Option<PathBuf>` on `ViewState`; early-return `None` in `project_chips` when `open_projects().nth(1).is_none()`.
- **Deterministic Regression Test:**

```rust
// 1. In src/ui/color_depth.rs — verify LUT matches exact Euclidean distance for every byte
#[test]
fn cube_lut_matches_nearest_cube_level_for_every_byte() {
    for v in 0..=255u8 {
        assert_eq!(CUBE_LUT[usize::from(v)] as usize, nearest_cube_level(v), "v={v}");
    }
}

// 2. In src/app/agent_hud.rs — non-expiry wake must not rebuild HUD lines
#[test]
fn settle_agent_hud_skips_line_formatting_when_no_expiry_or_target_changed() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(tmp.path().to_path_buf());
        let mut ctx = RunCtx::for_test();
        let now = std::time::Instant::now();
        app.settle_agent_hud(now, &mut ctx); // initial settle
        reset_hud_format_count_for_test();
        app.settle_agent_hud(now + std::time::Duration::from_millis(16), &mut ctx);
        assert_eq!(hud_format_count_for_test(), 0);
    });
}
```

---

## Track C — Pager, Syntax, Diff, Markdown & Streaming Efficiency

### P9: Pager O(viewport) Scroll & Render (`visual_rows_capped`, Cached `scroll_max`, Zero-Pre-Clone Wrap)

- **Verified Baseline:**
  - `src/ui/pager/layout.rs:136-177`: `visual_rows` walks every grapheme cluster of a line with **no row cap**.
  - `src/ui/pager/scroll_search.rs:89-164, 267-286` + `src/ui/pager/render.rs:78-81`:
    - `scroll_max(vh)` walks backwards calling `visual_rows` in `scroll_max_content(vh)`, then runs an **identical** second backward walk in `fills_viewport(vh)`.
    - `position_indicator(vh)` calls `scroll_max(vh)` (2 walks) + `all_content_visible(vh)` (3rd walk when `scroll == 0`).
    - Every `j`/`k`/wheel tick calls `scroll_by` → `scroll_max` (2 walks) + `render` → `position_indicator` (2–3 walks) = **4–5 uncapped grapheme walks per scroll step**.
  - `src/ui/pager/render.rs:189-223, 689-764`: `render_single_column` runs `apply_row_styling` (which calls `line.clone()` at line 697) and `expand_tabs(&styled, ...)` (which calls `line.clone()` *again* at line 735) **before** `wrap_line_capped(&styled, body_w, budget)` caps to `viewport_h` rows — cloning multi-MB single lines 2×–4× per frame and defeating `wrap_line_capped`.
  - `src/ui/pager/render.rs:458` (`paint_visual_selection` for `Char`) and `src/ui/pager/selection.rs:483-496` (`hit_test`) also allocate `line_plain_text` per row on every drag/frame.
- **Hypothesis:**
  - Capping `visual_rows_capped(..., vh)`, fusing `scroll_max_content` + `fills_viewport` into one walk cached in a `Cell` on `PagerView` keyed on `(lines_gen, lines.len(), body_w, vh, wrap, tab_width, streaming, eof_in_content)`, and passing `&Line` directly into a fused style/tab/wrap pipeline cuts per-scroll-step work on a 2 MiB single-line file from **~10M grapheme visits + 4–8 MiB heap copies** to **<= `viewport_h × body_w` (~3,200 cells)** — a **>1,000× speedup** on pathological lines and a **2×–3× allocation drop** on ordinary files.
- **Proposed MVU-Safe Change:**
  - Add `visual_rows_capped(line, width, tab_width, cap: usize) -> usize` (early return when `rows >= cap`).
  - Fuse `scroll_max_content` + `fills_viewport` into `scroll_bounds(vh) -> (usize, bool)` cached in `PagerView::cached_scroll_bounds: Cell<Option<(ScrollBoundsKey, (usize, bool))>>` (pure `&self`, invalidated automatically when key changes or `lines` mutates via a `lines_gen: u64` counter).
  - Refactor `render_single_column`: wrap `&Line` directly with `wrap_line_capped` (expanding tabs and applying match/selection overlays only to the `budget` emitted visual rows), eliminating pre-wrap `line.clone()` calls.
  - Remove `line_plain_text` allocations from `paint_visual_selection(Char)` (use `usize::MAX` for interior lines) and `hit_test` (sum `s.content.chars().count()`).
- **Deterministic Regression Test:**

```rust
// In src/ui/pager/layout.rs (under #[cfg(test)])
#[test]
fn visual_rows_capped_and_pager_scroll_stay_bounded_on_megabyte_line() {
    let huge = Line::from("x".repeat(1_000_000));
    let mut view = PagerView::new_styled("minified.js", vec![Line::from("header"), huge]);
    view.last_body_w.set(80);
    // Reset test counter inside `visual_rows_capped` (counts grapheme iterations).
    reset_grapheme_steps_for_test();
    view.scroll_by(1, 40);
    let _ = view.position_indicator(40);
    // 40 rows * 80 cols = 3,200 cells; even with cache miss on first call,
    // work must be O(viewport), never O(1_000_000).
    assert!(
        grapheme_steps_for_test() <= 4_000,
        "scroll + position_indicator walked {} graphemes on a 1M-char line",
        grapheme_steps_for_test()
    );
    // Second frame at same geometry hits cache (0 walks).
    reset_grapheme_steps_for_test();
    let _ = view.position_indicator(40);
    assert_eq!(grapheme_steps_for_test(), 0);
}
```

---

### P10: Safe & Fast File / JSON / Markdown Open (`8_192`-Byte `syntect` Cap, Lazy `alt_lines`, `256 KiB` Off-Thread Load)

- **Verified Baseline:**
  - `src/app/pager_handler/mod.rs:839-851` calls `build_pager_view` **synchronously on the main thread** for every regular file `<= 5 MiB` (`MAX_PAGER_BYTES`).
  - `src/ui/syntax.rs:135-170` (`highlight_with`) passes every line directly to `syntect`'s `HighlightLines::highlight_line` with **no per-line byte ceiling**. Minified `.js`/`.css`/`.json` files trigger quadratic/catastrophic `fancy-regex` backtracking and hang the entire TUI (and stall git diff/blame workers).
  - `src/app/pager_handler/file_view.rs:78, 255-274`: `expand_tabs(&content)` allocates a full up-to-5 MiB `String` copy char-by-char even when `!content.contains('\t')`.
  - `src/app/pager_handler/file_view.rs:87-128`: for `.json` files, parses DOM + pretty-prints + highlights **raw** (even minified single-line JSON) **AND** highlights **pretty** — doing 2× full-file `syntect` passes even when `pretty == content` (already-formatted `package-lock.json`), discarding the first 60,000 highlighted lines.
  - `src/app/pager_handler/file_view.rs:102-200`: for `.md` files, eagerly highlights source + renders Markdown + calls `rendered.clone()` into `MarkdownFold` (3× full styled `Vec<Line<'static>>` buffers in RAM on open).
- **Hypothesis:**
  1. Adding `const MAX_HIGHLIGHT_LINE_BYTES: usize = 8_192` in `src/ui/syntax.rs::highlight_with` (emitting an unstyled `Line` for over-long lines without calling `highlight_line`) prevents all catastrophic `syntect` stalls on minified files.
  2. Short-circuiting `expand_tabs` when `!s.contains('\t')`, comparing `pretty == content` before highlighting, and deferring the inactive `alt_lines` highlight (and `MarkdownFold` master clone) until `m` or the first fold cuts `.json` open CPU by **>= 50%** (and >99% on minified JSON) and `.md` open RAM/CPU by **~40–60%**.
  3. Offloading `build_pager_view` onto a background worker for files **`> 256 KiB`** (`const ASYNC_PAGER_THRESHOLD_BYTES: u64 = 256 * 1024`) keeps the main event loop 100% responsive even on 5 MiB files.
- **Proposed MVU-Safe Change:**
  - `src/ui/syntax.rs`: cap `line.len() > MAX_HIGHLIGHT_LINE_BYTES` (`8_192`) → emit plain `Line::from(line.trim_end_matches('\n').to_string())`.
  - `src/app/pager_handler/file_view.rs`: check `if !s.contains('\t')` (use `Cow<str>`); for JSON, only highlight the initially displayed view (`pretty` if parsed and differing, else `content`), storing the unhighlighted alternate `String` (or lazy `AltSource`) to highlight on first `m` toggle; for Markdown, defer `source_lines` until `m` and share `Arc<Vec<Line<'static>>>` (or move on first fold) in `MarkdownFold`.
  - `src/app/pager_handler/mod.rs`: for files `> 256 KiB`, spawn a `FileOp` / `Landing` worker that runs `build_pager_view` off-thread (the function is *already* pure and `&mut self`-free) with the existing `cooking.rs` guard.
- **Deterministic Regression Test:**

```rust
// 1. In src/ui/syntax.rs (under #[cfg(test)])
#[test]
fn overlong_minified_line_bypasses_syntect_and_preserves_plain_content() {
    let minified = format!("const a = {{{}}};\n", "\"k\":1,".repeat(5_000)); // ~30 KiB single line
    assert!(minified.len() > MAX_HIGHLIGHT_LINE_BYTES);
    let lines = highlight_to_lines("bundle.min.js", &minified).expect("js syntax resolves");
    assert_eq!(lines.len(), 1);
    // Over-long line emitted as a single unstyled span (did not tokenize into 10k spans).
    assert_eq!(lines[0].spans.len(), 1);
    assert_eq!(lines[0].spans[0].style, Style::default());
    assert_eq!(lines[0].spans[0].content.len(), minified.trim_end_matches('\n').len());
}

// 2. In src/app/pager_handler/file_view.rs (under #[cfg(test)])
#[test]
fn already_formatted_json_runs_syntax_highlight_at_most_once() {
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path().join("pkg.json");
    std::fs::write(&p, "{\n  \"a\": 1,\n  \"b\": 2\n}\n").unwrap();
    crate::ui::syntax::reset_highlight_calls_for_test();
    let _view = build_pager_view(&p, &Theme::default(), true, None).unwrap();
    assert_eq!(
        crate::ui::syntax::highlight_calls_for_test(),
        1,
        "formatted JSON must not run syntect twice"
    );
}
```

---

### P11: Incremental `!` Capture / `:task` ANSI Parsing & Off-Thread Spill-File Load

- **Verified Baseline:**
  - `src/app/streaming.rs:203-212, 307-311`: calls `cap_stream_buffer` (`buf.drain(..drop_n)` — ~1 MiB `memmove`) **inside** `for chunk in chunks` instead of once after appending all queued chunks.
  - `src/app/streaming.rs:235-257` (`drain_pending_capture`) and `373-388` (`refresh_task_viewer`): on every chunk wakeup, calls `buffer_to_lines(&buffer)` over the **entire** up-to-1 MiB buffer synchronously on the main thread. `strip_crlf` (`src/app/util.rs:207-255`) performs **3 full-buffer passes** allocating up to 3 MiB before `ansi-to-tui` parses all ~10,000 lines from byte 0 → **O(CAP² / chunk)** cumulative CPU.
  - `src/app/streaming.rs:55, 62-70, 112-131` (`finished_capture_lines`): when a spilled capture exits, synchronously runs `std::fs::read` (up to **64 MiB**) + 3-pass `strip_crlf` (up to **192 MiB** temp allocations) + `ansi-to-tui` on the **main thread**, freezing spyc for 5–30+ seconds.
- **Hypothesis:**
  - Switching live capture/task parsing to an **incremental line parser** (`IncrementalAnsiLines` processing only newly arrived bytes since `parsed_offset`, keeping trailing incomplete line + active SGR `Style`, replacing only the final line on bare `\r`) reduces per-chunk main-thread work from **O(1 MiB)** to **O(chunk_size)** (~128× less work once at cap).
  - Offloading `finished_capture_lines` to a detached worker thread (capped at `MAX_PAGER_BYTES` with `p` opening the full spill file in `$PAGER`) eliminates the 5–30 s exit freeze completely.
- **Proposed MVU-Safe Change:**
  - Add a pure `IncrementalAnsiLines` helper in `src/app/util.rs`: `push_bytes(&mut self, chunk: &[u8])` parses only `chunk` (fusing `\r\n`, bare `\r` overwrite, and backspace in a single pass), appends completed `Line<'static>`s, trims old front lines past `MAX_LIVE_LINES`, and tracks `lines_dirty`.
  - Move `cap_stream_buffer` outside `for chunk in chunks` (or switch to `VecDeque<u8>`).
  - On `CaptureExit` with a spill file, spawn a worker delivering `Wake::CaptureSpill` via `landing.rs`, keeping the live tail visible and interactive while loading.
- **Deterministic Regression Test:**

```rust
// In src/app/util.rs (under #[cfg(test)])
#[test]
fn incremental_ansi_parser_matches_batch_and_parses_each_byte_once() {
    let mut full = Vec::new();
    let mut inc = IncrementalAnsiLines::new();
    for i in 0..500 {
        let chunk = format!("\x1b[32mstep {i}\x1b[0m\r\nprogress 50%\rprogress 100%\r\n");
        full.extend_from_slice(chunk.as_bytes());
        inc.push_bytes(chunk.as_bytes());
    }
    assert_eq!(inc.bytes_parsed_total_for_test(), full.len(), "each byte parsed once, not O(N^2)");
    assert_eq!(inc.lines(), buffer_to_lines(&full));
}
```

---

### P12: Off-Thread Diff Intraline, O(S+K) `overlay_range_bg`, Capped `tokenize`, and Width-Gated Resizes

- **Verified Baseline:**
  - `src/app/git_view_session.rs:157-189, 272-293, 311-345` + `src/app/key_dispatch/mod.rs:612-666`: `GitViewStream::render_into` runs `render_diff_highlighted` **synchronously on the main thread** on mount, `|`, `f`, and **every uncoalesced `Event::Resize`** across all open projects — even in `Unified` or `Blame` where width doesn't affect layout. Inside `render_diff_highlighted`, `compute_intra` re-runs `imara-diff` (`Algorithm::Histogram`) on every modified line pair (up to `MAX_DIFF_LINES = 50_000`) every time. Also issues a `crossterm::terminal::size()` ioctl instead of reading `view.term_size`.
  - `src/ui/diff_render/mod.rs:499-540`: `for range in ranges { spans = overlay_range_bg(spans, range, bg); }` is **O(K × (S + K)) = O(K²)** — up to 1–2M span allocations on a single 4,096-cluster line.
  - `src/ui/diff_render/intraline.rs:117-121`: `tokenize(old, mode)` allocates full `Vec<Range<usize>>` over the entire line *before* checking `max_tokens(mode)` (~32 MB wasted on a 1 MB minified diff line).
  - `src/ui/diff_render/intraline.rs:167-175`: `push_span` calls `toks[lo..hi].iter().any(|t| !is_blank(t))` inside a `while` loop → **O(W²)**.
  - `src/ui/diff_render/split.rs:330-334`: `if remaining == 0` pushes a new row without checking `pieces.len() >= MAX_WRAP_ROWS_PER_CELL`, bypassing the 512-row safety cap on multi-span minified lines.
- **Hypothesis:**
  - Moving `compute_intra` into the off-thread `build_payload` worker alongside `DiffHighlight`, rewriting `overlay_range_bg` as a single O(S + K) two-pointer merge, capping `tokenize` early, fixing `push_span` to O(W), adding the `MAX_WRAP_ROWS_PER_CELL` guard at `split.rs:330`, and skipping `Rerender` when width is unchanged or layout is `Unified`/`Blame` eliminates **100% of main-thread `imara-diff` runs** and reduces worst-case intraline overlay work from **O(K²)** to **O(S + K)**.
- **Proposed MVU-Safe Change:**
  - Store `DiffIntraline` (precomputed per-hunk ranges) inside `DiffHighlight` (or sibling `DiffPrepared` built off-thread in `git_view_session/loader.rs`).
  - Replace the `for range in ranges` loop with `overlay_ranges_bg(spans: Vec<Span<'static>>, ranges: &[Range<usize>], bg: Color) -> Vec<Span<'static>>` using a single linear cursor over both slices.
  - Pass `cap: usize` into `tokenize(s, mode, cap) -> Option<Vec<Range<usize>>>` and bail immediately at `out.len() > cap`.
  - Fix `split.rs:330` to `if pieces.len() >= MAX_WRAP_ROWS_PER_CELL { break 'outer; }`.
  - Pass `RenderCtx { width }` (derived from `self.view.term_size`, no ioctl) into `GitViewStream::on_pager_command`, returning `false` on `Rerender` when `layout == Unified`, `Blame`, or `width == last_rendered_width`.
- **Deterministic Regression Test:**

```rust
// 1. In src/ui/diff_render/mod.rs — verify O(S+K) overlay matches old loop & bounds span splits
#[test]
fn overlay_ranges_bg_handles_1000_disjoint_ranges_in_one_linear_pass() {
    let text = "ab".repeat(1_000);
    let spans = vec![Span::raw(text)];
    let ranges: Vec<std::ops::Range<usize>> = (0..1_000).map(|i| (i * 2)..(i * 2 + 1)).collect();
    let out = overlay_ranges_bg(spans, &ranges, Color::Red);
    assert_eq!(out.len(), 2_000);
    assert_eq!(out[0].style.bg, Some(Color::Red));
    assert_eq!(out[1].style.bg, None);
}

// 2. In src/ui/diff_render/split.rs — verify MAX_WRAP_ROWS_PER_CELL cap on multi-span line
#[test]
fn split_wrap_spans_enforces_row_cap_across_many_short_spans() {
    let spans: Vec<Span<'static>> = (0..2_000).map(|_| Span::raw("abcd")).collect();
    let wrapped = wrap_spans(&spans, 4);
    assert!(
        wrapped.len() <= MAX_WRAP_ROWS_PER_CELL,
        "multi-span line bypassed MAX_WRAP_ROWS_PER_CELL: got {}",
        wrapped.len()
    );
}

// 3. In src/ui/diff_render/intraline.rs — tokenize stops at cap + 1
#[test]
fn tokenize_aborts_immediately_past_cap() {
    let giant = "a".repeat(1_000_000);
    assert!(tokenize_capped(&giant, Intraline::Char, 4096).is_none());
}
```

---

### P13: O(L + H) Markdown Outline Folding, O(log L) Heading Jumps, and Allocation-Free ASCII Pager Search

- **Verified Baseline:**
  - `src/ui/markdown/outline.rs:60-62, 82-84`: `outline::apply` calls `heading_at_or_above` (`O(H)` `rposition`) on every line `0..L` → **O(L × H)**.
  - `src/ui/pager/outline.rs:102-126, 140-145`: `goto_heading` (`[[`/`]]`) calls `folded_row` (`self.md_kept.iter().position(...)`, O(L)) for every heading `0..H` → **O(H × L)** per keypress.
  - `src/ui/markdown/renderer.rs:109-125` & `src/ui/markdown/wrap.rs:19-46, 70-85`: `slice_spans` scans from `spans[0]` for every wrapped row → **O(R × S)**.
  - `src/ui/pager/scroll_search.rs:368-381, 406-415`: `commit_search` allocates `plain.to_lowercase()` (1 heap `String` per line across all N lines), and `select_match` scans linearly instead of `partition_point`.
- **Hypothesis:**
  - Advancing a monotonic `h_idx` cursor in `outline::apply`, using `partition_point`/`binary_search` on sorted `headings` and `md_kept`, single-pass span slicing in `wrap_spans_to_width`, and reusing a scratch `lower` buffer (plus ASCII byte fast-path) in `commit_search` cuts `CHANGELOG.md`-scale outline operations (10k lines, 500 headings) from **~5,000,000 ops** to **~10,500 ops** (and heading jumps to **O(log H + log L)**) and cuts `commit_search` allocations on a 50k-line buffer from **50,000 heap strings** to **0**.
- **Proposed MVU-Safe Change:**
  - `src/ui/markdown/outline.rs`: binary-search in `heading_at_or_above` & `remap_range`; monotonic `h_idx` cursor in `apply`.
  - `src/ui/pager/outline.rs`: `binary_search` in `folded_row` and `partition_point` in `reapply_folds`; find next/prev heading directly without collecting `Vec<usize>`.
  - `src/ui/markdown/wrap.rs`: replace per-row `slice_spans` with a single-pass `split_spans_at_ranges(spans, ranges)` cursor.
  - `src/ui/pager/scroll_search.rs`: ASCII case-insensitive slice search (reusing `crate::app::matcher`'s pattern) when `query.is_ascii()`, else reuse one `lower: String` scratch buffer; `partition_point` in `select_match`.
- **Deterministic Regression Test:**

```rust
// In src/ui/markdown/outline.rs (under #[cfg(test)])
#[test]
fn heading_at_or_above_binary_search_matches_linear_reference() {
    let headings: Vec<Heading> = (0..500)
        .map(|i| Heading {
            level: ((i % 3) + 1) as u8,
            line: i * 20 + 5,
            text: format!("H{i}"),
        })
        .collect();
    for line in 0..10_050 {
        let linear = headings.iter().rposition(|h| h.line <= line);
        assert_eq!(heading_at_or_above(&headings, line), linear, "line={line}");
    }
}
```

---

## Track D — File List, Finder & Multi-Project Scaling

### P14: Split Commander `geometry_generation` vs `style_generation`, Cache `Grid`, Merge Ghosts in O(N), and Eliminate `render_cell` Heap Allocations

- **Verified Baseline:**
  - `src/app/state/selection.rs:98-109`: pressing `t` or `Space` to pick/unpick a single file calls `rebuild_rows()`, bumping `list_generation`. On the next frame, `build_rows_for` (`src/app/render/chrome.rs:663-715`) clones all N `Row`s (up to 50k files), and `Pages::around` (`src/ui/list_view.rs:176-220`) wipes `Pages::starts` and re-measures `display_width` on every row from index 0 to `cursor.index`.
  - `src/app/render/mod.rs:572-587`: `settle_page` keys `cached_grid_key` on `c.cursor.index`, so every `j`/`k` misses the cache and runs `grid_at` once in `settle_page`, then `ListView::render` (`src/ui/list_view.rs:421`) runs `grid_at` a **second time**.
  - `src/app/state/listing.rs:112-181` (`build_dir_rows`): unconditionally allocates `live_names: HashSet<&str>` over all N entries even when there are 0 git-deleted files; if even 1 deleted ghost exists in a 10,000-file directory, clones all 10,000 `Entry`s and runs full O(N log N) `Listing::sort`.
  - `src/ui/list_view.rs:493-533`: allocates `c0.to_string()`, `c1.to_string()`, and `" ".repeat(pad)` per visible cell (~540 `String` allocations per `200×30` frame).
- **Hypothesis:**
  - Separating `geometry_generation` (entry names/order) from `style_generation` (picks/inventory/git status) — or resolving `picked`/`taken`/`git_status` only for the visible page slice — makes `t`/`Space` picks **O(1)** (0 `Pages::starts` resets, 0 full-list `Row` clones).
  - Keying `cached_grid` on `(geometry_gen, page.start, rect)` and passing `&Grid` into `ListView::render` drops `grid_at` calls per intra-page `j`/`k` from **2** to **0**.
  - Merging `G` git-deleted ghosts into the already-sorted live slice without cloning/sorting N entries eliminates O(N log N) spikes on refresh.
  - Direct `buf.cell_mut((x, y))` marker/space writes remove ~540 `String` allocations per frame.
- **Proposed MVU-Safe Change:**
  - Add `geometry_generation: u64` on `Commander` (bumped only when `rows` names/order change, not on `toggle_pick_cursor` / git-status / inventory changes) and store `cached_grid: Option<((u64, usize, Rect), Grid)>` on `ProjectView`.
  - Key `Pages::around` on `geometry_generation` so `t`/`Space` never discards measured page starts.
  - In `build_dir_rows`: short-circuit when no deleted git paths belong to `listing.dir`; otherwise sort only the small `ghosts` vec and merge two sorted iterators in O(N + G log G).
  - In `ListView::render_cell`: write `c0`/`c1` via `set_char` and trailing spaces directly into `&mut buf.content`.
- **Deterministic Regression Test:**

```rust
// In src/app/render/grid_settle_tests.rs
#[test]
fn toggling_a_pick_preserves_pages_cache_and_intra_page_jk_skips_grid_at() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(tmp.path().to_path_buf());
        let names: Vec<String> = (0..2_000).map(|i| format!("file_{i:04}.rs")).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        app.seed_rows(&refs);

        // Initial render measures pages up to cursor.
        let mut term =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
        term.draw(|f| app.render(f)).unwrap();

        // 1. Intra-page `j` must execute `grid_at` 0 times.
        crate::ui::list_view::reset_grid_at_calls_for_test();
        let _ = app.apply(&crate::keymap::Action::MoveDown);
        term.draw(|f| app.render(f)).unwrap();
        assert_eq!(crate::ui::list_view::grid_at_calls_for_test(), 0);

        // 2. Picking a file (`t`) must not wipe `Pages` or re-measure from row 0.
        crate::ui::list_view::reset_grid_at_calls_for_test();
        let _ = app.apply(&crate::keymap::Action::PickToggle);
        term.draw(|f| app.render(f)).unwrap();
        assert_eq!(crate::ui::list_view::grid_at_calls_for_test(), 0);
    });
}
```

---

### P15: Incremental Top-K Streaming Rank in `FindPicker` (`F`)

- **Verified Baseline:**
  - `src/app/pre_recv.rs:180-186` calls `picker.refilter()` + `self.render_find_picker()` on **every** `STREAM_BATCH = 256` arrival from the background walker (`src/fs/finder.rs:39`, up to 100,000 files ≈ 390 batches).
  - `picker.refilter()` (`src/app/find_picker.rs:116-125`) synchronously re-runs `finder::rank(&self.candidates, ...)` over **all accumulated candidates** on the main thread: `256 + 512 + ... + 100,000 ≈ 19.5M` candidate evaluations during one walk.
  - `MoveUp`/`MoveDown` (`src/app/find_picker.rs:198-235, 267-293`) calls `sync_find_pager()`, rebuilding all 200 `PagerView` `Line`s from scratch on every arrow/`j`/`k` press.
- **Hypothesis:**
  - Draining all currently queued walk batches at once, scoring **only** newly arrived batches into a bounded top-K (`MAX_SHOWN = 200`) heap when the query has not changed, and updating `pager.picker_cursor` in place on `MoveUp`/`MoveDown` cuts streaming walk evaluations on a 100k-file repo from **~19.5M** to **100k** (~195× reduction) and makes cursor movement O(1).
- **Proposed MVU-Safe Change:**
  - Track `scored_len: usize` on `FindPicker`: when `query` is unchanged and new candidates arrive in `candidates[scored_len..]`, score only that slice and merge into the top-200 results; only reset `scored_len = 0` when `query` changes (and consider moving full query re-rank off-thread above 10k candidates).
  - On `MoveUp`/`MoveDown`, mutate `pager.picker_cursor` and title counter directly without rebuilding `pager.lines`.
- **Deterministic Regression Test:**

```rust
// In src/app/find_picker.rs (under #[cfg(test)])
#[test]
fn streaming_batches_score_each_candidate_once_not_quadratically() {
    let mut picker = FindPicker::for_test("main");
    let mut total_scored = 0usize;
    for batch in 0..40 {
        let paths: Vec<String> = (0..256)
            .map(|i| format!("src/mod_{batch}/main_{i}.rs"))
            .collect();
        total_scored += picker.ingest_batch_and_rank_for_test(paths);
    }
    assert_eq!(
        total_scored,
        40 * 256,
        "incremental rank must score each path once, not O(N^2/B)"
    );
}
```

---

### P16: Multi-Project Settle Dirty Flags, Single-Pass `detect_rules`, and Jar Output Zero-Copy + `Msg::Ack` Coalescing

- **Verified Baseline:**
  1. **Multi-project per-wakeup churn** (at 10 projects × 4 tabs = 40 tabs):
     - `settle_jar_info` (`src/app/jar_info.rs:15-53`) allocates a `HashMap`, calls `strip_exit_suffix` (allocating `format!` per `Lost` variant per tab), and locks every jar's `told` mutex on every wakeup.
     - `settle_agent_activity` (`src/app/agent_status.rs:680-729`) allocates `Vec<ProjectNotify>` and `HashSet<String>` of all tab UUIDs even when `codex_recovery` is empty and no notification fires.
     - `sync_watch` (`src/app/watch.rs:82-90`) calls `candidate_config_paths()` allocating ~20 `PathBuf`s per project + O(P²) `Vec::contains` dedup on every wakeup.
     - `settle_jar_upgrades` (`src/app/jar_upgrades.rs:164-199`) locks `READY` twice and allocates 2 `Vec`s even when every tab is already settled.
     - `settle_process_cwd` (`src/app/process_cwd.rs:43-47`) calls `std::env::current_dir()` (`getcwd` syscall) **twice per iteration** (`pre_recv.rs:357, 433`).
  2. **Codex 4 Hz scrape allocations (`src/app/agent_status.rs:606-666`, `src/agent/detect_rules.rs:84-166`):**
     - `pane.visible_lines()` builds `Vec<String>` → `.join("\n")` → `.lines().map(String::from)` (double alloc), then `detect_rules::first_match` rebuilds `region_text` **5×** across the 5 Codex rules, and `waits_on` calls `first_match` a **second time** (10× full-screen joins per 250 ms tick).
  3. **Jar output pipeline (`crates/spyc-jar/src/{proto,client}.rs`, `src/pane/jar/link.rs:304-336, 472-494`, `src/pane/pty_host.rs:915-969`):**
     - 4 heap allocations + 4 copies + 3 thread hops per `Msg::Output` chunk (`link.rs:334` calls `live.to_vec()` even when `cut == 0`).
     - `Client::recv` calls `set_read_timeout` (`setsockopt`) twice per frame.
     - `link.rs:335` sends a `Msg::Ack` frame on **every single `Msg::Output` chunk**.
- **Hypothesis:**
  - Gating `settle_jar_info`, `settle_jar_upgrades`, `sync_watch`, and `settle_process_cwd` on cheap topology/cwd dirty flags, making `strip_exit_suffix` return `&str`, caching `region_text` per `Region` in `detect_rules::first_match` (with `scan` returning `waits_on` in one pass), moving `b` when `cut == 0` in `link.rs`, and coalescing `Msg::Ack` (e.g. every 32 KiB or when the socket read buffer drains) cuts multi-project steady-state wakeup allocations by **>80%** and cuts jar streaming syscalls & copies by **>= 50%**.
- **Proposed MVU-Safe Change:**
  - Add topology/config/cwd dirty flags on `AppState` / `Runtime` (`jar_info_dirty`, `watch_dirty`, `last_process_cwd`).
  - Change `strip_exit_suffix(label: &str) -> &str` to match static suffix literals.
  - Return `(AgentActivity, Option<&'static str>, Option<&'static str>)` from one `detect_rules::scan` call and deduplicate `region_text` by `Region`.
  - In `src/pane/jar/link.rs`: if `cut == 0`, send `b` directly without `to_vec()`; coalesce `Msg::Ack` after draining ready frames or every 32 KiB (after the 3.0 jar train finishes, verified against `tests/jar_process/output.rs` flow-control invariants).
- **Deterministic Regression Test:**

```rust
// 1. In src/pane/tabs.rs — zero-allocation `&str` strip_exit_suffix
#[test]
fn strip_exit_suffix_returns_borrowed_subslice() {
    let s = String::from("claude [exited]");
    let stripped: &str = strip_exit_suffix(&s);
    assert_eq!(stripped, "claude");
    assert_eq!(stripped.as_ptr(), s.as_ptr(), "must borrow without allocating");
}

// 2. In src/agent/detect_rules.rs — single region_text build per distinct Region
#[test]
fn codex_scan_builds_bottom_region_text_once_across_all_rules() {
    let lines: Vec<String> = (0..60).map(|i| format!("output line {i}")).collect();
    reset_region_builds_for_test();
    let _ = scan(AgentKind::Codex, &lines);
    assert_eq!(
        region_builds_for_test(),
        1,
        "5 rules sharing BottomNonEmptyLines must join once"
    );
}
```

---

## Verified Clean Paths (Do Not Re-Optimize)

To keep 3.1 focused on real leverage, the audit verified these paths are already well-engineered:

- **Idle repaint invariant (`App::run` + `Scheduler`):** 0 wakes and 0 draws/sec at idle (`MAX_IDLE_CAP` and poll floor removed).
- **PTY input writes (`src/pane/pty_host/input_writer.rs`):** Dedicated writer thread + bounded channel; typing never blocks on a full PTY.
- **Buttonless mouse motion (`src/app/proc.rs`, `src/terminal.rs`):** DEC 1002 (not 1003) and `MouseEventKind::Moved` dropped on the reader thread.
- **File-list `j`/`k` row caching (`src/app/render/mod.rs:502`):** Cursor moves do *not* bump `list_generation` or rebuild `cached_rows` (only the double `grid_at` in `P14` needs fixing).
- **`=` limit filter & `/` search (`src/app/matcher.rs:111-125`):** `=` applies only on `Enter`; `/` uses allocation-free ASCII case-insensitive matching stopping at the first hit.
- **`syntect` grammar loading (`src/ui/syntax.rs:41-42`):** `SYNTAX_SET` and `THEME_SET` are `LazyLock` singletons.
- **Hex dump, grep, disk tree, preview reload, agent tail metrics, and git status:** All bounded and/or off-thread (`HEX_CAP = 64 KiB`, `MAX_MATCHES = 5000`, `TICK = 150 ms`, `preview_ops` burst coalescing, `kqueue`/`notify` `agent/tail` with 16 MiB cap, `git_state` mtime short-circuit + background worker).
- **Ratatui buffer diffing (`emoji_diff.rs`, `color_depth.rs`):** Verified against `ratatui-core 0.1.2` — neither post-pass defeats cell diffing.
