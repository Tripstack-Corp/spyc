//! How the event loop ended: a quit, the input reader's panic or the
//! terminal's loss, told from the error the loop ended with.

/// The error a panic of the input reader ends the loop with. A panic is a
/// crash, not a quit, so spyc then leaves every tab's jar running
/// ([`App::end_loop`](crate::app::App::end_loop)).
#[derive(Debug)]
pub(super) struct ReaderPanicked;

/// An error of the terminal itself, which ends the loop: a read of it failed,
/// or it refused a frame. Its text is the error's own. A closed terminal is a
/// crash, not a quit (#2075), so spyc then leaves every tab's jar running.
#[derive(Debug)]
pub(super) struct TerminalLost(anyhow::Error);

impl std::fmt::Display for TerminalLost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.0, f)
    }
}

impl std::error::Error for TerminalLost {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.0.source()
    }
}

/// `e`, a failed write of a frame, as the terminal's loss.
pub(in crate::app) fn lost_on_write(e: anyhow::Error) -> anyhow::Error {
    TerminalLost(e).into()
}

/// What the input reader ended on, as the loop's error: its panic, or else
/// a read of the terminal that failed, the terminal's loss.
pub(in crate::app) fn reader_error(e: std::io::Error) -> anyhow::Error {
    let panicked = e
        .get_ref()
        .is_some_and(<dyn std::error::Error + Send + Sync>::is::<ReaderPanicked>);
    if panicked {
        e.into()
    } else {
        TerminalLost(e.into()).into()
    }
}

/// How the loop ended, for what becomes of the tabs' programs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum Ending {
    /// A quit, or an error of spyc's own: every tab's program is ended.
    Quit,
    /// The input reader panicked: a crash, every jar left running.
    ReaderPanicked,
    /// The terminal was lost, closed or hung up: a crash, every jar left
    /// running.
    TerminalLost,
}

/// How the loop that ended with `result` ended.
pub(in crate::app) fn ending(result: &anyhow::Result<()>) -> Ending {
    let Err(e) = result else {
        return Ending::Quit;
    };
    if reader_panicked(result) {
        Ending::ReaderPanicked
    } else if e.downcast_ref::<TerminalLost>().is_some() {
        Ending::TerminalLost
    } else {
        Ending::Quit
    }
}

impl std::fmt::Display for ReaderPanicked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the input reader panicked")
    }
}

impl std::error::Error for ReaderPanicked {}

/// Whether the loop ended on the input reader's panic rather than a read
/// error or a quit.
pub(super) fn reader_panicked(result: &anyhow::Result<()>) -> bool {
    result
        .as_ref()
        .err()
        .and_then(|e| e.downcast_ref::<std::io::Error>())
        .and_then(std::io::Error::get_ref)
        .is_some_and(<dyn std::error::Error + Send + Sync>::is::<ReaderPanicked>)
}
