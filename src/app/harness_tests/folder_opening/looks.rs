//! The other looks at a repository that a dead disk would hold the loop at
//! (#60): the worktree prompts, `:why-git` and the `pane` part of an agent's
//! context. A read of the dead repository's config never comes back until the
//! test lets it, since the file is a FIFO that nobody writes to.

use std::io::Write as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::jumps::land_all;
use super::*;
use crate::fork_lock::Fork as _;
use crate::git::test_support::run_git;
use crate::mcp_cmd::{McpCommand, McpResponse};

/// A repository whose disk has stopped answering, until dropped.
struct Dead {
    config: PathBuf,
    kept: PathBuf,
    fifo: PathBuf,
}

impl Dead {
    fn new(repo: &Path) -> Self {
        let config = repo.join(".git/config");
        let [kept, fifo] = ["kept", "fifo"].map(|name| repo.join(".git").join(name));
        std::fs::rename(&config, &kept).unwrap();
        let mut mkfifo = std::process::Command::new("mkfifo");
        assert!(mkfifo.arg(&config).fork_status().unwrap().success());
        Self { config, kept, fifo }
    }

    /// Answer the reads that wait, and every later one.
    fn answer(&self) {
        use std::os::unix::fs::OpenOptionsExt;
        let Ok(text) = std::fs::read(&self.kept) else {
            return;
        };
        std::fs::rename(&self.config, &self.fifo).unwrap();
        std::fs::rename(&self.kept, &self.config).unwrap();
        // It opens only while a read waits there.
        let mut open = std::fs::OpenOptions::new();
        let open = open.write(true).custom_flags(libc::O_NONBLOCK);
        if let Ok(mut waits) = open.open(&self.fifo) {
            waits.write_all(&text).unwrap();
        }
    }
}

impl Drop for Dead {
    fn drop(&mut self) {
        self.answer();
    }
}

/// Do `step` on the loop while `repo` doesn't answer, and fail if it waits for
/// it. `repo` is still dead after.
fn goes_on(on: &mut Loop, repo: &Path, step: impl FnOnce(&mut Loop)) -> Dead {
    let dead = Dead::new(repo);
    let done = Arc::new(AtomicBool::new(false));
    let (over, at) = (Arc::clone(&done), repo.to_path_buf());
    let watcher = std::thread::spawn(move || {
        let mut waiting = crate::patience::Patience::new("the loop to go on");
        let [config, kept, fifo] =
            ["config", "kept", "fifo"].map(|name| at.join(".git").join(name));
        // Dropped as the wait fails, which lets the loop go: the test would
        // never end otherwise.
        let answers = Dead { config, kept, fifo };
        while !over.load(Ordering::SeqCst) {
            waiting.tick(|| "it waits for the dead repository".into());
            std::thread::sleep(Duration::from_millis(5));
        }
        std::mem::forget(answers);
    });
    step(on);
    done.store(true, Ordering::SeqCst);
    assert!(watcher.join().is_ok(), "the loop waited for the disk");
    dead
}

/// `root/repo` on `main`, with a worktree `root/wa`.
fn repo_and_tree(root: &Path) -> [PathBuf; 2] {
    let [repo, wa] = ["repo", "wa"].map(|name| root.join(name));
    std::fs::create_dir(&repo).unwrap();
    run_git(&repo, &["init", "-q", "--initial-branch=main"]);
    std::fs::write(repo.join("a.txt"), "text\n").unwrap();
    run_git(&repo, &["add", "-A"]);
    run_git(&repo, &["commit", "-q", "-m", "first"]);
    let at = wa.display().to_string();
    run_git(&repo, &["worktree", "add", "-q", "-b", "wa", &at]);
    [repo, wa]
}

fn with_a_tree(test: impl FnOnce(&mut Loop, PathBuf, PathBuf)) {
    with_loop(|on| {
        let [repo, wa] = repo_and_tree(on.here.parent().unwrap());
        on.keys(&format!(":cd {}\n", wa.display()));
        land_all(on);
        assert_eq!(on.dir(), wa, "premise");
        test(on, repo, wa);
    });
}

/// Wait for a worktree job to land, and what it opens.
fn land_job(on: &mut Loop) {
    let results = &mut on.app.runtime.worktree_results;
    crate::patience::until("the worktree job", Duration::from_millis(5), || {
        !results.is_empty()
    });
    on.app.apply_worktree_outcomes();
    land_all(on);
}

/// `y` to `W d` leaves the loop free, and the column goes to the folder that
/// held the tree once the tree has gone.
#[test]
fn a_worktree_removed_on_a_dead_disk_leaves_the_loop_free() {
    with_a_tree(|on, repo, wa| {
        let dead = goes_on(on, &repo, |on| on.keys("Wdy\n"));
        assert!(wa.exists(), "nothing went while the disk was dead");
        dead.answer();
        land_job(on);
        assert!(!wa.exists(), "{}", on.said());
        assert_eq!(on.dir(), wa.parent().unwrap());
    });
}

/// A user who has gone elsewhere as the tree goes stays there.
#[test]
fn a_worktree_removed_late_moves_nobody_who_left_it() {
    with_a_tree(|on, repo, wa| {
        let dead = goes_on(on, &repo, |on| on.keys("Wdy\n"));
        let here = on.here.clone();
        on.app.state.chdir(&here).unwrap();
        dead.answer();
        land_job(on);
        assert!(!wa.exists(), "{}", on.said());
        assert_eq!(on.dir(), here);
    });
}

/// `W n` asks home's repository for its default branch, which may be dead.
#[test]
fn a_worktree_made_from_a_dead_home_leaves_the_loop_free() {
    with_a_tree(|on, repo, wa| {
        on.app.state.active_project_mut().home = Some(repo.clone());
        let dead = goes_on(on, &repo, |on| on.keys("Wnnew\n"));
        dead.answer();
        land_job(on);
        let made = on.dir().to_path_buf();
        assert_ne!(made, wa, "{}", on.said());
        assert!(made.join("a.txt").exists());
    });
}

/// `:why-git` reads the repository's files on a worker.
#[test]
fn why_git_is_read_off_the_loop() {
    with_a_tree(|on, _, _| {
        on.keys(":why-git\n");
        assert!(
            on.app.view.project().pager.is_none(),
            "it was read on the loop"
        );
        on.land();
        let pager = on.app.view.project().pager.as_ref().expect("a pager");
        assert!(pager.saveable && pager.title == "why-git");
    });
}

/// An agent asks twice for its context from a tab on a dead disk. The loop goes
/// on, and each call is answered once the disk is.
#[test]
fn an_agents_context_on_a_dead_disk_leaves_the_loop_free() {
    with_a_tree(|on, repo, wa| {
        let project = on.app.state.active;
        let id = on.app.open_tab_in_project(project, &wa);
        let ask = |on: &mut Loop| {
            let (reply, answer) = std::sync::mpsc::channel();
            let pane_id = Some(id.clone());
            let command = McpCommand::CallerContext { pane_id, project };
            on.app.serve_mcp(command, reply);
            answer
        };
        let pane = |answer: McpResponse| {
            let McpResponse::Ok { message } = answer else {
                panic!("{answer:?}");
            };
            serde_json::from_str::<serde_json::Value>(&message).unwrap()["pane"].clone()
        };
        let mut asked = Vec::new();
        let dead = goes_on(on, &repo, |on| {
            asked.extend([ask(on), ask(on)]);
        });
        for answer in &asked {
            assert!(answer.try_recv().is_err(), "answered with a dead disk");
        }
        dead.answer();
        for answer in asked {
            let pane = pane(answer.recv().expect("an answer"));
            assert_eq!(pane["worktree_root"], wa.to_str().unwrap());
            assert_eq!(pane["git_branch"], "wa");
        }
    });
}
