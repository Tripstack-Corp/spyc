//! Which process group turned on the kitty keyboard flags in force (review
//! G8h, issue #1448), for a spyc that takes the pane back: its own record of
//! who pushed them went with the spyc that read the push, and taking the
//! group in front for their owner sends kitty-encoded keys to a shell in
//! front of a stopped program that left them on (spyc's SPYC-TRAP
//! `kitty-keys-follow-the-owner`).
//!
//! The PTY pump runs every byte the program prints through [`KittyKeys`],
//! which follows the flags as spyc's terminal engine (libghostty-vt) does:
//! a stack of eight per screen, the primary and the alternate, pushed
//! (`CSI > flags u`), popped (`CSI < n u`) and set (`CSI = flags ; mode u`),
//! the screens switched by modes 47, 1047 and 1049, and both cleared by a
//! full reset (`ESC c`). Each entry keeps the group that was in front when
//! its flags went from none to some. The jar keeps the owner of the flags
//! in force among the owner's pairs as [`KITTY_OWNER`], which its
//! description shows and an upgrade's blob carries. A new image starts with
//! no stack: it keeps the pair it was handed until the program next changes
//! its flags, and from then on knows only what it has seen.

use crate::state::KITTY_OWNER;

/// How deep a screen's stack is, as libghostty-vt has it: a ninth push
/// overwrites the oldest entry.
const DEPTH: usize = 8;

/// The most parameters a sequence is read with; one with more is ignored.
const MAX_PARAMS: usize = 16;

/// One screen's stack of flags, and who turned each entry on.
#[derive(Debug, Clone, Copy, Default)]
struct Stack {
    flags: [u8; DEPTH],
    owners: [u32; DEPTH],
    idx: usize,
}

impl Stack {
    const fn push(&mut self, flags: u8, fg: u32) {
        self.idx = (self.idx + 1) % DEPTH;
        self.flags[self.idx] = flags;
        self.owners[self.idx] = if flags == 0 { 0 } else { fg };
    }

    fn pop(&mut self, n: usize) {
        if n >= DEPTH {
            *self = Self::default();
            return;
        }
        for _ in 0..n {
            self.flags[self.idx] = 0;
            self.owners[self.idx] = 0;
            self.idx = (self.idx + DEPTH - 1) % DEPTH;
        }
    }

    const fn set(&mut self, flags: u8, mode: u32, fg: u32) {
        let was = self.flags[self.idx];
        let now = match mode {
            1 => flags,
            2 => was | flags,
            3 => was & !flags,
            _ => return,
        };
        self.flags[self.idx] = now;
        if now == 0 {
            self.owners[self.idx] = 0;
        } else if was == 0 {
            self.owners[self.idx] = fg;
        }
    }

    fn owner(&self) -> Option<u32> {
        (self.flags[self.idx] != 0 && self.owners[self.idx] != 0).then_some(self.owners[self.idx])
    }
}

/// Where the scan stands between two reads of the PTY.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Scan {
    #[default]
    Ground,
    Esc,
    /// An escape's intermediates, which no sequence read here has.
    EscMore,
    Csi,
}

/// The flags of both screens, followed through the program's output.
#[derive(Debug, Default)]
pub(super) struct KittyKeys {
    screens: [Stack; 2],
    alt: bool,
    scan: Scan,
    marker: Option<u8>,
    params: Vec<u32>,
    digits: Option<u32>,
    /// The sequence under way is none read here.
    other: bool,
    /// Whether any flags changed hands since the jar started.
    seen: bool,
}

impl KittyKeys {
    /// Follow `bytes`, printed while `fg` was the group in front (`0` unknown).
    pub(super) fn read(&mut self, bytes: &[u8], fg: u32) {
        for &b in bytes {
            self.byte(b, fg);
        }
    }

    /// The group that turned the flags in force on, when there are some.
    pub(super) fn owner(&self) -> Option<u32> {
        self.screens[usize::from(self.alt)].owner()
    }

    /// Say the owner among the owner's pairs (`State::info`), once the
    /// program has changed its flags since the jar started; until then the
    /// pair it was handed stays.
    pub(super) fn note(&self, info: &mut Vec<(String, String)>) {
        if !self.seen {
            return;
        }
        let said = self.owner().map(|g| g.to_string());
        let has = info.iter().find(|(k, _)| k == KITTY_OWNER).map(|(_, v)| v);
        if has == said.as_ref() {
            return;
        }
        info.retain(|(k, _)| k != KITTY_OWNER);
        if let Some(group) = said {
            info.push((KITTY_OWNER.to_string(), group));
        }
    }

    fn byte(&mut self, b: u8, fg: u32) {
        if b == 0x1b {
            self.scan = Scan::Esc;
            return;
        }
        match self.scan {
            Scan::Ground => {}
            Scan::Esc => {
                self.scan = match b {
                    b'[' => {
                        self.marker = None;
                        self.params.clear();
                        self.digits = None;
                        self.other = false;
                        Scan::Csi
                    }
                    b'c' => {
                        self.screens = [Stack::default(); 2];
                        self.alt = false;
                        self.seen = true;
                        Scan::Ground
                    }
                    0x20..=0x2f => Scan::EscMore,
                    _ => Scan::Ground,
                };
            }
            Scan::EscMore => {
                if !(0x20..=0x2f).contains(&b) {
                    self.scan = Scan::Ground;
                }
            }
            Scan::Csi => self.csi_byte(b, fg),
        }
    }

    fn csi_byte(&mut self, b: u8, fg: u32) {
        match b {
            b'0'..=b'9' => {
                let d = u32::from(b - b'0');
                self.digits = Some(
                    self.digits
                        .unwrap_or(0)
                        .saturating_mul(10)
                        .saturating_add(d)
                        .min(u32::from(u16::MAX)),
                );
            }
            b';' => {
                self.params.push(self.digits.take().unwrap_or(0));
                if self.params.len() > MAX_PARAMS {
                    self.other = true;
                }
            }
            b'<'..=b'?'
                if self.marker.is_none() && self.params.is_empty() && self.digits.is_none() =>
            {
                self.marker = Some(b);
            }
            // CAN and SUB end a sequence; other controls run within it.
            0x18 | 0x1a => self.scan = Scan::Ground,
            0x00..=0x1f | 0x7f => {}
            0x40..=0x7e => {
                if let Some(d) = self.digits.take() {
                    self.params.push(d);
                }
                self.scan = Scan::Ground;
                if !self.other && self.params.len() <= MAX_PARAMS {
                    self.dispatch(b, fg);
                }
            }
            // A colon, a marker out of place, an intermediate, or a byte
            // past ASCII: no sequence read here.
            _ => self.other = true,
        }
    }

    fn dispatch(&mut self, last: u8, fg: u32) {
        let p = &self.params;
        let flags = |v: u32| u8::try_from(v).ok().filter(|f| *f < 32);
        let stack = &mut self.screens[usize::from(self.alt)];
        match (self.marker, last) {
            (Some(b'>'), b'u') => {
                let Some(f) = (if p.len() == 1 { flags(p[0]) } else { Some(0) }) else {
                    return;
                };
                stack.push(f, fg);
            }
            (Some(b'<'), b'u') => {
                let n = if p.len() == 1 { p[0] } else { 1 };
                stack.pop(usize::try_from(n).unwrap_or(DEPTH));
            }
            (Some(b'='), b'u') => {
                let Some(f) = p.first().map_or(Some(0), |v| flags(*v)) else {
                    return;
                };
                stack.set(f, p.get(1).copied().unwrap_or(1), fg);
            }
            (Some(b'?'), b'h' | b'l') => {
                for mode in p {
                    if matches!(mode, 47 | 1047 | 1049) {
                        self.alt = last == b'h';
                    }
                }
                return;
            }
            _ => return,
        }
        self.seen = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn after(chunks: &[(&[u8], u32)]) -> KittyKeys {
        let mut k = KittyKeys::default();
        for (bytes, fg) in chunks {
            k.read(bytes, *fg);
        }
        k
    }

    #[test]
    fn the_group_in_front_when_the_flags_go_on_owns_them() {
        let k = after(&[(b"\x1b[>1u", 7), (b"hello", 9)]);
        assert_eq!(k.owner(), Some(7), "the pusher, not the group in front now");
        let k = after(&[(b"\x1b[>1u\x1b[<u", 7)]);
        assert_eq!(k.owner(), None, "popped, nobody");
        let k = after(&[(b"\x1b[>u", 7)]);
        assert_eq!(k.owner(), None, "flags pushed as none have no owner");
    }

    #[test]
    fn a_sequence_split_between_reads_is_read_whole() {
        let k = after(&[(b"\x1b", 7), (b"[>", 7), (b"1", 8), (b"u", 9)]);
        assert_eq!(
            k.owner(),
            Some(9),
            "the group in front as its last byte came"
        );
    }

    #[test]
    fn a_nested_push_owns_until_it_is_popped() {
        let k = after(&[(b"\x1b[>1u", 7), (b"\x1b[>3u", 8)]);
        assert_eq!(k.owner(), Some(8));
        let k = after(&[(b"\x1b[>1u", 7), (b"\x1b[>3u", 8), (b"\x1b[<1u", 7)]);
        assert_eq!(k.owner(), Some(7), "the first push is in force again");
        let k = after(&[(b"\x1b[>1u\x1b[>1u", 7), (b"\x1b[<9u", 7)]);
        assert_eq!(k.owner(), None, "a pop past the depth clears the stack");
    }

    #[test]
    fn a_set_turning_flags_on_takes_them_and_one_changing_them_keeps_the_owner() {
        let k = after(&[(b"\x1b[=1u", 7)]);
        assert_eq!(k.owner(), Some(7));
        let k = after(&[(b"\x1b[=1u", 7), (b"\x1b[=2;2u", 8)]);
        assert_eq!(k.owner(), Some(7), "or-ing flags in keeps their owner");
        let k = after(&[(b"\x1b[=1u", 7), (b"\x1b[=1;3u", 8)]);
        assert_eq!(k.owner(), None, "and-not-ing them all off leaves none");
        let k = after(&[(b"\x1b[=1u", 7), (b"\x1b[=1;4u", 8)]);
        assert_eq!(k.owner(), Some(7), "an unknown mode changes nothing");
    }

    #[test]
    fn each_screen_has_its_own_flags_and_a_reset_clears_both() {
        let k = after(&[(b"\x1b[?1049h\x1b[>1u", 7), (b"\x1b[?1049l", 8)]);
        assert_eq!(k.owner(), None, "the primary screen has none");
        let k = after(&[
            (b"\x1b[?1049h\x1b[>1u", 7),
            (b"\x1b[?1049l", 8),
            (b"\x1b[?2004;1047h", 8),
        ]);
        assert_eq!(k.owner(), Some(7), "the alternate screen kept its own");
        let k = after(&[(b"\x1b[>1u", 7), (b"\x1bc", 8)]);
        assert_eq!(k.owner(), None);
    }

    #[test]
    fn other_sequences_and_text_change_nothing() {
        let k = after(&[
            (b"\x1b[>1u", 7),
            (
                b"\x1b[u\x1b[?u\x1b[2;3H\x1b[>4;1m\x1b]0;<u\x07[<u\x1b[<:1u\x1b[ <u",
                8,
            ),
        ]);
        assert_eq!(k.owner(), Some(7));
        let k = after(&[(b"\x1b[>1\x18u", 7)]);
        assert_eq!(k.owner(), None, "a cancelled push is none");
        let k = after(&[(b"\x1b[>1\nu", 7)]);
        assert_eq!(
            k.owner(),
            Some(7),
            "a control within a sequence runs and the sequence goes on"
        );
    }

    #[test]
    fn the_pair_is_said_once_flags_change_and_not_before() {
        let mut info = vec![(KITTY_OWNER.to_string(), "5".to_string())];
        let mut k = KittyKeys::default();
        k.read(b"text", 7);
        k.note(&mut info);
        assert_eq!(
            info,
            [(KITTY_OWNER.to_string(), "5".to_string())],
            "a handed pair stays"
        );
        k.read(b"\x1b[>1u", 7);
        k.note(&mut info);
        assert_eq!(info, [(KITTY_OWNER.to_string(), "7".to_string())]);
        k.read(b"\x1b[<u", 7);
        k.note(&mut info);
        assert!(info.is_empty(), "nobody's flags, no pair");
    }
}
