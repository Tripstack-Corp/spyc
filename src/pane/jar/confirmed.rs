//! Whether a saved jar is the one that still runs, read afresh (#1708).

use super::JarProcess;

/// The jar `process` names, when it still runs as [`super::runs`] says: read
/// afresh once it is judged the one saved, so a record without an exact
/// start (#1708) gains one at its next save. One whose start can't be read
/// just now is kept as recorded, never recorded afresh.
pub fn confirmed(process: JarProcess) -> Option<JarProcess> {
    use crate::proc_group::Saved;
    match crate::proc_group::saved_exactly(process.pid, process.started, process.exact) {
        Saved::Ours => Some(
            super::process_of(process.pid)
                .filter(|fresh| {
                    crate::proc_group::exact_same(process.exact, fresh.exact).unwrap_or(
                        fresh.started.abs_diff(process.started)
                            <= crate::proc_group::START_SLACK_SECS,
                    )
                })
                .unwrap_or(process),
        ),
        Saved::Unconfirmed => Some(process),
        Saved::Gone | Saved::NotOurs => None,
    }
}

#[cfg(test)]
mod confirmed_tests {
    use super::confirmed;
    use crate::fork_lock::Fork;
    use crate::pane::jar::JarProcess;
    use crate::proc_group::exact_tests::record;

    /// #1708: a jar record without an exact start, judged the one saved, is
    /// read afresh, so its next save carries one; one whose start can't be read
    /// just now is kept as recorded; one gone is none.
    #[test]
    fn a_confirmed_jar_gains_its_exact_start() {
        let me = std::process::id();
        let older = record(me, serde_json::Map::new());
        assert!(older.exact.is_unread(), "premise: an older record");
        let fresh = confirmed(older).expect("a live jar");
        assert!(
            !fresh.exact.is_unread(),
            "a confirmed jar gained no exact start"
        );
        assert_eq!((fresh.pid, fresh.started), (older.pid, older.started));
        crate::proc_group::READ_FAILS.set(Some(rustix::io::Errno::AGAIN.raw_os_error()));
        let unread = confirmed(older);
        crate::proc_group::READ_FAILS.set(None);
        assert_eq!(unread, Some(older), "an unconfirmed jar recorded afresh");
        let mut gone = std::process::Command::new("true")
            .fork_spawn()
            .expect("spawn true");
        let gone_pid = gone.id();
        let _ = gone.wait();
        assert_eq!(
            confirmed(JarProcess {
                pid: gone_pid,
                ..older
            }),
            None
        );
    }
}
