<p align="center">
  <img src="docs/assets/spyc-logo.png" alt="spyc logo" width="128">
</p>

<h1 align="center">spyc</h1>

<p align="center">
  <strong>Your files, agents and builds in one place, for the terminally inclined.</strong>
</p>

<p align="center">
  A terminal workspace for coding agents, built around a file commander you share.
</p>

<p align="center">
  Keyboard-driven · MCP-native · Rust · macOS 13+ and Linux
</p>

<p align="center">
  <a href="https://github.com/Tripstack-Corp/spyc/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/Tripstack-Corp/spyc/ci.yml?branch=main&label=CI&style=flat-square" alt="CI"></a>
  <a href="https://github.com/Tripstack-Corp/spyc/actions/workflows/audit.yml"><img src="https://img.shields.io/github/actions/workflow/status/Tripstack-Corp/spyc/audit.yml?label=audit&style=flat-square" alt="Audit"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-BSD--3--Clause-blue?style=flat-square" alt="License: BSD-3-Clause"></a>
  <img src="https://img.shields.io/badge/rust-1.100-orange?style=flat-square&logo=rust" alt="Rust 1.100">
</p>

<p align="center">
  <img src="docs/assets/demo.gif" alt="spyc demo: pick three docs, ask the agent about them over MCP, gf jumps to the answer" width="760">
</p>

---

## Why spyc

A coding agent in a terminal is a chat window: you describe your files to it, paste paths back and forth, and lose track of what it's looking at. When you run several, you lose track of which one needs you.

spyc puts your agents and builds beside a keyboard-driven file manager, and lets the agents see what you see:

- **They see your working set.** Over a local MCP connection an agent asks spyc what the cursor is on, which files you picked, what's staged, which worktree it's in. Pick three files and ask about them; no pasting. When it names a file, `gf` takes you there.
- **They keep running.** Each tab runs in a small process of its own. Detach with `^d`, lose the SSH connection, or let spyc crash, and your agents carry on: `spyc attach` or `spyc -r` brings them back. If the host hasn't noticed a dropped connection yet, use `spyc attach -d`.
- **You see which one needs you.** Each tab has a dot that turns red the moment its agent is waiting on you, with a desktop notification, across every project you have open.
- **Your builds run beside them.** `Space m` runs a Makefile target, and `^Z` sends it to the background while you carry on. Its tag turns green or red when it ends, and `gB` shows what it printed.

Agents can build it. You have to live it. You'll use and look after the result long after the agent has finished, so spyc keeps the reading close: `gd` shows what changed in a file, `gM` shows the whole branch and `|` puts either one side by side.

Claude Code, Codex, Antigravity and zot are supported out of the box; any terminal program runs in a tab.

spyc has no usage tracking, no outside telemetry and no accounts required. If you have feedback, please leave it in a [GitHub issue](https://github.com/Tripstack-Corp/spyc/issues) or [discussion](https://github.com/Tripstack-Corp/spyc/discussions) and we will happily try to address your needs.

## Get started

```sh
brew install Tripstack-Corp/tap/spyc     # macOS (Apple silicon) and Linux
cargo install spyc                       # or with Rust
```

[INSTALL.md](INSTALL.md) has apt, tarballs and setup. You'll want a coding agent (`npm install -g @anthropic-ai/claude-code`) and a [Nerd Font](https://www.nerdfonts.com/). Without the font, press `C` in spyc for plain glyphs.

Then, in a git repository:

1. Run `spyc`. `hjkl` moves, `Enter` opens a file and `?` shows every key.
2. Press `t` on two or three files to pick them.
3. Press `^a c` (Ctrl and `a`, then `c`) and `Enter` to open a tab with `claude`. The first time, spyc offers to connect it: press `y`. When spyc says `claude wired`, press `^a R`, then `y`. That restarts Claude, which finds its new tools only as it starts.
4. Ask "How do these files work together?" The agent reads your picks. When it names a file, press `^a k` for the file list, then `gf`.

`^a j` goes back to the agent. In the file list, `^d` detaches, and `spyc attach` comes back.

## Learn more

- [A tour of spyc](docs/TOUR.md): the pager, the preview column, reviewing diffs, Lua, running several agents, the keys you'll use most.
- [FEATURES.md](FEATURES.md): everything spyc does. [docs/KEYBINDINGS.md](docs/KEYBINDINGS.md): every key.
- [docs/GLOSSARY.md](docs/GLOSSARY.md): the words spyc uses in its own sense, such as jar, pick and harpoon.
- [CONFIGURATION.md](CONFIGURATION.md): `.spycrc.toml`, key bindings, notifications, Lua.
- [docs/HARNESS.md](docs/HARNESS.md): each agent in spyc, and how spyc treats your agent login.
- [CONTRIBUTING.md](CONTRIBUTING.md), [ARCHITECTURE.md](ARCHITECTURE.md), [CHANGELOG.md](CHANGELOG.md), [the issues](https://github.com/Tripstack-Corp/spyc/issues).

## License

BSD-3-Clause. Logo uses [Twemoji](https://github.com/jdecked/twemoji) pepper
artwork (CC-BY 4.0). The pane's terminal engine is
[libghostty-vt](https://github.com/ghostty-org/ghostty) (MIT), vendored in
`crates/spyc-vt-sys`.
