//! A mark on a folder of another host (#2182): set there, kept in `marks.toml`
//! by the host's name, and gone back to by its key alone.

use super::column::{Column, with_column};
use super::*;
use crate::app::state::Side;
use crate::remote::ssh::hosts;
use crate::state::Marks;

/// Write `marks.toml` by hand, each mark with its folder, and have the App read
/// it as a start does.
pub(super) fn by_hand(on: &mut Column, marks: &[(char, &str)]) {
    let of = |(letter, dir): &(char, &str)| {
        let dir = dir.replace('\u{1b}', "\\u001b");
        format!("[entries.{letter}]\ndir = \"{dir}\"\n")
    };
    let text: String = marks.iter().map(of).collect();
    let path = Marks::disk_path().unwrap();
    crate::state::private::write(&path, text.as_bytes()).unwrap();
    on.app.state.marks = Marks::load();
    assert_eq!(on.app.state.marks.entries.len(), marks.len(), "{text}");
}

/// The host's `srv` as `marks.toml` has it.
fn srv_in_the_file(on: &Column) -> String {
    format!(
        "/dev/null/spyc-remote/{}{}",
        on.scene.name,
        on.srv.display()
    )
}

fn at_home(on: &Column) -> bool {
    on.app.state.cur().listing.dir == on.here
}

/// Open the second column, which has the keys then.
pub(super) fn two_columns(on: &mut Column) {
    let effects = on.app.apply(&Action::OpenSecondCommander).unwrap();
    on.run(effects);
    on.app.land_open_folders();
    assert_eq!(on.app.focused_side(), Side::Right);
}

/// Disconnect the host, as `D` in `Space h` does.
pub(super) fn disconnect(on: &Column) {
    hosts().cut_off(on.scene.name);
    assert!(hosts().end_cut_off(on.scene.name));
    assert!(hosts().connected(on.scene.name).is_none(), "premise");
}

#[test]
fn a_mark_there_goes_back_to_the_entry() {
    with_column("fm-back", |on| {
        on.far();
        on.on("a.rs");
        on.go("ma");
        assert_eq!(on.said(), "mark 'a' set");
        on.go(&format!(":cd :{}\n", on.here.display()));
        on.go("mb");
        on.go("'a");
        assert_eq!(on.title(), on.named("srv"), "{}", on.said());
        assert_eq!(on.said(), "jumped to mark 'a'");
        assert_eq!(on.under(), "a.rs");
        on.go("'b");
        assert!(at_home(on), "{}", on.said());

        // Another start has it from the file.
        on.app.state.marks = Marks::load();
        std::fs::remove_file(on.srv.join("a.rs")).unwrap();
        on.go("'a");
        assert_eq!(on.title(), on.named("srv"), "{}", on.said());
        assert_eq!(on.under(), "sub/", "the entry is gone, so it is the top");
    });
}

#[test]
fn harpoon_is_refused_in_words_of_its_own() {
    with_column("fm-pins", |on| {
        on.far();
        on.on("a.rs");
        for keys in ["Ha", "Hx"] {
            on.go(keys);
            let said = on.said();
            assert!(said.contains("with harpoon on fm-pins:"), "{keys}: {said}");
        }
    });
}

/// The key connects a host that isn't connected, though the user had
/// disconnected it, and the list stays until the folder is there.
#[test]
fn a_mark_connects_its_host_as_a_cd_does() {
    with_column("fm-connects", |on| {
        on.far();
        on.on("b.txt");
        on.go("ma");
        on.go(&format!(":cd :{}\n", on.here.display()));
        disconnect(on);
        on.keys("'a");
        assert!(at_home(on), "it left before the host answered");
        assert_eq!(on.rows(), ["near.txt"]);
        let then = on.app.land_open_folders();
        on.run(then);
        assert_eq!(on.title(), on.named("srv"), "{}", on.said());
        assert_eq!(on.under(), "b.txt");
        assert!(!hosts().is_cut_off("fm-connects"));

        // The same as a link that was lost.
        on.go(&format!(":cd :{}\n", on.here.display()));
        hosts().end("fm-connects");
        on.go("'a");
        assert_eq!(on.title(), on.named("srv"), "{}", on.said());
    });
}

#[test]
fn esc_gives_up_a_mark_that_is_slow() {
    with_column("fm-slow", |on| {
        on.far();
        on.go("ma");
        on.go(&format!(":cd :{}\n", on.here.display()));
        let held = on.scene.ssh.hold_far("id", "");
        on.app.state.flash = None;
        on.keys("'a");
        held.wait_began(|| on.scene.ssh.said());
        assert!(at_home(on), "it left before the host answered");
        on.keys("\u{1b}");
        assert_eq!(
            on.said(),
            format!("cancelled opening {}", on.named("srv")),
            "the user is told what"
        );
        held.go();
        held.remove();
        on.app.land_open_folders();
        assert!(at_home(on), "it went there though given up");
    });
}

/// Reading the file connects nothing, whatever it holds, and a key goes to no
/// folder here for a mark that says it is on a host.
#[test]
fn a_file_written_by_hand_connects_nothing_and_goes_nowhere_here() {
    with_column("fm-file", |on| {
        let far = srv_in_the_file(on);
        let other = on.here.join("other");
        std::fs::create_dir_all(on.here.join("nowhere:/srv")).unwrap();
        std::fs::create_dir(&other).unwrap();
        // `..` steps out of the hosts' place: `/dev/null`, `/dev` and `/`.
        let out = format!("/dev/null/spyc-remote/../../..{}", other.display());
        let here = on.here.display().to_string();
        let marks = [
            ('a', &*far),
            ('b', "/dev/null/spyc-remote/nowhere/srv"),
            ('c', &*out),
            ('d', "/dev/null/spyc-remote"),
            ('e', "/dev/null/spyc-remote/-oProxyCommand=x\u{1b}[2J/srv"),
            ('f', &*here),
        ];
        by_hand(on, &marks);
        on.app.state.rebuild_rows();
        assert!(hosts().connected("fm-file").is_none(), "the file did it");

        for (key, words) in [
            (
                "'b",
                "spyc knows no host named nowhere: :remote add nowhere",
            ),
            ("'c", "mark 'c'"),
            ("'d", "mark 'd'"),
            ("'e", "spyc knows no host named"),
        ] {
            on.go(key);
            let said = on.said();
            assert!(at_home(on), "{key} went elsewhere: {said}");
            assert!(said.contains(words), "{key}: {said}");
            assert!(!said.contains('\u{1b}'), "{key}: {said:?}");
        }
        assert!(hosts().connected("fm-file").is_none());
        on.go("'a");
        assert_eq!(on.title(), on.named("srv"), "{}", on.said());
        on.go("'f");
        assert!(at_home(on), "{}", on.said());
    });
}

/// `marks.toml` as `m` writes it, read and written again by a spyc that knows no
/// such mark: each is kept, and a jump there finds no folder here.
#[test]
fn an_older_spyc_keeps_the_mark_and_goes_nowhere() {
    /// What 3.0's `state::marks` reads and writes.
    #[derive(serde::Deserialize, serde::Serialize)]
    struct Older {
        #[serde(default)]
        entries: std::collections::BTreeMap<String, OlderMark>,
    }
    #[derive(serde::Deserialize, serde::Serialize)]
    struct OlderMark {
        dir: PathBuf,
        #[serde(default)]
        focus: Option<PathBuf>,
    }
    with_column("fm-older", |on| {
        on.go("mh");
        on.far();
        on.on("a.rs");
        on.go("ma");
        let path = Marks::disk_path().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let older: Older = toml::from_str(&text).unwrap();
        assert_eq!(older.entries.len(), 2, "{text}");
        let far = &older.entries["a"].dir;
        assert_eq!(far, Path::new(&srv_in_the_file(on)));
        assert!(on.srv.is_dir(), "premise: the path is one here too");
        assert!(far.canonicalize().is_err(), "it is a folder here");
        assert_eq!(older.entries["h"].dir, on.here);

        std::fs::write(&path, toml::to_string(&older).unwrap()).unwrap();
        on.app.state.marks = Marks::load();
        on.go("'h");
        assert!(at_home(on), "{}", on.said());
        on.go("'a");
        assert_eq!((on.title(), on.under()), (on.named("srv"), "a.rs".into()));
    });
}

/// A mark goes by what its host's name means as it is used: refused when that is
/// nothing, though a link still stands, and good again once it is named.
#[test]
fn a_mark_goes_by_the_hosts_name() {
    with_column("fm-named", |on| {
        on.far();
        on.go("ma");
        on.go(&format!(":cd :{}\n", on.here.display()));
        let named = |on: &mut Column, alias: Option<String>| {
            let hosts = &mut on.app.state.active_project_mut().config.remote.hosts;
            let was = hosts.remove("fm-named");
            hosts.extend(alias.map(|alias| ("fm-named".to_string(), alias)));
            was
        };
        let alias = named(on, None);
        on.go("'a");
        let said = on.said();
        assert!(at_home(on), "{said}");
        assert!(
            said.contains("spyc knows no host named fm-named: :remote add fm-named"),
            "{said}"
        );
        named(on, alias);
        on.go("'a");
        assert_eq!(on.title(), on.named("srv"), "{}", on.said());
    });
}

/// After `:remote remove` and an add of the same name with another address, the
/// mark goes to that one, as a `:cd` that names the host does.
#[test]
fn a_mark_on_a_host_added_anew_goes_to_its_new_address() {
    let root = tempfile::tempdir().unwrap();
    crate::state::with_state_root(root.path(), || {
        let mut app = App::test_app(root.path().to_path_buf());
        let mark = crate::state::Mark {
            dir: "/dev/null/spyc-remote/fm-anew/srv".into(),
            focus: None,
        };
        app.state.marks.set('a', mark);
        let asks = |app: &mut App| {
            let effects = app.apply(&Action::JumpMark('a')).unwrap();
            format!("{effects:?}")
        };
        app.dispatch_command("remote add fm-anew one.example");
        assert!(asks(&mut app).contains("one.example"), "{}", asks(&mut app));
        // The first takes it off the project's list, the second forgets it.
        for _ in 0..2 {
            app.dispatch_command("remote remove fm-anew");
        }
        app.dispatch_command("remote add fm-anew two.example");
        let asked = asks(&mut app);
        assert!(
            asked.contains("two.example") && !asked.contains("one.example"),
            "{asked}"
        );
    });
}

/// A mark goes in the column the user works in, whichever that is, and leaves
/// the other as it is.
#[test]
fn a_mark_goes_in_the_column_with_the_keys() {
    with_column("fm-columns", |on| {
        two_columns(on);
        on.far();
        on.on("a.rs");
        on.go("ma");
        on.go(&format!(":cd :{}\n", on.here.display()));
        for (side, other) in [(Side::Left, Side::Right), (Side::Right, Side::Left)] {
            on.app.vsplit_focus(side);
            on.go("'a");
            assert_eq!(on.title(), on.named("srv"), "{side:?}: {}", on.said());
            assert_eq!(on.under(), "a.rs", "{side:?}");
            assert_eq!(on.app.state.col(other).listing.dir, on.here, "{side:?}");
            on.go(&format!(":cd :{}\n", on.here.display()));
        }
    });
}

/// `''` goes back and forth between a folder here and one on a host in either
/// column. With the host disconnected it goes home, and the way there says how
/// to connect it, as `''` names no host.
#[test]
fn the_way_back_works_in_each_column() {
    with_column("fm-prev", |on| {
        two_columns(on);
        for side in [Side::Left, Side::Right] {
            on.app.vsplit_focus(side);
            on.far();
            on.go("''");
            assert!(at_home(on), "{side:?}: {}", on.said());
            on.go("''");
            assert_eq!(on.title(), on.named("srv"), "{side:?}: {}", on.said());

            disconnect(on);
            on.go("''");
            assert!(at_home(on), "{side:?}: {}", on.said());
            on.go("''");
            assert!(at_home(on), "{side:?} left");
            let said = on.said();
            assert!(
                said.contains("fm-prev is disconnected; :remote connect fm-prev"),
                "{side:?}: {said}"
            );
            assert!(hosts().connected("fm-prev").is_none(), "{side:?}");
        }
    });
}
