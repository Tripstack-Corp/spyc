//! How a config file with a problem loads. A key this spyc doesn't know
//! (#821), a value it can't read and a `keymap` line that doesn't parse (#2782)
//! are skipped and named in a warning, and the rest of the file loads.
//! A repo rc that can't load at all (#827) is skipped whole, with a warning,
//! and the user's own `~/.spycrc.toml` still applies.

use std::path::{Path, PathBuf};

use super::super::{Config, DEFAULT_TEMPLATE, with_home_root};

fn write(dir: &Path, name: &str, body: &str) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, body).unwrap();
    path
}

/// Whether a warning names `file` and the key path `key`.
fn warns(cfg: &Config, file: &str, key: &str) -> bool {
    cfg.warnings
        .iter()
        .any(|w| w.contains(file) && w.contains(&format!("`{key}`")))
}

#[test]
fn an_unknown_key_is_skipped_and_named_and_the_rest_of_the_file_applies() {
    let tmp = tempfile::tempdir().unwrap();
    let rc = write(
        tmp.path(),
        "rc.toml",
        "[pager]\ntab_width = 2\nfrom_a_newer_spyc = true\n\n[a_newer_table]\nkey = 1\n",
    );
    let cfg = Config::load_from_allowing_unknown(&[Some(&rc)])
        .expect("an unknown key doesn't fail the file");
    assert_eq!(cfg.pager.tab_width, 2, "the rest of the file applies");
    for key in ["pager.from_a_newer_spyc", "a_newer_table"] {
        assert!(warns(&cfg, "rc.toml", key), "{key}: {:?}", cfg.warnings);
    }
    assert_eq!(cfg.warnings.len(), 1, "one per file: {:?}", cfg.warnings);
}

/// The repo's `.spycrc.toml` and the user's `~/.spycrc.toml` are read together,
/// so a key the repo's file has that this spyc doesn't know must not take the
/// user's own settings with it.
#[test]
fn an_unknown_key_in_a_repo_rc_keeps_the_users_own_settings() {
    let tmp = tempfile::tempdir().unwrap();
    let (home, repo) = (tmp.path().join("home"), tmp.path().join("a-repo"));
    write(
        &home,
        ".spycrc.toml",
        "[pager]\ntab_width = 8\nnewer_still = 1\n",
    );
    write(
        &repo,
        ".spycrc.toml",
        "[mouse]\nscroll_lines = 7\nfrom_a_newer_spyc = true\n",
    );
    let cfg = with_home_root(&home, || Config::load_for_project(&repo, &repo, &[]))
        .expect("the repo rc's unknown key doesn't fail the load");
    assert_eq!(cfg.pager.tab_width, 8, "the user's own setting survives");
    assert_eq!(
        cfg.mouse.scroll_lines, 7,
        "the repo rc's other settings apply"
    );
    assert!(
        warns(&cfg, "a-repo/.spycrc.toml", "mouse.from_a_newer_spyc"),
        "{:?}",
        cfg.warnings
    );
    assert!(
        warns(&cfg, "~/.spycrc.toml", "pager.newer_still"),
        "the user's rc is named from home: {:?}",
        cfg.warnings
    );
}

#[test]
fn an_unknown_key_in_a_nested_table_is_named_by_its_full_path() {
    let tmp = tempfile::tempdir().unwrap();
    let rc = write(
        tmp.path(),
        "rc.toml",
        "[[pane.tab]]\ncommand = \"claude\"\nnot_yet = 1\n\n\
         [[scan.patterns]]\nname = \"a\"\nregex = \"a+\"\n\n\
         [[scan.patterns]]\nname = \"b\"\nregex = \"b+\"\nnewer = 2\n\n\
         [colors]\ndir = \"#336699\"\nnot_a_colour_yet = \"red\"\n",
    );
    let cfg = Config::load_from_allowing_unknown(&[Some(&rc)])
        .expect("an unknown key doesn't fail the file");
    assert_eq!(cfg.colors.dir.as_deref(), Some("#336699"));
    assert_eq!(cfg.pane.tabs.len(), 1, "the tab with an unknown key loads");
    assert_eq!(cfg.pane.tabs[0].command, "claude");
    assert_eq!(cfg.scan_patterns.len(), 2, "both patterns load");
    for key in [
        "pane.tab[0].not_yet",
        "scan.patterns[1].newer",
        "colors.not_a_colour_yet",
    ] {
        assert!(warns(&cfg, "rc.toml", key), "{key}: {:?}", cfg.warnings);
    }
}

/// A file with many unknown keys, a repo rc's thousands among them, names the
/// first few and counts the rest, so the flash stays readable.
#[test]
fn many_unknown_keys_name_the_first_few_and_count_the_rest() {
    let tmp = tempfile::tempdir().unwrap();
    let rc = write(
        tmp.path(),
        "rc.toml",
        "[pager]\na = 1\nb = 2\nc = 3\nd = 4\ne = 5\n",
    );
    let cfg =
        Config::load_from_allowing_unknown(&[Some(&rc)]).expect("unknown keys don't fail the file");
    assert_eq!(cfg.warnings.len(), 1, "{:?}", cfg.warnings);
    let warning = &cfg.warnings[0];
    for key in ["`pager.a`", "`pager.b`", "`pager.c`", "and 2 more"] {
        assert!(warning.contains(key), "{key}: {warning}");
    }
    assert!(!warning.contains("`pager.d`"), "{warning}");
}

/// Text that isn't TOML has no settings to tell apart, so none of it applies. Nor does
/// the file of a user whose `agent_hud` can't be told: the strip would show for one who
/// mistyped `off`.
#[test]
fn a_syntax_error_or_an_agent_hud_that_is_no_mode_still_fails_the_file() {
    let tmp = tempfile::tempdir().unwrap();
    for body in ["[pager\n", "[pane]\nagent_hud = \"of\"\n"] {
        let rc = write(tmp.path(), "rc.toml", body);
        let loaded = Config::load_layered(Some(&rc), &tmp.path().join("none"));
        assert!(loaded.is_err(), "{body:?}");
    }
}

/// A repo's `agent_hud` decides nothing, so a wrong one is skipped as any other setting.
#[test]
fn a_wrong_agent_hud_in_a_repo_rc_costs_only_itself() {
    let tmp = tempfile::tempdir().unwrap();
    let body = "[pane]\nagent_hud = \"of\"\n[pager]\ntab_width = 2\n";
    let rc = write(tmp.path(), ".spycrc.toml", body);
    let cfg = Config::load_layered(None, &rc).expect("it loads");
    assert_eq!(cfg.pager.tab_width, 2);
    assert!(warns(&cfg, ".spycrc.toml:2: ", "pane.agent_hud"));
}

/// A `keymap` line that doesn't parse (#2782), among ones that do, from the user's file
/// and from a repo's: it is left out, by its own line in the file, and no more is.
#[test]
fn a_keymap_line_that_does_not_parse_costs_only_itself() {
    let tmp = tempfile::tempdir().unwrap();
    let body = "keymap = [\n  \"map x quit\",\n  \"map z no_such_action\",\n  7,\n  \
                \"map y quit\",\n]\n[pager]\ntab_width = 2\n";
    let rc = write(tmp.path(), ".spycrc.toml", body);
    let none = tmp.path().join("none");
    let as_the_users = with_home_root(tmp.path(), || Config::load_layered(Some(&rc), &none));
    let as_a_repos = Config::load_layered(None, &rc);
    for (whose, cfg) in [("the user's", as_the_users), ("a repo's", as_a_repos)] {
        let cfg = cfg.unwrap_or_else(|e| panic!("{whose}: {e:#}"));
        assert_eq!(cfg.bindings.len(), 2, "{whose}: {:?}", cfg.bindings);
        assert_eq!(cfg.pager.tab_width, 2, "{whose}: the rest applies");
        let said = cfg.warnings.join("\n");
        for part in [".spycrc.toml:3: ", "no_such_action", ".spycrc.toml:4: "] {
            assert!(said.contains(part), "{whose}: {part}: {said}");
        }
        assert!(!said.contains(".spycrc.toml:2: "), "{whose}: {said}");
    }
}

/// A value of the wrong type or a word spyc doesn't know costs the smallest thing that
/// has it: its setting, or its entry in a list.
#[test]
fn a_wrong_value_costs_only_itself() {
    let tmp = tempfile::tempdir().unwrap();
    let none = tmp.path().join("none");
    for (body, line, named) in [
        (
            "[mouse]\n\nscroll_lines = \"many\"\n",
            3,
            "`mouse.scroll_lines`",
        ),
        (
            "[layout]\n\nstatus_position = 1\n",
            3,
            "`layout.status_position`",
        ),
        ("[colors]\n\ndir = 7\n", 3, "`colors.dir`"),
        ("\n\nlayout = 3\n", 3, "`layout`"),
        ("[prompts]\n\nreview = 3\n", 3, "`prompts.review`"),
        (
            "\n\n[[scan.patterns]]\nname = \"a\"\n",
            3,
            "`scan.patterns[0]`",
        ),
        (
            "[[ignore_masks]]\ngroup = 1\npatterns = [3]\n",
            1,
            "`ignore_masks[0]`",
        ),
    ] {
        let rc = write(
            tmp.path(),
            "rc.toml",
            &format!("{body}\n[pager]\ntab_width = 2\n"),
        );
        let cfg =
            Config::load_layered(Some(&rc), &none).unwrap_or_else(|e| panic!("{body:?}: {e:#}"));
        assert_eq!(cfg.pager.tab_width, 2, "{body:?}: the rest applies");
        let said = cfg.warnings.join("\n");
        assert!(said.contains(&format!("rc.toml:{line}: ")), "{said}");
        assert!(said.contains(named) && said.contains("skipped"), "{said}");
    }
}

/// The settings beside a wrong one, in its own table and list, stay.
#[test]
fn what_is_beside_a_wrong_value_stays() {
    let tmp = tempfile::tempdir().unwrap();
    let rc = write(
        tmp.path(),
        "rc.toml",
        "[pager]\ntab_width = \"four\"\nscrollback_line_numbers = true\n\n\
         [[scan.patterns]]\nname = \"a\"\n\n\
         [[scan.patterns]]\nname = \"b\"\nregex = \"b+\"\n",
    );
    let cfg = Config::load_layered(Some(&rc), &tmp.path().join("none")).expect("it loads");
    assert!(cfg.pager.scrollback_line_numbers);
    assert_eq!(cfg.pager.tab_width, Config::default().pager.tab_width);
    let patterns: Vec<_> = cfg.scan_patterns.iter().map(|p| &p.name[..]).collect();
    assert_eq!(patterns, ["b"]);
}

/// A tab left out would move the others to other numbers, so a mistake in one costs the
/// tabs, and nothing else.
#[test]
fn startup_tabs_with_a_mistake_cost_only_the_tabs() {
    let tmp = tempfile::tempdir().unwrap();
    let ten = format!("[pane]\ntabs = [{}]\n", "\"cat\", ".repeat(10));
    for tabs in [
        "[[pane.tab]]\ncommand = \"cat\"\n[[pane.tab]]\nlabel = \"no command\"\n",
        "[[pane.tab]]\ncommand = \"cat\"\nagent = \"nobody\"\n",
        "[pane]\ntabs = [\"cat\", \" \"]\n",
        "[pane]\ntabs = [\"cat\", 3]\n",
        "[pane]\ntabs = [\"cat\"]\n[[pane.tab]]\ncommand = \"cat\"\n",
        "[pane]\ntabs = [\"cat\"]\n[[pane.tab]]\nlabel = \"no command\"\n",
        "[pane]\ntabs = [\"cat\", 3]\n[[pane.tab]]\ncommand = \"cat\"\n",
        &ten,
    ] {
        let rc = write(
            tmp.path(),
            "rc.toml",
            &format!("{tabs}\n[pager]\ntab_width = 2\n"),
        );
        let cfg = Config::load_layered(Some(&rc), &tmp.path().join("none"))
            .unwrap_or_else(|e| panic!("{tabs}: {e:#}"));
        assert_eq!(cfg.pager.tab_width, 2, "{tabs}: the rest applies");
        assert!(cfg.pane.tabs.is_empty(), "{tabs}: {:?}", cfg.pane.tabs);
        let said = cfg.warnings.join("\n");
        assert!(said.contains("tab") && said.contains("skipped"), "{said}");
    }
}

/// A file with many mistakes names the first few and counts the rest.
#[test]
fn many_mistakes_name_the_first_few_and_count_the_rest() {
    let tmp = tempfile::tempdir().unwrap();
    let lines = "\"map z no_such_action\",\n".repeat(5);
    let rc = write(tmp.path(), "rc.toml", &format!("keymap = [\n{lines}]\n"));
    let cfg = Config::load_layered(Some(&rc), &tmp.path().join("none")).expect("it loads");
    let said = cfg.warnings.join("\n");
    for part in ["rc.toml:2: ", "rc.toml:4: ", "2 more"] {
        assert!(said.contains(part), "{part}: {said}");
    }
    assert!(!said.contains("rc.toml:5: "), "{said}");
}

/// What a file says reaches the screen with nothing in it that a terminal obeys.
#[test]
fn a_mistake_is_quoted_without_its_control_characters() {
    let tmp = tempfile::tempdir().unwrap();
    let body = "keymap = [\"map z \\u001b[31mred\"]\n[prompts]\n\"a\\u001bb\" = 1\n";
    let rc = write(tmp.path(), "rc.toml", body);
    let cfg = Config::load_layered(Some(&rc), &tmp.path().join("none")).expect("it loads");
    let said = cfg.warnings.join("\n");
    assert!(said.contains("rc.toml:1: ") && said.contains("rc.toml:3: "));
    assert!(!said.contains('\u{1b}'), "{said:?}");
}

/// `spyc --print-config`'s template uses only keys this spyc knows. With an
/// unknown key a warning rather than an error, this is what catches a
/// misspelt table header in it.
#[test]
fn the_default_template_names_no_unknown_key() {
    assert!(
        DEFAULT_TEMPLATE.contains("\n[pager]\n"),
        "the template has tables"
    );
    let tmp = tempfile::tempdir().unwrap();
    let rc = write(tmp.path(), "template.toml", DEFAULT_TEMPLATE);
    let cfg = Config::load_from(&[Some(&rc)]).expect("the template loads");
    assert!(cfg.warnings.is_empty(), "{:?}", cfg.warnings);
}

/// A repo rc that can't load is skipped whole: the user's own `~/.spycrc.toml`
/// applies, nothing of the repo rc does, and a warning names it.
#[test]
fn a_repo_rc_that_cannot_load_is_skipped_whole_and_the_users_own_settings_apply() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    write(&home, ".spycrc.toml", "[pager]\ntab_width = 8\n");
    for (why, broken) in [
        ("not-toml", "[layout\n"),
        ("a-key-twice", "[pager]\ntab_width = 1\ntab_width = 1\n"),
    ] {
        let repo = tmp.path().join(why);
        write(
            &repo,
            ".spycrc.toml",
            &format!("{broken}\n[colors]\ndir = \"#123456\"\n"),
        );
        let cfg = with_home_root(&home, || Config::load_for_project(&repo, &repo, &[]))
            .unwrap_or_else(|e| panic!("{why}: the repo rc fails the load: {e:#}"));
        assert_eq!(cfg.pager.tab_width, 8, "{why}: the user's own setting");
        assert_eq!(cfg.colors.dir, None, "{why}: nothing of the repo rc");
        assert!(
            cfg.warnings
                .iter()
                .any(|w| w.contains(&format!("{why}/.spycrc.toml")) && w.contains("skipped")),
            "{why}: {:?}",
            cfg.warnings
        );
    }
}

/// The user's own `~/.spycrc.toml` that can't load is still the error it was:
/// skipping it would quietly lose everything they set.
#[test]
fn a_users_rc_that_cannot_load_still_fails() {
    let tmp = tempfile::tempdir().unwrap();
    let (home, repo) = (tmp.path().join("home"), tmp.path().join("repo"));
    write(&home, ".spycrc.toml", "[layout\n");
    write(&repo, ".spycrc.toml", "[pager]\ntab_width = 3\n");
    assert!(with_home_root(&home, || Config::load_for_project(&repo, &repo, &[])).is_err());
}
