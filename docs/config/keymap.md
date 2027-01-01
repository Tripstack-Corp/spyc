# Keymap — the `keymap` DSL

Part of [Configuring spyc](../../CONFIGURATION.md).

You can make a key do something else, or give a key to something that has none.
Each line in the `keymap = [ ... ]` list of your `~/.spycrc.toml` binds one key:

```toml
keymap = [
  "map f unix file %",             # `file` on the cursor/selection
  "map ^P unix ps aux",
  "map H patternpick =*.hpp",
  "map A command activity",        # toggle the activity monitor
  "map ^Y command graveyard",      # recover soft-deleted files
  "map z lua mymacro",             # ~/.config/spyc/lua/mymacro.lua
  "map <F7> git_blame",            # any action by name
  "map <F8> harpoon_jump =2",      # one with a parameter
  "unmap q",                       # silence the reserved macro key
]
```

Two of these keys do something already, so binding them turns that off: `H`
starts the harpoon keys, and `z` empties the inventory.

## What a line can say

| Form | What the key does |
|------|------|
| `map <KEY> unix <command...>` | runs a shell command; `%` is the selection |
| `map <KEY> command <:cmd...>` | runs a `:` command, such as `graveyard` |
| `map <KEY> lua <name>` | runs [the script](lua.md) `~/.config/spyc/lua/<name>.lua` |
| `map <KEY> prompt <name>` | types the [`[prompts]`](../../CONFIGURATION.md#prompt-templates--prompts) template `<name>` into the active pane tab |
| `map <KEY> patternpick =<glob>` | picks the files that match a glob |
| `map <KEY> jump =<path>` | takes the file list to a directory |
| `map <KEY> <action>` | does an action, by its [name](#action-names) |
| `map <KEY> <action> =<value>` | does an action that needs a value, as in `harpoon_jump =3` |
| `unmap <KEY>` | does nothing; the same as `map <KEY> noop` |

`<KEY>` is one character (`f`), Ctrl with a key (`^P`) or a key with a name
(`<F2>`). You can't bind a chord, two or more keys in a row, here or with
`spyc.map` in `init.lua`.

If spyc can't read a line, it leaves that one out and keeps the others. A
message names it by the file and its line there, and says what is wrong:
`~/.spycrc.toml:12: keymap line skipped`.

When two lines bind one key, the later line wins. So a `map` after an `unmap`
binds the key again.

If you bind or `unmap` a key that starts a chord, such as `g`, `y` or `H`, you
lose all of its chords. Binding any other key leaves the chords that end in it
alone: `map f unix file %` doesn't change `gf`.

In a list [on another host](../features/pane.md#folders-on-a-host), a `jump` line still
goes to `~` or a whole path on this machine, unless it names a host. A `command` line
does what it does when you type it, so `map h command cd ~/src` goes to the host's
folder there, and `cd :~/src` always to this machine's.

## Commands with no key

Some features have a `:` command and no key: the graveyard (`:graveyard`), the
activity monitor (`:activity`), `:filetype` and `:chmod`. Bind the ones you use
with a `command` line. `spyc --print-config` has examples for the first two.

## What only your own files can bind

These work only in `~/.spycrc.toml` and in your [per-project files](projects.md)
under `~/.config/spyc/projects/`, never in a repo's `.spycrc.toml`:

- `unix`, `command`, `lua`, `jump` and `prompt`;
- the actions marked "your own files only" in the table below.

A repo's file that binds one gets a `config:` warning that names its keys.

## `^a` and `^w` in the pane

spyc keeps `^a` and `^w` for its pane keys, so a program in the pane doesn't get
them. A `map` or `unmap` of `^w` changes what spyc does with it, not who gets
it. To send one to a shell or an agent:

- `^a ↓` sends `^a`, which goes to the start of the line in many shells.
- `^w ^w` or `^w ↓` sends `^w`, which deletes the word before the cursor.
- With `ctrl_w_prefix = false` under `[pane]`, `^w` goes to the program as you
  type it while the pane has the keyboard. `^a` still starts the pane keys. In
  the file list, `^w` still starts them.

Inside tmux, choose a prefix for tmux other than `^a`. Also set
`set -s escape-time 0`, so that keys arrive at once.

## Action names

`map <KEY> <name>` binds any of these. Those with `=N`, `=LETTER` or `=MODE`
need that value. `spyc.action` in a [Lua script](lua.md#the-spyc-api) takes the
same names, except `set_mark` and `jump_mark`. It can't give a value, so
`harpoon_jump` there goes to slot 1. Older short names, such as `pick` and
`search`, still work.

| Name | What it does |
|------|------|
| `up` | move up |
| `down` | move down |
| `left` | move left |
| `right` | move right |
| `page_up` | page up |
| `page_down` | page down |
| `goto_first` | go to the top of the column |
| `goto_last` | go to the bottom of the column |
| `jump_next_git_change` | go to the next entry with git changes |
| `jump_prev_git_change` | go to the previous entry with git changes |
| `jump_next_pick` | go to the next pick |
| `jump_prev_pick` | go to the previous pick |
| `enter_or_display` | open the directory, or the file in the pager |
| `enter_or_edit` | open the directory, or the file in your editor on the whole screen |
| `execute_entry` | run the executable, with its output in the pager |
| `climb` | go up to the parent directory |
| `home` | go to your home directory |
| `toggle_pick` | pick the entry, or unpick it |
| `pick_pattern_prompt` | pick by a pattern you type |
| `pick_toggle_all` | pick all, or none |
| `take` | copy into the inventory |
| `untake` | in the file list, remove the entry from the inventory |
| `drop` | in the file list, put the inventory's files here; in the inventory, remove the entry |
| `toggle_inventory_view` | show or hide the inventory |
| `empty_inventory` | empty the inventory |
| `yank_prompt` | copy what the pane shows to the clipboard |
| `yank_last_prompt` | copy the last prompt you typed to the clipboard |
| `yank_scrollback` | copy the pane's scrollback, up to 10,000 lines, to the clipboard |
| `yank_paths` | copy the path of the entry under the cursor, or of the picks, to the clipboard |
| `yank_dir` | copy the path of the column's directory to the clipboard |
| `toggle_mask =N` | turn ignore mask `N` on or off (1 or 2) |
| `limit_prompt` | filter the file list (a glob, `!` for picks, empty to clear) |
| `command_prompt` | open the `:` line |
| `shell_captured_prompt` | run a shell command, with its output in the pager |
| `shell_foreground_prompt` | run a shell command on the whole screen |
| `start_shell` | start a shell |
| `chmod_add =MODE` | add a permission to the selection: `MODE` is `w` or `x` |
| `search_prompt` | search |
| `search_next` | next match |
| `search_prev` | previous match |
| `jump_prompt` | go to a path you type |
| `copy_prompt` | copy, asking where |
| `move_prompt` | move, asking where |
| `remove_prompt` | remove, asking first |
| `make_dir_prompt` | make a directory, asking its name |
| `new_file_prompt` | make a file in your editor, asking its name |
| `long_list` | long listing; for one directory, the sizes beneath it, except in an archive |
| `file_type` | say what type the file is |
| `sort_cycle` | change the sort: name, size, time, extension |
| `set_mark =LETTER` | set mark `LETTER` (a to z) |
| `jump_mark =LETTER` | go to mark `LETTER` |
| `jump_prev_dir` | go to the previous directory |
| `jump_start_dir` | go to the start directory |
| `jump_project_home` | go to the project home |
| `jump_worktree_root` | go to the root of the focused column's worktree or repo |
| `set_project_home_here` | make the current directory the project home |
| `project_open` | open a directory as a project (`Space n`) |
| `project_close` | close the project in view (`Space x`) |
| `project_list` | list the open projects, to go to one (`Space j`) |
| `project_attention` | go to the agent that needs you, in any project (`Space !`, `^a !`) |
| `agent_board` | list every agent in every open project, and why each needs you (`Space b`) |
| `remote_hosts` | list the remote hosts, this project's first (`Space h`) |
| `project_last` | go to the project you were in last (`Space Space`) |
| `project_next` | go to the next open project; after the last comes the first (`Space ]`) |
| `project_prev` | go to the previous open project; before the first comes the last (`Space [`) |
| `project_by_index =N` | go to open project `N` (1 to 9; `Space 1`..`Space 9`) |
| `set_start_dir_here` | make the current directory the start directory |
| `edit_in_pane` | open the editor above the pane |
| `display_in_pane` | open the file in the pager, above the pane; in `$PAGER` if it is over 64 MB |
| `date` | show the date |
| `version` | show the version |
| `show_memory` | show session info |
| `color_toggle` | turn the colours on or off |
| `set_env_prompt` | set an environment variable |
| `toggle_activity` | show or hide the activity monitor |
| `help` | show help |
| `about` | show the about page |
| `reload_config` | read the config again |
| `toggle_pane` | show or hide the pane |
| `resume_pane` | open the pane with `claude --resume` |
| `pane_focus_down` | give the keyboard to the pane |
| `pane_focus_up` | give the keyboard to the file list |
| `pane_send_selection` | send the selection to the pane (your own files only) |
| `pane_send_prefix` | send a literal `^a` to the pane (your own files only) |
| `pane_send_esc` | send a plain `Esc` to the pane (your own files only) |
| `pane_send_ctrl_w` | send a literal `^w` to the pane (your own files only) |
| `pane_grow` | make the pane taller, or the focused column wider |
| `pane_shrink` | make the pane shorter, or the focused column narrower |
| `toggle_pane_zoom` | zoom what has the keyboard, the pane or a column, and back |
| `pane_scroll_enter` | scroll the pane's history |
| `pane_scroll_save` | save the pane's scrollback |
| `pane_new_tab` | open a new pane tab |
| `pane_new_tab_ask_cwd` | open a new pane tab, asking for its directory |
| `pane_close_tab` | close the pane tab |
| `pane_tab_by_index =N` | go to pane tab `N` (1 to 9) |
| `pane_next_tab` | go to the next pane tab |
| `pane_prev_tab` | go to the previous pane tab |
| `pane_last_tab` | go to the pane tab you were in last |
| `pane_tab_move_left` | move the pane tab one place left |
| `pane_tab_move_right` | move the pane tab one place right |
| `pane_rename_tab` | rename the pane tab |
| `pane_restart_tab` | restart the pane tab's program |
| `pane_fork_tab` | fork the pane tab's conversation |
| `pane_toggle_suspend` | suspend the pane tab, or resume it |
| `pane_to_task` | move the pane tab to the background tasks |
| `pane_info` | show what the active tab runs (`:pane-info`) |
| `pane_start_held` | start the project's tabs that a restore left unstarted or ended (`:start-held`) |
| `pane_pipe_content` | send the file's contents to the pane (your own files only) |
| `pane_pipe_inventory` | send the contents of the inventory's files to the pane (your own files only) |
| `pane_send_held` | send the lines that spyc holds for a shell (your own files only) |
| `pane_drop_held` | drop the lines that spyc holds for a shell |
| `vsplit_toggle` | open or close the vertical split |
| `vsplit_reopen` | open what you closed last on the right again, a preview or a second file list |
| `vsplit_toggle_height` | make the vertical split full height, or only above the pane |
| `vsplit_focus_left` | go to the left column (`a`) |
| `vsplit_focus_right` | go to the right column (`b`) |
| `toggle_dim` | dim what lacks the keyboard, or stop dimming it |
| `open_second_commander` | open a second file list, column `b` |
| `close_second_commander` | close column `b` |
| `open_graveyard_view` | open the graveyard, to get back what you removed |
| `quick_select_open` | quick select: copy a URL, path, SHA or IP from the pane |
| `open_image_gallery` | show the images the agent received |
| `open_thinking_history` | open agy's thinking history in the pager (`^a t`) |
| `harpoon_jump =N` | go to harpoon slot `N` (1 to 9) |
| `harpoon_append` | add the entry under the cursor to harpoon |
| `harpoon_remove` | take the entry under the cursor out of harpoon |
| `harpoon_open_menu` | open the harpoon menu |
| `worktree_list` | list the git worktrees |
| `worktree_new` | make a git worktree |
| `worktree_delete` | delete a git worktree |
| `make_menu` | open the make menu: a Makefile's targets, to run one (`Space m`) |
| `git_diff` | show the selection's uncommitted changes, new files too (`git diff HEAD`) |
| `git_diff_cached` | show the selection's staged changes (`git diff --cached`) |
| `git_diff_unstaged` | show the selection's changes since you staged (`git diff`) |
| `git_diff_branch` | show the selection's changes since the branch left its base, uncommitted ones too |
| `git_diff_whole_branch` | show the whole branch's changes since its base, uncommitted ones too |
| `git_blame` | show git blame for the file under the cursor |
| `git_restore` | get back a deleted file (a struck-through row) from git |
| `goto_file` | go to a path the pane shows |
| `goto_file_line` | open a path the pane shows, at its line |
| `redraw` | draw the screen again |
| `quit` | quit spyc |
| `detach` | detach: spyc runs on with its tabs, and `spyc attach` brings it back |
| `macro_record_reserved` | kept for macro recording; shows a hint |
| `open_task_viewer` | open the task viewer on the newest background task |
| `reopen_last_buffer` | open the pager you closed last |
| `find_file` | find a file by name |
| `context_menu` | open the menu for the entry under the cursor |
| `pane_context_menu` | open the menu for the active pane tab |
| `noop` | nothing: what `unmap` binds |
