//! A file that its host, a Mac, has in name only is fetched there before it
//! comes (#2876). The host's `stat` is a stand-in that says so, as the system
//! alone can set that flag, and its `head` takes its time to read the first
//! byte, as a fetch does.

use super::column::{Column, with_column};
use super::column_check::sshs;
use super::files::{gf, paged, prints, tab_in};
use super::pictures::{in_srv, picture, pressed};
use super::*;
use crossterm::event::{KeyCode, KeyModifiers};

/// What `stat` prints of `b.txt` for the script that reads it: the flags of a
/// file that isn't there, and its size.
const AWAY: &str = "1073741824 12582912";

/// Have the host's `head` run `fetch`, a shell line, before the first byte.
fn fetches_by(on: &Column, fetch: &str) {
    on.scene.ssh.put_far("stat", AWAY);
    let head = on.scene.ssh.far_bin().join("head");
    let text =
        format!("#!/bin/sh\nif [ \"$2\" = 1 ]; then {fetch}; fi\nexec /usr/bin/head \"$@\"\n");
    crate::fork_lock::write_program(head, text).unwrap();
}

/// Press `Enter` on `b.txt` and wait for the prompt row to say what it waits
/// for.
fn waits(on: &mut Column) -> (ssh_host::Held, String) {
    fetches_by(on, "slow-fetch");
    let held = on.scene.ssh.hold_far("slow-fetch", ":");
    on.on("b.txt");
    on.keys("\n");
    held.wait_began(|| on.scene.ssh.said());
    if let Some(opening) = on.app.state.cur_mut().opening.as_mut() {
        opening.shown = true;
    }
    eventually("the row to say that the host fetches it", || {
        on.app.apply_file_outcomes();
        let row = on.app.folder_notice();
        row.is_some_and(|row| row.contains("to fetch"))
    });
    let row = on.app.folder_notice().unwrap();
    (held, row)
}

#[test]
fn a_file_its_host_has_to_fetch_is_waited_for_and_shown() {
    with_column("fn-fetch", |on| {
        on.far();
        let (held, row) = waits(on);
        let size = crate::fs::ops::format_size(12 * 1024 * 1024);
        assert_eq!(
            row,
            format!(
                "waiting for the host to fetch {size} from iCloud (Esc gives up): {}",
                on.named("srv/b.txt")
            )
        );
        held.go();
        let then = on.app.land_open_folders();
        on.run(then);
        let (title, _, text) = files::paged(&on.app);
        assert_eq!((title, text.as_str()), (on.named("srv/b.txt"), "b\n"));
    });
}

#[test]
fn esc_gives_up_a_file_its_host_fetches() {
    with_column("fn-esc", |on| {
        on.far();
        let (held, _) = waits(on);
        on.keys("\u{1b}");
        assert!(on.said().starts_with("cancelled opening"), "{}", on.said());
        assert!(on.app.folder_notice().is_none());
        held.go();
        let then = on.app.land_open_folders();
        on.run(then);
        assert!(on.app.view.project().pager.is_none(), "it opened after all");
    });
}

/// A fetch that fails is told from a file that can't be read.
#[test]
fn a_fetch_that_fails_says_so() {
    with_column("fn-fails", |on| {
        on.far();
        fetches_by(on, "echo no network >&2 || exit 1; exit 1");
        on.on("b.txt");
        on.go("\n");
        let said = on.said();
        assert!(said.starts_with(&on.named("srv/b.txt")), "{said}");
        assert!(
            said.contains("couldn't be fetched there: no network"),
            "{said}"
        );
    });
}

/// A host that says it fetches and never ends holds the list's keys, as any file
/// on its way does, and nothing else. `Esc` ends its `ssh` and drops them, and
/// spyc can then be left.
#[test]
fn a_fetch_that_never_ends_holds_nothing_past_esc() {
    with_column("fn-never", |on| {
        on.far();
        let before = sshs(on.scene);
        let (_held, _) = waits(on);
        assert_eq!(sshs(on.scene), before + 1, "premise: an ssh asks");
        on.keys(":q\n");
        on.press_with(KeyCode::Char('d'), KeyModifiers::CONTROL);
        assert!(!on.app.is_leaving(), "a key for the file was the list's");
        on.keys("\u{1b}");
        eventually("its ssh to end, the host still silent", || {
            sshs(on.scene) == before
        });
        let then = on.app.land_open_folders();
        on.run(then);
        assert!(!on.app.is_leaving(), "a dropped key left spyc");
        on.keys(":q\n");
        assert!(on.app.is_leaving(), "{}", on.said());
    });
}

/// A link that goes in the middle of a fetch ends it, though the fetch has no
/// limit, and is said.
#[test]
fn a_link_lost_in_a_fetch_is_said() {
    with_column("fn-lost", |on| {
        on.far();
        let (_held, _) = waits(on);
        on.scene.unreachable();
        let then = on.app.land_open_folders();
        on.run(then);
        let said = on.said();
        assert!(said.contains("lost the connection to fn-lost"), "{said}");
        assert!(on.app.view.project().pager.is_none());
    });
}

/// A picture over what a text may be, which its host fetches first, comes whole.
#[test]
fn a_large_picture_its_host_fetches_comes_whole() {
    in_srv("fn-picture", |on| {
        let bytes = picture(2000, image::ImageFormat::Png);
        assert!(bytes.len() > 5 * 1024 * 1024, "premise: a large one");
        std::fs::write(on.srv.join("large.png"), &bytes).unwrap();
        on.far();
        on.scene.ssh.put_far("stat", AWAY);
        on.on("large.png");
        let got = pressed(on, "\n").map(|view| view.encoded.len());
        assert_eq!(got, Ok(bytes.len()));
    });
}

/// `gf` with two paths on the screen: the newer one is fetched and shown, and if
/// it can't be fetched that is said of it. The older isn't shown for it.
#[test]
fn gf_fetches_the_newest_path_and_shows_no_older_one_for_it() {
    let Some(scene) = Scene::new("fn-gf") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let src = tab_in(scene, &mut app, "src");
        for name in ["older.rs", "newer.rs"] {
            std::fs::write(src.join(name), name).unwrap();
        }
        prints(&mut app, "older.rs");
        prints(&mut app, "newer.rs");
        scene.ssh.put_far("stat", AWAY);
        gf(&mut app, true);
        assert_eq!(paged(&app).2.trim_end(), "newer.rs");
        let head = scene.ssh.far_bin().join("head");
        let fails = "#!/bin/sh\necho no network >&2\nexit 1\n";
        crate::fork_lock::write_program(&head, fails).unwrap();
        gf(&mut app, true);
        let said = app.flash_text().unwrap_or_default().to_string();
        assert!(said.contains("newer.rs isn't on that Mac"), "{said}");
        assert!(said.contains("no network"), "{said}");
        assert!(app.view.project().pager.is_none(), "the older one is shown");
        std::fs::remove_file(head).unwrap();
        scene.close(&mut app);
    });
}
