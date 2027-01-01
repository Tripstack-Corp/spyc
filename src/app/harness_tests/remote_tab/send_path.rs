//! `^a s` and a prompt in a column on another host (#2875): the path goes to a tab on
//! that host as it is there, and to any other tab with its host in front.

use crossterm::event::{KeyCode, KeyModifiers};

use super::column::{Column, with_column};
use super::moved_host::{by_another_alias, moves_to_nowhere};
use super::*;
use crate::config::remote_map::PathMap;
use crate::keymap::user::BoundAction;
use crate::shell::shell_quote;

/// Open a tab, on `host` or here, whose program adds each line it reads to the file this
/// returns, and give the list the keys again.
fn reader(on: &mut Column, host: Option<&str>, name: &str) -> PathBuf {
    let got = on.scene.dir.path().join(name);
    let reads = format!("cat >> {}", shell_quote(&got.to_string_lossy()));
    if let Some(host) = host {
        let effects = on.app.dispatch_command(&format!("tab @{host} {reads}"));
        assert!(effects.is_empty(), "{effects:?}");
        land(&mut on.app);
        assert!(
            tabs(&mut on.app).active().jarred(),
            "{}",
            shown(&mut on.app)
        );
    } else {
        let here = on.here.clone();
        assert!(on.app.open_landed_tab_in(&reads, &here), "a tab here");
    }
    on.app.set_pane_focus(false);
    got
}

fn chord(on: &mut Column, key: char) {
    on.app.state.flash = None;
    on.press_with(KeyCode::Char('a'), KeyModifiers::CONTROL);
    on.press(KeyCode::Char(key));
}

/// Press `Enter` for the active tab, and give the line its program then read into `got`.
fn line(on: &mut Column, got: &std::path::Path) -> String {
    let lines = |text: &str| text.matches('\n').count();
    let before = std::fs::read_to_string(got).map_or(0, |text| lines(&text));
    type_into(&mut on.app, b"\r");
    let mut text = String::new();
    eventually("the line to be read", || {
        on.app.drain_pane_output();
        text = std::fs::read_to_string(got).unwrap_or_default();
        lines(&text) > before
    });
    text.lines().last().unwrap_or_default().to_string()
}

/// What `^a s` types into the active tab.
fn sent(on: &mut Column, got: &std::path::Path) -> String {
    chord(on, 's');
    assert_eq!(on.said(), "sent 1 path(s) to pane");
    line(on, got)
}

fn close(on: &mut Column) {
    on.app.close_active_tab_now();
    on.app.see_closes_out("test");
}

#[test]
fn a_far_path_names_its_host_for_a_tab_here_and_not_for_one_there() {
    with_column("sp-both", |on| {
        std::fs::create_dir(on.srv.join("two words")).unwrap();
        std::fs::create_dir(on.srv.join("empty")).unwrap();
        for host in [None, Some("sp-both")] {
            let got = reader(on, host, &format!("got-{}", host.is_some()));
            let whole = |on: &Column, path: &str| {
                let there = on.srv.join(path).display().to_string();
                let front = if host.is_some() { "" } else { "sp-both:" };
                format!("{front}{there}")
            };
            on.far();
            for name in ["a.rs", "sub/", "link", "two words/"] {
                on.on(name);
                let path = shell_quote(&whole(on, name));
                assert_eq!(sent(on, &got), format!("{path} "), "{host:?}");
            }
            // Over the whole screen the pager has the keys, as with a file here.
            on.on("b.txt");
            on.go("\n");
            assert_eq!(files::paged(&on.app).0, on.named("srv/b.txt"));
            chord(on, 's');
            on.app.clear_pager();
            assert_eq!(line(on, &got), "", "typed from the pager");
            assert_eq!(sent(on, &got), format!("{} ", whole(on, "b.txt")));

            // The rows are the last folder's while another opens.
            on.on("empty/");
            on.keys("\n");
            assert!(on.app.send_selection_to_pane().is_empty(), "{host:?}");
            assert!(on.said().contains("is still opening"), "{}", on.said());
            on.go("");
            assert_eq!(on.title(), on.named("srv/empty"));
            chord(on, 's');
            assert_eq!(on.said(), "nothing selected");
            close(on);
        }
    });
}

/// The host's `map` has no say: the file picked is the one there, and its copy here may
/// be another.
#[test]
fn a_mapped_far_path_is_still_the_one_there() {
    with_column("sp-map", |on| {
        std::fs::write(on.here.join("a.rs"), "the copy here\n").unwrap();
        let map = PathMap::new(vec![(on.srv.display().to_string(), on.here.clone())]);
        let remote = &mut on.app.state.active_project_mut().config.remote;
        remote.maps.insert("sp-map".into(), map);
        let there = on.srv.join("a.rs").display().to_string();
        for (host, typed) in [
            (None, format!("sp-map:{there} ")),
            (Some("sp-map"), format!("{there} ")),
        ] {
            let got = reader(on, host, &format!("got-{}", host.is_some()));
            on.far();
            on.on("a.rs");
            assert_eq!(sent(on, &got), typed);
            close(on);
        }
    });
}

/// A file here that the `map` has there goes under the rule for one here, in a tab there too.
#[test]
fn a_mapped_name_with_a_control_character_is_not_typed() {
    with_column("sp-ctl", |on| {
        let map = PathMap::new(vec![(on.srv.display().to_string(), on.here.clone())]);
        let remote = &mut on.app.state.active_project_mut().config.remote;
        remote.maps.insert("sp-ctl".into(), map);
        let prompts = &mut on.app.state.active_project_mut().config.prompts;
        prompts.insert("look".into(), "see %".into());
        let odd = on.here.join("a\u{3}b\r");
        std::fs::write(&odd, "").unwrap();
        let got = reader(on, Some("sp-ctl"), "got");
        on.app.state.active_project_mut().left.picks.insert(&odd);
        chord(on, 's');
        assert!(on.said().contains("a\\u{3}b\\r holds"), "{}", on.said());
        assert!(on.app.send_prompt("look").is_empty(), "{}", on.said());
        assert_eq!(line(on, &got), "");
        close(on);
    });
}

/// Go round the loop until the active tab's program has read `of` lines into `got`.
fn lines_read(on: &mut Column, got: &std::path::Path, of: usize) -> Vec<String> {
    let mut lines = Vec::new();
    eventually("the lines to be read", || {
        super::stall::turn(&mut on.app);
        let text = std::fs::read_to_string(got).unwrap_or_default();
        lines = text.split_terminator('\n').map(String::from).collect();
        text.ends_with('\n') && lines.len() >= of
    });
    lines
}

/// A path for a tab that has yet to start, or whose link has dropped, waits for it, and is
/// the one the tab's host has.
#[test]
fn a_path_waits_for_a_tab_that_starts_or_comes_back() {
    with_column("sp-wait", |on| {
        on.far();
        on.on("a.rs");
        let there = on.srv.join("a.rs").display().to_string();
        let got = on.scene.dir.path().join("got");
        let reads = format!("cat >> {}", shell_quote(&got.to_string_lossy()));
        on.app.dispatch_command(&format!("tab @sp-wait {reads}"));
        assert!(!tabs(&mut on.app).active().jarred(), "it has started");
        on.app.set_pane_focus(false);
        chord(on, 's');
        assert!(
            on.said().starts_with("held for the tab's program"),
            "{}",
            on.said()
        );
        type_into(&mut on.app, b"\r");
        land(&mut on.app);
        let typed = format!("{there} ");
        assert_eq!(lines_read(on, &got, 1), [typed.as_str()]);

        on.scene.ssh.drop_link();
        eventually("the tab to lose its link", || {
            super::stall::turn(&mut on.app);
            !tabs(&mut on.app).active().jarred()
        });
        on.app.set_pane_focus(false);
        chord(on, 's');
        assert!(
            on.said().starts_with("held for the tab's program"),
            "{}",
            on.said()
        );
        type_into(&mut on.app, b"\r");
        assert_eq!(lines_read(on, &got, 2), [typed.as_str(), &typed]);
        close(on);
    });
}

/// Two names for one address are one host; a name that has moved to another since the tab
/// started isn't the tab's.
#[test]
fn a_tab_is_on_the_host_whose_address_it_was_reached_at() {
    let Some(other) = Scene::new("sp-other") else {
        return;
    };
    with_column("sp-name", |on| {
        let hosts = crate::remote::ssh::hosts();
        let _masters = std::mem::DropGuard::new((), |()| {
            hosts.end("sp-other");
            hosts.end("sp-twin");
        });
        let twin = on.scene.way(None, &[]);
        let elsewhere = by_another_alias(&other, "spyc-test-other");
        let named = &mut on.app.state.active_project_mut().config.remote.hosts;
        named.insert("sp-twin".into(), twin.alias.clone());
        named.insert("sp-other".into(), elsewhere.alias.clone());
        hosts.note_way("sp-twin", twin);
        hosts.note_way("sp-other", elsewhere);

        on.far();
        on.on("a.rs");
        let there = on.srv.join("a.rs").display().to_string();
        let got = reader(on, Some("sp-twin"), "twin");
        assert_eq!(sent(on, &got), format!("{there} "), "one address");
        close(on);
        let got = reader(on, Some("sp-other"), "other");
        assert_eq!(sent(on, &got), format!("sp-name:{there} "), "another");
        close(on);

        let got = reader(on, Some("sp-name"), "moved");
        assert_eq!(sent(on, &got), format!("{there} "));
        moves_to_nowhere(on.scene, &mut on.app);
        assert_eq!(sent(on, &got), format!("sp-name:{there} "), "it moved");
        close(on);
    });
}

/// A shell takes each name as one word, whatever it holds, and one that could act on the
/// terminal or read as another isn't typed at all.
#[test]
fn no_far_name_runs_a_command_or_is_split() {
    let names = [
        "$(touch ran)",
        "\u{60}touch ran\u{60}",
        "it's",
        "a\"b;touch ran",
        "a b",
        "-n",
        "~",
        "~x",
        "a:b",
        "*",
        "!!",
        "#c",
        "a\\",
        "&touch ran",
    ];
    let odd = [
        "a\nb",
        "a\rtouch ran\r",
        "a\u{3}touch ran",
        "a\u{1b}[2J",
        "a\u{202e}b",
        "a\u{200b}b",
    ];
    with_column("sp-odd", |on| {
        let dir = on.srv.join("odd");
        std::fs::create_dir(&dir).unwrap();
        for name in names.iter().chain(&odd) {
            std::fs::write(dir.join(name), "").unwrap();
        }
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::ffi::OsStrExt as _;
            let bytes = std::ffi::OsStr::from_bytes(b"caf\xe9");
            std::fs::write(dir.join(bytes), "").unwrap();
        }
        let prompts = &mut on.app.state.active_project_mut().config.prompts;
        prompts.insert("look".into(), "see %".into());
        for host in [None, Some("sp-odd")] {
            let front = if host.is_some() { "" } else { "sp-odd:" };
            let here = on.here.clone();
            if let Some(host) = host {
                on.app.dispatch_command(&format!("tab @{host} sh"));
                land(&mut on.app);
            } else {
                assert!(on.app.open_landed_tab_in("sh", &here));
            }
            on.app.set_pane_focus(false);
            on.go(&format!(":cd sp-odd:{}\n", dir.display()));
            let (mut typed, mut refused) = (0, 0);
            for at in 0..on.app.state.cur().rows.len() {
                on.app.state.cur_mut().cursor.index = at;
                let path = on.app.state.cur().rows[at].path.clone();
                let name = path.file_name().unwrap().to_str().unwrap_or("\n");
                if !names.contains(&name) {
                    refused += 1;
                    assert!(on.app.send_selection_to_pane().is_empty(), "{path:?}");
                    let said = on.said();
                    assert!(said.starts_with("not typed: sp-odd:/"), "{said}");
                    assert!(on.app.send_prompt("look").is_empty(), "{path:?}");
                    let said = on.said();
                    assert!(
                        said.contains("sp-odd:/") && !said.contains("/dev/null"),
                        "{said}"
                    );
                    continue;
                }
                typed += 1;
                let got = on.scene.dir.path().join(format!("w{at}{}", host.is_some()));
                type_into(&mut on.app, b"printf '<%s>\\n' ");
                chord(on, 's');
                type_into(&mut on.app, format!("> {}\r", got.display()).as_bytes());
                let mut text = String::new();
                eventually("the shell to say what it was given", || {
                    on.app.drain_pane_output();
                    text = std::fs::read_to_string(&got).unwrap_or_default();
                    text.ends_with('\n')
                });
                assert_eq!(text, format!("<{front}{}>\n", dir.join(name).display()));
            }
            assert_eq!(typed, names.len());
            assert!(refused >= odd.len(), "{refused}");
            close(on);
            let home = on.scene.ssh.remote_dir();
            assert!(!here.join("ran").exists() && !home.join("ran").exists());
        }
    });
}

/// `:prompt` and a key bound to one fill in the same paths as `^a s`.
#[test]
fn a_prompt_names_far_paths_as_the_tab_has_them() {
    with_column("sp-prompt", |on| {
        let prompts = &mut on.app.state.active_project_mut().config.prompts;
        prompts.insert("look".into(), "see % in %d and %d/n.md".into());
        for host in [None, Some("sp-prompt")] {
            let got = reader(on, host, &format!("got-{}", host.is_some()));
            on.far();
            on.on("sub/");
            let srv = on.srv.display();
            let front = if host.is_some() { "" } else { "sp-prompt:" };
            let typed = format!("see {front}{srv}/sub/ in {front}{srv}/ and {front}{srv}/n.md");
            on.keys(":prompt look\n");
            assert_eq!(line(on, &got), typed, "{}", on.said());
            on.app.set_pane_focus(false);
            let effects = on.app.apply_user(&BoundAction::Prompt("look".into()));
            on.run(effects.unwrap());
            assert_eq!(line(on, &got), typed, "{}", on.said());
            on.app.set_pane_focus(false);
            on.go(":prompt\n");
            assert_eq!(on.said(), "prompts: look");
            close(on);
        }
    });
}

#[test]
fn the_menu_offers_the_path_and_the_contents_are_refused_in_their_own_words() {
    with_column("sp-menu", |on| {
        reader(on, None, "got");
        on.far();
        on.on("a.rs");
        on.keys(".");
        let menu = on.app.view.chord_hint.as_ref().expect("its menu");
        let menu = format!("{:?}", menu.entries);
        assert!(menu.contains("PaneSendSelection"), "{menu}");
        assert!(!menu.contains("PanePipeContent"), "{menu}");
        on.keys("\u{1b}");
        chord(on, 'P');
        assert_eq!(
            on.said(),
            "can't send a file's contents from sp-menu to a pane: ^a s types its path"
        );
        close(on);
    });
}
