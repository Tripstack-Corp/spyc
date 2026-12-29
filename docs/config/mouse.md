# Mouse — `[mouse]`

Part of [Configuring spyc](../../CONFIGURATION.md).

The mouse is on from the start. The wheel scrolls what is under the pointer, and
clicks and drags work in every part of spyc. This page is about the settings and
about your terminal. For what you can do with the mouse, see
[Mouse](../features/mouse.md).

```toml
[mouse]
capture = true       # real mouse reporting (wheel + buttons). Default ON.
scroll_lines = 1     # lines per wheel tick, for surfaces spyc scrolls itself
pane_scroll_lines = 3 # lines per tick for a pane spyc drives with synthesized keys
pane_scroll_view = "native" # native | off | spyc_history
invert_scroll = false # true flips the wheel direction everywhere
```

## Turn the mouse on or off

With `capture` on, your terminal tells spyc what the mouse does. The cost: the
terminal can't also select text on its own when you drag. To get that back:

- **For one drag,** hold a key: **Shift** in Ghostty, WezTerm, kitty, Alacritty
  and most others, **Option** or **Fn** in iTerm2.
- **For now,** type `:mouse off`. It works at once and lasts until spyc ends,
  even if spyc reads your config again. `:mouse on` turns the mouse on again,
  and `:mouse auto` follows the config again.
- **For good,** set `capture = false`.

You can also copy with no mouse: `^a u` picks out URLs, paths and SHAs on the
screen, and `y` copies in the pager.

With the mouse off, your terminal turns the wheel into arrow keys. A program in
the pane may take those as steps through its history. spyc can't tell them from
arrow keys you type, so it takes at most 25 `Up`s or `Down`s a second. If you
hold an arrow key down, some may be skipped.

## What the buttons do

| Button | What it does |
|---|---|
| **Left** | Gives the keyboard to what you click. The click also reaches a program that uses the mouse, such as vim, htop or an agent. A drag selects text: see [Selecting text](#selecting-text). |
| **Middle** | Pastes the system clipboard where a paste would go: the pane, the `:` line or a shell prompt. |
| **Right** | Opens the menu of what it lands on: a file row, the pane, a tab label, a divider, the agent strip, an open pager or a part of the status bar. Anywhere else, it opens the leader menu, as `Space` does in the file list. |

Middle and right clicks never reach the program in the pane. If you need that
program's own right-click menu, type `:mouse off`. What each menu offers is
under [Mouse](../features/mouse.md#right-click-the-menu-of-whats-under-it).

In the file list, a left click on a row moves the cursor to that row and copies
nothing. A right-click moves the cursor too, and the menu's title names the
entry, so you can see which one it is before you choose.

## Which right-click reaches spyc

Some terminals keep a right-click for their own menu, so spyc never gets it. The
rule: **⌃-right-click on iTerm2, a plain right-click elsewhere.** spyc reads a
right-click the same with any modifier key held. ⌃ worked in every terminal we
measured, so try it first in a terminal that isn't listed here.

If no right-click reaches spyc, press `.` for the menu of the entry under the
cursor, or `^a .` for the active tab's. Every row in a menu names the key or
command that does the same.

This was measured on macOS 26.7.1 with `scripts/rightclick-probe.py`, on
2026-10-26. ✓ means the click reached spyc:

| Terminal | Plain | ⇧ | ⌥ | ⌃ | ⌘ |
|---|---|---|---|---|---|
| iTerm2 3.7.6 | its own menu | ✓ | its own menu | ✓ | ✓ |
| Terminal.app 470.2 | ✓ | ✓ | ✓ | ✓ | a middle click (pastes) |
| Ghostty 1.3.1 | ✓ | its selection bypass | ✓ | ✓ | ✓ |
| kitty, WezTerm | not measured | | | | |
| Windows Terminal (WSL) | not measured | | | | |

## Selecting text

Drag to select, and let go to copy. In some places you also hold a key:

| Where | How to select |
|---|---|
| **An agent tab** (claude, Codex, agy) | Drag. The pane holds still while the agent goes on. A click that doesn't move still reaches the agent, when you let go. |
| **Another program that uses the mouse** (vim, htop) | **Ctrl+drag.** A plain drag goes to the program. Ctrl+drag also works where the program can't select text. |
| **Any other pane, and spyc's own text** | Drag. |
| **The file list** | Drag over the rows to copy their names. Hold Ctrl when you press to copy absolute paths. A click copies nothing. |
| **Your terminal's own selection** | Hold **Shift** (Option or Fn on iTerm2), or type `:mouse off`. spyc doesn't see this drag, so it can't hold the pane still: new output can move the text under it. |

You don't need the mouse to copy from `:activity dump`, `:grep`, `:why-git` and
others that open a pager. There, `y` copies the source and `Y` the text as
shown.

### While you drag in a pane

spyc holds the pane as it was when you pressed. The program keeps running, and
the pane catches up afterwards. The agent strip, spyc's messages, the divider
and the pane's size also wait until you let go.

These cancel the drag, and nothing is copied:

- a key, a paste, the wheel or another mouse button;
- another tab, or a new terminal size;
- 30 seconds with no mouse event, in case you let go in another window and spyc
  never heard of it;
- turning the mouse off.

### Ctrl+drag

Hold Ctrl when you press. The drag stays spyc's even if you let go of Ctrl
first. A Ctrl+click that doesn't move copies nothing, and the program doesn't
get it either. So a program's own Ctrl+click, such as vim's jump to a tag,
doesn't work while the mouse is on.

Your terminal must pass Ctrl+click on to spyc. If it opens a menu instead, spyc
never gets the click:

- **iTerm2:** turn on **Settings → Pointer → “Ctrl-click reported to apps, does
  not open menu”**, described in [iTerm2's pointer
  reference](https://iterm2.com/documentation-preferences-pointer.html).
- **Terminal.app** keeps Control-click for its [shortcut
  menu](https://support.apple.com/guide/terminal/trml135fbc26/mac).
- **In any terminal,** you can type `:mouse off` and use the terminal's own
  selection.

## How fast the wheel scrolls, and which way

- **`scroll_lines`** is how many lines one tick of the wheel moves the file list
  and the pager. It is 1, since trackpads and most terminals already send one
  event for each line. Raise it if your mouse sends one event for each click of
  the wheel. A program that uses the mouse isn't affected: it takes its own
  step.
- **`pane_scroll_lines`** is the same for an agent that spyc scrolls by sending
  it keys, which are codex and agy.
- **`invert_scroll = true`** flips the wheel. Normally, down moves the cursor to
  a later row and the pager further into the text. The change applies everywhere
  at once: the file list, the pager, agents and programs such as vim.

For both numbers, less than 1 counts as 1.

## The wheel over an agent (`pane_scroll_view`)

codex shows its history in a view of its own, which `^T` opens.
`pane_scroll_view` says what the wheel does when that view is closed:

- **`native`** (default) opens the view and scrolls it.
- **`off`** leaves it closed. The wheel scrolls only a view you opened yourself.
- **`spyc_history`** opens spyc's own scrollback, as `^a v` does.

It takes three ticks up in a row to open the view. If you pause, turn back or
change tabs, the count starts again. A scroll down never opens it. Keep
scrolling codex's view one way for more than about a second, and each tick then
moves a page at a time.

agy scrolls its own output and has no view to open. It always scrolls by
`pane_scroll_lines`.

Some programs neither use the mouse nor have scroll keys that spyc knows, such
as a shell, or claude unless it is in `/tui fullscreen`. There, three ticks up
open spyc's own scrollback. `off` stops that too.
