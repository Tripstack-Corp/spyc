# A remote host's checkouts — `[remote.hosts.<name>] map`

An agent in a tab on a remote host (#2182) can search and read git through
spyc's tools only in a directory you say is the same checkout as one here.
Give the host as a table, its ssh alias in `alias` and its directories in
`map`, each a directory on the host to the one here (`~` expands here, never
there):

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
