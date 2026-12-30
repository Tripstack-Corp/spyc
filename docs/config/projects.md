# Per-project files — `~/.config/spyc/projects/`

Part of [Configuring spyc](../../CONFIGURATION.md).

You can give each project settings of its own, such as a colour or the tabs it
starts with. They go in a file of yours, beside the rest of spyc's config and
never in the project's own directory:

```
~/.config/spyc/projects/<name>.toml        # $XDG_CONFIG_HOME/spyc/projects/ when that is set
```

```toml
home = "~/src/spyc"          # the project this file configures

[pane]
tabs = ["claude", "zsh"]     # this project's startup tabs

[colors]
dir = "#88c0d0"              # tint each project, so a glance says which one
```

A project needs no file, and `Space n` on a directory never makes one.

## Make or change a project's file

Type `:project config`. spyc opens the file in your editor, as `V` does: above
the pane, so the agents stay in view. It reads the file again when you save it.

If the project has no file, spyc first makes `<name>.toml`, named for the
project, with `home` filled in. The project uses it from then on. If another
project's file has that name, spyc adds `-2` to the name.

spyc never writes over a file. If one of that name is already for this project,
or has no usable `home`, spyc opens it as it is.

For a directory called `config`, type `:project ./config`.

## Name a project

The file's name is the project's name. `work.toml` calls its project `work` in
the status bar, `Space j`, notifications, the terminal title and the `-r`
picker. With no file, a project is named for its directory.

To rename the project in view, type `:project name <name>`. spyc renames its
file to `<name>.toml` and keeps the settings in it. If there is no file, spyc
makes one that holds only `home`. The new name shows at once. `:project name`
alone tells you the name.

A name can have spaces, as in `:project name General Work`. It can't have a `/`
or start with a `.`. spyc also refuses when:

- another file already has the name;
- two files are for this project. Remove one first.

While an editor (`V`) is open in the project, spyc refuses `:project config`. If
the project has a file, it refuses `:project name` too, since the editor may
hold the file. A file over 64 MB that you opened with `D` counts as an editor
here, since `$PAGER` shows it.

## Which project a file is for

The file's `home` decides which project it is for, not its name. `home` is the
directory that is its project home (`PROJECT_HOME`), or its start directory if
it has none. It must be an absolute path or start with `~`, your home directory.

- **Two files with the same `home`:** the first by name applies. spyc warns you
  and names them.
- **A `home` that no longer exists,** such as a worktree you removed: spyc skips
  the file without a word.
- **A file with no usable `home`,** such as one where you typed `hmoe`: spyc skips
  it and warns you in the project whose folder has the file's name. The repo's file
  can't turn off the question before a delete there until you mend yours.
- **A file that isn't TOML, or that spyc can't read:** see
  [If your own file is broken](#if-your-own-file-is-broken).

## Which setting wins

A project's settings come from three files. Each file overrides the one before
it, one setting at a time:

1. `~/.spycrc.toml`, your defaults;
2. `<start dir>/.spycrc.toml`, if the repo has one;
3. the project's file.

A mistake in one setting or key binding costs you only that one, and spyc warns
you: see [If a file has a mistake](../../CONFIGURATION.md#if-a-file-has-a-mistake).

If spyc can't load the repo's file at all, because it isn't TOML or is a link to a
file that isn't there, it skips all of it and warns you. The other two still apply. As the file may have said that agents don't
[read the project's board](../features/projects.md#agents-read-each-others-posts), none does
until you mend it, unless this project's own file says `agents_read = true`.

If it can't load one of your own two files, it uses none of the three and names
the mistake. When it is starting, you get spyc's defaults. When it is already
running, it keeps the settings it had, except that it may
[ask before a delete again](#if-your-own-file-is-broken).

Three settings work differently:

- **Key bindings** add up. When two files bind one key, the later file wins.
- **Startup tabs** come from the last file that lists any. When that is the
  project's file, they open without asking you to approve them.
- **`[[ignore_masks]]`** add up, so a project's file can't turn off a group that
  your `~/.spycrc.toml` turned on.

### If your own file is broken

One wrong word, such as `confirm = True`, and a file isn't TOML any more. The
repo's settings never win over such a file of yours. What spyc does depends on
which project the file is for:

- **This project:** spyc uses none of the three files, as above. The file is for
  this project if its `home` says so. spyc can still read `home` if that line is
  right, is the only one and comes before the first `[section]`. If it can't, the
  file is for the project whose folder has the file's name. So is a link of that
  name that leads nowhere, such as one to dotfiles on a disk that isn't there.
- **Another project,** by its `home`: nothing changes here.
- **spyc can't tell:** your `~/.spycrc.toml` and the repo's file apply, but the
  repo can't turn off the question before a delete (`[delete] confirm = false`).
  A `config:` message names the broken file. If spyc can't list the `projects`
  folder at all, it says the same of `projects/*.toml`. So it does of a
  `~/.spycrc.toml` that it can't get at, such as a link that leads nowhere.

If a second file is for this project and has no such mistake, spyc uses that one.
The repo still can't turn off the question until you mend the broken file.

As long as a broken file of yours is or may be for this project, no agent can
[read the project's board](../features/projects.md#agents-read-each-others-posts), as the
file may be where you turned that off.

When a file of yours breaks while spyc is running, spyc asks before a delete again if:

- the repo's file had turned the question off; or
- the broken file is for this project, or may be.

If the question was off until then, a `config error` message says `deletes ask again`. If
you turned it off yourself, in `~/.spycrc.toml` or in this project's file, it stays off as
long as spyc can read that file. Once you mend the broken file, spyc goes by your files as before.

While spyc is running, this project's file also counts as broken if you edit it so that its
`home` is missing, isn't an absolute path or isn't there. To stop using the file, delete it.

spyc skips a file whose name starts with `.#` or `._`: Emacs and macOS put those beside
yours.

`:project config` opens the broken file. `:project name` refuses until you mend it.

An `agent_hud` that is no mode makes a file of yours count as broken too. The strip would
otherwise show if you mistyped `off`.

Any other value of the wrong type costs you only that setting, and doesn't put the repo's in
force. If you write `confirm = "true"` in this project's file and the repo says
`confirm = false`, neither counts, and spyc goes by `~/.spycrc.toml` or else by its default.
The repo's does count if you mistype the name of a setting, and so do its startup tabs, once
you approve them, if yours have a mistake.

## What the file may set

The file is yours, so spyc trusts it as it does `~/.spycrc.toml`. Key bindings
that run commands, `[prompts]`, `[clipboard] command` and startup tabs all work.
You can set everything here except `codex_mcp`, which affects every project and
is read from `~/.spycrc.toml` alone.

A repo's `.spycrc.toml` is someone else's text, so spyc takes less from it:

- It ignores those bindings, prompts and clipboard commands, `agent_hud` (the
  [agent strip](agent-hud.md)) and `[remote.hosts]` ([remote hosts](remote.md)).
- It opens the repo's startup tabs only once you approve them, and none of them
  if one has a `host`.

spyc ignores a `home` setting in any other file, and warns you.

## When spyc reads it

- When a project opens (`Space n`, `spyc -r`).
- When you edit any file in `~/.config/spyc/projects/`, or press `^R`.
- When the project moves to another directory, by `Space P`, `:project <path>`,
  `:project clear`, `gS` or `-r`. spyc then reads the file for the new place.

An edit of any config file, `~/.spycrc.toml` too, counts once the file has stayed the
same for a quarter of a second. So you don't lose your settings when an editor empties
the file or moves it away as it saves. A file that you delete or leave empty counts the
same way. `^R` reads at once.
