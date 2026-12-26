//! `$NO_COLOR` (#2601): a frame with no colour until `C`, and what the next
//! terminal to attach asks for.

use super::*;
use crate::ui::color_depth::{ColorDepth, Colours};

use ratatui::style::{Color, Modifier};

mod marks;

/// What `none` asks of a truecolor terminal.
const fn colours(none: bool) -> Colours {
    Colours {
        depth: ColorDepth::TrueColor,
        none,
    }
}

/// The next frame, settled as the loop settles it: whether any cell has a
/// colour, and whether any is in reverse video.
fn frame(app: &mut App) -> (bool, bool) {
    let backend = ratatui::backend::TestBackend::new(80, 20);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    terminal
        .draw(|f| {
            app.render(f);
            app.view.settle_colours(f.buffer_mut());
        })
        .unwrap();
    let cells = &terminal.backend().buffer().content;
    (
        cells
            .iter()
            .any(|c| c.fg != Color::Reset || c.bg != Color::Reset),
        cells
            .iter()
            .any(|c| c.modifier.contains(Modifier::REVERSED)),
    )
}

/// No colour and a cursor that shows, until `C` turns the colours on. A
/// terminal that asks for the same leaves `C`'s choice alone, and one that asks
/// for the other gets it.
#[test]
fn no_color_holds_until_c_or_another_terminal() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(tmp.path().to_path_buf());
        app.seed_rows(&["a.rs", "b.rs"]);
        app.view.set_colours(colours(true));
        assert_eq!(frame(&mut app), (false, true), "under NO_COLOR");

        app.handle_key(key('C')).unwrap();
        assert!(frame(&mut app).0, "`C` turned the colours on");
        app.view.set_colours(colours(true));
        assert!(frame(&mut app).0, "the same answer keeps them on");

        app.view.set_colours(colours(false));
        assert!(frame(&mut app).0, "a terminal without NO_COLOR");
        app.view.set_colours(colours(true));
        assert_eq!(frame(&mut app), (false, true), "and one with it again");
    });
}
