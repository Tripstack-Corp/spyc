//! A page turned meets the page it was turned from, also when the turn brings
//! the cell of the claims' marks or takes it, which cuts the pages anew (#2443):
//! no name between the two is passed by.

use std::path::Path;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::claimed_files::{claims, files, settle};
use super::claims_still::cursor_to;
use super::clicks::drawn;
use super::many_agents::Many;
use crate::mcp_cmd::McpCommand;

/// Numbers that look random, the same in each run.
struct Dice(u64);

impl Dice {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 >> 16).unwrap() % n
    }
}

/// `n` files in a new folder `dir`, their names of one length or of many.
fn fill(dir: &Path, n: usize, uneven: bool) {
    std::fs::create_dir(dir).unwrap();
    let mut dice = Dice(0x7A6E);
    for n in 0..n {
        let longest = [1, 2, 4, 16][dice.below(4)];
        let more = if uneven { dice.below(longest) } else { 0 };
        let name = format!("r{n:04}{}", "x".repeat(more));
        std::fs::write(dir.join(name), "").unwrap();
    }
}

/// Show `dir` in column a or b, which has the keyboard.
fn show(t: &mut Many, dir: &Path, in_b: bool) {
    if in_b {
        t.app.open_second_commander_at(dir);
    } else {
        t.app.state.chdir(dir).unwrap();
    }
    settle(t);
    drawn(&mut t.app);
}

/// What the focused column shows: its first row, the row after its last, and
/// whether it has the cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Shown {
    start: usize,
    end: usize,
    cell: bool,
}

fn shown(t: &Many) -> Shown {
    let c = t.app.state.cur();
    assert_eq!(c.cursor.view_top, c.page.start);
    let side = t.app.state.focused_side();
    Shown {
        start: c.page.start,
        end: match c.page.next.0 {
            0 => c.rows.len(),
            next => next,
        },
        cell: t.app.view.project().claims_of(side).is_some(),
    }
}

/// What is wrong with `new` as the page after `old`, or before it, in a list of
/// `len` rows.
fn fault(old: Shown, new: Shown, forward: bool, len: usize) -> Option<&'static str> {
    if forward && old.end == len {
        (new.start != 0).then_some("the last page wraps to the first")
    } else if forward {
        let met = (old.start + 1..=old.end).contains(&new.start);
        (!met).then_some("names passed by, down")
    } else if old.start == 0 {
        (new.end != len).then_some("the first page wraps to the last")
    } else {
        let met = (new.start + 1..=new.end).contains(&old.start);
        (!met).then_some("names passed by, up")
    }
}

/// A page key, and a frame.
fn turn(t: &mut Many, forward: bool, ctrl: bool) {
    let (code, held) = match (ctrl, forward) {
        (true, true) => (KeyCode::Char('f'), KeyModifiers::CONTROL),
        (true, false) => (KeyCode::Char('b'), KeyModifiers::CONTROL),
        (false, true) => (KeyCode::PageDown, KeyModifiers::NONE),
        (false, false) => (KeyCode::PageUp, KeyModifiers::NONE),
    };
    t.app.handle_key(KeyEvent::new(code, held)).unwrap();
    drawn(&mut t.app);
}

/// The shell in the project's one pane starts an agent, or that ends.
fn agent_runs(t: &mut Many, runs: bool) {
    let command = if runs { "claude" } else { "zsh" };
    t.edit(0, 0, |info| info.command = command.into());
}

/// Stand on the first page, the second, one further on or the last, the cell
/// settled for an agent that `runs` or doesn't.
fn stand(t: &mut Many, page: usize, runs: bool) -> Shown {
    agent_runs(t, runs);
    cursor_to(t, 0);
    let (w, h) = t.app.view.term_size;
    for size in [(w + 20, h), (w, h)] {
        t.app.view.term_size = size;
        drawn(&mut t.app);
    }
    let c = t.app.state.cur();
    let len = c.rows.len();
    let to = [0, c.page.next.0, len * 2 / 3, len - 1][page];
    cursor_to(t, to);
    drawn(&mut t.app);
    let shown = shown(t);
    assert_eq!(shown.cell, runs, "premise");
    shown
}

/// Every page key, from every place of the cursor on four pages of the list, as
/// an agent has started in a pane that was open or has ended.
fn from_every_place(names: usize, uneven: bool, in_b: bool) {
    files(|t| {
        t.agent(0);
        t.app.view.term_size = (if in_b { 123 } else { 61 }, 20);
        let dir = t.home(0).join("lots");
        fill(&dir, names, uneven);
        show(t, &dir, in_b);
        let len = t.app.state.cur().rows.len();
        let (mut turns, mut changed) = (0, 0);
        let mut faults = Vec::new();
        for (page, runs) in (0..4).flat_map(|page| [(page, true), (page, false)]) {
            let old = stand(t, page, !runs);
            for (at, forward) in (old.start..old.end).flat_map(|at| [(at, true), (at, false)]) {
                assert_eq!(stand(t, page, !runs), old, "premise");
                agent_runs(t, runs);
                cursor_to(t, at);
                drawn(&mut t.app);
                assert_eq!(shown(t), old, "the page stands");
                turn(t, forward, at % 2 == 0);
                let new = shown(t);
                let cursor = t.app.state.cur().cursor.index;
                assert!((new.start..new.end).contains(&cursor));
                turns += 1;
                changed += usize::from(new.cell != old.cell);
                let fault = fault(old, new, forward, len);
                faults.extend(fault.map(|what| format!("{what}: from {at}, {old:?} to {new:?}")));
            }
        }
        println!("{changed} of {turns} turns changed the cell");
        assert!(changed > turns / 4, "premise: {changed} of {turns}");
        let some = &faults[..faults.len().min(4)];
        assert!(faults.is_empty(), "{} of {turns}: {some:#?}", faults.len());
    });
}

#[test]
fn a_page_turned_passes_no_name_by() {
    from_every_place(330, false, false);
}

#[test]
fn a_page_of_names_of_many_lengths_passes_none_by() {
    from_every_place(1_400, true, false);
}

#[test]
fn a_page_turned_in_column_b_passes_no_name_by() {
    from_every_place(330, false, true);
}

/// The other page is the one after and the one before, by wrapping. With the cell
/// the same names take three pages.
#[test]
fn a_list_of_two_pages_turns_to_the_other() {
    from_every_place(160, false, false);
}

/// Another project's agent claims a file here while the list has no cell: one
/// who pages on with the cursor in a page's last rows has the mark at the next
/// turn, and no name is passed by (#2738).
#[test]
fn the_mark_comes_to_one_who_pages_in_the_last_rows() {
    files(|t| {
        t.agent(1);
        t.app.view.term_size = (120, 30);
        let dir = t.home(0).join("lots");
        fill(&dir, 2_500, true);
        show(t, &dir, false);
        assert!(!shown(t).cell, "premise: nothing here has the cell");
        let first = t.app.state.cur().rows[0].path.clone();
        claims(t, 1, 0, &[first.to_str().unwrap()]);
        settle(t);
        drawn(&mut t.app);
        let len = t.app.state.cur().rows.len();
        let old = shown(t);
        assert!(
            !old.cell,
            "premise: the claim brings no cell between changes"
        );
        cursor_to(t, old.end - 1);
        drawn(&mut t.app);
        turn(t, true, true);
        let new = shown(t);
        assert!(new.cell, "{old:?} to {new:?}");
        assert_eq!(fault(old, new, true, len), None, "{old:?} to {new:?}");
        let c = t.app.state.cur();
        let (cursor, end) = (c.cursor.index, new.end);
        assert!((new.start..end).contains(&cursor), "{cursor} on {new:?}");
    });
}

/// Pages turned at random, and the cursor taken over a page's edge by the
/// wheel, while another project's agent claims a file here and lets it go.
fn a_walk(in_b: bool) {
    files(|t| {
        t.agent(1);
        t.app.view.term_size = (if in_b { 200 } else { 120 }, 30);
        let dir = t.home(0).join("lots");
        fill(&dir, 2_500, true);
        show(t, &dir, in_b);
        let len = t.app.state.cur().rows.len();
        let first = t.app.state.cur().rows[0].path.clone();
        let mut dice = Dice(0x51DE);
        let (mut held, mut changed) = (None, 0);
        let mut faults = Vec::new();
        for step in 0..600 {
            if dice.below(3) == 0 {
                held = if let Some(id) = held {
                    t.app.execute_mcp_command(McpCommand::ReleaseScope { id });
                    None
                } else {
                    Some(claims(t, 1, 0, &[first.to_str().unwrap()]))
                };
                settle(t);
                drawn(&mut t.app);
            }
            let old = shown(t);
            let forward = dice.below(4) != 0;
            let wheel = dice.below(4) == 0;
            let rows = old.end - old.start;
            let off = dice.below(if wheel { rows.min(3) } else { rows });
            let at = if forward {
                old.end - 1 - off
            } else {
                old.start + off
            };
            cursor_to(t, at);
            drawn(&mut t.app);
            assert_eq!(shown(t), old, "the page stands");
            if wheel {
                let side = t.app.state.focused_side();
                let lines = if forward { 3 } else { -3 };
                t.app.state.cursor_scroll_side(side, lines);
                drawn(&mut t.app);
            } else {
                turn(t, forward, dice.below(2) == 0);
            }
            let new = shown(t);
            // The wheel stops at the list's ends.
            if wheel && new.start == old.start {
                continue;
            }
            changed += usize::from(new.cell != old.cell);
            let fault = fault(old, new, forward, len);
            faults.extend(fault.map(|what| format!("{what}: step {step}, {old:?} to {new:?}")));
        }
        println!("{changed} of 600 turns changed the cell");
        assert!(changed > 50, "premise: {changed}");
        let some = &faults[..faults.len().min(4)];
        assert!(faults.is_empty(), "{} of 600: {some:#?}", faults.len());
    });
}

#[test]
fn pages_turned_as_claims_come_and_go_pass_no_name_by() {
    a_walk(false);
}

#[test]
fn pages_of_column_b_turned_as_claims_come_and_go_pass_no_name_by() {
    a_walk(true);
}
