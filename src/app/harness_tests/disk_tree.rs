//! `L` on a directory, pressed as keys: the tree of sizes beneath it fills in
//! as the walk lands, and the `z` keys open and close it.

use super::*;

use std::path::Path;
use std::time::Duration;

/// Press each of `keys`, running what each asks for as the loop would.
fn press(app: &mut App, keys: &str) {
    for c in keys.chars() {
        let effects = app.handle_key(key(c)).unwrap();
        super::process_cwd::run(app, effects);
    }
}

fn cursor_to(app: &mut App, name: &str) {
    let at = app
        .state
        .cur()
        .rows
        .iter()
        .position(|row| row.path.file_name().is_some_and(|n| n == name))
        .unwrap_or_else(|| panic!("{name} is not listed"));
    app.state.cur_mut().cursor.index = at;
}

/// The pager's title and text once the walk has finished.
fn walked(app: &mut App) -> (String, String) {
    let mut patience = crate::patience::Patience::new("the walk to finish");
    loop {
        app.drain_pager_stream();
        let pager = app.view.project().pager.as_ref().expect("a pager is open");
        if !pager.streaming {
            return shown(app);
        }
        patience.tick(|| "the walk never finished".to_string());
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn shown(app: &App) -> (String, String) {
    let pager = app.view.project().pager.as_ref().expect("a pager is open");
    let text = pager
        .lines
        .iter()
        .map(|l| {
            l.spans
                .iter()
                .map(|s| s.content.as_ref())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    (pager.title.clone(), text)
}

/// Whether `line` is the tree's row for the entry `name` (`a/`, `top.txt`),
/// closed (`a/ ▸`) or not: the name on the row's branches. The tree's own
/// row names its whole path, which holds whatever the temporary directory is
/// called, so a name is matched only where a branch leads to it.
fn is_entry(line: &str, name: &str) -> bool {
    line.ends_with(&format!("─ {name}")) || line.ends_with(&format!("─ {name} ▸"))
}

/// Where the row for `name` is in `text`, if the tree shows it.
fn entry_at(text: &str, name: &str) -> Option<usize> {
    text.lines().position(|line| is_entry(line, name))
}

/// Whether the tree shows `name`, as a closed directory when `closed`.
fn shows(text: &str, name: &str, closed: bool) -> bool {
    text.lines().any(|line| {
        if closed {
            line.ends_with(&format!("─ {name} ▸"))
        } else {
            is_entry(line, name)
        }
    })
}

fn fixture(root: &Path) {
    std::fs::create_dir_all(root.join("a/b/c")).unwrap();
    std::fs::write(root.join("a/b/c/deep.bin"), vec![1u8; 64 * 1024]).unwrap();
    std::fs::write(root.join("a/near.txt"), b"near").unwrap();
    std::fs::write(root.join("top.txt"), b"top").unwrap();
}

#[test]
fn l_on_a_directory_shows_its_tree_and_z_keys_open_and_close_it() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    fixture(&home.join("tree"));
    std::fs::write(home.join("plain.txt"), b"x").unwrap();
    let mut app = App::test_app(home);
    app.state.refresh_listing();
    cursor_to(&mut app, "tree");
    press(&mut app, "L");
    let (title, text) = walked(&mut app);
    let mut lines = text.lines();
    let header = lines.next().unwrap();
    assert!(
        header.starts_with("NAME") && header.contains("MODE"),
        "{text}"
    );
    let own = lines.next().unwrap();
    assert!(
        own.starts_with("tree/") && own.contains("drwx"),
        "the directory's own row comes first:\n{text}"
    );
    assert!(title.contains("3 files"), "{title}");
    assert!(title.contains("depth 2"), "{title}");
    assert!(
        shows(&text, "a/", false) && shows(&text, "b/", true),
        "{text}"
    );
    assert!(
        !shows(&text, "c/", false),
        "depth 2 leaves b closed:\n{text}"
    );
    let (a, top) = (entry_at(&text, "a/"), entry_at(&text, "top.txt"));
    assert!(
        a.is_some() && top.is_some() && a < top,
        "largest first:\n{text}"
    );

    press(&mut app, "zr");
    let (title, text) = shown(&app);
    assert!(title.contains("depth 3"), "{title}");
    assert!(
        shows(&text, "c/", false) && !shows(&text, "deep.bin", false),
        "{text}"
    );

    press(&mut app, "zR");
    let (title, text) = shown(&app);
    assert!(title.contains("every level"), "{title}");
    assert!(shows(&text, "deep.bin", false), "{text}");

    // A level closing over the row at the top of the view leaves its
    // directory there.
    let deep = entry_at(&text, "deep.bin").unwrap();
    let pager = app.view.project_mut().pager.as_mut().unwrap();
    pager.last_viewport_h.set(2);
    pager.scroll = deep;
    press(&mut app, "zm");
    let (_, text) = shown(&app);
    let pager = app.view.project().pager.as_ref().unwrap();
    assert!(
        is_entry(text.lines().nth(pager.scroll).unwrap(), "c/"),
        "c takes deep.bin's place at the top:\n{text}"
    );

    press(&mut app, "zM");
    let (_, text) = shown(&app);
    assert!(
        shows(&text, "a/", true) && !shows(&text, "b/", false),
        "{text}"
    );

    // `za` opens the directory at the top of a view too short to hold it all.
    let line = entry_at(&text, "a/").unwrap();
    let pager = app.view.project_mut().pager.as_mut().unwrap();
    pager.last_viewport_h.set(2);
    pager.scroll = line;
    press(&mut app, "za");
    let (_, text) = shown(&app);
    assert!(
        shows(&text, "b/", true) && shows(&text, "near.txt", false),
        "{text}"
    );
    let pager = app.view.project().pager.as_ref().unwrap();
    assert!(
        is_entry(text.lines().nth(pager.scroll).unwrap(), "a/"),
        "a stays at the top of the view"
    );
}

/// `n` goes to rows as the `z` keys have left them, and has a row again that
/// was in a closed directory.
#[test]
fn a_search_goes_on_in_a_tree_opened_and_closed_since() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    fixture(&home.join("tree"));
    let mut app = App::test_app(home);
    app.state.refresh_listing();
    cursor_to(&mut app, "tree");
    press(&mut app, "L");
    walked(&mut app);
    let goes_to = |app: &mut App| {
        press(app, "n");
        let line = app.view.project().pager.as_ref()?.current_match_line()?;
        let (_, text) = shown(app);
        Some(text.lines().nth(line).unwrap_or("past the end").to_string())
    };
    for (name, closed) in [("top.txt", true), ("deep.bin", false)] {
        press(&mut app, "zR/");
        press(&mut app, name);
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        let effects = app.handle_key(enter).unwrap();
        super::process_cwd::run(&mut app, effects);
        for (keys, there) in [("", true), ("zM", closed), ("zR", true)] {
            press(&mut app, keys);
            let row = goes_to(&mut app);
            assert_eq!(
                row.as_deref().map(|row| is_entry(row, name)),
                there.then_some(true),
                "{name} after {keys:?}: {row:?}"
            );
        }
    }
}
