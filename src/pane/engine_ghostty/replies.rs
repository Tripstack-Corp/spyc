//! The pane's answers to the child's terminal queries (#486).
//!
//! libghostty-vt answers a query by calling `write_pty` from inside
//! `ghostty_terminal_vt_write`, with the pane's engine lock held. The callback
//! only buffers: the parser worker takes the buffer once the write returns and
//! queues it on the pty's input writer, so nothing here touches the pty.
//!
//! Only answers true of spyc's pane are sent; see [`answered`] for the ones
//! libghostty-vt could give that would not be.
//!
//! The same sink buffers what the program says about itself: its status
//! reports (OSC 7501, #927) and the shell's prompt starts (OSC 133), which the
//! loop takes as `ProgramEvent`s when it drains the pane.

use std::os::raw::c_void;

use spyc_vt_sys::ffi::{
    self, GhosttyDeviceAttributes, GhosttyDeviceAttributesPrimary,
    GhosttyDeviceAttributesSecondary, GhosttyDeviceAttributesTertiary, GhosttyProgramStatusKind,
    GhosttyProgramStatusState, GhosttySemanticPromptKind, GhosttyString,
    GhosttyTerminalOption as Opt, GhosttyTerminalProgramStatus, GhosttyTerminalSemanticPrompt,
};

use crate::pane::engine::{BlockedOn, ProgramEvent, ProgramState, ProgramStatus};

/// The most reply bytes one `process` may leave pending, so a child flooding
/// queries can't grow the buffer without limit.
const MAX_PENDING: usize = 64 * 1024;

/// The most program events kept between drains. A program flooding reports
/// loses its oldest: only the latest per record matters.
const MAX_EVENTS: usize = 256;

/// The longest record id or app name kept, in bytes; a longer one is cut at a
/// character boundary.
const MAX_NAME: usize = 256;

/// XTVERSION's name. Not `ghostty` or `kitty`: children key image support off
/// those names, and spyc draws no images.
const XTVERSION: &str = concat!("spyc ", env!("CARGO_PKG_VERSION"));

/// Replies buffered by `write_pty`, waiting for the parser worker.
#[derive(Default)]
pub(super) struct Sink {
    buf: Vec<u8>,
    events: std::collections::VecDeque<ProgramEvent>,
}

impl Sink {
    pub(super) fn take(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.buf)
    }

    pub(super) fn take_events(&mut self) -> Vec<ProgramEvent> {
        self.events.drain(..).collect()
    }

    pub(super) fn has_events(&self) -> bool {
        !self.events.is_empty()
    }

    fn push_event(&mut self, event: ProgramEvent) {
        if self.events.len() == MAX_EVENTS {
            self.events.pop_front();
        }
        self.events.push_back(event);
    }
}

/// Whether spyc sends a reply libghostty-vt produced. An allowlist, so an answer
/// a pin bump teaches the engine stays unsent until someone judges it here.
///
/// The kitty keyboard flags are answered: spyc encodes a key by them for the
/// program that pushed them (#1176).
///
/// Left out on purpose: XTGETTCAP (answered from Ghostty's terminfo, which
/// advertises OSC 52 clipboard spyc lacks), colour reports (Ghostty's palette, not the host's),
/// size reports (spyc's cell pixel size is a placeholder), and DA3
/// (libghostty-vt answers it, but the Ghostty app leaves it unanswered).
pub(super) fn answered(reply: &[u8]) -> bool {
    if let Some(body) = reply.strip_prefix(b"\x1b[") {
        return match body.split_last() {
            // DECRPM, the answer to DECRQM.
            Some((b'y', rest)) => rest.ends_with(b"$"),
            // Cursor position.
            Some((b'R', rest)) => rest.iter().all(|b| b.is_ascii_digit() || *b == b';'),
            // Primary and secondary device attributes.
            Some((b'c', rest)) => matches!(rest.first(), Some(b'?' | b'>')),
            // Operating status; the other `n` reports are colour scheme and visibility.
            Some((b'n', rest)) => rest == b"0",
            // The kitty keyboard flags in force (`CSI ? flags u`).
            Some((b'u', rest)) => rest.split_first().is_some_and(|(q, digits)| {
                *q == b'?' && !digits.is_empty() && digits.iter().all(u8::is_ascii_digit)
            }),
            _ => false,
        };
    }
    // XTVERSION, DECRQSS, and the answer to a program status support query
    // (OSC 7501): spyc keeps the reports it accepts (#927).
    reply.starts_with(b"\x1bP>|")
        || reply.starts_with(b"\x1bP1$r")
        || reply.starts_with(b"\x1bP0$r")
        || reply.starts_with(b"\x1b]7501;?")
}

/// `reply`, or for a cursor in columns 3 and 5 of the first line the same place
/// with a zero ahead of the line's number: plain, `ESC [ 1 ; 5 R` begins as a key
/// with a modifier does.
// SPYC-TRAP(cursor-report-no-key): without the zero busybox's `ash` takes what is
// typed within 50 ms behind the report, up to ten characters, for the rest of a
// key, and runs what is left of the line.
fn no_key(reply: &[u8]) -> std::borrow::Cow<'_, [u8]> {
    match reply {
        [0x1b, b'[', b'1', b';', col @ (b'3' | b'5'), b'R'] => {
            vec![0x1b, b'[', b'0', b'1', b';', *col, b'R'].into()
        }
        _ => reply.into(),
    }
}

/// Point `t`'s replies at `sink`, and switch off the image protocols spyc can't
/// draw, so the engine doesn't claim them by answering their queries.
pub(super) fn install(t: ffi::GhosttyTerminal, sink: *mut Sink) {
    let no_images: u64 = 0;
    let no_glyphs = false;
    // SAFETY: `t` is live, and each value has its option's input type: `sink`
    // outlives the terminal (`Drop` frees it last), each callback matches its
    // typedef, and the two limits are read during the call.
    unsafe {
        ffi::ghostty_terminal_set(
            t,
            Opt::GHOSTTY_TERMINAL_OPT_USERDATA,
            sink.cast_const().cast(),
        );
        ffi::ghostty_terminal_set(
            t,
            Opt::GHOSTTY_TERMINAL_OPT_WRITE_PTY,
            write_pty as *const c_void,
        );
        ffi::ghostty_terminal_set(
            t,
            Opt::GHOSTTY_TERMINAL_OPT_XTVERSION,
            xtversion as *const c_void,
        );
        ffi::ghostty_terminal_set(
            t,
            Opt::GHOSTTY_TERMINAL_OPT_DEVICE_ATTRIBUTES,
            device_attributes as *const c_void,
        );
        ffi::ghostty_terminal_set(
            t,
            Opt::GHOSTTY_TERMINAL_OPT_PROGRAM_STATUS,
            program_status as *const c_void,
        );
        ffi::ghostty_terminal_set(
            t,
            Opt::GHOSTTY_TERMINAL_OPT_SEMANTIC_PROMPT,
            semantic_prompt as *const c_void,
        );
        ffi::ghostty_terminal_set(
            t,
            Opt::GHOSTTY_TERMINAL_OPT_KITTY_IMAGE_STORAGE_LIMIT,
            (&raw const no_images).cast(),
        );
        ffi::ghostty_terminal_set(
            t,
            Opt::GHOSTTY_TERMINAL_OPT_GLYPH_PROTOCOL,
            (&raw const no_glyphs).cast(),
        );
    }
}

// `ghostty_terminal_set` takes each callback as a `void*`, which checks no
// signature, so these hold every callback to its generated typedef: a pin
// whose callback changes shape fails the build instead of the call.
const _: ffi::GhosttyTerminalWritePtyFn = Some(write_pty);
const _: ffi::GhosttyTerminalXtversionFn = Some(xtversion);
const _: ffi::GhosttyTerminalDeviceAttributesFn = Some(device_attributes);
const _: ffi::GhosttyTerminalProgramStatusFn = Some(program_status);
const _: ffi::GhosttyTerminalSemanticPromptFn = Some(semantic_prompt);

unsafe extern "C" fn write_pty(
    _t: ffi::GhosttyTerminal,
    userdata: *mut c_void,
    data: *const u8,
    len: usize,
) {
    if data.is_null() || len == 0 {
        return;
    }
    // SAFETY: `userdata` is the engine's `Sink`, alive as long as the terminal.
    // libghostty-vt calls this only inside `vt_write`, which runs under
    // `&mut GhosttyEngine`, so nothing else holds a reference to the sink.
    let sink = unsafe { &mut *userdata.cast::<Sink>() };
    // SAFETY: libghostty-vt passes `len` readable bytes at `data`, non-null
    // as checked above, valid until the callback returns.
    let reply = unsafe { std::slice::from_raw_parts(data, len) };
    let reply = no_key(reply);
    if answered(&reply) && sink.buf.len() + reply.len() <= MAX_PENDING {
        sink.buf.extend_from_slice(&reply);
    }
}

unsafe extern "C" fn program_status(
    _t: ffi::GhosttyTerminal,
    userdata: *mut c_void,
    report: *const GhosttyTerminalProgramStatus,
) {
    if report.is_null() {
        return;
    }
    // SAFETY: as in `write_pty`: the engine's `Sink`, reached only inside
    // `vt_write` under `&mut GhosttyEngine`.
    let sink = unsafe { &mut *userdata.cast::<Sink>() };
    // SAFETY: libghostty-vt passes a valid report, alive for this call.
    let report = unsafe { &*report };
    if let Some(status) = decode_status(report) {
        sink.push_event(ProgramEvent::Status(status));
    }
}

unsafe extern "C" fn semantic_prompt(
    _t: ffi::GhosttyTerminal,
    userdata: *mut c_void,
    event: *const GhosttyTerminalSemanticPrompt,
) {
    if event.is_null() {
        return;
    }
    // SAFETY: as in `program_status`.
    let sink = unsafe { &mut *userdata.cast::<Sink>() };
    // SAFETY: libghostty-vt passes a valid event, alive for this call.
    let kind = unsafe { (*event).kind };
    if kind == GhosttySemanticPromptKind::GHOSTTY_SEMANTIC_PROMPT_PROMPT_START {
        sink.push_event(ProgramEvent::PromptStart);
    }
}

/// The seam's report from libghostty-vt's, or `None` for a state this build
/// doesn't know.
fn decode_status(report: &GhosttyTerminalProgramStatus) -> Option<ProgramStatus> {
    use GhosttyProgramStatusKind as K;
    use GhosttyProgramStatusState as S;
    let state = match report.state {
        S::GHOSTTY_PROGRAM_STATUS_STATE_IDLE => ProgramState::Idle,
        S::GHOSTTY_PROGRAM_STATUS_STATE_WORKING => ProgramState::Working,
        S::GHOSTTY_PROGRAM_STATUS_STATE_DONE => ProgramState::Done,
        S::GHOSTTY_PROGRAM_STATUS_STATE_BLOCKED => ProgramState::Blocked,
        S::GHOSTTY_PROGRAM_STATUS_STATE_ERROR => ProgramState::Error,
        S::GHOSTTY_PROGRAM_STATUS_STATE_CLEAR => ProgramState::Clear,
        _ => return None,
    };
    let blocked_on = match report.kind {
        K::GHOSTTY_PROGRAM_STATUS_KIND_PERMISSION => Some(BlockedOn::Permission),
        K::GHOSTTY_PROGRAM_STATUS_KIND_QUESTION => Some(BlockedOn::Question),
        K::GHOSTTY_PROGRAM_STATUS_KIND_AUTH => Some(BlockedOn::Auth),
        _ => None,
    };
    Some(ProgramStatus {
        id: string(report.id),
        state,
        blocked_on,
        app: string(report.app),
    })
}

/// A copy of a string libghostty-vt lends for one call, cut to [`MAX_NAME`].
fn string(s: GhosttyString) -> String {
    if s.ptr.is_null() || s.len == 0 {
        return String::new();
    }
    // SAFETY: libghostty-vt passes `len` readable bytes at `ptr`, valid until
    // the callback returns.
    let bytes = unsafe { std::slice::from_raw_parts(s.ptr, s.len) };
    let text = String::from_utf8_lossy(bytes);
    let mut end = text.len().min(MAX_NAME);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}

const unsafe extern "C" fn xtversion(
    _t: ffi::GhosttyTerminal,
    _userdata: *mut c_void,
) -> GhosttyString {
    GhosttyString {
        ptr: XTVERSION.as_ptr(),
        len: XTVERSION.len(),
    }
}

/// Ghostty's own answers less clipboard access (52), which spyc doesn't offer:
/// a level 2 (VT220) terminal with colour.
const unsafe extern "C" fn device_attributes(
    _t: ffi::GhosttyTerminal,
    _userdata: *mut c_void,
    out: *mut GhosttyDeviceAttributes,
) -> bool {
    if out.is_null() {
        return false;
    }
    let mut features = [0u16; 64];
    features[0] = 22;
    let attrs = GhosttyDeviceAttributes {
        primary: GhosttyDeviceAttributesPrimary {
            conformance_level: 62,
            features,
            num_features: 1,
        },
        secondary: GhosttyDeviceAttributesSecondary {
            device_type: 1,
            firmware_version: 10,
            rom_cartridge: 0,
        },
        tertiary: GhosttyDeviceAttributesTertiary { unit_id: 0 },
    };
    // SAFETY: libghostty-vt passes a valid, writable struct.
    unsafe { out.write(attrs) };
    true
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};

    use super::answered;
    use crate::fork_lock::{openpty_unforked, pty_command, spawn_on};
    use crate::pane::engine::Engine as _;

    /// What busybox's `ash` at the prompt `ps1` says of a line typed right behind
    /// the answer to its question where the cursor is.
    fn ash_says(ps1: &str) -> String {
        let pair = openpty_unforked(portable_pty::PtySize::default()).unwrap();
        let mut ash = pty_command("/bin/busybox");
        ash.arg("sh");
        ash.env_clear();
        ash.env("PS1", ps1);
        ash.env("PATH", "/usr/bin:/bin");
        let mut ash = spawn_on(&*pair.slave, ash).unwrap();
        let mut out = pair.master.try_clone_reader().unwrap();
        let mut typed = pair.master.take_writer().unwrap();
        let mut engine = crate::pane::engine_ghostty::GhosttyEngine::new(24, 80, 100);
        let mut said = Vec::new();
        for line in ["echo one two three\r", "exit\r"] {
            let mut answer = Vec::new();
            while answer.is_empty() {
                let mut buf = [0; 1024];
                let n = out.read(&mut buf).expect("ash asks where the cursor is");
                engine.process(&buf[..n]);
                said.extend(&buf[..n]);
                answer = engine.take_replies();
            }
            answer.extend(line.as_bytes());
            typed.write_all(&answer).unwrap();
        }
        ash.wait().unwrap();
        String::from_utf8(said).unwrap()
    }

    /// `ash` took the ten characters typed behind `ESC [ 1 ; 5 R` for the rest of
    /// a key, and ran what was left of the line. Alpine's asks where the cursor is
    /// at each prompt.
    #[test]
    fn ash_loses_nothing_typed_behind_its_answer() {
        if !std::path::Path::new("/etc/alpine-release").exists() {
            eprintln!("skipped: only Alpine is sure to have an ash that asks");
            return;
        }
        for ps1 in ["$ ", "~ $ ", "/tmp $ "] {
            let said = ash_says(ps1);
            assert!(said.contains("\r\none two three\r\n"), "{ps1:?}: {said:?}");
        }
    }

    #[test]
    fn the_allowlist_admits_only_true_answers() {
        let sent: &[&[u8]] = &[
            b"\x1b[?2027;1$y",
            b"\x1b[?0u",
            b"\x1b[?15u",
            b"\x1b[4;2$y",
            b"\x1b[12;40R",
            b"\x1b[?62;22c",
            b"\x1b[>1;10;0c",
            b"\x1b[0n",
            b"\x1bP>|spyc 1.0\x1b\\",
            b"\x1bP1$r2;10r\x1b\\",
            b"\x1bP0$r\x1b\\",
            b"\x1b]7501;?:states=idle,working,done,blocked,error:kinds=permission,question,auth\x1b\\",
        ];
        for r in sent {
            assert!(answered(r), "dropped {:?}", String::from_utf8_lossy(r));
        }
        let unsent: &[&[u8]] = &[
            b"\x1b[?u",
            b"\x1b[?1;2u",
            b"\x1b[?997;1n",
            b"\x1b[8;24;80t",
            b"\x1b[4;384;640t",
            b"\x1b[48;24;80;384;640t",
            b"\x1bP1+r4d73=\x1b\\",
            b"\x1bP0+r\x1b\\",
            b"\x1bP!|00000000\x1b\\",
            b"\x1bP1+bcell-border;ok;1;pen,rect,half,center,palette\x1b\\",
            b"\x1b]4;1;rgb:cc/00/00\x1b\\",
            b"\x1b]11;rgb:00/00/00\x1b\\",
            b"\x1b]l title\x1b\\",
            b"\x1b_Gi=31;OK\x1b\\",
            b"\x1b_25a1;s;fmt=glyf\x1b\\",
            b"\x1b[",
            b"",
        ];
        for r in unsent {
            assert!(!answered(r), "sent {:?}", String::from_utf8_lossy(r));
        }
    }
}
