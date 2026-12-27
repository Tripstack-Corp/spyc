//! The worktree picker (`W l`): every worktree of the focused column's repo,
//! the main one first and then the one updated last, each with when that was
//! ([`crate::git::last_updated`]). Dating a tree walks it, so the list is read
//! and dated on a worker, and the picker opens when it lands.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::git::worktree::Worktree;
use crate::ui::pager;

use super::landing::{Landing, spawn_worker};
use super::state::ProjectId;
use super::{App, Wake};

const TITLE: &str =
    "git worktrees — j/k or a number, then Enter to switch; / to search, q to close";

/// The longest branch name a row shows whole; a longer one is cut to it with `…`.
const BRANCH_MAX: usize = 40;

/// What one read of the worktrees found for a `W l`.
pub(super) struct WorktreeRows {
    /// Which `W l` it is for (`RowReads::seq`).
    seq: u64,
    /// The project and directory it was asked in.
    project: ProjectId,
    dir: PathBuf,
    /// Each worktree's path and row, in [`main_then_newest`]'s order, or why
    /// there are none.
    rows: Result<Vec<(PathBuf, String)>, String>,
}

/// The reads `W l` has started.
#[derive(Default)]
pub(super) struct RowReads {
    /// Where they land. Drained by [`App::apply_worktree_rows`], which keeps
    /// only `seq`'s.
    pub(super) results: Landing<WorktreeRows>,
    /// The `W l` pressed last; rows read for any other are stale.
    seq: u64,
}

/// Order `dated`, as [`crate::git::worktree::list`] gives it, the way the
/// picker lists it: git's first entry stays first, the main worktree (or a
/// bare repo's own), the source the rest branch from; then the one updated
/// last, a tree with no time last.
fn main_then_newest(dated: &mut [(Worktree, Option<SystemTime>)]) {
    if let Some((_, linked)) = dated.split_first_mut() {
        linked.sort_by_key(|(_, at)| std::cmp::Reverse(*at));
    }
}

/// The rows for `dir`'s repo, dated as of `now` in `tz`: each tree is walked
/// on a thread of its own.
fn read_rows(
    dir: &Path,
    now: SystemTime,
    tz: &jiff::tz::TimeZone,
) -> Option<Vec<(PathBuf, String)>> {
    let worktrees = crate::git::worktree::list(dir)?;
    let times: Vec<Option<SystemTime>> = std::thread::scope(|scope| {
        let mut dating = Vec::with_capacity(worktrees.len());
        for (i, wt) in worktrees.iter().enumerate() {
            // A bare repo's entry, git's first, has no working tree to date.
            let bare = i == 0 && !wt.primary;
            dating.push(scope.spawn(move || {
                (!bare)
                    .then(|| crate::git::last_updated::last_updated(&wt.path))
                    .flatten()
            }));
        }
        dating
            .into_iter()
            .map(|thread| thread.join().ok().flatten())
            .collect()
    });
    let mut dated: Vec<_> = worktrees.into_iter().zip(times).collect();
    main_then_newest(&mut dated);
    let labels: Vec<String> = dated
        .iter()
        .map(|(_, at)| updated_label(*at, now, tz))
        .collect();
    let entries: Vec<(&Worktree, &str)> = dated
        .iter()
        .zip(&labels)
        .map(|((wt, _), label)| (wt, label.as_str()))
        .collect();
    let rows = worktree_rows(&entries, dir);
    Some(
        dated
            .iter()
            .map(|(wt, _)| wt.path.clone())
            .zip(rows)
            .collect(),
    )
}

/// The widths the list pads its columns to, so each starts in one column on
/// every row.
#[derive(Default)]
struct Widths {
    number: usize,
    branch: usize,
    head: usize,
    updated: usize,
}

impl Widths {
    /// The widest of each column over `entries`, a branch counted as far as
    /// [`BRANCH_MAX`].
    fn of(entries: &[(&Worktree, &str)]) -> Self {
        let widest =
            |width: fn(&(&Worktree, &str)) -> usize| entries.iter().map(width).max().unwrap_or(0);
        Self {
            number: entries.len().to_string().len() + 2,
            branch: widest(|(wt, _)| wt.branch.chars().count().min(BRANCH_MAX)),
            head: widest(|(wt, _)| wt.head.chars().count()),
            updated: widest(|(_, updated)| updated.chars().count()),
        }
    }
}

/// `text` whole when it is at most `max` characters, else its first ones and
/// `…`, `max` in all.
fn cut(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// The list's rows for `entries`, each worktree with its updated label, in
/// columns that line up.
fn worktree_rows(entries: &[(&Worktree, &str)], cur_dir: &Path) -> Vec<String> {
    let widths = Widths::of(entries);
    entries
        .iter()
        .enumerate()
        .map(|(i, (wt, updated))| worktree_row(i, wt, updated, cur_dir, &widths))
        .collect()
}

/// When a tree was updated, local time then how long ago:
/// `2026-11-14 17:50   12m ago`, or `—` for a tree with no time.
fn updated_label(at: Option<SystemTime>, now: SystemTime, tz: &jiff::tz::TimeZone) -> String {
    let Some(at) = at else {
        return "—".to_owned();
    };
    let local = jiff::Timestamp::try_from(at).map_or_else(
        |_| String::new(),
        |ts| {
            ts.to_zoned_datetime(tz.clone())
                .strftime("%Y-%m-%d %H:%M")
                .to_string()
        },
    );
    let secs = now.duration_since(at).unwrap_or_default().as_secs();
    let ago = match secs {
        0..60 => "<1m".to_owned(),
        60..3_600 => format!("{}m", secs / 60),
        3_600..86_400 => format!("{}h", secs / 3_600),
        _ => format!("{}d", secs / 86_400),
    };
    format!("{local} {ago:>4} ago")
}

/// One `W l` picker row: `[n]  branch  head  updated  path`, each padded to
/// `widths` (the number and the updated label to the right), marked
/// ` (main worktree)` for the repo's main checkout and ` ← current` for the
/// one the focused column sits in. The branch column names whatever is
/// checked out there, so without the main marker a main worktree holding a
/// feature branch reads exactly like a linked one — and then "where do I
/// switch back to?" has no answer on screen.
///
/// The path is tilde-collapsed like every other user-facing path display; the
/// switch target comes from `state.pending_worktrees`, which keeps the real
/// absolute paths, so shortening the label can't misdirect a jump.
fn worktree_row(i: usize, wt: &Worktree, updated: &str, cur_dir: &Path, widths: &Widths) -> String {
    let number = format!("[{}]", i + 1);
    format!(
        "  {number:>nw$}  {:<bw$}  {:<hw$}  {updated:>uw$}  {}{}{}",
        cut(&wt.branch, BRANCH_MAX),
        wt.head,
        crate::paths::display_tilde(&wt.path),
        if wt.primary { " (main worktree)" } else { "" },
        if wt.path == cur_dir {
            " ← current"
        } else {
            ""
        },
        nw = widths.number,
        bw = widths.branch,
        hw = widths.head,
        uw = widths.updated,
    )
}

impl App {
    /// W l — read and date the focused column's worktrees on a worker
    /// ([`read_rows`]); the picker opens when they land
    /// ([`App::apply_worktree_rows`]). A `W l` since supersedes one still
    /// being read.
    pub fn worktree_list(&mut self) {
        self.clear_pending_pickers();
        self.runtime.worktree_rows.seq += 1;
        let seq = self.runtime.worktree_rows.seq;
        let project = self.state.active;
        let dir = self.state.cur().listing.dir.clone();
        let results = self
            .runtime
            .worktree_rows
            .results
            .sender(self.runtime.pane_wake_tx.clone(), Wake::WorktreeRows);
        let cooking = self.start_cooking();
        let asked = dir.clone();
        let work = move || {
            let _cooking = cooking;
            let tz = jiff::tz::TimeZone::system();
            let rows = read_rows(&dir, SystemTime::now(), &tz)
                .ok_or_else(|| "not in a git repository (or no worktrees)".to_string());
            WorktreeRows {
                seq,
                project,
                dir,
                rows,
            }
        };
        spawn_worker(results, work, move |why| WorktreeRows {
            seq,
            project,
            dir: asked,
            rows: Err(format!("W l: {why}")),
        });
    }

    /// Open the picker on the rows read for the `W l` pressed last, while
    /// its project is in view and its column is still where it was asked.
    /// Drained every pre-recv scan. Returns whether the frame changed.
    pub(crate) fn apply_worktree_rows(&mut self) -> bool {
        let landed = self.runtime.worktree_rows.results.drain();
        let latest = self.runtime.worktree_rows.seq;
        let Some(found) = landed.into_iter().find(|read| read.seq == latest) else {
            return false;
        };
        // Another project's `W l`: its column isn't in view to say anything.
        if found.project != self.state.active {
            return false;
        }
        if found.dir != self.state.cur().listing.dir {
            self.state
                .flash_info("W l: the column moved while its worktrees were read; press W l again");
            return true;
        }
        let rows = match found.rows {
            Ok(rows) => rows,
            Err(why) => {
                self.state.flash_error(why);
                return true;
            }
        };
        // The cursor starts on the worktree the focused column is in, so the
        // highlight reflects "where I am", else on the first row.
        let start = rows
            .iter()
            .position(|(path, _)| *path == found.dir)
            .unwrap_or(0);
        let (paths, lines): (Vec<_>, Vec<_>) = rows.into_iter().unzip();
        self.clear_pending_pickers();
        self.state.pending_worktrees = Some(paths);
        let mut view = pager::PagerView::new_plain(TITLE, lines);
        // A highlighted picker row (j/k move it, Enter switches to it); `/`
        // search syncs the cursor to its match (see
        // `handle_pager_search_typing`). Mirrors the jump-history popup.
        view.picker_cursor = Some(start);
        view.picker = Some(pager::PickerKind::Worktrees);
        view.no_history = true;
        view.show_line_numbers = false;
        view.wrap = false;
        self.set_pager(view);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// Worktrees read for a `W l` land after the column has moved: the
    /// picker isn't opened for a place the user has left, and the user is
    /// told, never left with nothing.
    #[test]
    fn rows_for_a_column_that_moved_say_so() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let dir = std::fs::canonicalize(tmp.path()).unwrap();
            std::fs::create_dir(dir.join("elsewhere")).unwrap();
            let mut app = App::test_app(dir.clone());
            app.runtime.worktree_rows.seq += 1;
            let rows = WorktreeRows {
                seq: app.runtime.worktree_rows.seq,
                project: app.state.active,
                dir: dir.clone(),
                rows: Ok(vec![(dir.clone(), "  [1]  main".into())]),
            };
            app.state
                .chdir_side(super::super::state::Side::Left, &dir.join("elsewhere"))
                .unwrap();
            let tx = app
                .runtime
                .worktree_rows
                .results
                .sender(None, Wake::WorktreeRows);
            let _ = tx.send(rows);
            assert!(app.apply_worktree_rows(), "the frame says nothing");
            assert!(
                app.view.project().pager.is_none(),
                "a picker for the old place"
            );
            let flash = app.flash_text().unwrap_or_default().to_owned();
            assert!(flash.contains("W l"), "{flash:?}");
        });
    }

    /// One row alone, its columns unpadded.
    fn worktree_row(i: usize, wt: &Worktree, updated: &str, cur_dir: &Path) -> String {
        super::worktree_row(i, wt, updated, cur_dir, &Widths::default())
    }

    fn wt(path: &str, branch: &str, primary: bool) -> Worktree {
        Worktree {
            path: std::path::PathBuf::from(path),
            head: "abc1234".to_string(),
            branch: branch.to_string(),
            primary,
        }
    }

    /// The whole point of the marker: the main worktree is identifiable even
    /// when the branch checked out in it isn't the default one.
    #[test]
    fn main_worktree_row_is_marked_whatever_branch_it_holds() {
        let row = worktree_row(
            0,
            &wt("/src/proj", "fold-rule-8", true),
            "—",
            Path::new("/nope"),
        );
        assert!(
            row.contains("(main worktree)"),
            "main worktree row must say so: {row}"
        );
        assert!(row.contains("fold-rule-8"), "branch still shown: {row}");
    }

    #[test]
    fn linked_worktree_row_is_not_marked_main() {
        let row = worktree_row(
            1,
            &wt("/src/proj.worktrees/feat", "feat", false),
            "—",
            Path::new("/nope"),
        );
        assert!(
            !row.contains("(main worktree)"),
            "a linked worktree is not the main one: {row}"
        );
    }

    /// A bare repo has no working tree to mark, and its row already reads
    /// `(bare)` — so the marker must not claim otherwise.
    #[test]
    fn bare_repo_row_is_not_marked_main() {
        let row = worktree_row(
            0,
            &wt("/src/proj.git", "(bare)", false),
            "—",
            Path::new("/nope"),
        );
        assert!(row.contains("(bare)"), "bare label kept: {row}");
        assert!(
            !row.contains("(main worktree)"),
            "a bare repo has no main worktree: {row}"
        );
    }

    /// Paths under `$HOME` collapse to `~/…` like every other user-facing path
    /// display (DESIGN.md), and the markers still land after the shortened path.
    #[test]
    fn row_path_is_tilde_collapsed() {
        let Some(home) = std::env::var_os("HOME") else {
            return;
        };
        let home = home.to_string_lossy().trim_end_matches('/').to_string();
        let path = format!("{home}/src/proj");
        let row = worktree_row(0, &wt(&path, "fold-rule-8", true), "—", Path::new(&path));
        assert!(
            row.contains("~/src/proj (main worktree) ← current"),
            "path should be tilde-collapsed with markers intact: {row}"
        );
        assert!(!row.contains(&home), "absolute home prefix leaked: {row}");
    }

    #[test]
    fn row_path_outside_home_is_left_absolute() {
        let row = worktree_row(
            0,
            &wt("/srv/checkout", "main", true),
            "—",
            Path::new("/nope"),
        );
        assert!(
            row.contains("/srv/checkout"),
            "a non-home path stays as-is: {row}"
        );
    }

    #[test]
    fn both_markers_appear_when_the_user_is_in_the_main_worktree() {
        let row = worktree_row(
            0,
            &wt("/src/proj", "main", true),
            "—",
            Path::new("/src/proj"),
        );
        assert!(
            row.ends_with("(main worktree) ← current"),
            "main marker precedes the current marker: {row}"
        );
    }

    #[test]
    fn the_main_worktree_comes_first_then_the_tree_updated_last() {
        let at = |secs| Some(SystemTime::UNIX_EPOCH + Duration::from_secs(secs));
        let mut dated = vec![
            (wt("/main", "main", true), at(100)),
            (wt("/gone", "gone", false), None),
            (wt("/new", "new", false), at(300)),
            (wt("/mid", "mid", false), at(200)),
            (wt("/old", "old", false), at(50)),
        ];
        main_then_newest(&mut dated);
        let order: Vec<_> = dated.iter().map(|(wt, _)| wt.branch.as_str()).collect();
        assert_eq!(order, ["main", "new", "mid", "old", "gone"]);
    }

    /// The main worktree leads even when it holds another branch, or is the
    /// one updated least.
    #[test]
    fn the_main_worktree_leads_whatever_it_holds_and_however_old() {
        let at = |secs| Some(SystemTime::UNIX_EPOCH + Duration::from_secs(secs));
        let mut dated = vec![
            (wt("/main", "feat/x", true), None),
            (wt("/new", "new", false), at(300)),
        ];
        main_then_newest(&mut dated);
        assert!(dated[0].0.primary, "{:?}", dated[0].0.path);
    }

    // ── The list as the user drives it (#2098) ──

    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn press(app: &mut App, code: KeyCode) {
        app.handle_key(KeyEvent::new(code, KeyModifiers::empty()))
            .expect("a key in the list");
        app.land_open_folders();
    }

    fn cursor(app: &App) -> usize {
        app.view
            .project()
            .pager
            .as_ref()
            .and_then(|v| v.picker_cursor)
            .expect("the list is open")
    }

    /// A `W l` list of one row per `branches`, each a directory of its own,
    /// the first the column's, as `W l` opens it. `test` gets the paths.
    fn with_list(branches: &[&str], test: impl FnOnce(&mut App, &[PathBuf])) {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let dir = std::fs::canonicalize(tmp.path()).unwrap();
            let paths: Vec<PathBuf> = (0..branches.len())
                .map(|i| {
                    let path = if i == 0 {
                        dir.clone()
                    } else {
                        dir.join(format!("wt{i}"))
                    };
                    std::fs::create_dir_all(&path).unwrap();
                    path
                })
                .collect();
            let rows = paths
                .iter()
                .zip(branches)
                .enumerate()
                .map(|(i, (path, branch))| (path.clone(), format!("  [{}]  {branch}", i + 1)))
                .collect();
            let mut app = App::test_app(dir.clone());
            app.runtime.worktree_rows.seq += 1;
            let tx = app
                .runtime
                .worktree_rows
                .results
                .sender(None, Wake::WorktreeRows);
            let _ = tx.send(WorktreeRows {
                seq: app.runtime.worktree_rows.seq,
                project: app.state.active,
                dir,
                rows: Ok(rows),
            });
            assert!(app.apply_worktree_rows(), "the list opens");
            test(&mut app, &paths);
        });
    }

    fn twelve() -> Vec<String> {
        (1..=12).map(|i| format!("feat/item-{i:02}")).collect()
    }

    /// The screen, one string per row, drawn at 120 by 40.
    fn screen(app: &mut App) -> Vec<(String, Vec<ratatui::style::Color>)> {
        app.view.term_size = (120, 40);
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
        terminal.draw(|f| app.render(f)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..40u16)
            .map(|y| {
                let cells: Vec<_> = (0..120u16).map(|x| buffer[(x, y)].clone()).collect();
                (
                    cells.iter().map(ratatui::buffer::Cell::symbol).collect(),
                    cells.iter().map(|c| c.bg).collect(),
                )
            })
            .collect()
    }

    #[test]
    fn g_and_gg_take_the_cursor_to_the_last_and_first_rows() {
        let branches = twelve();
        let branches: Vec<&str> = branches.iter().map(String::as_str).collect();
        with_list(&branches, |app, _| {
            press(app, KeyCode::Char('G'));
            assert_eq!(cursor(app), 11, "G goes to the last row");
            press(app, KeyCode::Char('g'));
            press(app, KeyCode::Char('g'));
            assert_eq!(cursor(app), 0, "gg goes to the first");
            press(app, KeyCode::End);
            assert_eq!(cursor(app), 11, "End as G");
            press(app, KeyCode::Home);
            assert_eq!(cursor(app), 0, "Home as gg");
        });
    }

    /// After a search, moving the cursor leaves the first match drawn as a
    /// match, not in the cursor's colour: one row looks selected.
    #[test]
    fn after_a_search_only_the_cursor_row_wears_the_cursor_colour() {
        let branches = [
            "main",
            "fix/one",
            "feat/a",
            "fix/two",
            "feat/b",
            "fix/three",
            "feat/c",
            "feat/d",
            "feat/e",
            "fix/four",
            "feat/f",
            "feat/g",
        ];
        with_list(&branches, |app, _| {
            for c in "/fix".chars() {
                press(app, KeyCode::Char(c));
            }
            press(app, KeyCode::Enter);
            assert_eq!(
                cursor(app),
                1,
                "the search lands the cursor on its first match"
            );
            press(app, KeyCode::Char('j'));
            assert_eq!(cursor(app), 2);
            let cursor_bg = app.view.theme.cursor_bg;
            let rows = screen(app);
            let in_cursor_colour: Vec<&str> = branches
                .iter()
                .filter(|branch| {
                    let label = format!("{branch} ");
                    rows.iter().any(|(text, bgs)| {
                        text.find(&label)
                            .is_some_and(|at| bgs[text[..at].chars().count()] == cursor_bg)
                    })
                })
                .copied()
                .collect();
            assert_eq!(in_cursor_colour, ["feat/a"], "only the cursor's row");
        });
    }

    /// `n` and `N` take the cursor to the next and previous match.
    #[test]
    fn n_and_shift_n_take_the_cursor_from_match_to_match() {
        let branches = [
            "main",
            "fix/one",
            "feat/a",
            "fix/two",
            "feat/b",
            "fix/three",
        ];
        with_list(&branches, |app, _| {
            for c in "/fix".chars() {
                press(app, KeyCode::Char(c));
            }
            press(app, KeyCode::Enter);
            press(app, KeyCode::Char('n'));
            assert_eq!(cursor(app), 3, "n");
            press(app, KeyCode::Char('n'));
            assert_eq!(cursor(app), 5);
            press(app, KeyCode::Char('N'));
            assert_eq!(cursor(app), 3, "N");
        });
    }

    /// A number then Enter picks that row, past 9 too; the number shows while
    /// it's typed, and Esc drops it.
    #[test]
    fn a_number_then_enter_switches_to_that_row() {
        let branches = twelve();
        let branches: Vec<&str> = branches.iter().map(String::as_str).collect();
        with_list(&branches, |app, paths| {
            press(app, KeyCode::Char('1'));
            press(app, KeyCode::Char('2'));
            assert!(
                app.view.project().pager.is_some(),
                "a digit alone picks nothing"
            );
            assert!(
                screen(app).iter().any(|(text, _)| text.contains("12_")),
                "the typed number is shown"
            );
            press(app, KeyCode::Enter);
            assert!(app.view.project().pager.is_none(), "Enter picks");
            assert_eq!(app.state.cur().listing.dir, paths[11]);
        });
        with_list(&branches, |app, paths| {
            press(app, KeyCode::Char('3'));
            press(app, KeyCode::Esc);
            assert!(
                app.view.project().pager.is_some(),
                "Esc drops the number, not the list"
            );
            assert!(
                !screen(app).iter().any(|(text, _)| text.contains("3_")),
                "and the number is gone"
            );
            press(app, KeyCode::Char('4'));
            press(app, KeyCode::Enter);
            assert_eq!(app.state.cur().listing.dir, paths[3], "one digit and Enter");
        });
        with_list(&branches, |app, paths| {
            press(app, KeyCode::Char('9'));
            press(app, KeyCode::Char('9'));
            press(app, KeyCode::Enter);
            assert!(
                app.view.project().pager.is_some(),
                "no row 99: the list stays"
            );
            assert_eq!(app.state.cur().listing.dir, paths[0]);
        });
    }

    /// The rows for `worktrees`, each dated `updated`, as the list shows them.
    fn rows_of(worktrees: &[Worktree], updated: &[&str], cur_dir: &Path) -> Vec<String> {
        let entries: Vec<(&Worktree, &str)> =
            worktrees.iter().zip(updated.iter().copied()).collect();
        worktree_rows(&entries, cur_dir)
    }

    /// The column, in characters, where `part` starts in `row`.
    fn column(row: &str, part: &str) -> usize {
        let at = row
            .find(part)
            .unwrap_or_else(|| panic!("{part:?} in {row:?}"));
        row[..at].chars().count()
    }

    /// Number, branch, hash, date, age and path each start in one column on
    /// every row, rows 10 on and a long branch included.
    #[test]
    fn every_rows_columns_line_up() {
        let long = "feat/a-branch-name-much-longer-than-any-other-in-this-list-of-worktrees";
        let worktrees: Vec<Worktree> = (0..12)
            .map(|i| Worktree {
                path: PathBuf::from(format!("/w/proj.worktrees/t{i}")),
                head: format!("{:07x}", 0xabc_0000 + i),
                branch: if i == 4 {
                    long.to_string()
                } else {
                    format!("b{i}")
                },
                primary: false,
            })
            .collect();
        let updated: Vec<&str> = (0..12)
            .map(|i| match i % 3 {
                0 => "2026-11-14 17:40  12m ago",
                1 => "2026-11-02 09:05  40d ago",
                _ => "—",
            })
            .collect();
        let rows = rows_of(&worktrees, &updated, Path::new("/nope"));
        let first = &rows[0];
        for (i, (row, wt)) in rows.iter().zip(&worktrees).enumerate() {
            assert_eq!(
                column(row, "]"),
                column(first, "]"),
                "number, row {}: {row}",
                i + 1
            );
            assert_eq!(
                column(row, &wt.head),
                column(first, &worktrees[0].head),
                "hash, row {}: {row}",
                i + 1
            );
            assert_eq!(
                column(row, "/w/"),
                column(first, "/w/"),
                "path, row {}: {row}",
                i + 1
            );
            if row.contains(" ago") {
                assert_eq!(
                    column(row, " ago"),
                    column(first, " ago"),
                    "age, row {}: {row}",
                    i + 1
                );
            }
        }
        assert!(rows[4].contains('…'), "a long branch is cut: {}", rows[4]);
    }

    #[test]
    fn the_updated_column_reads_local_time_then_how_long_ago() {
        let tz = jiff::tz::TimeZone::fixed(jiff::tz::Offset::from_hours(-5).unwrap());
        let at = SystemTime::UNIX_EPOCH + Duration::from_mins(29_386_000);
        let label = |later| updated_label(Some(at), at + Duration::from_secs(later), &tz);
        assert_eq!(label(30), "2025-11-14 17:40  <1m ago");
        assert_eq!(label(12 * 60), "2025-11-14 17:40  12m ago");
        assert_eq!(label(3 * 3_600), "2025-11-14 17:40   3h ago");
        assert_eq!(label(40 * 86_400), "2025-11-14 17:40  40d ago");
        assert_eq!(updated_label(None, at, &tz), "—");
    }
}
