//! A pager opened at its tail before it has been drawn (`:fg` and `:task` on
//! a task's output, a streaming capture) learns its height only from its first
//! frame. That frame shows the tail as the real viewport fits it, so `j` and
//! `k` move one line from what's on screen, never jump to where the tail
//! should have been.

use super::*;
use crate::ui::pager::PagerView;
use ratatui::text::Line;

/// One rendered frame of `app` at its terminal size, as the loop draws one:
/// its rows, joined.
fn draw(app: &mut App) -> String {
    let (w, h) = app.view.term_size;
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();
    let buf = terminal.backend().buffer();
    (0..h)
        .map(|y| {
            (0..w)
                .map(|x| buf.cell((x, y)).map_or(" ", |c| c.symbol()))
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn pager(app: &App) -> &PagerView {
    app.view.project().pager.as_ref().expect("a pager is open")
}

#[test]
fn a_pager_opened_at_its_tail_shows_it_in_the_first_frame_and_k_moves_one_line() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(tmp.path().to_path_buf());
        app.view.term_size = (100, 80);
        let mut view = PagerView::new_plain("task".to_string(), Vec::new());
        view.lines = (1..=400).map(|i| Line::from(format!("line {i}"))).collect();
        view.scroll_to_bottom_auto();
        app.set_pager(view);

        let frame = draw(&mut app);
        let h = pager(&app).last_viewport_h.get();
        assert!(h > 40, "the pager is taller than the 40-row guess: {h}");
        let shown = pager(&app).scroll;
        assert_eq!(
            shown,
            pager(&app).scroll_max(h),
            "the first frame shows the tail"
        );
        let top = format!(" line {} ", shown + 1);
        let above = format!(" line {shown} ");
        assert!(
            frame.contains(&top) && frame.contains(" line 400 "),
            "{frame}"
        );
        assert!(
            !frame.contains(&above),
            "nothing above the tail's page is drawn: {frame}"
        );

        app.handle_pager_key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::empty()));
        assert_eq!(
            pager(&app).scroll,
            shown - 1,
            "k moves up one line from what was shown"
        );
        app.handle_pager_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::empty()));
        assert_eq!(pager(&app).scroll, shown, "and j back down one");
    });
}
