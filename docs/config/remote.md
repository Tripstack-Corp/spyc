# Remote hosts — `[remote.hosts]`

Part of [Configuring spyc](../../CONFIGURATION.md).

The hosts remote tabs run on, each named first by spyc's name for it, then by
its ssh alias:

```toml
[remote.hosts]
buildbox = "buildbox"
```

`:remote connect buildbox` connects to it, and `:tab @buildbox claude` opens a
tab whose program runs there, connecting first when spyc isn't connected. A
startup tab runs there with `host`; its `cwd` is then a directory on the host
(an absolute one, or one from `~/`, your home there), and without one the program
starts in your home there:

```toml
[[pane.tab]]
command = "claude"
host = "buildbox"
cwd = "~/src/app"
```

Only your own config files may name a host. A repository's `.spycrc.toml` with a
`[remote.hosts]` has it ignored, and one whose startup tab has a `host` has its
startup tabs ignored, each with a warning.

[`docs/features/pane.md`](../features/pane.md#tabs-on-a-remote-host) has what a
remote tab does.
