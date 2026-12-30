//! Keys in any order as files are slow to come (#2837), against a simple model of
//! who each key is for: the list, a file still on its way, its view, the split's
//! file or its view. A file that lands late opens over nothing. Behind a removal
//! the list's keys wait for its end.

use super::files::pager;
use super::held_by_removal::{Removal, ends};
use super::*;
use crate::app::Wake;
use crate::app::route::InputSink;
use crate::app::state::folder::TypedAhead;
use crate::app::state::{ProjectId, Side};

/// A seed's numbers (SplitMix64).
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) % n as u64) as usize
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum At {
    Column,
    Pane,
    OtherProject,
}

/// A file, and how many `j`s were typed for it.
type Js = Option<(usize, usize)>;

/// What is to be seen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Model {
    at: At,
    /// The split has the keys, or will as it comes.
    right: bool,
    cursor: usize,
    /// On its way to the pager, and in it.
    opening: Js,
    pager: Js,
    /// On its way to the split, and in it.
    coming: Js,
    split: Js,
    /// How many `j`s wait in the list for a removal.
    waits: Option<usize>,
}

fn seen(on: &Loop, x: ProjectId, was: &Model) -> Model {
    let views = on.app.view.project_by_id(x).unwrap();
    let project = on.app.state.projects.iter().find(|p| p.id == x).unwrap();
    let view = |view: &Option<crate::ui::pager::PagerView>| {
        let view = view.as_ref()?;
        Some((view.title[1..4].parse().unwrap(), view.scroll))
    };
    // How many keys wait isn't to be seen.
    let same = |there: bool, was: Js| if there { was.or(Some((999, 0))) } else { None };
    let in_x = on.app.state.active == x;
    let col = on.app.state.cur();
    Model {
        at: match (in_x, on.app.state.pane_focused()) {
            (false, _) => At::OtherProject,
            (_, true) => At::Pane,
            _ => At::Column,
        },
        right: match project.vsplit {
            Some(split) => split.focus == Side::Right,
            None => was.right,
        },
        cursor: if in_x { col.cursor.index } else { was.cursor },
        opening: if in_x {
            same(col.opening.is_some(), was.opening)
        } else {
            was.opening
        },
        pager: view(&views.pager),
        coming: same(views.beside.is_some(), was.coming),
        split: view(&views.right_pager),
        waits: (on.app.state.folders.typed_ahead.as_ref()).map(|ahead| ahead.events.len()),
    }
}

/// A removal the list's next keys wait for, as behind a `ddy` typed ahead.
fn removal(on: &mut Loop) -> Removal {
    let state = &mut on.app.state;
    state.folders.typed_ahead = Some(TypedAhead {
        project: state.active,
        side: state.focused_side(),
        dir: state.cur().listing.dir.clone(),
        events: Vec::new(),
        to: InputSink::Resolver,
        after_a_chord: false,
        after_a_removal: true,
    });
    let results = &on.app.runtime.graveyard.results;
    results.sender_awaited(on.app.loop_waker(Wake::Graveyard))
}

/// One order of keys and landings.
fn run(seed: u64, steps: usize) {
    with_loop(|on| {
        let x = on.app.state.active;
        let other = on.other();
        let y = on.app.add_test_project(&other);
        let files: Vec<PathBuf> = (0..40)
            .map(|n| on.here.join(format!("f{n:03}.txt")))
            .collect();
        for file in &files {
            std::fs::write(file, "a line\n".repeat(2_000)).unwrap();
        }
        on.app.state.refresh_listing();
        let here = on.here.clone();
        assert!(on.app.open_landed_tab_in("cat", &here), "premise: a tab");
        on.app.set_pane_focus(false);
        on.on(&files[0]);
        let slow: Vec<_> = files.iter().map(|file| ReadWatch::holding(file)).collect();
        // `0dir` and `sub` come first.
        let row = |n: usize| n + 2;
        let mut rng = Rng(seed);
        let mut m = Model {
            at: At::Column,
            right: false,
            cursor: on.app.state.cur().cursor.index,
            opening: None,
            pager: None,
            coming: None,
            split: None,
            waits: None,
        };
        let mut removes = None;
        // Which were shown, so that a kept place isn't in the way.
        let (mut shown, mut let_go) = ([false; 40], [false; 40]);
        let mut log = Vec::new();
        for _ in 0..steps {
            on.app.snapshot_pane_routing();
            let step = rng.below(17);
            let fresh = |rng: &mut Rng, shown: &[bool; 40]| {
                let left: Vec<usize> = (0..40).filter(|n| !shown[*n]).collect();
                (!left.is_empty()).then(|| left[rng.below(left.len().min(3))])
            };
            let list_has_keys = m.at == At::Column && !m.right && m.pager.is_none();
            match step {
                0..=3 => {
                    log.push("j".to_owned());
                    on.keys("j");
                    let bump = |js: &mut Js| js.as_mut().unwrap().1 += 1;
                    match m {
                        Model {
                            at: At::Pane | At::OtherProject,
                            ..
                        } => {}
                        Model { pager: Some(_), .. } => bump(&mut m.pager),
                        Model {
                            right: true,
                            split: Some(_),
                            ..
                        } => bump(&mut m.split),
                        Model { right: true, .. } => bump(&mut m.coming),
                        Model {
                            opening: Some(_), ..
                        } => bump(&mut m.opening),
                        Model { waits: Some(n), .. } => m.waits = Some(n + 1),
                        _ => m.cursor += 1,
                    }
                }
                4 | 5 if list_has_keys && m.opening.is_none() && m.waits.is_none() => {
                    let Some(n) = fresh(&mut rng, &shown) else {
                        return;
                    };
                    if m.coming.is_some_and(|(c, _)| c == n) {
                        continue;
                    }
                    log.push(format!("Enter on {n}"));
                    on.on(&files[n]);
                    m.cursor = row(n);
                    on.keys("\n");
                    m.opening = Some((n, 0));
                    if let_go[n] {
                        land(on, &mut m, n, &mut shown);
                    }
                }
                6 | 7 if list_has_keys && m.opening.is_none() && m.waits.is_none() => {
                    let Some(n) = fresh(&mut rng, &shown) else {
                        return;
                    };
                    log.push(format!("^s | on {n}"));
                    on.on(&files[n]);
                    m.cursor = row(n);
                    on.ctrl('s');
                    on.keys("|");
                    if m.coming.is_some_and(|(c, _)| c == n) {
                        m.coming = None;
                    } else {
                        m.coming = Some((n, 0));
                        if let_go[n] {
                            land(on, &mut m, n, &mut shown);
                        }
                    }
                }
                8 if m.at == At::Column => {
                    log.push("Esc".to_owned());
                    on.press(KeyCode::Esc);
                    if m.pager.is_some() {
                        m.pager = None;
                    } else if m.right && m.split.is_some() {
                        (m.split, m.coming, m.right) = (None, None, false);
                    } else if m.waits.is_some() {
                        m.waits = None;
                    } else if !m.right && m.opening.is_some() {
                        m.opening = None;
                    } else if m.coming.is_some() {
                        (m.coming, m.right) = (None, false);
                    }
                }
                9 | 10 => {
                    let n = rng.below(40);
                    let waited = [m.opening, m.coming].into_iter().flatten().map(|(n, _)| n);
                    let waited: Vec<usize> = waited.collect();
                    let n = waited.get(rng.below(3)).copied().unwrap_or(n);
                    log.push(format!("{n} lands"));
                    slow[n].let_go();
                    let_go[n] = true;
                    land(on, &mut m, n, &mut shown);
                }
                11 if m.pager.is_none() && !m.right && m.at != At::OtherProject => {
                    let to_pane = m.at == At::Column;
                    log.push(format!("to the pane: {to_pane}"));
                    on.ctrl('a');
                    on.keys(if to_pane { "j" } else { "k" });
                    m.at = if to_pane { At::Pane } else { At::Column };
                    m.waits = None;
                }
                12 => {
                    let away = m.at != At::OtherProject;
                    if m.at == At::Pane {
                        continue;
                    }
                    log.push(format!("to the other project: {away}"));
                    on.app.make_active(if away { y } else { x });
                    on.settle();
                    m.at = if away { At::OtherProject } else { At::Column };
                    m.waits = None;
                }
                13 if m.at == At::Column
                    && m.pager.is_none()
                    && (m.split.is_some() || m.coming.is_some()) =>
                {
                    log.push(format!("to b: {}", !m.right));
                    on.ctrl('a');
                    on.keys(if m.right { "h" } else { "l" });
                    m.right = !m.right;
                    m.waits = None;
                }
                14 if list_has_keys && m.opening.is_none() && removes.is_none() => {
                    log.push("a removal".to_owned());
                    removes = Some(removal(on));
                    m.waits = Some(0);
                }
                15 | 16 => {
                    let Some(removal) = removes.take() else {
                        continue;
                    };
                    log.push("the removal ends".to_owned());
                    ends(on, &removal);
                    m.cursor += m.waits.take().unwrap_or(0);
                }
                _ => continue,
            }
            // Reads given up land when they like, and change nothing.
            on.pass();
            assert!(!on.app.state.should_quit, "{seed}: {log:#?}");
            assert_eq!(seen(on, x, &m), m, "{seed}: {log:#?}\nsaid: {}", on.said());
        }
    });
}

/// File `n` may be read now: go on until what waits for it has it.
fn land(on: &mut Loop, m: &mut Model, n: usize, shown: &mut [bool; 40]) {
    let is = |js: Js| js.is_some_and(|(at, _)| at == n);
    let mine = |m: &Model| [is(m.opening), is(m.coming)];
    let [opens, comes] = mine(m);
    if !opens && !comes {
        return;
    }
    let x = on.app.state.projects[0].id;
    crate::patience::until("the file", Duration::from_millis(1), || {
        on.pass();
        let left = &on.app.state.projects[0].left;
        let beside = &on.app.view.project_by_id(x).unwrap().beside;
        (!opens || left.opening.is_none()) && (!comes || beside.is_none())
    });
    if opens {
        let (_, typed) = m.opening.take().unwrap();
        if m.at == At::Column && !m.right {
            m.pager = Some((n, typed));
            shown[n] = true;
        }
    }
    if comes {
        let (_, typed) = m.coming.take().unwrap();
        let gets = m.at == At::Column && m.right && m.pager.is_none();
        m.split = Some((n, if gets { typed } else { 0 }));
        shown[n] = true;
    }
}

#[test]
fn keys_in_any_order_go_where_they_were_meant() {
    let seeds = std::env::var("SPYC_MODEL_SEEDS")
        .ok()
        .and_then(|n| n.parse().ok());
    for seed in 0..seeds.unwrap_or(40) {
        run(seed, 60);
    }
}

/// What `keys` leave after `Enter` on a long file: typed as it is on its way, or
/// once it is there.
fn left_by(keys: &str, ahead: bool) -> String {
    let mut left = String::new();
    with_loop(|on| {
        for n in 0..60 {
            let text: Vec<String> = (0..400).map(|l| format!("line {l} of {n}\n")).collect();
            std::fs::write(on.here.join(format!("f{n:02}.md")), text.concat()).unwrap();
        }
        on.app.state.refresh_listing();
        drawn(&mut on.app);
        let file = on.here.join("f05.md");
        on.on(&file);
        let settle = |on: &mut Loop| {
            while on.app.state.a_folder_is_opening() {
                on.land();
            }
            drawn(&mut on.app);
        };
        let slow = ReadWatch::holding(&file);
        on.keys("\n");
        if !ahead {
            slow.let_go();
            settle(on);
        }
        let mut chars = keys.chars();
        while let Some(c) = chars.next() {
            on.app.snapshot_pane_routing();
            match c {
                '^' => on.ctrl(chars.next().unwrap()),
                '⇣' => on.press(KeyCode::PageDown),
                c => on.keys(c.encode_utf8(&mut [0; 4])),
            }
            if ahead {
                drawn(&mut on.app);
            } else {
                settle(on);
            }
        }
        slow.let_go();
        settle(on);
        let view = pager(on);
        let hit = view.and_then(crate::ui::pager::PagerView::current_hit_line);
        let col = on.app.state.cur();
        let prompt = match &on.app.state.mode {
            crate::app::Mode::Prompting(p) => Some(format!("{}{}", p.prefix, p.buffer)),
            crate::app::Mode::Normal => None,
        };
        left = format!(
            "{:?} {hit:?} at {} picks {} {prompt:?} said {:?} quit {} deletes {}",
            view.map(|view| (&view.title, view.scroll, view.flash.as_ref())),
            col.cursor.index,
            col.picks.iter().count(),
            on.app.flash_text(),
            on.app.state.should_quit,
            on.asked_to_delete().is_some(),
        );
    });
    left
}

/// No key is lost or changes hands because it came before the file.
#[test]
fn keys_typed_before_a_file_is_there_do_as_after_it() {
    const PAGER: [&str; 16] = [
        "j",
        "k",
        "G",
        "gg",
        "5j",
        "^d",
        "^u",
        "^f",
        "/line 3\n",
        "n",
        "N",
        "?line 1\n",
        "\n",
        "⇣",
        "m",
        ":77\n",
    ];
    const LIST: [&str; 9] = ["j", "k", "G", "gg", "3j", "t", "⇣", "/f1\n", "\n"];
    let mut keys: Vec<String> = [
        ":q\n",
        ":q\njj",
        "q:cd sub\n",
        "qjdd",
        "qdd",
        ":",
        "/",
        "q^s|",
        "qj\nG",
    ]
    .map(str::to_owned)
    .to_vec();
    let mut rng = Rng(7);
    let some = |rng: &mut Rng, of: &[&str], most| -> String {
        (0..rng.below(most))
            .map(|_| of[rng.below(of.len())])
            .collect()
    };
    for _ in 0..60 {
        let mut typed = some(&mut rng, &PAGER, 7);
        if rng.below(2) == 0 {
            typed += "q";
            typed += &some(&mut rng, &LIST, 4);
        }
        keys.push(typed);
    }
    let differ: Vec<String> = keys
        .iter()
        .filter_map(|keys| {
            let (after, ahead) = (left_by(keys, false), left_by(keys, true));
            (after != ahead).then(|| format!("{keys:?}\n  after {after}\n  ahead {ahead}"))
        })
        .collect();
    assert!(
        differ.is_empty(),
        "{} differ:\n{}",
        differ.len(),
        differ.join("\n")
    );
}

/// What was typed for a split's file is said to be dropped when another file
/// takes its place, as it is for a folder.
#[test]
fn keys_typed_for_a_split_that_another_replaces_are_said_to_be_dropped() {
    with_loop(|on| {
        let next = on.here.join("next.txt");
        std::fs::write(&next, "next\n").unwrap();
        on.app.state.refresh_listing();
        let slow = [
            ReadWatch::holding(&next),
            ReadWatch::holding(&on.here.join("z.txt")),
        ];
        super::files::split(on);
        for keys in ["l", "h"] {
            on.ctrl('a');
            on.keys(keys);
            if keys == "l" {
                on.keys("jj");
            }
        }
        on.on(&next);
        on.ctrl('s');
        on.keys("|");
        assert_eq!(on.said(), crate::app::state::folder::DROPPED);
        drop(slow);
    });
}

/// `^a l` to a split on its way is to leave the list: what is typed then is the
/// split's, `Esc` too, and a file still opening in the list stays closed.
#[test]
fn a_file_that_lands_as_the_user_waits_at_the_split_stays_closed() {
    for lands in [true, false] {
        with_loop(|on| {
            let next = on.here.join("next.txt");
            std::fs::write(on.here.join("z.txt"), "a line\n".repeat(400)).unwrap();
            std::fs::write(&next, "next\n").unwrap();
            on.app.state.refresh_listing();
            let split = ReadWatch::holding(&on.here.join("z.txt"));
            let list = ReadWatch::holding(&next);
            super::files::split(on);
            on.on(&next);
            on.keys("\n");
            on.ctrl('a');
            on.keys("ljj");
            if lands {
                list.let_go();
                super::files::land_file(on);
                assert!(pager(on).is_none(), "over what the user waits at");
                split.let_go();
                on.land();
                let view = on.app.view.project().right_pager.as_ref();
                assert_eq!(view.expect("the split").scroll, 2, "`jj` was for it");
            } else {
                on.press(KeyCode::Esc);
                assert!(on.said().ends_with("z.txt"), "{}", on.said());
                assert!(on.app.state.a_folder_is_opening(), "the list's file");
            }
            drop((split, list));
        });
    }
}

/// Keys typed for a split on its way are not a pager's that opened since over the
/// list the user went back to.
#[test]
fn keys_typed_for_a_split_are_never_another_pagers() {
    with_loop(|on| {
        let next = on.here.join("next.txt");
        std::fs::write(&next, "a line\n".repeat(400)).unwrap();
        on.app.state.refresh_listing();
        let slow = ReadWatch::holding(&on.here.join("z.txt"));
        super::files::split(on);
        on.ctrl('a');
        on.keys("ljj");
        on.ctrl('a');
        on.keys("h");
        on.on(&next);
        on.keys("\n");
        super::files::land_file(on);
        assert_eq!(pager(on).expect("a pager").scroll, 0, "premise");
        slow.let_go();
        on.land();
        assert_eq!(
            pager(on).expect("a pager").scroll,
            0,
            "`jj` was for the split"
        );
        assert_eq!(on.said(), crate::app::state::folder::DROPPED);
    });
}
