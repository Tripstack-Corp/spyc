//! What a dead disk leaves behind: the threads that wait for it are few
//! however often it is asked, and none of them cooks at the user (#2675).

use super::*;
use crate::app::commands::cmd_why_git;

/// A listing read again on its own is no work the user waits for.
#[test]
fn a_refresh_a_dead_disk_holds_doesnt_cook() {
    with_loop(|on| {
        let slow = ReadWatch::holding(&on.here);
        on.app.spawn_listing_refresh();
        slow.until_held();
        assert!(!on.app.runtime.cooking.any(), "the pot is on");
    });
}

/// `:why-git` asked again while its first report waits for the disk starts no
/// second one, and says why. Once that one is through, it may be asked again.
#[test]
fn why_git_asked_again_waits_for_the_report_under_way() {
    with_loop(|on| {
        on.app.state.cur_mut().git_cache.current_gitdir = Some(on.here.join(".git"));
        let first = cmd_why_git(&mut on.app, "");
        assert_eq!(first.len(), 1, "premise");
        assert!(cmd_why_git(&mut on.app, "").is_empty(), "a second report");
        assert!(on.said().contains("hasn't answered"), "{:?}", on.said());
        drop(first);
        assert_eq!(cmd_why_git(&mut on.app, "").len(), 1, "it has ended");
    });
}

/// Going back and forth to a project on a dead disk asks the disk a few times,
/// not once for each return.
#[test]
fn returns_to_a_dead_project_leave_a_few_reads() {
    with_loop(|on| {
        let first = on.app.state.active;
        let other = on.other();
        let id = on.app.add_test_project(&other);
        let dead = ReadWatch::holding_looks(&other);
        for _ in 0..20 {
            on.app.switch_project(id);
            on.pass();
            on.app.switch_project(first);
            on.pass();
        }
        assert_eq!(dead.reads_on_this_thread(), 0);
        assert!(dead.reads() <= 4, "{} reads", dead.reads());
    });
}
