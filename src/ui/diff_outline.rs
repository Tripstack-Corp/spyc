//! What a diff has to go to: its files, the hunks in each, and the row of the
//! page each of them starts on.
//!
//! [`Entries`] is read off the model once and holds for every layout. Where the
//! entries are is a [`Map`], which comes with each layout's rows
//! ([`crate::ui::diff_render::pieces`]): the renderer notes the rows as it
//! pushes them, so nothing reads the page to find them again.
//! [`crate::ui::pager`]'s `diff` module has the folds and the keys.

use crate::git::model::{DiffKind, DiffModel, FileDiff, FileStatus, Hunk, LineOrigin};
use crate::ui::diff_render::pieces::FilePlan;
use crate::ui::{display_width, hidden, status::truncate_middle};

/// A changed file, as a list of them names it.
struct File {
    /// Its place among the entries. Its hunks follow it there.
    entry: usize,
    /// git's letter for what became of it.
    status: char,
    path: String,
    /// The lines added and removed, or what it is where it has none to count.
    counts: String,
}

/// A file or a hunk.
struct Entry {
    file: usize,
    /// What a hunk is listed as: the line it starts on, and its counts.
    hunk: Option<(u32, String)>,
}

/// A diff's files, each followed by its hunks.
#[derive(Default)]
pub struct Entries {
    files: Vec<File>,
    entries: Vec<Entry>,
}

/// The lines `hunks` add and remove.
fn count(hunks: &[Hunk]) -> String {
    let (mut added, mut removed) = (0usize, 0usize);
    for line in hunks.iter().flat_map(|hunk| &hunk.lines) {
        match line.origin {
            LineOrigin::Add => added += 1,
            LineOrigin::Remove => removed += 1,
            LineOrigin::Context => {}
        }
    }
    format!("+{added} -{removed}")
}

const fn letter(status: FileStatus) -> char {
    match status {
        FileStatus::Added => 'A',
        FileStatus::Deleted => 'D',
        FileStatus::Modified => 'M',
        FileStatus::Renamed { .. } => 'R',
        FileStatus::Copied { .. } => 'C',
        FileStatus::TypeChange => 'T',
    }
}

fn counts_of(file: &FileDiff) -> String {
    match &file.kind {
        // Renamed as it was, or only its mode changed.
        DiffKind::Text(hunks) if hunks.is_empty() => String::new(),
        DiffKind::Text(hunks) => count(hunks),
        DiffKind::Binary => "binary".into(),
        DiffKind::Submodule { .. } => "submodule".into(),
        DiffKind::SubmoduleConflict { .. } => "conflict".into(),
        DiffKind::Error(_) => "error".into(),
    }
}

impl Entries {
    pub fn of(model: &DiffModel) -> Self {
        let mut all = Self::default();
        for (nth, file) in model.files.iter().enumerate() {
            let path = file.new_path.as_deref().or(file.old_path.as_deref());
            all.files.push(File {
                entry: all.entries.len(),
                status: letter(file.status),
                path: hidden::title(path.unwrap_or("?")),
                counts: counts_of(file),
            });
            all.entries.push(Entry {
                file: nth,
                hunk: None,
            });
            let DiffKind::Text(hunks) = &file.kind else {
                continue;
            };
            all.entries.extend(hunks.iter().map(|hunk| {
                // What was removed has no line on the new side.
                let line = match hunk.new_lines {
                    0 => hunk.old_start,
                    _ => hunk.new_start,
                };
                Entry {
                    file: nth,
                    hunk: Some((line, count(std::slice::from_ref(hunk)))),
                }
            }));
        }
        all
    }

    pub const fn len(&self) -> usize {
        self.entries.len()
    }

    pub const fn files(&self) -> usize {
        self.files.len()
    }

    /// Whether there is more to list than one file with one hunk.
    pub const fn are_worth_a_list(&self) -> bool {
        self.files.len() > 1 || self.entries.len() > 2
    }

    /// The file entry `entry` is, or is in.
    pub fn file_of(&self, entry: usize) -> usize {
        self.entries[entry].file
    }

    /// The entry of file `file`, or the end after the last one.
    pub fn entry_of(&self, file: usize) -> usize {
        let end = self.entries.len();
        self.files.get(file).map_or(end, |file| file.entry)
    }

    pub fn is_hunk(&self, entry: usize) -> bool {
        self.entries[entry].hunk.is_some()
    }

    /// The lines file `file` adds and removes, `None` where it has no hunk.
    pub fn counts(&self, file: usize) -> Option<&str> {
        let has_hunks = self.entry_of(file + 1) - self.entry_of(file) > 1;
        has_hunks.then(|| self.files[file].counts.as_str())
    }

    /// Entry `entry` as a list `width` columns wide has it: one row, the counts
    /// at its right end. A path too long for it loses its middle.
    pub fn row(&self, entry: usize, width: usize) -> String {
        /// The columns a file's name keeps: with less the counts go.
        const NAME: usize = 8;
        let entry = &self.entries[entry];
        let file = &self.files[entry.file];
        let (name, counts) = match &entry.hunk {
            Some((line, counts)) => (format!("     {line}"), counts),
            None => (format!(" {} {}", file.status, file.path), &file.counts),
        };
        let beside = display_width(counts) + 1;
        let (counts, room) = match width.checked_sub(beside).filter(|room| *room >= NAME + 3) {
            Some(room) if !counts.is_empty() => (counts.as_str(), room),
            _ => ("", width),
        };
        let name = if display_width(&name) <= room {
            name
        } else if entry.hunk.is_some() {
            crate::ui::display_truncate(&name, room).to_owned()
        } else {
            let path = truncate_middle(&file.path, room.saturating_sub(3));
            format!(" {} {path}", file.status)
        };
        let gap = width.saturating_sub(display_width(&name) + display_width(counts));
        format!("{name}{:gap$}{counts}", "")
    }
}

/// The row each entry starts on in one layout, folds aside.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Map {
    rows: Vec<usize>,
    /// The row after the last file.
    end: usize,
}

impl Map {
    /// The map of a page whose files were laid out as `plans` say.
    pub fn of<'a>(plans: impl Iterator<Item = &'a FilePlan>) -> Self {
        let mut map = Self::default();
        for plan in plans {
            map.rows.push(plan.rows.start);
            map.rows.extend(&plan.hunks);
            map.end = plan.rows.end;
        }
        map
    }

    /// The row entry `entry` starts on, or the one after the last file.
    pub fn row(&self, entry: usize) -> usize {
        self.rows.get(entry).copied().unwrap_or(self.end)
    }

    /// The last entry that starts at `row` or above it: rows after the last
    /// file are its. `None` above the first file.
    pub fn entry_at(&self, row: usize) -> Option<usize> {
        let after = self.rows.partition_point(|start| {
            #[cfg(test)]
            crate::ui::markdown::outline::looked_at::add(1);
            *start <= row
        });
        after.checked_sub(1)
    }

    #[cfg(test)]
    pub const fn len(&self) -> usize {
        self.rows.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::model::DiffLine;
    use crate::ui::diff_render::pieces::{Look, lay_out_file};
    use crate::ui::diff_render::{DiffLayout, DiffOpts, lay_out_diff};
    use crate::ui::theme::Theme;

    fn hunk(start: u32, lines: &[&str]) -> Hunk {
        let line = |line: &&str| DiffLine {
            origin: match line.as_bytes()[0] {
                b'+' => LineOrigin::Add,
                b'-' => LineOrigin::Remove,
                _ => LineOrigin::Context,
            },
            text: line[1..].repeat(40),
            no_newline: false,
        };
        let side = |other| lines.iter().filter(|l| !l.starts_with(other)).count();
        Hunk {
            old_start: start,
            old_lines: u32::try_from(side('+')).unwrap(),
            new_start: start,
            new_lines: u32::try_from(side('-')).unwrap(),
            lines: lines.iter().map(line).collect(),
        }
    }

    fn file(old: Option<&str>, new: Option<&str>, status: FileStatus, kind: DiffKind) -> FileDiff {
        FileDiff {
            old_path: old.map(Into::into),
            new_path: new.map(Into::into),
            status,
            lang_hint: String::new(),
            kind,
        }
    }

    /// A file of each kind a diff can have.
    fn model() -> DiffModel {
        let two = vec![hunk(3, &[" a", "-b", "+c", "+d"]), hunk(90, &["-e", " f"])];
        let many = vec!["+x"; 450];
        let was = |name: &'static str| (Some(name), Some(name));
        let modified = |name, kind| {
            let (old, new) = was(name);
            file(old, new, FileStatus::Modified, kind)
        };
        let moved = FileStatus::Renamed { similarity: 100 };
        DiffModel {
            files: vec![
                modified("two.rs", DiffKind::Text(two.clone())),
                file(Some("a"), Some("b"), moved, DiffKind::Text(Vec::new())),
                file(Some("gone"), None, FileStatus::Deleted, {
                    DiffKind::Text(vec![hunk(1, &["-g", "-h"])])
                }),
                modified("photo.png", DiffKind::Binary),
                modified(
                    "sub",
                    DiffKind::Submodule {
                        old: "1".repeat(40),
                        new: "2".repeat(40),
                    },
                ),
                modified("odd", DiffKind::Error("no such object".into())),
                file(None, Some("new.rs"), FileStatus::Added, {
                    DiffKind::Text(vec![hunk(1, &many)])
                }),
                file(
                    Some("c"),
                    Some("d"),
                    FileStatus::Copied { similarity: 60 },
                    DiffKind::Text(two),
                ),
            ],
            truncated: true,
        }
    }

    /// The map names the row of each header, whatever the layout and however
    /// lines wrap in it, below what the page already has.
    #[test]
    fn the_map_has_the_row_of_every_header() {
        let model = model();
        let entries = Entries::of(&model);
        let layouts = [
            (DiffLayout::Unified, 0),
            (DiffLayout::SideBySide, 60),
            (DiffLayout::SideBySide, 180),
        ];
        let mut lengths = Vec::new();
        for (layout, width) in layouts {
            let look = Look {
                theme: Theme::default(),
                layout,
                width,
                opts: DiffOpts::default(),
            };
            let mut rows = vec![ratatui::text::Line::from("commit 1234"); 7];
            let plans = lay_out_diff(&model, &look.theme, &mut rows, |_, file, out| {
                lay_out_file(file, None, &look, || false, out)
            });
            let map = Map::of(plans.unwrap().iter());
            assert_eq!(map.len(), entries.len());
            // No line of the files begins as a header does.
            let headers: Vec<usize> = (7..rows.len())
                .filter(|row| {
                    let text = rows[*row].to_string();
                    let file = ["modified ", "renamed ", "deleted ", "added ", "copied "];
                    text.starts_with("@@ ") || file.iter().any(|status| text.starts_with(status))
                })
                .collect();
            let mapped: Vec<usize> = (0..map.len()).map(|entry| map.row(entry)).collect();
            assert_eq!(mapped, headers, "{layout:?} at {width}");
            for entry in 0..entries.len() {
                let header = rows[map.row(entry)].to_string();
                assert_eq!(entries.is_hunk(entry), header.starts_with("@@"), "{header}");
            }
            assert_eq!(map.entry_at(6), None, "the message is in no file");
            assert_eq!(map.entry_at(7), Some(0));
            let last = rows.len() - 1;
            assert!(rows[last].to_string().contains("truncated"), "premise");
            assert_eq!(map.entry_at(last), Some(entries.len() - 1));
            assert_eq!(map.row(entries.len()), last - 1, "the files end before it");
            lengths.push(rows.len());
        }
        assert!(lengths[1] > lengths[2], "premise: lines wrap: {lengths:?}");
    }

    #[test]
    fn each_file_is_listed_with_its_status_and_counts() {
        let entries = Entries::of(&model());
        let rows: Vec<String> = (0..entries.len()).map(|e| entries.row(e, 30)).collect();
        assert_eq!(
            rows,
            [
                " M two.rs                +2 -2",
                "     3                   +2 -1",
                "     90                  +0 -1",
                " R b                          ",
                " D gone                  +0 -2",
                "     1                   +0 -2",
                " M photo.png            binary",
                " M sub               submodule",
                " M odd                   error",
                " A new.rs              +450 -0",
                "     1                 +450 -0",
                " C d                     +2 -2",
                "     3                   +2 -1",
                "     90                  +0 -1",
            ]
        );
    }

    /// Every row is as wide as the list, and a long path keeps both its ends.
    #[test]
    fn a_long_path_loses_its_middle() {
        let long = "src/a/long/way/down/日本語/and/further/the_name.rs";
        let name = file(None, Some(long), FileStatus::Added, {
            DiffKind::Text(vec![hunk(1, &["+x"])])
        });
        let entries = Entries::of(&DiffModel {
            files: vec![name],
            truncated: false,
        });
        for width in 23..90 {
            let row = entries.row(0, width);
            assert_eq!(display_width(&row), width, "{row:?}");
            assert!(row.ends_with("+1 -0"), "{row:?}");
            assert_eq!(
                row.contains("..."),
                width < 3 + display_width(long) + 6,
                "{row:?}"
            );
        }
        let row = entries.row(0, 40);
        assert!(
            row.starts_with(" A src/") && row.contains("the_name.rs"),
            "{row:?}"
        );
        // With next to no room the name matters more than the counts.
        assert!(!entries.row(0, 12).contains("+1"));
    }

    #[test]
    fn one_file_with_one_hunk_is_worth_no_list() {
        let of = |files: Vec<FileDiff>| {
            Entries::of(&DiffModel {
                files,
                truncated: false,
            })
        };
        let all = model().files;
        assert!(!of(Vec::new()).are_worth_a_list());
        assert!(!of(vec![all[2].clone()]).are_worth_a_list(), "one hunk");
        assert!(!of(vec![all[3].clone()]).are_worth_a_list(), "none");
        assert!(of(vec![all[0].clone()]).are_worth_a_list(), "two hunks");
        assert!(of(all[3..5].to_vec()).are_worth_a_list(), "two files");
    }
}
