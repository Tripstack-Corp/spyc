//! What a program, and its jar, start with: the program what a plain child
//! of its starter would, and the jar holding no directory of its starter's.

use super::*;

/// The directory process `pid` works in, as the system says.
fn cwd_of(pid: u32) -> PathBuf {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_link(format!("/proc/{pid}/cwd")).expect("the jar's cwd")
    }
    #[cfg(not(target_os = "linux"))]
    {
        let out = Command::new("lsof")
            .args(["-a", "-p", &pid.to_string(), "-d", "cwd", "-Fn"])
            .output()
            .expect("lsof");
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        PathBuf::from(
            text.lines()
                .find_map(|l| l.strip_prefix('n'))
                .unwrap_or_else(|| panic!("no cwd for {pid} in {text:?}")),
        )
    }
}

/// Review finding B6 (issue #1443): a jar works in `/`, so a volume that was
/// open in a column when its tab started can be ejected while the jar runs;
/// its program still starts where it was started.
#[test]
fn a_jar_holds_no_directory_and_its_program_starts_where_it_was_started() {
    let here = std::env::current_dir()
        .and_then(std::fs::canonicalize)
        .expect("the test's directory");
    let mut jar = Jar::start(&[], &sh("echo \"cwd=$(pwd -P)\"; exec sleep 100"));
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let want = format!("cwd={}", here.display());
    read_until(&mut owner, true, |s| s.contains(&want));
    assert_eq!(
        cwd_of(jar.process.id()),
        PathBuf::from("/"),
        "the jar works in its starter's directory"
    );
}

/// Whether the `SigIgn` mask of `/proc/self/status` in `text` has
/// `SIGTTOU` (22, bit 21).
#[cfg(target_os = "linux")]
fn ignores_ttou(text: &str) -> bool {
    let mask = text
        .split("SigIgn:")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|hex| u64::from_str_radix(hex, 16).ok())
        .unwrap_or_else(|| panic!("no SigIgn in {text:?}"));
    mask & (1 << 21) != 0
}

/// Review finding B6 (issue #1443): a program in a jar started by one that
/// ignores `SIGTTOU`, as spyc does, treats `SIGTTOU` as a plain child of
/// the test does, so `stty tostop` works for its background jobs. Only that
/// signal is compared: on Alpine the shells between leave a plain child's
/// inherited `SIGQUIT` and the program's apart, whatever the jar does.
#[cfg(target_os = "linux")]
#[test]
fn a_jarred_program_ignores_what_a_plain_child_ignores() {
    let plain = Command::new("/bin/sh")
        .args(["-c", "grep SigIgn /proc/self/status"])
        .output()
        .expect("a plain child");
    let plain = ignores_ttou(&String::from_utf8_lossy(&plain.stdout));
    let mut jar = Jar::start_after(
        "trap '' TTOU",
        &sh("grep SigIgn /proc/self/status; echo status-done; exec sleep 100"),
    );
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let seen = read_until(&mut owner, true, |s| s.contains("status-done"));
    assert_eq!(
        ignores_ttou(&String::from_utf8_lossy(&seen.text)),
        plain,
        "the program's SIGTTOU isn't a plain child's (ignored: left)"
    );
}

/// Review finding B6, as its refuter found it: a jar starts while the
/// directory its starter works in has been deleted (a column showing a
/// directory something then removed), since it needs no directory of its own.
#[test]
fn a_jar_starts_from_a_directory_since_deleted() {
    let gone = tempfile::Builder::new()
        .prefix("gone")
        .tempdir_in("/tmp")
        .expect("a directory to delete");
    let mut jar = Jar::spawn(
        Some(format!("cd {d} && rmdir {d}", d = gone.path().display())),
        &[],
        None,
        &[],
        &sh("echo started-in-$(pwd -P); exec sleep 100"),
    );
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    read_until(&mut owner, true, |s| s.contains("started-in-"));
}
