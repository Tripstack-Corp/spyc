//! A file of the user's own under `projects/` that isn't TOML, beside a repo's that turns
//! the question before a delete off: the repo's never wins over it.

use std::path::{Path, PathBuf};

use super::super::{Config, project_file, with_home_root};

const REPO: &str = "[delete]\nconfirm = false\n[pager]\ntab_width = 3\n";

/// The folders of a user, whose project is `repo`.
struct Places {
    _tmp: tempfile::TempDir,
    user: PathBuf,
    repo: PathBuf,
    other: PathBuf,
    projects: PathBuf,
}

impl Places {
    fn new(repos: &str) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let [user, repo, other, projects] =
            ["home", "repo", "other", "projects"].map(|name| tmp.path().join(name));
        for dir in [&user, &repo, &other, &projects] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(repo.join(".spycrc.toml"), repos).unwrap();
        Self {
            _tmp: tmp,
            user,
            repo,
            other,
            projects,
        }
    }

    fn write(&self, name: &str, text: &str) -> &Self {
        std::fs::write(self.projects.join(name), text).unwrap();
        self
    }

    fn load(&self) -> anyhow::Result<Config> {
        let files = project_file::scan_dir(&self.projects);
        let load = || Config::load_for_project(&self.repo, &self.repo, &files);
        with_home_root(&self.user, load)
    }
}

fn home(of: &Path) -> String {
    format!("home = {:?}\n", of.display().to_string())
}

/// Its `home` can be read, so it is this project's, whatever its name.
#[test]
fn a_broken_file_that_names_the_project_fails_the_load() {
    let mut wrong = Vec::new();
    for own in [
        "[delete]\nconfirm = True\n",
        "[delete]\nconfirm = TRUE\n",
        "[delete]\nconfirm = yes\n",
        "[delete]\nconfirm = on\n",
        "[delete]\nconfirm = ture\n",
        "[delete]\nconfirm =\n",
        "[delete]\nconfirm\n",
        "[delete]\nconfirm: true\n",
        "[delete\nconfirm = true\n",
        "[delete]\nconfirm = \"true\n",
        "[delete]\nconfirm = true\nconfirm = true\n",
        "[delete]\nconfirm = true\n[delete]\nconfirm = true\n",
    ] {
        for name in ["repo.toml", "other.toml"] {
            let at = Places::new(REPO);
            at.write(name, &format!("{}{own}", home(&at.repo)));
            match at.load() {
                Ok(cfg) => wrong.push(format!("{own:?} as {name}: {}", cfg.delete.confirm)),
                Err(e) => {
                    let said = format!("{e:#}");
                    let names_it = said.contains(&format!("projects/{name}: parsing it: line "));
                    if !names_it || said.contains(char::is_control) {
                        wrong.push(format!("{own:?} as {name}: {said:?}"));
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Its `home` can't be read, and it is called what the project's folder is.
#[test]
fn a_broken_file_named_for_the_project_fails_the_load() {
    for text in ["home = [\n", "home = \"/x\n", "nothing\n"] {
        let at = Places::new(REPO);
        at.write("repo.toml", text);
        let failed = format!("{:#}", at.load().expect_err(text));
        assert!(failed.contains("projects/repo.toml"), "{failed}");
    }
}

/// Whose it is can't be told: the repo's other settings apply, and one line names it.
#[test]
fn a_broken_file_of_no_known_project_keeps_the_question_before_a_delete() {
    for text in [
        "home = [\n",
        "[delete]\nconfirm = True\n",
        // This `home` may be the section's.
        "[delete\nhome = \"/\"\n",
    ] {
        let at = Places::new(REPO);
        let cfg = at.write("mine.toml", text).load().expect(text);
        assert!(cfg.delete.confirm, "{text:?}: {:?}", cfg.warnings);
        assert_eq!(cfg.pager.tab_width, 3, "{text:?}");
        let [said] = &cfg.warnings[..] else {
            panic!("{text:?}: {:?}", cfg.warnings);
        };
        assert!(said.contains("projects/mine.toml"), "{said}");
        assert!(!said.contains(char::is_control), "{said:?}");
    }
}

/// The repo's may still turn it on, and what the user's `~/.spycrc.toml` says holds.
#[test]
fn a_broken_file_of_no_known_project_changes_only_what_a_repo_turns_off() {
    for (users, repos, asks) in [
        (false, "true", true),
        (false, "false", false),
        (true, "false", true),
    ] {
        let at = Places::new(&format!("[delete]\nconfirm = {repos}\n"));
        let rc = format!("[delete]\nconfirm = {users}\n");
        std::fs::write(at.user.join(".spycrc.toml"), rc).unwrap();
        let cfg = at.write("mine.toml", "home = [\n").load().unwrap();
        assert_eq!(cfg.delete.confirm, asks, "{users} {repos}");
    }
}

/// Another project's costs this one nothing, though it has this folder's name.
#[test]
fn a_broken_file_of_another_project_changes_nothing() {
    for name in ["repo.toml", "other.toml"] {
        let at = Places::new(REPO);
        let text = format!("{}[delete]\nconfirm = True\n", home(&at.other));
        let cfg = at.write(name, &text).load().expect(name);
        assert!(!cfg.delete.confirm, "{name}");
        assert_eq!(cfg.pager.tab_width, 3, "{name}");
        assert_eq!(cfg.warnings, Vec::<String>::new(), "{name}");
    }
}

/// A removed worktree's says nothing either, but where it has this folder's name.
#[test]
fn a_broken_file_whose_home_has_gone_counts_only_by_its_name() {
    for (name, asks) in [("repo.toml", true), ("other.toml", false)] {
        let at = Places::new(REPO);
        let text = "home = \"/no/such/dir/anywhere\"\n[delete]\nconfirm = True\n";
        let cfg = at.write(name, text).load().expect(name);
        assert_eq!(cfg.delete.confirm, asks, "{name}");
        assert_eq!(cfg.warnings.len(), usize::from(asks), "{:?}", cfg.warnings);
    }
}

/// A whole file for the project applies beside any broken one, and only it can turn the
/// question off.
#[test]
fn a_whole_file_applies_beside_a_broken_one() {
    for names_it in [true, false] {
        for (own, asks) in [("", true), ("[delete]\nconfirm = false\n", false)] {
            let at = Places::new(REPO);
            let mine = home(&at.repo);
            let broken = if names_it {
                format!("{mine}[delete]\nconfirm = True\n")
            } else {
                "home = [\n".to_string()
            };
            at.write("a.toml", &broken);
            at.write("b.toml", &format!("{mine}[pager]\ntab_width = 5\n{own}"));
            let cfg = at.load().expect("the whole one loads");
            assert_eq!(cfg.pager.tab_width, 5, "{broken:?}");
            assert_eq!(cfg.delete.confirm, asks, "{broken:?} {own:?}");
            let [said] = &cfg.warnings[..] else {
                panic!("{broken:?}: {:?}", cfg.warnings);
            };
            assert!(said.contains("projects/a.toml"), "{said}");
        }
    }
}
