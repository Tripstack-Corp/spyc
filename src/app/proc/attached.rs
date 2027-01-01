//! A terminal that attaches to spyc's own jar: set up and looked at with the
//! input reader parked, as a foreground child's return is.
//!
//! None can hold the loop, and so the agents' calls, by not reading (#2212).
//! While what was written before it still waits, it isn't touched: spyc goes on
//! as with none attached, and the writer wakes the loop once it has written
//! all. Set up, it is asked what it has through the writer, for the probe's
//! wait at most. That wait running out is no answer: spyc draws with what
//! every terminal has, and looks again once this one is seen to read.

use super::{ForegroundExec, over_ssh};
use crate::Tui;
use crate::terminal::{Known, Look, reply_strings};

/// How many times a terminal is asked again. Each may hold the loop for the
/// probe's wait, and one may be slower than that every time.
const LOOKS_AGAIN: u8 = 2;

/// The event noted as the terminal leaves spyc's own jar, saying why when
/// it didn't detach.
fn detached_note(why: Option<spyc_jar::state::OwnerLeft>) -> String {
    use spyc_jar::state::OwnerLeft;
    let how = match why {
        Some(OwnerLeft::Silent) => ", silent past the jar's deadline",
        Some(OwnerLeft::Closed) => ", its connection closed",
        Some(OwnerLeft::Detached) | None => "",
    };
    format!("terminal detached{how}: spyc runs on")
}

impl crate::app::App {
    /// A terminal attached to spyc's own jar since the last pass: set it up
    /// and probe it with the input reader parked, then repaint in full. A
    /// terminal that attached and left again before this pass is set up on
    /// the next attach.
    pub(super) fn settle_own_jar(
        &mut self,
        terminal: &mut Tui,
        foreground_exec: &ForegroundExec,
    ) -> bool {
        let settled = self.settle_detach(terminal);
        let Some(jar) = &self.runtime.own_jar else {
            return settled;
        };
        let attached = jar.attached();
        let attaches = jar.attaches();
        let new_client = attached && attaches != self.runtime.attach.seen;
        if new_client {
            // What is typed before its first frame answers no question an
            // earlier terminal showed; one those keys raise, they answer.
            if self.runtime.attach.held_for != attaches {
                self.runtime.attach.held_for = attaches;
                self.hold_question_for_new_terminal();
                self.forget_detach_ask();
            }
            if self.wake_when_written() {
                return settled;
            }
        }
        self.note_terminal(attached, new_client);
        if !new_client {
            return self.ask_terminal_again(foreground_exec) || settled;
        }
        self.runtime.attach.seen = attaches;
        self.follow_attached_agent();
        self.set_up_attached(terminal, foreground_exec);
        true
    }

    /// Note in the log that a terminal is `attached`, or has left. The first
    /// may have attached before spyc heard the jar, so whether one is attached
    /// is what the log follows, as well as each `new_client`.
    fn note_terminal(&mut self, attached: bool, new_client: bool) {
        if attached && (new_client || !self.runtime.terminal_noted) {
            let (cols, rows) = crossterm::terminal::size().unwrap_or_default();
            self.state
                .note_event(&format!("terminal attached, {cols}x{rows}"));
        } else if !attached && self.runtime.terminal_noted {
            let jar = self.runtime.own_jar.as_ref();
            let why = jar.and_then(crate::pane::jar::session::OwnJar::why_left);
            self.state.note_event(&detached_note(why));
            // OSC 9 and 52 would reach no one.
            self.view.is_ssh = over_ssh(false, None, self.view.ssh_at_start);
        }
        self.runtime.terminal_noted = attached;
    }

    /// Set up the terminal that attached, and look at it.
    fn set_up_attached(&mut self, terminal: &mut Tui, foreground_exec: &ForegroundExec) {
        let own_jar = self.runtime.own_jar.as_ref();
        let left = own_jar.and_then(crate::pane::jar::session::OwnJar::follow_terminal);
        let line = self.runtime.attach.line(left);
        let cli = self.view.cli_color;
        let set_up = foreground_exec.with_reader_parked(|| {
            let mut known = crate::terminal::reattach(terminal, cli)?;
            self.take_typed(std::mem::take(&mut known.typed));
            anyhow::Ok(known)
        });
        self.runtime.attach.look = Look::Made;
        self.runtime.attach.looks_left = LOOKS_AGAIN;
        match set_up {
            Ok(known) => {
                self.runtime.attach.look = known.look;
                self.take_known(known);
            }
            Err(e) => self
                .state
                .flash_error(format!("the terminal that attached: {e:#}")),
        }
        // An error is newer than the line, or came while no one was here to see it.
        match line {
            Some(line) if self.state.error_shows() => self.state.note_event(&line),
            Some(line) => self.state.flash_info(line),
            None => {}
        }
        self.mark_own_screen(terminal);
        self.set_shift_esc(crate::terminal::keyboard_enhancement_supported());
        // Read after the probe: its reply came through the client after the
        // client named its terminal.
        let told = self
            .runtime
            .own_jar
            .as_ref()
            .and_then(crate::pane::jar::session::OwnJar::terminal_over_ssh);
        self.view.is_ssh = over_ssh(true, told, self.view.ssh_at_start);
        self.view.last_term_title = None;
        self.view.needs_full_repaint = true;
        // The parked reader heard no change of the window.
        self.follow_window(None);
    }

    /// What a look found is how spyc draws from now on.
    fn take_known(&mut self, known: Known) {
        self.set_picker(known.picker);
        let config = self.state.active_project().config.layout.color_depth;
        let cli = self.view.cli_color;
        self.view.set_colours(known.colours.colours(cli, config));
    }

    /// Ask again a terminal that hadn't answered, once it is seen to read: it
    /// took what had waited for it, or gave an answer late. Whether there is
    /// anything to draw.
    fn ask_terminal_again(&mut self, foreground_exec: &ForegroundExec) -> bool {
        let Look::Unanswered { taken } = self.runtime.attach.look else {
            return false;
        };
        if self.runtime.attach.looks_left == 0
            || !self.has_terminal()
            || (taken && !reply_strings::has_come_late())
            || self.wake_when_written()
        {
            return false;
        }
        self.runtime.attach.looks_left -= 1;
        let cli = self.view.cli_color;
        let known = foreground_exec.with_reader_parked(|| {
            let mut known = crate::terminal::ask_attached(cli, true);
            self.take_typed(std::mem::take(&mut known.typed));
            known
        });
        self.runtime.attach.look = known.look;
        self.set_shift_esc(crate::terminal::keyboard_enhancement_supported());
        if known.look == Look::Made && known.picker.is_some() {
            self.take_known(known);
            self.rebuild_open_image();
            self.view.needs_full_repaint = true;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use ratatui_image::picker::{Picker, ProtocolType};
    use ratatui_image::protocol::Protocol;

    use crate::app::App;
    use crate::app::image_ops::{ImageOrigin, build_view};

    fn picture(width: u32) -> Vec<u8> {
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(width, 1)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        png.into_inner()
    }

    /// An image opened before the terminal had said what it draws, the terminal
    /// since found to speak kitty's protocol, and the image building again.
    fn building_again() -> App {
        let mut app = App::test_app(std::env::temp_dir());
        show(&mut app, 3);
        let mut picker = Picker::halfblocks();
        picker.set_protocol_type(ProtocolType::Kitty);
        app.set_picker(Some(picker));
        app.rebuild_open_image();
        app
    }

    fn show(app: &mut App, width: u32) {
        let encoded = picture(width);
        let (protocol, ext, dims) = build_view(&encoded, &Picker::halfblocks(), 9, 9).unwrap();
        app.view.image_view = Some(crate::app::ImageView {
            protocol,
            encoded: encoded.into(),
            ext,
            dims,
            origin: ImageOrigin::Pending { seq: 0 },
            dark: false,
            flash: None,
        });
    }

    /// Until what the worker built has landed.
    fn landed(app: &mut App) {
        crate::patience::until("the image built", Duration::from_millis(2), || {
            app.apply_image_outcomes()
        });
    }

    #[test]
    fn an_open_image_is_drawn_as_the_terminal_turned_out_to_draw() {
        let mut app = building_again();
        landed(&mut app);
        let view = app.view.image_view.as_ref().expect("still open");
        assert!(matches!(view.protocol, Protocol::Kitty(_)));
        assert!(app.view.needs_full_repaint);
    }

    /// Closed meanwhile, it doesn't come back, nor in another's place.
    #[test]
    fn an_image_closed_as_it_is_built_again_stays_closed() {
        let mut app = building_again();
        app.view.image_view = None;
        landed(&mut app);
        assert!(app.view.image_view.is_none());

        let mut app = building_again();
        show(&mut app, 5);
        landed(&mut app);
        let view = app.view.image_view.as_ref().expect("the other");
        assert_eq!(view.dims, (5, 1));
        assert!(matches!(view.protocol, Protocol::Halfblocks(_)));
    }
}
