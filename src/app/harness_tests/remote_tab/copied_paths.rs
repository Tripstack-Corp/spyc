//! A path copied in a column on another host names its host (#2853), and `:cd`
//! and `J` take it back there.

use crossterm::event::{Event, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

use super::column::{Column, with_column};
use super::*;

/// What `action` copies.
fn copied(on: &mut Column, action: &Action) -> String {
    on.app.state.flash = None;
    let effects = on.app.apply(action).unwrap();
    let copied = effects.clipboard().map(|(text, _)| text.to_string());
    copied.unwrap_or_else(|| panic!("{action:?} copies nothing: {}", on.said()))
}

/// What a drag from `a.rs` to `b.txt` copies.
fn dragged(on: &mut Column, modifiers: KeyModifiers) -> String {
    on.app.view.last_list_click = None;
    crate::set_mouse_capture_for_test(true);
    let mut effects = Vec::new();
    for (kind, name) in [
        (MouseEventKind::Down(MouseButton::Left), "a.rs"),
        (MouseEventKind::Drag(MouseButton::Left), "b.txt"),
        (MouseEventKind::Up(MouseButton::Left), "b.txt"),
    ] {
        let (column, row) = clicks::drawn_at(&mut on.app, name);
        let event = Event::Mouse(MouseEvent {
            kind,
            column,
            row,
            modifiers,
        });
        effects.extend(on.app.handle_input(event).unwrap());
    }
    crate::set_mouse_capture_for_test(false);
    let copied = effects.clipboard().map(|(text, _)| text.to_string());
    copied.unwrap_or_else(|| panic!("a drag copies nothing: {}", on.said()))
}

#[test]
fn a_copied_path_names_its_host_and_a_name_stays_bare() {
    with_column("cp-copy", |on| {
        on.far();
        on.on("a.rs");
        assert_eq!(copied(on, &Action::YankPaths), on.named("srv/a.rs"));
        assert_eq!(copied(on, &Action::YankDir), on.named("srv"));
        on.on("sub/");
        assert_eq!(copied(on, &Action::YankPaths), on.named("srv/sub"));

        let paths = format!("{}\n{}", on.named("srv/a.rs"), on.named("srv/b.txt"));
        assert_eq!(dragged(on, KeyModifiers::CONTROL), paths);
        assert_eq!(dragged(on, KeyModifiers::empty()), "a.rs\nb.txt");

        on.on("a.rs");
        on.keys(".");
        let menu = on.app.view.chord_hint.as_ref().expect("its menu");
        let menu = format!("{:?}", menu.entries);
        assert!(menu.contains("YankPaths"), "{menu}");
        on.keys("\u{1b}");

        // It is one the screen for paths that are elsewhere lets by.
        let at = on.here.join("clipboard");
        let helper = on.here.join("helper");
        let body = format!("#!/bin/sh\nexec cat > '{}'\n", at.display());
        crate::fork_lock::write_program(&helper, body).unwrap();
        on.app.state.active_project_mut().config.clipboard.command =
            Some(helper.display().to_string());
        on.app.state.flash = None;
        let effects = on.app.apply(&Action::YankPaths).unwrap();
        on.run(effects);
        eventually("the copy", || on.app.apply_clipboard_writes());
        let path = on.named("srv/a.rs");
        assert_eq!(std::fs::read_to_string(&at).unwrap(), path, "{}", on.said());
        assert!(on.said().starts_with("yanked path: "), "{}", on.said());
    });
}

/// `:cd` takes a folder's path back, and `J` a folder's and a file's, from a list
/// here and from one there, whatever the name looks like.
#[test]
fn a_copied_path_leads_back() {
    with_column("cp-back", |on| {
        std::fs::write(on.srv.join("n"), "not this").unwrap();
        for name in ["$HOME", "two words", "a:b", "n:12", "it's"] {
            std::fs::create_dir_all(on.srv.join(name)).unwrap();
            std::fs::write(on.srv.join(name).join("in.txt"), name).unwrap();
        }
        for name in ["sub/", "$HOME/", "two words/", "a:b/", "n:12/", "it's/"] {
            on.far();
            on.on(name);
            let path = copied(on, &Action::YankPaths);
            let title = on.named(&format!("srv/{}", name.trim_end_matches('/')));
            assert_eq!(path, title);
            for (prompt, here) in [(":cd ", true), (":cd ", false), ("J", true), ("J", false)] {
                if here {
                    on.go(&format!(":cd :{}\n", on.here.display()));
                } else {
                    on.far();
                }
                on.go(&format!("{prompt}{path}\n"));
                let said = on.said();
                assert_eq!(on.title(), title, "{prompt}{path}, here: {here}: {said}");
            }
        }
        on.on("in.txt");
        let path = copied(on, &Action::YankPaths);
        on.go(&format!(":cd :{}\n", on.here.display()));
        on.go(&format!("J{path}\n"));
        let (title, _, text) = files::paged(&on.app);
        assert_eq!((title, text.trim_end()), (path, "it's"));
        on.app.clear_pager();

        // A variable in a whole path that isn't a name there is still said.
        on.go(&format!(":cd {}:/nowhere/$HOME\n", on.scene.name));
        assert!(on.said().contains("in full"), "{}", on.said());
    });
}
