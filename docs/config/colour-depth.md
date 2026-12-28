# Colour depth — `[layout] color_depth`

Part of [Configuring spyc](../../CONFIGURATION.md).

spyc draws in 24-bit colour, also called truecolor. Some terminals can't: they
drop the colours, so spyc shows no colour and no highlight. spyc works out what
your terminal can do. If it gets that wrong, or you want no colour, this page
tells you what to set.

## Choose the depth

Set `color_depth` under `[layout]` in `~/.spycrc.toml`:

| value | what spyc draws |
|-------|----------|
| `auto` (default) | 24-bit colour when `$COLORTERM` is `truecolor` or `24bit`, or when that says nothing and the terminal tells spyc it can. Otherwise, and always inside GNU screen, 256 colours |
| `truecolor` | always 24-bit colour |
| `256` | each colour as the nearest of the terminal's 256 |

To choose for one run, start spyc with `--color auto`, `--color truecolor` or
`--color 256`.

The depth applies to everything on the screen: spyc's own colours, syntax
highlighting, diffs and what programs in panes print. Without 24-bit colour, the
🌶️ in the status bar becomes a red block, since old terminals garble the emoji.

## No colour: `NO_COLOR`

With [`NO_COLOR`](https://no-color.org) set to anything but an empty value, spyc
starts with no colour at all, in its own display, in highlighted code and in
panes. Press `C` to turn the colours on, and again to turn them off, for the
rest of the run.

Bold, dim and reverse video stay. What had a background colour is in reverse
video. Two marks look different:

- A mark on something already marked is plain and underlined, so it still shows.
  Examples are the edit cursor in the `!?` history and a drag over a search hit.
- An agent that finished is `◊`, not the teal `■`, so you can tell it from one
  that needs you.

Some programs paint their whole screen in one background, as vim does with many
colour schemes. spyc draws that background plain. What differs from it is in
reverse video, such as vim's status line or a selected row. If a quarter or more
of its screen has no background, spyc puts every background in reverse video
instead. Either way, two backgrounds side by side look the same unless one of
them is the screen's own. The scrollback (`^a v`) puts every background in
reverse video.

The first of these that applies wins:

1. `--color truecolor` or `--color 256`: colour, at that depth.
2. `color_depth = "truecolor"` or `"256"`: the same.
3. `NO_COLOR`: no colour.
4. `auto`: colour, at the depth in the table above.

So `auto` doesn't override `NO_COLOR`, and nor does a `[colors]` table.

## Over SSH

`ssh` passes on `TERM` but not `COLORTERM`. So with `auto`, spyc asks the
terminal as it starts:

- **These answer, and get 24-bit colour:** spyc's own pane, Ghostty, iTerm2,
  kitty, WezTerm, xterm, foot, GNOME Terminal and other VTE terminals, Windows
  Terminal, mintty and Contour.
- **These don't, and get 256 colours:** Alacritty, Konsole and Terminal.app.

spyc doesn't ask inside tmux or GNU screen, at either end of the login.

To get 24-bit colour anyway, do one of these:

- Start spyc with `ssh -t host COLORTERM=truecolor spyc`.
- Start spyc with `--color truecolor`.
- Put `color_depth = "truecolor"` in the remote `~/.spycrc.toml`.
- Have OpenSSH pass `COLORTERM` on: name it in the client's `SendEnv` and the
  server's `AcceptEnv`.

## Inside GNU screen or tmux

Inside GNU screen (`$STY` is set), `auto` gives 256 colours, even when
`$COLORTERM` is `truecolor`. screen passes that value on from the terminal
around it, but doesn't draw 24-bit colour itself. The version that comes with
macOS, 4.00.03, can't. Version 5 can, with `truecolor on`, which is off by
default. If you turned it on, set `color_depth = "truecolor"`.

tmux draws 24-bit colour, so nothing changes there.

## When you attach from another terminal

When you attach to a session, spyc follows the terminal you attach from. It does
so after `^d` and `spyc attach`, and when `spyc attach -d` takes the session
from another terminal. `auto` is worked out again for each terminal. A session
started in 24-bit colour is drawn in 256 colours on a terminal that can't do
better, and in 24-bit colour again when you come back. `NO_COLOR` is followed
the same way.

A program that takes over the whole terminal, such as the `$` shell, gets that
terminal's `$COLORTERM` too, unless `:setenv` sets one. A tab or a `;` command
runs in a pane of spyc's own, which always says `truecolor`.
