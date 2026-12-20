//! A remote tab's files at the app: what `gf`, `gF` and `J` find and open,
//! what `^a s` types, and the keys of a remote view, against a far side that
//! is a directory of this machine.

use std::path::Path;
use std::sync::Mutex;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::*;
use crate::shell::PanePath;

/// A far side in local directories: `put` writes under `xfer`, and every
/// call is counted.
#[derive(Debug)]
struct FarDir {
    xfer: PathBuf,
    calls: Mutex<Vec<String>>,
}

impl FarDir {
    fn new(xfer: &Path) -> Self {
        Self {
            xfer: xfer.to_path_buf(),
            calls: Mutex::new(Vec::new()),
        }
    }
    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

impl FarFiles for FarDir {
    fn stat(&self, paths: &[&str]) -> anyhow::Result<Vec<Kind>> {
        self.calls.lock().unwrap().push("stat".into());
        Ok(paths
            .iter()
            .map(|p| match Path::new(p) {
                p if p.is_dir() => Kind::Dir,
                p if p.is_file() => Kind::File,
                _ => Kind::Missing,
            })
            .collect())
    }
    fn read(&self, path: &str, limit: usize) -> anyhow::Result<(Vec<u8>, bool)> {
        self.calls.lock().unwrap().push(format!("read {path}"));
        let mut bytes = std::fs::read(path)?;
        let more = bytes.len() > limit;
        bytes.truncate(limit);
        Ok((bytes, more))
    }
    fn put(&self, from: &Path, to: Dest<'_>, name: &str) -> anyhow::Result<String> {
        self.calls.lock().unwrap().push(format!("put {name}"));
        let Dest::Xfer(id) = to else {
            anyhow::bail!("not asked here");
        };
        let dir = self.xfer.join(id);
        std::fs::create_dir_all(&dir)?;
        std::fs::copy(from, dir.join(name))?;
        Ok(dir.join(name).display().to_string())
    }
}

fn far_tree() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join("src/main.rs"), "one\ntwo\nthree\n").unwrap();
    dir
}

fn lines(rows: &[&str]) -> Vec<String> {
    rows.iter().map(ToString::to_string).collect()
}

fn key(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
}

/// `gF` in a remote tab finds the path with one `stat` there and reads it
/// for a view: its bytes, its line, and a local copy for `yy`.
#[test]
fn gf_finds_a_far_file_with_one_stat_and_reads_it_for_a_view() {
    let tree = far_tree();
    let cwd = tree.path().to_str().unwrap();
    let far = FarDir::new(tree.path());
    let looked = look(
        Some(&far),
        &PathMap::default(),
        &lines(&["Edited src/main.rs:2"]),
        cwd,
        Sink::Goto { open_at_line: true },
    )
    .unwrap();
    let Some(Looked::View(f)) = looked else {
        panic!("not a view: {looked:?}");
    };
    assert_eq!(f.path, format!("{cwd}/src/main.rs"));
    assert_eq!(f.line, Some(2));
    assert_eq!(f.bytes, b"one\ntwo\nthree\n");
    assert!(!f.more);
    let copy = f.copy.expect("a whole file's copy");
    assert_eq!(std::fs::read(&copy.file).unwrap(), b"one\ntwo\nthree\n");
    assert_eq!(copy.file.file_name().unwrap(), "main.rs");
    assert_eq!(
        far.calls(),
        vec!["stat".to_string(), format!("read {cwd}/src/main.rs")]
    );
}

/// `J` only names the far path: nothing is read.
#[test]
fn j_names_the_far_path_and_reads_nothing() {
    let tree = far_tree();
    let cwd = tree.path().to_str().unwrap();
    let far = FarDir::new(tree.path());
    let looked = look(
        Some(&far),
        &PathMap::default(),
        &lines(&["src/main.rs"]),
        cwd,
        Sink::Jump,
    )
    .unwrap();
    assert!(
        matches!(&looked, Some(Looked::Named(p)) if p == &format!("{cwd}/src/main.rs")),
        "{looked:?}"
    );
    assert_eq!(far.calls(), vec!["stat".to_string()]);
}

/// `^a s` in a remote tab: a pick under a mapped root is typed as its far
/// path, any other is copied into the transfer directory and typed there;
/// nothing is quoted, and a directory spyc would have to copy is refused.
#[test]
fn a_send_types_far_paths_copying_only_what_no_map_covers() {
    let here = tempfile::tempdir().unwrap();
    let far_side = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(here.path().join("repo/src")).unwrap();
    std::fs::write(here.path().join("repo/src/a.rs"), "a").unwrap();
    std::fs::write(here.path().join("notes.md"), "n").unwrap();
    let map = PathMap::of([("/home/me/repo", here.path().join("repo").to_str().unwrap())]);
    let far = FarDir::new(far_side.path());
    let pick = |p: &str, is_dir: bool| PanePath {
        path: here.path().join(p),
        is_dir,
    };
    let typed = send(
        Some(&far),
        &map,
        &[pick("repo/src/a.rs", false), pick("notes.md", false)],
        "00ff",
    )
    .unwrap();
    let copied = far_side.path().join("00ff/notes.md");
    assert_eq!(
        typed,
        format!("/home/me/repo/src/a.rs {} ", copied.display())
    );
    assert_eq!(std::fs::read(&copied).unwrap(), b"n");
    assert_eq!(far.calls(), vec!["put notes.md".to_string()]);
    let e = send(Some(&far), &PathMap::default(), &[pick("repo", true)], "01").unwrap_err();
    assert!(format!("{e:#}").contains("is a directory"), "{e:#}");
    std::fs::write(here.path().join("a b.md"), "x").unwrap();
    let e = send(
        Some(&far),
        &PathMap::default(),
        &[pick("a b.md", false)],
        "02",
    )
    .unwrap_err();
    assert!(format!("{e:#}").contains("won't put in a command"), "{e:#}");
}

fn app_with_view(more: bool) -> (tempfile::TempDir, App) {
    let tmp = tempfile::tempdir().unwrap();
    let mut app = App::test_app(tmp.path().to_path_buf());
    let bytes = b"one\ntwo\nthree\n".to_vec();
    let copy = (!more).then(|| staged("/srv/app/src/main.rs", &bytes).unwrap());
    app.open_remote_view(
        "buildbox",
        Fetched {
            path: "/srv/app/src/main.rs".into(),
            line: Some(2),
            bytes,
            more,
            copy,
        },
    );
    (tmp, app)
}

/// A remote view is titled `host:path`, marked remote and read-only, and
/// opens at the line.
#[test]
fn a_remote_view_is_titled_host_path_and_marked_remote() {
    let (_tmp, app) = app_with_view(false);
    let pager = app.view.project().pager.as_ref().expect("a view");
    assert!(
        pager.title.starts_with("buildbox:/srv/app/src/main.rs"),
        "{}",
        pager.title
    );
    assert!(pager.title.contains("remote, read-only"), "{}", pager.title);
    assert_eq!(pager.scroll, 1);
    assert_eq!(pager.source_path, None, "a far file named as a local one");
    assert!(pager.remote.is_some());
}

/// `v` in a remote view is refused; `yf` copies `host:path`, `yd` its
/// directory as `host:dir`, and `yy` takes the fetched copy into the
/// inventory under `host:path`.
#[test]
fn a_remote_views_keys_copy_host_paths_and_take_a_copy() {
    let (_tmp, mut app) = app_with_view(false);
    assert!(app.handle_pager_key(key('v')).is_empty());
    assert!(
        said(&app).is_some_and(|t| t.contains("read-only")),
        "{:?}",
        said(&app)
    );
    assert!(app.handle_pager_key(key('y')).is_empty(), "y waits");
    let copied = app.handle_pager_key(key('f'));
    assert!(
        matches!(&copied[..], [Effect::CopyToClipboard { text, .. }]
            if text == "buildbox:/srv/app/src/main.rs"),
        "{copied:?}"
    );
    app.handle_pager_key(key('y'));
    let copied = app.handle_pager_key(key('d'));
    assert!(
        matches!(&copied[..], [Effect::CopyToClipboard { text, .. }]
            if text == "buildbox:/srv/app/src"),
        "{copied:?}"
    );
    app.handle_pager_key(key('y'));
    let taken = app.handle_pager_key(key('y'));
    let [Effect::Inventory(InventoryOp::Yank { sources })] = &taken[..] else {
        panic!("not a yank: {taken:?}");
    };
    assert_eq!(
        sources[0].record_as,
        PathBuf::from("buildbox:/srv/app/src/main.rs")
    );
    assert_eq!(
        std::fs::read(&sources[0].read).unwrap(),
        b"one\ntwo\nthree\n"
    );
}

/// A view holding only the start of a large file takes no copy.
#[test]
fn a_view_of_part_of_a_file_takes_no_copy() {
    let (_tmp, mut app) = app_with_view(true);
    app.handle_pager_key(key('y'));
    assert!(app.handle_pager_key(key('y')).is_empty());
    assert!(
        said(&app).is_some_and(|t| t.contains("no copy")),
        "{:?}",
        said(&app)
    );
}

/// What a pager key said: its message moves into the pager's title.
fn said(app: &App) -> Option<String> {
    app.view.project().pager.as_ref()?.flash.clone()
}

/// What a worker lands: a mapped path navigates the local column there, and
/// a failure is flashed naming the host.
#[test]
fn a_landed_look_navigates_locally_or_says_what_failed() {
    let tree = far_tree();
    let mut app = App::test_app(std::env::temp_dir());
    app.runtime.project_mut().remote_files.seq = 1;
    app.runtime
        .project()
        .remote_files
        .landed
        .land(Landed::Looked {
            seq: 1,
            host: "buildbox".into(),
            sink: Sink::Goto {
                open_at_line: false,
            },
            outcome: Ok(Some(Looked::Local(PathRef {
                path: tree.path().join("src/main.rs"),
                line: None,
            }))),
        });
    assert!(app.apply_remote_files().0);
    assert_eq!(
        std::fs::canonicalize(&app.state.cur().listing.dir).unwrap(),
        std::fs::canonicalize(tree.path().join("src")).unwrap()
    );
    app.runtime.project_mut().remote_files.seq = 2;
    app.runtime
        .project()
        .remote_files
        .landed
        .land(Landed::Looked {
            seq: 2,
            host: "buildbox".into(),
            sink: Sink::Goto { open_at_line: true },
            outcome: Err(anyhow::anyhow!("no connection to ask")),
        });
    app.apply_remote_files();
    assert_eq!(app.flash_text(), Some("buildbox: no connection to ask"));
}

/// `^a P` and `^a i` in a remote tab label a file by what the host can use:
/// its far path through the map, else `host:path` naming this machine; a
/// copy taken from a remote view keeps its `host:path`.
#[test]
fn a_piped_files_label_names_where_the_remote_program_finds_it() {
    let here = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(here.path().join("repo")).unwrap();
    let mapped = here.path().join("repo/a.txt");
    let unmapped = here.path().join("notes.txt");
    std::fs::write(&mapped, "mapped text").unwrap();
    std::fs::write(&unmapped, "local text").unwrap();
    let labels = PipeLabels {
        here: "laptop".into(),
        map: PathMap::of([("/home/me/repo", here.path().join("repo").to_str().unwrap())]),
    };
    assert_eq!(labels.label(&mapped), "/home/me/repo/a.txt");
    assert_eq!(
        labels.label(&unmapped),
        format!("laptop:{}", unmapped.display())
    );
    assert_eq!(
        labels.label(Path::new("buildbox:/srv/a.rs")),
        "buildbox:/srv/a.rs"
    );
    let out = crate::app::file_ops::run_file_op(crate::app::file_ops::FileOp::PipeContent {
        use_inventory: false,
        inventory_ids: Vec::new(),
        paths: vec![mapped, unmapped.clone()],
        labels: Some(Box::new(labels)),
    });
    let crate::app::file_ops::FileOutcome::PipedContent { payload, .. } = out else {
        panic!("not piped");
    };
    let text = String::from_utf8_lossy(&payload);
    assert!(
        text.contains("[file: /home/me/repo/a.txt]\nmapped text"),
        "{text}"
    );
    assert!(
        text.contains(&format!(
            "[file: laptop:{}]\nlocal text",
            unmapped.display()
        )),
        "{text}"
    );
}

/// The divider shows a remote tab's cwd as `host:path`, never shortened by
/// this home and never marked as drifted; a local tab's as before.
#[test]
fn the_divider_names_a_remote_tabs_cwd_as_host_and_path() {
    let home = crate::paths::expand("~");
    let far = home.join("src/app");
    assert_eq!(
        crate::app::render::chrome::shown_cwd(Some("buildbox"), &far, Path::new("/elsewhere")),
        (format!("buildbox:{}", far.display()), false)
    );
    let (local, drift) = crate::app::render::chrome::shown_cwd(None, &far, Path::new("/elsewhere"));
    assert_eq!(local, "/elsewhere");
    assert!(drift);
}

/// Hosts that hand out one far side.
struct OneHost(Arc<FarDir>);

impl Hosts for OneHost {
    fn files(&self, host: &str) -> Option<Arc<dyn FarFiles>> {
        (host == "buildbox").then(|| Arc::clone(&self.0) as Arc<dyn FarFiles>)
    }
}

/// `J`'s `host:path` for a connected host opens the far file as a remote
/// view; a host spyc has no connection to is a local jump, as before.
#[test]
fn j_on_host_and_path_opens_the_far_file_as_a_remote_view() {
    let tree = far_tree();
    let far = Arc::new(FarDir::new(tree.path()));
    let mut app = App::test_app(std::env::temp_dir());
    app.runtime.project_mut().remote_files.hosts = Some(Arc::new(OneHost(Arc::clone(&far))));
    let file = tree.path().join("src/main.rs");
    assert!(!app.jump_to_far(&format!("elsewhere:{}", file.display())));
    assert!(!app.jump_to_far("buildbox:relative/path"));
    assert!(app.jump_to_far(&format!("buildbox:{}", file.display())));
    let landed = &mut app.runtime.project_mut().remote_files.landed;
    assert!(
        landed.wait(std::time::Duration::from_secs(30)),
        "the worker never landed"
    );
    app.apply_remote_files();
    let pager = app.view.project().pager.as_ref().expect("a remote view");
    assert!(
        pager
            .title
            .starts_with(&format!("buildbox:{}", file.display())),
        "{}",
        pager.title
    );
    assert!(pager.remote.is_some());
}
