//! A picture on another host shows as one here does (#2182): by each key that
//! opens a file there, whole or not at all. The host is this machine, so what
//! is shown is told to be the host's by its name.

use image::{DynamicImage, ImageFormat, RgbImage};
use ratatui::{Terminal, backend::TestBackend};
use ratatui_image::picker::Picker;

use super::column::{Column, with_column};
use super::*;
use crate::app::ImageView;
use crate::app::effect::{PaneTextKind, PaneTextSink};
use crate::app::image_ops::MAX_IMAGE_BYTES;

/// A picture that packs badly: `width` by 1000, about three bytes a pixel.
pub(super) fn picture(width: u32, format: ImageFormat) -> Vec<u8> {
    let mut noise = 1_u32;
    let pixels = RgbImage::from_fn(width, 1000, |_, _| {
        noise ^= noise << 13;
        noise ^= noise >> 17;
        noise ^= noise << 5;
        image::Rgb([noise as u8, (noise >> 8) as u8, (noise >> 16) as u8])
    });
    let mut out = std::io::Cursor::new(Vec::new());
    DynamicImage::from(pixels)
        .write_to(&mut out, format)
        .unwrap();
    out.into_inner()
}

/// A column in the host's `~/srv`, on a terminal that shows pictures.
pub(super) fn in_srv(name: &'static str, test: impl FnOnce(&mut Column)) {
    with_column(name, |on| {
        on.app.set_picker(Some(Picker::halfblocks()));
        test(on);
    });
}

/// The picture that `then` shows, or none and what is said.
pub(super) fn shown<'a>(on: &'a mut Column, then: Vec<Effect>) -> Result<&'a ImageView, String> {
    let shows = then
        .iter()
        .any(|effect| matches!(effect, Effect::ShowImageBytes(_)));
    on.run(then);
    if shows {
        eventually("the picture to be made", || {
            !on.app.runtime.image_results.is_empty()
        });
        on.app.apply_image_outcomes();
    }
    let pager = on.app.view.project().pager.as_ref();
    if let Some(pager) = pager {
        return Err(format!("a pager: {}", pager.title));
    }
    let said = on.app.flash_text().unwrap_or_default().to_string();
    on.app.view.image_view.as_ref().ok_or(said)
}

/// What a test does at the pane.
type Act = Box<dyn FnOnce(&mut App)>;

/// Press `keys` at the list, and what they show.
pub(super) fn pressed<'a>(on: &'a mut Column, keys: &str) -> Result<&'a ImageView, String> {
    on.app.state.flash = None;
    on.app.clear_pager();
    on.app.view.image_view = None;
    on.app.set_pane_focus(false);
    on.frame();
    on.keys(keys);
    let then = on.app.land_open_folders();
    shown(on, then)
}

/// Have `act` done at the pane, and what it shows.
fn at_the_pane<'a>(
    on: &'a mut Column,
    act: impl FnOnce(&mut App),
) -> Result<&'a ImageView, String> {
    on.app.state.flash = None;
    on.app.clear_pager();
    on.app.view.image_view = None;
    on.app.set_pane_focus(true);
    act(&mut on.app);
    let then = on.app.land_open_folders();
    shown(on, then)
}

/// The screen as text, `width` wide.
pub(super) fn screen(on: &mut Column, width: u16) -> String {
    on.app.view.term_size = (width, 24);
    let mut terminal = Terminal::new(TestBackend::new(width, 24)).unwrap();
    terminal.draw(|frame| on.app.render(frame)).unwrap();
    let buffer = terminal.backend().buffer();
    let cells: Vec<&str> = buffer
        .content
        .iter()
        .map(ratatui::buffer::Cell::symbol)
        .collect();
    let rows = cells.chunks(usize::from(width)).map(<[&str]>::concat);
    rows.collect::<Vec<_>>().join("\n")
}

/// `Enter`, `e` and `v` in the column show each kind of picture that spyc shows
/// here, larger than the most it reads of a text too, by what is in the file
/// and not by its name.
#[test]
fn a_picture_in_a_column_on_a_host_is_shown_as_one() {
    in_srv("fp-column", |on| {
        let large = picture(2000, ImageFormat::Png);
        assert!(large.len() > 5 << 20, "premise: {} bytes", large.len());
        let kinds = [
            ("large.png", large, "png"),
            ("photo.jpg", picture(40, ImageFormat::Jpeg), "jpg"),
            ("moves.gif", picture(8, ImageFormat::Gif), "gif"),
            ("web.webp", picture(8, ImageFormat::WebP), "webp"),
            ("no-ending", picture(8, ImageFormat::Png), "png"),
        ];
        for (name, bytes, _) in &kinds {
            std::fs::write(on.srv.join(name), bytes).unwrap();
        }
        std::fs::write(on.srv.join("words.png"), "only words\n").unwrap();
        on.far();
        for (name, bytes, ext) in &kinds {
            on.on(name);
            for key in ["\n", "e", "v"] {
                let view = pressed(on, key).unwrap_or_else(|why| panic!("{name}, {key:?}: {why}"));
                assert!(*view.encoded == *bytes, "{name}: not the file's own bytes");
                assert_eq!(view.ext, *ext, "{name}");
                let label = view.origin.label();
                assert_eq!(label, on.named(&format!("srv/{name}")));
                on.keys("q");
                assert!(on.app.view.image_view.is_none(), "{name}: `q` leaves it");
            }
        }
        on.on("words.png");
        let words = on.named("srv/words.png");
        assert_eq!(pressed(on, "\n").err(), Some(format!("a pager: {words}")));
        on.app.clear_pager();

        on.on("no-ending");
        pressed(on, "\n").unwrap();
        let row = screen(on, 200);
        let row = row.lines().last().unwrap().to_string();
        assert!(row.contains(&on.named("srv/no-ending")), "{row}");
        assert!(row.contains("Y copy path"), "{row}");
        assert!(!row.contains("o open"), "offers what it refuses: {row}");
    });
}

/// `gf`, `gF`, `J` and `^a u` show the picture a tab there named.
#[test]
fn a_picture_that_a_tab_on_a_host_named_is_shown_as_one() {
    in_srv("fp-tab", |on| {
        let src = files::tab_in(on.scene, &mut on.app, "src");
        let bytes = picture(8, ImageFormat::Png);
        std::fs::write(src.join("a.png"), &bytes).unwrap();
        files::prints(&mut on.app, "a.png:3");
        let named = format!("fp-tab:{}/a.png", src.display());
        let gf = |open_at_line| {
            move |app: &mut App| {
                app.execute_pane_text(
                    PaneTextKind::Pickable(200),
                    PaneTextSink::GotoFile { open_at_line },
                );
            }
        };
        let jump = |app: &mut App| {
            app.set_pane_focus(false);
            for effect in app.jump_to("fp-tab:~/src/a.png") {
                if let Effect::FileOp(op) = effect {
                    app.spawn_file_op(op);
                }
            }
        };
        let ways: [(&str, Act); 4] = [
            ("gf", Box::new(gf(false))),
            ("gF", Box::new(gf(true))),
            ("J", Box::new(jump)),
            ("^a u", Box::new(|app| app.jump_to_pane_path("a.png"))),
        ];
        for (way, act) in ways {
            let view = at_the_pane(on, act).unwrap_or_else(|why| panic!("{way}: {why}"));
            assert!(*view.encoded == bytes, "{way}");
            assert_eq!(view.origin.label(), named, "{way}");
        }
        on.app.view.image_view = None;
        on.scene.close(&mut on.app);
    });
}

/// A picture that is cut short, on the host or on its way, broken or too large
/// isn't shown, in part neither. What is said names the file and says more than
/// the decoder does.
#[test]
fn a_picture_that_is_not_whole_is_never_shown() {
    in_srv("fp-broken", |on| {
        let half = |format| {
            let mut bytes = picture(64, format);
            bytes.truncate(bytes.len() / 2);
            bytes
        };
        let mut broken = picture(64, ImageFormat::Png);
        broken[60..].fill(0);
        for (name, bytes) in [
            ("half.png", half(ImageFormat::Png)),
            ("half.jpg", half(ImageFormat::Jpeg)),
            ("half.gif", half(ImageFormat::Gif)),
            ("half.webp", half(ImageFormat::WebP)),
            ("broken.png", broken),
        ] {
            std::fs::write(on.srv.join(name), bytes).unwrap();
        }
        let huge = std::fs::File::create(on.srv.join("huge.png")).unwrap();
        std::io::Write::write_all(&mut &huge, &picture(8, ImageFormat::Png)).unwrap();
        huge.set_len(MAX_IMAGE_BYTES + 1).unwrap();
        std::fs::write(on.srv.join("whole.png"), picture(64, ImageFormat::Png)).unwrap();
        on.far();
        let mut wrong = Vec::new();
        let mut refuses = |on: &mut Column, name: &str, why: &str| {
            on.on(name);
            let named = on.named(&format!("srv/{name}"));
            match pressed(on, "\n") {
                Ok(_) => wrong.push(format!("{name} is shown")),
                Err(said) if said.starts_with(&named) && said.contains(why) => {}
                Err(said) => wrong.push(format!("{name}: {said:?} lacks {why:?}")),
            }
        };
        for name in [
            "half.png",
            "half.jpg",
            "half.gif",
            "half.webp",
            "broken.png",
        ] {
            refuses(on, name, "isn't shown: it is cut short, broken or");
        }
        refuses(on, "huge.png", "64 MB");
        let head = on.scene.ssh.far_bin().join("head");
        crate::fork_lock::write_program(&head, "#!/bin/sh\nexec /usr/bin/head -c 1000\n").unwrap();
        refuses(on, "whole.png", "came only in part");
        std::fs::remove_file(head).unwrap();
        assert!(wrong.is_empty(), "{wrong:#?}");
        on.on("whole.png");
        pressed(on, "\n").expect("the premise: it is whole");
    });
}

/// While a large one comes the prompt row says how much has, and `Esc` ends the
/// read.
#[test]
fn a_picture_on_its_way_says_how_far_it_is() {
    in_srv("fp-slow", |on| {
        let bytes = picture(1000, ImageFormat::Png);
        std::fs::write(on.srv.join("slow.png"), &bytes).unwrap();
        on.far();
        on.on("slow.png");
        let held = (on.scene.ssh).hold_far("head", "/usr/bin/head -c 1000000");
        on.keys("\n");
        held.wait_began(|| on.scene.ssh.said());
        if let Some(opening) = on.app.state.cur_mut().opening.as_mut() {
            opening.shown = true;
        }
        let of = format!("of {}", crate::fs::ops::format_size(bytes.len() as u64));
        eventually("the row to say how far it is", || {
            on.app.apply_file_outcomes();
            on.app.folder_notice().is_some_and(|row| row.contains(&of))
        });
        let row = on.app.folder_notice().unwrap();
        assert!(row.contains("Esc gives up"), "{row}");
        assert!(row.contains(&on.named("srv/slow.png")), "{row}");
        on.keys("\u{1b}");
        assert!(on.said().starts_with("gave up opening"), "{}", on.said());
        held.go();
        held.remove();
        on.app.land_open_folders();
        assert!(on.app.view.image_view.is_none());
    });
}

/// What acts on a file here is refused in the picture. What is made of its bytes
/// works, and its path is copied with its host.
#[test]
fn a_key_that_would_act_on_the_file_is_refused_in_the_picture() {
    in_srv("fp-keys", |on| {
        std::fs::write(on.srv.join("a.png"), picture(8, ImageFormat::Png)).unwrap();
        on.far();
        on.on("a.png");
        pressed(on, "\n").unwrap_or_else(|why| panic!("{why}"));
        for (key, why) in [
            ("o", "can't open a file elsewhere on fp-keys"),
            ("s", "can't save a file on fp-keys"),
        ] {
            on.keys(key);
            let view = on.app.view.image_view.as_ref().expect("still open");
            let said = view.flash.clone().unwrap_or_default();
            assert!(said.contains(why), "{key}: {said:?}");
        }
        let view = on.app.view.image_view.as_ref().expect("still open");
        assert_eq!(view.origin.yankable(), (on.named("srv/a.png"), "path"));
        on.app.state.active_project_mut().config.clipboard.command = Some("cat".into());
        on.keys("Y");
        let view = on.app.view.image_view.as_ref().expect("still open");
        let said = view.flash.clone().unwrap_or_default();
        assert!(said.contains("clipboard"), "{said:?}");
        on.keys("b");
        let pager = on.app.view.project().pager.as_ref().expect("its base64");
        assert!(pager.title.contains(&on.named("srv/a.png")));
        assert!(pager.far.is_some(), "`v` would open an editor");
        assert_eq!(std::fs::read_dir(&on.here).unwrap().count(), 1);
    });
}
