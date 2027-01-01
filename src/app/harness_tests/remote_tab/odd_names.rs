//! Names a shell, an `echo` or a `read` could change on their way to another host
//! and back: a folder and a file of each are listed, opened and jumped to there.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt as _;

use super::column::with_column;
use super::*;

pub(super) const NAMES: [&[u8]; 14] = [
    b"a b",
    b" lead and trail ",
    b"it's",
    b"say \"hi\"",
    b"-rf",
    b"-n",
    b"a\\tb",
    b"end\\",
    b"\\0101\\c",
    b"$(touch ran)",
    b"`x`;&|<>",
    b"*",
    b"%s%n",
    "\u{e9}t\u{e9}".as_bytes(),
];

#[test]
fn a_folder_and_a_file_of_each_odd_name_are_opened() {
    with_column("on-odd", |on| {
        for name in NAMES {
            let dir = on.srv.join("odd").join(OsStr::from_bytes(name));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(OsStr::from_bytes(name)), name).unwrap();
        }
        on.go(&format!(":cd {}:{}/odd\n", on.scene.name, on.srv.display()));
        assert_eq!(
            on.rows().len(),
            NAMES.len(),
            "{:?} {}",
            on.rows(),
            on.said()
        );
        let mut wrong = Vec::new();
        for at in 0..NAMES.len() {
            on.app.state.cur_mut().cursor.index = at;
            let named = on.under();
            on.go("\n");
            let rows = on.rows();
            if rows.len() != 1 || !named.starts_with(&rows[0]) {
                wrong.push(format!("{named:?}: listed {rows:?}, said {:?}", on.said()));
                continue;
            }
            on.go("\n");
            let text = on
                .app
                .view
                .project()
                .pager
                .as_ref()
                .map(crate::ui::pager::PagerView::save_content);
            if text.as_deref().map(str::trim_end) != Some(rows[0].trim_end()) {
                wrong.push(format!("{named:?}: shows {text:?}, said {:?}", on.said()));
            }
            on.app.clear_pager();
            on.go("u");
            if on.under() != named {
                wrong.push(format!("{named:?}: back on {:?}", on.under()));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
        assert!(!on.scene.ssh.remote_dir().join("ran").exists());
    });
}

/// Only Linux keeps a name that isn't UTF-8.
#[cfg(target_os = "linux")]
#[test]
fn a_name_that_isnt_utf_8_is_listed_and_its_folder_opened() {
    with_column("on-bytes", |on| {
        let name = OsStr::from_bytes(b"caf\xe9 \\ x");
        std::fs::create_dir(on.srv.join(name)).unwrap();
        std::fs::write(on.srv.join(name).join("in"), "").unwrap();
        std::fs::write(on.srv.join(name).join(OsStr::from_bytes(b"f\xff")), "").unwrap();
        on.far();
        let at = on.rows().iter().position(|row| row.starts_with("caf"));
        on.app.state.cur_mut().cursor.index = at.expect("its row");
        on.go("\n");
        assert_eq!(on.rows().len(), 2, "{:?} {}", on.rows(), on.said());
        on.on("in");
        on.go("\n");
        assert!(on.said().contains("hidden characters"), "{}", on.said());
        let file = on.rows().iter().position(|row| row.starts_with('f'));
        on.app.state.cur_mut().cursor.index = file.expect("its row");
        on.go("\n");
        assert!(on.said().contains("hidden characters"), "{}", on.said());
    });
}

/// `J` in a tab there, to a file typed by its name.
#[test]
fn j_opens_a_file_of_each_odd_name() {
    let Some(scene) = Scene::new("on-jump") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let src = files::tab_in(scene, &mut app, "src");
        let mut wrong = Vec::new();
        for name in NAMES {
            let name = std::str::from_utf8(name).unwrap();
            std::fs::write(src.join(name), name).unwrap();
            files::jump(&mut app, &format!("on-jump:{}/{name}", src.display()));
            let text = app
                .view
                .project()
                .pager
                .as_ref()
                .map(crate::ui::pager::PagerView::save_content);
            if text.as_deref().map(str::trim_end) != Some(name.trim_end()) {
                wrong.push(format!("{name:?}: {text:?}, said {:?}", app.flash_text()));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
        scene.close(&mut app);
    });
}
