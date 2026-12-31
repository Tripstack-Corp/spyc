//! What one frame hands to the terminal's writer, and in what order with what
//! goes around it.

use ratatui::backend::CrosstermBackend;
use ratatui::layout::Rect;
use ratatui::{Terminal, TerminalOptions, Viewport};

use super::{App, ForegroundExec, RunCtx};
use crate::term_out::{TermOut, handed_over};

const BEGIN: &str = "\x1b[?2026h";
const END: &str = "\x1b[?2026l";

/// What `around` hands to the terminal's writer, a flush each, on an app with
/// a screen of its own. `around` is given what draws one frame.
fn handed(prepare: impl FnOnce(&mut App), around: impl Fn(&mut dyn FnMut())) -> Vec<String> {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(tmp.path().to_path_buf());
        app.view.term_size = (100, 32);
        prepare(&mut app);
        let mut terminal = Terminal::with_options(
            CrosstermBackend::new(TermOut::default()),
            TerminalOptions {
                viewport: Viewport::Fixed(Rect::new(0, 0, 100, 32)),
            },
        )
        .unwrap();
        let foreground = ForegroundExec {
            park: std::sync::Arc::default(),
            acked: std::sync::Arc::default(),
            reader_done: std::sync::Arc::default(),
            reader: std::thread::current(),
        };
        let mut ctx = RunCtx::for_test();
        let handed = handed_over(|| {
            around(&mut || {
                ctx.draw.mark(2);
                let now = ctx.last_refresh;
                app.render_frame(&mut terminal, &foreground, false, false, now, &mut ctx)
                    .unwrap();
            });
        });
        handed
            .into_iter()
            .map(|bytes| String::from_utf8(bytes).unwrap())
            .collect()
    })
}

/// A terminal paints a frame that comes in one write at once. In five it can
/// paint, and spyc's own jar passes on, each part alone.
#[test]
fn a_frame_is_one_flush_from_its_sync_wraps_begin_to_its_end() {
    let handed = handed(|_| {}, |draw| draw());
    let [title, frame] = handed.as_slice() else {
        panic!("the title, then the frame whole: {handed:#?}");
    };
    assert!(title.contains("\x1b]2;"), "{title:?}");
    assert!(frame.starts_with(BEGIN), "{frame:?}");
    assert!(frame.ends_with(END), "{frame:?}");
    assert_eq!(frame.matches(BEGIN).count(), 1, "{frame:?}");
}

/// What spyc writes between two frames, an OSC 52 here, stays between them.
#[test]
fn an_escape_handed_over_between_frames_stays_between_them() {
    let handed = handed(
        |_| {},
        |draw| {
            draw();
            crate::clipboard::copy_osc52("yanked").unwrap();
            draw();
        },
    );
    let [_title, first, clipboard, second] = handed.as_slice() else {
        panic!("a title and two frames, the clipboard between: {handed:#?}");
    };
    assert!(first.ends_with(END), "{first:?}");
    assert!(clipboard.contains("]52;"), "{clipboard:?}");
    assert!(second.starts_with(BEGIN), "{second:?}");
}

/// iTerm2 drops an inline image sent inside a synchronized update, so a frame
/// that shows one has no wrap. It is one flush all the same.
#[test]
fn a_frame_showing_an_image_is_one_flush_with_no_sync_wrap() {
    let image = |app: &mut App| {
        let protocol = crate::app::image_ops::raster_to_protocol(
            image::DynamicImage::new_rgba8(1, 1),
            &ratatui_image::picker::Picker::halfblocks(),
            1,
            1,
        )
        .unwrap();
        app.view.image_view = Some(crate::app::ImageView {
            protocol,
            encoded: Vec::new().into(),
            ext: "png",
            dims: (1, 1),
            origin: crate::app::image_ops::ImageOrigin::Pending { seq: 0 },
            dark: false,
            flash: None,
        });
    };
    let handed = handed(image, |draw| draw());
    let [_title, frame] = handed.as_slice() else {
        panic!("the title, then the frame whole: {handed:#?}");
    };
    assert!(!frame.contains("\x1b[?2026"), "{frame:?}");
}
