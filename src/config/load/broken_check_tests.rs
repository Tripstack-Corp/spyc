//! Which project a broken file of the user's own is for, where its `home` is hard to read,
//! and the files of theirs that can't be read at all.

use std::path::{Path, PathBuf};

use super::super::{Config, project_file, with_home_root};

const REPO: &str = "[delete]\nconfirm = false\n";
const BROKEN: &str = "[delete]\nconfirm = True\n";

/// A user's folders: `repo` is the project, `other` another one.
struct At {
    _tmp: tempfile::TempDir,
    base: PathBuf,
}

impl At {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(tmp.path()).unwrap();
        for dir in ["home/in", "repo", "other", "projects"] {
            std::fs::create_dir_all(base.join(dir)).unwrap();
        }
        std::fs::write(base.join("repo/.spycrc.toml"), REPO).unwrap();
        Self { _tmp: tmp, base }
    }

    fn text(&self, name: &str) -> String {
        self.base.join(name).display().to_string()
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.base.join("projects").join(name), text).unwrap();
    }

    fn load_at(&self, repo: &Path) -> anyhow::Result<Config> {
        with_home_root(&self.base.join("home"), || {
            let files = project_file::scan_dir(&self.base.join("projects"));
            Config::load_for_project(repo, repo, &files)
        })
    }

    fn load(&self) -> anyhow::Result<Config> {
        self.load_at(&self.base.join("repo"))
    }
}

/// Whether the repo's file turned the question before a delete off.
fn repo_wins(loaded: &anyhow::Result<Config>) -> bool {
    loaded.as_ref().is_ok_and(|cfg| !cfg.delete.confirm)
}

/// The control: a right `home` is read however it is written.
#[test]
fn the_home_of_a_broken_file_is_read_however_it_is_written() {
    let at = At::new();
    let repo = at.text("repo");
    std::os::unix::fs::symlink(&repo, at.base.join("link")).unwrap();
    std::fs::write(at.base.join("home/in/.spycrc.toml"), REPO).unwrap();
    let link = at.text("link");
    for text in [
        format!("home = '{repo}'\n{BROKEN}"),
        format!("home = \"\"\"{repo}\"\"\"\n{BROKEN}"),
        format!("\"home\" = \"{repo}/\" # [mine]\n{BROKEN}"),
        format!("home = \"{link}\"\n{BROKEN}"),
        format!("\u{feff}home = \"{repo}\"\n{BROKEN}"),
        format!("\u{feff}home = \"{repo}\"\r\n[delete]\r\nconfirm = True\r\n"),
        format!("# mine\n\nkeymap = [\n  \"map j down\",\n]\nhome = \"{repo}\"\n{BROKEN}"),
    ] {
        at.write("mine.toml", &text);
        assert!(at.load().is_err(), "{text:?}");
    }
    at.write("mine.toml", &format!("home = \"~/in\"\n{BROKEN}"));
    assert!(at.load_at(&at.base.join("home/in")).is_err(), "~");
    // A line of a list may be a section's start, so whose the file is can't be told.
    let list = format!("keymap = [\n[\n],\n]\nhome = \"{repo}\"\n{BROKEN}");
    at.write("mine.toml", &list);
    assert!(at.load().unwrap().delete.confirm);
}

/// The second `home` is what is wrong: it may be the one that is meant.
#[test]
fn a_file_with_two_homes_may_be_either_ones() {
    let at = At::new();
    let (repo, other) = (at.text("repo"), at.text("other"));
    let text = format!("home = \"{other}\"\nhome = \"{repo}\"\n[delete]\nconfirm = true\n");
    at.write("mine.toml", &text);
    let loaded = at.load();
    assert!(!repo_wins(&loaded), "{:?}", loaded.unwrap().warnings);
}

/// The quote in the folder's name ends the text early: that is what is wrong, and no home.
#[test]
fn a_home_cut_short_by_a_quote_is_no_home() {
    let at = At::new();
    let repo = at.base.join("bob's app");
    std::fs::create_dir(&repo).unwrap();
    std::fs::write(repo.join(".spycrc.toml"), REPO).unwrap();
    let text = format!("home = '{}'\n[delete]\nconfirm = true\n", repo.display());
    at.write("mine.toml", &text);
    let loaded = at.load_at(&repo);
    assert!(!repo_wins(&loaded), "{:?}", loaded.unwrap().warnings);
}

/// After a BOM too, the first line starts a section, and the `home` may be the section's.
#[test]
fn a_section_after_a_bom_is_one() {
    let at = At::new();
    let other = at.text("other");
    for bom in ["", "\u{feff}"] {
        let text = format!("{bom}[delete\nconfirm = true\nhome = \"{other}\"\n");
        at.write("mine.toml", &text);
        assert!(!repo_wins(&at.load()), "{bom:?}");
    }
}

/// A link to dotfiles that aren't there now is a file that can't be read.
#[test]
fn a_link_that_leads_nowhere_is_a_file_that_cant_be_read() {
    let at = At::new();
    let link = at.base.join("projects/repo.toml");
    std::os::unix::fs::symlink(at.base.join("dotfiles/repo.toml"), link).unwrap();
    let loaded = at.load();
    assert!(!repo_wins(&loaded), "{:?}", loaded.unwrap().warnings);
}

/// No file in a folder that can't be listed can be read.
#[test]
fn a_projects_folder_that_cant_be_listed_leaves_the_question_on() {
    use std::os::unix::fs::PermissionsExt as _;
    let at = At::new();
    let text = format!("home = \"{}\"\n[delete]\nconfirm = true\n", at.text("repo"));
    at.write("repo.toml", &text);
    let set = |mode| {
        let mode = std::fs::Permissions::from_mode(mode);
        std::fs::set_permissions(at.base.join("projects"), mode).unwrap();
    };
    set(0o000);
    let loaded = at.load();
    set(0o700);
    assert!(!repo_wins(&loaded), "{:?}", loaded.unwrap().warnings);
}

/// The home after it on the line may be the one that is meant.
#[test]
fn a_home_with_more_after_it_on_the_line_is_no_home() {
    let at = At::new();
    let (repo, other) = (at.text("repo"), at.text("other"));
    for more in [format!("home = \"{repo}\""), "app".into(), "] # x".into()] {
        let text = format!("home = \"{other}\" {more}\n[delete]\nconfirm = true\n");
        at.write("mine.toml", &text);
        assert!(!repo_wins(&at.load()), "{more:?}");
        // The line that is wrong doesn't start with `home`.
        let text = format!("home = \"\"\"\n{other}\"\"\" {more}\n[delete]\nconfirm = true\n");
        at.write("mine.toml", &text);
        assert!(!repo_wins(&at.load()), "over two lines, {more:?}");
    }
}

/// The folder itself, or one above it, is a link to dotfiles that aren't there now. With no
/// link there is no such folder, and nothing to say.
#[test]
fn a_projects_folder_behind_a_link_that_leads_nowhere_leaves_the_question_on() {
    let at = At::new();
    let repo = at.base.join("repo");
    let load = |dir: &Path| {
        let files = project_file::scan_dir(dir);
        with_home_root(&at.base.join("home"), || {
            Config::load_for_project(&repo, &repo, &files)
        })
    };
    let link = at.base.join("link");
    std::os::unix::fs::symlink(at.base.join("dotfiles"), &link).unwrap();
    for dir in [link.clone(), link.join("projects")] {
        assert!(!repo_wins(&load(&dir)), "{}", dir.display());
    }
    let none = load(&at.base.join("none/projects")).unwrap();
    assert!(!none.delete.confirm);
    assert_eq!(none.warnings, Vec::<String>::new());
}

/// So is what one says whose `home` is no absolute path. Under another name neither counts.
#[test]
fn a_file_with_no_usable_home_counts_only_by_its_name() {
    let at = At::new();
    for home in ["", "home = \"src/repo\"\n"] {
        let text = format!("{home}[delete]\nconfirm = true\n");
        at.write("repo.toml", &text);
        let cfg = at.load().unwrap();
        assert!(cfg.delete.confirm, "{home:?}: {:?}", cfg.warnings);
        std::fs::remove_file(at.base.join("projects/repo.toml")).unwrap();
        at.write("mine.toml", &text);
        let cfg = at.load().unwrap();
        assert!(!cfg.delete.confirm, "{home:?}");
        assert_eq!(cfg.warnings, Vec::<String>::new(), "{home:?}");
        std::fs::remove_file(at.base.join("projects/mine.toml")).unwrap();
    }
}

/// So does the line of a file that is skipped, with the reason after it.
#[test]
fn the_line_of_a_skipped_file_says_what_it_does_in_80_columns() {
    let at = At::new();
    let whole = format!("home = \"{}\"\n", at.text("repo"));
    at.write("work.toml", &whole);
    for (text, why) in [
        ("[pager]\n".to_string(), "it names no `home`"),
        (format!("{whole}{BROKEN}"), "parsing it: line 3: "),
    ] {
        at.write("repo.toml", &text);
        let line = format!("config: {}", at.load().unwrap().warnings.join("; "));
        let shown: String = line.chars().take(80).collect();
        assert!(shown.contains("projects/repo.toml"), "{shown}");
        assert!(shown.contains("confirm"), "{shown:?} of {line:?}");
        assert!(line.contains(why), "{line}");
    }
}

/// TOML, with the project's name and no `home`: what it says of the question is lost.
#[test]
fn a_file_with_the_projects_name_and_a_misspelt_home_leaves_the_question_on() {
    let at = At::new();
    let text = format!("hmoe = \"{}\"\n[delete]\nconfirm = true\n", at.text("repo"));
    at.write("repo.toml", &text);
    let loaded = at.load();
    assert!(!repo_wins(&loaded), "{:?}", loaded.unwrap().warnings);
}

/// On a row of 80 columns the line names the file and says what it changes.
#[test]
fn the_line_of_a_file_of_no_known_project_says_what_it_does_in_80_columns() {
    let at = At::new();
    at.write("mine.toml", BROKEN);
    let line = format!("config: {}", at.load().unwrap().warnings.join("; "));
    let shown: String = line.chars().take(80).collect();
    assert!(shown.contains("projects/mine.toml"), "{shown}");
    assert!(shown.contains("confirm"), "{shown:?} of {line:?}");
}
