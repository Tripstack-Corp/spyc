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
pub fn ended_pid() -> u32 {
    use crate::fork_lock::Fork as _;
    let mut child = std::process::Command::new("true")
        .fork_spawn()
        .expect("start `true`");
    child.wait().expect("reap `true`");
    child.id()
}

/// Save session `id`, going by `name`, with one project at `dir`, as a spyc
/// on another process table saved it while it ran, in the test's state root;
/// the file's path. Written as JSON, whatever fields this build reads.
pub fn save(id: u64, name: &str, dir: &Path) -> PathBuf {
    save_with(id, name, dir, Vec::new())
}

/// [`save`], its project holding `tabs`.
pub fn save_with(id: u64, name: &str, dir: &Path, tabs: Vec<super::SavedTab>) -> PathBuf {
    write(id, name, dir, tabs, Some(marks(false)))
}

/// [`save_with`], as this container saved it before a restart: a boot and
/// a pid namespace that aren't this one's, and no machine id to tell the
/// container by, so it reads as another table's.
pub fn save_before_a_restart(
    id: u64,
    name: &str,
    dir: &Path,
    tabs: Vec<super::SavedTab>,
) -> PathBuf {
    write(id, name, dir, tabs, Some(marks(true)))
}

/// The host [`save_here`]'s records name.
pub const HERE: &str = "here-1997";

/// Save session `id`, going by `name`, with one project at `dir` holding
/// `tabs`, as a spyc on this process table saved it, on [`HERE`]: its pid
/// ended until a test names another (#1997).
pub fn save_here(id: u64, name: &str, dir: &Path, tabs: Vec<super::SavedTab>) -> PathBuf {
    let here = crate::proc_group::table::here();
    let boot = here.boot.expect("premise: this table reads");
    let mut marks: Vec<(&'static str, serde_json::Value)> = vec![
        ("process_host", HERE.into()),
        ("process_boot", boot.to_string().into()),
    ];
    if let Some(pid_ns) = here.pid_ns {
        marks.push(("process_pid_ns", pid_ns.into()));
    }
    write(id, name, dir, tabs, Some(marks))
}

/// Save session `id` as a 3.0 spyc before #1848 saved it, today's form
/// with nothing of where it ran: one that ran until it went (its pid ended), or that
/// `released` it to the spyc after it, as a handover does (no pid).
pub fn save_older(
    id: u64,
    name: &str,
    dir: &Path,
    tabs: Vec<super::SavedTab>,
    released: bool,
) -> PathBuf {
    let path = write(id, name, dir, tabs, None);
    if released {
        let mut json: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).expect("read the session"))
                .expect("a manifest is JSON");
        let fields = json.as_object_mut().expect("a manifest is an object");
        fields.remove("pid");
        fields.remove("process_started");
        std::fs::write(
            &path,
            serde_json::to_vec_pretty(&json).expect("a manifest is JSON"),
        )
        .expect("save the session");
    }
    path
}

/// Write session `id` with one project at `dir` holding `tabs`, its spyc's
/// pid ended, and `marks` of where it ran, or none of this build's.
fn write(
    id: u64,
    name: &str,
    dir: &Path,
    tabs: Vec<super::SavedTab>,
    marks: Option<Vec<(&'static str, serde_json::Value)>>,
) -> PathBuf {
    let mut manifest =
        super::Manifest::one_project(id, crate::sysinfo::epoch_secs(), name, dir, tabs);
    manifest.projects[0].pane_height_pct = PANE_PCT;
    let mut json = serde_json::to_value(&manifest).expect("a manifest is JSON");
    let fields = json.as_object_mut().expect("a manifest is an object");
    fields.insert("pid".into(), ended_pid().into());
    fields.insert(
        "process_started".into(),
        crate::sysinfo::epoch_secs().saturating_sub(60).into(),
    );
    fields.retain(|key, _| !key.starts_with("process_") || key == "process_started");
    for (key, value) in marks.unwrap_or_default() {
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

/// A tab of the other spyc's running `command` in `dir`, its id `pane_id`
/// and its jar at `socket`, as that spyc saves it.
pub fn tab(command: &str, dir: &Path, pane_id: &str, socket: &Path) -> super::SavedTab {
    super::SavedTab {
        command: command.into(),
        label: command.into(),
        cwd: dir.to_path_buf(),
        agent_kind: super::AgentKind::Other,
        agent_session_id: None,
        agent_session_name: None,
        codex_home: None,
        codex_home_unresolved: false,
        claude_home: None,
        claim_owner: String::new(),
        pane_id: pane_id.into(),
        agent_hint: None,
        unopened: false,
        jar_socket: Some(socket.to_path_buf()),
        live: None,
        jar_process: None,
        jar_program: None,
        program_state: crate::state::sessions::SavedProgramState::WrittenBefore,
        copy_of: None,
        built_by_spyc: false,
        remote: None,
        vim: None,
    }
}

/// A tab of the other spyc's running `command` in `dir`, with no jar.
pub fn plain_tab(command: &str, dir: &Path) -> super::SavedTab {
    super::SavedTab {
        jar_socket: None,
        ..tab(command, dir, "", dir)
    }
}

/// [`plain_tab`], its command one spyc built itself (#1848), which a copy
/// starts.
pub fn built_tab(command: &str, dir: &Path) -> super::SavedTab {
    super::SavedTab {
        built_by_spyc: true,
        ..plain_tab(command, dir)
    }
}

/// A codex tab in `dir` running `command`, on the conversation `session`,
/// with no jar.
pub fn codex_tab(command: &Path, dir: &Path, session: &str) -> super::SavedTab {
    super::SavedTab {
        command: command.display().to_string(),
        label: "codex".into(),
        cwd: dir.to_path_buf(),
        agent_kind: super::AgentKind::Codex,
        agent_session_id: Some(session.into()),
        agent_session_name: None,
        codex_home: Some(dir.join("codex-home")),
        codex_home_unresolved: false,
        claude_home: None,
        claim_owner: String::new(),
        pane_id: String::new(),
        agent_hint: None,
        unopened: false,
        jar_socket: None,
        live: None,
        jar_process: None,
        jar_program: None,
        program_state: crate::state::sessions::SavedProgramState::WrittenBefore,
        copy_of: None,
        built_by_spyc: false,
        remote: None,
        vim: None,
    }
}

/// Keep `token` for the jar at `socket` in the tokens directory `dir`, as the
/// spyc on the other process table keeps its own; the token's path.
pub fn token(dir: &Path, socket: &Path, token: &[u8]) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(dir).expect("make the tokens directory");
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
        .expect("close the tokens directory");
    let name = socket.file_stem().expect("a socket has a name");
    let path = dir.join(name);
    std::fs::write(&path, token).expect("write the token");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
        .expect("close the token");
    let owners = dir
        .parent()
        .expect("the tokens directory has a parent")
        .join("jar-token-owners");
    std::fs::create_dir_all(&owners).expect("make the owners directory");
    let owner: serde_json::Map<String, serde_json::Value> = marks(false)
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect();
    std::fs::write(
        owners.join(name),
        serde_json::to_vec(&owner).expect("an owner is JSON"),
    )
    .expect("write the token's owner");
    path
}

/// What the other spyc's record says of where it ran (`proc_group::table`):
/// its host, and on Linux this kernel's boot, which two containers on one
/// kernel share, with a pid namespace that isn't this one; on macOS a boot
/// session and a machine of its own. `restarted`, a boot that isn't this
/// one's either and no machine id, as a container without one records.
fn marks(restarted: bool) -> Vec<(&'static str, serde_json::Value)> {
    let here = crate::proc_group::table::here();
    let boot = here.boot.expect("premise: this table reads");
    let other = uuid::Uuid::from_u128(boot.as_u128() ^ 0x1848);
    let mut marks: Vec<(&'static str, serde_json::Value)> = vec![("process_host", HOST.into())];
    if restarted {
        marks.push(("process_boot", other.to_string().into()));
        if let Some(pid_ns) = here.pid_ns {
            marks.push(("process_pid_ns", (pid_ns + 1).into()));
        }
    } else if let Some(pid_ns) = here.pid_ns {
        marks.push(("process_boot", boot.to_string().into()));
        marks.push(("process_pid_ns", (pid_ns + 1).into()));
    } else {
        marks.push(("process_boot", other.to_string().into()));
        marks.push(("process_place", "elsewhere-1848-place".into()));
    }
    marks
}

/// Set `key` in the session saved at `path` to `value`, as the other
/// spyc's record may say it.
pub fn set(path: &Path, key: &str, value: serde_json::Value) {
    let mut json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(path).expect("read the session"))
            .expect("a manifest is JSON");
    json.as_object_mut()
        .expect("a manifest is an object")
        .insert(key.into(), value);
    std::fs::write(
        path,
        serde_json::to_vec_pretty(&json).expect("a manifest is JSON"),
    )
    .expect("save the session");
}

/// A host name as a record from another machine may give one: ESC, BEL and
/// U+202E in it, and 5,000 characters long.
pub fn odd_host() -> String {
    format!("\u{1b}[31m\u{7}\u{202e}{}", "x".repeat(5_000))
}

/// [`odd_host`] with a tag character and U+FFF9 in it too, which the one
/// cleaner (#1868) escapes, as a host or a session's name.
pub fn odd_text() -> String {
    format!("\u{e0041}\u{fff9}{}", odd_host())
}

/// `text`, where spyc shows [`odd_host`] or [`odd_text`] to a person
/// (`what`), shows none of its control or format characters raw, and not
/// all of it.
pub fn assert_shown_safely(text: &str, what: &str) {
    assert!(
        !text.chars().any(|c| matches!(
            c,
            '\u{1b}' | '\u{7}' | '\u{202e}' | '\u{e0041}' | '\u{fff9}'
        )),
        "{what} shows the host's control or format characters raw: {text:?}"
    );
    let shown = text.chars().count();
    assert!(
        shown < 1_000,
        "{what} shows all {shown} characters of the host: {}…",
        text.chars().take(200).collect::<String>()
    );
}

/// Where the spyc that keeps the token for the jar at `socket` in the tokens
/// directory `dir` ran, as the token's owner record says.
pub fn token_owner(dir: &Path, socket: &Path) -> Option<crate::proc_group::table::Whereabouts> {
    use crate::proc_group::table::{self, Table};
    let owner = dir
        .parent()?
        .join("jar-token-owners")
        .join(socket.file_stem()?);
    let saved: Table = serde_json::from_slice(&std::fs::read(owner).ok()?).ok()?;
    Some(table::judge(&saved, &table::here()))
}

/// [`token`], kept by a spyc on a third machine: neither this one nor the
/// one [`save`] names.
pub fn third_token(dir: &Path, socket: &Path, token: &[u8]) -> PathBuf {
    let path = self::token(dir, socket, token);
    let boot = crate::proc_group::table::here()
        .boot
        .expect("premise: this table reads");
    let third = serde_json::json!({
        "process_host": "third-1848",
        "process_boot": uuid::Uuid::from_u128(boot.as_u128() ^ 0x3333).to_string(),
        "process_place": "third-1848-place",
    });
    std::fs::write(
        owner_path(dir, socket),
        serde_json::to_vec(&third).expect("an owner is JSON"),
    )
    .expect("write the token's owner");
    path
}

/// The owner record kept beside the token for the jar at `socket` in the
/// tokens directory `dir`, as it is on disk.
pub fn owner_record(dir: &Path, socket: &Path) -> Vec<u8> {
    std::fs::read(owner_path(dir, socket)).expect("read the token's owner")
}

fn owner_path(dir: &Path, socket: &Path) -> PathBuf {
    dir.parent()
        .expect("the tokens directory has a parent")
        .join("jar-token-owners")
        .join(socket.file_stem().expect("a socket has a name"))
}

/// A spyc on this process table that took a session over and died before it
/// wrote the record: its pid names no process here.
pub fn dead_taker() -> super::claim::Claimant {
    super::claim::Claimant {
        pid: Some(ended_pid()),
        process_started: crate::proc_group::own_start_secs(),
        table: crate::proc_group::table::here(),
        ..super::claim::Claimant::default()
    }
}

/// A spyc on another process table, on `host`, that claimed a session to
/// take it over `ago` seconds ago: whether it still runs can't be seen from
/// here.
pub fn taker_on(host: &str, ago: u64) -> super::claim::Claimant {
    let mut taker: serde_json::Map<String, serde_json::Value> = marks(false)
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect();
    taker.insert("process_host".to_owned(), host.into());
    taker.insert("pid".to_owned(), 4242.into());
    let at = crate::sysinfo::epoch_secs().saturating_sub(ago);
    taker.insert("claimed_at".to_owned(), at.into());
    serde_json::from_value(taker.into()).expect("a claimant is JSON")
}

/// Leave `taker`'s claim on session `id`'s record as it is now, in the
/// test's state root, as a spyc that took it and stopped before it wrote
/// the record leaves it.
pub fn claim_left(id: u64, taker: &super::claim::Claimant) {
    claim_left_in(id, 0, taker);
}

/// [`claim_left`], in the record's claim `slot`.
pub fn claim_left_in(id: u64, slot: u32, taker: &super::claim::Claimant) {
    let record = super::load_manifests()
        .into_iter()
        .find(|m| m.id == id)
        .expect("the record to claim");
    let claims = super::sessions_dir()
        .expect("a sessions directory")
        .join("claims");
    std::fs::create_dir_all(&claims).expect("make the claims directory");
    std::fs::write(
        claims.join(match slot {
            0 => super::claim::generation(&record),
            n => format!("{}.{n}", super::claim::generation(&record)),
        }),
        serde_json::to_vec(taker).expect("a claimant is JSON"),
    )
    .expect("leave the claim");
}
