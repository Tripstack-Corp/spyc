//! A session left in one terminal and attached to from another that answers spyc's
//! questions otherwise: each is driven by its own answers, a program run in
//! between too, and neither is left with what was the other's.

use super::attached_ways_out::is_as_it_was;
use super::*;

const PICTURE: &str = "picture.png";

/// A picture sent by the kitty protocol, which only a terminal that said it draws
/// one is sent.
const KITTY_PICTURE: &str = "a=T,";

fn picture_session(dirs: &Dirs) -> Jar {
    // Two colours, so that one drawn in half blocks has a block in it.
    image::RgbImage::from_fn(16, 16, |x, y| {
        image::Rgb(if (x / 4 + y / 4) % 2 == 0 {
            [200, 30, 30]
        } else {
            [30, 30, 200]
        })
    })
    .save(dirs.project.join(PICTURE))
    .unwrap();
    let jar = session(dirs, NAME);
    eventually("the picture under the cursor", || {
        dirs.context_shows(PICTURE)
    });
    jar
}

fn attach(dirs: &Dirs, answers: &'static [(&'static [u8], &'static [u8])]) -> Attached {
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let term = Attached::start_answering(dirs, spyc, &["attach", NAME], &[], answers);
    term.wait_drawn(PICTURE);
    term
}

/// Run `$` and come back, look at the picture and leave it.
fn use_it(term: &Attached) {
    term.type_keys(b"$");
    term.wait_for("the shell", "spyc subshell");
    let from = term.text().len();
    term.type_keys(b"exit\r");
    eventually("spyc back", || term.text()[from..].contains(PICTURE));
    let from = term.text().len();
    term.type_keys(b"\r");
    patience::until_seen(
        "the picture drawn",
        Duration::from_millis(50),
        || {
            let text = &term.text()[from..];
            text.contains(KITTY_PICTURE) || text.contains(['▀', '▄', '▌', '█'])
        },
        || format!("the terminal showed since:\n{:?}", &term.text()[from..]),
    );
    term.type_keys(b"q");
}

/// What of the kitty terminal's own `term` was sent: the keyboard flag, a picture.
fn kittys(term: &Attached) -> [bool; 2] {
    let text = term.text();
    [text.contains(KITTY_PUSH), text.contains(KITTY_PICTURE)]
}

#[test]
fn each_terminal_is_driven_by_its_own_answers() {
    for kitty_first in [true, false] {
        let dirs = Dirs::new();
        let _jar = picture_session(&dirs);
        let order = if kitty_first {
            [KITTY, PLAIN]
        } else {
            [PLAIN, KITTY]
        };
        let mut first = attach(&dirs, order[0]);
        use_it(&first);
        assert_eq!(kittys(&first), [kitty_first; 2], "{:?}", first.text());
        first.type_keys(b"\x04\x04");
        assert!(first.exit().success());

        let mut second = attach(&dirs, order[1]);
        use_it(&second);
        assert_eq!(kittys(&second), [!kitty_first; 2], "{:?}", second.text());
        second.quit_spyc();
        if !kitty_first {
            is_as_it_was(&second, "a quit in the second terminal");
        }
    }
}
