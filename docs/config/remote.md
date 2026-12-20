# Remote hosts — `[remote.hosts]`

Part of [Configuring spyc](../../CONFIGURATION.md).

The hosts remote tabs run on (#2182), each named first by spyc's name for
it, then by its ssh alias:

```toml
[remote.hosts]
buildbox = "buildbox"
```

`:remote connect buildbox` connects to it, and `:tab @buildbox claude` opens
a tab whose program runs there, connecting first when spyc isn't connected.
A startup tab runs there with `host`; its `cwd` is then a directory on the
host, and without one the program starts in your home there:

```toml
[[pane.tab]]
command = "claude"
host = "buildbox"
cwd = "/home/me/src/app"
```

## A host's checkouts — `map`

Give a host as a table to say which of its directories are the same checkout
as one here: its ssh alias in `alias` (the host's name when left out), and in
`map` each root on the host with the checkout here (`~` expands here, never
there):

```toml
[remote.hosts.buildbox]
alias = "buildbox"
map = { "/home/me/src/app" = "~/src/app", "/srv/tools" = "~/src/tools" }
```

With it:

- `gf` and `gF` on `/home/me/src/app/main.rs` in a buildbox tab go to
  `~/src/app/main.rs` here, and `^a s` types the far path of a pick under
  `~/src/app` instead of copying it
  ([details](../features/pane.md#a-remote-tabs-paths-and-files)).
- The tab's agent may use `search_paths`, `search_content`,
  `get_file_content`, `git_status`, `git_log` and `git_diff`: a path under a
  root goes in as the path under its checkout here, and the answer's paths
  come back as the host's. With no root given, the tab's directory on the
  host is the root. A path outside every root is refused, naming the roots.
- A root is whole directory names: `/home/me/src` doesn't cover
  `/home/me/src2`, and the deepest root that covers a path wins.

A host named by its alias alone (`buildbox = "buildbox"`) has no map: its
tabs' agents are refused those tools with a message naming it, and the
worktree tools are refused for a remote tab's agent with or without one.
A pair whose side isn't absolute is ignored with a warning.

Only your own config files may name a host: a repository's `.spycrc.toml`
that does is ignored with a warning.

[`docs/features/pane.md`](../features/pane.md) has what a remote tab does,
and what its agent sees.
