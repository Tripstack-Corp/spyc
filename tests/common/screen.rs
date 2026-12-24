//! What a terminal shows of what it was sent, for the integration tests that
//! read spyc's screen. A frame draws only the cells that changed, and a redraw
//! can come between two of them, so a line is whole only here.

/// The screen of a terminal of `rows` by `cols` that was sent `text`, a line
/// for each row. It knows the sequences spyc draws with.
pub fn shown(text: &str, (rows, cols): (usize, usize)) -> String {
    let blank = || vec![vec![' '; cols]; rows];
    let mut cells = blank();
    let (mut row, mut col) = (0, 0);
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => match chars.next() {
                Some('[') => {
                    let mut args = String::new();
                    let Some(end) = chars.by_ref().find(|c| {
                        args.push(*c);
                        ('@'..='~').contains(c)
                    }) else {
                        break;
                    };
                    args.pop();
                    let mut given = args.split(';').map(|n| n.parse().unwrap_or(0));
                    let first: usize = given.next().unwrap_or(0);
                    let second: usize = given.next().unwrap_or(0);
                    match end {
                        'H' => (row, col) = (first.max(1) - 1, second.max(1) - 1),
                        'G' => col = first.max(1) - 1,
                        'd' => row = first.max(1) - 1,
                        'C' => col += first.max(1),
                        'K' if row < rows => cells[row][col.min(cols)..].fill(' '),
                        'J' => cells = blank(),
                        'h' if args == "?1049" => cells = blank(),
                        _ => {}
                    }
                }
                // A string, to its bell or its `ESC \`.
                Some(']' | '_' | 'P') => {
                    let end = chars.by_ref().find(|c| matches!(c, '\x07' | '\x1b'));
                    if end == Some('\x1b') {
                        chars.next();
                    }
                }
                _ => {}
            },
            '\r' => col = 0,
            '\n' => row += 1,
            c if c >= ' ' => {
                if row < rows && col < cols {
                    cells[row][col] = c;
                }
                col += 1;
            }
            _ => {}
        }
    }
    let lines: Vec<String> = cells.iter().map(|line| line.iter().collect()).collect();
    lines.join("\n")
}
