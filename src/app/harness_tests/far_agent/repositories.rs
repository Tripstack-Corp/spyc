//! What a mapped repository's own files make a far agent's reads do (#2182):
//! no setting of its leads one outside the map, none runs a program, and its
//! git folder is kept back whatever its name.

use std::os::unix::fs::symlink;

use super::*;
use crate::git::test_support::run_git;

/// A call of each way to ask git.
fn git_calls() -> [(&'static str, Value); 6] {
    [
        ("git_status", json!({})),
        ("git_log", json!({})),
        ("git_diff", json!({})),
        ("git_diff", json!({ "cached": true })),
        ("git_diff", json!({ "unstaged": true })),
        ("git_diff", json!({ "base": "HEAD" })),
    ]
}

/// A repository at `repo` with all that is there committed.
fn commit_all(repo: &Path) {
    std::fs::create_dir_all(repo).unwrap();
    run_git(repo, &["init", "-q", "--initial-branch=main"]);
    run_git(repo, &["add", "."]);
    run_git(repo, &["commit", "-q", "--allow-empty", "-m", "v1"]);
}

/// Add the repository at `origin` to the one at `repo` as its submodule `sub`.
fn add_submodule(repo: &Path, origin: &Path) {
    let allow = "protocol.file.allow=always";
    let from = origin.to_str().unwrap();
    run_git(
        repo,
        &["-c", allow, "submodule", "--quiet", "add", from, "sub"],
    );
    run_git(repo, &["commit", "-q", "-m", "v2"]);
}

impl Far {
    /// The mapped repository, committed, with a file git doesn't know.
    fn repository(&mut self) -> PathBuf {
        let repo = self.base.join("app");
        commit_all(&repo);
        std::fs::write(repo.join("beside"), "in the map\n").unwrap();
        self.map(&[("/srv/app", "app")]);
        repo
    }

    /// Each way to ask git is refused, and `what` is why it should be.
    fn asks_git_in_vain(&mut self, what: &str) {
        for (tool, args) in git_calls() {
            let reply = self.reply(tool, args.clone());
            let said = text_of(&reply);
            self.shows_nothing_here(&said);
            let refused = reply["result"]["isError"] == true && said.contains("refused");
            assert!(refused, "{what}: {tool} {args} ran: {said}");
        }
    }
}

/// A repository git can't read isn't one with no change: the refusal names the
/// object at fault, and nothing of where the repository is here.
#[test]
fn a_far_agent_is_told_what_git_cant_read() {
    use crate::git::test_support::{INDEX_DAMAGED, TREE_GONE};
    for harm in [TREE_GONE, INDEX_DAMAGED] {
        with_far(|far| {
            let repo = far.repository();
            let named = harm.1(&repo);
            for (tool, args) in git_calls() {
                if tool == "git_log" {
                    continue;
                }
                let why = far.refused(tool, args.clone());
                println!("{}: {tool} {args}: {why}", harm.0);
                // What gix says of an index has its whole path.
                let names = harm.0 == INDEX_DAMAGED.0 || why.contains(&named);
                assert!(names, "{tool} {args}: {why}");
            }
        });
    }
}

/// A repository may say that its working folder is elsewhere, in its own
/// configuration or its worktree's: one outside the map isn't read, by a path
/// or through a link. One inside it is.
#[test]
fn a_working_folder_outside_the_map_is_refused() {
    with_far(|far| {
        let repo = far.repository();
        symlink(far.base.join("secret"), repo.join("out")).unwrap();
        for outside in [far.base.join("secret"), repo.join("out")] {
            run_git(
                &repo,
                &["config", "core.worktree", outside.to_str().unwrap()],
            );
            far.asks_git_in_vain("core.worktree");
        }
        let config = repo.join(".git/config");
        let text = std::fs::read_to_string(&config).unwrap();
        let text = text.replace(repo.join("out").to_str().unwrap(), "../../secret");
        std::fs::write(&config, &text).unwrap();
        far.asks_git_in_vain("a relative core.worktree");

        let text = text.replace("worktree = ../../secret", "");
        let text = format!("{text}\n[extensions]\n\tworktreeConfig = true\n");
        std::fs::write(&config, text).unwrap();
        let own = repo.join(".git/config.worktree");
        std::fs::write(&own, "[core]\n\tworktree = ../../secret\n").unwrap();
        far.asks_git_in_vain("config.worktree");

        std::fs::write(&own, "[core]\n\tworktree = ../src\n").unwrap();
        std::fs::write(repo.join("src/new.rs"), "within\n").unwrap();
        let patch = far.call("git_diff", json!({})).to_string();
        assert!(patch.contains("+within"), "{patch}");
    });
}

/// What a repository is made of is read from inside the map alone: its git
/// folder, the one its worktrees share, the objects it borrows, and any link
/// or setting that puts a part of it elsewhere.
#[test]
fn a_repositorys_parts_outside_the_map_are_refused() {
    with_far(|far| {
        let kept = far.base.join("kept");
        commit_all(&kept);
        let kept = kept.join(".git");
        std::fs::create_dir_all(kept.join("info")).unwrap();
        std::fs::write(kept.join("info/exclude"), "").unwrap();
        let (app, git_dir) = (far.base.join("app"), far.base.join("app/.git"));
        // The repository as it was made, whatever the last look changed.
        let plain = |far: &mut Far| {
            let _ = std::fs::remove_file(&git_dir);
            let _ = std::fs::remove_dir_all(&git_dir);
            far.repository();
        };
        far.map(&[("/srv/app", "app")]);

        std::fs::write(&git_dir, format!("gitdir: {}\n", kept.display())).unwrap();
        far.asks_git_in_vain("a git folder elsewhere");
        std::fs::remove_file(&git_dir).unwrap();
        symlink(&kept, &git_dir).unwrap();
        far.asks_git_in_vain("a link to a git folder elsewhere");

        plain(far);
        std::fs::write(git_dir.join("commondir"), "../../kept/.git\n").unwrap();
        far.asks_git_in_vain("a shared folder elsewhere");

        plain(far);
        let objects = format!("{}\n", kept.join("objects").display());
        std::fs::create_dir_all(git_dir.join("objects/info")).unwrap();
        std::fs::write(git_dir.join("objects/info/alternates"), objects).unwrap();
        far.asks_git_in_vain("alternates");

        for part in ["index", "objects", "refs", "objects/pack", "info/exclude"] {
            plain(far);
            let own = git_dir.join(part);
            let _ = std::fs::remove_file(&own);
            let _ = std::fs::remove_dir_all(&own);
            std::fs::create_dir_all(git_dir.join("info")).unwrap();
            symlink(kept.join(part), own).unwrap();
            far.asks_git_in_vain(part);
        }

        let key = far.base.join("secret/key");
        for setting in ["core.excludesFile", "core.attributesFile"] {
            plain(far);
            run_git(&app, &["config", setting, key.to_str().unwrap()]);
            far.asks_git_in_vain(setting);
        }
        plain(far);
        far.call("git_status", json!({}));
    });
}

/// A linked worktree is answered for once the map gives the repository it
/// belongs to as well.
#[test]
fn a_linked_worktree_needs_its_repository_mapped() {
    with_far(|far| {
        let repo = far.repository();
        let linked = far.base.join("linked");
        let to = linked.to_str().unwrap();
        run_git(&repo, &["worktree", "add", "-q", "-b", "side", to]);
        std::fs::write(linked.join("mine"), "in the worktree\n").unwrap();
        far.map(&[("/srv/app", "linked")]);
        far.asks_git_in_vain("a worktree of a repository not mapped");
        far.map(&[("/srv/app", "linked"), ("/srv/main", "app")]);
        let patch = far.call("git_diff", json!({})).to_string();
        assert!(patch.contains("+in the worktree"), "{patch}");
    });
}

/// A file its configuration includes isn't read for a host: it may be any of
/// this machine's, and names what git reads and runs as its own does.
#[test]
fn an_included_configuration_is_left_out() {
    with_far(|far| {
        let repo = far.repository();
        let (more, ran) = (far.base.join("more"), far.base.join("ran"));
        let runs = format!("touch '{}'; cat", ran.display());
        std::fs::write(&more, format!("[filter \"more\"]\n\tclean = \"{runs}\"\n")).unwrap();
        run_git(&repo, &["config", "include.path", more.to_str().unwrap()]);
        std::fs::write(repo.join(".gitattributes"), "beside filter=more\n").unwrap();
        let patch = far.call("git_diff", json!({})).to_string();
        assert!(patch.contains("+in the map"), "{patch}");
        assert!(!ran.exists(), "what it includes was obeyed: {patch}");
        assert!(!patch.contains("without its filter"), "{patch}");
    });
}

/// No read of a host's runs a program a repository's configuration names, a
/// submodule's included. The answer says which files a filter was left out of,
/// and spyc's own diff goes through the filter as git's does.
#[test]
fn a_far_agents_read_runs_no_program() {
    with_far(|far| {
        let origin = far.base.join("origin");
        std::fs::create_dir(&origin).unwrap();
        std::fs::write(origin.join("in.rs"), "fn inner() {}\n").unwrap();
        commit_all(&origin);
        let repo = far.repository();
        add_submodule(&repo, &origin);

        let ran = far.base.join("ran");
        let program = far.base.join("filter");
        let body = format!("#!/bin/sh\necho ran >> '{}'\nexec cat\n", ran.display());
        crate::fork_lock::write_program(&program, body).unwrap();
        let runs = program.to_str().unwrap();
        for dir in [repo.clone(), repo.join("sub")] {
            run_git(&dir, &["config", "filter.up.clean", runs]);
        }
        run_git(&repo, &["config", "filter.long.process", runs]);
        let attributes = "*.rs filter=up\n*.long filter=long\n*.other filter=nobodys\n";
        std::fs::write(repo.join(".gitattributes"), attributes).unwrap();
        std::fs::write(repo.join("sub/.gitattributes"), "*.rs filter=up\n").unwrap();
        std::fs::write(repo.join("sub/in.rs"), "fn other() {}\n").unwrap();
        std::fs::write(repo.join("src/a.rs"), "fn changed() {}\n").unwrap();
        std::fs::write(repo.join("b.long"), "long\n").unwrap();
        std::fs::write(repo.join("c.other"), "plain\n").unwrap();

        for (tool, args) in git_calls() {
            let reply = far.reply(tool, args.clone());
            assert!(!ran.exists(), "{tool} {args} ran the filter: {reply}");
        }
        let patch = far.call("git_diff", json!({}));
        let patch = patch.as_str().unwrap();
        assert!(patch.contains("+fn changed() {}"), "{patch}");
        for (path, filter) in [("src/a.rs", "up"), ("b.long", "long")] {
            let said = format!("({path} is shown without its filter `{filter}`");
            assert!(patch.contains(&said), "{patch}");
        }
        assert!(!patch.contains("(c.other"), "{patch}");
        let status = far.call("git_status", json!({}));
        let filter_of = |path: &str| {
            let mut entries = status.as_array().unwrap().iter();
            let entry = entries.find(|entry| entry["path"] == path);
            entry.unwrap_or_else(|| panic!("{path}: {status}"))["filter_not_run"].clone()
        };
        assert_eq!(filter_of("src/a.rs"), "up");
        assert_eq!(filter_of("c.other"), Value::Null);

        std::fs::remove_file(repo.join("b.long")).unwrap();
        crate::git::diff_model::diff_head_to_worktree(&repo, &[]).expect("a diff");
        assert!(ran.exists(), "spyc's own diff goes through the filter");
    });
}

/// A submodule at another commit shows as moved, as it does here; one whose
/// repository is outside the map tells nothing of it.
#[test]
fn a_far_agent_sees_a_submodule_move() {
    with_far(|far| {
        let origin = far.base.join("origin");
        commit_all(&origin);
        let repo = far.repository();
        add_submodule(&repo, &origin);
        let sub = repo.join("sub");
        run_git(&sub, &["commit", "-q", "--allow-empty", "-m", "moved"]);
        let moved = |far: &mut Far| {
            let status = far.call("git_status", json!({})).to_string();
            let patch = far.call("git_diff", json!({})).to_string();
            (status.contains("\"sub\""), patch.contains("Submodule sub "))
        };
        assert_eq!(moved(far), (true, true));

        commit_all(&far.base.join("kept"));
        let elsewhere = far.base.join("kept/.git");
        std::fs::remove_file(sub.join(".git")).unwrap();
        let text = format!("gitdir: {}\n", elsewhere.display());
        std::fs::write(sub.join(".git"), text).unwrap();
        assert_eq!(moved(far), (false, false));
    });
}

/// A bare repository, and any git folder by another name than `.git`, is
/// refused as `.git` is: its configuration may hold a password.
#[test]
fn a_git_folder_by_another_name_is_kept_back() {
    with_far(|far| {
        let repo = far.repository();
        let names = ["mirror.git", ".bare", "plain"];
        for name in names {
            let dir = repo.join(name);
            std::fs::create_dir(&dir).unwrap();
            run_git(&dir, &["init", "-q", "--bare"]);
            let url = "https://me:hunter2@example.invalid/x"; // trufflehog:ignore
            run_git(&dir, &["config", "remote.origin.url", url]);
        }
        for name in names {
            let there = format!("/srv/app/{name}");
            for path in ["config", "HEAD"] {
                let args = json!({ "path": format!("{there}/{path}") });
                far.refused("get_file_content", args);
            }
            for tool in [
                "search_paths",
                "search_content",
                "git_status",
                "git_log",
                "git_diff",
            ] {
                for root in [there.clone(), format!("{there}/refs")] {
                    let args = json!({ "root": root, "query": "config", "pattern": "hunter2" });
                    far.refused(tool, args);
                }
            }
        }
        for (tool, args) in [
            ("search_content", json!({ "pattern": "hunter2" })),
            ("search_paths", json!({ "query": "config" })),
        ] {
            assert_eq!(far.call(tool, args), json!([]), "{tool}");
        }
        for (tool, args) in git_calls() {
            let said = far.call(tool, args.clone()).to_string();
            let shown = ["hunter2", "mirror.git", ".bare", "plain/"];
            let shown = shown.iter().find(|word| said.contains(**word));
            assert_eq!(shown, None, "{tool} {args}: {said}");
        }
        // What is beside them is read.
        let patch = far.call("git_diff", json!({})).to_string();
        assert!(patch.contains("+in the map"), "{patch}");
    });
}

/// `git_diff`'s `paths` are read as its schema says: by `root` if one is given,
/// else by the repository's top, or whole as the host has them. One that isn't
/// in the repository is refused, as an empty patch reads as no change.
#[test]
fn a_far_agents_diff_reads_paths_by_its_root() {
    with_far(|far| {
        let repo = far.repository();
        std::fs::write(repo.join("src/a.rs"), "fn changed() {}\n").unwrap();
        for args in [
            json!({ "paths": "src" }),
            json!({ "paths": ["./src/a.rs"] }),
            json!({ "paths": ["/srv/app/src/a.rs"] }),
            json!({ "root": "/srv/app/src", "paths": "a.rs" }),
            json!({ "root": "/srv/app/src", "paths": ["."] }),
            json!({ "root": "/srv/app/src", "paths": ["../src/a.rs"] }),
            json!({ "root": "/srv/app/src", "paths": ["/srv/app/src"] }),
        ] {
            let patch = far.call("git_diff", args.clone()).to_string();
            assert!(patch.contains("fn changed() {}"), "{args}: {patch}");
            assert!(!patch.contains("beside"), "{args}: {patch}");
        }
        for paths in [json!([]), json!(["."]), json!("/srv/app"), Value::Null] {
            let args = json!({ "root": "/srv/app/src", "paths": paths });
            let patch = far.call("git_diff", args.clone()).to_string();
            let whole = patch.contains("beside");
            assert_eq!(whole, paths != json!(["."]), "{args}: {patch}");
        }
        for path in [
            "",
            "..",
            "../secret/key",
            "../app/src/a.rs",
            "/srv/other",
            "/srv/app/../b",
            "/etc",
        ] {
            let why = far.refused("git_diff", json!({ "paths": [path] }));
            assert!(why.contains(&format!("`{path}`")), "{path}: {why}");
        }
    });
}

/// As for an agent here, a path that names nothing the diff could show is
/// refused: a pattern, one in another case, one in a git folder. One behind a
/// link is refused alike whether or not anything is there, as that may be
/// outside the map. One that is there and unchanged isn't refused.
#[test]
fn a_far_agents_path_that_names_nothing_is_refused() {
    with_far(|far| {
        let repo = far.repository();
        run_git(&repo.join("src"), &["init", "-q", "--bare", "mirror.git"]);
        symlink(far.base.join("secret"), repo.join("out")).unwrap();
        std::fs::write(repo.join(".git/info/exclude"), "ignored\n").unwrap();
        std::fs::write(repo.join("ignored"), "mine\n").unwrap();
        for unchanged in ["src", "src/a.rs", "ignored"] {
            let args = json!({ "paths": [unchanged] });
            assert_eq!(far.call("git_diff", args), json!(""), "{unchanged}");
        }
        std::fs::write(repo.join("src/a.rs"), "fn changed() {}\n").unwrap();
        let mut faults = Vec::new();
        for (tool, scope) in git_calls().into_iter().filter(|(t, _)| *t == "git_diff") {
            for path in [
                "no/such",
                "*.rs",
                ":(top)src",
                ":!src",
                "src/a.rs\n",
                "SRC/a.rs",
                "b/src/a.rs",
                "src/a.rs/more",
                ".git/config",
                ".git/none",
                "src/mirror.git/config",
                "/srv/app/no/such",
            ] {
                let mut args = scope.clone();
                // Beside one that is answered: part of an answer misleads too.
                args["paths"] = json!(["src", path]);
                let reply = far.reply(tool, args);
                let said = text_of(&reply);
                far.shows_nothing_here(&said);
                let refused = reply["result"]["isError"] == true;
                // A reply writes the end of a line as `\n`.
                let named = format!("`{}`", path.replace('\n', "\\n"));
                if !refused || !said.contains(&named) {
                    faults.push(format!("{scope} {path:?}: {said:?}"));
                }
            }
            let mut behind = ["out/key", "out/none", "out/key/x"].map(|path| {
                let mut args = scope.clone();
                args["paths"] = json!([path]);
                let reply = far.reply(tool, args);
                let refused = reply["result"]["isError"] == true;
                (refused, text_of(&reply).replace(path, "PATH"))
            });
            behind.sort();
            if !behind[0].0 || behind[0] != behind[2] {
                faults.push(format!("{scope} behind a link: {behind:?}"));
            }
        }
        assert!(faults.is_empty(), "{}", faults.join("\n"));
    });
}

/// A path in a worktree or a submodule inside the repository is refused with
/// where that is, as this repository's diff has none of its changes. The
/// submodule itself is this one's.
#[test]
fn a_far_agents_path_in_a_repository_inside_is_refused() {
    with_far(|far| {
        let origin = far.base.join("origin");
        std::fs::create_dir(&origin).unwrap();
        std::fs::write(origin.join("in.rs"), "fn inner() {}\n").unwrap();
        commit_all(&origin);
        let repo = far.repository();
        add_submodule(&repo, &origin);
        run_git(&repo, &["worktree", "add", "-q", "-b", "side", "trees/x"]);
        std::fs::write(repo.join("sub/in.rs"), "fn other() {}\n").unwrap();
        std::fs::write(repo.join("trees/x/src/a.rs"), "fn other() {}\n").unwrap();
        let mut faults = Vec::new();
        for (path, inside) in [
            ("sub/in.rs", "sub"),
            ("/srv/app/sub/in.rs", "sub"),
            ("trees/x", "trees/x"),
            ("trees/x/src/a.rs", "trees/x"),
        ] {
            let reply = far.reply("git_diff", json!({ "paths": [path] }));
            let said = text_of(&reply);
            far.shows_nothing_here(&said);
            let refused = reply["result"]["isError"] == true;
            if !refused
                || !said.contains(&format!("`{path}`"))
                || !said.contains(&format!("`{inside}`"))
            {
                faults.push(format!("{path}: {said:?}"));
            }
            let args = json!({ "root": format!("/srv/app/{inside}") });
            let patch = far.call("git_diff", args).to_string();
            assert!(patch.contains("+fn other() {}"), "{inside}: {patch}");
        }
        assert_eq!(far.call("git_diff", json!({ "paths": ["sub"] })), json!(""));
        assert!(faults.is_empty(), "{}", faults.join("\n"));
    });
}

/// A whole path may reach the repository through a link in the map, as `root`
/// may; one that leads out of the map is refused.
#[test]
fn a_far_agents_whole_path_goes_through_a_link_in_the_map() {
    with_far(|far| {
        let repo = far.repository();
        std::fs::write(repo.join("src/a.rs"), "fn changed() {}\n").unwrap();
        let all = far.base.join("all");
        std::fs::create_dir(&all).unwrap();
        std::fs::rename(&repo, all.join("app")).unwrap();
        symlink("app", all.join("alias")).unwrap();
        symlink(far.base.join("secret"), all.join("out")).unwrap();
        far.map(&[("/srv", "all")]);
        for path in ["/srv/out/key", "/srv/out/none", "/srv/out"] {
            far.refused("git_diff", json!({ "root": "/srv/alias", "paths": [path] }));
        }
        for path in ["/srv/app/src/a.rs", "/srv/alias/src/a.rs", "/srv/alias/src"] {
            let args = json!({ "root": "/srv/alias", "paths": [path] });
            let patch = far.call("git_diff", args).to_string();
            assert!(patch.contains("+fn changed() {}"), "{path}: {patch}");
            assert!(!patch.contains("beside"), "{path}: {patch}");
        }
    });
}
