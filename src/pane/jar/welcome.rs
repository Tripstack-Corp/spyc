//! Why a new jar's start failed before the jar welcomed spyc (#1473): a jar
//! that ended after spyc's hello reached it may have started the tab's
//! program, so its tab reads `jar lost`; one that ended before, that says, or
//! shows by its exit, that it couldn't start the program (#2698), or that
//! doesn't speak this wire version, started nothing. A session's start whose
//! own jar exited says so here too, in the same words (#1742).

use super::NoUsableJar;

/// A new jar that ended after spyc's hello reached it, before it welcomed
/// spyc: it may have started the tab's program, so its tab reads
/// `jar lost`, never that nothing was started. Its exit status, once
/// collected: its connection closing after the hello counts as its end, and
/// can come first.
#[derive(Debug)]
pub struct Unwelcomed(pub Option<std::process::ExitStatus>);

impl std::fmt::Display for Unwelcomed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let status = self.0.map_or_else(String::new, |s| format!(" ({s})"));
        write!(
            f,
            "the tab's jar ended before it was ready{status}, with any program it had started"
        )
    }
}

/// Whether `e`, from a start's wait for its welcome, is the jar's connection
/// closing after the hello was sent: a read that met its end. A connect that
/// never reached the jar (no hello sent) and a refusal are neither.
pub(super) fn closed_after_hello(e: &anyhow::Error) -> bool {
    e.downcast_ref::<spyc_jar::client::Refusal>().is_none()
        && e.chain().any(|cause| {
            cause.downcast_ref::<std::io::Error>().is_some_and(|io| {
                matches!(
                    io.kind(),
                    std::io::ErrorKind::UnexpectedEof
                        | std::io::ErrorKind::ConnectionReset
                        | std::io::ErrorKind::BrokenPipe
                )
            })
        })
}

impl std::error::Error for Unwelcomed {}

/// Why a start that asked its jar at `socket` for the program failed, from
/// `e`, what its wait for the welcome met, and `ended`, the jar's exit where
/// it has been collected.
pub(super) fn why_unwelcomed(
    e: anyhow::Error,
    ended: Option<std::process::ExitStatus>,
    socket: &std::path::Path,
) -> anyhow::Error {
    match ended {
        // Its own word, whether or not its exit has been collected yet.
        _ if start_refused(&e) => e,
        Some(status) if status.code() == Some(spyc_jar::cli::WIRE_NOT_SERVED) => jar_ended(status),
        // Past its hello, the jar may have started the program; its
        // connection closing then is its end, whether or not its exit has
        // been collected yet.
        Some(status) => Unwelcomed(Some(status)).into(),
        None if e.is::<super::start_mark::NotAsked>() => e,
        // Its owner's to end, for the start to see to (`taken_first`).
        None if owned(&e) => e,
        None if closed_after_hello(&e) => Unwelcomed(None).into(),
        None => unwelcomed_after(&e, socket),
    }
}

/// Whether `e`, from a start's wait for its welcome, is its jar's own word
/// that it couldn't start the program: the OS made no process for it, so
/// nothing ran. By the reason alone, which an owner is given for nothing else
/// (`a_jar_refuses_an_owner_unspecified_only_where_its_program_didnt_start`); a
/// refusal for any other, one spyc doesn't know among them, says no such thing.
pub(super) fn start_refused(e: &anyhow::Error) -> bool {
    e.downcast_ref::<spyc_jar::client::Refusal>()
        .is_some_and(|r| r.reason == spyc_jar::proto::reason::UNSPECIFIED)
}

/// Whether `e` is the jar's word that it has an owner already.
pub(super) fn owned(e: &anyhow::Error) -> bool {
    e.downcast_ref::<spyc_jar::client::Refusal>()
        .is_some_and(|r| r.reason == spyc_jar::proto::reason::OWNER_PRESENT)
}

/// What a tab says of the start in `cwd` that failed with `e`: of one its jar
/// refused ([`start_refused`]), that its directory isn't there, when it isn't,
/// else the jar's words. Any other says it as it is.
pub(super) fn said_of_start(e: anyhow::Error, cwd: &std::path::Path) -> anyhow::Error {
    if !start_refused(&e) {
        return e;
    }
    if matches!(cwd.try_exists(), Ok(false)) {
        let cwd = spyc_jar::clean::shown_path(&cwd.to_string_lossy(), CWD_AT_MOST);
        return anyhow::anyhow!(
            "this tab's program didn't start: its directory, {cwd}, isn't there"
        );
    }
    e.context("this tab's jar has no program")
}

/// The most columns of a directory's path a tab shows.
const CWD_AT_MOST: usize = 200;

/// Why a new jar's start failed once its socket was there, other than by
/// its connection closing: the jar may have started the tab's program by
/// then (#1792), so it is [`Unwelcomed`], what went wrong kept beside it.
pub(super) fn unwelcomed_after(e: &anyhow::Error, socket: &std::path::Path) -> anyhow::Error {
    anyhow::Error::new(Unwelcomed(None))
        .context(format!("start a jar at {}: {e:#}", socket.display()))
}

/// Why the start of a tab's jar, the program at `binary`, made no jar, from
/// `e`: a program that isn't there or may not be run is no usable jar.
pub(super) fn no_jar_started(e: anyhow::Error, binary: &std::path::Path) -> anyhow::Error {
    if crate::pane::earlier::refused(&e).is_some() {
        return e;
    }
    let why = format!("the tab's jar, {}, didn't start", binary.display());
    if let Some(io) = e.downcast_ref::<std::io::Error>()
        && matches!(
            io.kind(),
            std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
        )
    {
        return NoUsableJar(format!("{why}: {io}")).into();
    }
    e.context(why)
}

/// Why a tab's jar that ended with `status` before it welcomed spyc failed
/// the tab: one that doesn't speak this wire version is no usable jar.
pub(super) fn jar_ended(status: std::process::ExitStatus) -> anyhow::Error {
    if status.code() == Some(spyc_jar::cli::WIRE_NOT_SERVED) {
        let why = format!("the tab's jar {}", wire_not_spoken());
        return NoUsableJar(why).into();
    }
    anyhow::anyhow!("the tab's jar ended before it answered: {status}")
}

/// Whether the end with `status` of a jar this start began, which has welcomed
/// no owner, shows that it ran nothing (#2698): a jar ends so where its own
/// start fails, as with no thread for it, before it takes a connection, and
/// where its program's start made no process
/// (`a_jar_ends_with_a_failure_only_where_its_program_didnt_start`).
pub(super) fn ran_nothing(status: std::process::ExitStatus) -> bool {
    status.code() == Some(1)
}

/// What a jar that exits [`spyc_jar::cli::WIRE_NOT_SERVED`] is, in the words
/// a tab's start and a session's both use.
pub(super) fn wire_not_spoken() -> String {
    format!("doesn't speak wire version {}", spyc_jar::proto::VERSION)
}

/// What to do about a jar that can't be used, as a tab's start
/// ([`NoUsableJar`]) and a session's whose jar exits
/// [`spyc_jar::cli::WIRE_NOT_SERVED`] both say.
pub(super) const CHECK_INSTALL: &str = "Check spyc's installation: spyc-jar belongs beside spyc";

/// A session's start whose own jar exited, as `status` says, and why, as
/// `said`: one that doesn't speak this wire version is named so, with
/// [`CHECK_INSTALL`].
pub(super) fn didnt_start(
    name: &str,
    status: std::process::ExitStatus,
    said: Option<String>,
) -> anyhow::Error {
    let why = said.map_or_else(String::new, |said| format!(": {said}"));
    if status.code() == Some(spyc_jar::cli::WIRE_NOT_SERVED) {
        let wire = wire_not_spoken();
        return anyhow::anyhow!(
            "{name}'s jar didn't start: it {wire} ({status}){why}. {CHECK_INSTALL}"
        );
    }
    anyhow::anyhow!("{name}'s jar didn't start: it exited ({status}){why}")
}

#[cfg(test)]
mod tests {
    /// Of a start its jar refused, only one whose directory has gone is said
    /// to have none: any other says the jar's own words.
    #[test]
    fn a_refused_start_blames_its_directory_only_when_it_has_gone() {
        let dir = tempfile::tempdir().unwrap();
        let said = |cwd: &std::path::Path| {
            let refusal = spyc_jar::client::Refusal {
                reason: spyc_jar::proto::reason::UNSPECIFIED,
                why: "the program didn't start: no process to spare".into(),
            };
            format!("{:#}", super::said_of_start(refusal.into(), cwd))
        };
        let there = said(dir.path());
        assert!(there.contains("no process to spare"), "{there}");
        assert!(!there.contains("isn't there"), "{there}");
        let gone = said(&dir.path().join("gone"));
        assert!(gone.ends_with("/gone, isn't there"), "{gone}");
    }
}
