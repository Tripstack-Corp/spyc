# The pager — `[pager]`

Part of [Configuring spyc](../../CONFIGURATION.md).

These settings are for spyc's pager: the view that shows a file, a command's output or the
pane's earlier output. For what you can do in it, see
[The pager and git views](../features/pager.md).

```toml
[pager]
tab_width = 4                   # columns a tab takes in diffs and output (min 1)
scrollback_line_numbers = false # ^a v opens with line numbers
outline = true                  # a markdown file or a diff opens with its outline beside it
outline_width = 30              # how wide that is, in percent of the pager (5 to 60)
```

## Tabs and line numbers

- **`tab_width`** is how many columns a tab takes in a diff or a command's output. A file's
  own tabs always go to stops of 8 columns.
- **`scrollback_line_numbers`** shows line numbers in the pane's earlier output (`^a v`) from
  the start. `l` in the pager turns them on and off either way.

## The outline beside a markdown file

- **`outline`** says whether a markdown file opens with its headings listed at the right, and a
  diff with its files and hunks. With `false`, press `O` in the pager to see them.
- **`outline_width`** is how wide that list is, in percent of the pager. The text always keeps
  74 columns, line numbers included: where the list would leave it less, the list gets
  narrower, down to 24 columns. In a pager less than 100 columns wide it doesn't show, whatever
  you set here.

`O`, `<`, `>` and a drag of the list's edge change both for every file and diff you open, until you
quit spyc. [The outline](../features/pager.md#see-the-outline-beside-the-text) has the keys.
