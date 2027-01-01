# Lua scripting — `~/.config/spyc/`

Part of [Configuring spyc](../../CONFIGURATION.md).

When a line in `.spycrc.toml` can't say what a key should do, write a small
script. spyc has a built-in Lua 5.4.

## Run a script from a key

Put `map z lua mymacro` in `~/.spycrc.toml`. The key then runs
`~/.config/spyc/lua/mymacro.lua`:

```lua
-- ~/.config/spyc/lua/mymacro.lua
local ctx = spyc.context()          -- { cwd, cursor_file, git_branch, picks, project_home, session_name, version, ... }
spyc.notify("on " .. ctx.cursor_file .. " @ " .. (ctx.git_branch or "no-branch"))
spyc.action("git_blame")
```

`spyc.action` takes the names in [Action names](keymap.md#action-names).

## Add keys, commands and events with `init.lua`

spyc runs `~/.config/spyc/init.lua` once when it starts. It runs it again when
you save the file, press `^R` or type `:lua reload`. The file gives spyc
functions to call later:

```lua
-- ~/.config/spyc/init.lua

-- bind a key
spyc.map("<F5>", function()
  local home = spyc.context().project_home
  if home then spyc.navigate(home) end
end)

-- add a ":" command
spyc.command("recent", function()
  local subjects = {}
  for _, c in ipairs(spyc.git_log{ limit = 5 }) do
    table.insert(subjects, c.subject)
  end
  spyc.notify(table.concat(subjects, " | "))
end)

-- answer an event
spyc.on("dir_changed", function(ev) spyc.warn("now in " .. ev.cwd) end)
spyc.on("agent_status", function(ev)
  if ev.state == "blocked" then spyc.notify("pane " .. ev.pane .. " needs you") end
end)
```

- `spyc.map` takes one key, written as in a `map` line.
- `spyc.command` adds a `:` command. `Tab` completes the commands you add. A
  built-in command keeps its name: yours can't replace it.
- `spyc.on` calls your function at one of the four events below.

Use calls such as `spyc.notify` and `spyc.navigate` only inside those functions.
spyc drops what the file asks for outside them. `:lua status` tells you how many
maps and commands the file added.

The events:

- `startup`: spyc has read `init.lua`.
- `dir_changed`: the directory is now `ev.cwd`.
- `project_changed`: the project home is now `ev.project_home`.
- `agent_status`: the agent in `ev.pane` is now `ev.state`, one of `working`,
  `blocked`, `done`, `error`, `waiting` or `idle`. `ev.pane` is a long id, not
  the tab's number.

An event happens once for each change. A change your function makes itself
doesn't call it again, so it can't loop. spyc skips an event that comes while a
script is running. Cursor moves and a pane's output have no event.

## The `spyc.*` API

- **Where you are:** `spyc.context()`, `spyc.cwd()`, `spyc.cursor()`. The
  context has the fields in the first example, and `filter`.
- **List the pane's tabs:** `spyc.tabs()` gives the project's tabs in their
  order, as they were when the script or the event began. Each is
  `{ number, name, agent, active }`. `name` is the tab's label as the divider
  has it. `agent` is `claude`, `codex`, `agy` or `zot`, also once that agent has
  ended, and `nil` in any other tab and in one on another host. `active` is true
  for the tab you are in. To change the order, use
  [`spyc.cmd("tab-order N")`](../features/pane.md#put-the-tabs-in-order).
- **Read files and git:** `spyc.worktrees()`, `spyc.git_status()`,
  `spyc.git_log{ limit = N }`, `spyc.read(path)`, `spyc.search_paths(query)` and
  `spyc.search_content(regex)`, which gives rows of `{ file, line, text }`. On a
  Mac, a search passes over what is in iCloud only, and the table's
  `not_on_this_mac` is then `{ files, folders }`, how many.
- **Change the view:** `spyc.navigate(path)`, `spyc.pick(...)`,
  `spyc.clear_picks()`, `spyc.filter(...)`, `spyc.report_status(state)`. A path from
  `~` or `/` is this machine's, also in `spyc.cmd("cd ~/src")` and while the list is
  [on another host](../features/pane.md#folders-on-a-host).
- **Do what a key does:** `spyc.action("<snake_case_name>")`, or with a count,
  `spyc.action("down", 3)`.
- **Run a command:** `spyc.cmd("<:command>")`.
- **Show a message:** `spyc.notify(msg)`, or `spyc.warn(msg)` for one that looks
  like an error. Each message takes the place of the one before it.

A script can't set a mark or jump to one. Use `spyc.navigate` with the path.

The script waits for each answer it reads. The git calls and searches cover the
root of the worktree the focused column is in, and searches leave out what
`.gitignore` names. `spyc.read` isn't limited to them: it takes any path. A
relative path starts at the current directory. A call that fails raises a Lua
error. One that finds nothing gives an empty table, as `spyc.git_status()` and
`spyc.git_log()` do in a folder with no git repository around it.

## Which files a script acts on

spyc does what a script asks for in order, once the script has ended. After
`spyc.navigate`, or an action that opens a folder (`enter_or_display`,
`enter_or_edit`), the rest waits until the folder is open.

A script acts on the files that were selected when it started. Once it moves the
cursor, picks or filters, it acts on what that gave. What you or an agent do
while it runs doesn't change which files the script acts on, and what the script
didn't move stays as you left it. A shell it starts (`start_shell`) opens in the
folder the script is in, though you have left it. A column that is in another
folder by then stays there, and shows none of the script's picks.

If you have gone to the other column by then:

- A script that begins by opening a folder opens it in the column you are in.
  After `spyc.navigate` it goes on from there. `enter_or_display` and
  `enter_or_edit` open the entry under your cursor, and spyc drops the rest.
- A folder it opens after another request opens in its own column, and spyc
  drops the rest.

If a pattern that a script picks by isn't valid, spyc picks nothing, says so and drops
the rest of what the script asked for. What was picked before stays picked.

spyc drops all of what the script asked for if:

- The column it started in has closed.
- It moves between columns, and one has opened or closed.
- You have gone to another project.
- spyc is detaching the session.

spyc tells you when it drops something.

A script ends when spyc does. So the first `^d` in a session, `:q` and `:upgrade`
ask first while one is running: `the Lua script mymacro is still running and would
be cut short`. A later `^d` only frees your terminal, and the script goes on.

A command that the script started with `os.execute` or `io.popen` doesn't end with it. spyc
leaves without waiting for it, and the question names it: `what it started may run on`.

## Stop a script, or turn Lua off

spyc keeps working while a script runs. After about a second it asks
`keep waiting? [y/N]`. Press `y` to let the script go on. Any other key stops
the script, and spyc does nothing it asked for. The question waits while an
editor, the `D` pager or a running `!` command has the keyboard. spyc stops
every script after 30 seconds.

Scripts run only from `~/.config/spyc/`. A project's `.spycrc.toml` can't run
Lua.

To turn Lua off, type `:lua off`, or start spyc with `--no-lua`. `:lua on` turns
it on again and runs `init.lua`.

The design is in [LUA_SCRIPTING_PLAN.md](../archive/LUA_SCRIPTING_PLAN.md).
