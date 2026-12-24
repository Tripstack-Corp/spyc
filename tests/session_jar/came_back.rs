//! #2158: a session that shares its name with another running one, then comes
//! back under it by its jar or by `spyc -r`, still leaves the other's event
//! log to it at its next `:name`.

use super::*;

const SHARED: &str = "SAME_NAME";
const NEXT: &str = "OTHER_NAME";

fn log(dirs: &Dirs, name: &str) -> String {
    std::fs::read_to_string(dirs.state.join(format!("spyc/events/{name}.log"))).unwrap_or_default()
}

/// The first event of a spyc's own log, which names its pid.
fn started(spyc: &Attached) -> String {
    let pid = spyc.child.process_id().expect("spyc's pid");
    format!("started, pid {pid}")
}

/// `spyc` takes `name` by `:name`, its note of it the log's `nth`.
fn takes(dirs: &Dirs, spyc: &Attached, name: &str, nth: usize) {
    spyc.type_keys(format!(":name {name}\r").as_bytes());
    eventually("the session's note of the name in its log", || {
        log(dirs, name)
            .matches(&format!("session name: {name}"))
            .count()
            == nth
    });
}

/// Two plain spycs that both took [`SHARED`]: the one that stays, with no
/// tab, and the one that goes and comes back, started with `config`.
fn two_of_one_name(dirs: &Dirs, config: &str) -> (Attached, Attached) {
    let stays = Attached::start(dirs, &[]);
    stays.wait_drawn(&dirs.mark());
    std::fs::write(dirs.home.join(".spycrc.toml"), config).unwrap();
    let goes = Attached::start(dirs, &[]);
    goes.wait_drawn(&dirs.mark());
    takes(dirs, &stays, SHARED, 1);
    takes(dirs, &goes, SHARED, 2);
    let both = log(dirs, SHARED);
    assert!(
        both.contains(&started(&stays)) && both.contains(&started(&goes)),
        "premise: both sessions' events are in the name's log: {both:?}"
    );
    (stays, goes)
}

/// `back`, in the name's log again, takes the next name: the log of the
/// session that stayed is whole, and none of its lines went along.
fn leaves_the_others_log(dirs: &Dirs, stays: &Attached, back: &Attached) {
    let before = log(dirs, SHARED);
    takes(dirs, back, NEXT, 1);
    let (shared, next) = (log(dirs, SHARED), log(dirs, NEXT));
    assert!(
        shared.starts_with(&before),
        "the session that stayed lost its log: {before:?}, now {shared:?}"
    );
    assert!(
        !next.contains(&started(stays)),
        "the lines of the session that stayed were taken along: {next:?}"
    );
}

/// By `^d` and `spyc attach`.
#[test]
fn a_session_attached_again_leaves_a_shared_names_log() {
    let dirs = Dirs::new();
    let _sessions = EndSessions(&dirs);
    let (stays, mut goes) = two_of_one_name(&dirs, "");
    goes.type_keys(b"\x04");
    assert!(goes.exit().success(), "{:?}", goes.text());
    let back = Attached::start(&dirs, &["attach", SHARED]);
    back.wait_drawn(&dirs.mark());
    eventually("the session's own spyc in the name's log", || {
        log(&dirs, SHARED).matches("started, pid").count() == 3
    });
    leaves_the_others_log(&dirs, &stays, &back);
}

/// By a quit and `spyc -r`.
#[test]
fn a_session_restored_leaves_a_shared_names_log() {
    let dirs = Dirs::new();
    // A tab, so that the quit saves the session and the restore has one.
    let config = "[pane]\njars = false\ntabs = [\"cat\"]\n";
    let (stays, mut goes) = two_of_one_name(&dirs, config);
    goes.quit_spyc();
    let back = Attached::start(&dirs, &["-r"]);
    back.wait_for("the picker", "Enter restore");
    // A key typed as its startup probe still waits is dropped: again.
    let mut looks = 0;
    eventually("the restored session in the name's log", || {
        if looks % 40 == 0 && !back.text().contains("restored") {
            back.type_keys(b"1");
        }
        looks += 1;
        log(&dirs, SHARED).contains(&started(&back))
    });
    leaves_the_others_log(&dirs, &stays, &back);
}

/// One that shared its name with no one takes its whole log along after a
/// `^d`, what it wrote before it too: the spyc it came from, on its way out
/// as the next one starts, is no other session.
#[test]
fn a_session_alone_in_its_name_takes_its_log_along_after_a_detach() {
    for _ in 0..3 {
        let dirs = Dirs::new();
        let _sessions = EndSessions(&dirs);
        let mut first = Attached::start(&dirs, &[]);
        first.wait_drawn(&dirs.mark());
        takes(&dirs, &first, SHARED, 1);
        first.type_keys(b"\x04");
        assert!(first.exit().success(), "{:?}", first.text());
        let back = Attached::start(&dirs, &["attach", SHARED]);
        back.wait_drawn(&dirs.mark());
        eventually("the session's own spyc in its log", || {
            log(&dirs, SHARED).matches("started, pid").count() == 2
        });
        takes(&dirs, &back, NEXT, 1);
        let next = log(&dirs, NEXT);
        assert!(
            next.contains(&started(&first)),
            "what the session wrote before its detach stayed behind: {next:?}"
        );
        assert!(
            !dirs
                .state
                .join(format!("spyc/events/{SHARED}.log"))
                .exists(),
            "the log it was alone in stayed behind"
        );
    }
}
