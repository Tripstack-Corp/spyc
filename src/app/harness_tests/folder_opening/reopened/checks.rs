//! What a second reader pressed `^s r` on: a file that has become another one,
//! an agent's list over the user's, keys typed ahead, and a random walk against
//! a model.

use super::*;
use crate::app::state::ProjectId;

/// Put another file at `path`, as a program that saves by renaming does.
fn put_another_at(path: &Path) {
    let new = path.with_file_name("being-written");
    std::fs::write(&new, "another file\n").unwrap();
    std::fs::rename(&new, path).unwrap();
}

/// `dd` acts on the picks, so one never names a file that has come since by the
/// name of the one picked (`Entry::is_still`).
#[test]
fn a_file_that_is_another_one_by_now_is_not_picked() {
    with_list(|on, list| {
        make_it_ones_own(on, list);
        press(on, "^s x");
        put_another_at(&list.join("b.txt"));
        press_and_land(on, "^s r");
        assert!(has_b(on), "{}", on.said());
        assert_eq!(look(on).picks, [list.join("e.txt")]);
        assert!(on.said().contains("1 pick"), "{}", on.said());
    });
}

/// A pick whose file had gone by the time the list closed names none, whatever
/// has its name later.
#[test]
fn a_pick_with_no_file_as_the_list_closed_stays_out() {
    with_list(|on, list| {
        make_it_ones_own(on, list);
        std::fs::remove_file(list.join("b.txt")).unwrap();
        press(on, "^s x");
        std::fs::write(list.join("b.txt"), "x").unwrap();
        press_and_land(on, "^s r");
        assert_eq!(look(on).picks, [list.join("e.txt")]);
    });
}

/// `dd` typed as the list opens is about the picks and the file it had. Where
/// they aren't all there it asks about nothing, and spyc says so.
#[test]
fn a_delete_typed_ahead_is_not_of_another_file() {
    type Change = (&'static str, fn(&Path));
    let changes: [Change; 4] = [
        ("the picks have gone", |list| {
            std::fs::remove_file(list.join("b.txt")).unwrap();
            std::fs::remove_file(list.join("e.txt")).unwrap();
        }),
        ("a pick is another file", |list| {
            put_another_at(&list.join("b.txt"));
        }),
        ("the cursor's file has gone", |list| {
            std::fs::remove_file(list.join("d.txt")).unwrap();
        }),
        ("the cursor's file is another", |list| {
            put_another_at(&list.join("d.txt"));
        }),
    ];
    for (what, change) in changes {
        with_list(|on, list| {
            make_it_ones_own(on, list);
            press(on, "^s x");
            change(list);
            let slow = ReadWatch::holding(list);
            press(on, "^s r");
            slow.until_held();
            press(on, "dd");
            slow.let_go();
            land_all(on);
            assert!(has_b(on), "{what}: {}", on.said());
            assert_eq!(on.asked_to_delete(), None, "{what}");
            assert!(on.said().contains("was ignored"), "{what}: {}", on.said());
        });
    }
    with_list(|on, list| {
        make_it_ones_own(on, list);
        press(on, "^s x");
        let slow = ReadWatch::holding(list);
        press(on, "^s r");
        slow.until_held();
        press(on, "dd");
        slow.let_go();
        land_all(on);
        let picked = [list.join("b.txt"), list.join("e.txt")];
        // Picks have no order.
        let mut asked = on.asked_to_delete().unwrap_or_default().to_vec();
        asked.sort();
        assert_eq!(asked, picked, "all is there");
    });
}

/// It lands beside the archive, with the cursor on that: `dd` typed for a
/// member isn't for the whole archive.
#[test]
fn a_delete_typed_ahead_is_not_of_the_archive_it_was_in() {
    with_list(|on, list| {
        let zip = list.join("pkg.zip");
        super::super::super::archive::build_zip(&zip);
        open_b(on, list);
        land_all(on);
        on.on(&zip);
        press(on, "\n");
        crate::patience::until("the archive to open", Duration::from_millis(1), || {
            on.pass();
            on.dir().starts_with(&zip)
        });
        press(on, "^s x ^s r dd");
        land_all(on);
        assert_eq!(look(on).on, Some(zip), "{}", on.said());
        assert_eq!(on.asked_to_delete(), None);
    });
}

/// An agent's list takes the place of the user's, who didn't ask for it. `^s x`
/// closes the agent's and `^s r` opens the user's, however many the agent
/// opened. The agent's own is not in its place.
#[test]
fn a_list_an_agents_list_took_the_place_of_opens_again() {
    for more in [0, 1] {
        with_list(|on, list| {
            make_it_ones_own(on, list);
            let before = look(on);
            let _first = serve(on, open_in_b(&on.other()), None);
            land_all(on);
            assert_eq!(look(on).dir, on.other(), "premise: {}", on.said());
            for _ in 0..more {
                let _next = serve(on, open_in_b(&on.sub.clone()), None);
                land_all(on);
            }
            assert!(on.said().contains("^s r"), "it says how: {}", on.said());
            press(on, "^s x");
            assert!(is_closed(on));
            press_and_land(on, "^s r");
            assert!(has_b(on), "{}", on.said());
            assert_eq!(look(on), before);
            // It is the user's again.
            press(on, "^s x");
            press_and_land(on, "^s r");
            assert_eq!(look(on), before);
        });
    }
}

/// The user's own list in the agent's place is what they had last.
#[test]
fn a_list_the_user_put_in_an_agents_place_is_the_last_one() {
    with_list(|on, list| {
        make_it_ones_own(on, list);
        let _answer = serve(on, open_in_b(&on.other()), None);
        land_all(on);
        let sub = on.sub.clone();
        open_b(on, &sub);
        land_all(on);
        press(on, "^s x");
        press_and_land(on, "^s r");
        assert_eq!(look(on).dir, sub, "{}", on.said());
    });
}

/// `=h` shows the harpooned files alone, whose list comes after the folder.
#[test]
fn a_harpoon_filter_shows_what_it_showed() {
    with_list(|on, list| {
        gix::init(list).unwrap();
        open_b(on, list);
        land_all(on);
        on.on(&list.join("c.md"));
        press(on, "Ha");
        on.keys("=h\n");
        let before = look(on);
        assert_eq!(before.rows, ["c.md"], "premise: {}", on.said());
        press(on, "^s x");
        press_and_land(on, "^s r");
        assert_eq!(look(on), before, "{}", on.said());
    });
}

/// Under `=git` nothing is listed until the walk lands. Closed again before
/// that, it still knows the cursor's file and the picks.
#[test]
fn a_git_filter_closed_before_its_walk_keeps_the_cursor() {
    with_list(|on, list| {
        gix::init(list).unwrap();
        open_b(on, list);
        land_all(on);
        on.on(&list.join("b.txt"));
        press(on, "t");
        on.on(&list.join("d.txt"));
        let col = on.app.state.col_mut(Side::Right);
        col.temp_filter = Some("git".into());
        for _ in 0..3 {
            press(on, "^s x");
            press_and_land(on, "^s r");
        }
        let col = on.app.state.col(Side::Right);
        assert_eq!(col.temp_filter.as_deref(), Some("git"));
        assert_eq!(col.picks.sorted(), [list.join("b.txt")]);
        let on_file = col.restored_cursor.as_ref().map(|at| at.name.clone());
        let row = col.rows.get(col.cursor.index);
        let on_row = row.and_then(|row| row.path.file_name().map(Into::into));
        assert_eq!(on_file.or(on_row), Some("d.txt".into()));
    });
}

/// What the right column holds, by the model.
#[derive(Debug, Clone, PartialEq)]
enum Right {
    Nothing,
    Preview {
        file: PathBuf,
        side: Side,
    },
    List {
        dir: PathBuf,
        picks: Vec<PathBuf>,
        side: Side,
    },
}

/// Who opened the list there.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Whose {
    Users,
    Agents,
    /// An agent's, in the place of the user's.
    OverUsers,
}

#[derive(Debug, Clone)]
struct Model {
    right: Right,
    whose: Whose,
    displaced: Option<Right>,
    closed: Option<Right>,
}

impl Model {
    const fn new() -> Self {
        Self {
            right: Right::Nothing,
            whose: Whose::Users,
            displaced: None,
            closed: None,
        }
    }

    const fn has_list(&self) -> bool {
        matches!(self.right, Right::List { .. })
    }

    fn turn_to(&mut self, to: Side) {
        if let Right::Preview { side, .. } | Right::List { side, .. } = &mut self.right {
            *side = to;
        }
    }

    fn take(&mut self) -> Right {
        std::mem::replace(&mut self.right, Right::Nothing)
    }

    /// `^s |`, from `a`, on `file`.
    fn preview(&mut self, file: &Path) {
        match &mut self.right {
            Right::List { .. } => {}
            Right::Preview { file: shown, .. } if shown == file => self.closed = Some(self.take()),
            Right::Preview { file: shown, .. } => *shown = file.to_path_buf(),
            Right::Nothing => {
                self.right = Right::Preview {
                    file: file.to_path_buf(),
                    side: Side::Left,
                }
            }
        }
    }

    fn open(&mut self, dir: &Path, agents: bool) {
        let covered = self.take();
        let is_preview = matches!(covered, Right::Preview { .. });
        if agents {
            self.whose = match (&covered, self.whose) {
                (Right::List { .. }, Whose::Users) => {
                    self.closed = Some(covered.clone());
                    Whose::OverUsers
                }
                (Right::List { .. }, whose) => whose,
                _ => Whose::Agents,
            };
            if is_preview {
                self.displaced = Some(covered);
            }
        } else {
            let displaced = self.displaced.take();
            if let Some(preview) = is_preview.then_some(covered).or(displaced) {
                self.closed = Some(preview);
            }
            self.whose = Whose::Users;
        }
        self.right = Right::List {
            dir: dir.to_path_buf(),
            picks: Vec::new(),
            side: Side::Right,
        };
    }

    /// `^s x`.
    fn close_list(&mut self) {
        if !self.has_list() {
            return;
        }
        let list = self.take();
        if self.whose != Whose::OverUsers {
            self.closed = Some(list);
        }
        self.whose = Whose::Users;
        if let Some(preview) = self.displaced.take() {
            self.right = preview;
        }
    }

    /// `^s r`.
    fn reopen(&mut self, narrow: bool) {
        if self.right == Right::Nothing
            && let Some(closed) = self.closed.take()
        {
            self.right = closed;
            self.whose = Whose::Users;
            if narrow {
                self.turn_to(Side::Left);
            }
        }
    }
}

fn right(on: &Loop) -> Right {
    let split = on.app.state.active_project().vsplit;
    let list = on.app.state.get_col(Side::Right);
    let shown = preview(on);
    assert!(list.is_none() || shown.is_none(), "one thing in the slot");
    assert_eq!(split.is_some(), list.is_some() || shown.is_some());
    let Some(side) = split.map(|split| split.focus) else {
        return Right::Nothing;
    };
    match (list, shown) {
        (Some(col), _) => Right::List {
            dir: col.listing.dir.clone(),
            picks: col.picks.sorted(),
            side,
        },
        (_, file) => Right::Preview {
            file: file.unwrap(),
            side,
        },
    }
}

/// One step of the walk, on spyc and on the model of the project in view.
fn step(on: &mut Loop, model: &mut Model, narrow: &mut bool, pick: u64, more: usize) -> String {
    let a = on.app.state.col(Side::Left).listing.dir.clone();
    let root = on.here.parent().unwrap().to_path_buf();
    let dir = root.join(["other", "list", "here/sub"][more % 3]);
    let file = a.join(["p0.txt", "p1.md", "p2.csv"][more % 3]);
    let side = [Side::Left, Side::Right][more / 3 % 2];
    if model.right != Right::Nothing {
        let to = if (3..=4).contains(&pick) {
            side
        } else {
            Side::Left
        };
        press(on, if to == Side::Left { "^a a" } else { "^a b" });
        model.turn_to(to);
    }
    let said = match pick {
        0 | 1 => {
            on.on(&file);
            press_and_land(on, "^s |");
            model.preview(&file);
            format!("^s | on {}", file.display())
        }
        2 => {
            open_b(on, &dir);
            land_all(on);
            model.open(&dir, false);
            format!("^s n in {}", dir.display())
        }
        3 => {
            if model.has_list() {
                press(on, "^s x");
            }
            model.close_list();
            format!("^s x from {side:?}")
        }
        4 => {
            if matches!(model.right, Right::Preview { .. }) && side == Side::Right {
                press(on, "q");
                model.closed = Some(model.take());
            }
            "q in a preview".into()
        }
        5..=7 => {
            press_and_land(on, "^s r");
            model.reopen(*narrow);
            "^s r".into()
        }
        8 => {
            let _answer = serve(on, open_in_b(&dir), None);
            land_all(on);
            model.open(&dir, true);
            format!("an agent opens {}", dir.display())
        }
        9 => {
            if let Right::List { dir, picks, side } = &mut model.right {
                press(on, "^a b");
                *side = Side::Right;
                let file = dir.join("p0.txt");
                on.on(&file);
                press(on, "t");
                if picks.is_empty() {
                    picks.push(file);
                } else {
                    picks.clear();
                }
            }
            "t in b".into()
        }
        10 => {
            *narrow = !*narrow;
            on.app.handle_resize(
                if *narrow { 38 } else { 140 },
                if *narrow { 24 } else { 40 },
            );
            format!("narrow: {narrow}")
        }
        _ => {
            // Given up before it opens, a list is still the one closed last.
            let list = matches!(
                model.closed,
                Some(Right::List {
                    side: Side::Right,
                    ..
                })
            );
            if model.right == Right::Nothing && list && !*narrow {
                press(on, "^s r");
                on.press(KeyCode::Esc);
            }
            "^s r Esc".into()
        }
    };
    format!("{said} ({})", on.said())
}

/// At most one thing is in the slot, what comes back is what the model names
/// and no project has anything of another.
#[test]
fn a_random_walk_goes_as_the_model_does() {
    for seed in 1..=40_u64 {
        with_list(|on, list| {
            let other = on.other();
            for dir in [&on.here, &on.sub, &other, &list.to_path_buf()] {
                for name in ["p0.txt", "p1.md", "p2.csv"] {
                    std::fs::write(dir.join(name), "# one\n\ntwo,three\n").unwrap();
                }
            }
            on.app.state.refresh_listing();
            let first = on.app.state.active;
            let second = on.app.add_test_project(&other);
            let mut models: Vec<(ProjectId, Model)> =
                vec![(first, Model::new()), (second, Model::new())];
            on.app.switch_project(second);
            on.app.state.refresh_listing();
            let (mut at, mut narrow) = (1, false);
            let mut random = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
            let mut next = |below: u64| {
                random ^= random << 13;
                random ^= random >> 7;
                random ^= random << 17;
                (random >> 11) % below
            };
            let mut done = Vec::new();
            for _ in 0..60 {
                let pick = next(13);
                if pick == 12 {
                    at = 1 - at;
                    on.app.switch_project(models[at].0);
                    done.push(format!("to project {at}"));
                } else {
                    let more = usize::try_from(next(6)).unwrap();
                    done.push(step(on, &mut models[at].1, &mut narrow, pick, more));
                }
                land_all(on);
                let model = &models[at].1;
                assert_eq!(right(on), model.right, "seed {seed}: {done:#?}");
            }
        });
    }
}
