//! A remote tab's files: `host:path`, the map, and finding the path `gf`
//! acts on with one batched `stat`, here against a far side that is a
//! directory of this machine; then the same through a real OpenSSH host.

use super::super::ssh_tests::ssh_host;
use std::path::Path;
use std::sync::Mutex;

use super::*;

/// A far side in a local directory, counting what it was asked.
#[derive(Debug, Default)]
struct FarDir {
    stats: Mutex<Vec<Vec<String>>>,
}

impl FarFiles for FarDir {
    fn stat(&self, paths: &[&str]) -> anyhow::Result<Vec<Kind>> {
        self.stats
            .lock()
            .unwrap()
            .push(paths.iter().map(ToString::to_string).collect());
        Ok(paths
            .iter()
            .map(|p| {
                let p = Path::new(p);
                if p.is_dir() {
                    Kind::Dir
                } else if p.is_file() {
                    Kind::File
                } else {
                    Kind::Missing
                }
            })
            .collect())
    }
    fn read(&self, path: &str, limit: usize) -> anyhow::Result<(Vec<u8>, bool)> {
        let mut bytes = std::fs::read(path)?;
        let more = bytes.len() > limit;
        bytes.truncate(limit);
        Ok((bytes, more))
    }
    fn put(&self, _from: &Path, _to: Dest<'_>, _name: &str) -> anyhow::Result<String> {
        anyhow::bail!("not asked here")
    }
}

fn lines(rows: &[&str]) -> Vec<String> {
    rows.iter().map(ToString::to_string).collect()
}

fn far_tree() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join("src/main.rs"), "fn main() {}\n").unwrap();
    std::fs::write(dir.path().join("README.md"), "# far\n").unwrap();
    dir
}

#[test]
fn a_remote_path_shows_as_host_and_path() {
    assert_eq!(
        host_path("buildbox", "/home/me/a.rs"),
        "buildbox:/home/me/a.rs"
    );
}

#[test]
fn a_far_path_under_a_mapped_root_is_the_local_checkouts_and_back() {
    let map = PathMap::new([
        ("/home/me/src", "/Users/me/src"),
        ("/home/me/src/app/", "/w/app"),
    ]);
    assert_eq!(
        map.to_local("/home/me/src/lib/a.rs"),
        Some(PathBuf::from("/Users/me/src/lib/a.rs"))
    );
    assert_eq!(
        map.to_local("/home/me/src/app/b.rs"),
        Some(PathBuf::from("/w/app/b.rs")),
        "the nested root wins"
    );
    assert_eq!(
        map.to_local("/home/me/src2/a.rs"),
        None,
        "a root is whole names"
    );
    assert_eq!(map.to_local("/elsewhere/a.rs"), None);
    assert_eq!(
        map.to_far(Path::new("/Users/me/src/lib/a.rs")).as_deref(),
        Some("/home/me/src/lib/a.rs")
    );
    assert_eq!(map.to_far(Path::new("/tmp/x")), None);
}

/// The newest path the program printed that is there on the host, found with
/// one `stat` asking every candidate at once.
#[test]
fn the_newest_far_path_is_found_with_one_batched_stat() {
    let tree = far_tree();
    let far = FarDir::default();
    let cwd = tree.path().to_str().unwrap();
    let found = find(
        Some(&far),
        &PathMap::default(),
        &lines(&["see README.md", "Edited src/main.rs:3", "and gone.rs"]),
        cwd,
    )
    .unwrap();
    assert_eq!(
        found,
        Some(Found::Far {
            path: format!("{cwd}/src/main.rs"),
            line: Some(3),
            kind: Kind::File,
        })
    );
    let asked = far.stats.lock().unwrap().clone();
    assert_eq!(asked.len(), 1, "one round trip: {asked:?}");
    assert!(asked[0].contains(&format!("{cwd}/README.md")));
}

/// A path under a mapped root whose local checkout holds it is the local
/// file, and the host isn't asked.
#[test]
fn a_mapped_path_is_the_local_file_and_asks_nothing() {
    let far_root = "/home/me/src/app";
    let local = far_tree();
    let map = PathMap::new([(far_root, local.path().to_str().unwrap())]);
    let far = FarDir::default();
    let found = find(
        Some(&far),
        &map,
        &lines(&["Edited src/main.rs:7"]),
        far_root,
    )
    .unwrap();
    assert_eq!(
        found,
        Some(Found::Local(PathRef {
            path: local.path().join("src/main.rs"),
            line: Some(7),
        }))
    );
    assert!(far.stats.lock().unwrap().is_empty(), "the host was asked");
}

/// A path a shell would read something into is never sent: alone, it is
/// refused, saying why.
#[test]
fn a_path_spyc_wont_pass_to_a_shell_is_refused_with_a_message() {
    let far = FarDir::default();
    let e = find(
        Some(&far),
        &PathMap::default(),
        &lines(&["wrote /tmp/a$(reboot).rs"]),
        "/tmp",
    )
    .unwrap_err();
    assert!(format!("{e:#}").contains("only plain paths"), "{e:#}");
    assert!(far.stats.lock().unwrap().is_empty(), "the host was asked");
    for bad in ["a b", "a'b", "a;b", "~/x", "*", "a\nb", ""] {
        assert!(word(bad).is_err(), "{bad:?} passed");
    }
    assert!(word("/home/me/src/a-b_c.d+e@f%g:h,i=j").is_ok());
}

#[test]
fn with_no_connection_a_far_path_cant_be_asked() {
    let e = find(None, &PathMap::default(), &lines(&["src/main.rs"]), "/x").unwrap_err();
    assert!(format!("{e:#}").contains("no connection"), "{e:#}");
    assert!(Unconnected.files("buildbox").is_none());
}

// ---- through a real OpenSSH host ------------------------------------------------

fn link(host: &ssh_host::SshHost) -> Link {
    let client = host.client();
    Link {
        program: client.program,
        args: client.args,
        env: client.env,
        control: None,
        alias: client.host.to_string(),
    }
}

/// Through the host's connection: one `stat` names each path's kind, a read
/// stops at its limit and says there was more.
#[test]
fn a_hosts_files_are_statted_and_read_through_its_connection() {
    let Some(host) = ssh_host::SshHost::start() else {
        return;
    };
    let far = host.remote_dir();
    std::fs::write(far.join("a.txt"), "0123456789").unwrap();
    let f = far.join("a.txt").display().to_string();
    let d = far.display().to_string();
    let m = far.join("missing").display().to_string();
    let link = link(&host);
    let kinds = link
        .stat(&[&f, &d, &m])
        .unwrap_or_else(|e| panic!("{e:#}\n{}", host.said()));
    assert_eq!(kinds, vec![Kind::File, Kind::Dir, Kind::Missing]);
    assert_eq!(link.read(&f, 4).unwrap(), (b"0123".to_vec(), true));
    assert_eq!(link.read(&f, 64).unwrap(), (b"0123456789".to_vec(), false));
}

/// A local file put into the far cwd lands whole and is never written over;
/// one put for `^a s` lands in the far user's private transfer directory.
#[test]
fn a_local_file_is_put_on_the_host_and_never_over_one_there() {
    use std::os::unix::fs::PermissionsExt;
    let Some(host) = ssh_host::SshHost::start() else {
        return;
    };
    let here = tempfile::tempdir().unwrap();
    let from = here.path().join("notes.md");
    std::fs::write(&from, "local notes\n").unwrap();
    let far = host.remote_dir();
    let dir = far.display().to_string();
    let link = link(&host);
    let put = link
        .put(&from, Dest::Dir(&dir), "notes.md")
        .unwrap_or_else(|e| panic!("{e:#}\n{}", host.said()));
    assert_eq!(
        std::fs::canonicalize(&put).unwrap(),
        std::fs::canonicalize(far.join("notes.md")).unwrap()
    );
    assert_eq!(
        std::fs::read(far.join("notes.md")).unwrap(),
        b"local notes\n"
    );
    std::fs::write(&from, "changed\n").unwrap();
    assert!(link.put(&from, Dest::Dir(&dir), "notes.md").is_err());
    assert_eq!(
        std::fs::read(far.join("notes.md")).unwrap(),
        b"local notes\n"
    );
    let sent = link
        .put(&from, Dest::Xfer("00ff"), "notes.md")
        .unwrap_or_else(|e| panic!("{e:#}\n{}", host.said()));
    assert!(sent.ends_with("/.cache/spyc/xfer/00ff/notes.md"), "{sent}");
    assert_eq!(std::fs::read(&sent).unwrap(), b"changed\n");
    let mode = std::fs::metadata(Path::new(&sent).parent().unwrap())
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o077, 0, "the transfer directory is open to others");
    assert!(link.put(&from, Dest::Dir(&dir), "a b.md").is_err());
}
