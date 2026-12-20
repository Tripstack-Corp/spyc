# A remote host's checkouts — `[remote.hosts.<name>] map`

An agent in a tab on a remote host (#2182) can search and read git through
spyc's tools only in a directory you say is the same checkout as one here.
Give the host as a table, its ssh alias in `alias` and its directories in
`map`, each a directory on the host to the one here (`~` expands here, never
there):
# Remote hosts — `[remote.hosts]`

Part of [Configuring spyc](../../CONFIGURATION.md).

A host a remote tab runs on, named by its ssh alias, may also carry a
`map`: far roots and the local checkouts of the same trees.

```toml
[remote.hosts.buildbox]
alias = "buildbox"
map = { "/home/me/src/app" = "~/src/app", "/srv/tools" = "~/src/tools" }
```

- A path under the deepest matching directory goes in as the path under its
  pair here, and the answer's paths come back the other way.
- With no root given, the tab's directory on the host is the root.
- A path outside every mapped directory is refused, naming the ones that are.
- Without a `map`, `search_paths`, `search_content`, `get_file_content`,
  `git_status`, `git_log` and `git_diff` are refused for that host's tabs,
  with a message naming it. The worktree tools are refused there with or
  without one.
- A pair whose side isn't absolute is ignored with a warning, and only your
  own config files may name a host: a repository's `.spycrc.toml` can't.

[`docs/features/pane.md`](../features/pane.md) has what a remote tab's agent
sees.
map = { "/home/me/src" = "~/src" }
```

With it, `gf` and `gF` on `/home/me/src/app/main.rs` in a buildbox tab go
to `~/src/app/main.rs` here, and `^a s` types the far path of a pick under
`~/src` instead of copying it
([details](../features/pane.md#a-remote-tabs-paths-and-files)). A root is
whole directory names: `/home/me/src` doesn't cover `/home/me/src2`, and
the longest root that covers a path wins. A host named by its alias alone
(`buildbox = "buildbox"`) has no map.

Only your own config files name hosts: a project's `[remote]` is ignored
with a warning.
