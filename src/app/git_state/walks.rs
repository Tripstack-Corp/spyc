//! The git worker: it hands the columns' requests out, a thread for each
//! repository, so one on a dead disk holds back no other's markers (#2675).
//! A repository's own are answered in the order they came, and one that waits
//! for a dead disk holds one thread, however many are asked for.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};

use crate::app::state::{GitWorkerRequest, GitWorkerResult};
use crate::pane::InTurn;

/// Send what `answer` says to each of `requests`, until nobody asks.
pub(in crate::app) fn answer_each(
    requests: &Receiver<GitWorkerRequest>,
    results: &Sender<GitWorkerResult>,
    answer: impl Fn(GitWorkerRequest) -> Option<GitWorkerResult> + Copy + Send + 'static,
) {
    let mut repositories: HashMap<PathBuf, InTurn> = HashMap::new();
    for request in requests {
        let results = results.clone();
        // With no thread to be had it is dropped, and the next poll asks again.
        repositories
            .entry(request.repo_root.clone())
            .or_default()
            .run(move || {
                if let Some(result) = answer(request) {
                    let _ = results.send(result);
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::mpsc::channel;
    use std::time::Duration;

    use super::answer_each;
    use crate::app::state::{GitCache, GitWorkerRequest, GitWorkerResult, ProjectId, Side};
    use crate::fs::read_watch::ReadWatch;
    use crate::git::excludes::Stamp;

    /// The answer to `request`, once its repository's disk has said anything.
    fn answer(request: GitWorkerRequest) -> Option<GitWorkerResult> {
        crate::fs::folder_is_there(&request.repo_root).then(|| GitWorkerResult {
            generation: request.generation,
            repo_root: request.repo_root,
            project: request.project,
            side: request.side,
            entries: None,
            index_mtime: None,
            head_mtime: None,
            excludes: Stamp::default(),
        })
    }

    /// #2675: a walk that a dead disk holds keeps back its own repository's
    /// next, which comes after it, and no other's.
    #[test]
    fn a_repository_on_a_dead_disk_holds_no_other_ones_walk() {
        let tmp = tempfile::tempdir().unwrap();
        let [dead, alive] = ["dead", "alive"].map(|name| tmp.path().join(name));
        for dir in [&dead, &alive] {
            std::fs::create_dir(dir).unwrap();
        }
        let slow = ReadWatch::holding_looks(&dead);
        let ((ask, requests), (results, came)) = (channel(), channel());
        std::thread::spawn(move || answer_each(&requests, &results, answer));
        let mut cache = GitCache::default();
        let mut walk = |root: &Path| {
            cache.ask_for_a_walk(root.to_path_buf(), ProjectId::new(), Side::Left);
            ask.send(cache.pending_git_requests.remove(0)).unwrap();
        };
        for root in [&dead, &dead] {
            walk(root);
        }
        crate::patience::until("the dead one's look", Duration::from_millis(5), || {
            slow.reads() > 0
        });
        walk(&alive);
        let next = || -> (PathBuf, u64) {
            let mut got = None;
            crate::patience::until("a walk", Duration::from_millis(5), || {
                got = came.try_recv().ok();
                got.is_some()
            });
            let result = got.unwrap();
            (result.repo_root, result.generation)
        };
        assert_eq!(next(), (alive, 3));
        assert_eq!(slow.reads(), 1, "one thread waits for the dead one");
        slow.let_go();
        assert_eq!((next(), next()), ((dead.clone(), 1), (dead, 2)));
    }
}
