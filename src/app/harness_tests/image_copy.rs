//! `y` on an image shown full-screen decodes it on a worker (#2674): a photo can take a
//! second or more.
//!
//! The clipboard is a stand-in that takes a picture only once the test lets it, so no test
//! measures a time, and none writes the clipboard of the machine it runs on.

use super::*;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

const LOOK: Duration = Duration::from_millis(2);
const COPIES: &str = "copying to the clipboard\u{2026}";
const COPIED: &str = "image copied to clipboard";

/// What the stand-in was given, by width, and the test's leave for each.
struct Clip {
    came: mpsc::Receiver<usize>,
    go: mpsc::Sender<()>,
    has: Arc<Mutex<Vec<usize>>>,
}

fn with_clip(test: impl FnOnce(&mut App, &Clip)) {
    let (came_tx, came) = mpsc::channel();
    let (go, may) = mpsc::channel::<()>();
    let has = Arc::<Mutex<Vec<usize>>>::default();
    let (kept, may, came_tx) = (Arc::clone(&has), Mutex::new(may), Mutex::new(came_tx));
    let the_loops = std::thread::current().id();
    let put = move |picture: &arboard::ImageData<'static>| {
        if std::thread::current().id() == the_loops {
            return Err("it was decoded on spyc's first thread".to_owned());
        }
        let _ = came_tx.lock().unwrap().send(picture.width);
        // A test that has ended lets every copy go.
        let _ = may.lock().unwrap().recv();
        kept.lock().unwrap().push(picture.width);
        Ok(())
    };
    crate::clipboard::with_image_copies(put, || {
        let mut app = App::test_app(std::env::temp_dir());
        test(&mut app, &Clip { came, go, has });
    });
}

/// A picture `width` pixels wide over the whole window.
fn show(app: &mut App, width: u32) {
    let picture = image::DynamicImage::new_rgb8(width, 1);
    let mut encoded = std::io::Cursor::new(Vec::new());
    picture
        .write_to(&mut encoded, image::ImageFormat::Png)
        .unwrap();
    let picker = ratatui_image::picker::Picker::halfblocks();
    let protocol = crate::app::image_ops::raster_to_protocol(picture, &picker, 1, 1).unwrap();
    app.view.image_view = Some(crate::app::ImageView {
        protocol,
        encoded: encoded.into_inner().into(),
        ext: "png",
        dims: (width, 1),
        origin: crate::app::image_ops::ImageOrigin::Pending { seq: 0 },
        dark: false,
        flash: None,
    });
}

/// What spyc says: in the image's footer, or in the status bar with none open.
fn said(app: &App) -> String {
    let said = match &app.view.image_view {
        Some(image) => image.flash.as_deref(),
        None => app.flash_text(),
    };
    said.unwrap_or_default().to_owned()
}

fn until_said(app: &mut App, what: &str) {
    crate::patience::until(what, LOOK, || {
        app.apply_clipboard_writes();
        said(app).contains(what)
    });
}

fn until_it_came(clip: &Clip) -> usize {
    let mut width = None;
    crate::patience::until("the picture", LOOK, || {
        width = clip.came.try_recv().ok();
        width.is_some()
    });
    width.unwrap()
}

/// The keys go on while a picture is copied, and it is said to be copied once it is.
#[test]
fn y_on_an_image_leaves_the_copy_to_a_worker() {
    with_clip(|app, clip| {
        show(app, 3);
        app.handle_key(key('y')).unwrap();
        assert_eq!(said(app), COPIES);
        assert_eq!(until_it_came(clip), 3);
        app.apply_clipboard_writes();
        assert_eq!(said(app), COPIES, "said before the clipboard has it");
        clip.go.send(()).unwrap();
        until_said(app, COPIED);
        assert_eq!(*clip.has.lock().unwrap(), [3]);
    });
}

/// The worker reads the bytes the image on the screen has: `y` copies none of them on
/// spyc's first thread, however often it is pressed.
#[test]
fn y_on_an_image_shares_its_bytes_with_the_worker() {
    with_clip(|app, clip| {
        show(app, 3);
        let bytes = Arc::clone(&app.view.image_view.as_ref().unwrap().encoded);
        app.handle_key(key('y')).unwrap();
        assert_eq!(until_it_came(clip), 3);
        // The test's, the screen's and the worker's.
        assert_eq!(Arc::strong_count(&bytes), 3);
        clip.go.send(()).unwrap();
        until_said(app, COPIED);
    });
}

/// The bytes are read on the worker too, so what is wrong with them is said later.
#[test]
fn an_image_that_cant_be_read_says_so_once_its_worker_has_tried() {
    with_clip(|app, clip| {
        show(app, 3);
        app.view.image_view.as_mut().unwrap().encoded = b"no picture".to_vec().into();
        app.handle_key(key('y')).unwrap();
        assert_eq!(said(app), COPIES);
        until_said(app, "clipboard: ");
        assert!(clip.has.lock().unwrap().is_empty());
    });
}

/// A second `y` waits for the first copy, and the clipboard ends with the second picture.
#[test]
fn a_second_y_is_what_the_clipboard_ends_with() {
    with_clip(|app, clip| {
        show(app, 3);
        app.handle_key(key('y')).unwrap();
        assert_eq!(until_it_came(clip), 3);
        show(app, 5);
        app.handle_key(key('y')).unwrap();
        assert_eq!(said(app), COPIES);
        assert!(clip.came.try_recv().is_err(), "two copies at once");
        clip.go.send(()).unwrap();
        assert_eq!(until_it_came(clip), 5);
        clip.go.send(()).unwrap();
        crate::patience::until("the second copy", LOOK, || {
            app.apply_clipboard_writes();
            clip.has.lock().unwrap()[..] == [3, 5] && said(app) == COPIED
        });
    });
}

/// With the image closed, the status bar says how its copy went.
#[test]
fn a_closed_images_copy_is_said_in_the_status_bar() {
    with_clip(|app, clip| {
        show(app, 3);
        app.handle_key(key('y')).unwrap();
        until_it_came(clip);
        app.handle_key(key('q')).unwrap();
        assert!(app.view.image_view.is_none());
        clip.go.send(()).unwrap();
        until_said(app, COPIED);
    });
}

/// The end of spyc doesn't wait for a copy that takes long, and says that it may be lost.
#[test]
fn a_quit_leaves_an_image_that_is_still_copied() {
    with_clip(|app, clip| {
        show(app, 3);
        app.handle_key(key('y')).unwrap();
        until_it_came(clip);
        assert!(app.runtime.copies.turns.end(), "the user hears of it");
        assert!(clip.has.lock().unwrap().is_empty());
    });
}
