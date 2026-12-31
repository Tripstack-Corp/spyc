//! A picture on another host (#2182) whose host has other tools, changes the
//! file as it is read or sends escape codes for it: it is shown whole or not at
//! all, and nothing the host chose reaches the terminal but as a picture.

use std::path::Path;

use image::ImageFormat;
use ratatui_image::picker::{Picker, ProtocolType};

use super::column::Column;
use super::pictures::{in_srv, picture, pressed, screen};
use super::*;

/// Put a program of one shell line on the host's PATH as each of the names.
fn stand_in(on: &Column, names: &[&str], line: &str) {
    for name in names {
        let at = on.scene.ssh.far_bin().join(name);
        crate::fork_lock::write_program(&at, format!("#!/bin/sh\n{line}\n")).unwrap();
    }
}

/// How many bytes of the picture show, or what is said, which holds no escape
/// code.
fn opened(on: &mut Column, name: &str) -> Result<usize, String> {
    on.on(name);
    let got = pressed(on, "\n").map(|view| view.encoded.len());
    if let Err(said) = &got {
        assert!(!said.contains(char::is_control), "{name}: {said:?}");
    }
    got
}

/// Busybox's tools do as well as the system's. A host with no od still shows a
/// picture no larger than a text may be.
#[test]
fn a_picture_comes_whole_from_the_tools_a_host_has() {
    in_srv("fp-tools", |on| {
        let small = picture(8, ImageFormat::Png);
        let large = picture(2000, ImageFormat::Png);
        std::fs::write(on.srv.join("small.png"), &small).unwrap();
        std::fs::write(on.srv.join("large.png"), &large).unwrap();
        on.far();
        stand_in(on, &["od"], "exit 127");
        assert_eq!(opened(on, "small.png"), Ok(small.len()));
        let cut = opened(on, "large.png").unwrap_err();
        assert!(cut.contains("the first 5 MB"), "{cut}");
        let busybox = ["/bin/busybox", "/usr/bin/busybox"];
        let Some(busybox) = busybox.iter().find(|at| Path::new(at).exists()) else {
            return;
        };
        let line = format!("exec {busybox} \"${{0##*/}}\" \"$@\"");
        stand_in(on, &["od", "tr", "wc", "head"], &line);
        for (name, bytes) in [("small.png", &small), ("large.png", &large)] {
            assert_eq!(opened(on, name), Ok(bytes.len()), "{name}");
        }
    });
}

/// The file changes once the host has said its size.
#[test]
fn a_picture_that_changes_as_it_comes_is_shown_whole_or_not() {
    in_srv("fp-changes", |on| {
        let (whole, less) = (picture(64, ImageFormat::Png), picture(8, ImageFormat::Png));
        let (at, other) = (on.srv.join("a.png"), on.srv.join("other"));
        std::fs::write(&at, &whole).unwrap();
        on.far();
        let (a, o) = (at.display(), other.display());
        for (change, said) in [
            (format!("cat {o} >> {a}"), None),
            (format!("mv {o} {a}"), Some("came only in part")),
            (format!("head -c 3000 {o} > {a}"), Some("came only in part")),
            (format!("rm {a}"), Some("couldn't be read")),
            (format!("rm {a}; echo words > {a}"), Some("a pager: ")),
        ] {
            std::fs::write(&at, &whole).unwrap();
            std::fs::write(&other, &less).unwrap();
            stand_in(
                on,
                &["wc"],
                &format!("n=$(/usr/bin/wc -c); {change}; echo $n"),
            );
            let got = opened(on, "a.png");
            match said {
                None => assert_eq!(got, Ok(whole.len() + less.len()), "{change}"),
                Some(said) => assert!(got.as_ref().is_err_and(|e| e.contains(said)), "{got:?}"),
            }
        }
    });
}

/// Escape codes in a picture's own notes, in what makes it broken, in what a
/// tool there says and in the size it gives: with each way to draw a picture,
/// none is on the screen or in what is said.
#[test]
fn an_escape_code_a_host_sends_for_a_picture_stays_out_of_the_screen() {
    const CODE: &[u8] = b"\x1b]52;c;SPYCMARKSPYCMARK\x07\x1b[2J";
    in_srv("fp-escapes", |on| {
        let jpeg = picture(8, ImageFormat::Jpeg);
        let note = [&[0xff, 0xfe, 0, CODE.len() as u8 + 2], CODE].concat();
        let noted = [&jpeg[..2], &note, &jpeg[2..], CODE].concat();
        let mut broken = picture(8, ImageFormat::Png);
        broken[37..41].copy_from_slice(b"\x1b[2J");
        std::fs::write(on.srv.join("noted.jpg"), &noted).unwrap();
        std::fs::write(on.srv.join("broken.png"), &broken).unwrap();
        on.far();
        for kind in [
            ProtocolType::Halfblocks,
            ProtocolType::Sixel,
            ProtocolType::Kitty,
            ProtocolType::Iterm2,
        ] {
            let mut picker = Picker::halfblocks();
            picker.set_protocol_type(kind);
            on.app.set_picker(Some(picker));
            assert_eq!(opened(on, "noted.jpg"), Ok(noted.len()), "{kind:?}");
            let shown = screen(on, 80);
            assert!(!shown.contains("SPYCMARK"), "{kind:?}");
            // As base64 has it, wherever in three bytes it begins.
            for coded in [
                "U1BZQ01BUktTUFlDTUFS",
                "WUNNQVJLU1BZQ01B",
                "UFlDTUFSS1NQWUNN",
            ] {
                assert!(!shown.contains(coded), "{kind:?}");
            }
            let why = opened(on, "broken.png").unwrap_err();
            assert!(why.contains("isn't shown"), "{why}");
        }
        stand_in(on, &["head"], "printf '\\033]0;x\\007no\\n' >&2; exit 3");
        let why = opened(on, "noted.jpg").unwrap_err();
        assert!(why.contains("couldn't be read"), "{why}");
        stand_in(on, &["wc"], "printf '\\033[2J7\\n'");
        let why = opened(on, "noted.jpg").unwrap_err();
        assert!(why.contains("no answer spyc can use"), "{why}");
    });
}

/// A picture that is all there but not made yet as another project comes to the
/// front isn't put over that one, and it is said.
#[test]
fn a_picture_made_once_another_project_is_in_front_is_not_shown_there() {
    in_srv("fp-elsewhere", |on| {
        std::fs::write(on.srv.join("a.png"), picture(8, ImageFormat::Png)).unwrap();
        on.far();
        on.on("a.png");
        on.keys("\n");
        let then = on.app.land_open_folders();
        on.run(then);
        let two = on.scene.dir.path().join("two");
        std::fs::create_dir_all(&two).unwrap();
        let two = on.app.add_test_project(&two);
        on.app.switch_project(two);
        eventually("the picture to be made", || {
            !on.app.runtime.image_results.is_empty()
        });
        on.app.apply_image_outcomes();
        assert!(on.app.view.image_view.is_none());
        assert!(on.said().contains("image not shown"), "{}", on.said());
    });
}
