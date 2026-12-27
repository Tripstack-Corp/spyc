//! A side whose programs lack what newer ones have: a local `ssh` from
//! before OpenSSH 8.7, and a far side whose `find` has POSIX's primaries
//! alone.

use std::path::{Path, PathBuf};

use super::{Far, connect_bounded, fork_lock, holds_this_build, swept_by_the_next_push};

/// The user's own `ssh` one that knows no `ForkAfterAuthentication`, as
/// OpenSSH before 8.7: it refuses the option by name and ends, so spyc leaves
/// it out and readies the host.
#[test]
fn a_host_reached_with_an_ssh_older_than_8_7_is_readied() {
    let Some(mut far) = Far::start() else { return };
    let old = far.host.local_dir().join("old-ssh");
    fork_lock::write_program(
        &old,
        format!(
            "#!/bin/sh\ncase \" $* \" in *\" ForkAfterAuthentication=\"*) \
             echo 'command-line: line 0: Bad configuration option: forkafterauthentication' >&2; \
             exit 255;; esac\nexec '{}' \"$@\"\n",
            far.ssh.program.display()
        ),
    )
    .expect("an old ssh");
    far.ssh.program = old;
    let ready =
        connect_bounded(&far).unwrap_or_else(|f| panic!("connect: {f}\n{}", far.host.said()));
    assert!(ready.pushed, "{ready:?}");
    assert!(
        holds_this_build(Path::new(&ready.entry)),
        "this build in {}",
        ready.entry
    );
}

/// The far side's own `find`, for a wrapper in its place.
fn system_find() -> PathBuf {
    ["/usr/bin/find", "/bin/find"]
        .iter()
        .map(PathBuf::from)
        .find(|p| p.exists())
        .expect("premise: find in /usr/bin or /bin")
}

/// Put a `find` with POSIX's primaries alone on the far side's `PATH`, which
/// first runs the shell line `first`.
pub fn put_find(far: &Far, first: &str) {
    fork_lock::write_program(
        far.host.far_bin().join("find"),
        format!(
            "#!/bin/sh\n{first}\ncase \" $* \" in *\" -mmin \"*|*\" -amin \"*|*\" -cmin \"*|*\" -newermt \"*|\
             *\" -delete \"*|*\" -maxdepth \"*|*\" -mindepth \"*) \
             echo \"find: bad option in $*\" >&2; exit 1;; esac\nexec '{}' \"$@\"\n",
            system_find().display()
        ),
    )
    .expect("a find with POSIX's primaries alone");
}

/// A far side whose `find` has no `-mmin`, which isn't POSIX's: the next push
/// sweeps a cut-off push's temporary file there too (#2285).
#[test]
fn a_cut_off_pushs_file_is_swept_where_find_is_posixs_alone() {
    let Some(far) = Far::start() else { return };
    put_find(&far, "");
    swept_by_the_next_push(&far);
}
