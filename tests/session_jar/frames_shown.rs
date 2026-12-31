//! What a terminal shows of the frames spyc sent it: enough of one to compare
//! two, and strict about what a cut or mixed write would leave.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use super::ALT_SCREEN;

/// How the next character is drawn.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
struct Pen {
    fg: Vec<u16>,
    bg: Vec<u16>,
    other: BTreeSet<u16>,
}

impl Pen {
    fn set(&mut self, params: &str) {
        let mut params = params.split(';').map(|p| p.parse::<u16>().unwrap_or(0));
        while let Some(p) = params.next() {
            match p {
                0 => *self = Self::default(),
                38 | 48 | 58 => {
                    let mut colour = vec![params.next().expect("a colour's kind")];
                    let more = if colour == [2] { 3 } else { 1 };
                    colour.extend(params.by_ref().take(more));
                    match p {
                        38 => self.fg = colour,
                        48 => self.bg = colour,
                        _ => {}
                    }
                }
                39 => self.fg.clear(),
                49 => self.bg.clear(),
                30..=37 | 90..=97 => self.fg = vec![p],
                40..=47 | 100..=107 => self.bg = vec![p],
                22 => self.other.retain(|o| !matches!(o, 1 | 2)),
                23..=29 => {
                    self.other.remove(&(p - 20));
                }
                p => {
                    self.other.insert(p);
                }
            }
        }
    }
}

const ROWS: usize = 30;
const COLS: usize = 100;

/// The screen after all of `sent` since it last began, until it was left if it
/// was, a line a row, each change of colour named. Panics on a sequence cut short by another.
pub fn of(sent: &str) -> String {
    let Some(at) = sent.rfind(ALT_SCREEN) else {
        return "nothing".into();
    };
    let sent = &sent[at..];
    let sent = &sent[..sent.find("\x1b[?1049l").unwrap_or(sent.len())];
    let mut cells = vec![vec![(' ', Pen::default()); COLS]; ROWS];
    let (mut row, mut col, mut pen) = (0, 0, Pen::default());
    let mut rest = sent.chars();
    while let Some(c) = rest.next() {
        if c != '\x1b' {
            assert!(!c.is_control(), "{c:?} on the screen: {sent:?}");
            if row < ROWS && col < COLS {
                cells[row][col] = (c, pen.clone());
            }
            col += 1;
            continue;
        }
        match rest.next() {
            Some('[') => {
                let mut params = String::new();
                let end = loop {
                    match rest.next() {
                        Some(c @ '\x20'..='\x3f') => params.push(c),
                        Some(c @ '\x40'..='\x7e') => break c,
                        // Still being sent.
                        None => return "unfinished".into(),
                        Some(c) => panic!("{c:?} in a sequence: {sent:?}"),
                    }
                };
                let mut numbers = params.split(';').map(|p| p.parse::<usize>().unwrap_or(1));
                match end {
                    'H' => {
                        row = numbers.next().unwrap_or(1) - 1;
                        col = numbers.next().unwrap_or(1) - 1;
                    }
                    'J' if params == "2" => cells = vec![vec![(' ', pen.clone()); COLS]; ROWS],
                    'm' => pen.set(&params),
                    'h' | 'l' | 'c' | 'n' | 't' | 'u' | 'p' | 'q' => {}
                    other => panic!("CSI {params} {other}, which this screen doesn't know"),
                }
            }
            Some('P' | '_' | ']' | '^' | 'X') => {
                let mut last = ' ';
                loop {
                    match rest.next() {
                        Some('\x07') => break,
                        Some('\\') if last == '\x1b' => break,
                        Some(c) => {
                            assert!(last != '\x1b', "a string cut short: {sent:?}");
                            last = c;
                        }
                        None => return "unfinished".into(),
                    }
                }
            }
            Some('7' | '8' | '\\') => {}
            None => return "unfinished".into(),
            Some(c) => panic!("ESC {c:?}, which this screen doesn't know"),
        }
    }
    let mut shown = String::new();
    let mut last = Pen::default();
    for line in cells {
        for (c, pen) in line {
            if pen != last {
                let _ = write!(shown, "<{:?} {:?} {:?}>", pen.fg, pen.bg, pen.other);
                last = pen;
            }
            shown.push(c);
        }
        shown.push('\n');
    }
    shown
}
