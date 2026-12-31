# Architecture: Archives

Part of [ARCHITECTURE.md](../../ARCHITECTURE.md): archive mounts.

## Archive mounts

`src/archive/` is the pure core; `src/app/archive*.rs` is the app glue. A mount
is an **index, not a directory**: entering a multi-gigabyte zip writes zero
bytes, and a member is materialized only when something reads it.

The mount table is the process's, shared by every project (#99). A worker's
outcome lands in the project that started it, as other background work does
(see "MCP server"). An archive op that outcome starts runs for that project
too. Anything guarding the table (eviction, `:archive unmount`) counts every
open project's columns.

<!-- SPYC-TRAP: mount-path-canonical -->
**A mount path has one form**, `paths::canonical_mount_path`'s: the deepest
existing directory canonicalized, the archive file and what follows it
normalized lexically. `Mounts` compares paths literally, and a listing row's
path is already in that form, because `chdir` canonicalizes. So the key is
formed in it (`request_mount_then`), and so is the path a `chdir` looks a
mount up by (`FolderRequest::read`). An archive mounted under another spelling, a
symlinked directory or a `..`, failed silently: the climb out lost the
cursor, the row lost its `~`, and `Enter` mounted the archive a second time
with a clean journal while the first held the user's changes out of sight.

**Containment is decided against the filesystem, never against the name.**
Names are only half the problem — `index` normalization makes a zip-slip *name*
structurally impossible by rejecting unsafe names on the way in, but a member is
also free to be a symlink, and a link relocates where a *later* member lands. No
per-name check can see that composition. So:

- **Extraction never traverses a symlink.** `contained_dest` walks the
  destination one component at a time and refuses if any existing component is a
  link. Each look and each write goes through `state::private`, from the handle
  of the state root spyc's start checked, a folder at a time, so a link swapped in
  for the root since then sends no member elsewhere.
- **A link target is judged the same way, and never folded on paper.**
  Cancelling `..` against the preceding component is a paper operation and is
  wrong the moment that component is itself a link: `d/link1/../x` reads as
  `d/x` lexically while `open()` follows `link1` first and climbs out of the
  mount. `link_target_contained` follows link components and applies `..` to the
  real directory reached.
- **A `..` behind a component that doesn't exist yet is refused outright**, since
  a later member could create it as a link. That is what makes the verdict
  independent of member order — the property the whole design rests on.

**Staging carries spyc's permissions, the index carries the archive's.** A
staged copy is owner-rw so spyc can read and rewrite its own cache; the mode a
repack writes back comes from the archive, never off disk.

**A staged copy is reached through the held state root, never by its path**
(`state::private`). The staging tree is under the state directory, and a link
swapped in for the root after spyc's start must lead nowhere: the repack, the
check of a late edit and the clean-up of an addition look, read, move and
remove through the held handle; the pager reads a member at
`state::private::member_path`, which on Linux names it through
`/proc/<pid>/fd/<fd>`; and an editor is handed a copy in a new private
folder under the state root, `edits/<pid>-<unique>`, named as the pager names
a member (`App::editor_target`). spyc holds that folder open
(`state::private::HeldFolder`) and reads a save back only through its handle,
and only a plain file of the user's with one link, at most 256 MiB (it is
read whole on the loop's thread): a folder swapped in for it, or a link or a
FIFO planted as the copy, is never read. A save is put back through the held
root at the next check for changes when its bytes differ from the staged
copy's (`App::put_back_edits`). On macOS, which has no `/proc`, the
pager, `$PAGER`, a jar's upgrade and a program run from the store get the
path where the held root is now (`F_GETPATH`), once no folder above it is
one another user could change (`state::private::run::loose_folder`).

**A copy out is made whole beside the staging tree, then copied**
(`app/archive/copy_out.rs`). What a folder holds is read from the index and the
journal on the loop (`archive::taking`), so it is what the listing shows. The
file-op worker makes it in a folder of its own next to the staging tree, not in
it, where a member written would look like an edit, and then the copy runs as one
of files on disk does. A folder is a member with no bytes, so extracting the row
alone gave an empty folder and a count that said it had been copied. What
couldn't be made is named, and the copy is then one that failed.

**Seekable vs streamed.** A zip or plain tar is indexed only and materialized
per entry. A compressed tar cannot be listed without decompressing it, so it
extracts as it streams under `[archive] extract_budget_mb` — the budget counts
bytes that *arrive*, not bytes a header declares. What a mount records as
spyc's own, each staged copy's size and modification time, is read on the
worker from the open file as it is extracted, so the event loop never stats
every member and a save since is an edit (`app/archive/extracted.rs`).

**A member is read only from the archive its index is of**
(`archive/read/print.rs`, `Origin`). An index names a member by its place, and
another program may have put another file at the archive's path. A read opens
the archive once and works from that open file: its identity, size and times are
those the index was read under, or its contents are compared as a write's are,
below. They are looked at again after the bytes are read, so a file rewritten
meanwhile isn't believed. Any other archive refuses the read; an unchanged one
costs two stats of an open file.

**A mount's staging tree is watched** (`app/archive/edits.rs`), so a check for
changes stats only the members the watch named, not every member spyc
recorded, which for a compressed tar is all of them. The worker starts the
watch before it records the tree, so an edit after the record is one the
watch names. A mount whose watch can't start, as when inotify runs out of
watches, or that drops events or fails, is checked by statting every recorded
member again, as before.

**A file in the tree that no record is of is a save, unless spyc's worker says it
put it there** (`app/archive/given.rs`). A worker notes each file it extracts, by
size and time, before the file is there (`Placed`), and puts it there only where
nothing is, so a watch that names it before the extraction has landed finds
spyc's own, and one an agent saved in that moment stays and is a change. After a
write the new mount of a zip or plain tar records only what is extracted anew,
though an editor or agent has the old paths still. So the paths given out go
from each mount to the one after the write (`ArchiveMount::given`), with the name
each member has then: a mount that isn't watched stats those too, and a save at
a path whose member the write renamed or removed is copied to the member's own
place. A discard's go there as well. A path given out stays its member's, never
the name's (`archive/given.rs`): a member that gets the old name is extracted
elsewhere, under `.spyc/case-N` (`Places`), as is any file, member or brought in,
whose name some disk takes for one already held (`fold`: case, and how an accent
is composed); the journal says where a file brought in is. A removed member is
told by an id of its own from any other that had its name (`Owner`), and a save of
it is a file to add under a name nothing else has (`ArchiveMount::bring_back`).

**One read of an archive at a time** (`app/archive/reads.rs`). Every read of an
archive stages into the same tree, so a second read of a compressed tar would
land after the first and rewrite every member, an edit saved in between
included, while the edit still read as pending. A request for an archive whose
read is running, from any column or project, or while a write is re-read,
joins that read instead and is served once it lands; a read that ends without
a mount lets its joiners go. **A write in flight owns its archive**
(`app/archive/writes.rs`): it lands by clearing the journal and re-reading
from an emptied tree, so a second write, a delete, rename or put into that
archive, a discard, an unmount and a mount of an archive inside it are refused
until it has landed, and an archive with one mounted inside it is not written.
An edit saved to an extracted copy can't be refused, so the re-read, on its
worker just before it empties the tree, holds every changed copy aside
(`app/archive/held.rs`), and once it has read the archive compares each one's
bytes with what the archive now has for that member. Only the bytes say what was
written: a size and a modification time from before the write can match an edit
made during it. A copy with the same bytes goes back in the tree as spyc's own, so a later save
to it, from an editor left open across the write, is noticed; one with others
is put back pending once the archive is mounted again. Between the two the
copies are in no journal, so the archive counts as one with unwritten changes
until its mount has them, and stays one when the re-read fails. A note beside
the folder they are held in (`<pid>-<hash>.held-N.note`) names each, with the
SHA-256 of what the write took for its member, so a start after a kill keeps
the copies the archive doesn't have and deletes the others. The note is written
before the copies move, and the tree's own list goes after, so a kill at any
step leaves each copy named by one of them. The worker and the loop share the
held copies behind a lock (`ReadBack`): a question asked before the worker has
moved them moves them itself, and what an ending spyc takes, the worker leaves
alone. **The new tree can be saved to as well**, before any mount or journal
knows of it, and over a member the read hasn't come to. So the read puts nothing
over a file: a compressed tar's members are extracted to a folder beside the
tree (`<pid>-<hash>.new-N`), and until that takes the tree's place, in one
rename, every file in the tree is a save. Those are held with the late edits
just before it does (`ReadBack::fill`), each named by the member it was a copy of
before the write, and the one comparison with the archive judges them all. The
tree is looked at twice, there and once it is out of its path, so that a save made
as it goes is held too; the old tree goes the same way. Each has a list of its
files beside it while it goes, written before it moves, so that a kill before
the second look leaves such a save to the next start. The extracted files are
listed beside the tree before they are in it (`<pid>-<hash>.reading`), each with
its size and time, until the mount has landed and its own list is written. A
file that isn't as the list has it is a save: a question counts it, a read that
fails and an ending spyc hold it with the late edits, and the next start keeps
it from a killed spyc's tree. A late edit doesn't go over a later save of the
same member: the save is pending, and the late edit moves to a kept folder. **A read-only mount refuses an edit when it is made**, with its
capability's reason: at the key through
`AppState::mount_refusal`, which the entry menu filters on, and at the effect
screen, which every change the journal records passes through. An edit saved
to an extracted copy outside spyc can't be refused, so it stays pending and
`:archive write` refuses it. **A
clean-up takes only the tree it was handed**: it runs on its own thread, so
the unmount or eviction that asks for it first moves the tree aside, and a
read of the same archive starting at once gets a fresh tree at its path. The
tree of an archive that spyc moves or removes stays where it is instead, for a
yank or a pipe still reading it, until another archive is opened at that path. Then it
is moved aside too, where nothing can open a file of it any more, and removed once that
archive is open. A file somebody saved in it since keeps the tree until spyc quits
(`Left`, `Tree::remove_unless_saved_in`).

**Unwritten changes end only on the person's word** (`app/archive/kept.rs`).
They live in this process and its staging trees, and no saved session carries a
mount, so whatever ends spyc or hands its session over would drop them. `:q`,
`Q`, a plain spyc's `^d` and `:upgrade` ask first; `spyc/upgrade` and
`spyc/release` are refused, since nobody need be at the terminal. `spyc shutdown`
asks at its own: the session's spyc names the archives (`spyc/unwritten`), and
the shutdown carries back those its user let go. A yes lets go the changes there
were when its question named the archive and no others: with each name goes the
state of each pending change, a changed file's identity, size and time or what
the delete or rename says, the staging trees are looked at once more as they are
cleared, and an archive with any other state by then moves, whole, to
`archives/unwritten-*`, a name no spyc's sweep of dead processes' trees reads as
a process id, an older spyc's included. A spyc killed by a signal runs nothing
more, so the list of an archive's unwritten changes is written beside its tree
as they are made (`<pid>-<hash>.changed`) and removed with them. A file still being
copied in is on it from the start, since the list is what keeps the tree and the
file may arrive just before the kill; its line says that its copy hadn't finished.
The next
start's sweep moves a dead spyc's tree with such a list to a kept folder instead
of deleting it. An editor's private copy is out of that list's sight while `e`
stops the loop, so a note beside its folder (`edits/<pid>-<id>.note`), written
before the editor has the copy, says what the copy held when spyc last took it;
the sweep moves a dead spyc's copy that holds anything else to a kept folder
too. Every start says what is there.

**The write-back** (`write`) plans repack steps, writes a temp file beside the
original, carries untouched members across, **verifies by
reading the result back**, then renames atomically — so a failed write leaves
the original byte-identical. **A member the user didn't touch is carried across
as it is stored**, its headers and its data (`archive/zip_parts.rs`,
`archive/tar_parts.rs`), not made again from the index: the index has what a
listing needs, and a header made from it lost the rest without a word (a zip's
local extra fields, a tar's owner names and extended attributes). A member the
index doesn't hold can't be carried, so an archive with one is read-only
(`scan::assess`), and so is one with bytes that belong to no member. The `zip`
crate can't tell: it keeps one member for each name. So the directory is read
again for its own records, as the archive is indexed and as it is written, and a
write refuses an archive that holds more than its index whatever it was told. An
index names each member by its place in the
file, and another program may have put another file there, so a write first
checks that the archive is the one the index was read from
(`archive/read/print.rs`). A size and a time don't say so, as a rebuilt archive
can have the old one's, so the check is of the contents: a zip's directory,
which has a checksum of each member, or every byte of a tar. The write then
reads from that one open file to its end, and just before the rename looks
whether the file is still at the path and unchanged, by its identity, size and
times. What is left is a change between that look and the rename, for which
there is no call that does both. Either check refuses the write and keeps the
changes pending. The verification re-read of a compressed tar is
bounded by the same extract budget the mount used.
