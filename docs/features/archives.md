# Archives

Part of spyc's [feature reference](../../FEATURES.md). Browsing into zip files and tarballs as if they were directories.

You can walk into a zip file or a tarball as if it were a directory, read what
is in it, copy files out, change it and write it back.

This page uses four words in spyc's own sense:

- A **member** is a file or directory inside an archive.
- An archive is **mounted** while spyc has it open. It stays mounted when you
  climb out of it.
- An **extracted copy** is the file spyc unpacks a member into.
- A **pending change** is one that isn't in the archive file yet.
  `:archive write` puts it there. Some of spyc's messages call it an unwritten
  change.

Other words, such as inventory and harpoon, are in the
[glossary](../GLOSSARY.md).

## Open an archive

Press `Enter` on the archive. This works for `.zip`, `.tar`, `.tar.gz` and
`.tar.zst`, and for formats built on zip, such as `.jar`, `.whl`, `.epub` and
`.apk`. To climb back out to the archive file, press `u` or `-`, or type
`:cd ..`.

The rows are the archive's own members, with their real sizes, modification
times and permissions. Sorting, `=` filters, picks, search and the cursor all
work as they do in a directory.

spyc browses the whole zip family by reading the archive's index, its list of
members. So nothing is extracted when you enter one, not even from an archive of
several gigabytes. A member is extracted only when you open it. Its copy goes in
a temporary directory, which spyc removes when it ends.

### Compressed tars

A `.tar.gz` or `.tar.zst` is different. spyc can't list one without
decompressing all of it, so it extracts the members as it reads.

- `[archive] extract_budget_mb` is the most it may extract, 512 by default.
  spyc refuses to mount an archive that needs more, rather than fill the disk.
- `:archive cancel` stops one that is taking too long.

spyc asks before it extracts a lot, or from an archive that grows a great deal: `logs.tar.gz:
extracting 3.1 GB — mount anyway? [Y/n]`. The question waits while another one or a prompt is
open, and while you type in a pane: `logs.tar.gz waits to ask before it opens`. If you are in
another project when it would come, spyc says so there, and you open the archive again. A key
you typed before it showed doesn't answer it.

### Leave and come back

An archive stays mounted when you leave it. `Enter` takes you back in without
reading it again, and your pending changes are still there.

spyc keeps eight archives mounted. When you open another, it unmounts the one you
used longest ago. It never unmounts one that has pending changes, that has a save
from an editor which spyc couldn't take back, that a column is in or that holds
another mounted archive, so there can be more than eight for a while. If you had
opened one of its members in an editor, the editor's copy goes too and spyc says
so: an editor that is still open then has to save the file elsewhere. A save you
made before that is a pending change, so it keeps the archive mounted.

You can also come back to a place inside an archive by a mark (`ma`), by a
harpoon slot (`Ha`) or by restoring the session you quit from. spyc mounts the
archive again on the way, so it doesn't have to be open. `spyc -r` puts you back
where you left off, even several directories deep in a tarball.

There is one exception. If the second column (`b`) was inside an archive, the
split comes back, but `b` shows the directory that holds the archive, with the
cursor on it. spyc says so.

### What spyc warns you about

When spyc mounts an archive, it reports anything odd in it. `:archive info` has
the full list:

- unsafe member paths, such as `../…`, or one that claims spyc's own `.spyc`
  directory
- symlinks that point out of the archive, in a compressed tar
- duplicate names: spyc shows the last member of that name, the one an extraction
  would leave
- names that differ only by case or by how an accent is composed (each is still its
  own file)
- encrypted members
- damaged members. A `.tar` that is damaged part of the way, or cut short, is
  listed up to that place. spyc doesn't open a damaged `.tar.gz` or `.tar.zst`.
- data that belongs to no member, such as a second archive joined to the first
- an index that spyc cut short because it reached its limit

## Read a member

- `Enter` extracts that one member and opens it in the pager.
- `D` extracts it and shows it in the top pane, as it does any file: in the hex
  view if it's a binary, or in `$PAGER` if it's too big to load.
- `D` on the archive itself shows the archive's raw bytes, so the hex view is
  never more than one key away.

## Copy members out

- `yy` yanks a member into the inventory with its contents, so `p` outside the
  archive writes a real file.
- `c` copies members out.
- `^a P` pipes a member to the pane.
- `:filetype` and `L` report on members.

Each of these extracts what it needs first, and nothing else.

If some members can't be read, the others are still yanked. spyc says how many
weren't, names the first and says why.

### Copy a folder

`c` on a folder, or with several rows picked, copies everything the archive lists
there, as it is now:

- a member you edited comes with your edit
- a member you renamed comes under its new name
- a file you brought in comes too
- a member you removed doesn't

`yy` takes files only.

If a member can't come, such as an encrypted one or one with an unsafe name, spyc
copies the rest. It names what it didn't copy: `1 of 12 files not copied:
in/key.txt (encrypted or unsupported compression)`. With more than three, `:events`
lists them all.

On a disk that ignores case, two members whose names differ only by case are one name.
One comes out, and spyc names the other as not copied, with all that is in it if it is a
folder. It does the same when the disk already has a file of that name in another case.

When the archive is damaged, or spyc cut its index short, spyc says that some of the
folder may be missing.

The inventory remembers a yanked member by its path inside the archive, such as
`pkg.zip/src/main.rs`. So the member's row shows as taken, and yanking it again
refreshes the same entry. `p` gives the file the last part of that path as its
name, as for any other yank. The inventory never holds the path of an extracted
copy, which would be gone after the session.

## Change an archive

| Key | What it does |
|---|---|
| `R` | Marks a member for removal |
| `M` | Renames a member |
| `e` or `V` | Extracts a member and opens your editor on that copy |
| `c` | Copies files in |
| `p` | Puts an inventory item in |

The changes stay pending, and the archive on disk stays as it is, until you run
`:archive write`.

`R` and `M` change only the archive's index. So renaming moves no bytes, however
large the member is, and removing a 500 MB member never extracts it.

A file you bring in is a member from that moment. You can read it, edit it and
rename it. `R` takes it straight back out and records no removal, since the
archive never held it.

### See what is pending

- The status bar shows a count of the changes, such as `+2 ~1 -3`.
- In the list, each changed member has a mark: `~` for edited, `+` for added,
  `>` for renamed. Git changes have the same marks, because they answer the same
  question: what about this row isn't written yet?
- In the directory where the archive lives, the archive's own row has a `~`.
- Outside the archive, where you can't see the count, `:archive info` and
  `:archive list` name every mounted archive with pending changes.

An edit made outside spyc is a change too, whether your editor or an agent in
the pane made it. spyc compares each extracted copy with what it wrote there, and
it watches the directory it extracts into. So the count shows an edit as it is
saved, however many members the archive has.

### Changes spyc refuses

As on disk, `c` over a file of the same name asks first, once for all you picked, and
`y` replaces it. Nothing is pending until then. A `c` out of an archive asks in the same
way before it replaces a file on disk. spyc refuses:

- `c` over a directory or a link
- `c` of two files with the same name, picked in different folders
- `c` of a folder, a named pipe, a socket or a device
- `p` over any name already there
- `c` or `p` under a name that a pending rename or delete still holds, until
  `:archive write`

If a `p` or `c` fails part-way, as on a full disk, nothing of that file is
pending. What it was to replace stays as it was.

## Write your changes

`:archive write` replaces the archive:

1. spyc makes the new archive. It carries members you haven't touched across as
   they are stored, with their comments, owners and other details, in the order
   they had. In a zip, none is compressed again. A member you changed keeps its
   place, and new ones go at the end.
2. It reads the new archive back to check it.
3. It renames the new archive over the original.

**A failed write can't damage the original.** Nothing touches it until that
rename. What was written isn't pending any more.

- An archive no larger than `[archive] snapshot_max_mb` is copied into the
  graveyard first. To bring the old one back, move or rename the new one, then use
  `:undo`. It never replaces a file that is there.
- The new archive keeps the old one's mode. It keeps the owner and group too,
  where you may set those.
- If you opened the archive by a symlink, spyc writes it where it is, and the
  link stays.

You can write or discard changes from outside the archive too. spyc takes the
archive under the cursor if it has changes, which is when its row shows `~`.
Otherwise it takes the only archive with changes. When several have changes, it
doesn't guess: it names them, and you put the cursor on the one you mean.

### While a write runs

spyc refuses these until the write finishes:

- another write of that archive
- deleting or renaming a member, or bringing a file in
- `:archive discard` and `:archive unmount`
- entering an archive inside it

It also refuses a write while a file is still being copied into the archive. If that copy
doesn't end, as from a disk that no longer answers, take the file out again with `R`. The
write then goes without it.

### Discard or unmount

`:archive discard` throws the pending changes away.

`:archive unmount` closes the archive and drops its extracted copies. If it has
pending changes, spyc offers to write them first:

- `Y` writes them and leaves the archive mounted, so unmount it again.
- `n` unmounts it and drops the changes. If another change was saved in the
  meantime, spyc asks again.

## Leave spyc with pending changes

- `Q`, `ZZ` and `:q` warn you before they drop pending changes.
- `spyc shutdown` names the archives in its question.
- `:upgrade` would drop the changes, so it asks first (`[y/N]`).
- The first `^d` after you start spyc or run `spyc -r` would drop them too, and
  asks in the same way. It moves spyc into a [jar](pane.md#tabs-in-jars) of its
  own, a small process that outlives your terminal. After that, `^d` keeps the
  changes.

If you say yes, spyc drops the changes there were when it asked.

**Just after a write**, spyc reads the archive again. That takes a moment, or
longer for a large `.tar.gz`. Until it's done, something may have been saved that
the write didn't take. So each of these asks then too: `pkg.zip, just written,
may have later changes`.

### Changes spyc keeps for you

spyc keeps some changes in a directory under `~/.local/state/spyc/archives/`:

- **The archive changed again after the question.** An agent may save a member
  while the question waits, or while spyc ends. Then spyc doesn't drop that
  archive's changes. It moves the extracted copies, with the earlier changes
  among them, and says on the terminal where they are.
- **spyc was killed, crashed or lost its terminal.** The next spyc you start keeps
  its changes there. It also keeps what you had saved in an editor that was still
  open on a member.

`changes.txt` in that directory lists the changes. If a file was still being
copied into the archive, the list says that its copy hadn't finished.

Every time spyc starts, it says that there are kept changes, and `:events` says
where. That goes on until you delete the directory, so copy out what you need
first.

## When another program changes the archive

Another program may rebuild, replace or change an archive while you have it
mounted. You still see the list spyc read as you entered it.

- **Members spyc had already extracted** open as they were.
- **Other members** are refused, whether you open, page, yank, copy or edit them.
  spyc says `pkg.zip was changed on disk`, and tells you to `:archive unmount` it
  and open it again. If the archive went while spyc read it, as when you press `R`
  right after a yank, spyc says `pkg.zip was moved or removed`.
- **`:archive write`** is refused, also when the archive changes while the write
  runs. So nothing the other program put there is lost, and no member gets
  another one's contents. Your changes stay pending. Copy your changed files out,
  `:archive unmount` the archive and enter it again.

**When it was moved, renamed or removed**, or a folder above it was, `:archive write`
is refused in the same way, and your changes stay pending. spyc doesn't look for the
archive under another name. You can still get at your changed files: `:cd` to the path
the archive had, and `c` copies them out. If the archive comes back to its path, spyc
writes it.

An archive inside another is written only while the outer one is where it was and
unchanged. Otherwise its changes stay pending too.

If the archive's contents are the same, because it was only touched or copied over
itself, spyc reads and writes it as before.

## Archives spyc can't write back

spyc doesn't write an archive when that would lose a member. These are read-only:

- an archive with duplicate member names. Two names count as one when they lead to
  the same place, such as `a/b` and `a//b`, or a file `a` and a directory `a/`.
- an archive with a member that spyc skipped for an unsafe path
- an archive with a damaged member, or a tar that is cut short
- an archive with data that belongs to no member, such as a second archive joined
  to it or the signature of an `.apk`
- an archive with more members than `[archive] max_entries`
- a tar with a hardlink, a device node or a sparse file
- a compressed tar with a member that is reached only through a symlink

Some things that belong to no member don't make an archive read-only. A write
keeps these:

- the `./` that stands for the directory itself, which `tar cf x.tar .` puts
  first. spyc doesn't list it. When every name in the archive starts with `./`,
  new members get such a name too.
- a tar's volume label (`tar -V`), which spyc doesn't list either
- the name and the time that a `.tar.gz` has for the tar in it
- a newline after the end of a zip, when nothing else follows

Zeros after the end of an archive only fill it up, and a write leaves them out.

For a read-only archive the status bar shows `ro`, and `:archive info` gives the
reason in full. Reading, yanking and copying members out work as they do anywhere
else.

spyc refuses each change when you make it, and gives that reason: `R` or `dd`,
`M`, `p`, copying a file in, `e` or `V` on a member, and `v` in the pager that
shows one. The `.` menu leaves those rows out.

spyc can't refuse an edit that an agent saves to an extracted copy, outside spyc.
That edit shows as pending. `:archive write` refuses it with the same reason, and
`:archive discard` drops it.

## An archive inside an archive

`Enter` on a member that is itself an archive walks into it. You browse it at its
own path, such as `outer.zip/bundle.zip`.

spyc reads the inner archive from an extracted copy, since its bytes have to be a
real file first. So each level needs disk space for a full copy of that archive.
`[archive] max_depth` limits the levels, 2 by default.

- Writing the inner archive makes a pending change in the outer one. spyc says so,
  and `:archive write` there puts it back.
- You can write the outer archive only once the inner one is unmounted. spyc says how:
  `unmount bundle.zip first — :cd sub/bundle.zip, then :archive unmount`. That is the
  path you opened it at, also when you renamed or removed its folder since. If the
  path doesn't fit on the screen, `:archive list` shows it.
- While spyc reads an inner one, it doesn't write, unmount, move or delete the outer
  one.
- `R` and `M` work on an inner archive as on any member. If it is mounted, spyc
  unmounts it first, or refuses while it has pending changes.
- If the inner archive is a symlink, the one you write takes the link's place in
  the outer archive. The file the link led to isn't changed.

## What you can't do inside an archive

spyc refuses these with a message, rather than half do them:

- making an empty directory or a new file
- copying a whole directory in, not just files, since the archive would keep the
  directory's name and lose what is under it
- moving something into or out of the archive in one step
- `:grep` and `F`
- `gP` and `gS`, because a project's home and start directory are real directories
- shell commands: `!`, `;`, `$`, `:make` and `:exec`, as a key or at the `:` prompt
  (`:!`, `:;`, `:!!`)

A directory inside an archive isn't on disk, so a command can't start in it. Climb
out to the directory that holds the archive and run the command there.

## Tabs, editors and projects

No program can start inside an archive. So these use the directory that holds it,
which is the outer archive's when one is inside another:

- `^a C` offers that directory for the new tab.
- `Space n` offers it for the new project, which needs a real directory.
- `e` and `V` start your editor there.
- `:task-to-pane` records it as the directory of the task's new tab, and `^a R`
  restarts the tab there.

Your editor opens a copy of the member in a private directory, inside spyc's state
directory. When you save, spyc puts the edit back into the archive as a pending
change. It doesn't open a member over 256 MiB in an editor.

## What an agent can do

- `get_file_content`, one of spyc's MCP tools, reads a member. It gives your
  pending edit if there is one, and otherwise reads the archive in memory. So you
  can ask the agent in the pane about the file you're looking at.
- `search_content` and `search_paths` can't search inside an archive. They say
  why, instead of reporting "no matches" from one binary file.
- The worktree tools keep working, because they go by the project and not by the
  archive. An agent can still set up and remove worktrees while you read a tarball.

## The archive file itself

In the directory where it lives, you can yank, copy, rename or delete `pkg.zip`
like any other file, mounted or not.

Deleting or moving a mounted archive unmounts it too, with each archive inside it.
spyc refuses that while one of them has pending changes, which would have nowhere to
go, and names it. It also refuses to delete or move a folder that holds an archive with
pending changes. A move that asks whether to replace a file, and is told no, leaves the
archive mounted.

While `c` still copies files out of an archive, spyc doesn't delete or move it, nor a
folder that holds it. It says so: `pkg.zip: try again once the copy out of it has
ended`.

## The `:archive` commands

| Command | What it does |
|---|---|
| `:archive info` | Describes this archive, or lists what is mounted when you're outside one |
| `:archive list` | Lists every mounted archive and marks those with pending changes |
| `:archive write` | [Writes the pending changes](#write-your-changes) |
| `:archive discard` | Throws the pending changes away |
| `:archive unmount` | [Closes the archive](#discard-or-unmount) and drops its extracted copies |
| `:archive cancel` | Stops reading an archive |

Inside an archive, the `.` menu ends with up to three of these commands, and so
does a right-click on a member. A row does what typing its command does.

- `:archive write` is there while the archive has changes and can be written.
- `:archive discard` is there while it has changes.
- `:archive unmount` is there with or without changes.
- While a write of that archive runs, none of the three is there.

## Rare cases

### One archive by different paths

`:cd` reaches the same archive whatever path you give, also through a symlinked
directory or a `..`: `:cd ~/link/pkg.zip` or `:cd ../pkg.zip`. When you climb
out, the cursor is on the archive's row, and the row shows the `~` of a pending
change. When you go back in, the change is still there. `:cd ..` climbs inside an
archive as it does in a directory.

### Opening an archive while spyc reads it

spyc reads an archive once, however often you ask. If you press `Enter` on it
again while it is being read, or from another column or project, that waits for the
same read.

### Saving an extracted copy around a write

An editor or an agent may keep a member's extracted copy open for a long time. The
path of that copy stays good for as long as the archive is mounted.

**During a write.** The write may not take an edit that is saved while it runs. That
edit is pending again once the write lands. So is one saved while spyc reads the
archive again, or one that an editor you left open saves later. If a member was
saved both before that read and during it, the last save is the pending one. spyc
puts the earlier one in a directory like
[those above](#changes-spyc-keeps-for-you).

Until spyc has read the archive again, you can't put, copy, move or rename a file there, and
`:archive write`, `discard`, `unmount` and `info` do nothing but say so. Try again a moment
later. If that read fails, leave the archive (`u`) and open it again.

**After a write or `:archive discard`.** A save is a pending change, even to a
member that nobody has opened since.

**When the member was renamed or removed:**

- If the write renamed the member, the save is a change under the new name.
- If the write removed it, the save is a file to add. So is one saved after `R` and
  before the write.
- The file to add has the last name the member had. If another member has that name
  by then, it gets the same name with `-2`, such as `notes-2.txt`. spyc says which,
  and doesn't touch the other member.
- If you bring in a file under a member's old name, that path is the new file's from
  then on.
