# Archives

Part of spyc's [feature reference](../../FEATURES.md). Browsing into zip files and tarballs as if they were directories.

## Archives

`Enter` on a `.zip` / `.tar` / `.tar.gz` / `.tar.zst` (and the zip-derived
formats — `.jar`, `.whl`, `.epub`, `.apk`, …) walks *into* it, as if it were a
directory. `u` / `-` (or `:cd ..`) climbs back out to the archive file. The whole zip family
is browsed by reading its index, so entering even a multi-gigabyte archive
extracts **nothing** — a member's bytes are read only when you open one, and
they land in a session-scoped staging dir that is cleaned up on exit.

- **What the rows are** — the archive's own members, with their real sizes,
  mtimes and permission bits. Sorting, `=` filters, picks, search and the
  cursor all work as they do in a directory.
- **One archive, however you name it** — `:cd` through a symlinked directory
  or a `..` (`:cd ~/link/pkg.zip`, `:cd ../pkg.zip`) reaches the same archive
  its row does: climbing out puts the cursor on it, its row shows the `~` of
  a pending change, and coming back finds that change still there. `:cd ..`
  climbs inside an archive as it does in a directory.
- **Reading a member** — `Enter` extracts just that member and opens it in the
  pager. `D` extracts it and pages it in the top pane, as it would any file:
  the hex view for a binary, `$PAGER` for one too big to load. `D` on the
  archive itself still shows the raw bytes, so the hex view is never more than
  one key away.
- **A compressed tar is different** — `.tar.gz` / `.tar.zst` can't be listed
  without decompressing the whole stream, so mounting one extracts as it reads.
  `[archive] extract_budget_mb` (default 512) is the ceiling; past it the mount
  is refused rather than filling the disk, and `:archive cancel` abandons one
  that is taking too long. An archive is read once however often it is asked
  for: `Enter` again, or from another column or project, while it is still
  being read waits for that read rather than starting another.
- **An archive that changes while you're in it** — when another program rebuilds,
  replaces or changes an archive on disk, what you see is still the list spyc
  read as you entered it. What spyc had extracted by then opens as it was. A
  member it hadn't is refused, whether you open, page, yank, copy or edit it:
  spyc says `pkg.zip was changed on disk`, and to `:archive unmount` it and open
  it again. An archive whose contents are the same, only touched or copied over
  itself, is read as before.
- **It says what's odd** — unsafe member paths (`../…`, or one claiming spyc's
  own `.spyc` staging directory), symlinks pointing out
  of the archive, duplicate or case-colliding names, encrypted members, a
  capped index and a damaged tar are all reported when the mount opens, in full under
  `:archive info`.
- **Taking things out** — `y` yanks a member into the inventory (contents and
  all, so `p` outside the archive writes a real file), remembered by its path
  *inside* the archive — `pkg.zip/src/main.rs` — so the row reads as taken, a
  re-yank refreshes that entry, and the inventory never holds a cache path that
  outlives the session. If some can't be read, spyc says how many weren't yanked
  and names the first and why. It puts as its basename, like any other yank, `c` copies members out,
  `^a P` pipes one to the pane, and `:filetype` / `L` report on them. Each
  extracts what it needs first, so nothing is unpacked speculatively.
- **Copying a folder out** — `c` on a folder, or with several rows picked, copies
  everything the archive lists in it as it is there now: an edited member with
  your edit, a renamed one under its new name, a file you brought in, and none
  you removed. When something can't come, an encrypted member, say, or one with
  an unsafe name, the rest is copied and spyc names what didn't: `1 of 12 files
  not copied: in/key.txt (encrypted or unsupported
  compression)`. Of a damaged tar or a capped index
  it says that some of it may be missing. `y` takes files only.
- **Deleting a member** — `R` marks it for removal; the archive on disk is
  untouched until you write. Because a delete is an edit to the container's
  index, dropping a 500 MB member never extracts it.
- **Writing back** — `:archive write` replaces the archive: untouched members are
  carried across without being recompressed, the result is verified by reading it
  back, and only then renamed over the original. **A failed write can't damage
  the original** — nothing touches it until that rename. Archives up to
  `[archive] snapshot_max_mb` are also copied into the graveyard first, so
  `:undo` can bring the old one back. An archive that another program rebuilt,
  replaced or changed on disk since you entered it, or while the write runs,
  isn't written, so nothing it put there is lost and no member gets another
  one's contents. One you opened by a symlink is written where it is, and the
  link stays. A write keeps the archive's mode, and its owner and group where
  you may set those. Your changes stay pending: copy your changed files out,
  `:archive unmount` it, and enter it again. One whose contents are the same,
  only touched or copied over itself, is written. `:archive discard` throws the
  pending changes away instead; unmounting a changed archive offers to write it
  first: `Y` writes it and leaves it mounted, so unmount again, and `n` unmounts
  it and drops the changes, or asks again when another change was saved meanwhile. `Q`, `ZZ` and `:q` warn before dropping unwritten
  changes, and `spyc shutdown`'s question names the archives. `:upgrade`, and
  the first `^d` after you start spyc or run `spyc -r`, which moves spyc into a
  jar of its own, would drop them too, so each asks first (`[y/N]`); after that
  a `^d` keeps them. A yes drops the changes there were when spyc asked. Once it
  has written an archive, spyc reads it again, for a moment or, for a large
  `.tar.gz`, longer. Until that is done something may have been saved that the
  write didn't take, so each of these asks then too: `pkg.zip, just written, may
  have later changes`. An archive changed again since the question, as by an
  agent saving a member while it waits or while spyc ends, isn't dropped: spyc
  says on the terminal which folder it moved its extracted files to, the earlier
  changes among them, under `~/.local/state/spyc/archives/`, with a list of the
  changes in its `changes.txt`, which says of a file still being copied in that
  its copy hadn't finished. The changes of a spyc that was killed, crashed
  or lost its terminal are kept there by the next spyc you start, and so is what
  you had saved in an editor still open on a member. Every start says so, and
  `:events` says where, until you delete the folder: copy out what you need
  first. While a write runs,
  another write, a delete, rename or put into that archive, a discard, an
  unmount and entering an archive inside it are refused until it finishes, and
  a write is refused while a file is still being copied into the archive. What
  was written isn't pending any more. An edit saved to an extracted copy
  meanwhile, by an editor or an agent, that the write didn't take comes back
  as a pending change once the write lands, and so does one saved while spyc
  reads the archive again, or that an editor left open saves later. Of a member
  saved both before that read and during it, the last save is the pending one,
  and the earlier one is kept in a folder like those above. The path of an
  extracted copy stays good for as long as the archive is open in spyc: a save
  there after a write, or after `:archive discard`, is a pending change, even to
  a member nobody has opened since. To one the write renamed it is a change
  under the new name, and one the write removed is a file to add, as is one saved
  after `R` and before the write. That file has the name the member had last, or,
  when another member has it by then, the same with `-2` (`notes-2.txt`): spyc
  says which, and the other member isn't touched. A file you bring in under a
  member's old name has that path from then on. An archive with another one mounted inside it is written only once that one is
  unmounted.
- **Changing an archive** — `R` marks a member for removal, `p` puts an
  inventory item in, `c` copies files in, `M` renames a member (an index edit, so
  no bytes move however large it is), and `e` / `V` edit a member by extracting it
  and opening your editor on that copy. A file you bring in is a member from that
  moment — read it, edit it, rename it — and `R` on one takes it straight back out
  rather than recording a removal, since the archive never held it. As on disk,
  `c` over a file of the same name replaces it, while `c` over a directory or a
  link and `p` over any name already there are refused; so is either under a
  name a pending rename or delete still holds, until `:archive write`. A `p` or
  `c` that fails part-way, as on a full disk, leaves nothing of that file pending,
  and what it was to replace stays as it was. Everything
  else stays pending until
  `:archive write`; the suffix carries a `+2 ~1 -3` badge meanwhile, and each
  changed member is marked in the listing's own status gutter — and the archive
  file itself is marked `~` in the directory it lives in, so a container holding
  unwritten changes is visible from outside it too. Inside, `~` is an edited
  member, `+` added, `>` renamed — the same glyphs git changes use, because it's
  the same question: what about this row isn't written yet. An edit made
  outside spyc — by your editor, or by an agent in the pane — counts as a change
  too, and shows in that badge: spyc compares each extracted file against what it
  wrote, and watches the folder it extracts into, so the badge shows an edit as
  it is saved, however many members the archive has. From outside the archive, where the badge isn't visible, `:archive info`
  and `:archive list` name every mount carrying unwritten changes.
- **The archive is still a file** — where it lives, `pkg.zip` can be yanked,
  copied, renamed and deleted like anything else, mounted or not. Leaving one and
  pressing `Enter` again re-enters it without re-reading it, so pending changes
  survive the round trip. Deleting or moving the archive drops its mount with it —
  unless it carries unwritten changes, which would then have nowhere to go.
- **An archive inside an archive** — `Enter` on a member that is itself a
  container walks into it, browsed at its own member path (`outer.zip/bundle.zip`)
  while its bytes are read from the copy spyc extracted. Each level costs a full
  copy of that container in staging, since bytes have to be a real file before
  anything can read them, so `[archive] max_depth` (default 2) bounds it. Writing
  the inner one leaves the outer with a pending change of its own — it says so,
  and `:archive write` there puts it back. If the member is a symlink, the
  written archive takes the link's place in the outer one, and the file it led to
  isn't changed.
- **Coming back to a place inside one** — a mark (`ma`), a harpoon slot (`Ha`)
  and the session you quit from can all point inside an archive. Jumping to one
  mounts the archive again on the way, so it doesn't matter that nothing has it
  open — `spyc -r` puts you back where you left off, several directories deep in
  a tarball. A second commander (`b`) that was inside one is the exception: the
  split comes back, but parked on the directory holding the container with the
  cursor on it, and says so.
- **Not yet supported inside an archive** — creating an empty directory or a new
  file, copying a whole directory *in* (only files, since the archive would keep
  the name and lose what's under it), moving across the archive boundary in one
  step, `:grep` and `F` are refused with a message rather than half-working, and
  so are `gP` and `gS`: a project's home and start directory are real
  directories.
- **Shell commands run outside the archive** — a directory inside one isn't on
  disk for a command to start in, so `!`, `;`, `$`, `:make` and `:exec` are
  refused there, typed as a key or at the `:` prompt (`:!`, `:;`, `:!!`). Climb
  out to the directory holding the archive and run them from there.
- **An archive spyc can't write back** — one with duplicate member names, a
  member skipped for an unsafe path, or a tar hardlink or device node, where
  rewriting it would lose a member. The suffix shows `ro`, and each change is
  refused when you make it, with that reason: `R` / `dd`, `M`, `p`, copying a
  file in, and `e` / `V` on a member, or `v` in the pager showing one. The `.`
  menu leaves those rows out. Reading, yanking and copying members out work as
  they do anywhere else, and `:archive info` gives the reason in full. An edit
  saved to an extracted copy outside spyc, by an agent, can't be refused: it
  shows as pending, `:archive write` refuses it with the same reason, and
  `:archive discard` drops it.
- **An agent can read a member too** — MCP `get_file_content` resolves a path
  inside a mount, reading the container in memory (or your not-yet-written edit,
  if there is one), so asking the agent in the pane about the file you're looking
  at works in here as well. `search_content` / `search_paths` say why they can't
  instead of reporting "no matches" from walking a single binary file. The
  worktree tools keep working too: they anchor on the project rather than on the
  container, so an agent can still set up and tear down worktrees while you read a
  tarball.
- **Pane tabs and editors** — one opened in here starts in the directory holding
  the archive (the outer one, when archives nest), since no program can start
  inside one: `^a c` offers that directory, `e` and `V` open your editor there
  on a copy of the member in a private folder of spyc's state directory, whose
  saves spyc puts back into the mount as a pending edit (a member over 256 MiB
  isn't opened in an editor), and a task moved to a tab with
  `:task-to-pane` records it as the tab's directory, where `^a R` restarts it.
  `Space n` offers it too, as a project is a real directory.
- **`:archive`** — `info` (this mount, or what's mounted when you're outside one),
  `list` (every mounted archive, dirty ones marked), `write` / `discard`,
  `unmount` (drop it and its staged bytes), `cancel`. `write` and `discard` work
  from outside a mount too: they take the archive under the cursor — the row
  showing `~` — else the only one with changes, and name them rather than guess
  when several do. Inside a mount, the `.` menu (or a right-click on a member)
  ends with `:archive write` and `:archive discard` while it has changes,
  `write` only where the archive can be written, and `:archive unmount`; a
  row runs as typing its command does, and none shows while a write of that
  archive runs.
