//! A saved session as a spyc on another process table writes it to a home
//! this one shares (#1848): a container beside this one on the same kernel,
//! or another machine. Test support, and the one place that says what in a
//! record names the process table it was saved on, so the tests of what a
//! spyc does with such a session don't depend on it.

use std::path::{Path, PathBuf};

/// The host the other spyc ran on.
pub const HOST: &str = "elsewhere-1848";

/// The pane height the saved project keeps, unlike any other: a restore of
/// the session shows by it.
pub const PANE_PCT: u16 = 37;

/// A pid no process has here: a child of the test's, ended and reaped. In
/// the other process table it may be any process at all.
fn ended_pid() -> u32 {
    let mut child = std::process::Command::new("true")
        .spawn()
        .expect("start `true`");
    child.wait().expect("reap `true`");
    child.id()
}

/// Save session `id`, going by `name`, with one project at `dir`, as a spyc
/// on another process table saved it while it ran, in the test's state root;
/// the file's path. Written as JSON, whatever fields this build reads.
pub fn save(id: u64, name: &str, dir: &Path) -> PathBuf {
    let mut manifest =
        super::Manifest::one_project(id, crate::sysinfo::epoch_secs(), name, dir, Vec::new());
    manifest.projects[0].pane_height_pct = PANE_PCT;
    let mut json = serde_json::to_value(&manifest).expect("a manifest is JSON");
    let fields = json.as_object_mut().expect("a manifest is an object");
    fields.insert("pid".into(), ended_pid().into());
    fields.insert(
        "process_started".into(),
        crate::sysinfo::epoch_secs().saturating_sub(60).into(),
    );
    for (key, value) in marks() {
        fields.insert(key.into(), value);
    }
    let sessions = super::sessions_dir().expect("a test pins its state root");
    std::fs::create_dir_all(&sessions).expect("make the sessions directory");
    let path = sessions.join(format!("{id}.json"));
    std::fs::write(
        &path,
        serde_json::to_vec_pretty(&json).expect("a manifest is JSON"),
    )
    .expect("save the session");
    path
}

/// What the other spyc's record says of where it ran: its host, and on
/// Linux this kernel's boot, which two containers on one kernel share, with
/// a pid namespace that isn't this one; on macOS a boot session of its own.
fn marks() -> Vec<(&'static str, serde_json::Value)> {
    let mut marks: Vec<(&'static str, serde_json::Value)> = vec![("process_host", HOST.into())];
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        let boot = crate::proc_group::read_of(std::process::id())
            .exact
            .boot_id
            .expect("premise: this boot has an id");
        let pid_ns = std::fs::metadata("/proc/self/ns/pid")
            .expect("premise: this process's pid namespace reads")
            .ino();
        marks.push(("process_boot_id", boot.to_string().into()));
        marks.push(("process_start_ticks", 1.into()));
        marks.push(("process_pid_ns", (pid_ns + 1).into()));
    }
    #[cfg(not(target_os = "linux"))]
    {
        marks.push(("process_start_us", 1.into()));
        marks.push((
            "process_boot_session",
            uuid::Uuid::from_u128(0x1848).to_string().into(),
        ));
    }
    marks
}
