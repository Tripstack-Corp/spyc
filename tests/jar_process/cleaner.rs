//! What a cleaner of `$TMPDIR` finds of a live jar. macOS removes a file
//! there whose times are days old, and a jar's socket and lock file are
//! otherwise never touched after they are made, so a jar that lived for days
//! could lose both at once, and a spyc looking for it in the minute before
//! its next socket check would start its program again (round 2 of slice J's
//! refuter, R2-1).

use std::path::Path;
use std::time::{Duration, SystemTime};

use rustix::fs::{AtFlags, CWD, Timespec, Timestamps};

use super::*;

/// 2000-01-01: a time no cleaner keeps a file past.
pub const LONG_AGO: i64 = 946_684_800;

pub fn back_date(path: &Path) {
    let then = Timespec {
        tv_sec: LONG_AGO,
        tv_nsec: 0,
    };
    rustix::fs::utimensat(
        CWD,
        path,
        &Timestamps {
            last_access: then,
            last_modification: then,
        },
        AtFlags::SYMLINK_NOFOLLOW,
    )
    .unwrap_or_else(|e| panic!("back-date {}: {e}", path.display()));
}

/// The file's last access and last change, whichever is older.
pub fn oldest_time(path: &Path) -> SystemTime {
    let meta = path
        .symlink_metadata()
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let accessed = meta.accessed().expect("an access time");
    let modified = meta.modified().expect("a change time");
    accessed.min(modified)
}

/// R2-1: a jar refreshes the times of its socket and lock file at each
/// socket check, so a cleaner of `$TMPDIR` never finds them old. The test
/// back-dates both while the jar stands at the start of a check
/// (`socket-check`), lets it go, and reads their times once it has finished
/// that check (`socket-checked`): both must have left the back-dated time.
#[test]
fn a_jar_keeps_its_files_from_looking_old_to_a_cleaner() {
    let pause = Pause::new(&["socket-check", "socket-checked"]);
    let mut env = pause.env().to_vec();
    // A debug build looks at its socket this often, not once a minute.
    env.push(("SPYC_JAR_SOCKET_CHECK_MS", Path::new("100")));
    // Not connected to: a jar standing at its check takes no connection, and
    // on a slow machine it stands there before one could reach it.
    let jar = Jar::start_env(&env, &[], &sh("sleep 1000"));
    let lock = spyc_jar::lock::path(&jar.socket);
    let long_ago = SystemTime::UNIX_EPOCH + Duration::from_secs(LONG_AGO.unsigned_abs());

    let at = pause.reached("socket-check");
    for file in [&jar.socket, &lock] {
        back_date(file);
        assert_eq!(oldest_time(file), long_ago, "{} back-dated", file.display());
    }
    drop(at);
    let checked = pause.reached("socket-checked");
    for (what, file) in [("socket", &jar.socket), ("lock file", &lock)] {
        assert!(
            oldest_time(file) > long_ago,
            "the jar's {what} kept the times a cleaner removes it for, after a socket check"
        );
    }
    drop(checked);
}
