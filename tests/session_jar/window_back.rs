//! #1885 through `spyc attach`: a window that goes to another size drops what
//! it has no room for, and back at its first size has lost it, though every
//! size the client reads may be the one it read before.

use super::*;
use unicode_width::UnicodeWidthChar;

const FULL: (u16, u16) = (30, 100);

/// A terminal's cells: what is out of its window's room is lost. One that
/// `loses` none has what spyc takes to be on the screen.
#[derive(Clone)]
struct Cells {
    rows: Vec<Vec<char>>,
    room: (usize, usize),
    at: (usize, usize),
    loses: bool,
}

impl Cells {
    /// The cells after `seen`, its window resized at each of `resizes`: how
    /// much it had been sent, and the size.
    fn after(seen: &[u8], resizes: &[(usize, (u16, u16))], loses: bool) -> Self {
        let whole = match std::str::from_utf8(seen) {
            Ok(text) => text,
            // A character not all read yet.
            Err(e) => std::str::from_utf8(&seen[..e.valid_up_to()]).unwrap(),
        };
        let mut cells = Self {
            rows: vec![vec![' '; FULL.1.into()]; FULL.0.into()],
            room: (FULL.0.into(), FULL.1.into()),
            at: (0, 0),
            loses,
        };
        let mut resizes = resizes.iter().peekable();
        let mut chars = whole.char_indices();
        while let Some((i, c)) = chars.next() {
            while let Some((_, size)) = resizes.next_if(|(at, _)| *at <= i) {
                cells.resize(*size);
            }
            match c {
                '\x1b' => cells.escape(&mut chars.by_ref().map(|(_, c)| c)),
                '\r' => cells.at.1 = 0,
                '\n' => cells.at.0 += 1,
                c => cells.print(c),
            }
        }
        for (_, size) in resizes {
            cells.resize(*size);
        }
        cells
    }

    fn resize(&mut self, (rows, cols): (u16, u16)) {
        self.room = (rows.into(), cols.into());
        if self.loses {
            for (r, row) in self.rows.iter_mut().enumerate() {
                let kept = if r < self.room.0 { self.room.1 } else { 0 };
                row[kept..].fill(' ');
            }
        }
    }

    fn print(&mut self, c: char) {
        let (r, col) = self.at;
        let room = !self.loses || r < self.room.0 && col < self.room.1;
        if let Some(cell) = self.rows.get_mut(r).and_then(|row| row.get_mut(col))
            && room
        {
            *cell = c;
        }
        self.at.1 += c.width().unwrap_or(0);
    }

    /// What follows an `ESC`: spyc draws by moving the cursor and clearing the
    /// screen, and the rest changes no cell.
    fn escape(&mut self, chars: &mut impl Iterator<Item = char>) {
        match chars.next() {
            Some('[') => {
                let mut params = String::new();
                let end = chars.find(|c| {
                    let ends = ('@'..='~').contains(c);
                    if !ends {
                        params.push(*c);
                    }
                    ends
                });
                match end {
                    Some('H') => {
                        let mut to = params.split(';').map(|n| n.parse().unwrap_or(1));
                        let mut next = || to.next().unwrap_or(1).max(1) - 1;
                        self.at = (next(), next());
                    }
                    Some('J') if params == "2" => {
                        self.rows.iter_mut().for_each(|row| row.fill(' '));
                    }
                    _ => {}
                }
            }
            // A string, to its end.
            Some(']' | 'P' | '_') => {
                while let Some(c) = chars.next() {
                    if c == '\x07' || c == '\x1b' && chars.next() == Some('\\') {
                        break;
                    }
                }
            }
            _ => {}
        }
    }
}

/// An attached terminal, and each size its window was given.
struct Window<'a> {
    term: &'a Attached,
    resizes: Vec<(usize, (u16, u16))>,
    /// Its cells when it was last seen whole.
    whole: Option<Cells>,
}

impl Window<'_> {
    /// Resize it, once what it was sent before is noted: what comes after is
    /// drawn on the new size.
    fn resize(&mut self, size: (u16, u16)) {
        let seen = self.term.seen.lock().unwrap().len();
        self.resizes.push((seen, size));
        self.term.resize(size.0, size.1);
    }

    /// To `squeeze` and back at once, which loses it cells.
    fn there_and_back(&mut self, squeeze: (u16, u16)) {
        let whole = self.whole.as_ref().expect("seen whole first");
        let mut squeezed = whole.clone();
        squeezed.resize(squeeze);
        assert_ne!(
            squeezed.rows, whole.rows,
            "premise: {squeeze:?} costs cells"
        );
        self.resize(squeeze);
        self.resize(FULL);
    }

    /// Wait until the window, at its full size, shows a frame, and has every
    /// cell spyc takes to be on it.
    fn wait_whole(&mut self, when: &str) {
        let mut whole = None;
        patience::until_seen(
            &format!("every cell on the window, {when}"),
            Duration::from_millis(50),
            || {
                let seen = self.term.seen.lock().unwrap().clone();
                let has = Cells::after(&seen, &self.resizes, true);
                let meant = Cells::after(&seen, &self.resizes, false);
                let named = |row: &Vec<char>| row.iter().collect::<String>().contains(NAME);
                let every = has.rows.iter().any(named) && has.rows == meant.rows;
                whole = every.then_some(has);
                every
            },
            || {
                let seen = self.term.seen.lock().unwrap().clone();
                let has = Cells::after(&seen, &self.resizes, true);
                let rows: Vec<String> = has.rows.iter().map(|r| r.iter().collect()).collect();
                format!("the window has:\n{}", rows.join("\n"))
            },
        );
        self.whole = whole;
    }
}

fn attached(test: impl FnOnce(&Jar, Window)) {
    let dirs = Dirs::new();
    // Names that fill the window, so each cell it loses held something.
    for n in 0..200 {
        let name = format!("{n:03}-{}", "wide-".repeat(18));
        std::fs::write(dirs.project.join(name), "").unwrap();
    }
    let jar = session(&dirs, NAME);
    let mut term = Attached::start(&dirs, &["attach", NAME]);
    term.wait_drawn(NAME);
    let mut window = Window {
        term: &term,
        resizes: Vec::new(),
        whole: None,
    };
    window.wait_whole("before it was resized");
    test(&jar, window);
    term.quit_spyc();
}

/// There and back between two of the client's looks at its size, as a
/// terminal's split opened and closed.
#[test]
fn a_window_back_at_its_size_at_once_is_drawn_whole_again() {
    attached(|_, mut window| {
        for squeeze in [(30, 50), (12, 100), (30, 50)] {
            window.there_and_back(squeeze);
            window.wait_whole(&format!("back at once from {squeeze:?}"));
        }
    });
}

/// There, the session told of it, and back.
#[test]
fn a_window_back_at_its_size_after_a_while_is_drawn_whole_again() {
    attached(|jar, mut window| {
        for squeeze in [(30, 50), (12, 100)] {
            window.resize(squeeze);
            let size = format!("{}x{}", squeeze.0, squeeze.1);
            eventually(&format!("the session to hear {size}"), || {
                jar.described("size").as_deref() == Some(size.as_str())
            });
            window.resize(FULL);
            window.wait_whole(&format!("back from {squeeze:?}"));
        }
    });
}

/// Changes at every distance from the client's looks, ending at the size the
/// window began at: however they fall, the last frame is whole.
#[test]
fn a_window_resized_again_and_again_ends_drawn_whole() {
    attached(|_, mut window| {
        for gap in [0, 40, 90, 130, 210, 260, 310] {
            for size in [(20, 60), (28, 90), FULL] {
                window.resize(size);
                std::thread::sleep(Duration::from_millis(gap));
            }
            window.wait_whole(&format!("after changes {gap} ms apart"));
        }
    });
}
