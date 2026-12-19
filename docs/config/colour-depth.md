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
truecolor when the terminal says it can. The session keeps that depth through
`^d` and `spyc attach`. These answer: spyc's own pane, Ghostty,
iTerm2, kitty, WezTerm, xterm, foot, GNOME Terminal and other VTE terminals,
Windows Terminal, mintty and Contour. Alacritty, Konsole and Terminal.app don't,
and get 256. Inside tmux or GNU screen, here or at the far end of the login,
spyc doesn't ask.

To force it either way: `ssh -t host COLORTERM=truecolor spyc`, `--color
truecolor`, or `color_depth = "truecolor"` in the remote `~/.spycrc.toml`.
OpenSSH also forwards `COLORTERM` when the client's `SendEnv` and the server's
`AcceptEnv` both name it.

## The header glyph

In any non-truecolor mode spyc also swaps the 🌶️ header glyph for a spice-red
block — old screen mangles the 2-cell emoji, so the block keeps the header
looking intentional rather than broken.
