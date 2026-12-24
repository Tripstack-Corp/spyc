# Installing spyc

Pre-built, signed binaries are the easy path — Homebrew, `apt`, or a
Release tarball, no Rust toolchain required. To compile spyc yourself
(to hack on it or run unreleased changes), see [BUILD.md](BUILD.md).

## Platforms

**macOS 13 (Ventura) or later on Apple Silicon (`aarch64`)** — Intel Macs are
not supported — **and Linux**, on `x86_64` and `aarch64`. Linux binaries are
static (musl), so they run on any distro regardless of its glibc.

**Windows is supported through WSL**, not natively — run spyc inside a
WSL2 distro and it behaves like any other Linux install, except that Windows can
end a detached session when its last terminal closes
([Detaching and attaching](docs/features/projects.md#detaching-and-attaching)). Native Windows
is a stated non-goal (see [ROADMAP.md](ROADMAP.md)); `portable-pty`
technically works there, but the terminal and pty failure modes aren't
a cost the project is paying.

## Install

### Homebrew (macOS and Linux)

```sh
brew install Tripstack-Corp/tap/spyc
```

Installs the latest signed release for your platform (macOS arm64,
Linux x86_64 / aarch64) and upgrades with `brew upgrade spyc`. From 3.0, spyc ships no Intel macOS
build: on an Intel Mac, Homebrew installs the last 2.x release and stays on it.
Homebrew works on Linux too (Linuxbrew), if
you'd rather not use `apt`. To build
the tip of `main` from source through the tap instead:

```sh
brew install --HEAD Tripstack-Corp/tap/spyc
```

### Debian / Ubuntu (apt)

spyc publishes a signed apt repository. Add it once, then install and
upgrade through your package manager like any other package:

```sh
sudo install -d -m 0755 /etc/apt/keyrings
curl -fsSL https://tripstack-corp.github.io/spyc/KEY.gpg \
  | sudo tee /etc/apt/keyrings/spyc.asc >/dev/null
echo "deb [signed-by=/etc/apt/keyrings/spyc.asc] https://tripstack-corp.github.io/spyc ./" \
  | sudo tee /etc/apt/sources.list.d/spyc.list >/dev/null
sudo apt update
sudo apt install spyc
```

`sudo apt upgrade` picks up new releases from then on. Both `amd64` and
`arm64` are published.

Homebrew and apt carry stable releases only. A release candidate
(`vN.M.P-rc.K`) is a GitHub pre-release: take its tarball below, or
`cargo install spyc --version N.M.P-rc.K`.

### Pre-built binary (any platform)

Download a tarball from the
[Releases page](https://github.com/Tripstack-Corp/spyc/releases), verify
it, and put both its binaries on your `PATH`, side by side: `spyc` runs each
pane tab's program in a `spyc-jar` it looks for beside itself.

```sh
# pick the asset for your platform:
#   spyc-<tag>-macos-aarch64.tar.gz     Apple Silicon only
#   spyc-<tag>-linux-x86_64.tar.gz      static, musl
#   spyc-<tag>-linux-aarch64.tar.gz     static, musl
tar xzf spyc-<tag>-<platform>.tar.gz
install -m 755 spyc spyc-jar ~/.local/bin/
```

Every release ships a `SHA256SUMS` file plus keyless signatures — verify
before installing:

```sh
sha256sum -c SHA256SUMS --ignore-missing        # checksum
gh attestation verify spyc-<tag>-<platform>.tar.gz --repo Tripstack-Corp/spyc
cosign verify-blob SHA256SUMS \
  --bundle SHA256SUMS.cosign.bundle \
  --certificate-identity-regexp '^https://github.com/Tripstack-Corp/spyc/' \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com
```

Make sure `~/.local/bin` is on your `PATH` (see below).

### Cargo (crates.io)

With a Rust toolchain, `cargo install` builds spyc from
[crates.io](https://crates.io/crates/spyc) (needs a C compiler — the Lua
scripting engine is vendored and built from source):

```sh
cargo install spyc
```

The pre-built binaries above are faster if you'd rather not compile.

**A crash the pre-built binaries don't have.** If a path in your git
configuration names a user, such as `~alex/gitconfig`, a spyc built by
`cargo install` can crash on Linux when it reads several repositories at once:
most likely on a musl distribution such as Alpine, or with many submodules
([#1456](https://github.com/Tripstack-Corp/spyc/issues/1456)). The fix comes
with the next release of gix, the library spyc reads git with. Until then, use
a pre-built binary, or write the path with `~/` or in full.

### Build from source

To compile spyc yourself — to hack on it or run unreleased changes —
see **[BUILD.md](BUILD.md)** for the Rust toolchain, `make install`, and
cross-compilation. Make sure `~/.local/bin` is on your `PATH`; on macOS
add this to `~/.zshrc` (or `~/.bash_profile`):

```sh
export PATH="$HOME/.local/bin:$PATH"
```

## Terminal

spyc is designed for modern terminals with true-colour (24-bit) and
Nerd Font glyph support. We recommend **iTerm2** on macOS:

```sh
brew install --cask iterm2
```

iTerm2 supports true-colour, Nerd Font glyphs, the mouse-pointer-hide
escape (`XTSMPOINTER`), and is the most tested terminal for spyc.

Other terminals that work well: WezTerm, Kitty, Alacritty, Ghostty.
The default macOS Terminal.app supports true-colour but lacks Nerd Font
glyphs without a patched font.

## Font

The powerline status bar uses glyphs from a Nerd Font. Install one via
Homebrew:

```sh
brew install --cask font-meslo-lg-nerd-font
```

Then set your terminal's font to **MesloLGS Nerd Font** (or
**MesloLGM Nerd Font Mono**). In Ghostty, add to your config
(`~/.config/ghostty/config`):

```
font-family = MesloLGS Nerd Font Mono
font-size = 13
```

Other good Nerd Font options:

```sh
brew install --cask font-fira-code-nerd-font
brew install --cask font-jetbrains-mono-nerd-font
brew install --cask font-hack-nerd-font
```

If you don't install a Nerd Font, spyc still works — the powerline
separators will render as missing-glyph boxes. Toggle to mono mode
with **C** for a plain-text fallback that uses no special glyphs.

## Clipboard helper (Linux only)

The yank-to-clipboard features (`yf`, `yp`, `yP`, `ya`, and pager-side
yanks) need a helper binary to push text onto the system clipboard.
macOS uses the built-in `pbcopy`; Linux needs one of:

- `wl-copy` (Wayland; `sudo apt install wl-clipboard`)
- `xclip` (X11; `sudo apt install xclip`)
- `xsel` (X11; `sudo apt install xsel`)

spyc auto-detects the session — `wl-copy` when `$WAYLAND_DISPLAY` is
set, otherwise `xclip` → `xsel`. With none installed, yanks flash
`yank failed: no clipboard helper available — install xclip, xsel,
or wl-copy`.

Over SSH no helper is needed: the copy goes through your terminal, when it
allows that. `[clipboard] command` or `$SPYC_CLIPBOARD` names another helper.

## Claude Code (pane default)

The lower pane defaults to running `claude` (Claude Code CLI). Install
it if you haven't:

```sh
npm install -g @anthropic-ai/claude-code
```

Set `SPYC_PANE_CMD` to change the default pane command:

```sh
export SPYC_PANE_CMD="bash"
```

## MCP configuration

spyc runs an MCP server on a PID-scoped Unix domain socket
(`~/.local/state/spyc/mcp-<PID>.sock`) so Claude Code can query and
control the file manager. How it connects depends on whether your
Claude Code installation is managed by an organization or not.

### Unmanaged (personal) environments

No configuration is needed. The first time spyc launches an agent it asks,
once for that agent, whether to wire it in. Saying yes adds spyc's MCP entry
and status hooks to the agent's own configuration, for every project:

| Agent | MCP entry | Status hooks |
|---|---|---|
| Claude Code | its user-scope MCP servers (`claude mcp add-json -s user`) | `~/.claude/settings.json` |
| codex | `[mcp_servers.spyc]` in `$CODEX_HOME/config.toml` | `$CODEX_HOME/hooks.json` |
| agy | `~/.gemini/config/mcp_config.json` | `~/.gemini/config/hooks.json` |

Saying yes also wraps the `statusLine` in claude's `settings.json` and in agy's
`~/.gemini/antigravity-cli/settings.json`, to read the agent's numbers there: your
own status line still shows, and `--remove-agents` puts it back.

`$CLAUDE_CONFIG_DIR` and `$CODEX_HOME` move claude's and codex's files as
they do for the agents themselves. Nothing is written into your projects, so
there is nothing to add to `.gitignore`. codex asks you to approve spyc's hooks
once, in `/hooks`. `:hooks` in spyc changes an agent's answer later, and
`spyc --install-agents` / `--remove-agents` do it from the command line.

The entry spyc registers for Claude Code looks like this:

```json
{
  "command": "spyc",
  "args": ["--mcp"]
}
```

- **`command`** — a bare `spyc` when one is on `PATH`, as the status
  hooks name it, else the running binary's absolute path. A codex
  workspace policy can allow MCP servers by their exact command, and
  then disables an entry that names the same binary by its path.
- **`args`** — `--mcp` runs spyc in stdio MCP proxy mode. The agent
  spawns this process; it proxies JSON-RPC to the running instance's
  Unix socket.
- **No `env`** — the proxy connects to the socket named by the
  agent pane's `SPYC_MCP_SOCK`, which spyc sets when it launches the
  agent, so each agent reaches the spyc that launched it. (Codex's
  entry adds
  `env_vars = ["SPYC_MCP_SOCK", "SPYC_PANE_ID", "SPYC_JAR_SOCKET"]`,
  since codex passes an MCP server only the variables listed there.
  Once you have said yes to codex, spyc adds a name that is missing at
  each start, whether an older version left it out or you deleted it; a
  codex running by then reads it once restarted.) An agent spyc didn't
  launch gets a server with no tools.

spyc edits these files in place: your own settings and their order are kept
(but in codex's `config.toml`, one table's dotted keys with others between them
are put together), a symlinked file stays a link, and a file that won't parse is
left alone with the reason shown.

**Upgrading from a version before 2.2.** Older versions wrote the wiring into
each project an agent ran in, and 2.2 took it back out on first launch. If you
skipped 2.2, delete what's left by hand. In a project, spyc's part is:

| File | spyc's part |
|---|---|
| `.mcp.json`, `.agents/mcp_config.json` | the `spyc` entry under `mcpServers` |
| `.claude/settings.json` | hooks whose command runs `spyc --report-status` |
| `.codex/config.toml` | `[mcp_servers.spyc]`, and `[[hooks.*]]` handlers that run `spyc --report-status` |
| `.codex/hooks.json` | handlers that run `spyc --report-status` |
| `.agents/hooks.json` | the `spyc-status` set |

A codex project in a linked worktree had its hooks written in the main
checkout's `.codex/`. A codex copy matters most: codex runs every copy of a
hook, so a leftover one reports each event twice. spyc's state directory may
also hold `hook_consent.json`, `hook_owners.json`, `mcp_owners.json` and
`hook_leases.json`, which nothing reads any more.

**Before uninstalling spyc**, run `spyc --remove-agents`. The entries outlive
spyc otherwise, and an agent then reports an MCP server that fails to start.

Running jars outlive an uninstall too: a detached session and its tabs keep
running, and so does a tab a crash left behind. Before you uninstall,
`spyc --jars` lists them; `spyc shutdown` ends a session and its tabs, and
jars no spyc owns are ended from the pop-up a starting spyc shows for them
(`d`, then `Y`). spyc keeps a copy of each `spyc-jar` build it ran in
`jar-bin/` under its state directory (`$XDG_STATE_HOME/spyc`, else
`~/.local/state/spyc`), which stays until you remove it.

### Enterprise managed environments

In enterprise environments, Claude Code supports two system-wide
configuration files that IT can deploy to all machines. Both live in
the same directory:

| Platform   | Directory                                          |
|------------|----------------------------------------------------|
| macOS      | `/Library/Application Support/ClaudeCode/`         |
| Linux/WSL  | `/etc/claude-code/`                                |

#### `managed-mcp.json` — deploy MCP servers centrally

This file pushes MCP server entries to every Claude Code installation
on the machine, and takes exclusive control of Claude's MCP servers: spyc
then installs only Claude's status hooks. To include spyc alongside other
org-wide MCP servers:

```json
{
  "mcpServers": {
    "spyc": {
      "command": "/usr/local/bin/spyc",
      "args": ["--mcp"]
    }
  }
}
```

(In a managed deployment, IT typically installs the binary system-wide
to `/usr/local/bin` via `sudo make install PREFIX=/usr/local`.
For per-user installs, the path is `$HOME/.local/bin/spyc`.)

Note that the centrally deployed entry does **not** include
`env.SPYC_MCP_SOCK` (IT doesn't know the PID of each user's running
instance), and needs none: an agent launched from spyc's pane carries its
spyc's `SPYC_MCP_SOCK` in its env. A claude started outside spyc, in another
terminal, still starts `spyc --mcp` from the org's entry, and gets a server
with no tools.

#### `managed-settings.json` — control which servers are allowed

This file controls permissions and policies. spyc checks it before
registering Claude's MCP entry:

- **`deniedMcpServers`** — if `"spyc"` appears in the denylist,
  spyc doesn't register the entry, and says it's blocked.
- **`allowedMcpServers`** — if an allowlist is present, `"spyc"`
  must be included or configuration is blocked.
- If neither list mentions spyc, it is allowed by default.
- **`allowManagedHooksOnly`** — when `true`, spyc installs no hooks and no
  status line for claude, so its tabs get no status from them.

To allow spyc in a managed environment:

```json
{
  "allowedMcpServers": [
    { "serverName": "spyc" }
  ]
}
```

## Verifying the setup

Launch spyc and check:

1. **Powerline bar** — status line at the top should show coloured
   segments with arrow separators. If you see boxes instead of arrows,
   your font doesn't have powerline glyphs.
2. **Colours** — file listing should be colour-coded (blue dirs, green
   executables). If everything is white, your terminal may not support
   true-colour.
3. **Pane** — press `^\` (Ctrl+Backslash) to open the lower pane. It
   should spawn `claude` (or whatever `SPYC_PANE_CMD` is set to).
4. **MCP** — in the Claude pane, Claude should have access to spyc's
   MCP tools (`get_spyc_context`, `navigate_to`, etc.). Ask Claude
   "what file am I looking at?" to verify the connection.
5. **Ctrl+J** — in the pane with Claude, Ctrl+J should insert a
   newline for multi-line input.
