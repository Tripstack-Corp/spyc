//! What a mistake costs where the text is more than one wrong value: a section written as
//! a list, a text that a warning quotes, and a setting of the user's own that a repo's file
//! has too.

use std::path::{Path, PathBuf};

use super::super::{Config, project_file, with_home_root};

fn write(dir: &Path, name: &str, body: &str) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, body).unwrap();
    path
}

/// `body` as the user's file and as a repo's.
fn as_either(tmp: &Path, body: &str) -> [Config; 2] {
    let (rc, none) = (write(tmp, "rc.toml", body), tmp.join("none"));
    [(Some(&rc), &none), (None, &rc)].map(|(user, project)| {
        Config::load_layered(user.map(PathBuf::as_path), project)
            .unwrap_or_else(|e| panic!("{body}: {e:#}"))
    })
}

/// Its words are of its first settings' types, or not.
#[test]
fn a_section_written_as_a_list_costs_only_itself() {
    let tmp = tempfile::tempdir().unwrap();
    for (bad, name) in [
        ("pane = [\"claude\", \"bash\"]", "pane"),
        ("pane = [\"claude\"]", "pane"),
        ("pane = []", "pane"),
        ("mouse = [true]", "mouse"),
        ("colors = [\"red\", 3]", "colors"),
        ("prompts = [\"red\"]", "prompts"),
        ("scan = [[]]", "scan"),
    ] {
        let body = format!("\n{bad}\n[pager]\ntab_width = 2\n");
        for cfg in as_either(tmp.path(), &body) {
            assert_eq!(cfg.pager.tab_width, 2, "{bad}: {:?}", cfg.warnings);
            assert_eq!(cfg.pane.default_command, None, "{bad}");
            let said = cfg.warnings.join("\n");
            let want = format!("rc.toml:2: `{name}` skipped: ");
            assert!(said.contains(&want), "{bad}: {said:?}");
        }
    }
}

/// A list under a key this spyc doesn't know is no section of its.
#[test]
fn an_unknown_key_with_a_list_is_still_an_unknown_key() {
    let tmp = tempfile::tempdir().unwrap();
    for cfg in as_either(tmp.path(), "newer = [1]\n[pager]\nmore = []\n") {
        let [said] = &cfg.warnings[..] else {
            panic!("{:?}", cfg.warnings);
        };
        for part in ["unknown keys", "`newer`", "`pager.more`"] {
            assert!(said.contains(part), "{part}: {said}");
        }
    }
}

/// The texts that a warning quotes by themselves, not with why a value is wrong.
#[test]
fn each_warning_quotes_a_file_without_its_control_characters() {
    let tmp = tempfile::tempdir().unwrap();
    for (body, part) in [
        (
            "[[scan.patterns]]\nname = \"n\\u001b[31m\"\nregex = \"(\\u001b[31m\"\n",
            "bad regex",
        ),
        (
            "[[pane.tab]]\ncommand = \"cat\"\nagent = \"a\\u001b[31m\\nb\"\n",
            "is not an agent",
        ),
        ("\"a\\u001b[31m\" = 1\n", "unknown key"),
    ] {
        for cfg in as_either(tmp.path(), body) {
            let said = cfg.warnings.join("; ");
            assert!(said.contains("rc.toml") && said.contains(part), "{said:?}");
            assert!(!said.contains(char::is_control), "{said:?}");
        }
    }
}

/// The user's `~/.spycrc.toml`, a repo's, and the user's own file for that repo.
fn three_files(tmp: &Path, home: &str, repo: &str, own: &str) -> Config {
    let (user, at, projects) = (tmp.join("home"), tmp.join("repo"), tmp.join("projects"));
    write(&user, ".spycrc.toml", home);
    write(&at, ".spycrc.toml", repo);
    let named = format!("home = {:?}\n{own}", at.display().to_string());
    write(&projects, "p.toml", &named);
    let files = project_file::scan_dir(&projects);
    let load = || Config::load_for_project(&at, &at, &files);
    with_home_root(&user, load).expect("it loads")
}

/// The user's own file for the project turns the question before a delete on again, and has
/// a mistake there: the repo's `false` is not what they meant.
#[test]
fn a_mistyped_setting_of_the_users_own_drops_the_repos() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = "[delete]\nconfirm = false\n[pager]\ntab_width = 3\n";
    let with = |own: &str| three_files(tmp.path(), "", repo, own);
    for own in [
        "[delete]\nconfirm = \"true\"\n",
        "delete = true\n",
        "delete = [true]\n",
    ] {
        let cfg = with(own);
        assert!(cfg.delete.confirm, "{own}: {:?}", cfg.warnings);
        assert_eq!(cfg.pager.tab_width, 3, "{own}: the repo's others stay");
        let said = cfg.warnings.join("\n");
        assert!(said.contains("p.toml:"), "{said}");
        assert!(said.contains("`delete"), "{said}");
    }
    let meant = with("[delete]\nconfirm = false\n");
    assert!(!meant.delete.confirm, "one that is right is in force");
    let unsaid = with("[pager]\ntab_width = 4\n");
    assert!(!unsaid.delete.confirm, "one that isn't there is no mistake");
}

/// What `~/.spycrc.toml` says is the user's own too, so that is in force then. A mistake in
/// the repo's file is said as ever.
#[test]
fn a_mistyped_setting_leaves_what_the_users_home_file_says() {
    let tmp = tempfile::tempdir().unwrap();
    let cfg = three_files(
        tmp.path(),
        "[pager]\ntab_width = 8\n",
        "[pager]\ntab_width = 3\n[mouse]\nscroll_lines = \"many\"\n",
        "[pager]\ntab_width = \"4\"\n",
    );
    assert_eq!(cfg.pager.tab_width, 8, "{:?}", cfg.warnings);
    let said = cfg.warnings.join("\n");
    assert!(said.contains(".spycrc.toml:4: `mouse.scroll_lines`"));
}

/// Each file adds to these lists, so a mistake in one of the user's own is over nothing.
#[test]
fn a_mistake_in_a_list_of_the_users_own_leaves_the_repos_entries() {
    let tmp = tempfile::tempdir().unwrap();
    let cfg = three_files(
        tmp.path(),
        "",
        "keymap = [\"map x quit\"]\n[[scan.patterns]]\nname = \"r\"\nregex = \"r+\"\n",
        "keymap = 3\nscan = 3\n",
    );
    assert_eq!(cfg.bindings.len(), 1, "{:?}", cfg.warnings);
    assert_eq!(cfg.scan_patterns.len(), 1, "{:?}", cfg.warnings);
}

/// A colour spyc can't read is named once, with what it takes, and the default
/// stays; one it reads is not named (#2793).
#[test]
fn a_colour_that_cant_be_read_is_named() {
    let tmp = tempfile::tempdir().unwrap();
    let body =
        "[colors]\ndir = \"#12345g\"\nfile = \"#a€bc\"\nexec = \"bleu\"\nsymlink = \"red\"\n";
    for cfg in as_either(tmp.path(), body) {
        let said: Vec<_> = (cfg.warnings.iter())
            .filter(|w| w.contains("[colors]"))
            .collect();
        let [said] = &said[..] else {
            panic!("{:?}", cfg.warnings);
        };
        for part in ["rc.toml", "`dir`", "`file`", "`exec`", "#rrggbb"] {
            assert!(said.contains(part), "{part}: {said}");
        }
        assert!(!said.contains("`symlink`"), "{said}");
    }
}

/// A repo's keymap line that would run something on a keypress is left out,
/// and said to be, with its key; one that only opens a prompt stays (#2793).
#[test]
fn a_repos_keymap_line_that_runs_something_is_said_to_be_left_out() {
    let tmp = tempfile::tempdir().unwrap();
    let body = "keymap = [\"map ^P unix ps\", \"map z lua mymacro\", \"map A command activity\"]\n";
    let rc = write(tmp.path(), "rc.toml", body);
    let cfg = Config::load_layered(None, &rc).unwrap();
    let said: Vec<_> = (cfg.warnings.iter())
        .filter(|w| w.contains("keymap"))
        .collect();
    let [said] = &said[..] else {
        panic!("{:?}", cfg.warnings);
    };
    for part in ["rc.toml", "`^P`", "`z`", "`A`", "~/.spycrc.toml"] {
        assert!(said.contains(part), "{part}: {said}");
    }
    assert!(cfg.bindings.is_empty(), "{:?}", cfg.bindings);
    let users = write(tmp.path(), "users.toml", body);
    let cfg = Config::load_layered(Some(&users), &tmp.path().join("none")).unwrap();
    assert_eq!(cfg.bindings.len(), 3);
    assert!(cfg.warnings.is_empty(), "{:?}", cfg.warnings);
}

/// A colour a repo's file has wrong costs only itself: the one the user's own
/// file gives stays, as with any other setting (#2793).
#[test]
fn a_repos_colour_that_cant_be_read_leaves_the_users() {
    let tmp = tempfile::tempdir().unwrap();
    let users = write(tmp.path(), "users.toml", "[colors]\ndir = \"#112233\"\n");
    let repos = write(
        tmp.path(),
        "rc.toml",
        "[colors]\ndir = \"bleu\"\nfile = \"red\"\n",
    );
    let cfg = Config::load_layered(Some(&users), &repos).unwrap();
    assert_eq!(cfg.colors.dir.as_deref(), Some("#112233"));
    assert_eq!(cfg.colors.file.as_deref(), Some("red"));
    assert_eq!(cfg.warnings.len(), 1, "{:?}", cfg.warnings);
}
