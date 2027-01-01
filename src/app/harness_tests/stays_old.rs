//! What a value on the screen shows once it has changed, no key pressed: a
//! frame is drawn because something asked for it, or not at all (#2795).

use std::path::Path;
use std::sync::mpsc::Receiver;
use std::time::Duration;

use super::*;
use crate::app::test_harness::wait_for;

/// An app's loop as it runs at rest: a pass for each message and for each timer
/// that is due, never one more, and a frame only when a pass asked for one.
pub(super) struct Resting<'a> {
    pub(super) app: &'a mut App,
    pub(super) ctx: RunCtx,
    messages: Receiver<Message>,
    /// The last frame, a row a line.
    pub(super) shown: String,
}

impl<'a> Resting<'a> {
    /// `app`'s loop, its first frame drawn, on a terminal wide enough to cut
    /// nothing off.
    pub(super) fn new(app: &'a mut App) -> Self {
        let (tx, messages) = std::sync::mpsc::channel();
        // For what was started before.
        let _ = app.runtime.loop_wake.set(tx.clone());
        app.runtime.pane_wake_tx = Some(tx);
        app.view.term_size = (250, 40);
        super::process_cwd::stay_in_the_crate(app);
        let mut resting = Self {
            app,
            ctx: RunCtx::for_test(),
            messages,
            shown: String::new(),
        };
        resting.ctx.draw.mark(3);
        resting.pass();
        resting
    }

    fn pass(&mut self) {
        super::claude_home::tick(self.app, &mut self.ctx);
        if !self.ctx.draw.is_dirty() {
            return;
        }
        let buf = super::clicks::drawn(self.app);
        let _ = std::mem::take(&mut self.ctx.draw);
        let row = |y| (0..buf.area.width).map(move |x| (x, y));
        let rows = (0..buf.area.height).map(|y| row(y).map(|at| buf[at].symbol()).collect());
        self.shown = rows.collect::<Vec<String>>().join("\n");
    }

    /// Wait as the loop does for what is next, and go through it: whether
    /// anything came.
    pub(super) fn step(&mut self) -> bool {
        const LOOK: Duration = Duration::from_millis(20);
        let left = self.ctx.scheduler.next().map(wait_for);
        let goes = match self.messages.recv_timeout(left.unwrap_or(LOOK).min(LOOK)) {
            Ok(_) => true,
            // Waited out: a timer that was due by then is.
            Err(_) => left.is_some_and(|left| left <= LOOK),
        };
        while self.messages.try_recv().is_ok() {}
        if goes {
            self.pass();
        }
        goes
    }

    /// Run until a frame shows `text`.
    pub(super) fn until_shown(&mut self, text: &str) {
        let mut patience = crate::patience::Patience::new(format!("a frame with {text:?}"));
        while !self.shown.contains(text) {
            self.step();
            patience.tick(|| self.shown.clone());
        }
    }

    fn types(&mut self, keys: &[u8]) {
        let tabs = self.app.runtime.project_mut().pane_tabs.as_mut();
        tabs.unwrap().active_mut().send_bytes(keys).unwrap();
    }
}

/// A tab whose program goes from folder to folder, one for each line it reads,
/// and prints a word once it is there. The folders are named in a script, so
/// only the tab's own line can show one.
fn a_wanderer(app: &mut App, dir: &Path) {
    let start = dir.join("listed/start");
    for folder in ["kohlrabi", "salsify"] {
        std::fs::create_dir_all(start.join(folder)).unwrap();
    }
    super::jar_start::script(
        &start,
        "go",
        "echo ready\nread x\ncd kohlrabi\necho first\nread x\ncd ../salsify\necho second\n\
         exec tail -f /dev/null\n",
    );
    app.open_tab_outside_a_jar("./go", &start);
}

/// The folder a `cd` led to is on the tab's line with no key pressed, one that
/// came at once after another `cd` too: the look it needs waits its turn and
/// isn't dropped.
#[test]
fn the_folder_a_cd_led_to_is_shown_without_a_key() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let mut app = App::test_app(dir.clone());
        a_wanderer(&mut app, &dir);
        let mut resting = Resting::new(&mut app);
        resting.until_shown("ready");
        resting.types(b"\r");
        resting.until_shown("start/kohlrabi");
        resting.types(b"\r");
        resting.until_shown("start/salsify");
    });
}
