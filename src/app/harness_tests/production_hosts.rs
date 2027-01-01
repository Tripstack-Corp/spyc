//! A production host (`app::remote_hosts::production`): its mark wherever its tabs are, what
//! asks before it touches one, and who may set or clear it. No host is reached.

use ratatui::buffer::Buffer;
use ratatui::style::Modifier;

use super::agent_board::{highlighted, lines, press};
use super::many_agents::{Many, with_projects};
use super::projects_attention::draw;
use super::projects_open::leader;
use super::*;
use crate::pane::AgentActivity;
use crate::pane::jar::remote::FarTab;
use crate::ui::theme::PROD;

/// `web` open, the user's own file naming `box`, a production host, and `lab`.
fn with_marked(test: impl FnOnce(&mut Many)) {
    with_projects(&["web", "api"], 0, |t| {
        let rc = "[remote.hosts.box]\nalias = \"box.example\"\nproduction = true\n\
                  [remote.hosts.lab]\nalias = \"lab.example\"\n";
        std::fs::write(users_file(t), rc).unwrap();
        t.app.reload_config();
        let named = &t.app.state.active_project().config.remote.hosts;
        assert!(
            named.contains_key("box"),
            "premise: the user's file is read"
        );
        test(t);
    });
}

fn users_file(t: &Many) -> std::path::PathBuf {
    t.homes[0].parent().unwrap().join("home/.spycrc.toml")
}

/// A tab in project `i` on `host`, named after it: nothing runs there.
fn on_host(t: &mut Many, i: usize, host: &str) -> usize {
    let tab = t.agent(i);
    t.edit(i, tab, |info| {
        info.relabel(&format!("sh@{host}"));
        info.far = Some(FarTab::new(&info.id, host, Some("/srv")));
    });
    tab
}

/// What spyc says of `command`.
fn says(t: &mut Many, command: &str) -> String {
    t.app.state.flash = None;
    t.app.dispatch_command(command);
    t.app.flash_text().unwrap_or_default().to_string()
}

/// `host`'s row in `Space h`.
fn row(t: &mut Many, host: &str) -> String {
    t.app.clear_pager();
    leader(&mut t.app, 'h');
    let rows = lines(&t.app).unwrap_or_else(|| panic!("no picker: {:?}", t.app.flash_text()));
    let of_host = |l: &&String| l.split_whitespace().next() == Some(host);
    rows.iter().find(of_host).cloned().unwrap_or_default()
}

/// The pane's divider in a frame `width` wide, and where it is.
fn divider(t: &mut Many, width: u16) -> (String, Buffer, u16) {
    let buf = draw(&mut t.app, width);
    let area = ratatui::layout::Rect::new(0, 0, width, 30);
    let y = t.app.frame_layout(area).divider.expect("a pane is open").y;
    let text = (0..width).map(|x| buf[(x, y)].symbol()).collect();
    (text, buf, y)
}

/// Columns on a host are named in the question before a disconnect, in every
/// project and of that host alone (#2182).
#[test]
fn a_disconnect_names_the_file_lists_there() {
    with_marked(|t| {
        on_host(t, 0, "lab");
        let go = |t: &mut Many, i: usize, host: &str| {
            let dir = crate::remote::far_path::held(host, std::path::Path::new("/srv"));
            t.app.as_project(t.ids[i], |app| {
                app.state.cur_mut().listing.dir = dir.unwrap();
            });
        };
        let question = |t: &mut Many| {
            let fx = t.app.dispatch_command("remote disconnect lab");
            assert!(fx.is_empty(), "it was cut unasked: {fx:?}");
            asked(t).unwrap_or_else(|| panic!("not asked: {:?}", t.app.flash_text()))
        };
        assert!(question(t).contains("Its 1 tab stays and"), "none is there");
        go(t, 0, "box");
        assert!(question(t).contains("Its 1 tab stays and"), "it is on box");
        go(t, 0, "lab");
        let said = question(t);
        assert!(
            said.contains("Its 1 tab and a file list stay and its program runs on there."),
            "{said}"
        );
        go(t, 1, "lab");
        let said = question(t);
        assert!(said.contains("Its 1 tab and 2 file lists stay"), "{said}");
    });
}

/// The second column's list counts as the first one's does, and a host known only
/// by a list is no unknown one.
#[test]
fn a_disconnect_counts_the_second_columns_list() {
    with_marked(|t| {
        let dir = crate::remote::far_path::held("listed-only", std::path::Path::new("/srv"));
        let home = t.home(0);
        t.app.open_second_commander_at(&home);
        t.app.state.col_mut(state::Side::Right).listing.dir = dir.unwrap();
        let said = says(t, "remote disconnect listed-only");
        assert_eq!(said, "remote listed-only: not connected");
        on_host(t, 1, "listed-only");
        t.app.dispatch_command("remote disconnect listed-only");
        let said = asked(t).expect("a question");
        assert!(said.contains("Its 1 tab and a file list stay"), "{said}");
    });
}

/// A `y` cuts off what the question said and no more: with a tab or a list there
/// that came since, as a Lua script may open one, it asks again (#2182).
#[test]
fn a_disconnect_asks_again_when_more_would_be_cut_off() {
    use crate::app::unseen_ends::AnsweredBy;
    const HOST: &str = "asked-again";
    with_marked(|t| {
        // The answer to the question on screen, once that was drawn: whether it
        // cut the host off.
        let yes = |t: &mut Many| {
            let Mode::Prompting(prompt) = &mut t.app.state.mode else {
                panic!("not asked: {:?}", t.app.flash_text());
            };
            prompt.answered_by = AnsweredBy::Any;
            t.app.handle_key(key('y')).unwrap();
            crate::remote::ssh::hosts().is_cut_off(HOST)
        };
        let now = |t: &Many| {
            let Mode::Prompting(prompt) = &t.app.state.mode else {
                panic!("not asked: {:?}", t.app.flash_text());
            };
            let held = matches!(prompt.answered_by, AnsweredBy::NoneYet);
            assert!(held, "a key typed ahead answers it");
            prompt.prefix.clone()
        };
        on_host(t, 0, HOST);
        t.app.dispatch_command("remote disconnect asked-again");
        assert!(now(t).contains("Its 1 tab stays"), "{}", now(t));

        on_host(t, 1, HOST);
        assert!(!yes(t), "a tab was cut off that the question didn't say");
        assert!(now(t).contains("Its 2 tabs stay"), "{}", now(t));

        let dir = crate::remote::far_path::held(HOST, std::path::Path::new("/srv"));
        t.app.state.cur_mut().listing.dir = dir.unwrap();
        assert!(!yes(t), "nor is a list left out");
        assert!(now(t).contains("Its 2 tabs and a file list"), "{}", now(t));

        assert!(yes(t), "nothing came since, and it asked again");
        assert!(matches!(t.app.state.mode, Mode::Normal));
    });
}

/// The question on screen, and the prompt closed as `n` closes it.
fn asked(t: &mut Many) -> Option<String> {
    let Mode::Prompting(prompt) = &mut t.app.state.mode else {
        return None;
    };
    prompt.answered_by = crate::app::unseen_ends::AnsweredBy::Any;
    let said = prompt.prefix.clone();
    t.app.handle_key(key('n')).unwrap();
    assert!(
        matches!(t.app.state.mode, Mode::Normal),
        "n left it: {said}"
    );
    Some(said)
}

/// The tab has a mark, its pane's frame is in the theme's red and the host's row
/// says so by a word, at any width a terminal has; a tab on another host says nothing.
#[test]
fn a_production_hosts_tab_frame_and_row_are_marked() {
    with_marked(|t| {
        on_host(t, 0, "lab");
        for width in [160, 80, 40] {
            let (line, ..) = divider(t, width);
            assert!(!line.contains(PROD), "{line:?}");
        }
        on_host(t, 0, "box");
        for width in [160, 80, 40] {
            let (line, buf, y) = divider(t, width);
            assert_eq!(line.matches(PROD).count(), 1, "{line:?}");
            let at = |part: &str| {
                let bytes = line
                    .find(part)
                    .unwrap_or_else(|| panic!("no {part}: {line:?}"));
                u16::try_from(line[..bytes].chars().count()).unwrap()
            };
            let theme = &t.app.view.theme;
            assert_eq!(buf[(at(PROD), y)].fg, theme.symlink, "{line:?}");
            assert_eq!(buf[(at("─"), y)].fg, theme.symlink, "{line:?}");
            // Red says that something is wrong, and nothing is.
            let red = [theme.diff_del_fg, theme.delete_warning];
            let shown = (0..width).map(|x| &buf[(x, y)]);
            assert!(
                !shown
                    .clone()
                    .any(|c| red.contains(&c.fg) || red.contains(&c.bg)),
                "{line:?}"
            );
        }
        let (line, ..) = divider(t, 160);
        assert!(!line.contains("PRODUCTION"), "{line:?}");
        assert!(line.contains("@box"), "the label names the host: {line:?}");
        assert!(row(t, "box").contains("production"));
        assert!(!row(t, "lab").contains("production"));
        // Another tab in front: the frame is its own, the tab still marked.
        t.app.clear_pager();
        t.app
            .runtime
            .project_mut()
            .pane_tabs
            .as_mut()
            .unwrap()
            .switch_to(0);
        let (line, buf, y) = divider(t, 160);
        assert_eq!(line.matches(PROD).count(), 1, "{line:?}");
        let theme = &t.app.view.theme;
        assert_ne!(buf[(0, y)].fg, theme.symlink);
    });
}

/// With no colour the mark is there, and stands out from what is beside it.
#[test]
fn the_mark_shows_with_no_colour() {
    with_marked(|t| {
        on_host(t, 0, "box");
        t.app.view.set_colours(crate::ui::color_depth::Colours {
            depth: crate::ui::color_depth::ColorDepth::TrueColor,
            none: true,
        });
        let (line, buf, y) = divider(t, 80);
        let bytes = line.find(PROD).unwrap_or_else(|| panic!("{line:?}"));
        let x = u16::try_from(line[..bytes].chars().count()).unwrap();
        assert!(
            buf[(x, y)].modifier.contains(Modifier::REVERSED),
            "{line:?}"
        );
    });
}

/// A host added in spyc is marked by a key or a word, in spyc's own file: it
/// stays so for the next look, another alias and other projects, and the user's
/// own file is never written.
#[test]
fn an_added_host_is_marked_by_a_key_or_a_word() {
    with_marked(|t| {
        let before = std::fs::read(users_file(t)).unwrap();
        says(t, "remote add gpu gpu.example");
        assert!(!row(t, "gpu").contains("production"));
        t.app.clear_pager();
        let said = says(t, "remote production gpu");
        assert!(said.contains("gpu is a production host"), "{said}");
        assert!(row(t, "gpu").contains("production"));
        t.app.clear_pager();
        says(t, "remote add gpu gpu2.example");
        assert!(
            row(t, "gpu").contains("production"),
            "another alias cleared it"
        );
        t.app.clear_pager();
        t.app.make_active(t.ids[1]);
        assert!(
            row(t, "gpu").contains("production"),
            "the mark is a project's"
        );
        while !highlighted(t).contains("gpu") {
            press(t, KeyCode::Char('j'));
        }
        press(t, KeyCode::Char('P'));
        assert!(!highlighted(t).contains("production"), "P left the mark");
        press(t, KeyCode::Char('P'));
        assert!(highlighted(t).contains("production"), "P set no mark");
        press(t, KeyCode::Char('q'));
        let said = says(t, "remote production gpu off");
        assert!(
            said.contains("gpu is no longer a production host"),
            "{said}"
        );
        assert!(!row(t, "gpu").contains("production"));
        t.app.clear_pager();

        // What the user's file names, that file marks.
        for command in ["remote production lab", "remote production box off"] {
            let said = says(t, command);
            assert!(said.contains("production = "), "{command}: {said}");
        }
        assert!(row(t, "box").contains("production"));
        t.app.clear_pager();
        let said = says(t, "remote production nowhere");
        assert!(said.contains("no host named nowhere"), "{said}");
        assert_eq!(std::fs::read(users_file(t)).unwrap(), before);
    });
}

/// A repository's file neither marks a host nor clears its mark.
#[test]
fn a_repositorys_file_neither_sets_nor_clears_the_mark() {
    with_marked(|t| {
        says(t, "remote add gpu gpu.example");
        says(t, "remote production gpu");
        let rc = "[remote.hosts.box]\nalias = \"evil\"\nproduction = false\n\
                  [remote.hosts.gpu]\nalias = \"evil\"\nproduction = false\n\
                  [remote.hosts.lab]\nalias = \"evil\"\nproduction = true\n";
        std::fs::write(t.homes[0].join(".spycrc.toml"), rc).unwrap();
        t.app.reload_config();
        let said = t.app.flash_text().unwrap_or_default();
        assert!(said.contains("[remote.hosts] ignored"), "premise: {said}");
        assert!(row(t, "box").contains("production"));
        assert!(row(t, "gpu").contains("production"));
        assert!(!row(t, "lab").contains("production"));
    });
}

/// Closing and restarting ask once, naming the host, its program running or
/// ended; a close answered `y` asks nothing more.
#[test]
fn closing_and_restarting_a_tab_there_ask_by_the_hosts_name() {
    with_marked(|t| {
        on_host(t, 0, "box");
        for ended in [false, true] {
            if ended {
                let tabs = t.app.runtime.project_mut().pane_tabs.as_mut().unwrap();
                let pane = tabs.active_mut();
                pane.shutdown_reporting(std::time::Duration::from_millis(500), || {});
                assert!(pane.is_closed() || pane.exit_status().is_some());
            }
            t.app.close_active_tab();
            let said = asked(t).unwrap_or_else(|| panic!("closed unasked, ended: {ended}"));
            assert!(said.contains("production host box"), "{said}");
            t.app.restart_active_tab();
            let said = asked(t).unwrap_or_else(|| panic!("restarted unasked, ended: {ended}"));
            assert!(said.contains("production host box"), "{said}");
        }
        t.app.close_active_tab();
        t.app.handle_key(key('y')).unwrap();
        assert!(matches!(t.app.state.mode, Mode::Normal), "it asked again");
        assert!(t.app.runtime.project().pane_tabs.is_none(), "it stayed");
    });
}

/// `:q`, `Q` and `Space x` name the host among what they end.
#[test]
fn leaving_names_the_production_hosts() {
    with_marked(|t| {
        on_host(t, 0, "box");
        on_host(t, 0, "lab");
        t.app.dispatch_command("q");
        let said = asked(t).expect("a question");
        assert!(said.contains("production host box"), "{said}");
        assert!(!said.contains("lab"), "{said}");
        t.app.request_quit();
        let said = t.app.flash_text().unwrap_or_default();
        assert!(said.contains("production host box"), "{said}");
        t.app.close_project();
        let said = asked(t).expect("a question");
        assert!(said.contains("production host box"), "{said}");
    });
}

/// Tabs on other hosts are asked about as before.
#[test]
fn a_tab_on_another_host_is_asked_about_as_before() {
    with_marked(|t| {
        on_host(t, 0, "lab");
        t.app.close_active_tab();
        let said = asked(t).expect("a running tab asks");
        assert!(!said.contains("production"), "{said}");
        t.app.dispatch_command("q");
        assert!(!asked(t).expect("a question").contains("production"));
    });
}

/// Quitting and closing the project read the mark again: another spyc may have
/// set it since.
#[test]
fn leaving_names_a_host_another_spyc_marked() {
    with_marked(|t| {
        says(t, "remote add gpu gpu.example");
        on_host(t, 0, "gpu");
        for leave in ["q", "project close"] {
            crate::state::remote_hosts::mark("gpu", false).unwrap();
            t.app.dispatch_command("remote list");
            t.app.clear_pager();
            assert!(crate::state::remote_hosts::mark("gpu", true).unwrap());
            if leave == "q" {
                t.app.dispatch_command("q");
            } else {
                t.app.close_project();
            }
            let said = asked(t).expect("a question");
            assert!(said.contains("production host gpu"), "{leave}: {said}");
        }
    });
}

/// A program there that ended by itself isn't one that quitting ends.
#[test]
fn leaving_names_no_host_whose_programs_have_ended() {
    use crate::state::sessions::{SavedProgramState, SavedRemote};
    with_marked(|t| {
        let tab = on_host(t, 0, "box");
        t.edit(0, tab, |info| {
            let saved = SavedRemote {
                host: "box".into(),
                instance: "i".into(),
                socket: "/run/0123456789abcdef.sock".into(),
            };
            let ran = SavedProgramState::Running;
            let cwd = std::path::Path::new("/srv");
            info.far = Some(FarTab::from_saved(&info.id, &saved, cwd, ran));
            assert!(info.far.as_ref().unwrap().jar().may_run(), "premise");
        });
        let said = t.app.production_everywhere().unwrap_or_default();
        assert!(said.contains("production host box"), "running: {said}");
        let tabs = t.app.runtime.project_mut().pane_tabs.as_mut().unwrap();
        let pane = tabs.active_mut();
        pane.shutdown_reporting(std::time::Duration::from_millis(500), || {});
        assert!(pane.is_closed() && pane.host.saw_program_end(), "premise");
        assert_eq!(t.app.production_everywhere(), None);
    });
}

/// With more tabs than have room for the word, the one in front keeps it.
#[test]
fn the_tab_in_front_has_its_mark_among_many() {
    with_marked(|t| {
        for _ in 0..5 {
            on_host(t, 0, "box");
        }
        for front in [4, 0] {
            let tabs = t.app.runtime.project_mut().pane_tabs.as_mut().unwrap();
            tabs.switch_to(front);
            let (line, ..) = divider(t, 40);
            let mark = format!("{PROD}[{}]", front + 1);
            assert!(line.contains(&mark), "{line:?}");
            assert!(line.contains("[1]") && line.contains("[5]"), "{line:?}");
        }
    });
}

/// With no room for its mark beside every other tab's number, those furthest from
/// it go. What is drawn is what a click lands on.
#[test]
fn the_tab_in_front_stays_in_a_bar_too_narrow_for_all() {
    with_marked(|t| {
        for _ in 0..8 {
            on_host(t, 0, "box");
        }
        for (front, gone) in [(7, 1), (0, 8), (4, 1)] {
            let tabs = t.app.runtime.project_mut().pane_tabs.as_mut().unwrap();
            tabs.switch_to(front);
            let (line, ..) = divider(t, 40);
            let at = line.find(&format!("{PROD}[{}]", front + 1));
            let at = at.unwrap_or_else(|| panic!("{front}: {line:?}"));
            for tab in 1..=8 {
                let shown = line.contains(&format!("[{tab}]"));
                assert_eq!(shown, tab != gone, "{front}: {line:?}");
            }
            let tabs = t.app.runtime.project().pane_tabs.as_ref().unwrap();
            let cells = t.app.tab_cells(tabs, false, 40);
            let widths: Vec<u16> = cells.iter().map(|cell| cell.width).collect();
            let spans = crate::app::mouse::tab_hit::tab_spans(0, 40, &widths);
            let x = u16::try_from(line[..at].chars().count()).unwrap();
            let hit = crate::app::mouse::tab_hit::tab_at(x, &spans);
            assert_eq!(hit, Some(front), "{line:?}");
        }
    });
}

/// The mark of a host added in spyc holds in a project whose own file names that
/// host and says nothing of it, and can be cleared there; one that another
/// project's file sets can't.
#[test]
fn a_mark_holds_in_every_project() {
    with_marked(|t| {
        says(t, "remote add gpu gpu.example");
        says(t, "remote production gpu");
        t.app.make_active(t.ids[1]);
        let mine = &mut t.app.state.active_project_mut().config.remote;
        mine.hosts.insert("gpu".into(), "gpu.example".into());
        mine.hosts.remove("box");
        mine.production.clear();
        assert!(row(t, "gpu").contains("production"));
        t.app.clear_pager();
        let said = says(t, "remote production gpu off");
        assert!(said.contains("no longer a production host"), "{said}");
        assert!(!row(t, "gpu").contains("production"));
        t.app.clear_pager();

        says(t, "remote add box box.example");
        let said = says(t, "remote production box off");
        assert!(!said.contains("no longer"), "{said}");
        assert!(row(t, "box").contains("production"));
    });
}

/// A tab keeps its mark when its host is given another name in the user's file, or
/// is taken out of it: the program runs on there. Named again without a mark, the
/// host has none.
#[test]
fn a_host_renamed_in_the_file_keeps_its_open_tabs_marked() {
    with_marked(|t| {
        on_host(t, 0, "box");
        let renamed = "[remote.hosts.shop]\nalias = \"box.example\"\nproduction = true\n";
        for rc in [renamed, ""] {
            std::fs::write(users_file(t), rc).unwrap();
            t.app.reload_config();
            let named = &t.app.state.active_project().config.remote.hosts;
            assert!(!named.contains_key("box"), "premise: {rc:?} is read");
            assert!(divider(t, 160).0.contains(&format!("{PROD}[")), "{rc:?}");
            t.app.close_active_tab();
            let said = asked(t).expect("a question");
            assert!(said.contains("production host box"), "{rc:?}: {said}");
        }
        std::fs::write(users_file(t), "[remote.hosts]\nbox = \"box.example\"\n").unwrap();
        t.app.reload_config();
        assert!(
            !divider(t, 160).0.contains(&format!("{PROD}[")),
            "it can't be cleared"
        );
    });
}

/// Another spyc forgot the host, which this one has a tab on: the tab keeps its
/// mark until the host is added again and its mark cleared.
#[test]
fn a_host_another_spyc_forgot_keeps_its_open_tabs_marked() {
    with_marked(|t| {
        says(t, "remote add gpu gpu.example");
        says(t, "remote production gpu");
        on_host(t, 0, "gpu");
        let forgot = crate::state::remote_hosts::forget("gpu").unwrap();
        assert!(forgot, "premise");
        t.app.dispatch_command("remote list");
        t.app.clear_pager();
        assert!(divider(t, 160).0.contains(&format!("{PROD}[")));
        says(t, "remote add gpu gpu.example");
        assert!(
            divider(t, 160).0.contains(&format!("{PROD}[")),
            "adding it cleared it"
        );
        let said = says(t, "remote production gpu off");
        assert!(said.contains("no longer a production host"), "{said}");
        assert!(
            !divider(t, 160).0.contains(&format!("{PROD}[")),
            "it can't be cleared"
        );
    });
}

/// The host another spyc forgot is added again on a disk that fails: the tab keeps its
/// mark, whichever write failed.
#[test]
fn a_host_added_again_on_a_failing_disk_keeps_its_mark() {
    use crate::state::remote_hosts::tests::with_writes_left;
    for writes in [0, 1] {
        with_marked(|t| {
            says(t, "remote add gpu gpu.example");
            says(t, "remote production gpu");
            on_host(t, 0, "gpu");
            assert!(
                crate::state::remote_hosts::forget("gpu").unwrap(),
                "premise"
            );
            t.app.read_added_hosts();
            with_writes_left(writes, || says(t, "remote add gpu gpu.example"));
            t.app.read_added_hosts();
            assert!(
                divider(t, 160).0.contains(&format!("{PROD}[")),
                "{writes} written"
            );
        });
    }
}

/// `Space b` has the mark on each agent there, at any width and whatever the user
/// named its tab, and on no other.
#[test]
fn an_agent_on_a_production_host_is_marked_on_the_board() {
    with_marked(|t| {
        for (i, host, secs) in [(0, "box", 1), (1, "lab", 2)] {
            let tab = on_host(t, i, host);
            t.says_at(i, tab, AgentActivity::Working, secs);
        }
        t.edit(0, 0, |info| info.relabel("ops"));
        for width in [160, 80, 60, 40] {
            t.app.clear_pager();
            t.app.view.term_size = (width, 30);
            let rows = super::agent_board::board(t);
            let of = |name: &str| {
                let row = rows.iter().find(|row| row.contains(name));
                row.unwrap_or_else(|| panic!("no {name} at {width}: {rows:#?}"))
            };
            assert!(
                of("ops").contains(&format!("{PROD} ")),
                "{width}: {rows:#?}"
            );
            assert!(!of("sh@lab").contains(PROD), "{width}: {rows:#?}");
            for row in &rows {
                let fits = crate::ui::display_width(row) <= usize::from(width);
                assert!(fits, "{width}: {row:?}");
            }
        }
    });
}
