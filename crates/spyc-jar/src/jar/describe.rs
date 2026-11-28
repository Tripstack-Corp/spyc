//! What a jar says about itself (R31): its identity, its program, its owner,
//! its log, for `spyc --jars` and a spyc looking for its jars.

use super::Shared;

/// R31: what this jar is, for `spyc --jars` and a spyc looking for its jars.
///
/// What the file system says (the jar's own path and its build) is read
/// before the state's lock, and once: a file system that hangs, a network
/// home directory's, must not stop the jar under that lock (review finding
/// B8).
pub(super) fn describe(shared: &Shared) -> Vec<(String, String)> {
    let (jar, build) = from_the_file_system(shared);
    let st = shared.lock();
    let id = shared
        .cfg
        .socket
        .file_stem()
        .map_or_else(String::new, |s| s.to_string_lossy().into_owned());
    let mut f = vec![
        ("id", id),
        ("instance", format!("{:016x}", shared.cfg.instance)),
        ("created", shared.cfg.created.to_string()),
        ("jar", jar),
        ("build", build),
        ("commit", crate::cli::commit().to_string()),
        ("pid", std::process::id().to_string()),
        ("program", shared.cfg.argv.join(" ")),
        ("program_pid", shared.child_pid().to_string()),
        (
            "cwd",
            shared
                .cfg
                .cwd
                .as_ref()
                .map_or_else(String::new, |p| p.display().to_string()),
        ),
        ("size", format!("{}x{}", st.rows, st.cols)),
        (
            "overflow",
            if shared.cfg.blocks_when_full() {
                "block"
            } else {
                "drop"
            }
            .into(),
        ),
        ("linger", linger(shared)),
        (
            "record",
            crate::record::path(&shared.cfg.socket)
                .display()
                .to_string(),
        ),
        ("exit_linger", exit_linger(shared)),
        (
            "owner",
            if st.owner.is_some() {
                "connected".into()
            } else {
                st.ownerless_since.map_or_else(
                    || "none".into(),
                    |t| format!("none for {} s", t.elapsed().as_secs()),
                )
            },
        ),
        (
            "owner_pid",
            st.owner
                .and_then(|id| shared.conns().get(&id).map(|c| c.peer_pid))
                .filter(|p| *p != 0)
                .map_or_else(String::new, |p| p.to_string()),
        ),
        (
            "log",
            format!(
                "{} of {} bytes held, {} printed, from {}",
                st.log.held, st.log.cap, st.log.head, st.log.base
            ),
        ),
        (
            "snapshots",
            st.snapshots
                .iter()
                .map(|s| format!("{}@{}", s.format, s.offset))
                .collect::<Vec<_>>()
                .join(" "),
        ),
    ];
    if let Some((code, signaled)) = st.exit {
        f.push((
            "exit",
            if signaled {
                format!("signal {code}")
            } else {
                code.to_string()
            },
        ));
    }
    let mut f: Vec<(String, String)> = f.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
    f.extend(st.info.iter().cloned());
    f
}

/// The `jar` and `build` fields: this image's version and path, and its
/// build. Fixed for the process, so read once.
fn from_the_file_system(shared: &Shared) -> (String, String) {
    static READ: std::sync::OnceLock<(String, String)> = std::sync::OnceLock::new();
    READ.get_or_init(|| {
        // About to ask the file system.
        crate::pause::at("describe-reads");
        let image = crate::upgrade::own_image();
        (
            format!("{} {}", crate::PACKAGE_VERSION, image.display()),
            crate::store::build_of(&image, &crate::upgrade::copies_dir(shared)),
        )
    })
    .clone()
}

/// How long the program runs on with no owner (R32a).
fn linger(shared: &Shared) -> String {
    shared.cfg.linger.map_or_else(
        || "until an owner returns".into(),
        |d| format!("{} ms", d.as_millis()),
    )
}

/// How long the program's output and exit are kept, once it has ended,
/// for an owner that isn't there.
fn exit_linger(shared: &Shared) -> String {
    if shared.cfg.linger_after_exit == crate::cli::UNTIL_READ {
        "until read".into()
    } else {
        format!("{} ms", shared.cfg.linger_after_exit.as_millis())
    }
}
