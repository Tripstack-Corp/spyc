//! A path typed in a column that is on a host is that host's (#2182): `~`, a
//! whole one and one from the folder in view. A leading colon names this
//! machine. The host here is this machine, so where a path led is told by the
//! column's title, and the two homes are two folders.

use crossterm::event::KeyCode;

use super::column::{Column, with_column};
use super::marks::{disconnect, two_columns};
use super::*;
use crate::app::state::Side;
use crate::keymap::BoundAction;

/// Give this machine a home of its own, `own/x` in it.
pub(super) fn own_home(on: &Column) -> PathBuf {
    let home = on.scene.dir.path().join("own-home");
    std::fs::create_dir_all(home.join("own/x")).unwrap();
    let home = home.canonicalize().unwrap();
    crate::envset::set("HOME", home.to_str().unwrap());
    home
}

fn is_there(on: &Column, path: &str, typed: &str) {
    let named = on.named(path);
    let named = named.trim_end_matches('/');
    assert_eq!(on.title(), named, "{typed:?}: {}", on.said());
}

fn is_here(on: &Column, dir: &Path, typed: &str) {
    let at = &on.app.state.cur().listing.dir;
    assert_eq!(at, dir, "{typed:?}: {}", on.said());
}

/// The line after `line` typed at `prompt`, `:` or `J`, and a `Tab`. The prompt
/// is left.
pub(super) fn tabbed(on: &mut Column, prompt: &str, line: &str) -> String {
    on.app.state.flash = None;
    on.keys(prompt);
    on.keys(line);
    on.press(KeyCode::Tab);
    let Mode::Prompting(asked) = &on.app.state.mode else {
        panic!("Tab closed the prompt");
    };
    let line = asked.buffer.clone();
    on.app.clear_tab_preview();
    on.app.state.mode = Mode::Normal;
    line
}

/// `cd` and `J` with the same path.
fn both(path: &str) -> [String; 2] {
    [format!(":cd {path}\n"), format!("J{path}\n")]
}

#[test]
fn home_is_the_hosts() {
    with_column("fh-home", |on| {
        own_home(on);
        for typed in ["~", ":cd\n", ":cd ~\n", ":cd ~/\n", "J~\n"] {
            on.far();
            on.go(typed);
            is_there(on, "", typed);
        }
        on.far();
        on.app.state.flash = None;
        on.press(KeyCode::Home);
        let then = on.app.land_open_folders();
        on.run(then);
        is_there(on, "", "Home");
    });
}

#[test]
fn a_typed_path_is_the_hosts() {
    with_column("fh-typed", |on| {
        own_home(on);
        let sub = on.srv.join("sub").display().to_string();
        for (path, to) in [
            ("~/srv/sub", "srv/sub"),
            (sub.as_str(), "srv/sub"),
            ("sub", "srv/sub"),
            ("./sub", "srv/sub"),
            ("../srv/sub", "srv/sub"),
            ("..", ""),
        ] {
            for typed in both(path) {
                on.far();
                on.go(&typed);
                is_there(on, to, &typed);
            }
        }
        // `J` to a file is its folder with the cursor on it, as here.
        for file in ["~/srv/b.txt", "b.txt"] {
            on.far();
            on.go(&format!("J{file}\n"));
            is_there(on, "srv", file);
            assert_eq!(on.under(), "b.txt");
        }
        on.far();
        on.go(":cd ~/gone\n");
        assert!(on.said().contains("/gone isn't there"), "{}", on.said());
        is_there(on, "srv", "gone");
        on.go(":cd nowhere:/srv\n");
        assert!(on.said().contains(":remote add nowhere"), "{}", on.said());
        is_there(on, "srv", "another host");
    });
}

/// A colon in front names this machine, from a column that is on a host and
/// from one that is here.
#[test]
fn a_leading_colon_is_this_machine() {
    with_column("fh-colon", |on| {
        let home = own_home(on);
        let own = home.join("own");
        for far in [true, false] {
            for (path, to) in [
                (":".to_string(), &home),
                (":~".to_string(), &home),
                (":~/own".to_string(), &own),
                (":$HOME/own".to_string(), &own),
                (format!(":{}", own.display()), &own),
            ] {
                for typed in both(&path) {
                    if far {
                        on.far();
                    } else {
                        let back = on.here.clone();
                        on.app.state.chdir(&back).unwrap();
                    }
                    on.go(&typed);
                    is_here(on, to, &typed);
                }
            }
        }
        // With no `/`, from the last folder here.
        std::fs::create_dir(on.here.join("near")).unwrap();
        for typed in both(":near") {
            let back = on.here.clone();
            on.app.state.chdir(&back).unwrap();
            on.far();
            on.go(&typed);
            is_here(on, &back.join("near"), &typed);
        }
    });
}

/// A folder whose name begins with a colon opens by that name where the column
/// is here, as before, and by `./` in front on either machine.
#[test]
fn a_name_that_begins_with_a_colon_has_a_way_to_be_named() {
    with_column("fh-named", |on| {
        for dir in [&on.here, &on.srv] {
            std::fs::create_dir(dir.join(":x")).unwrap();
        }
        let here = on.here.clone();
        for typed in both(":x").into_iter().chain(both("./:x")) {
            on.app.state.chdir(&here).unwrap();
            on.go(&typed);
            is_here(on, &here.join(":x"), &typed);
        }
        for typed in both("./:x") {
            on.far();
            on.go(&typed);
            is_there(on, "srv/:x", &typed);
        }
        on.far();
        assert_eq!(tabbed(on, "J", "./:"), "./:x/");
    });
}

/// `$VAR` is this machine's and `~user` can't be told, so neither is asked for.
/// A name in the list that looks like one is a name.
#[test]
fn a_variable_and_another_users_home_are_refused() {
    with_column("fh-refused", |on| {
        own_home(on);
        for (path, names) in [
            ("$HOME", "$HOME"),
            ("$HOME/own", "$HOME"),
            ("${HOME}/own", "${HOME}"),
            ("/srv/$HOME/x", "$HOME"),
            ("~/$HOME", "$HOME"),
            ("~root", "~root"),
            ("~root/x", "~root"),
        ] {
            for typed in both(path) {
                on.far();
                on.go(&typed);
                let said = on.said();
                assert!(
                    said.contains(names) && said.contains("in full"),
                    "{typed:?}: {said}"
                );
                is_there(on, "srv", &typed);
            }
        }
        for name in ["$HOME", "~root", "Outer$Inner"] {
            std::fs::create_dir_all(on.srv.join(name).join("in")).unwrap();
        }
        for name in ["$HOME", "~root", "Outer$Inner", "~root/in", "./$HOME/in"] {
            for typed in both(name) {
                on.far();
                on.go(&typed);
                let shown = name.trim_start_matches("./");
                is_there(on, &format!("srv/{shown}"), &typed);
            }
        }
    });
}

/// The same after a host's name, and it connects nothing.
#[test]
fn a_variable_after_a_hosts_name_is_refused_too() {
    with_column("fh-var", |on| {
        own_home(on);
        for path in ["$HOME/x", "~root/x"] {
            for typed in both(&format!("fh-var:{path}")) {
                on.go(&typed);
                assert!(on.said().contains("in full"), "{typed:?}: {}", on.said());
                is_here(on, &on.here, &typed);
            }
        }
        let hosts = crate::remote::ssh::hosts();
        assert!(hosts.connected("fh-var").is_none(), "it was connected");
    });
}

/// `Tab` offers the names the list has, and never this machine's for a path
/// there. It asks the host nothing.
#[test]
fn tab_offers_only_what_the_list_has() {
    with_column("fh-tab", |on| {
        let home = own_home(on);
        std::fs::create_dir(home.join("srv-here")).unwrap();
        std::fs::write(on.here.join("subway"), "").unwrap();
        std::fs::create_dir(on.srv.join("$data")).unwrap();
        std::fs::create_dir(on.srv.join("~bob")).unwrap();
        on.far();
        crate::remote::ssh::hosts().end(on.scene.name);
        for (prompt, before) in [("J", ""), (":", "cd ")] {
            let at = |on: &mut Column, word: &str| {
                let line = tabbed(on, prompt, &format!("{before}{word}"));
                line.strip_prefix(before).unwrap().to_string()
            };
            assert_eq!(at(on, "su"), "sub/");
            assert_eq!(at(on, "a"), "a.rs");
            assert_eq!(at(on, "$"), "$data/");
            assert_eq!(at(on, "~b"), "./~bob/");
            assert_eq!(at(on, "~"), "~");
            assert!(on.said().contains("~/"), "home and a name: {}", on.said());
            assert_eq!(at(on, "near"), "near", "this machine's name");
            assert_eq!(at(on, ".."), "../");
            let whole = on.here.join("ne").display().to_string();
            for word in ["~/ow", "~/srv", "sub/in", "../s", &whole] {
                on.app.state.flash = None;
                assert_eq!(at(on, word), word);
                assert!(
                    on.said().contains("only knows the names in this folder"),
                    "{word}: {}",
                    on.said()
                );
            }
            // With the colon it is this machine's disk.
            assert_eq!(at(on, ":~/ow"), ":~/own/");
            assert_eq!(at(on, ":sub"), ":subway");
            assert_eq!(at(on, ":~"), ":~/");
        }
        assert_eq!(on.rows().len(), 6, "the list is filtered: {:?}", on.rows());
        assert!(!on.app.state.a_folder_is_opening());
        assert!(crate::remote::ssh::hosts().connected("fh-tab").is_none());

        // In a column that is here the colon completes too.
        let back = on.here.clone();
        on.app.state.chdir(&back).unwrap();
        assert_eq!(tabbed(on, ":", "cd :~/ow"), "cd :~/own/");
        assert_eq!(tabbed(on, "J", ":~/ow"), ":~/own/");
    });
}

/// What `J` offers of a tab here has the colon in a column that is there, and
/// `Enter` with nothing typed goes to it. In a column here it is as it was.
#[test]
fn an_offered_path_says_which_machine_it_is_on() {
    with_column("fh-offer", |on| {
        let offered = |on: &mut Column| {
            on.app.state.flash = None;
            on.keys("J");
            let cwd = on.here.clone();
            on.app.spawn_jump_default(vec!["near.txt".into()], cwd);
            eventually("J's offer", || on.app.apply_jump_defaults());
            let Mode::Prompting(prompt) = &on.app.state.mode else {
                panic!("the prompt closed");
            };
            prompt.suggestion.clone().unwrap()
        };
        let near = on.here.join("near.txt").display().to_string();
        assert_eq!(offered(on), near);
        on.app.state.mode = Mode::Normal;
        on.far();
        let offer = offered(on);
        assert_eq!(offer, format!(":{near}"));
        for width in [80, 160] {
            let buf = super::super::projects_attention::draw(&mut on.app, width);
            let cells = (0..buf.area.height).flat_map(|y| (0..width).map(move |x| (x, y)));
            let all: String = cells.map(|at| buf[at].symbol()).collect();
            assert!(all.contains("jump to: :/"), "{all}");
        }
        on.go("\n");
        is_here(on, &on.here, &offer);
        assert_eq!(on.under(), "near.txt");
    });
}

/// With no link the words are those of any other move there, and the column
/// stays. This machine is still a colon away.
#[test]
fn a_disconnected_host_says_so() {
    with_column("fh-gone", |on| {
        let home = own_home(on);
        on.far();
        disconnect(on);
        for typed in ["~", ":cd\n", ":cd ~/srv\n", ":cd /\n", "J~\n"] {
            on.go(typed);
            let said = on.said();
            assert!(
                said.contains("fh-gone is disconnected; :remote connect fh-gone"),
                "{typed:?}: {said}"
            );
            is_there(on, "srv", typed);
        }
        on.go(":cd :~\n");
        is_here(on, &home, ":cd :~");
    });
}

/// `Esc` gives the home there up, and what is typed ahead is for its rows.
#[test]
fn the_home_there_waits_as_any_folder_does() {
    with_column("fh-slow", |on| {
        own_home(on);
        on.far();
        let held = on.scene.ssh.hold_far("id", "");
        on.keys("~");
        held.wait_began(|| on.scene.ssh.said());
        is_there(on, "srv", "it left before the host answered");
        on.keys("\u{1b}");
        assert_eq!(on.said(), "cancelled opening fh-slow:~");
        held.go();
        held.remove();
        on.app.land_open_folders();
        is_there(on, "srv", "cancelled");
        on.go("~/srv\n");
        is_there(on, "", "~");
        assert_eq!(on.under(), "srv/", "the search was for the new rows");
    });
}

/// Each column's paths are of the machine that column is on.
#[test]
fn two_columns_have_a_home_each() {
    with_column("fh-two", |on| {
        let home = own_home(on);
        two_columns(on);
        on.far();
        on.app.vsplit_focus(Side::Left);
        for typed in ["~", ":cd ~\n", "J~\n", ":cd\n"] {
            on.go(typed);
            is_here(on, &home, typed);
        }
        on.app.vsplit_focus(Side::Right);
        is_there(on, "srv", "the other column");
        on.go("~");
        is_there(on, "", "~");
        assert_eq!(on.app.state.col(Side::Left).listing.dir, home);
    });
}

/// A path from an agent, a script or a `jump` binding is this machine's. A
/// binding of the `:cd` line and of the key is what they are when typed.
#[test]
fn what_isnt_typed_is_this_machines() {
    use crate::mcp_cmd::McpResponse;
    with_column("fh-others", |on| {
        let home = own_home(on);
        let landed = |on: &mut Column, effects: Vec<Effect>| {
            on.run(effects);
            let then = on.app.land_open_folders();
            on.run(then);
        };
        on.far();
        on.app.navigate("~", "lua: couldn't go there");
        landed(on, Vec::new());
        is_here(on, &home, "a script's navigate");

        on.far();
        on.app.runtime.lua_events.applying_requests = true;
        let effects = on.app.dispatch_command("cd ~/own");
        landed(on, effects);
        on.app.runtime.lua_events.applying_requests = false;
        is_here(on, &home.join("own"), "a script's :cd");

        on.far();
        let (reply, answer) = std::sync::mpsc::channel();
        on.app.navigate_for("~", reply);
        landed(on, Vec::new());
        assert!(matches!(answer.try_recv(), Ok(McpResponse::Ok { .. })));
        is_here(on, &home, "an agent's navigate_to");

        on.far();
        let effects = on.app.apply_user(&BoundAction::Jump("~/own".into()));
        landed(on, effects.unwrap());
        is_here(on, &home.join("own"), "map x jump");

        on.far();
        let effects = on.app.apply_user(&BoundAction::Command("cd ~".into()));
        landed(on, effects.unwrap());
        is_there(on, "", "map x command cd");
    });
}

/// `:project` and `Space n` make projects of this machine's folders only.
#[test]
fn a_projects_folder_is_this_machines() {
    with_column("fh-project", |on| {
        let home = own_home(on);
        on.far();
        on.go(":project ~/own\n");
        let project = on.app.state.active_project();
        assert_eq!(project.home.as_deref(), Some(home.join("own").as_path()));
        on.go(":project sub\n");
        assert!(on.said().contains("fh-project:"), "{}", on.said());
        is_there(on, "srv", ":project");
    });
}

/// A line of `J`'s history is as if typed again.
#[test]
fn the_jump_history_is_read_as_typed() {
    with_column("fh-history", |on| {
        let home = own_home(on);
        on.go("J~\n");
        is_here(on, &home, "J~");
        on.far();
        on.go("J?\n");
        is_there(on, "", "J? Enter");
    });
}

/// `^s r`.
fn reopen(on: &mut Column) {
    on.app.state.flash = None;
    let effects = on.app.apply(&Action::VsplitReopen).unwrap();
    on.run(effects);
    let then = on.app.land_open_folders();
    on.run(then);
}

fn has_b(on: &Column) -> bool {
    on.app.state.has_col(Side::Right)
}

/// The second list on the host, unlike a fresh one: hidden files shown, sorted
/// another way, filtered and the cursor down.
fn b_there(on: &mut Column) {
    std::fs::write(on.srv.join(".hidden.txt"), "hidden").unwrap();
    two_columns(on);
    on.far();
    on.keys("aS");
    on.keys(":sort reverse\n=*.txt\n");
    on.on("b.txt");
    assert_eq!(on.rows().len(), 2, "premise: {:?}", on.rows());
}

/// All that a user could tell the second list by, and what a save keeps of it.
fn look(on: &mut Column) -> String {
    let project = on.app.closed_snapshot(on.app.state.active).project;
    let split = project.vsplit.expect("two columns are saved");
    let col = on.app.state.get_col(Side::Right).expect("b is open");
    format!(
        "{:?} {:?} {:?} {:?} {:?} {:?} {:?}",
        (on.title(), on.under(), on.rows()),
        (&col.temp_filter, &col.masks, col.sort_order),
        on.app.focused_side(),
        col.local_dir(),
        col.sort_reversed,
        split.right_cwd,
        split.right_column,
    )
}

#[test]
fn a_closed_list_on_a_host_opens_there_again() {
    with_column("fh-reopen", |on| {
        b_there(on);
        let was = look(on);
        assert!(
            !was.contains("/dev/null"),
            "a save keeps a far folder: {was}"
        );
        for _ in 0..2 {
            on.app.apply(&Action::CloseSecondCommander).unwrap();
            assert!(!has_b(on));
            reopen(on);
            assert!(has_b(on), "{}", on.said());
            assert_eq!(look(on), was);
        }
        assert_eq!(on.app.desired_process_cwd(), on.here);
    });
}

/// Not connected, `^s r` says what any move there does, connects nothing and
/// keeps the list for the next one.
#[test]
fn a_closed_list_on_a_lost_host_is_kept() {
    with_column("fh-lost", |on| {
        b_there(on);
        let was = look(on);
        on.app.apply(&Action::CloseSecondCommander).unwrap();
        disconnect(on);
        for _ in 0..2 {
            reopen(on);
            assert!(!has_b(on), "it opened: {}", on.title());
            let said = on.said();
            assert!(
                said.contains("fh-lost is disconnected; :remote connect fh-lost"),
                "{said}"
            );
            is_here(on, &on.here, "the first list");
        }
        let hosts = crate::remote::ssh::hosts();
        assert!(hosts.connected("fh-lost").is_none(), "^s r connected it");
        on.far();
        reopen(on);
        assert!(has_b(on), "{}", on.said());
        assert_eq!(look(on), was);
    });
}
