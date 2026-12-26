//! The `/resume <sid>` keystrokes a restored Claude tab is sent: when each
//! goes, and whether the prompt was submitted.

/// Three-phase scheduling for the `/resume <sid>` keystroke injection
/// that session restore uses to recover a Claude conversation. Each
/// variant carries the time the next write should fire so the App
/// event loop can drain pending sends each tick without per-tab
/// timers.
pub enum PendingResumeSend {
    /// Initial state right after spawn: wait for Claude's banner to
    /// finish rendering before typing anything. When the deadline
    /// passes we write `/resume <sid>` (no Enter) and transition to
    /// [`Self::Enter`].
    Text {
        sid: String,
        after: std::time::Instant,
    },
    /// Text written. After a short delay, send `\r` to submit — splitting the
    /// write avoids the race where Claude's TUI drops a `\r` sent together with
    /// text mid-render.
    Enter {
        sid: String,
        after: std::time::Instant,
    },
    /// Enter written, but Claude's TUI can drop a `\r` that lands during its
    /// async startup (component remounts). No fixed delay wins that race, so at
    /// the deadline we scan the pane tail for the still-typed `/resume <sid>`
    /// and re-send `\r` while it's visible. Safe to retry: once the prompt
    /// submits the sid leaves the screen. Gives up after `retries_left` attempts.
    Verify {
        sid: String,
        after: std::time::Instant,
        retries_left: u8,
    },
}

/// True when `/resume <sid>` is still unsubmitted — the sid is visible in the
/// screen tail (Claude clears the input line on submit). A hard wrap mid-sid
/// could miss the match, which just means no retry.
pub fn resume_still_unsubmitted(tail_lines: &[String], sid: &str) -> bool {
    tail_lines.iter().any(|l| l.contains(sid))
}

impl super::TabEntry {
    /// Whether its Claude is still to be typed the `/resume` that puts it in
    /// the conversation the tab names, which whoever took the program over
    /// wouldn't type. Each send goes at its time whatever Claude does, so this
    /// ends. A stand-in with a jar's socket stands for a program that runs
    /// already, which is typed nothing.
    pub fn awaits_its_conversation(&self) -> bool {
        let unsent = matches!(
            self.info.pending_resume_send,
            Some(PendingResumeSend::Text { .. } | PendingResumeSend::Enter { .. })
        );
        let taken_back = self.pane.starting() && self.pane.jar_socket().is_some();
        unsent && !taken_back && !self.pane.is_closed() && !self.waits_for_its_host()
    }
}

#[cfg(test)]
mod resume_verify_tests {
    use super::resume_still_unsubmitted;

    const SID: &str = "6b52fc7f-22f3-45e5-a3cd-32df70953197";

    fn lines(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn detects_unsubmitted_prompt() {
        let tail = lines(&[
            "  You've used 79% of your usage credits",
            "",
            &format!("> /resume {SID}"),
            "",
            "  -- INSERT --",
        ]);
        assert!(resume_still_unsubmitted(&tail, SID));
    }

    #[test]
    fn clear_prompt_means_submitted() {
        // After submit the input line clears and the transcript
        // renders — the sid is gone from the tail.
        let tail = lines(&["  Resuming conversation…", "", "> ", "  -- INSERT --"]);
        assert!(!resume_still_unsubmitted(&tail, SID));
    }

    #[test]
    fn autocomplete_popup_without_sid_does_not_match() {
        // The slash-command popup shows "/resume" but never the sid;
        // only the input line carries it.
        let tail = lines(&["> /res", "  /resume  Resume a conversation"]);
        assert!(!resume_still_unsubmitted(&tail, SID));
    }
}
