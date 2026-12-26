//! The `?` help and the about page are laid out again when the terminal's size
//! changes. The line that was on top stays there, or the one that now holds its
//! first word (#2651).

use super::clicks::drawn;
use super::*;

fn pager(app: &App) -> &PagerView {
    app.view.project().pager.as_ref().expect("a pager is open")
}

fn scroll_to(app: &mut App, line: usize) {
    let pager = app.view.project_mut().pager.as_mut();
    pager.expect("a pager is open").scroll = line;
}

/// The letters and digits of the pager's lines from `line` on.
fn text_from(app: &App, line: usize) -> String {
    let spans = pager(app).lines.range(line..).flat_map(|l| &l.spans);
    spans
        .flat_map(|s| s.content.chars())
        .filter(|c| c.is_alphanumeric())
        .collect()
}

/// Run `test` on each of the two pages, drawn at `size`.
fn each_page(size: (u16, u16), test: impl Fn(&mut App, &str)) {
    for (page, action) in [("help", Action::Help), ("about", Action::About)] {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            app.handle_resize(size.0, size.1);
            app.apply(&action).unwrap();
            drawn(&mut app);
            test(&mut app, page);
        });
    }
}

#[test]
fn help_and_about_keep_their_place_when_the_size_changes() {
    each_page((130, 24), |app, page| {
        let last = pager(app).lines.len() - 1;
        for (w, h) in [(131, 24), (129, 24), (100, 24), (150, 24), (130, 40)] {
            for line in (1..=last).step_by(7) {
                scroll_to(app, line);
                let before = text_from(app, line);
                let blank = before == text_from(app, line + 1);
                app.handle_resize(w, h);
                drawn(app);
                let how = format!("{page}, line {line}, {w}x{h}");
                let top = pager(app).scroll;
                let after = text_from(app, top);
                assert!(after.ends_with(&before), "{how}: now at {top}");
                if blank {
                    assert_eq!(after, before, "{how}: a blank line, now at {top}");
                } else {
                    let below = text_from(app, top + 1);
                    assert!(below.len() < before.len(), "{how}: it is below {top}");
                }
                if w == 130 {
                    assert_eq!(top, line, "{how}: the same width");
                }
                app.handle_resize(130, 24);
                drawn(app);
            }
        }
    });
}

/// The help goes from one column to two in a wide window, each with half of the
/// lines: the section that was on top is in view.
#[test]
fn the_help_shows_the_same_section_in_one_column_and_in_two() {
    each_page((130, 24), |app, page| {
        if page != "help" {
            return;
        }
        let lines = &pager(app).lines;
        let sections: Vec<(usize, String)> = (lines.iter().zip(lines.range(1..)).enumerate())
            .filter(|(_, (above, _))| above.width() == 0)
            .map(|(i, (_, line))| (i + 1, line.to_string()))
            .collect();
        assert!(sections.len() > 5, "{sections:?}");
        for (line, title) in sections {
            scroll_to(app, line);
            app.handle_resize(240, 24);
            let buf = drawn(app);
            assert_eq!(pager(app).columns, 2, "premise");
            let end = pager(app).scroll_max(pager(app).last_viewport_h.get());
            assert!(pager(app).scroll <= end, "{title}: past the end");
            let shown = (0..buf.area.height).any(|y| {
                let row: String = (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect();
                row.contains(&title)
            });
            assert!(shown, "{title} is out of view in two columns");
            app.handle_resize(130, 24);
        }
    });
}

/// `m` shows the about page's source, and a new width leaves it there.
#[test]
fn the_source_of_the_about_page_keeps_its_place_too() {
    each_page((130, 24), |app, page| {
        if page != "about" {
            return;
        }
        app.handle_key(key('m')).unwrap();
        scroll_to(app, 9);
        let before = text_from(app, 9);
        app.handle_resize(100, 24);
        drawn(app);
        assert!(!pager(app).markdown_rendered, "back to the rendered page");
        assert_eq!(pager(app).scroll, 9);
        assert_eq!(text_from(app, 9), before);
    });
}
