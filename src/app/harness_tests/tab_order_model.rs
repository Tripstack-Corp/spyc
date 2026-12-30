//! Tabs opened, closed, moved in each of the ways, restarted, detached and
//! started, questions answered and projects switched, in an order drawn from a
//! seed. After each step the tab in view, the tab `^a ^a` goes to, `^a N`, the
//! divider, the saved session and the tab a typed key reaches are what a list
//! of names, changed the same way, says (#1679). A failure names its seed and
//! every step to it.

use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};

use super::jar_start::{short_dir, shows, tabs};
use super::tab_order::{divider, order};
use super::*;
use crate::keymap::Action;
use crate::pane::engine::TerminalScreen;
use crate::pane::tabs::TabLabel;

/// Numbers in a fixed order for each seed.
struct Dice(u64);

impl Dice {
    /// One of `0..n`.
    fn roll(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        usize::try_from((z ^ (z >> 31)) >> 33).unwrap() % n
    }
}

/// A project's tabs by name: their order, the one in view and the one before it.
#[derive(Debug, Default, Clone)]
struct Tabs {
    order: Vec<String>,
    in_view: String,
    last: Option<String>,
    /// Those whose programs haven't landed.
    starting: Vec<String>,
}

impl Tabs {
    fn at(&self) -> usize {
        let at = self.order.iter().position(|t| *t == self.in_view);
        at.expect("the tab in view is one of them")
    }

    fn go(&mut self, to: usize) {
        let to = self.order[to].clone();
        if to != self.in_view {
            self.last = Some(std::mem::replace(&mut self.in_view, to));
        }
    }

    fn open(&mut self, name: &str) {
        if !self.order.is_empty() {
            self.last = Some(self.in_view.clone());
        }
        self.order.push(name.to_owned());
        name.clone_into(&mut self.in_view);
    }

    /// The tab in view goes, and the one that takes its place is in view.
    fn close(&mut self) {
        let at = self.at();
        let gone = self.order.remove(at);
        self.starting.retain(|t| *t != gone);
        self.last.take_if(|last| *last == gone);
        let next = self.order.get(at).or(self.order.last());
        self.in_view = next.cloned().unwrap_or_default();
    }

    fn put(&mut self, from: usize, to: usize) {
        let tab = self.order.remove(from);
        self.order.insert(to, tab);
    }
}

struct Run {
    app: App,
    ids: [state::ProjectId; 2],
    homes: [std::path::PathBuf; 2],
    model: [Tabs; 2],
    here: usize,
    opened: usize,
    typed: usize,
    did: Vec<String>,
}

impl Run {
    fn now(&mut self) -> &mut Tabs {
        &mut self.model[self.here]
    }

    fn ctrl_a(&mut self, then: KeyEvent) {
        self.app.handle_key(ctrl_a_key()).unwrap();
        self.app.handle_key(then).unwrap();
    }

    fn open(&mut self, lands: bool) {
        self.opened += 1;
        let name = format!("t{}", self.opened);
        let home = self.homes[self.here].clone();
        assert!(self.app.open_pane_tab_in("cat", &home), "{name} opens");
        tabs(&mut self.app).active_info_mut().label = TabLabel::new(name.clone());
        self.now().open(&name);
        self.now().starting.push(name);
        if lands {
            self.land();
        }
    }

    fn land(&mut self) {
        self.app.land_starting_tabs();
        for project in &mut self.model {
            project.starting.clear();
        }
    }

    /// Move a tab in one of the three ways, the drag's having gone to it first.
    fn moves(&mut self, dice: &mut Dice) -> String {
        let (at, open) = (self.now().at(), self.now().order.len());
        let to = dice.roll(open);
        match dice.roll(3) {
            0 => {
                self.app.dispatch_command(&format!("tab-order {}", to + 1));
                self.now().put(at, to);
                format!(":tab-order {}", to + 1)
            }
            1 => {
                let right = dice.roll(2) == 0;
                let (action, to) = if right {
                    (Action::PaneTabMoveRight, (at + 1).min(open - 1))
                } else {
                    (Action::PaneTabMoveLeft, at.saturating_sub(1))
                };
                self.app.apply(&action).unwrap();
                self.now().put(at, to);
                format!("{action:?}")
            }
            _ => {
                let from = dice.roll(open);
                self.drag(from, to);
                self.now().go(from);
                self.now().put(from, to);
                format!("drag {} to {}", from + 1, to + 1)
            }
        }
    }

    fn drag(&mut self, from: usize, to: usize) {
        let row = divider(&mut self.app);
        let (w, h) = self.app.view.term_size;
        let layout = self
            .app
            .frame_layout(ratatui::layout::Rect::new(0, 0, w, h));
        let y = layout.divider.expect("a divider").y;
        let column = |n: usize| {
            let byte = row.find(&format!("[{}]", n + 1)).expect("its label");
            u16::try_from(row[..byte].chars().count()).unwrap()
        };
        let left = MouseButton::Left;
        for (kind, at) in [
            (MouseEventKind::Down(left), from),
            (MouseEventKind::Drag(left), to),
            (MouseEventKind::Up(left), to),
        ] {
            let effects = self.app.handle_mouse(MouseEvent {
                kind,
                column: column(at),
                row: y,
                modifiers: KeyModifiers::NONE,
            });
            assert!(effects.is_empty(), "{effects:?}");
        }
    }

    /// Close the tab in view, answering what that asks with `answer`, a tab
    /// having moved meanwhile.
    fn closes(&mut self, dice: &mut Dice) -> String {
        self.app.close_active_tab();
        assert!(matches!(self.app.state.mode, Mode::Prompting(_)));
        let (at, to) = (
            self.now().at(),
            dice.roll(self.model[self.here].order.len()),
        );
        self.app.dispatch_command(&format!("tab-order {}", to + 1));
        self.now().put(at, to);
        let yes = dice.roll(3) > 0;
        self.app
            .handle_key(key(if yes { 'y' } else { 'n' }))
            .unwrap();
        if yes {
            self.now().close();
        }
        format!("close, moved to {}, {yes}", to + 1)
    }

    fn step(&mut self, dice: &mut Dice) -> String {
        if self.now().order.is_empty() {
            self.open(true);
            return "open".to_owned();
        }
        let open = self.now().order.len();
        match dice.roll(12) {
            0 | 1 if open < 6 => {
                let lands = dice.roll(2) == 0;
                self.open(lands);
                format!("open, landed: {lands}")
            }
            2 => self.closes(dice),
            3 => {
                self.land();
                self.app.restart_active_tab_now();
                let tab = self.now().in_view.clone();
                self.now().starting.push(tab);
                "restart".to_owned()
            }
            4 => {
                self.land();
                "land".to_owned()
            }
            5 => {
                self.here = 1 - self.here;
                self.app.switch_project(self.ids[self.here]);
                "the other project".to_owned()
            }
            6 => {
                // As `:detach tab N` lets it go, once its new spyc has it.
                self.land();
                let n = dice.roll(open);
                let id = tabs(&mut self.app).tabs()[n].info.id.clone();
                self.app.let_tab_go(&id, String::new(), "ELSEWHERE");
                let users = self.now().in_view.clone();
                self.now().go(n);
                self.now().close();
                if let Some(back) = self.now().order.iter().position(|t| *t == users) {
                    self.now().go(back);
                }
                format!("detach {}", n + 1)
            }
            7 => {
                let n = dice.roll(open);
                self.ctrl_a(key(char::from(b'1' + u8::try_from(n).unwrap())));
                self.now().go(n);
                format!("^a {}", n + 1)
            }
            _ => self.moves(dice),
        }
    }

    /// Every way to say which tab is which agrees with the model.
    fn agrees(&mut self) {
        let model = self.model[self.here].clone();
        let manifest = self.app.build_manifest();
        for (n, id) in self.ids.into_iter().enumerate() {
            let at = self.app.state.open_projects().position(|p| p.id == id);
            let saved = &manifest.projects[at.unwrap()];
            let labels: Vec<_> = saved.tabs.iter().map(|t| t.label.clone()).collect();
            assert_eq!(labels, self.model[n].order, "saved, project {n}");
            if !labels.is_empty() {
                assert_eq!(saved.active_tab, self.model[n].at(), "saved, project {n}");
            }
        }
        if model.order.is_empty() {
            assert!(self.app.runtime.project().pane_tabs.is_none());
            return;
        }
        let label = |app: &mut App| tabs(app).active_info().shown_label();
        assert_eq!(label(&mut self.app), model.in_view, "in view");
        // A tab says after its name that it holds what was typed.
        let shown = order(&mut self.app).into_iter();
        let shown: Vec<_> = shown
            .map(|t| t.split(" [").next().unwrap_or_default().to_owned())
            .collect();
        assert_eq!(shown, model.order, "the divider");
        self.reaches(&model);

        // There and back, which leaves both tabs as they were.
        let last = model.last.as_ref().filter(|last| **last != model.in_view);
        self.ctrl_a(ctrl_a_key());
        assert_eq!(&label(&mut self.app), last.unwrap_or(&model.in_view));
        if last.is_some() {
            for (n, name) in model.order.iter().enumerate() {
                self.ctrl_a(key(char::from(b'1' + u8::try_from(n).unwrap())));
                assert_eq!(label(&mut self.app), *name, "^a {}", n + 1);
            }
            for name in last.into_iter().chain([&model.in_view]) {
                let n = model.order.iter().position(|t| t == name).unwrap();
                self.ctrl_a(key(char::from(b'1' + u8::try_from(n).unwrap())));
            }
        }
    }

    /// What is typed reaches the tab in view and no other.
    fn reaches(&mut self, model: &Tabs) {
        self.typed += 1;
        let typed = format!("k{}k", self.typed);
        self.app.set_pane_focus(true);
        for c in typed.chars().map(KeyCode::Char).chain([KeyCode::Enter]) {
            let key = KeyEvent::new(c, KeyModifiers::NONE);
            let effects = self.app.handle_key(key).unwrap();
            super::jar_paste::deliver(&mut self.app, effects);
        }
        if model.starting.contains(&model.in_view) {
            return;
        }
        shows(&mut self.app, &typed);
        for (_, set) in self.app.runtime.every_tab_set() {
            let has = |t: &&crate::pane::TabEntry| {
                t.pane
                    .with_screen(TerminalScreen::contents)
                    .contains(&typed)
            };
            let on: Vec<_> = set.tabs().iter().filter(has).collect();
            let on: Vec<_> = on.iter().map(|t| t.info.shown_label()).collect();
            assert!(on.iter().all(|t| *t == model.in_view), "{typed} on {on:?}");
        }
    }
}

fn ctrl_a_key() -> KeyEvent {
    KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL)
}

fn run(seed: u64) {
    let _lock = crate::mouse_test_lock();
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        crate::set_mouse_capture_for_test(true);
        let homes = ["work", "other"].map(|d| tmp.join(d));
        for home in &homes {
            std::fs::create_dir_all(home).unwrap();
        }
        let mut app = App::test_app_in_jars(homes[0].clone(), &tmp);
        app.view.term_size = (120, 24);
        let first = app.state.active;
        app.ready_test_project(first, &homes[0]);
        let ids = [first, app.add_test_project(&homes[1])];
        let mut run = Run {
            app,
            ids,
            homes,
            model: Default::default(),
            here: 0,
            opened: 0,
            typed: 0,
            did: Vec::new(),
        };
        let mut dice = Dice(seed);
        for _ in 0..3 {
            run.open(true);
        }
        for _ in 0..40 {
            let step = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let did = run.step(&mut dice);
                run.did.push(did);
                run.agrees();
            }));
            if let Err(why) = step {
                let steps = run.did.join("\n  ");
                eprintln!("seed {seed}, after:\n  {steps}\nthe model: {:?}", run.model);
                std::panic::resume_unwind(why);
            }
        }
        crate::set_mouse_capture_for_test(false);
    });
}

#[test]
fn tabs_in_any_order_of_steps_are_who_the_model_says() {
    for seed in 1..=4 {
        run(seed);
    }
}
