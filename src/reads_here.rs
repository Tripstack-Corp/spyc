//! Which reads of the disk and of other processes a thread makes, for a test
//! that spyc's loop makes none of them. Each reader that a worker runs, and
//! the loop must not, calls [`reading`] once a read.

#[cfg(test)]
thread_local! {
    static READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A read is about to be made on this thread.
#[cfg(test)]
pub fn reading() {
    READS.set(READS.get() + 1);
}

#[cfg(not(test))]
pub const fn reading() {}

/// How many reads `step` makes on this thread. One it leaves to a worker
/// isn't among them.
#[cfg(test)]
pub fn reads_of(step: impl FnOnce()) -> usize {
    let before = READS.get();
    step();
    READS.get() - before
}
