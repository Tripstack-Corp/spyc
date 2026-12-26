# Colour depth — `[layout] color_depth`

Part of [Configuring spyc](../../CONFIGURATION.md).

spyc's theme is 24-bit truecolor. Terminals that can't parse `\x1b[38;2;r;g;bm`
drop it wholesale — you get no colour and no highlight. The worst offender is
macOS's **bundled GNU screen 4.00.03** (frozen at pre-GPLv3, from 2006), which
also mangles the powerline/emoji glyphs.

| value | behavior |
|-------|----------|
| `auto` (default) | 256 inside GNU screen; else truecolor when `$COLORTERM` advertises `truecolor`/`24bit` or, with no claim there, when the terminal says it draws 24-bit colour; else 256 |
| `truecolor` | always emit 24-bit RGB |
| `256` | quantize every color to the nearest xterm-256 index |

When not truecolor, the finished frame is remapped once before it's written, so
**all** colours degrade — theme, syntax highlighting, diffs, and ANSI passthrough.
`--color auto|truecolor|256` overrides the config for a single run.

## No colour: `NO_COLOR`

With [`NO_COLOR`](https://no-color.org) set to anything but nothing, spyc starts
in mono and draws no colour at all: not in its own frame, in highlighted code or
in what a program in a pane prints. Bold, dim and reverse video stay, and what a
background marks is in reverse video. A mark on something already marked, such as
the edit cursor in the `!?` history or a drag over a search hit, is drawn plain
and underlined, so it still shows. An agent that finished is marked `◊`, not the
teal `■`, to tell it from one that needs you.

A program that paints its whole screen in a background, as vim does with many
colour schemes, is drawn plain, and what differs from that background is in
reverse video: its selected row, its status line. If a quarter of its screen or
more has no background, every background it paints is in reverse video instead.
Either way, two backgrounds side by side look the same unless one of them is the
screen's own. The scrollback (`^a v`) puts every background in reverse video.

The first of these that applies wins:

1. `--color truecolor` or `--color 256`: colour, at that depth.
2. `color_depth = "truecolor"` or `"256"`: the same.
3. `NO_COLOR`: no colour.
4. `auto`: colour, at the depth the table above gives.

`auto` names no depth, so neither `--color auto` nor `color_depth = "auto"`
overrides `NO_COLOR`, and nor does a `[colors]` table. `C` turns the colours on,
and off again, for the rest of the run. A session you attach to follows the
terminal you attach from.

## GNU screen

`auto` drops to 256 whenever it's running inside screen (`$STY` set), *even if
`$COLORTERM=truecolor`* — screen inherits that claim from the outer terminal but
doesn't render 24-bit SGR (macOS's bundled 4.00.03 can't at all; 5.x needs
`truecolor on`, off by default), so trusting it leaves you colourless. If you've
turned `truecolor on` in a modern screen, force it back with
`color_depth = "truecolor"`. tmux is unaffected — it renders RGB and keeps
truecolor.

## Over SSH

OpenSSH forwards `TERM` but not `COLORTERM`, so a spyc started in an SSH login
finds no claim. With `auto` it then asks the terminal as it starts, and draws in
truecolor when the terminal says it can. These answer: spyc's own pane, Ghostty,
iTerm2, kitty, WezTerm, xterm, foot, GNOME Terminal and other VTE terminals,
Windows Terminal, mintty and Contour. Alacritty, Konsole and Terminal.app don't,
and get 256. Inside tmux or GNU screen, here or at the far end of the login,
spyc doesn't ask.

To force it either way: `ssh -t host COLORTERM=truecolor spyc`, `--color
truecolor`, or `color_depth = "truecolor"` in the remote `~/.spycrc.toml`.
OpenSSH also forwards `COLORTERM` when the client's `SendEnv` and the server's
`AcceptEnv` both name it.

## After `^d` and `spyc attach`

A session is drawn at the depth of the terminal attached now: `auto` is worked
out again for each terminal you attach from, so a session you started in a
truecolor terminal is drawn in 256 colours on one that can't do better, and in
truecolor again when you come back. A program that takes over the whole
terminal, such as the `$` shell, gets that terminal's `$COLORTERM` too, unless
`:setenv` sets one. A tab or a `;` command runs in a pane of spyc's own, which
always says `truecolor`.

## The header glyph

In any non-truecolor mode spyc also swaps the 🌶️ header glyph for a spice-red
block — old screen mangles the 2-cell emoji, so the block keeps the header
looking intentional rather than broken.
