# The pager and git views

Part of spyc's [feature reference](../../FEATURES.md). The built-in pager, its buffer history, and the git views that open in it.

The pager is spyc's built-in viewer. Files, the output of commands and Git's changes all
open in it. Press `Enter` on a file to open it, and `q` or `Esc` to close it. **`H`** or
**`F1`** shows its keys. A picture opens [full-screen](browsing.md#directory-browsing) instead, and
an archive as a [directory](archives.md).

Settings such as `[pager] tab_width` go in `~/.spycrc.toml`. The
[glossary](../GLOSSARY.md) has the words spyc uses in its own sense.

## In-app pager

- **Syntax highlighting:** source files show in colours, for hundreds of languages. A file
  over 5 MB stays plain, and so does a line over 8 KB, as in a minified file.
- **A file too much to lay out** shows as plain text, all of it, and its title says
  `plain text: too much to lay out`. A few files grow many times over once they are
  coloured or laid out, such as one of thousands of nested brackets. An ordinary file
  isn't one of them, however large.
- **Large files** open at once, and the rest comes behind ([below](#a-large-file)).
- **A command's output** shows as it looked in the terminal,
  in its colours. Stray control characters are left out, and of a line that a program draws
  over again, you see the last state.
- **Live output:** a `!` command's output shows as it comes, errors too, with a timer. Until
  the command ends, your keys go to it, but for `^C`, `^\` and `^Z` ([Run a
  command](shell.md#shell-integration)).
- **Other binary files** open as a hex dump, and so does UTF-16 text.

### Move and search

`j`, `k`, the arrows, the page keys, `^d` and `^u` scroll as in vi.

| Key | What it does |
|---|---|
| `/` | Searches forward from where you are |
| `?` | Searches backward |
| `n` and `N` | Go to the next match, and to the one the other way |
| `:12` | Goes to line 12 |

`n` goes to each match, also to the next one in the same line, and the count, such as
`2/17`, counts every match. A search marks the lines it found. In a line with several,
the match `n` is on stands out from the rest of the line. In a list to choose from, `n`
goes to the next row with a match.

A line taller than the screen, such as a minified file's only one, scrolls like any other
text. A search marks the text it found there, and goes to each match in it.

A list to choose from, such as your projects or your worktrees, shows its keys above its
rows. They stay there while the rows scroll. In a low window you see one row of the most
used ones, or none, so that the list has room.

### A large file

The first screen shows while spyc reads the rest, and the title counts the lines `so far`.
You can read on meanwhile. Some keys need more of the file. They say so, and go on by
themselves:

- **`G`** goes to the end so far, and then to the end.
- **`:N`** goes to its line once that is there.
- **A search** says `no matches so far`, and goes to the first match as it comes.
- **`y`**, **`Y`** and a drag to the last line copy once the whole file is there. What you
  do in the file meanwhile doesn't change the copy. If you leave the file, spyc says
  `nothing was copied`.

If you move on, `G`, `:N` and the search stop waiting. A selection you begin after `:N`
waits with it and starts on that line, and `Esc` drops it. Colours, rendered Markdown and
laid-out JSON come last.

The pager shows up to 64 MB or a million lines of a file. Past that its title says
`truncated` and its last line says where, and `p` shows all of it in `$PAGER`. If the file
changes while spyc reads it, you can see some old lines and some new ones. The title then
says `changed as it was read`. Open the file again to read it anew.

A file that is slow to come, as one still in iCloud is, opens once it is there. The rest of
spyc goes on, and `Esc` gives it up ([When a file is slow to
come](browsing.md#when-a-file-is-slow-to-come)).

### Read a CSV file as a table

A `.csv` or `.tsv` file opens as a table. Its columns line up under a header, the file's first
row, which stays as you scroll. Numbers are at the right of their column. A marked cell shows
where you are, and the foot has its row and its column, and names `m` where there is room.

| Key | What it does |
|---|---|
| `j` and `k` | Go a row down and up. The page keys, `g`, `G` and `:12` go by rows too |
| `h` and `l`, or `←` and `→` | Go to the previous and the next column |
| `0` and `$` | Go to the first and the last column |
| `/`, `?`, `n` and `N` | Find a cell with the text. If no cell has it, they find a column by its name |
| `Enter` | Turns the row on its side: one field on each line. `Enter` or `Esc` goes back |
| `y` | Copies the cell |
| `Y` | Copies the row as the file has it |
| `m` | Shows the file as written, at the same row. `m` again goes back to the table |

While a row is on its side, `j` and `k` go from field to field, and `h` and `l` to the previous
and the next row.

- **A column is 40 wide at most.** A longer cell ends in `…`. `Enter` shows all of it,
  up to 64 KB, and `y` copies all of it.
- **The separator** can be a comma, a tab, `;` or `|`. spyc finds it from the first rows.
- **A large file** opens at once. You can use the table while the rest comes, and a column can
  get wider meanwhile. A table shows up to 256 MB of a file. Past that, the title says
  `truncated`. The text that `m` shows [ends sooner](#a-large-file). On a row past its end,
  `m` goes to the last line it has.
- **A file with one column only** isn't a table. It opens as text, and spyc says so.
- **A quote that nothing closes** shows as it is, and the next line is a row of its own.
  A cell in quotes that is longer than 4 MB can be taken for one, and after 16 of them spyc reads
  no quotes in the lines that follow. Cells may then be split wrongly. The title says `open quote`,
  and a message says from which row on.
- **A long search** in a large table says `searching…`, and goes to the cell once it is found. The
  next key ends the search. `Esc` does nothing else then.
- **To select lines,** press `m` first. `V`, `^v` and the mouse select in the text only, and
  only the text has `w` and `W`, for whitespace and long lines.

You can't sort or filter a table.

### Change how it looks

| Key | What it does |
|---|---|
| `l` | Shows or hides line numbers. They are on at first for a file |
| `W` | Wraps long lines, or not. It is on at first, but for side-by-side diffs and blame |
| `w` | Marks whitespace: `·` for a space at the end of a line, `→` for a tab, `^M` for a [Windows line break](#characters-you-cant-see) and `$` for the end of a line. Nothing moves |
| `f` | Uses the full width, or a window in the centre |
| `m` | Switches between rendered and source for Markdown, between laid out and as written for a `.json` file, and between the table and the text of a [`.csv` or `.tsv` file](#read-a-csv-file-as-a-table) |

### Open it elsewhere, or save it

| Key | What it does |
|---|---|
| `v` | Opens the text in your editor |
| `p` | Opens a text file in `$PAGER` |
| `s` | Saves output, such as a command's or a diff's, to a new file in the current directory, `spyc_output_<time>.txt`, or `…-2.txt` where that name is taken. It never writes over a file. It does nothing on a file, which is on your disk already |

### Copy text

- **`y`** copies all of it to the clipboard. For rendered Markdown, that is the Markdown
  source.
- **`Y`** copies all of it as the screen shows it.
- **`V`** selects whole lines to copy, and **`^v`** a block of columns. A drag with the mouse
  selects too. All three copy what is on the screen.

A copy made with a key starts with the pager's title. `include_pager_title = false` under
`[yank]` turns that off.

**To copy lines:**

1. Press `V`. A cursor line shows at the top of the screen. Move it to your first line, with
   `j` and `k`, or `g` and `G`. `h`, `l`, `w`, `b`, `0` and `$` move along the line.
2. Press `V` again. The selection starts there.
3. Make it longer with `j`, `k`, `^d`, `^u`, `^f`, `^b`, `g`, `G`, `Home` or `End`. The foot
   shows `L{lo}-L{hi}` and the number of lines.
4. Press `y` to copy. `Esc` or `V` cancels.

**To copy a block:**

1. Press `^v`, move to a corner and press `^v` again. If you press `V` the second time, you
   select whole lines instead. `Esc` cancels.
2. `j` and `k` add rows, and `h` and `l` columns. The foot shows
   `-- VISUAL BLOCK --  L{lo}-L{hi} C{lo}-C{hi}  ({rows}×{cols})`.
3. Press `y` to copy. A row shorter than the block gives what it has. `^v` ends the
   selection, and `V` changes it to whole lines.

**Tabs** show as spaces but copy as tabs, so a recipe from a Makefile still works where you
paste it. A selection that starts or ends inside a tab takes all of it. A tab in a file goes
to the next stop of 8 columns, and one in a `:grep` hit to the next of 4. Elsewhere, as in a
diff, a tab takes `[pager] tab_width` columns, 4 by default. Two views copy spaces instead:
rendered Markdown, unless you copy it all with `y`, and the pane's earlier output (`^a v`),
where the terminal has already made them spaces.

### Characters you can't see

Some characters don't show, or make code read as something it isn't. The pager draws their
names, in reverse:

- one that makes the text around it run the other way (`<U+202E>`), or has no width
  (`<U+200B>`)
- in a file or a diff, a stray control character (`^[`) or a carriage return inside a line
  (`^M`)

A file's name, the pager's messages and your search are marked too. A copy, a save
and a search get the characters themselves. The joiners that a family emoji, a flag or a
Persian or Hindi word needs are left alone. A selection that starts or ends inside such an
emoji shows and copies all of it.
A Markdown table or paragraph is laid out for the marks in it.

When a file, a diff or a command's output holds any of them, its title says
`hidden characters`, so you know before you scroll to them. A large file says so as soon as
the part read so far has one, and a running command's output once the line has ended. In a
narrow window that note is the first thing to go, and it goes whole. The byte order mark that
some editors put at the very start of a file is marked (`<U+FEFF>`) but gets no note.

A Windows line break shows when you press `w`, but only in a file that has syntax colours. It also shows in a side-by-side diff where only one side has it.

### A file that isn't UTF-8

An old Latin-1 or Windows-1252 file, or a log with a bad byte, opens with `�` where those
bytes are and `not UTF-8` in its title. In a narrow window, a long file name is shortened to
leave room for that. `v` and `p` open the file itself, so its bytes stay as they are. A copy
has the `�`, and spyc says so.

### Markdown

`.md` and `.markdown` files open rendered, with styled headings, lists with bullets, code
blocks in their own colours, quotes with a line at their left, links with their address, and
bold, italic and strikethrough. `m` shows the source, and `m` again goes back. A nested
list is indented up to a third of the width, and a deeper one starts there too. The pager
also knows:

- **alerts** (`> [!NOTE]`, `[!TIP]`, `[!IMPORTANT]`, `[!WARNING]` and `[!CAUTION]`), as
  coloured labels
- **YAML front matter**, as a dim block of its own, line for line, as in a `SKILL.md`
- **tables**, with each column aligned as the source says (`|--:|:--|`)
- **code blocks** named ` ```rust `, ` ```rs ` or ` ```rust,ignore ` alike
- **Mermaid diagrams**, as their source. `i` draws the one on the screen, in a terminal that
  can show images, and `o` opens it in your system's viewer.

### See the outline beside the text

A markdown file with headings opens with a list of them at the right, and the section you are
reading is marked. As you scroll, search or jump, the mark follows. At the end of the file it is
on the last heading. A heading too long for the list goes on in the next row, a little further in.

- **`O`** hides the list, and shows it again.
- **`Tab`** moves the keyboard to the list, and back to the text. In the list, `j` and `k` go
  to the next and the previous heading, and the text follows at once. `g` and `G` go to the
  first and the last one. `Enter` leaves you reading there.
- **`<`** and **`>`** make the list narrower and wider.

With the mouse, click a heading to go to it, turn the wheel over the list to scroll it, or drag
the line at its left to make it wider or narrower. Text you select and copy never has the list
in it.

What you change with `O`, `<`, `>` or the mouse holds for every file and diff until you quit spyc. To
start without the list, or with another width, see
[`outline` and `outline_width`](../config/pager.md#the-outline-beside-a-markdown-file).

The list takes 30% of the pager, less where the text would have under 74 columns with its line
numbers. It shows only in a pager at least 100 columns wide. A file without headings has no
list. Nor has the source that `m` shows. A folded section stays in the list, and `Enter` or a
click on it unfolds what hides it.

### Fold a long page

In rendered Markdown, you can fold sections away as in vim:

- **`za`** folds or unfolds the section you are reading, the one the list marks. When the view
  starts above the first heading, as with front matter, it takes the first folded section in
  view, or else the first.
- **`zM`** folds everything, and **`zR`** unfolds it. In a page with one title at the top,
  `zM` leaves only that. `za` on it then lists the sections.
- **`[[`** and **`]]`** go to the previous and the next heading.

A folded heading ends in `▸ N lines`. A fold takes the smaller sections in it along, and
stops at the next heading of its own level or a higher one. A search goes to what is still
in view: `0 shown` says that all it found is folded away.

A diff folds [by file](#go-through-a-large-diff-by-file-and-hunk). The tree of sizes that `L` shows for a directory folds with `za`, `zM` and `zR` too, and
`zr` and `zm` open or close one level ([See sizes and
details](browsing.md#file-operations)).

## Pager buffer history

For each project, spyc keeps the last 10 pagers you closed. It doesn't keep a page opened
above the pane with `D`, the preview in a split, the pane's earlier output, a view still
loading, the help or a list you pick from.

- **`gp`** in the file list opens the last one you closed.
- **`[b`** and **`]b`** in the pager go to the one before and the one after.
- **`:bprev`** in the file list does what `gp` does. **`:bnext`** needs a pager open.

Going past the end keeps the current pager open, with a message. You come back to the place
where you were.

The closed pagers of all projects together take 128 MB of memory at most, and one under 1 MB
is always kept. Past that, spyc lets go of the text of the file you closed longest ago. When
you come back to it:

- spyc reads it from the disk again, at the place where you left it. Its folds and its search
  are gone.
- The title says if the file has changed since, or can't be read any more. spyc tries it
  again the next time you come back.
- Keys you press before that place is there wait for it. One that needs more of the file, such
  as `G` or a search, waits for all of it, and so do those you press after it. `Esc`, `q` and
  `[b` don't wait, so a disk that doesn't answer holds nothing up.

A file on a host isn't read again by itself: spyc says which keys do it. Output and other
pagers without a file go last, and say that their text is gone.

## Git views — diff / show / blame

These show Git's changes in the pager, with syntax colours. spyc reads them itself, so you
don't need `git` installed. All but `gM` and `:diff` cover **only your picks, or the file or
directory under the cursor**. To see every change you haven't committed, anywhere in the
repository, type `:diff HEAD`.

| Key | What it shows |
|---|---|
| `gd` | What differs from the last commit: staged, unstaged and new files |
| `gD` | Only what is staged, so what you would commit |
| `gu` | Only what isn't staged, and new files |
| `gm` | What your branch has changed since it left its base, such as `main`, committed or not |
| `gM` | The same for the whole repository, wherever the cursor is |
| `gb` | Blame: who last changed each line of the file under the cursor, as of the last commit. It ignores picks |

When you stage a good state and go on editing, or an agent does, `gD` shows what you staged
and `gu` what came after.

### What has this branch changed?

`gm` and `gM` start from the commit where your branch left its base. So they leave out what
others have added to the base since. The base is the branch that `origin/HEAD` names, or
else `main` or `master`. The title names it and that commit. If a commit of the branch
renamed a file, it shows as a deletion and an addition. A file you have put back as it was
isn't listed.

**`:diff <base>`** is `gM` against a branch, tag or commit you name, such as
`:diff origin/main` or `:diff HEAD~3`. **`:diff`** alone uses the repository's base.

If the base has a copy on `origin/`, your branch may have left the two at different commits.
spyc starts from the later one. So a branch rebased onto `origin/main` doesn't show other
people's work that your local `main` hasn't pulled yet. To open `gM` with the mouse,
right-click the branch on the status bar.

### Read a diff

On a changed line, only the parts that changed are marked, not what lies between them.
`[diff] intraline = "char"`, the default, marks the characters that differ. `"word"` marks
the whole word, much as `git --word-diff` does.
A submodule shows as the commit it was at and the
one it's at now, never the uncommitted changes inside it; one a merge left in
conflict names each side's commit.

The end of a line counts, as in `git diff`. A file in which only the line endings changed is
listed. A last line without a line break has `\ No newline at end of file` below it.

- **`|`** switches a diff between the **side-by-side** and the **unified** layout.
  Side-by-side is the default, but a narrow window gets unified. Side by side, a line stops
  after 512 rows and says so there. Unified has all of it. Blame has one layout only.
- **The pager's keys** work: `/` searches, `V` selects, `[b` goes back and more. `p` doesn't,
  as there is no file to open, nor does `m`. `:12` goes to
  row 12 of the view, not to line 12 of the file.
- **A new layout keeps your place.** After `|`, `f` or a new window size you are in the same
  hunk, about as far down it.
- **Colours come after the text,** the part on the screen first. You can move, search, select
  and copy meanwhile, and nothing moves as they land. A view you close before then has them
  when you come back to it.
- **A new layout waits for your selection.** If you press `|` or `f`, or the window changes
  size, while you select, the selection keeps its lines. The new layout shows once you are
  done.
- **A view that takes more than a quarter second** opens on a
  pepper that glows while spyc works. Under it are what spyc is doing, such as `reading the changes` or
  `laying out 312 / 1204 files` with a bar, and how long it has taken. The view replaces it
  when it is ready. `Esc` or `q` closes it and stops the work.

### Go through a large diff by file and hunk

A hunk is one changed part of a file, with a few lines around it. It starts with a line like
`@@ -17,7 +17,7 @@`. These keys work in every diff, and in a commit you show:

- **`]]`** and **`[[`** go to the next and the previous file. From the middle of a file, `[[` goes
  to its start first.
- **`]c`** and **`[c`** do the same by hunk, from one file into the next, as in vim's diff mode.
- **`za`** folds the file you are reading to its first line, which then says how many lines were
  added and removed and how many rows it hides. `za` opens it again. **`zM`** folds every file and
  **`zR`** opens them all. A file you fold stays folded in the other layout.

In a wide window a list of the files stands beside the diff, with the hunks of each under it. A
file has a letter for what became of it, its path and its counts:

| Letter | The file is |
|---|---|
| `M` | Changed |
| `A` / `D` | New / deleted |
| `R` / `C` | Renamed / copied from another. The list has its new name |
| `T` | Of another type now, as a link that was a file |

A picture or another file that isn't text says `binary` in place of its counts. A hunk has the
number of its first line. A path too long for the list loses its middle.

The file you are in is marked, and so is the hunk. The list has the keys, the mouse and the
settings of [the outline beside a Markdown file](#see-the-outline-beside-the-text): `O` hides it,
`Tab` moves the keyboard to it, `Enter` or a click goes to a file or a hunk, and `<` and `>` change
its width. In a narrower window it goes away first, and the two sides of the diff stay. A diff of
one file with one hunk has no list.

`y` copies the whole diff, with what you folded, and `Y` what shows. A search goes only to what
shows. Nothing is marked as read, and a large diff opens with every file open.

A diff you go back to with `[b` stays as it was laid out, with its list or without. Open it again to
change that.

### Show one commit

This works from a commit's id that shows in the pane, for example after `git log --oneline`
in a shell tab. Press `^a u` for [Quick
Select](pane.md#quick-select--labelled-overlay-picker), which puts a letter or two on each
id. Type the letters with Shift, and the commit opens as a diff does.
