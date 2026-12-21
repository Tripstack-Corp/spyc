//! What the spyc a `^d` or a `:detach` starts in a session's own jar is
//! handed: its command line and its environment.

use super::{HANDED_OVER_BY, HANDED_OVER_SESSION};
use crate::ui::color_depth::handed_on_env;

/// The command line of the spyc a `^d` or a `:detach` starts in a session's
/// own jar: the binary installed, handed a debug build's knobs
/// (`spyc_jar::knobs`), told this spyc's pid, whose jars it waits for, and
/// the id of the save it restores when there is one.
pub(in crate::app) fn handover_argv(exe: &std::path::Path, saved: Option<u64>) -> Vec<String> {
    let mut argv = vec![exe.display().to_string()];
    argv.extend(spyc_jar::knobs::spyc_args());
    argv.extend([HANDED_OVER_BY.to_string(), std::process::id().to_string()]);
    if let Some(saved) = saved {
        argv.extend([HANDED_OVER_SESSION.to_string(), saved.to_string()]);
    }
    argv
}

/// The variables the spyc a `^d` or a `:detach` starts in a session's own
/// jar is given: the depth this one draws in (`handed_on_env`), and this
/// spyc's pid and instance (`pane::jar::HANDED_OVER_INSTANCE`), so that spyc
/// knows this one's jars by both (owner ruling 88).
pub(in crate::app) fn handover_env(
    depth: crate::ui::color_depth::ColorDepth,
) -> Vec<(&'static str, String)> {
    handed_on_env(depth)
        .into_iter()
        .map(|(k, v)| (k, v.to_string()))
        .chain([(
            crate::pane::jar::HANDED_OVER_INSTANCE,
            crate::pane::jar::handing_over(),
        )])
        .collect()
}
