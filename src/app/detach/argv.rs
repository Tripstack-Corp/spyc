//! The command line a session's own jar runs spyc by.

/// The flag that tells the spyc a `^d` or a `:detach` starts in a session's
/// own jar which spyc it takes the session from
/// (`pane::jar::take::took_over_from`).
pub const HANDED_OVER_BY: &str = "--handed-over-by";

/// The flag that tells that spyc the id of the save it restores.
pub const HANDED_OVER_SESSION: &str = "--handed-over-session";

/// The command line of the spyc a `^d` or a `:detach` starts in a session's
/// own jar: [`taken_argv`], told this spyc's pid, whose jars it waits for.
pub(in crate::app) fn handover_argv(exe: &std::path::Path, saved: u64) -> Vec<String> {
    let by = [HANDED_OVER_BY.to_string(), std::process::id().to_string()];
    session_argv(exe, by.to_vec(), saved)
}

/// The command line of the spyc `spyc attach` starts in the jar of a session
/// whose spyc went with its terminal: the binary installed, handed a debug
/// build's knobs (`spyc_jar::knobs`), and told the id of the save it restores.
pub fn taken_argv(exe: &std::path::Path, saved: u64) -> Vec<String> {
    session_argv(exe, Vec::new(), saved)
}

fn session_argv(exe: &std::path::Path, by: Vec<String>, saved: u64) -> Vec<String> {
    let mut argv = vec![exe.display().to_string()];
    argv.extend(spyc_jar::knobs::spyc_args());
    argv.extend(by);
    argv.extend([HANDED_OVER_SESSION.to_string(), saved.to_string()]);
    argv
}
