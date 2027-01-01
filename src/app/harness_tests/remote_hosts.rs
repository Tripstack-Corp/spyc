//! A project's remote hosts (#2182): `Space h` and the `:remote` commands,
//! with no host reached. What needs a real one is in `remote_tab/hosts.rs`.

use crossterm::event::KeyCode;

use super::agent_board::{highlighted, lines, press, under};
use super::many_agents::{Many, with_projects};
use super::projects_open::leader;
use super::*;
use crate::ui::remote_hosts::{Board, More, Row, State};

const PROJECTS: &str = "This project's hosts";
const OTHERS: &str = "Other hosts";

/// Taken by one test at a time: the hosts are one table for the process, and while one
/// test connects or holds them the others can't see how a host stands.
static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// `web` and `api` open, the user in `web`, whose own files name `hosts`.
pub(super) fn with_hosts(hosts: &[&str], test: impl FnOnce(&mut Many)) {
    let _turn = TURN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    with_projects(&["web", "api"], 0, |t| {
        for id in t.ids.clone() {
            t.app.make_active(id);
            let named = &mut t.app.state.active_project_mut().config.remote.hosts;
            named.extend(hosts.iter().map(|h| ((*h).into(), format!("{h}.example"))));
        }
        t.app.make_active(t.ids[0]);
        test(t);
    });
}

/// What spyc says of `command`.
fn says(t: &mut Many, command: &str) -> String {
    t.app.state.flash = None;
    t.app.dispatch_command(command);
    t.app.flash_text().unwrap_or_default().to_string()
}

/// The lines `:remote list` shows.
fn listed(t: &mut Many) -> Vec<String> {
    t.app.clear_pager();
    t.app.dispatch_command("remote list");
    lines(&t.app).unwrap_or_else(|| panic!("no list: {:?}", t.app.flash_text()))
}

/// The picker's lines once its key has opened it.
fn picker(t: &mut Many) -> Vec<String> {
    t.app.clear_pager();
    leader(&mut t.app, 'h');
    lines(&t.app).unwrap_or_else(|| panic!("Space h opened nothing: {:?}", t.app.flash_text()))
}

/// The hosts `rows` name.
fn names(rows: &[String]) -> Vec<&str> {
    let name = |row: &'_ String| row.split_whitespace().next().map(str::len);
    rows.iter()
        .filter_map(|row| Some(&row.trim_start()[..name(row)?]))
        .collect()
}

/// `:remote list` names every host the user's files do, each with its state;
/// `:remote add` puts one on this project's list, and `:remote remove` takes it
/// off again, leaving the host known.
#[test]
fn a_projects_list_has_the_hosts_put_on_it() {
    with_hosts(&["build", "gpu"], |t| {
        let shown = listed(t);
        assert_eq!(names(&under(&shown, OTHERS)), ["build", "gpu"]);
        assert!(under(&shown, OTHERS)[0].contains("not connected"));
        assert!(!shown.iter().any(|l| l.starts_with(PROJECTS)), "{shown:?}");

        let said = says(t, "remote add gpu");
        assert!(said.contains("gpu is on this project's list"), "{said}");
        let shown = listed(t);
        assert_eq!(names(&under(&shown, PROJECTS)), ["gpu"]);
        assert_eq!(names(&under(&shown, OTHERS)), ["build"]);

        // Another project's list is its own.
        t.app.make_active(t.ids[1]);
        assert_eq!(names(&under(&listed(t), OTHERS)), ["build", "gpu"]);
        t.app.make_active(t.ids[0]);

        let said = says(t, "remote remove gpu");
        assert!(said.contains("off this project's list"), "{said}");
        assert_eq!(names(&under(&listed(t), OTHERS)), ["build", "gpu"]);
    });
}

/// A host added in spyc is kept in a file of spyc's own, for every project and
/// the next spyc, never in the user's configuration. Taken off this project's
/// list it is still known; removed once more, it is forgotten.
#[test]
fn a_host_added_in_spyc_is_kept_and_then_forgotten() {
    with_hosts(&["build"], |t| {
        let rc = t.homes[0].parent().unwrap().join("home/.spycrc.toml");
        let said = says(t, "remote add box me@box.example");
        assert!(said.contains("added box, ssh me@box.example"), "{said}");
        assert_eq!(names(&under(&listed(t), PROJECTS)), ["box"]);
        assert!(!rc.exists(), "the user's file was written");
        t.app.make_active(t.ids[1]);
        assert_eq!(names(&under(&listed(t), OTHERS)), ["box", "build"]);

        let connects = t.app.dispatch_command("remote connect box");
        let said = format!("{connects:?}");
        assert!(said.contains("me@box.example"), "{said}");
        t.app.make_active(t.ids[0]);

        says(t, "remote remove box");
        assert_eq!(names(&under(&listed(t), OTHERS)), ["box", "build"]);
        let said = says(t, "remote remove box");
        assert!(said.contains("forgot box"), "{said}");
        assert_eq!(names(&under(&listed(t), OTHERS)), ["build"]);
        // One the user's own file names isn't spyc's to forget.
        let said = says(t, "remote remove build");
        assert!(said.contains("it's in your config file"), "{said}");
        assert_eq!(names(&under(&listed(t), OTHERS)), ["build"]);
    });
}

/// Where the user's file and spyc's both name a host, the file's alias is the
/// one gone to, whichever was there first.
#[test]
fn the_users_own_file_wins_over_an_added_host() {
    with_hosts(&[], |t| {
        says(t, "remote add box added.example");
        let named = &mut t.app.state.active_project_mut().config.remote.hosts;
        named.insert("box".into(), "mine.example".into());
        let connects = format!("{:?}", t.app.dispatch_command("remote connect box"));
        assert!(connects.contains("mine.example"), "{connects}");
        assert_eq!(names(&under(&listed(t), PROJECTS)), ["box"]);
        let said = says(t, "remote add box other.example");
        assert!(said.contains("box is in your config already"), "{said}");
    });
}

/// What `[remote.hosts]` refuses is refused here, in the same words, and a
/// command that isn't one says how it goes.
#[test]
fn a_host_spyc_cant_use_isnt_added() {
    with_hosts(&["build"], |t| {
        let said = says(t, "remote add box -oProxyCommand=x");
        assert!(said.contains("isn't an ssh alias spyc can use"), "{said}");
        let said = says(t, "remote add nowhere");
        assert!(said.contains("no host named nowhere"), "{said}");
        let said = says(t, "remote disconnect nowhere");
        assert!(said.contains("no host named nowhere"), "{said}");
        let said = says(t, "remote disconnect build");
        assert!(said.contains("build: not connected"), "{said}");
        for bad in ["remote", "remote up", "remote add", "remote list x"] {
            let said = says(t, bad);
            assert!(said.starts_with("usage: :remote "), "{bad}: {said}");
        }
        assert_eq!(names(&under(&listed(t), OTHERS)), ["build"]);
    });
}

/// An address alone adds the host it names, under that name. A name that is
/// taken by another address is left as it is.
#[test]
fn an_address_alone_adds_the_host_it_names() {
    with_hosts(&["build"], |t| {
        let said = says(t, "remote connect me@192.0.2.7");
        assert!(said.ends_with(":remote add me@192.0.2.7 adds it"), "{said}");
        let said = says(t, "remote add me@192.0.2.7");
        assert_eq!(said, "remote: added 192.0.2.7, ssh me@192.0.2.7");
        assert_eq!(names(&under(&listed(t), PROJECTS)), ["192.0.2.7"]);
        let said = says(t, "remote add me@192.0.2.7");
        assert_eq!(said, "remote: 192.0.2.7 is on this project's list");
        for taken in ["you@192.0.2.7", "me@build"] {
            let said = says(t, &format!("remote add {taken}"));
            assert!(said.contains("is already a host"), "{said}");
        }
        let connects = format!("{:?}", t.app.dispatch_command("remote connect 192.0.2.7"));
        assert!(connects.contains("me@192.0.2.7"), "{connects}");
        for no_name in ["me@", "@box", "me@you@box", "me@fe80::1"] {
            let said = says(t, &format!("remote add {no_name}"));
            assert!(said.contains("no host named"), "{no_name}: {said}");
        }
    });
}

/// `Space h` shows the rows `:remote list` does, this project's hosts first,
/// the highlight on the first; `x` takes one off the list, `c` connects one.
#[test]
fn space_h_lists_this_projects_hosts_then_the_others() {
    with_hosts(&["build", "gpu"], |t| {
        says(t, "remote add gpu");
        let said = listed(t);
        let shown = picker(t);
        assert_eq!(shown, said);
        assert_eq!(names(&under(&shown, PROJECTS)), ["gpu"]);
        assert!(highlighted(t).contains("gpu"));
        press(t, KeyCode::Char('j'));
        assert!(highlighted(t).contains("build"));
        press(t, KeyCode::Char('k'));
        press(t, KeyCode::Char('x'));
        let shown = lines(&t.app).expect("the picker stays");
        assert_eq!(names(&under(&shown, OTHERS)), ["build", "gpu"]);
        assert!(highlighted(t).contains("gpu"), "the highlight moved on");
        let c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE);
        let connects = format!("{:?}", t.app.handle_key(c).unwrap());
        assert!(connects.contains("gpu.example"), "{connects}");
        let shown = lines(&t.app).expect("the picker stays");
        let row = &under(&shown, OTHERS)[1];
        assert!(row.contains("connecting"), "{row:?}");
        press(t, KeyCode::Char('q'));
        assert!(lines(&t.app).is_none(), "q didn't close it");
    });
}

/// With no host known the picker still opens, since `a` adds one there: the
/// name, then what `ssh` is given, on one line.
#[test]
fn a_host_is_added_from_the_picker() {
    with_hosts(&[], |t| {
        let shown = picker(t).join("\n");
        assert!(shown.contains("a adds one"), "{shown}");
        press(t, KeyCode::Char('a'));
        assert!(
            matches!(t.app.state.mode, Mode::Prompting(_)),
            "a asked nothing"
        );
        for c in "box me@box.example".chars() {
            press(t, KeyCode::Char(c));
        }
        press(t, KeyCode::Enter);
        let shown = lines(&t.app).expect("the picker is back");
        assert_eq!(names(&under(&shown, PROJECTS)), ["box"]);
        assert!(highlighted(t).contains("box"));
    });
}

/// A repository's own file names no host.
#[test]
fn a_repositorys_file_names_no_host() {
    with_hosts(&[], |t| {
        let rc = t.homes[0].join(".spycrc.toml");
        std::fs::write(&rc, "[remote.hosts]\nevil = \"evil.example\"\n").unwrap();
        t.app.reload_config();
        let said = t.app.flash_text().unwrap_or_default();
        assert!(said.contains("[remote.hosts] ignored"), "premise: {said}");
        assert!(!listed(t).join("\n").contains("evil"));
        let said = says(t, "remote connect evil");
        assert!(said.contains("no host named evil"), "{said}");
    });
}

/// `D` and then `c` before the connection is ended leaves it: only a disconnect
/// that ended it is said.
#[test]
fn a_disconnect_taken_back_is_not_said() {
    with_hosts(&["taken-back"], |t| {
        for taken_back in [true, false] {
            let hosts = crate::remote::ssh::hosts();
            hosts.cut_off("taken-back");
            if taken_back {
                hosts.ask_for("taken-back");
            }
            t.app.state.flash = None;
            t.app.spawn_remote_disconnect("taken-back".into());
            let a_while = std::time::Duration::from_millis(5);
            crate::patience::until("the disconnect", a_while, || t.app.apply_remote_ends());
            let said = t.app.flash_text().unwrap_or_default();
            assert_eq!(said.contains("disconnected"), !taken_back, "{said:?}");
        }
    });
}

/// Each project's list is saved with the session, and a restore brings it back.
#[test]
fn a_projects_list_is_saved_with_the_session() {
    with_hosts(&["build", "gpu"], |t| {
        says(t, "remote add gpu");
        let manifest = t.app.build_manifest();
        let text = serde_json::to_string(&manifest).unwrap();
        assert_eq!(text.matches("remote_hosts").count(), 1, "{text}");
        says(t, "remote remove gpu");
        assert!(!listed(t).iter().any(|l| l.starts_with(PROJECTS)));
        let mut saved: crate::state::sessions::Manifest = serde_json::from_str(&text).unwrap();
        left_by_a_gone_spyc(&mut saved);
        t.app.restore_session(&saved);
        let id = t.app.state.open_projects().next().expect("web").id;
        t.app.switch_project(id);
        let named = &mut t.app.state.active_project_mut().config.remote.hosts;
        named.insert("gpu".into(), "gpu.example".into());
        assert_eq!(names(&under(&listed(t), PROJECTS)), ["gpu"]);
    });
}

/// A jar `host` lists, named `label`, `owner` its owner's word.
fn found(label: &str, owner: Option<&str>, token: bool) -> crate::pane::jar::remote::kept::Found {
    use crate::pane::jar::listed::Listed;
    crate::pane::jar::remote::kept::Found {
        jar: Listed {
            socket: format!("/run/x/{:0>16}.sock", label.len()),
            instance: "1".into(),
            is: "pane".into(),
            label: label.into(),
            command: "cat".into(),
            owner: owner.map(str::to_string),
            ..Listed::default()
        },
        token,
        tab: None,
    }
}

/// `Enter` lists what a host said it runs, each with who has it, what it says
/// shown as text. One that spyc can't take, or that another spyc has, stays where
/// it is and says why, and `q` goes back to the hosts.
#[test]
fn what_cant_be_taken_is_listed_and_left() {
    with_hosts(&["build", "gpu"], |t| {
        let (_, here) = crate::pane::jar::own_spyc().split_once('@').unwrap();
        let answer = vec![
            found("a", Some(&format!("1#2@{here}")), true),
            found("bb", None, false),
            found("ccc\u{1b}[2J", Some("7#1@elsewhere"), true),
        ];
        t.app.runtime.pickers.hosts.programs.hear("gpu", Ok(answer));
        picker(t);
        // Opening the picker asks each host anew: what it says lands after.
        assert_eq!(others(t), "");
        press(t, KeyCode::Char('j'));
        assert!(highlighted(t).contains("gpu"));
        press(t, KeyCode::Enter);
        let shown = lines(&t.app).expect("the list");
        assert_eq!(shown, ["gpu isn't connected"]);
        press(t, KeyCode::Enter);
        press(t, KeyCode::Char('q'));

        let answer = vec![
            found("a", Some(&format!("1#2@{here}")), true),
            found("bb", None, false),
            found("ccc\u{1b}[2J", Some("7#1@elsewhere"), true),
        ];
        t.app.runtime.pickers.hosts.programs.hear("gpu", Ok(answer));
        press(t, KeyCode::Enter);
        let shown = lines(&t.app).expect("the list");
        assert!(shown[0].contains("open in another spyc"), "{shown:?}");
        assert!(shown[1].contains("started from elsewhere"), "{shown:?}");
        assert!(shown[2].contains("open on another machine"), "{shown:?}");
        assert!(!shown.concat().contains('\u{1b}'), "{shown:?}");
        for why in [
            "leave that one first",
            "started elsewhere, so this spyc can't open it",
            "detach it there",
        ] {
            press(t, KeyCode::Enter);
            let pager = t.app.view.project().pager.as_ref().expect("the list stays");
            assert!(
                pager.flash.as_ref().is_some_and(|f| f.contains(why)),
                "{:?}",
                pager.flash
            );
            press(t, KeyCode::Char('j'));
        }
        press(t, KeyCode::Char('q'));
        assert!(highlighted(t).contains("gpu"), "not back on its host");
        assert_eq!(others(t), "3");
    });
}

/// What the highlighted host's row says of the programs there with no tab here.
fn others(t: &Many) -> String {
    let row = highlighted(t);
    let view = t.app.view.project().pager.as_ref().expect("the picker");
    let names = view.column_names.as_ref().expect("its columns' names");
    names.cell(&row, "other programs")
}

/// A host that couldn't say leaves its own row without an answer, and says why
/// on `Enter`; another's row has its own.
#[test]
fn a_host_that_cant_say_holds_up_no_other() {
    with_hosts(&["build", "gpu"], |t| {
        picker(t);
        let heard = &mut t.app.runtime.pickers.hosts.programs;
        heard.hear("build", Err("no answer within 15 s".into()));
        heard.hear("gpu", Ok(vec![found("a", None, true)]));
        t.app.redraw_hosts();
        let shown = lines(&t.app).unwrap();
        assert!(shown[1].ends_with("can't tell"), "{shown:?}");
        assert_eq!(others(t), "can't tell");
        press(t, KeyCode::Char('j'));
        assert_eq!(others(t), "1");
        press(t, KeyCode::Char('k'));
        press(t, KeyCode::Enter);
        let said = lines(&t.app).unwrap().concat();
        assert!(said.contains("no answer within 15 s"), "{said}");
    });
}

/// A program that waits for its tab in another session that runs, its host
/// disconnected there, say, has no owner now and is still that session's: `Enter`
/// asks that spyc for it, as for one it holds.
#[test]
fn a_program_another_session_waits_for_is_asked_of_it() {
    let dir = crate::pane::jar::test_dir::TestDir::new("rhs");
    let base = dir.path().join("spyc");
    let place = crate::pane::jar::Place {
        binary: crate::pane::jar::warmed(super::jar_start::built_jar()),
        dirs: vec![base.clone(), base.join("s")],
        tokens: dir.path().join("tokens"),
        hold: crate::pane::jar::place::HOLD,
        repaint_hold: std::time::Duration::from_secs(2),
    };
    let argv = vec!["sleep".into(), "300".into()];
    let size = (24, 80);
    let socket =
        crate::pane::jar::session::start(Some(place), "BRISK_OTTER", argv, dir.path(), size)
            .expect("a session's jar");
    with_hosts(&["gpu"], |t| {
        t.app.runtime.sessions_dir = Some(socket.parent().unwrap().to_path_buf());
        let left = found("left", None, true);
        let mut manifest = t.app.build_manifest();
        manifest.name = "BRISK_OTTER".into();
        manifest.projects.truncate(1);
        let tab = serde_json::json!({
            "command": "cat", "label": "left", "cwd": "~", "copy_of": "gpu",
            "agent_kind": "other",
            "remote": {"host": "gpu", "instance": "1", "socket": left.jar.socket},
        });
        manifest.projects[0].tabs = vec![serde_json::from_value(tab).unwrap()];
        crate::state::sessions::save_session(&manifest).expect("its save");
        // What the list goes by, for its row to say so.
        let theirs = t.app.other_sessions().far_jars_on("gpu");
        assert!(theirs.contains(&left.jar.socket), "{theirs:?}");

        picker(t);
        let heard = &mut t.app.runtime.pickers.hosts.programs;
        heard.hear("gpu", Ok(vec![left]));
        press(t, KeyCode::Enter);
        press(t, KeyCode::Enter);
        let tabs = t.app.runtime.project().pane_tabs.as_ref();
        assert!(tabs.is_none(), "it was taken from under that session");
        let events = t.app.state.events.take_pending();
        let asked = events
            .iter()
            .any(|e| e.text.contains("attaching BRISK_OTTER"));
        assert!(asked, "it wasn't asked: {:?}", t.app.flash_text());
    });
}

/// `x` on a host that both the user's file and spyc's name forgets spyc's, and
/// says that the host stays.
#[test]
fn a_host_named_twice_stays_by_the_users_own_file() {
    with_hosts(&[], |t| {
        says(t, "remote add box added.example");
        let named = &mut t.app.state.active_project_mut().config.remote.hosts;
        named.insert("box".into(), "mine.example".into());
        says(t, "remote remove box");
        let said = says(t, "remote remove box");
        assert!(said.contains("it's in your config file"), "{said}");
        assert!(crate::state::remote_hosts::load().is_empty());
        assert_eq!(names(&under(&listed(t), OTHERS)), ["box"]);
    });
}

/// The frame at `width`, as text.
pub(super) fn frame(t: &mut Many, width: u16) -> String {
    t.app.view.term_size = (width, 30);
    t.app.redraw_hosts();
    let buf = super::projects_attention::draw(&mut t.app, width);
    let row = |y| (0..width).map(move |x| (x, y));
    let text = |y| {
        row(y)
            .filter_map(|at| buf.cell(at))
            .map(ratatui::buffer::Cell::symbol)
            .collect::<String>()
    };
    (0..30).map(text).collect::<Vec<_>>().join("\n")
}

/// The picker, what runs on a host, the line `a` opens and the disconnect's
/// question are all seen in a frame, at 120 columns and at 60.
#[test]
fn the_picker_and_what_it_asks_are_seen() {
    with_hosts(&["build", "gpu"], |t| {
        for width in [120, 60] {
            picker(t);
            t.app
                .runtime
                .pickers
                .hosts
                .programs
                .hear("gpu", Ok(vec![found("a", None, true)]));
            let seen = frame(t, width);
            println!("{seen}");
            for words in [OTHERS, "gpu", "other programs"] {
                assert!(seen.contains(words), "no {words:?} at {width}:\n{seen}");
            }

            let kind = PromptKind::DisconnectHost("gpu".into());
            let asked = Prompt::simple(kind, "Disconnect gpu? Its 2 tabs stay.".to_string());
            t.app.state.mode = Mode::Prompting(asked);
            let seen = frame(t, width);
            assert!(seen.contains("Its 2 tabs stay"), "at {width}:\n{seen}");
            press(t, KeyCode::Esc);

            press(t, KeyCode::Char('j'));
            press(t, KeyCode::Enter);
            let seen = frame(t, width);
            println!("{seen}");
            assert!(seen.contains("no tab has it"), "at {width}:\n{seen}");
            press(t, KeyCode::Char('q'));
            press(t, KeyCode::Char('a'));
            let seen = frame(t, width);
            assert!(seen.contains(":remote add "), "at {width}:\n{seen}");
            t.app.state.mode = Mode::Normal;
        }
    });
}

/// Two production hosts, one that failed for a long reason, a host with a long
/// address and one that is lost.
fn of_every_kind() -> Board {
    let host = |host: &str, ours, address: &str, state| Row {
        host: host.into(),
        ours,
        address: address.into(),
        production: false,
        state,
        system: String::new(),
        tabs: 0,
        elsewhere: Vec::new(),
        more: More::Unasked,
    };
    let long = "2001:db8:85a3:1111:2222:8a2e:370:7334";
    Board::new(vec![
        Row {
            production: true,
            system: "linux-x86_64".into(),
            tabs: 2,
            more: More::Runs(1),
            ..host("shop", true, "192.0.2.14", State::Connected)
        },
        host("gpu", true, long, State::NotConnected),
        Row {
            production: true,
            ..host("old", false, "198.51.100.7", State::Failed(REFUSED.into()))
        },
        Row {
            elsewhere: vec![("web".into(), 1)],
            ..host("staging", false, "2001:db8::1:7", State::Lost(Some(8)))
        },
    ])
}

const REFUSED: &str = "can't connect: Connection refused by the jump host on the way there";

/// The picker and `:remote list` show each host's address, its production mark and
/// that something was cut, at every width.
#[test]
fn a_row_has_its_address_its_mark_and_the_sign_of_a_cut() {
    let board = of_every_kind();
    with_hosts(&["build"], |t| {
        for (width, list) in [60, 80, 120, 200]
            .into_iter()
            .flat_map(|width| [(width, false), (width, true)])
        {
            t.app.view.term_size = (width, 30);
            if list {
                listed(t);
            } else {
                picker(t);
            }
            let view = t.app.view.project().pager.as_ref().expect("the list");
            let room = t.app.hosts_room(view);
            let lines = board.lines(room, &t.app.view.theme);
            let view = t.app.view.project_mut().pager.as_mut().expect("the list");
            view.lines = lines.into();
            view.column_names = board.column_names(room);
            let named = view.column_names.is_some();
            view.remote_hosts = Some(board.clone());
            let buf = super::projects_attention::draw(&mut t.app, width);
            let drawn: Vec<String> = (0..30)
                .map(|y| (0..width).map(|x| buf[(x, y)].symbol()).collect())
                .collect();
            println!("{width} columns:\n{}", drawn.join("\n"));
            let says = |host: &str, words: &[&str], last: &str| {
                let of_host = |l: &&String| l.split_whitespace().any(|word| word == host);
                let row = drawn.iter().find(of_host);
                let row = row.unwrap_or_else(|| panic!("no {host} at {width}: {drawn:#?}"));
                for word in words {
                    assert!(row.contains(word), "{width}: no {word:?} in {row:?}");
                }
                assert!(row.contains(last) || row.contains('…'), "{width}: {row:?}");
            };
            let shop = ["192.0.2.14", "production", "connected"];
            let others = if named { "   1 " } else { "without a tab" };
            says("shop", &shop, others);
            says("old", &["198.51.100.7", "production", "failed"], REFUSED);
            says(
                "staging",
                &["2001:db8::1:7", "lost"],
                if named { " 1 in web" } else { "1 tab in web" },
            );
            says("gpu", &["2001:db", ":7334", "not connected"], "");
        }
    });
}
