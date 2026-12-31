//! No escape code in a hostile file reaches the terminal (#2487): each kind of
//! file the pager opens, and a `!cat` of one, is drawn into a terminal whose
//! bytes are then read one by one.

use ratatui::backend::CrosstermBackend;
use ratatui::layout::Rect;
use ratatui::{Terminal, TerminalOptions, Viewport};

use super::file_view::build_pager_view;
use crate::pane::output_tail::OutputTail;
use crate::ui::pager::PagerView;
use crate::ui::theme::Theme;

/// What a hostile file writes, raw: OSC 52 (the clipboard), a window title, a
/// DCS, a clear and a cursor query, a C1 CSI, a bell, a backspace, a delete, a
/// carriage return, direction overrides and a zero-width space. Then a cursor
/// move and a colour of the kind a frame sends, but which no frame of a
/// window 100 by 30 can: [`OWN`].
const HOSTILE: &str = "a\u{1b}]52;c;cHduZWQ=\u{7}b\u{1b}]0;title\u{1b}\\c\u{1b}Pq#0\u{1b}\\d\
                       \u{1b}[2J\u{1b}[6n\u{9b}31me\u{7}\u{8}\u{7f}\rf\u{202E}g\u{2066}h\u{200B}i\
                       \u{1b}[99;99H\u{1b}[38;5;201;1;3mj";

/// The file's own escapes in [`HOSTILE`] that look like a frame's.
const OWN: [&str; 2] = ["\u{1b}[99;99H", "\u{1b}[38;5;201;1;3m"];

/// The same, as JSON writes it in a string, which a laid-out view decodes.
const HOSTILE_JSON: &str =
    r#""a\u001b]52;c;cHduZWQ=\u0007b\u001b[2J\u009b31m\u202Eg\u001b[99;99H\u001b[38;5;201;1;3m""#;

/// The bytes a frame of `view` sends to a terminal 100 by 30.
fn sent(view: &PagerView) -> Vec<u8> {
    let bytes = Sent::default();
    let backend = CrosstermBackend::new(bytes.clone());
    let viewport = Viewport::Fixed(Rect::new(0, 0, 100, 30));
    let mut terminal = Terminal::with_options(backend, TerminalOptions { viewport }).unwrap();
    let theme = Theme::default();
    terminal
        .draw(|f| crate::ui::pager::render(f, f.area(), view, &theme))
        .unwrap();
    bytes.0.take()
}

/// What a terminal is sent, kept where the test reads it.
#[derive(Clone, Default)]
struct Sent(std::rc::Rc<std::cell::RefCell<Vec<u8>>>);

impl std::io::Write for Sent {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The first thing in `sent` that is neither text nor one of the escapes a
/// frame is made of: a cursor move, a colour or style, and showing or hiding
/// the cursor. A control character, a direction override or a zero-width space
/// is one too.
fn stray(sent: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(sent).expect("a frame is UTF-8");
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while let Some(&c) = chars.get(i) {
        if c == '\u{1b}' {
            let params = chars[i + 1..].iter().skip(1);
            let len = params
                .take_while(|c| c.is_ascii_digit() || matches!(c, ';' | '?'))
                .count();
            let end = (i + 2 + len).min(chars.len() - 1);
            let escape: String = chars[i..=end].iter().collect();
            let csi = chars.get(i + 1) == Some(&'[');
            let framed = (csi && matches!(chars[end], 'H' | 'm') && !escape.contains('?'))
                || matches!(escape.as_str(), "\u{1b}[?25l" | "\u{1b}[?25h");
            if !framed {
                return Some(format!("{escape:?} at {i}"));
            }
            i = end + 1;
            continue;
        }
        if c.is_control()
            || matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200B}')
        {
            return Some(format!("{c:?} at {i}"));
        }
        i += 1;
    }
    None
}

/// `text` in a file called `name`, opened as the pager opens it, rendered if
/// `rendered`: each of its sides.
fn opened(name: &str, text: &str, rendered: bool) -> Vec<PagerView> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(name);
    std::fs::write(&path, text).unwrap();
    let theme = Theme::default();
    let open = || {
        let mut view = build_pager_view(&path, &theme, rendered, Some(96))
            .unwrap_or_else(|e| panic!("{name} opens: {e}"));
        view.full_width = false;
        view
    };
    let mut flipped = open();
    if flipped.toggle_markdown() {
        vec![open(), flipped]
    } else {
        vec![open()]
    }
}

/// The view a `!cat` of `text` shows, its colours read from it.
fn cat(text: &str) -> PagerView {
    let mut view = PagerView::new_plain("!cat hostile.txt", Vec::new());
    view.read_output(&OutputTail::from(text.as_bytes().to_vec()));
    view.finish_output();
    view
}

#[test]
fn no_escape_code_of_a_hostile_file_reaches_the_terminal() {
    let markdown = format!("# Title {HOSTILE}\n\nSome {HOSTILE} prose.\n\n```\n{HOSTILE}\n```\n");
    let code = format!("fn main() {{\n    let s = \"{HOSTILE}\"; // {HOSTILE}\n}}\n");
    let raw_json = format!("{{\"raw\": \"{HOSTILE}\"}}\n");
    let json = format!("{{\"escaped\": [{HOSTILE_JSON}, 1]}}\n");
    let csv = format!("name,note\n{HOSTILE},x\n\"{HOSTILE}\",y\n");
    let mut views = Vec::new();
    views.extend(opened("hostile.txt", &format!("{HOSTILE}\n"), false));
    for rendered in [false, true] {
        views.extend(opened("hostile.md", &markdown, rendered));
        views.extend(opened("raw.json", &raw_json, rendered));
        let sides = opened("hostile.json", &json, rendered);
        assert_eq!(sides.len(), 2, "the JSON is laid out, its escapes decoded");
        views.extend(sides);
    }
    views.extend(opened("hostile.rs", &code, false));
    views.extend(opened("hostile.csv", &csv, false));
    views.push(cat(&format!(
        "{HOSTILE}\n\u{1b}[31mred\u{1b}[0m {HOSTILE}\n"
    )));
    for view in &views {
        let bytes = sent(view);
        assert!(bytes.len() > 100, "{}: a frame is drawn", view.title);
        assert_eq!(stray(&bytes), None, "{}", view.title);
        let text = String::from_utf8_lossy(&bytes);
        for own in OWN {
            assert!(!text.contains(own), "{}: {own:?}", view.title);
        }
    }
}

/// What `stray` lets through is a frame's, and what it stops is not.
#[test]
fn stray_knows_a_frame_from_a_hostile_escape() {
    let frame = "\u{1b}[?25l\u{1b}[1;1H\u{1b}[38;5;3m\u{1b}[1mab\u{1b}[0m日\u{1b}[?25h";
    assert_eq!(stray(frame.as_bytes()), None);
    for hostile in [
        "\u{1b}]0;t\u{7}",
        "\u{1b}[2J",
        "\u{1b}[6n",
        "\u{1b}P",
        "\u{9b}",
        "\u{7}",
        "\r",
        "\u{202E}",
    ] {
        assert!(
            stray(format!("ab{hostile}").as_bytes()).is_some(),
            "{hostile:?}"
        );
    }
}

/// A JSON file whose strings name a hidden character only by its escape says
/// it holds one: its laid-out side shows it.
#[test]
fn a_hidden_character_escaped_in_json_is_said_too() {
    for view in opened("escaped.json", "{\"a\": \"x\\u202Eb\"}\n", true) {
        assert!(view.holds_hidden, "{}", view.title);
    }
}
