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

## Files an agent there may read: `map`

An agent in a tab on the host can use some of [spyc's
tools](../features/pane.md#spycs-tools-for-an-agent-on-a-host). The ones that search,
read a file or ask git read the files of this machine, so they answer only for
directories you name. Write the host as a table, with its ssh alias and a `map` from
a directory there to the same checkout here:

```toml
[remote.hosts.buildbox]
alias = "buildbox"
map = { "/home/me/src/app" = "~/src/app" }
```

The agent then names paths as they are on the host and gets them back the same way.
Without a `map` those tools are refused, and the refusal says so. `alias` can be left
out when it is the host's name.

- Both sides are whole paths with no `..`; `~` is allowed on this machine's side.
- **Everything in a mapped directory can be read from the host**, a `.env` or another
  file git ignores included. Only git folders are kept back, a
  `.git` or a bare repository of any name, and a link that leads out of the directory is
  refused. Map a checkout, not your home directory.
- git's tools want the whole repository mapped, not a part of it. That goes for its git folder
  too: for a linked worktree, map the repository it belongs to as well. A repository whose own
  configuration names a folder outside your map, as its working folder or for its objects, is
  refused.
- For the host, a file your git configuration includes isn't read, and no filter is run
  (git-lfs's, for one). A changed submodule shows when it is at another commit, not when a file
  in it has changed.
- Don't map a directory the host can write to, such as one mounted from it. It could change
  what is there while spyc reads it, and what it writes into a `.git` there your own git obeys.

## Files you open from a host: `map`

The same `map` serves your own keys. When a tab on the host prints a path under a mapped
directory and the file is here too, `gf`, `gF`, `J` and `^a u` open the one here. One that
isn't here is [read from the host](../features/pane.md#files-on-a-host). `^a s` types the
host's path for a file you selected here, and refuses one outside the mapped directories.
Give this machine's side by its real path, not through a link, or `^a s` won't know the files
under it. A path with `..` in it is always read from the host.

## A compressed connection: `compression`

spyc asks ssh to compress its connection to a host, so a tab's output takes less of a slow
link. It asks even where your ssh configuration has `Compression no`. A host or an `ssh`
that can't compress is connected all the same, without it.

Compressing takes processor time at both ends. Typing feels the same, but on a fast local
network a large file that is already compressed, such as an archive or a video, can take
several times as long to come across. To turn it off for a host:

```toml
[remote.hosts.buildbox]
alias = "buildbox"
compression = false
```

spyc then asks for nothing, and your ssh configuration decides. After a reload, the
change holds from the next connection; one that is up stays as it is.

All tabs on a host share one connection and are compressed together. So somebody who can watch
the network, and can also choose some of what a tab there prints (a web page an agent shows,
say), may learn from the amount sent whether it matches a secret printed shortly before.
OpenSSH advises against compression where trusted and untrusted text share a connection: turn it
off for a host where that matters to you, and have no `Compression yes` for it in your ssh
configuration.

[`docs/features/pane.md`](../features/pane.md#tabs-on-a-remote-host) has what a
remote tab does.
