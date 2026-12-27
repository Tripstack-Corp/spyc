//! Work done one piece at a time off the loop: each waits for the one before
//! it, so a disk that never answers holds one thread however much is asked.

use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, PoisonError};

type Job = Box<dyn FnOnce() + Send>;

/// Jobs that run in the order they were given, on a thread that ends with the
/// last of them.
#[derive(Default)]
pub struct InTurn(Arc<Mutex<Waiting>>);

#[derive(Default)]
struct Waiting {
    jobs: VecDeque<Job>,
    /// Whether a thread is at them.
    running: bool,
}

impl InTurn {
    /// Run `job` once those before it have. With no thread to be had it is
    /// dropped, and so is what waited with it.
    pub fn run(&self, job: impl FnOnce() + Send + 'static) {
        let mut waiting = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        waiting.jobs.push_back(Box::new(job));
        if !std::mem::replace(&mut waiting.running, true) {
            let shared = Arc::clone(&self.0);
            let thread = crate::threads::refusable(std::thread::Builder::new());
            let started = thread.spawn(move || {
                while let Some(job) = next(&shared) {
                    // One that panics drops what it held, and the rest go on.
                    let _ = catch_unwind(AssertUnwindSafe(job));
                }
            });
            if started.is_err() {
                let dropped = std::mem::take(&mut *waiting);
                drop(waiting);
                drop(dropped);
            }
        }
    }
}

/// The next job, or none, and then the thread that asked is done.
fn next(shared: &Mutex<Waiting>) -> Option<Job> {
    let mut waiting = shared.lock().unwrap_or_else(PoisonError::into_inner);
    let job = waiting.jobs.pop_front();
    waiting.running = job.is_some();
    job
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    /// A job that waits holds the next one, one that panics doesn't, and a job
    /// given once all have ended runs too.
    #[test]
    fn jobs_run_one_after_another() {
        let turns = InTurn::default();
        let (go, wait) = channel::<()>();
        let (says, said) = channel();
        let say = says.clone();
        turns.run(move || {
            let _ = wait.recv();
            say.send(1).unwrap();
        });
        turns.run(|| panic!("a job that fails"));
        let say = says.clone();
        turns.run(move || say.send(2).unwrap());
        assert!(said.try_recv().is_err(), "the first still waits");
        go.send(()).unwrap();
        assert_eq!((said.recv(), said.recv()), (Ok(1), Ok(2)));
        crate::patience::until("the end", std::time::Duration::from_millis(1), || {
            !turns.0.lock().unwrap().running
        });
        turns.run(move || says.send(3).unwrap());
        assert_eq!(said.recv(), Ok(3));
    }

    /// With no thread to be had a job is dropped, its answer's sender with it,
    /// and a later one runs.
    #[test]
    fn a_job_no_thread_could_be_had_for_holds_no_later_one() {
        let turns = InTurn::default();
        let (says, said) = channel();
        let say = says.clone();
        crate::threads::with_no_threads(|| turns.run(move || say.send(1).unwrap()));
        turns.run(move || says.send(2).unwrap());
        assert_eq!(said.recv(), Ok(2));
    }
}
