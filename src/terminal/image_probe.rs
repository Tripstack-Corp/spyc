//! The terminal probe: which graphics protocol the terminal speaks and its
//! cell size in pixels, asked on the caller's thread; whether it takes the
//! kitty keyboard flags; and, when asked for, whether it draws 24-bit colour
//! (#2185).
//!
//! It sends its queries with DA1 (`CSI c`) last. A terminal answers in order,
//! so the DA1 reply ends the probe holding every answer it will get, and
//! [`BACKSTOP`] ends it for a terminal that answers nothing or late. It reads a
//! byte at a time, so a key typed after the DA1 reply stays for spyc's input
//! reader, and it reads only while it runs. What was typed before that reply
//! it gives back (`typed_early`). A terminal asked again, which hadn't
//! answered in time (#2212), may still give its first answers: a status
//! report (`CSI 5 n`) asked first tells the one DA1 reply from the other. `ratatui-image`'s own probe reads
//! on a thread that outlives its timer, which took a later terminal's first
//! keys; its parser and `Picker` are kept.

use std::io::{self, Write};
use std::os::fd::AsFd;
use std::time::{Duration, Instant};

use ratatui_image::FontSize;
use ratatui_image::picker::cap_parser::{Parser, Response};
use ratatui_image::picker::{Picker, ProtocolType};

use super::reply_strings::Owed;
use super::typed_early::Typed;

/// How long the probe waits on a terminal that answers nothing, DA1 included.
pub const BACKSTOP: Duration = Duration::from_secs(2);

/// What names the terminal says about it (`named`), read by the caller.
#[derive(Debug, Clone, Copy, Default)]
pub struct Steer {
    /// Inside tmux: the queries go through its passthrough.
    pub tmux: bool,
    /// WezTerm or Konsole: kitty and sixel go unused, as `ratatui-image` has
    /// it, since neither draws them well.
    pub no_kitty_or_sixel: bool,
    /// The protocol its name gives, for a terminal that answers for none.
    pub otherwise: Option<ProtocolType>,
    /// Ask whether the terminal draws 24-bit colour: its terminfo's `RGB` or
    /// `Tc` (XTGETTCAP), and a 24-bit colour set and asked back from the pen
    /// (DECRQSS). Never asked through tmux.
    pub truecolor: bool,
    /// It was asked before, and those answers may still come.
    pub again: bool,
}

/// What the terminal answered.
pub struct Probed {
    pub picker: Picker,
    /// It told its kitty keyboard flags, so it takes them.
    pub keyboard: bool,
    /// It has `RGB` or `Tc`, or kept the 24-bit colour it was asked about.
    pub truecolor: bool,
    /// The answers that may still come once the probe stopped reading: the
    /// DCS and APC questions', and DA1's, which comes last of all (#1863).
    /// None once DA1 was answered, since a terminal answers in order (#2208).
    pub owed: Owed,
    /// Every string asked for came, from this probe or the one before it.
    every_string: bool,
    /// DA1's reply to this probe came.
    answered: bool,
    /// What was typed before the last answer read (#2617).
    pub typed: Vec<crossterm::event::Event>,
}

impl Probed {
    /// The wait ran out with questions open, which says nothing of what the
    /// terminal has. A terminal answers in order, so every string in and only
    /// DA1's missing is an answer.
    pub const fn unanswered(&self) -> bool {
        !self.answered && !self.every_string
    }
}

/// The colour the truecolor query sets, as a terminal that keeps it reports it.
const PROBE_RGB: [&str; 3] = ["1", "2", "3"];

/// Ask for the terminfo capabilities `RGB` and `Tc` (XTGETTCAP, one each:
/// some terminals stop at the first they lack), then set a 24-bit foreground,
/// ask for the pen (DECRQSS for SGR), and reset it. WezTerm answers only the
/// first; spyc's pane only the second.
const TRUECOLOR_QUERY: &str =
    "\x1bP+q524742\x1b\\\x1bP+q5463\x1b\\\x1b[38;2;1;2;3m\x1bP$qm\x1b\\\x1b[m";

/// `RGB` and `Tc`, hex-encoded as XTGETTCAP names them.
const TRUECOLOR_CAPS: [&[u8]; 2] = [b"524742", b"5463"];

/// The longest DCS reply kept; a longer one is no answer to the query.
const MAX_DCS: usize = 256;

/// The most bytes read past the backstop to end a reply begun.
const MAX_LATE: usize = 4096;

/// Asks the terminal on `output` and reads its answers from `input`, which
/// must be in raw mode, until the DA1 reply or `backstop`. Errs only when the
/// queries can't be written.
pub fn probe(
    input: impl AsFd,
    output: &mut (impl Write + AsFd),
    steer: Steer,
    backstop: Duration,
) -> io::Result<Probed> {
    output.write_all(query(steer).as_bytes())?;
    output.flush()?;
    let deadline = Instant::now() + backstop;
    let mut replies = Replies {
        earlier: steer.again,
        ..Replies::default()
    };
    let mut byte = [0u8; 1];
    let mut late = 0;
    let mut answered = false;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        // Past the backstop, a reply or a paste begun is read on to its end
        // while its bytes are there (a spyc stalled as it asked wakes to find
        // them): left half read, its rest reaches the input reader as keys
        // (#2208).
        if left.is_zero() {
            late += 1;
            if !replies.begun() || late > MAX_LATE {
                break;
            }
        }
        if !readable(&input, left) {
            break;
        }
        match rustix::io::read(&input, &mut byte) {
            Ok(1) => {
                if replies.push(byte[0]) {
                    answered = true;
                    break;
                }
            }
            Err(rustix::io::Errno::INTR | rustix::io::Errno::AGAIN) => {}
            Ok(_) | Err(_) => break,
        }
    }
    let asked = strings_asked(steer);
    Ok(Probed {
        every_string: asked > 0 && replies.strings >= asked,
        answered,
        picker: picker(&replies.responses, steer, window_cell(&*output)),
        keyboard: replies.keyboard,
        truecolor: replies.truecolor,
        owed: if answered {
            Owed::default()
        } else {
            // Strings read before the mark were the earlier probe's.
            let unmarked = steer.again && !replies.marked;
            still_owed(steer, if unmarked { 0 } else { replies.strings })
        },
        typed: replies.typed.into_events(),
    })
}

/// What is owed by a terminal that gave `got` strings and not DA1's answer.
/// Through a tmux it is doubtful. spyc has its own pane's tmux pass questions
/// on (`named::have_tmux_pass_on`), but one it can't reach, as over SSH,
/// drops them all unless its user set `allow-passthrough`, and any drops one
/// now and then: waited for as a terminal's, `Esc` would be held on each
/// attach from there.
fn still_owed(steer: Steer, got: usize) -> Owed {
    Owed {
        doubtful: steer.tmux,
        ..Owed::before_da1(strings_asked(steer), got)
    }
}

/// How many of the queries are answered with a string (DCS or APC): the
/// kitty graphics query, and the truecolor query's three.
// SPYC-TRAP(probe-owes-its-strings): count every string question `query`
// asks; one left out is never due, and its late answer, split, types keys.
// The CSI questions (the keyboard's, the cell size) come before DA1, which
// `probe` counts, so their answers are due for as long as it is.
fn strings_asked(steer: Steer) -> usize {
    let truecolor = if steer.truecolor && !steer.tmux { 3 } else { 0 };
    usize::from(!steer.no_kitty_or_sixel) + truecolor
}

/// Which kitty keyboard flags are set: only a terminal that has them answers.
const KEYBOARD_QUERY: &str = "\x1b[?u";

/// A status report: what is answered after its reply was asked after it.
const MARK_QUERY: &str = "[5n";

/// The reply to [`MARK_QUERY`].
const MARK: &[u8] = b"\x1b[0n";

/// The queries, DA1 last. The keyboard's goes to the terminal spyc is in, tmux
/// itself when that is tmux, since that one sends the keys. It has no wait of
/// its own: crossterm's check for it waits on DA1 with no bound once the
/// keyboard has answered (#2254). Asked again, the mark goes the way DA1 does.
fn query(steer: Steer) -> String {
    let (start, esc, end) = Parser::tmux_start_escape_end(steer.tmux);
    let kitty = if steer.no_kitty_or_sixel {
        String::new()
    } else {
        format!("{esc}_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA{esc}\\")
    };
    // SPYC-TRAP(truecolor-asked-before-da1): the truecolor query goes before
    // DA1, whose reply ends the probe; asked after it, its answer reaches the
    // input reader as keys.
    let truecolor = if steer.truecolor && !steer.tmux {
        TRUECOLOR_QUERY
    } else {
        ""
    };
    let mark = if steer.again {
        format!("{esc}{MARK_QUERY}")
    } else {
        String::new()
    };
    format!("{KEYBOARD_QUERY}{start}{mark}{kitty}{esc}[16t{truecolor}{esc}[c{end}")
}

/// Whether `fd` has a byte to read within `wait`.
fn readable(fd: impl AsFd, wait: Duration) -> bool {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    wait_readable(wait, |left| {
        let mut fds = [PollFd::new(&fd, PollFlags::IN)];
        let ts = Timespec {
            tv_sec: i64::try_from(left.as_secs()).unwrap_or(i64::MAX),
            tv_nsec: i64::from(left.subsec_nanos()),
        };
        poll(&mut fds, Some(&ts)).map(|n| n > 0)
    })
}

/// Whether `poll_once`, which waits at most the time it is given, finds a
/// byte to read within `wait`. A signal that interrupts it (`EINTR`) doesn't
/// end the wait: the `SIGWINCH` of a terminal resized as it attaches arrives
/// mid-probe, and a probe ended there loses the answers still to come.
fn wait_readable(
    wait: Duration,
    mut poll_once: impl FnMut(Duration) -> rustix::io::Result<bool>,
) -> bool {
    let deadline = Instant::now() + wait;
    loop {
        match poll_once(deadline.saturating_duration_since(Instant::now())) {
            Ok(ready) => return ready,
            Err(rustix::io::Errno::INTR) if Instant::now() < deadline => {}
            Err(_) => return false,
        }
    }
}

/// The terminal's answers, taken a byte at a time.
#[derive(Default)]
struct Replies {
    parser: Parser,
    responses: Vec<Response>,
    /// The escape sequence being read, to spot the DA1 reply.
    seq: Vec<u8>,
    /// The DCS reply being read (`ESC P …`), up to its `ESC \`.
    dcs: Option<Vec<u8>>,
    /// An XTGETTCAP reply had `RGB` or `Tc`, or a DECRQSS reply kept the
    /// truecolor query's colour.
    truecolor: bool,
    /// The kitty keyboard flags were told.
    keyboard: bool,
    /// Where the reply being read stands.
    open: Open,
    /// How many strings (DCS, APC, OSC, PM, SOS) have ended.
    strings: usize,
    /// What isn't an answer: keys, and pastes.
    typed: Typed,
    /// What comes may answer an earlier probe: until the mark, or one DA1
    /// reply from a terminal that gives no mark. What such an answer says of
    /// the terminal counts all the same.
    earlier: bool,
    /// The mark has come: every answer from here is this probe's.
    marked: bool,
}

/// Where a terminal's reply stands, a byte at a time: none begun, or in an
/// escape, a CSI sequence, or a string (DCS, APC, OSC, PM, SOS) up to its
/// `ESC \` or BEL.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Open {
    #[default]
    None,
    Esc,
    Csi,
    Str,
    StrEsc,
}

impl Open {
    const fn after(self, byte: u8) -> Self {
        match (self, byte) {
            (Self::Str, 0x1b) => Self::StrEsc,
            (_, 0x1b) => Self::Esc,
            (Self::Esc, b'[') | (Self::Csi, 0x20..=0x3f) => Self::Csi,
            (Self::Esc | Self::StrEsc, b'P' | b'_' | b']' | b'^' | b'X')
            | (Self::Str, 0x00..=0x06 | 0x08..=0xff) => Self::Str,
            _ => Self::None,
        }
    }

    const fn begun(self) -> bool {
        !matches!(self, Self::None)
    }
}

impl Replies {
    /// A reply is under way, or a paste.
    const fn begun(&self) -> bool {
        self.open.begun() || self.typed.in_a_paste()
    }

    /// Takes one byte; true once it ends the DA1 reply to this probe.
    fn push(&mut self, byte: u8) -> bool {
        let before = self.open;
        self.open = before.after(byte);
        let string = matches!(self.open, Open::Str | Open::StrEsc);
        self.typed.push(byte, self.open.begun(), string);
        if matches!((before, byte), (Open::StrEsc, b'\\') | (Open::Str, 0x07)) {
            self.strings += 1;
        }
        self.responses.extend(self.parser.push(char::from(byte)));
        self.take_dcs(byte);
        if byte == 0x1b {
            self.seq.clear();
        }
        if byte == 0x1b || !self.seq.is_empty() {
            self.seq.push(byte);
        }
        if self.seq.len() > 64 {
            self.seq.clear();
        }
        self.keyboard |= is_private_csi(&self.seq, b'u');
        if self.seq == MARK {
            self.earlier = false;
            self.marked = true;
            self.strings = 0;
        }
        is_private_csi(&self.seq, b'c') && !std::mem::take(&mut self.earlier)
    }
}

impl Replies {
    /// Reads a DCS reply's body, and notes an answer that the terminal draws
    /// 24-bit colour. Runs before `seq` takes `byte`.
    fn take_dcs(&mut self, byte: u8) {
        if let Some(body) = &mut self.dcs {
            body.push(byte);
            if let Some(whole) = body.strip_suffix(b"\x1b\\") {
                self.truecolor |= has_truecolor_cap(whole) || keeps_rgb(whole);
                self.dcs = None;
            } else if body.len() > MAX_DCS {
                self.dcs = None;
            }
        } else if byte == b'P' && self.seq == b"\x1b" {
            self.dcs = Some(Vec::new());
        }
    }
}

/// Whether a DCS reply's body is an XTGETTCAP answer (`1+r`) naming `RGB` or
/// `Tc`, with or without a value; `0+r` is a terminal saying it lacks one.
fn has_truecolor_cap(body: &[u8]) -> bool {
    body.strip_prefix(b"1+r").is_some_and(|caps| {
        caps.split(|b| *b == b';').any(|cap| {
            let name = cap.split(|b| *b == b'=').next().unwrap_or_default();
            TRUECOLOR_CAPS.iter().any(|c| c.eq_ignore_ascii_case(name))
        })
    })
}

/// Whether a DCS reply's body is a DECRQSS answer (`1$r … m`) whose pen holds
/// the truecolor query's colour, in any of the forms terminals give:
/// `38:2::1:2:3` (Ghostty, so spyc's pane), `38:2:1:2:3`, `38;2;1;2;3`.
fn keeps_rgb(body: &[u8]) -> bool {
    let Some(sgr) = body
        .strip_prefix(b"1$r")
        .and_then(|rest| rest.strip_suffix(b"m"))
    else {
        return false;
    };
    let Ok(sgr) = std::str::from_utf8(sgr) else {
        return false;
    };
    let params: Vec<&str> = sgr.split(';').collect();
    let colon = params.iter().any(|p| {
        let parts: Vec<&str> = p.split(':').collect();
        match parts[..] {
            ["38", "2", r, g, b] | ["38", "2", _, r, g, b] => [r, g, b] == PROBE_RGB,
            _ => false,
        }
    });
    colon
        || params
            .windows(5)
            .any(|w| w[..2] == ["38", "2"] && w[2..] == PROBE_RGB)
}

/// `ESC [ ? <params>` then `end`: DA1's reply ends in `c`, the kitty keyboard
/// flags' in `u`.
fn is_private_csi(seq: &[u8], end: u8) -> bool {
    seq.strip_prefix(b"\x1b[?")
        .and_then(|rest| rest.strip_suffix(&[end]))
        .is_some_and(|params| params.iter().all(|b| b.is_ascii_digit() || *b == b';'))
}

/// The picker the answers describe, as `Picker::from_query_stdio` builds it: a
/// protocol the terminal answered for, else the one its name gives, at the
/// cell size it answered, else the one the window's size gives.
fn picker(responses: &[Response], steer: Steer, window_cell: Option<FontSize>) -> Picker {
    let answered = if steer.no_kitty_or_sixel {
        None
    } else if responses.contains(&Response::Kitty) {
        Some(ProtocolType::Kitty)
    } else if responses.contains(&Response::Sixel) {
        Some(ProtocolType::Sixel)
    } else {
        None
    };
    let cell = responses
        .iter()
        .find_map(|r| match r {
            Response::CellSize(Some((w, h))) => Some(FontSize::new(*w, *h)),
            _ => None,
        })
        .or(window_cell);
    let Some(cell) = cell else {
        return Picker::halfblocks();
    };
    #[expect(
        deprecated,
        reason = "its replacement, `from_query_stdio`, is the probe this module replaces"
    )]
    let mut picker = Picker::from_fontsize(cell);
    picker.set_protocol_type(
        answered
            .or(steer.otherwise)
            .unwrap_or(ProtocolType::Halfblocks),
    );
    picker
}

/// The cell size the window's size in pixels gives, when the terminal reports it.
fn window_cell(fd: impl AsFd) -> Option<FontSize> {
    let ws = rustix::termios::tcgetwinsize(fd).ok()?;
    if ws.ws_xpixel == 0 || ws.ws_ypixel == 0 || ws.ws_col == 0 || ws.ws_row == 0 {
        return None;
    }
    Some(FontSize::new(
        ws.ws_xpixel / ws.ws_col,
        ws.ws_ypixel / ws.ws_row,
    ))
}

#[cfg(test)]
mod tests {
    use super::super::reply_strings::Da1;
    use super::*;

    fn cell(picker: &Picker) -> (u16, u16) {
        let f = picker.font_size();
        (f.width, f.height)
    }

    fn read_all(replies: &mut Replies, bytes: &[u8]) -> Option<usize> {
        bytes.iter().position(|&b| replies.push(b))
    }

    /// A reply is begun from its `ESC` to its last byte, and no longer:
    /// what the probe reads on for past its backstop (#2208).
    #[test]
    fn a_reply_is_begun_until_its_last_byte() {
        for reply in [
            &b"\x1b_Gi=31;OK\x1b\\"[..],
            b"\x1bP1$r0;38:2::1:2:3m\x1b\\",
            b"\x1b[6;16;8t",
            b"\x1b[?62;22c",
            b"\x1b]11;rgb:0000/0000/0000\x07",
        ] {
            let mut open = Open::None;
            for (i, &b) in reply.iter().enumerate() {
                open = open.after(b);
                assert_eq!(open.begun(), i + 1 < reply.len(), "{reply:?} at {i}");
            }
        }
    }

    /// Each string reply that ends is counted, a CSI one or one cut short
    /// never: from it, what the probe is still owed once it stops (#2208).
    #[test]
    fn each_string_reply_that_ends_is_counted() {
        let mut replies = Replies::default();
        let answers =
            b"\x1b_Gi=31;OK\x1b\\\x1b[6;15;7t\x1bP1+r5463\x1b\\\x1b]11;rgb:0/0/0\x07\x1bP1$r0m";
        assert_eq!(read_all(&mut replies, answers), None);
        assert_eq!(replies.strings, 3);
    }

    /// The kitty graphics query is answered with a string, and so are the
    /// truecolor query's three, asked only outside tmux.
    #[test]
    fn the_strings_asked_are_kittys_and_the_truecolor_three() {
        assert_eq!(strings_asked(Steer::default()), 1);
        let truecolor = Steer {
            truecolor: true,
            ..Steer::default()
        };
        assert_eq!(strings_asked(truecolor), 4);
        assert_eq!(
            strings_asked(Steer {
                tmux: true,
                ..truecolor
            }),
            1
        );
        assert_eq!(
            strings_asked(Steer {
                no_kitty_or_sixel: true,
                ..Steer::default()
            }),
            0
        );
    }

    /// A string that didn't come is owed; through a tmux, it may never come.
    #[test]
    fn a_string_asked_through_tmux_is_owed_in_doubt() {
        for tmux in [true, false] {
            let steer = Steer {
                tmux,
                ..Steer::default()
            };
            let owed = still_owed(steer, 0);
            assert_eq!((owed.strings, owed.doubtful), (1, tmux));
            let owed = still_owed(steer, 1);
            assert_eq!((owed.strings, owed.da1), (0, Da1::Next), "tmux {tmux}");
        }
    }

    /// DA1 answered, nothing is owed, and so no `Esc` held; not answered, it
    /// is.
    #[test]
    fn a_probe_that_da1_ended_is_owed_nothing() {
        use std::os::unix::net::UnixStream;
        let strings = b"\x1b_Gi=31;OK\x1b\\\x1b[6;15;7t";
        for (da1, owed) in [
            (&b"\x1b[?62;22c"[..], Owed::default()),
            (b"", Owed::before_da1(1, 1)),
        ] {
            let (mut spyc, mut terminal) = UnixStream::pair().unwrap();
            terminal.write_all(strings).unwrap();
            terminal.write_all(da1).unwrap();
            let input = spyc.try_clone().unwrap();
            // Nothing more to read ends the probe with no wait.
            terminal.shutdown(std::net::Shutdown::Write).unwrap();
            let probed = probe(input, &mut spyc, Steer::default(), BACKSTOP).unwrap();
            assert_eq!(probed.owed, owed, "{da1:?}");
        }
    }

    /// #2617: what is typed before, between and after the answers comes back
    /// in order, as crossterm reads it, and no answer among it.
    #[test]
    fn what_is_typed_among_the_answers_is_given_back() {
        use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers as M};
        let mut replies = Replies::default();
        let read = "jG\u{e9}\x1b[?0u\r\x03\x1b\x1b_Gi=31;OK\x1b\\\x1bx\x1b\u{e9}\x1b[A\x1bOB\x1b[1;5C\
                    \x1b[6;16;8t\x1b[6~\x1b[200~two\r\x1b[C words\x1b[201~\x1b[1;5R\x1bP1$r0;1m\x1b\\\
                    \t\x7f\x1b[Z\x1b[?62;22c";
        let end = read_all(&mut replies, read.as_bytes());
        assert_eq!(end, Some(read.len() - 1), "DA1 ends it");
        let key = |code, held| Event::Key(KeyEvent::new(code, held));
        assert_eq!(
            replies.typed.into_events(),
            [
                key(KeyCode::Char('j'), M::NONE),
                key(KeyCode::Char('G'), M::SHIFT),
                key(KeyCode::Char('\u{e9}'), M::NONE),
                key(KeyCode::Enter, M::NONE),
                key(KeyCode::Char('c'), M::CONTROL),
                key(KeyCode::Esc, M::NONE),
                key(KeyCode::Char('x'), M::ALT),
                key(KeyCode::Char('\u{e9}'), M::ALT),
                key(KeyCode::Up, M::NONE),
                key(KeyCode::Down, M::NONE),
                key(KeyCode::Right, M::CONTROL),
                key(KeyCode::PageDown, M::NONE),
                Event::Paste("two\r\x1b[C words".into()),
                key(KeyCode::Tab, M::NONE),
                key(KeyCode::Backspace, M::NONE),
                key(KeyCode::BackTab, M::SHIFT),
            ]
        );
    }

    /// A signal that interrupts the wait (`EINTR`), as the `SIGWINCH` of a
    /// terminal resized while it attaches does, doesn't end it: ended, the
    /// probe lost the answers still to come.
    #[test]
    fn an_interrupted_wait_goes_on_waiting() {
        let mut calls = 0;
        let ready = wait_readable(Duration::from_secs(2), |_| {
            calls += 1;
            if calls == 1 {
                Err(rustix::io::Errno::INTR)
            } else {
                Ok(true)
            }
        });
        assert!(ready, "the interrupted wait gave up");
        assert_eq!(calls, 2);
    }

    /// Interrupted again and again, the wait still ends at its backstop.
    #[test]
    fn an_interrupted_wait_still_ends_at_its_backstop() {
        let wait = Duration::from_millis(50);
        let started = Instant::now();
        let ready = wait_readable(wait, |left| {
            std::thread::sleep(left.min(Duration::from_millis(5)));
            Err(rustix::io::Errno::INTR)
        });
        assert!(!ready);
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "it kept waiting"
        );
    }

    /// Any other failure ends the wait with nothing to read.
    #[test]
    fn a_wait_that_fails_otherwise_finds_nothing() {
        assert!(!wait_readable(Duration::from_secs(2), |_| Err(
            rustix::io::Errno::BADF
        )));
    }

    #[test]
    fn the_queries_end_with_da1() {
        let q = query(Steer::default());
        assert!(q.starts_with("\x1b[?u\x1b_Gi=31"), "{q:?}");
        assert!(q.ends_with("\x1b[16t\x1b[c"), "{q:?}");
        let q = query(Steer {
            no_kitty_or_sixel: true,
            ..Steer::default()
        });
        assert_eq!(q, "\x1b[?u\x1b[16t\x1b[c");
        let q = query(Steer {
            tmux: true,
            no_kitty_or_sixel: true,
            ..Steer::default()
        });
        assert_eq!(q, "\x1b[?u\x1bPtmux;\x1b\x1b[16t\x1b\x1b[c\x1b\\");
    }

    /// #2185: the truecolor query asks for `RGB` and `Tc`, sets a 24-bit
    /// colour, asks for the pen, and resets it, all before DA1, whose reply
    /// ends the probe.
    #[test]
    fn the_truecolor_query_comes_before_da1() {
        let q = query(Steer {
            no_kitty_or_sixel: true,
            truecolor: true,
            ..Steer::default()
        });
        assert_eq!(
            q,
            "\x1b[?u\x1b[16t\x1bP+q524742\x1b\\\x1bP+q5463\x1b\\\x1b[38;2;1;2;3m\x1bP$qm\x1b\\\x1b[m\x1b[c",
            "{q:?}"
        );
    }

    /// Through tmux, the question would reach the terminal outside it.
    #[test]
    fn the_truecolor_query_never_goes_through_tmux() {
        let q = query(Steer {
            tmux: true,
            no_kitty_or_sixel: true,
            truecolor: true,
            ..Steer::default()
        });
        assert!(!q.contains("$q") && !q.contains("+q"), "{q:?}");
    }

    fn truecolor_of(answers: &[u8]) -> bool {
        let mut replies = Replies::default();
        let end = read_all(&mut replies, answers).expect("the DA1 reply ends it");
        assert_eq!(end, answers.len() - 1, "it ends on the DA1 reply");
        replies.truecolor
    }

    /// `RGB` or `Tc` from XTGETTCAP, or a DECRQSS answer that kept the colour,
    /// in each form terminals give them.
    #[test]
    fn a_pen_that_kept_the_colour_is_truecolor() {
        for answer in [
            &b"\x1bP1$r0;38:2::1:2:3m\x1b\\"[..],
            b"\x1bP1$r0;38:2:1:2:3m\x1b\\",
            b"\x1bP1$r0;38;2;1;2;3m\x1b\\",
            b"\x1bP1$r38:2:0:1:2:3m\x1b\\",
            b"\x1bP1$r0;1;38;2;1;2;3;48;5;4m\x1b\\",
            b"\x1bP1+r524742=38\x1b\\",
            b"\x1bP1+r524742=382F382F38\x1b\\",
            b"\x1bP1+r5463\x1b\\",
            b"\x1bP1+r4d73=1;5463\x1b\\",
        ] {
            let mut answers = answer.to_vec();
            answers.extend_from_slice(b"\x1b[?62;22c");
            assert!(
                truecolor_of(&answers),
                "{:?}",
                String::from_utf8_lossy(answer)
            );
        }
    }

    /// No answer, a palette colour, another colour, a capability the terminal
    /// lacks or another one, or another report is no yes.
    #[test]
    fn anything_else_is_not_truecolor() {
        for answer in [
            &b""[..],
            b"\x1bP1$r0m\x1b\\",
            b"\x1bP1$r0;38:5:16m\x1b\\",
            b"\x1bP1$r0;38:2::1:2:4m\x1b\\",
            b"\x1bP1$r0;48:2::1:2:3m\x1b\\",
            b"\x1bP0$r\x1b\\",
            b"\x1bP1$r2;10r\x1b\\",
            b"\x1bP0+r524742\x1b\\",
            b"\x1bP0+r5463\x1b\\",
            b"\x1bP1+r4d73=1\x1b\\",
            b"\x1b[6;15;7t",
        ] {
            let mut answers = answer.to_vec();
            answers.extend_from_slice(b"\x1b[?62;22c");
            assert!(
                !truecolor_of(&answers),
                "{:?}",
                String::from_utf8_lossy(answer)
            );
        }
    }

    /// The DECRQSS answer ends nothing; the DA1 reply after it does, and the
    /// other answers before it are kept.
    #[test]
    fn the_decrqss_answer_leaves_the_others_and_the_end_alone() {
        let answers = b"\x1b_Gi=31;OK\x1b\\\x1b[6;15;7t\x1bP1$r0;38:2::1:2:3m\x1b\\\x1b[?62;4;22ck";
        let mut replies = Replies::default();
        let end = read_all(&mut replies, answers).expect("the DA1 reply ends it");
        assert_eq!(&answers[end + 1..], b"k");
        assert!(replies.truecolor);
        assert!(replies.responses.contains(&Response::Kitty));
        assert!(replies.responses.contains(&Response::Sixel));
        assert!(
            replies
                .responses
                .contains(&Response::CellSize(Some((7, 15))))
        );
    }

    #[test]
    fn the_da1_reply_ends_the_answers_and_nothing_before_it_does() {
        let answers = b"\x1b_Gi=31;OK\x1b\\\x1b[6;15;7t\x1b[0n\x1b[?62;4;22ck";
        let mut replies = Replies::default();
        let end = read_all(&mut replies, answers).expect("the DA1 reply ends it");
        assert_eq!(
            &answers[end + 1..],
            b"k",
            "it ends on the reply's last byte"
        );
        assert!(replies.responses.contains(&Response::Kitty));
        assert!(replies.responses.contains(&Response::Sixel));
        assert!(
            replies
                .responses
                .contains(&Response::CellSize(Some((7, 15))))
        );
    }

    /// #2254: the kitty keyboard flags, told before DA1 or by a terminal that
    /// never answers DA1, say the keyboard takes them; DA1 alone doesn't.
    #[test]
    fn the_keyboard_flags_are_heard_with_or_without_da1() {
        for (answers, keyboard) in [
            (&b"\x1b[?0u"[..], true),
            (b"\x1b[?1u\x1b[6;15;7t\x1b[?62;22c", true),
            (b"\x1b[6;15;7t\x1b[?62;22c", false),
            (b"\x1b[13;2u\x1b[?62c", false),
        ] {
            let mut replies = Replies::default();
            read_all(&mut replies, answers);
            assert_eq!(replies.keyboard, keyboard, "{answers:?}");
        }
    }

    /// #2212: asked again, a terminal's DA1 reply to the first probe ends
    /// nothing, what came with it counts, and its strings pay for none.
    #[test]
    fn an_earlier_probes_answers_dont_end_the_one_asked_again() {
        let again = || Replies {
            earlier: true,
            ..Replies::default()
        };
        let mut replies = again();
        let answers = b"\x1b_Gi=31;OK\x1b\\\x1b[?62;22c\x1b[?0u\x1b[0n\x1b[6;15;7t\x1b[?62;22ck";
        let end = read_all(&mut replies, answers).expect("the second DA1 reply ends it");
        assert_eq!(&answers[end + 1..], b"k");
        assert!(replies.keyboard && replies.responses.contains(&Response::Kitty));
        assert_eq!(replies.strings, 0, "the first probe's string");
        assert_eq!(
            replies.typed.into_events(),
            [] as [crossterm::event::Event; 0]
        );

        // The first answers were gone, or the terminal gives no mark.
        for (answers, ends) in [
            (&b"\x1b[0n\x1b[?62;22c"[..], true),
            (b"\x1b[?62;22c", false),
            (b"\x1b[?62;22c\x1b[?62;22c", true),
        ] {
            let end = read_all(&mut again(), answers);
            assert_eq!(end.is_some(), ends, "{answers:?}");
        }
    }

    /// #2212: the wait of a second look runs out with only the first's answers
    /// in. They say what the terminal has, and none of the second's strings
    /// has come: counted as come, one that a slow link splits types keys.
    #[test]
    fn an_earlier_probes_strings_pay_for_none_of_the_one_asked_again() {
        use std::os::unix::net::UnixStream;
        let again = Steer {
            again: true,
            ..Steer::default()
        };
        let first = "\x1b[?0u\x1b_Gi=31;OK\x1b\\\x1b[6;15;7t";
        for (answers, owed) in [
            (first.to_string(), Owed::before_da1(1, 0)),
            (format!("{first}\x1b[?62;22c"), Owed::before_da1(1, 0)),
            // The mark, and the second's string: DA1's is the next to come.
            (
                format!("{first}\x1b[?62;22c\x1b[?0u\x1b[0n\x1b_Gi=31;OK\x1b\\"),
                Owed::before_da1(1, 1),
            ),
        ] {
            let (mut spyc, mut terminal) = UnixStream::pair().unwrap();
            terminal.write_all(answers.as_bytes()).unwrap();
            let input = spyc.try_clone().unwrap();
            terminal.shutdown(std::net::Shutdown::Write).unwrap();
            let probed = probe(input, &mut spyc, again, BACKSTOP).unwrap();
            assert_eq!(probed.owed, owed, "{answers:?}");
            assert!(!probed.unanswered(), "every string came: {answers:?}");
        }
    }

    /// What the probe reads on for past its wait, while its bytes are there: a
    /// paste under way too. Cut, its rest would be typed, a command a key.
    #[test]
    fn a_paste_is_begun_until_its_last_byte() {
        let mut replies = Replies::default();
        let paste = b"\x1b[200~dd\r\x1b[C words\x1b[201~";
        for (i, &byte) in paste.iter().enumerate() {
            assert!(!replies.push(byte));
            assert_eq!(replies.begun(), i + 1 < paste.len(), "at {i}");
        }
        replies.push(b'j');
        assert!(!replies.begun(), "a key is whole");
    }

    /// The mark goes the way DA1 does, through a tmux too.
    #[test]
    fn a_terminal_asked_again_is_asked_for_the_mark_first() {
        let again = Steer {
            no_kitty_or_sixel: true,
            again: true,
            ..Steer::default()
        };
        assert_eq!(query(again), "\x1b[?u\x1b[5n\x1b[16t\x1b[c");
        let tmux = Steer {
            tmux: true,
            ..again
        };
        assert_eq!(
            query(tmux),
            "\x1b[?u\x1bPtmux;\x1b\x1b[5n\x1b\x1b[16t\x1b\x1b[c\x1b\\"
        );
    }

    #[test]
    fn a_csi_that_isnt_a_da1_reply_doesnt_end_it() {
        for seq in [
            &b"\x1b[?1;2u"[..],
            b"\x1b[c",
            b"\x1b[?62;xc",
            b"\x1b[6;15;7t",
        ] {
            assert_eq!(read_all(&mut Replies::default(), seq), None, "{seq:?}");
        }
    }

    #[test]
    fn the_picker_takes_the_answered_protocol_and_cell_size() {
        let kitty = picker(
            &[
                Response::Sixel,
                Response::Kitty,
                Response::CellSize(Some((7, 15))),
            ],
            Steer::default(),
            Some(FontSize::new(9, 18)),
        );
        assert_eq!(kitty.protocol_type(), ProtocolType::Kitty);
        assert_eq!(cell(&kitty), (7, 15));
        let sixel = picker(
            &[Response::Sixel, Response::CellSize(Some((7, 15)))],
            Steer::default(),
            None,
        );
        assert_eq!(sixel.protocol_type(), ProtocolType::Sixel);
    }

    #[test]
    fn the_window_gives_the_cell_size_when_the_terminal_doesnt() {
        let p = picker(
            &[Response::CellSize(None)],
            Steer::default(),
            Some(FontSize::new(9, 18)),
        );
        assert_eq!(cell(&p), (9, 18));
    }

    #[test]
    fn with_no_cell_size_it_falls_back_to_halfblocks() {
        let p = picker(&[Response::Kitty], Steer::default(), None);
        assert_eq!(p.protocol_type(), ProtocolType::Halfblocks);
    }

    #[test]
    fn wezterm_and_konsole_never_get_kitty_or_sixel() {
        let steer = Steer {
            no_kitty_or_sixel: true,
            ..Steer::default()
        };
        let p = picker(
            &[
                Response::Kitty,
                Response::Sixel,
                Response::CellSize(Some((7, 15))),
            ],
            steer,
            None,
        );
        assert_ne!(p.protocol_type(), ProtocolType::Kitty);
        assert_ne!(p.protocol_type(), ProtocolType::Sixel);
    }
}
