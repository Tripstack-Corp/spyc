//! `Tab` on `:remote add <host>` offers the names in the user's ssh
//! configuration (`app::ssh_names`). The home is the test's.

use std::path::Path;

use super::many_agents::{Many, with_projects};
use super::projects_open::leader;
use super::*;

fn with_ssh(files: &[(&str, &str)], test: impl FnOnce(&mut Many, &Path)) {
    with_projects(&["web"], 0, |t| {
        let ssh = t.homes[0].parent().unwrap().join("home/.ssh");
        for (name, text) in files {
            let path = ssh.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        test(t, &ssh);
    });
}

/// `typed` after `a`'s own `:remote add `, then `Tab` once the names are in:
/// the line.
fn completed(t: &mut Many, typed: &str) -> String {
    t.app.clear_pager();
    t.app.state.mode = Mode::Normal;
    leader(&mut t.app, 'h');
    let mut fx = t.app.handle_key(key('a')).unwrap();
    for c in typed.chars() {
        fx.extend(t.app.handle_key(key(c)).unwrap());
    }
    super::jar_orphans::run(&mut t.app, fx);
    let ended = std::time::Instant::now() + std::time::Duration::from_secs(1);
    loop {
        t.app.apply_remote_ends();
        let tab = KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE);
        let fx = t.app.handle_key(tab).unwrap();
        super::jar_orphans::run(&mut t.app, fx);
        let Mode::Prompting(prompt) = &t.app.state.mode else {
            panic!("Tab closed the prompt");
        };
        let line = prompt.buffer.clone();
        if line != format!("remote add {typed}") || std::time::Instant::now() > ended {
            return line;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// The names of the file and of what it includes, patterns left out.
#[test]
fn the_hosts_of_the_users_configuration_complete_the_alias() {
    let config = "Include conf.d/*.conf\nHost buildbox gpu-1 gpu-2\n  HostName 10.0.0.9\n\
                  Host * *.corp !secret web?\n  User me\nMatch host matched\n";
    let more = "host=\"included\"\n";
    with_ssh(&[("config", config), ("conf.d/a.conf", more)], |t, _| {
        assert_eq!(completed(t, "b bu"), "remote add b buildbox");
        assert_eq!(completed(t, "b inc"), "remote add b included");
        assert_eq!(completed(t, "b g"), "remote add b gpu-");
        for typed in ["b sec", "b we", "b *", "b mat", "b 10", "b HostN"] {
            assert_eq!(completed(t, typed), format!("remote add {typed}"));
        }
        // The name is the user's to choose.
        assert_eq!(completed(t, "bu"), "remote add bu");
    });
}

/// No configuration, or one that can't be read, gives no names and no error.
#[test]
fn a_configuration_that_cant_be_read_gives_no_names() {
    with_ssh(&[], |t, ssh| {
        assert_eq!(completed(t, "b bu"), "remote add b bu");
        assert_eq!(t.app.flash_text(), None);
        assert!(!ssh.exists(), "something was written there");
        std::fs::create_dir_all(ssh.join("config")).unwrap();
        assert_eq!(completed(t, "b bu"), "remote add b bu");
        assert_eq!(t.app.flash_text(), None);
    });
}
