//! A column on a remote host at the app, against a far side that is a
//! directory of this machine: `:cd host:dir`, browsing, `Enter`, `h`,
//! `yy`, `p`, and what is refused.

use std::path::Path;
use std::sync::Mutex;

use super::*;
use crate::app::state::remote_dir::local_path;

/// A far side in a local directory, listed as the far spyc lists it.
#[derive(Debug, Default)]
struct FarDir {
    calls: Mutex<Vec<String>>,
}

impl FarDir {
    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

impl FarFiles for FarDir {
    fn stat(&self, paths: &[&str]) -> anyhow::Result<Vec<Kind>> {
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
    fn put(&self, _: &Path, _: &str, _: &str) -> anyhow::Result<String> {
        anyhow::bail!("not here")
    }
    fn list(&self, dir: &str) -> anyhow::Result<FarListing> {
        self.calls.lock().unwrap().push(format!("list {dir}"));
        let json = crate::remote::far_list::listing_json(Path::new(dir))?;
        crate::remote::far_list::parse(json.as_bytes())
    }
    fn put_into(
        &self,
        from: &Path,
        dir: &str,
        name: &str,
        _: Option<u32>,
    ) -> anyhow::Result<Option<String>> {
        self.calls.lock().unwrap().push(format!("put {name}"));
        let to = Path::new(dir).join(name);
        if to.exists() {
            return Ok(None);
        }
        std::fs::copy(from, &to)?;
        Ok(Some(to.display().to_string()))
    }
}

/// Hosts that hand out one far side as `buildbox`.
struct OneHost(Arc<FarDir>);

impl Hosts for OneHost {
    fn files(&self, host: &str) -> Option<Arc<dyn FarFiles>> {
        (host == "buildbox").then(|| Arc::clone(&self.0) as Arc<dyn FarFiles>)
    }
}

/// A far tree: `src/main.rs`, `README`.
fn far_tree() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join("src/main.rs"), "fn main() {}\n").unwrap();
    std::fs::write(dir.path().join("README"), "read me\n").unwrap();
    dir
}

fn far_app(far: &Arc<FarDir>) -> App {
    let mut app = App::test_app(std::env::temp_dir());
    app.runtime.project_mut().remote_files.hosts = Some(Arc::new(OneHost(Arc::clone(far))));
    app.state
        .active_project_mut()
        .config
        .remote
        .hosts
        .insert("buildbox".into(), "buildbox".into());
    app
}

/// Run the far listings, yanks and puts the workers landed.
fn land(app: &mut App) {
    let landed = &mut app.runtime.project_mut().remote_files.landed;
    assert!(
        landed.wait(std::time::Duration::from_secs(30)),
        "the listing never landed"
    );
    app.apply_remote_files();
}

fn land_inventory(app: &mut App) {
    assert!(
        app.runtime
            .inventory_results
            .wait(std::time::Duration::from_secs(30)),
        "the inventory op never landed"
    );
    app.apply_inventory_outcomes();
}

fn names(app: &App) -> Vec<String> {
    app.state.cur().rows.iter().map(|r| r.display.clone()).collect()
}

/// `:cd buildbox:<dir>` lists the far directory on its host and shows it in
/// the focused column, titled `host:path`; `Enter` on a far directory goes
/// in and `h` comes back out onto it.
#[test]
fn cd_host_dir_lists_it_there_and_enter_and_h_browse_it() {
    let tree = far_tree();
    let far = Arc::new(FarDir::default());
    let mut app = far_app(&far);
    let dir = std::fs::canonicalize(tree.path()).unwrap();
    let dir = dir.to_str().unwrap();
    let effects = app.dispatch_command(&format!("cd buildbox:{dir}"));
    let [effect] = <[Effect; 1]>::try_from(effects).expect("one effect");
    assert!(app.screen_remote_effect(effect).is_none(), "the cd went here");
    land(&mut app);
    let want = local_path("buildbox", dir).unwrap();
    assert_eq!(app.state.cur().listing.dir, want);
    assert_eq!(app.state.remote_at(app.state.focused_side()), Some(("buildbox".into(), dir.into())));
    assert!(names(&app).iter().any(|n| n.starts_with("src")), "{:?}", names(&app));
    assert!(names(&app).iter().any(|n| n.starts_with("README")), "{:?}", names(&app));
    assert_eq!(app.shown_column_dir(), format!("buildbox:{dir}"));

    let src = app.state.cur().rows.iter().position(|r| r.display.starts_with("src")).unwrap();
    app.state.cur_mut().cursor.index = src;
    assert!(app.apply(&Action::EnterOrDisplay).unwrap().is_empty());
    land(&mut app);
    assert_eq!(app.state.cur().listing.dir, want.join("src"));
    assert!(names(&app).iter().any(|n| n.starts_with("main.rs")), "{:?}", names(&app));

    assert!(app.apply(&Action::Climb).unwrap().is_empty());
    land(&mut app);
    assert_eq!(app.state.cur().listing.dir, want);
    let at = &app.state.cur().rows[app.state.cur().cursor.index];
    assert_eq!(at.path, want.join("src"), "h lands on the directory it left");
    assert!(far.calls().iter().all(|c| c.starts_with("list ")), "{:?}", far.calls());
}

/// A host `[remote.hosts]` doesn't name is no host: `:cd` reads it as a
/// local path.
#[test]
fn cd_to_a_host_spyc_doesnt_know_is_a_local_cd() {
    let far = Arc::new(FarDir::default());
    let mut app = far_app(&far);
    let effects = app.dispatch_command("cd elsewhere:/tmp");
    let [Effect::ChangeDir { path, .. }] = effects.as_slice() else {
        panic!("{effects:?}");
    };
    assert_eq!(path, Path::new("elsewhere:/tmp"));
}

/// What works on this machine's files is refused in a remote column, saying
/// so, and nothing reaches the far side.
#[test]
fn writes_and_shells_are_refused_in_a_remote_column() {
    let tree = far_tree();
    let far = Arc::new(FarDir::default());
    let mut app = far_app(&far);
    let dir = std::fs::canonicalize(tree.path()).unwrap();
    app.open_remote_column("buildbox", dir.to_str().unwrap());
    land(&mut app);
    let calls = far.calls().len();
    for action in [
        Action::RemovePrompt(None),
        Action::MovePrompt,
        Action::MakeDirPrompt,
        Action::StartShell,
        Action::GitDiff,
    ] {
        assert!(app.apply(&action).unwrap().is_empty(), "{action:?}");
        let flash = app.flash_text().unwrap_or_default().to_string();
        assert!(flash.contains("another host's"), "{action:?}: {flash}");
    }
    assert_eq!(far.calls().len(), calls);
}

/// An effect that still names a far path where a local file is meant is
/// refused before it can reach this machine's files; a local one passes.
#[test]
fn an_effect_naming_a_far_path_is_refused_and_a_local_one_passes() {
    let far = Arc::new(FarDir::default());
    let mut app = far_app(&far);
    let far_file = local_path("buildbox", "/srv/a.txt").unwrap();
    let copy = Effect::FileOp(FileOp::Copy {
        paths: vec![far_file],
        dest: PathBuf::from("/tmp"),
    });
    assert!(app.screen_remote_effect(copy).is_none());
    let local = Effect::FileOp(FileOp::Copy {
        paths: vec![PathBuf::from("/tmp/a")],
        dest: PathBuf::from("/tmp/b"),
    });
    assert!(app.screen_remote_effect(local).is_some());
}

/// `yy` on a far file takes a copy into the inventory, named `host:path`;
/// `p` in a remote column writes the inventory into the far directory and
/// takes it out of the inventory, and never over a file already there.
#[test]
fn yy_takes_a_far_file_and_p_puts_it_into_a_far_directory() {
    let state = tempfile::tempdir().unwrap();
    crate::state::with_state_root(state.path(), || {
        let tree = far_tree();
        let far = Arc::new(FarDir::default());
        let mut app = far_app(&far);
        let dir = std::fs::canonicalize(tree.path()).unwrap();
        let dir = dir.to_str().unwrap().to_string();
        app.open_remote_column("buildbox", &dir);
        land(&mut app);
        let readme = app.state.cur().rows.iter().position(|r| r.display == "README").unwrap();
        app.state.cur_mut().cursor.index = readme;
        let effects = app.apply(&Action::Take).unwrap();
        for effect in effects {
            assert!(app.screen_remote_effect(effect).is_none());
        }
        land_inventory(&mut app);
        let items: Vec<_> = app.state.inventory.items().map(|i| i.orig_path.clone()).collect();
        assert_eq!(items, vec![PathBuf::from(format!("buildbox:{dir}/README"))]);

        // Into the far `src`, where no README is: written, and out of the
        // inventory.
        app.open_remote_column("buildbox", &format!("{dir}/src"));
        land(&mut app);
        let effects = app.apply(&Action::Drop).unwrap();
        for effect in effects {
            assert!(app.screen_remote_effect(effect).is_none());
        }
        land_inventory(&mut app);
        assert_eq!(
            std::fs::read_to_string(tree.path().join("src/README")).unwrap(),
            "read me\n"
        );
        assert!(app.state.inventory.is_empty());
        let flash = app.flash_text().unwrap_or_default().to_string();
        assert!(flash.contains(&format!("buildbox:{dir}/src")), "{flash}");
        land(&mut app);
        assert!(names(&app).iter().any(|n| n == "README"), "relisted: {:?}", names(&app));

        // Over a README already there: refused, and kept in the inventory.
        app.state.cur_mut().cursor.index = app
            .state
            .cur()
            .rows
            .iter()
            .position(|r| r.display == "README")
            .unwrap();
        for effect in app.apply(&Action::Take).unwrap() {
            assert!(app.screen_remote_effect(effect).is_none());
        }
        land_inventory(&mut app);
        std::fs::write(tree.path().join("src/README"), "theirs\n").unwrap();
        for effect in app.apply(&Action::Drop).unwrap() {
            assert!(app.screen_remote_effect(effect).is_none());
        }
        land_inventory(&mut app);
        assert_eq!(
            std::fs::read_to_string(tree.path().join("src/README")).unwrap(),
            "theirs\n",
            "a put never writes over a far file"
        );
        assert_eq!(app.state.inventory.len(), 1);
        let flash = app.flash_text().unwrap_or_default().to_string();
        assert!(flash.contains("already exists"), "{flash}");
    });
}

/// A far directory that can't be listed leaves the column where it was and
/// says why; one it already shows says it wasn't read.
#[test]
fn a_listing_that_fails_says_so_and_moves_nothing() {
    let far = Arc::new(FarDir::default());
    let mut app = far_app(&far);
    let before = app.state.cur().listing.dir.clone();
    app.open_remote_column("buildbox", "/no/such/dir/anywhere");
    land(&mut app);
    assert_eq!(app.state.cur().listing.dir, before);
    let flash = app.flash_text().unwrap_or_default().to_string();
    assert!(flash.starts_with("buildbox: "), "{flash}");
}
