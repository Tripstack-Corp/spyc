//! The question before a delete beside files of the user's own that spyc can't get at, and
//! beside what editors and other disks leave next to them.

use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};

use super::super::{Config, project_file, with_home_root};

const REPO: &str = "[delete]\nconfirm = false\n";

/// A user's folders: `repo` is the project, whose file turns the question off.
struct At {
    _tmp: tempfile::TempDir,
    base: PathBuf,
}

impl At {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(tmp.path()).unwrap();
        for dir in ["home", "repo", "other", "projects", "shut"] {
            std::fs::create_dir_all(base.join(dir)).unwrap();
        }
        std::fs::write(base.join("repo/.spycrc.toml"), REPO).unwrap();
        Self { _tmp: tmp, base }
    }

    fn own(&self, name: &str, of: &str, text: &str) -> PathBuf {
        let path = self.base.join("projects").join(name);
        let home = self.base.join(of).display().to_string();
        std::fs::write(&path, format!("home = {home:?}\n{text}")).unwrap();
        path
    }

    fn scan(&self) -> Vec<project_file::Entry> {
        with_home_root(&self.base.join("home"), || {
            project_file::scan_dir(&self.base.join("projects"))
        })
    }

    fn load_of(&self, files: &[project_file::Entry]) -> anyhow::Result<Config> {
        let repo = self.base.join("repo");
        with_home_root(&self.base.join("home"), || {
            Config::load_for_project(&repo, &repo, files)
        })
    }

    fn load(&self) -> anyhow::Result<Config> {
        self.load_of(&self.scan())
    }
}

fn set_mode(at: &Path, mode: u32) {
    std::fs::set_permissions(at, std::fs::Permissions::from_mode(mode)).unwrap();
}

/// Whether the repo's file turned the question before a delete off.
fn repo_wins(loaded: &anyhow::Result<Config>) -> bool {
    loaded.as_ref().is_ok_and(|cfg| !cfg.delete.confirm)
}

/// Its names can be listed, but nothing can be learnt of what they are.
#[test]
fn a_projects_folder_that_can_only_be_listed_leaves_the_question_on() {
    let at = At::new();
    at.own("repo.toml", "repo", "[delete]\nconfirm = true\n");
    set_mode(&at.base.join("projects"), 0o600);
    let loaded = at.load();
    set_mode(&at.base.join("projects"), 0o700);
    assert!(!repo_wins(&loaded), "{:?}", loaded.unwrap().warnings);
}

/// The home file is a link whose end isn't there, or is in a folder that is closed.
#[test]
fn a_home_file_that_cant_be_reached_leaves_the_question_on_and_is_said() {
    for closed in [false, true] {
        let at = At::new();
        let (shut, rc) = (at.base.join("shut"), at.base.join("home/.spycrc.toml"));
        if closed {
            std::fs::write(shut.join("rc.toml"), "[delete]\nconfirm = true\n").unwrap();
        }
        symlink(shut.join("rc.toml"), rc).unwrap();
        if closed {
            set_mode(&shut, 0o000);
        }
        let alone = at.load();
        at.own("mine.toml", "repo", REPO);
        let own_says_no = at.load();
        set_mode(&shut, 0o700);
        let alone = alone.unwrap();
        assert!(alone.delete.confirm, "closed: {closed}");
        let [said] = &alone.warnings[..] else {
            panic!("closed: {closed}: {:?}", alone.warnings);
        };
        assert!(said.contains(".spycrc.toml"), "{said}");
        assert!(said.contains("confirm"), "{said}");
        assert!(!own_says_no.unwrap().delete.confirm, "the user's own word");
    }
}

/// The control: with no home file there is nothing to say.
#[test]
fn no_home_file_is_no_reason_to_ask() {
    let cfg = At::new().load().unwrap();
    assert!(!cfg.delete.confirm);
    assert_eq!(cfg.warnings, Vec::<String>::new());
}

/// An editor that puts a new file in the old one's place takes it away for a moment.
#[test]
fn an_own_file_that_goes_as_it_is_read_leaves_the_question_on() {
    for (then, why) in [
        (None, "gone"),
        (Some("[delete]\nconfirm = \"yes\"\n"), "mistyped"),
        (Some("[delete]\nconfirm = True\n"), "broken"),
    ] {
        let at = At::new();
        let own = at.own("work.toml", "repo", "[delete]\nconfirm = true\n");
        let files = at.scan();
        std::fs::remove_file(&own).unwrap();
        if let Some(then) = then {
            std::fs::write(&own, then).unwrap();
        }
        let loaded = at.load_of(&files);
        assert!(!repo_wins(&loaded), "{why}: {:?}", loaded.unwrap().warnings);
    }
}

/// Emacs marks a file it has unsaved changes to with a link that leads nowhere, and macOS
/// keeps a file's attributes beside it on a disk that has no room for them.
#[test]
fn what_stands_beside_a_file_is_no_file_of_the_users() {
    let at = At::new();
    at.own("mine.toml", "other", "");
    let projects = at.base.join("projects");
    for (name, text) in [
        (".#mine.toml", None),
        ("._mine.toml", Some(b"\x00\x05\xff")),
    ] {
        let beside = projects.join(name);
        match text {
            None => symlink("me@host.example.4242:1798460000", &beside).unwrap(),
            Some(text) => std::fs::write(&beside, text).unwrap(),
        }
        let cfg = at.load().unwrap();
        assert_eq!(cfg.warnings, Vec::<String>::new(), "{name}");
        assert!(!cfg.delete.confirm, "{name}");
        std::fs::remove_file(beside).unwrap();
    }
}

/// The parser may skip the second `home` with what is wrong before it, as between the marks of
/// a merge that isn't settled.
#[test]
fn a_file_with_two_homes_may_be_either_ones_whatever_is_between() {
    let mut wrong = Vec::new();
    for between in ["=======", "\"\"\"", "'''", "x = \"\"\"", "\"work\"", "work"] {
        for second in ["home", "\"home\"", "  'home'"] {
            let at = At::new();
            let repo = at.base.join("repo").display().to_string();
            let text = format!("{between}\n{second} = {repo:?}\n[delete]\nconfirm = true\n");
            at.own("mine.toml", "other", &text);
            if repo_wins(&at.load()) {
                wrong.push(text);
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The control: ten files of other projects, and one more with a common mistake below its
/// `home`, say nothing here.
#[test]
fn a_mistake_in_another_projects_file_says_nothing_here() {
    let at = At::new();
    for nth in 0..10 {
        let home = format!("others/{nth}");
        std::fs::create_dir_all(at.base.join(&home)).unwrap();
        at.own(&format!("p{nth}.toml"), &home, "[pager]\ntab_width = 3\n");
    }
    for mistake in [
        "[delete]\nconfirm = True\n",
        "[delete\nconfirm = true\n",
        "[delete]\nconfirm = \"true\n",
        "[delete]\nconfirm = true\n[delete]\n",
        "[pane]\ntabs = [\"a\", \"b\"\n",
        "[pane]\ntabs = [\"a\" \"b\"]\n",
        "[[scan.patterns]\nname = \"x\"\n",
        "keymap = [\n  \"map j down\"\n  \"map k up\"\n]\n",
        "keymap = \"\"\"\nmap j down\n",
        "<<<<<<< HEAD\n[pager]\n=======\n>>>>>>> theirs\n",
        "[colors]\ndir = #ffffff\n",
        "[colors]\ndir = \"\\d\"\n",
        "tab_width: 3\n",
        "[pager]\r\ntab_width = \r\n",
        "\u{201c}x\u{201d} = 1\n",
    ] {
        at.own("mine.toml", "other", mistake);
        let cfg = at.load().unwrap();
        assert_eq!(cfg.warnings, Vec::<String>::new(), "{mistake:?}");
        assert!(!cfg.delete.confirm, "{mistake:?}");
    }
}
