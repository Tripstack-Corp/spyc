//! What waits for spyc's own program on a host says how far that is (#2874): a
//! folder, `F`, `L` or the list of programs there, asked for while `spyc` still
//! follows its jar (`remote::behind`). Each goes on by itself once it is there.
//!
//! A folder is no cooking worker, and wakes the loop once at most while it opens. So
//! this has a clock of its own, which runs only while something may wait.

use std::time::{Duration, Instant};

use super::App;
use crate::app::RunCtx;
use crate::app::scheduler::Deadline;
use crate::remote::{Part, ssh};

/// How often the line says anew how much is there.
const LOOK: Duration = Duration::from_millis(250);

/// The prompt row's line while someone waits for `spyc` on `host`.
fn line(host: &str, part: Part) -> String {
    let megabytes = |bytes: u64| bytes as f64 / 1e6;
    format!(
        "spyc is on its way to {}, {:.1} of {:.1} MB so far; this goes on by itself then (Esc \
         gives up)",
        spyc_jar::clean::shown_name(host),
        megabytes(part.sent),
        megabytes(part.size)
    )
}

impl App {
    /// Whether what the prompt row says of it changed.
    pub(in crate::app) fn settle_spyc_on_its_way(
        &mut self,
        now: Instant,
        ctx: &mut RunCtx,
    ) -> bool {
        ctx.scheduler.disarm(Deadline::SpycOnItsWay);
        let opening = self.state.cur().opening.as_ref();
        // The notice that it is slow to open woke the loop.
        let folder = (opening.filter(|o| o.shown)).and_then(|o| o.want.far.as_ref());
        let waited = if folder.is_some() || self.runtime.cooking.any() {
            ssh::hosts().spyc_waited_for(folder.map(|far| far.host.as_str()))
        } else {
            Ok(None)
        };
        // A worker that cooks has the loop look with each frame of its own clock.
        if folder.is_some() || !matches!(waited, Ok(None)) {
            ctx.scheduler.arm(Deadline::SpycOnItsWay, now + LOOK);
        }
        let Ok(waited) = waited else {
            return false;
        };
        let said = waited.map(|(host, part)| line(&host, part));
        let changed = self.view.spyc_on_its_way != said;
        self.view.spyc_on_its_way = said;
        if changed {
            ctx.draw.mark(3);
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_says_how_far_the_program_is() {
        let part = Part {
            sent: 13_200_000,
            size: 40_289_696,
        };
        assert_eq!(
            line("shop", part),
            "spyc is on its way to shop, 13.2 of 40.3 MB so far; this goes on by itself then (Esc \
             gives up)"
        );
    }
}
