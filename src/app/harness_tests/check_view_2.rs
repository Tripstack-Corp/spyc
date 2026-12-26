//! A checker's probes of what a user does while parts land: random keys, a
//! search, a copy across the join, and the help on two tabs in turn.

use super::*;
use crate::ui::pager::PagerView;

/// The conversation's older lines, of one row, several, or none.
fn text(i: usize) -> String {
    match i % 9 {
        _ if i >= 2400 => line(i),
        4 => String::new(),
        7 => format!("line {i:04} {}", "goes on and on ".repeat(5 + i % 23)),
        _ => line(i),
    }
}

fn older(from: usize, to: usize) -> TranscriptPart {
    let mut doc = TranscriptDoc::default();
    doc.lines.extend((from..to).map(|i| text(i).into()));
    TranscriptPart {
        doc,
        above: (from == 0).then_some(0),
    }
}

/// The screen but for its last rows, where the view says what is loading.
fn body(app: &mut App) -> Vec<String> {
    let mut rows: Vec<String> = screen(app).lines().map(str::to_owned).collect();
    rows.truncate(rows.len() - 3);
    rows
}

fn selected(view: &PagerView) -> Option<String> {
    let (from, to) = view.visual.as_ref()?.range();
    let lines = view.lines.range(from..=to).map(ToString::to_string);
    Some(lines.collect::<Vec<_>>().join("\n"))
}

struct Dice(u64);

impl Dice {
    fn roll(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as usize % n
    }
}

/// Any keys at any time: a part that lands moves no line on the screen and
/// changes nothing that is selected, and the view ends whole.
#[test]
fn a_part_moves_nothing_whatever_was_pressed() {
    let (mut lands, mut selections, mut searches) = (0, 0, 0);
    for seed in 1..=70_u64 {
        loading(|app, parts, _| {
            let mut dice = Dice(seed * 0x9e37_79b9);
            let mut from: usize = 2400;
            let mut pressed = String::new();
            while from > 0 {
                let mut to_the_top = false;
                for _ in 0..dice.roll(6) {
                    let selecting = view(app).visual.is_some();
                    match dice.roll(12) {
                        0 | 1 => drop(press(app, KeyCode::PageUp)),
                        2 => drop(press(app, KeyCode::Char('k'))),
                        3 if !selecting => {
                            press(app, KeyCode::Char('G'));
                            press(app, KeyCode::PageUp);
                        }
                        4 if !selecting => {
                            press(app, KeyCode::Char('/'));
                            for c in ["99", "0 of", "goes", "line 1"][dice.roll(4)].chars() {
                                press(app, KeyCode::Char(c));
                            }
                            press(app, KeyCode::Enter);
                        }
                        5 if !selecting => drop(press(app, KeyCode::Char('n'))),
                        6 if !selecting => drop(press(app, KeyCode::Char('N'))),
                        7 if !selecting => drop(press(app, KeyCode::Char('W'))),
                        8 => {
                            app.view.term_size =
                                (40 + dice.roll(90) as u16, 24 + dice.roll(30) as u16);
                        }
                        9 if !selecting => {
                            press(app, KeyCode::Char('V'));
                            press(app, KeyCode::Char('V'));
                        }
                        10 if selecting => drop(press(app, KeyCode::Esc)),
                        11 if dice.roll(3) == 0 && !selecting => {
                            press(app, KeyCode::Char('g'));
                            to_the_top = true;
                            pressed.push_str("[g]");
                        }
                        _ => continue,
                    }
                    screen(app);
                }
                let (before, marked) = (body(app), selected(view(app)));
                let hit = view(app)
                    .current_match_line()
                    .map(|l| view(app).lines[l].to_string());
                let next = from.saturating_sub(1 + dice.roll(900));
                land(app, parts, older(next, from));
                from = next;
                lands += 1;
                selections += usize::from(marked.is_some());
                searches += usize::from(hit.is_some());
                let case = format!("seed {seed}, {next} on, {pressed}");
                assert!(selected(view(app)) == marked, "{case}: another selection");
                assert_eq!(
                    view(app)
                        .current_match_line()
                        .map(|l| view(app).lines[l].to_string()),
                    hit,
                    "{case}"
                );
                let _ = to_the_top;
                if from > 0 {
                    assert_eq!(body(app), before, "{case}");
                }
            }
            let lines: Vec<String> = view(app).lines.iter().map(ToString::to_string).collect();
            assert!(
                lines == (0..3000).map(text).collect::<Vec<_>>(),
                "seed {seed}"
            );
            if let Some(hit) = view(app).current_match_line() {
                assert!(hit < 3000);
            }
        });
    }
    println!("PROBE keys: {lands} parts, {selections} with a selection, {searches} with a search");
    assert!(selections > 20 && searches > 20);
}

/// A selection begun below the join and taken above it once older lines are
/// there copies them all, once, in order.
#[test]
fn a_copy_across_the_join_has_every_line_once() {
    loading(|app, parts, _| {
        press(app, KeyCode::Char('g'));
        press(app, KeyCode::Char('V'));
        press(app, KeyCode::Char('j'));
        press(app, KeyCode::Char('j'));
        press(app, KeyCode::Char('V'));
        press(app, KeyCode::Char('k'));
        land(app, parts, older(1000, 2400));
        for _ in 0..6 {
            press(app, KeyCode::Char('k'));
        }
        land(app, parts, older(0, 1000));
        press(app, KeyCode::Char('k'));
        assert_eq!(
            selected(view(app)).unwrap(),
            (2394..=2402).map(text).collect::<Vec<_>>().join("\n")
        );
        let effects = press(app, KeyCode::Char('y'));
        println!(
            "PROBE copy across the join begins {:?}",
            &copied(&effects)[..60]
        );
        assert!(
            copied(&effects).ends_with(&(2394..=2402).map(text).collect::<Vec<_>>().join("\n"))
        );
    });
}

/// What a search says and finds before and after the older part.
#[test]
fn a_search_goes_on_into_what_has_come() {
    loading(|app, parts, _| {
        let find = |app: &mut App, what: &str| {
            press(app, KeyCode::Char('/'));
            what.chars()
                .for_each(|c| drop(press(app, KeyCode::Char(c))));
            press(app, KeyCode::Enter);
        };
        let at = |app: &App| {
            view(app)
                .current_match_line()
                .map(|l| view(app).lines[l].to_string())
        };
        find(app, "line 0011");
        println!("PROBE a word only in the older part: {:?}", view(app).flash);
        assert!(view(app).flash.as_deref().unwrap().contains("so far"));
        press(app, KeyCode::Char('g'));
        find(app, "00 of the");
        assert_eq!(at(app), Some(line(2400)));
        press(app, KeyCode::Char('N'));
        println!(
            "PROBE N past the top while loading: {:?}, says {:?}",
            at(app),
            view(app).flash
        );
        press(app, KeyCode::Char('n'));
        assert_eq!(at(app), Some(line(2400)));
        land(app, parts, older(1000, 2400));
        press(app, KeyCode::Char('N'));
        assert_eq!(at(app), Some(line(2300)));
        land(app, parts, older(0, 1000));
        for _ in 0..30 {
            press(app, KeyCode::Char('N'));
        }
        let mut all = Vec::new();
        for _ in 0..40 {
            all.push(at(app).unwrap());
            press(app, KeyCode::Char('n'));
        }
        all.sort();
        all.dedup();
        assert_eq!(
            all,
            (0..3000)
                .map(text)
                .filter(|l| l.contains("00 of the"))
                .collect::<Vec<_>>()
        );
    });
}

/// `H` over one tab's conversation, then `^a v` and `H` on another's: what each
/// tab shows when its help goes away.
#[test]
fn the_help_on_two_tabs_in_turn() {
    for back_first in [false, true] {
        loading(|app, _parts, _| {
            press(app, KeyCode::Char('H'));
            app.go_to_tab(|tabs| tabs.switch_to(1));
            let other = app.hand_fed_transcript();
            let mut doc = TranscriptDoc::default();
            doc.lines
                .extend((0..90).map(|i| format!("the other tab's {i}").into()));
            land(
                app,
                &other,
                TranscriptPart {
                    doc,
                    above: Some(0),
                },
            );
            press(app, KeyCode::Char('H'));
            if back_first {
                press(app, KeyCode::Esc);
            }
            app.go_to_tab(|tabs| tabs.switch_to(0));
            screen(app);
            if app.view.project().scroll_pager.is_some() {
                press(app, KeyCode::Esc);
            }
            let shown = screen(app);
            println!(
                "PROBE help on two tabs, the other's closed first {back_first}: this tab shows its own {}, the other's {}",
                shown.contains("of the conversation"),
                shown.contains("the other tab's")
            );
        });
    }
}

/// `s` and `y` before the first part has come.
#[test]
fn a_copy_before_anything_has_come() {
    loading(|app, _, _| {
        let _parts = app.hand_fed_transcript();
        screen(app);
        for key in ['s', 'y'] {
            let effects = press(app, KeyCode::Char(key));
            println!(
                "PROBE {key} with nothing in yet: {effects:?}, says {:?}",
                view(app).flash
            );
        }
    });
}
