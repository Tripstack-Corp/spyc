# Installing spyc

The shortest way, on macOS or Linux, is with [Homebrew](https://brew.sh):

```sh
brew install Tripstack-Corp/tap/spyc
spyc
```

That's enough to look around. For the rest you want a
[font with the right symbols](#terminal-and-font) and a
[coding agent](#coding-agent). Then [check that it all works](#check-that-it-works).

spyc runs on:

- **macOS 13 (Ventura) or later**, on Apple silicon (`aarch64`). Intel Macs aren't
  supported.
- **Linux**, on `x86_64` and `aarch64`. The binaries are static, so they run on
  any distribution, whatever its glibc.
- **Windows, through WSL.** Inside a WSL2 distribution, spyc works as it does on
  any other Linux, with one difference. Windows can end a
  [detached session](docs/features/projects.md#detaching-and-attaching) when its
  last terminal closes. spyc doesn't run on Windows itself, and
  [ROADMAP.md](ROADMAP.md#non-goals) says why.

## Homebrew (macOS and Linux)

```sh
brew install Tripstack-Corp/tap/spyc
```

This installs the latest signed release for your platform. `brew upgrade spyc`
gets a newer one. It includes what spyc puts on a
[remote host](docs/features/pane.md#remote-hosts) of another system.

On an Intel Mac, Homebrew installs the last 2.x release and stays on it. spyc has
no Intel build from 3.0 on.

## Debian and Ubuntu (apt)

spyc has a signed apt repository. Add it once, then install spyc like any other
package:

```sh
sudo install -d -m 0755 /etc/apt/keyrings
curl -fsSL https://tripstack-corp.github.io/spyc/KEY.gpg \
  | sudo tee /etc/apt/keyrings/spyc.asc >/dev/null
echo "deb [signed-by=/etc/apt/keyrings/spyc.asc] https://tripstack-corp.github.io/spyc ./" \
  | sudo tee /etc/apt/sources.list.d/spyc.list >/dev/null
sudo apt update
sudo apt install spyc
```

From then on, `sudo apt upgrade` brings new releases. There are packages for
`amd64` and `arm64`.

To open tabs on a [remote host](docs/features/pane.md#remote-hosts) whose system or
processor is another than this machine's, install one more package. It holds the
programs spyc puts there, and a server that is only such a host doesn't need it:

```sh
sudo apt install spyc-targets
```

## Pre-built binary (any platform)

1. From the [Releases page](https://github.com/Tripstack-Corp/spyc/releases),
   download `SHA256SUMS`, `SHA256SUMS.cosign.bundle` and the tarball for your
   platform:

   - `spyc-<tag>-macos-aarch64.tar.gz`: a Mac with Apple silicon
   - `spyc-<tag>-linux-x86_64.tar.gz`: Linux, static (musl)
   - `spyc-<tag>-linux-aarch64.tar.gz`: Linux, static (musl)

2. Check what you downloaded. The first command compares checksums. The other two
   check signatures, and need `gh` and `cosign`:

   ```sh
   sha256sum -c SHA256SUMS --ignore-missing        # checksum
   gh attestation verify spyc-<tag>-<platform>.tar.gz --repo Tripstack-Corp/spyc
   cosign verify-blob SHA256SUMS \
     --bundle SHA256SUMS.cosign.bundle \
     --certificate-identity-regexp '^https://github.com/Tripstack-Corp/spyc/' \
     --certificate-oidc-issuer https://token.actions.githubusercontent.com
   ```

   On a Mac without `sha256sum`, use `shasum -a 256` in its place.

3. Unpack the tarball and install what it holds. To upgrade, do the same again:

   ```sh
   mkdir spyc-<tag>
   tar xzf spyc-<tag>-<platform>.tar.gz -C spyc-<tag>
   cd spyc-<tag>
   mkdir -p ~/.local/bin ~/.local/lib/spyc
   rm -rf ~/.local/lib/spyc/targets
   install -m 755 spyc spyc-jar ~/.local/bin/
   cp -R lib/spyc/targets ~/.local/lib/spyc/
   ```

Keep `spyc` and `spyc-jar` in the same directory. spyc runs each tab's program in
a `spyc-jar`, and looks for it beside itself.

`lib/spyc/targets` holds spyc's programs for the other systems, which it puts on a
[remote host](docs/features/pane.md#remote-hosts). spyc looks for it beside the
directory it is in: a spyc in `/usr/local/bin` looks in `/usr/local/lib/spyc/targets`.
You can leave it out if you use no such host. An older release's are no use there:
spyc puts only its own build's programs on a host, and says so when it finds others.

That directory has to be on your `PATH`. If your shell doesn't find `spyc`, add this
to its startup file, which on macOS is `~/.zshrc` (or `~/.bash_profile`):

```sh
export PATH="$HOME/.local/bin:$PATH"
```

The licences of everything built into spyc are in `THIRD-PARTY-LICENSES`, in the same
tarball. `spyc --licenses` prints them too.

## Cargo (crates.io)

If you have Rust 1.100 or later and a C compiler, Cargo builds spyc from
[crates.io](https://crates.io/crates/spyc):

```sh
cargo install spyc
```

The C compiler is for Lua, spyc's scripting engine, which is built from source.
The pre-built binaries above are faster to install. On Linux they also avoid
[a rare crash](#a-crash-in-a-spyc-built-by-cargo).

A spyc built by Cargo has no programs for a
[remote host](docs/features/pane.md#remote-hosts) of another system or processor. It
says `this spyc has no build for` that system, and starts nothing there. For such
a host, install spyc in one of the ways above. It doesn't hold the licences either:
`spyc --licenses` says where they are.

## Build from source

To work on spyc, or to run changes that aren't released yet, see
[BUILD.md](BUILD.md). It covers the Rust toolchain, `make install` and
cross-compilation. `make install` puts spyc in `~/.local/bin`, which has to be on
your [`PATH`](#pre-built-binary-any-platform).

Homebrew can also build the tip of `main` for you:

```sh
brew install --HEAD Tripstack-Corp/tap/spyc
```

## Terminal and font

spyc looks best in a terminal with true colour (24-bit) and a Nerd Font, a font
with extra symbols. On macOS we recommend **iTerm2**, the terminal spyc is tested
in most:

```sh
brew install --cask iterm2
```

It has true colour, shows Nerd Font symbols and lets spyc hide the mouse pointer
(`XTSMPOINTER`). WezTerm, Kitty, Alacritty and Ghostty work well too. Terminal.app,
which comes with macOS, has true colour and its own arrows for the status bar from
macOS 26 on. An older one needs a patched font for the arrows.

The status bar draws its arrows with a Nerd Font. Homebrew can install one:

```sh
brew install --cask font-meslo-lg-nerd-font
```

Then set your terminal's font to **MesloLGS Nerd Font** (or
**MesloLGM Nerd Font Mono**). For Ghostty, that goes in `~/.config/ghostty/config`:

```
font-family = MesloLGS Nerd Font Mono
font-size = 13
```

Other good ones:

```sh
brew install --cask font-fira-code-nerd-font
brew install --cask font-jetbrains-mono-nerd-font
brew install --cask font-hack-nerd-font
```

spyc works without a Nerd Font, but shows boxes in place of the arrows. Press `C`
for plain text with no special symbols and no colours.

## Coding agent

A new tab in the pane, the terminal in the bottom part of the screen, runs
`claude` (Claude Code) unless you say otherwise. To install it:

```sh
npm install -g @anthropic-ai/claude-code
```

To have spyc offer another command, set `SPYC_PANE_CMD`:

```sh
export SPYC_PANE_CMD="bash"
```

`[pane] default_command` in `.spycrc.toml` does the same. If you set both, the
variable wins.

## Check that it works

Start `spyc` in a project, and look at each of these:

1. **Status bar.** The line at the top has coloured segments, with arrows between
   them. If you see boxes, your font lacks the symbols.
2. **Colours.** In the file list, directories are blue and executables green. If
   everything is white, your terminal may not support true colour. Try
   `spyc --color 256`.
3. **Pane.** Press `^a c` (Ctrl and `a`, then `c`) and `Enter`. A tab opens and
   runs `claude`, or what `SPYC_PANE_CMD` names. `^\` (Ctrl and backslash) hides
   the pane and shows it again.
4. **MCP.** The first time, spyc asks whether to give Claude its tools. Press `y`.
   Claude finds new tools only as it starts, so spyc then says to restart it.
   Press `^a R`, then `y`. Then ask it "What file am I looking at?" It answers
   with spyc's tools, such as `get_spyc_context` and `navigate_to`.
5. **New line.** In Claude's tab, `Ctrl+J` starts a new line without sending.

## Clipboard helper (Linux only)

Some keys copy text to the system clipboard: `yf`, `yp`, `yP`, `ya` and the `y`
keys in the pager. macOS has `pbcopy` for that. On Linux, install one of these:

- `wl-copy`, for Wayland: `sudo apt install wl-clipboard`
- `xclip`, for X11: `sudo apt install xclip`
- `xsel`, for X11: `sudo apt install xsel`

spyc finds the helper itself. It tries `wl-copy` if `$WAYLAND_DISPLAY` is set.
Then, if `$DISPLAY` is set, it tries `xclip` and then `xsel`. If it finds none, it
says `no clipboard helper available — install xclip, xsel, or wl-copy`.

Over SSH you don't need a helper. The copy goes through your terminal, if the
terminal allows that. To use another command, set `[clipboard] command` or
`$SPYC_CLIPBOARD`.

## MCP configuration

MCP, the Model Context Protocol, is the way an agent asks a program for things. spyc
runs an MCP server, so that agents can see what you see and drive spyc. On your own
machine there is nothing to configure.

The first time you start an agent in spyc, it asks whether to connect that agent. If
you say yes, spyc adds two things to the agent's own configuration, for every
project. One is its MCP entry. The other is its status hooks, commands the agent
runs to report its state. An agent that is already running has spyc's tools once it
restarts. spyc says so when you go to its tab, and `^a R` there restarts it.

| Agent | MCP entry | Status hooks |
|---|---|---|
| Claude Code | its user-scope MCP servers (`claude mcp add-json -s user`) | `~/.claude/settings.json` |
| codex | `[mcp_servers.spyc]` in `$CODEX_HOME/config.toml` | `$CODEX_HOME/hooks.json` |
| agy | `~/.gemini/config/mcp_config.json` | `~/.gemini/config/hooks.json` |

- **Status line.** spyc also wraps the `statusLine` in claude's `settings.json` and
  in agy's `~/.gemini/antigravity-cli/settings.json`, to read the agent's numbers
  there. Your own status line still shows.
- **Other locations.** If you set `$CLAUDE_CONFIG_DIR` or `$CODEX_HOME`, spyc uses
  them as the agents do. Without `$CODEX_HOME`, codex's files are in `~/.codex`.
- **codex** asks you once to approve spyc's hooks, in `/hooks`.
- **Your projects** aren't touched, so there is nothing to add to `.gitignore`.

To change your answer, use `:hooks` in spyc, or `spyc --install-agents` and
`spyc --remove-agents` in a shell.

spyc edits these files in place, and keeps your settings and their order. There is
one exception: in codex's `config.toml`, if one table's dotted keys have others
between them, spyc puts them together. A file that is a symlink stays one. If a file
won't parse, spyc leaves it alone and says why.

### The MCP entry

The entry spyc registers for Claude Code looks like this:

```json
{
  "command": "spyc",
  "args": ["--mcp"]
}
```

- **`command`** is a bare `spyc` if there is one on your `PATH`, and otherwise the
  full path of the spyc that is running. The status hooks use the same name. This
  matters if a codex workspace policy allows MCP servers by their exact command: it
  disables an entry that names the same binary by its path.
- **`args`** has `--mcp`, which makes spyc a small go-between (a stdio proxy). The
  agent starts it, and it passes the agent's requests to the spyc you're running,
  over a Unix socket: `mcp-<PID>.sock` in spyc's
  [state directory](#uninstall).
- **There is no `env`.** spyc sets variables in each tab, such as `SPYC_MCP_SOCK`.
  The proxy reads them to find the spyc that has the agent's tab. An agent that spyc
  didn't start gets a server with no tools.

codex passes an MCP server only the variables that its entry lists, so codex's entry
also has `env_vars = ["SPYC_MCP_SOCK", "SPYC_PANE_ID", "SPYC_JAR_SOCKET"]`. Once
you've said yes to codex, spyc adds any of these that is missing each time it starts.
A codex that is already running reads the change after a restart.

### If your organization manages Claude Code

An IT team can put two files on every machine, both in the same directory:

| Platform   | Directory                                          |
|------------|----------------------------------------------------|
| macOS      | `/Library/Application Support/ClaudeCode/`         |
| Linux/WSL  | `/etc/claude-code/`                                |

**`managed-mcp.json`** sets the MCP servers for every Claude Code on the machine,
and nothing else can add one. spyc then installs only Claude's status hooks. To
include spyc, add it beside your other servers:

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

- That path is where `sudo make install PREFIX=/usr/local` puts spyc for everyone.
  Where each user installs it, the path is `$HOME/.local/bin/spyc`.
- The entry needs no `SPYC_MCP_SOCK`. A Claude that you start in spyc has it
  already. One that you start in another terminal still runs `spyc --mcp`, and gets
  a server with no tools.

**`managed-settings.json`** says what is allowed. spyc reads it before it registers
Claude's MCP entry:

- **`deniedMcpServers`**: if `"spyc"` is in this list, spyc doesn't register the
  entry, and says that it's blocked.
- **`allowedMcpServers`**: if there is such a list, `"spyc"` has to be in it.
  Otherwise the entry is blocked too.
- **`allowManagedHooksOnly`**: if this is `true`, spyc installs no hooks and no
  status line for claude. Its tabs then get no status from them.

If neither list rules spyc out, it is allowed. To allow it by name:

```json
{
  "allowedMcpServers": [
    { "serverName": "spyc" }
  ]
}
```

## Uninstall

1. **End what still runs.** Each tab's program runs in a jar, a small process that
   goes on without spyc. So a detached session and its tabs outlive an uninstall, and
   so does a tab that a crash left behind. `spyc --jars` lists them. `spyc shutdown`
   ends a session and its tabs. If a jar belongs to no spyc, start spyc: a pop-up
   offers it, and `d` then `Y` ends it.
2. **Run `spyc --remove-agents`.** It takes spyc's part out of each agent's
   configuration and puts your own status line back. Otherwise the agents report an
   MCP server that fails to start.
3. **Remove spyc** the way you installed it, such as with `brew uninstall spyc` or
   `sudo apt remove spyc spyc-targets`. If you unpacked a tarball, delete
   `~/.local/bin/spyc`, `~/.local/bin/spyc-jar` and `~/.local/lib/spyc`.
4. **Delete the copies of `spyc-jar`** in `jar-bin/`, in spyc's state directory.
   That directory is `$XDG_STATE_HOME/spyc`, or `~/.local/state/spyc` if the
   variable isn't set. It also holds your saved sessions and the graveyard.

## Rare cases

### Release candidates

Homebrew and apt have stable releases only. A release candidate (`vN.M.P-rc.K`) is a
pre-release on GitHub. Take its [tarball](#pre-built-binary-any-platform), or run
`cargo install spyc --version N.M.P-rc.K`.

### A crash in a spyc built by Cargo

On Linux, a spyc built by `cargo install` can crash when it reads several
repositories at once. This needs a path in your git configuration that names a user,
such as `~alex/gitconfig`. It is most likely on a distribution that uses musl, such
as Alpine, or with many submodules
([#1456](https://github.com/Tripstack-Corp/spyc/issues/1456)).

The pre-built binaries don't have this crash. The next release of gix, the library
spyc reads git with, brings the fix to Cargo builds. Until then, use a pre-built
binary, or write the path with `~/` or in full.

### Upgrading from a version before 2.2

Older versions wrote their configuration into each project an agent ran in. Version
2.2 took it out again the first time it ran, except from files that git tracks. If
you skipped 2.2, or git tracks one of these files, delete what is left by hand. In a
project, spyc's part is:

| File | spyc's part |
|---|---|
| `.mcp.json`, `.agents/mcp_config.json` | the `spyc` entry under `mcpServers` |
| `.claude/settings.json` | hooks whose command runs `spyc --report-status` |
| `.codex/config.toml` | `[mcp_servers.spyc]`, and `[[hooks.*]]` handlers that run `spyc --report-status` |
| `.codex/hooks.json` | handlers that run `spyc --report-status` |
| `.agents/hooks.json` | the `spyc-status` set |

Look for codex's files first. codex runs every copy of a hook, so one left behind
reports each event twice. For a codex project in a linked worktree, the hooks are in
the main checkout's `.codex/`.

spyc's [state directory](#uninstall) may also hold `hook_consent.json`,
`hook_owners.json`, `mcp_owners.json` and `hook_leases.json`. Nothing reads them any
more.
