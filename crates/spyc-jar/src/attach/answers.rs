//! What a terminal says by itself among what is typed: its answers to what a
//! program asked it, such as where the cursor is.
//!
//! A shell may ask with each prompt, so an answer can be read together with a
//! `^\`, which is then still typed by itself (#2914). The client reads no other
//! meaning into an answer: all of it goes to the program.

use super::DETACH;

/// Whether a read of the terminal ends the attach.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Leaves {
    No,
    /// By the `^\` at this index.
    At(usize),
    /// If what the read ends in is an answer, whose rest is still to come.
    WithTheRest,
}

/// Whether `keys`, one read of the terminal, end the attach: `^\` alone but for the
/// terminal's answers, or, in the `first` read, which holds all that was typed as the
/// client connected (#2617), `^\` the last typed and in no bracketed paste. `cut` is the
/// answer that the read before ended in the middle of ([`cut_in`]).
pub fn leaves(cut: &[u8], keys: &[u8], first: bool) -> Leaves {
    let all = [cut, keys].concat();
    let (typed, unfinished) = typed_in(&all);
    let typed: Vec<usize> = typed.into_iter().filter(|at| *at >= cut.len()).collect();
    let bytes: Vec<u8> = typed.iter().map(|at| all[*at]).collect();
    let last = |mark: &[u8]| bytes.windows(mark.len()).rposition(|w| w == mark);
    let ends = bytes == [DETACH]
        || first && bytes.ends_with(&[DETACH]) && last(b"\x1b[200~") <= last(b"\x1b[201~");
    match typed.last() {
        Some(_) if ends && unfinished.is_some() => Leaves::WithTheRest,
        Some(at) if ends => Leaves::At(at - cut.len()),
        _ => Leaves::No,
    }
}

/// The longest start of an answer that is kept: only a clipboard's is longer.
const CUT_AT_MOST: usize = 4096;

/// The start of an answer that `keys`, read after `cut`, end in the middle of: empty
/// with none, and with one past [`CUT_AT_MOST`].
pub fn cut_in(cut: &[u8], keys: &[u8]) -> Vec<u8> {
    let mut all = [cut, keys].concat();
    let from = typed_in(&all)
        .1
        .filter(|from| all.len() - from <= CUT_AT_MOST);
    all.split_off(from.unwrap_or(all.len()))
}

/// Where in `bytes` what isn't an answer is, and where an unfinished one begins.
fn typed_in(bytes: &[u8]) -> (Vec<usize>, Option<usize>) {
    let mut typed = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        match answer(&bytes[at..]) {
            Answer::Whole(len) => at += len,
            Answer::Cut => return (typed, Some(at)),
            Answer::No => {
                typed.push(at);
                at += 1;
            }
        }
    }
    (typed, None)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Answer {
    /// So many bytes long.
    Whole(usize),
    /// An answer as far as it goes.
    Cut,
    No,
}

/// Whether `bytes` begin with an answer.
fn answer(bytes: &[u8]) -> Answer {
    match bytes {
        [0x1b] => Answer::Cut,
        [0x1b, b'[', rest @ ..] => control(rest),
        // Colours and the clipboard; settings, versions and capabilities; images.
        [0x1b, b']' | b'P' | b'_', rest @ ..] => string(rest, bytes[1] == b']'),
        _ => Answer::No,
    }
}

/// An answer that begins with `ESC [`, from what comes behind that.
fn control(rest: &[u8]) -> Answer {
    let marked = usize::from(matches!(rest.first(), Some(b'?' | b'>' | b'=')));
    let numbers = rest[marked..]
        .iter()
        .take_while(|b| matches!(b, b'0'..=b'9' | b';' | b':'))
        .count();
    let end = marked + numbers;
    let answers = match (&rest[..marked], &rest[end..]) {
        (_, []) => return Answer::Cut,
        (b"" | b"?", [b'$']) if numbers > 0 => return Answer::Cut,
        // The cursor's place, and how the terminal is. A function key typed with a
        // modifier can look like the first: it goes to the program too.
        (b"" | b"?", [b'R' | b'n', ..])
        // What the terminal is.
        | (b"?" | b">" | b"=", [b'c', ..])
        // Its keyboard flags and its limits for images.
        | (b"?", [b'u' | b'S', ..])
        // The window's size.
        | (b"", [b't', ..]) => end + 1,
        // A mode.
        (b"" | b"?", [b'$', b'y', ..]) => end + 2,
        _ => return Answer::No,
    };
    if numbers == 0 {
        return Answer::No;
    }
    Answer::Whole(answers + 2)
}

/// An answer that is a string, from what comes behind its two first bytes, up to its
/// end: `ESC \`, or a bell where one may end it.
fn string(rest: &[u8], bell: bool) -> Answer {
    let Some(len) = rest.iter().position(|b| *b < 0x20) else {
        return Answer::Cut;
    };
    match &rest[len..] {
        [0x07, ..] if bell => Answer::Whole(len + 3),
        [0x1b] => Answer::Cut,
        [0x1b, b'\\', ..] => Answer::Whole(len + 4),
        _ => Answer::No,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What terminals answer: the cursor's place, a status, the colour scheme, what
    /// the terminal is (three), its keyboard flags, the size of its cells, a mode, a
    /// colour (by either end), a setting, its name, an image's.
    const ANSWERS: [&[u8]; 15] = [
        b"\x1b[24;80R",
        b"\x1b[?24;80;1R",
        b"\x1b[0n",
        b"\x1b[?997;1n",
        b"\x1b[?62;22c",
        b"\x1b[>41;354;0c",
        b"\x1bP!|00000000\x1b\\",
        b"\x1b[?0u",
        b"\x1b[6;16;8t",
        b"\x1b[?2026;2$y",
        b"\x1b]11;rgb:1e1e/1e1e/1e1e\x1b\\",
        b"\x1b]10;rgb:ffff/ffff/ffff\x07",
        b"\x1bP1$r0m\x1b\\",
        b"\x1bP>|ghostty 1.3.0\x1b\\",
        b"\x1b_Gi=31;OK\x1b\\",
    ];

    /// What a user types or pastes, or a key's name as a terminal sends it.
    const TYPED: [&[u8]; 14] = [
        b"j",
        b"\r",
        b"\x1b",
        b"\x1bk",
        b"\x1b[A",
        b"\x1b[1;5A",
        b"\x1b[15~",
        b"\x1b[92;5u",
        b"\x1b[<0;10;10M",
        b"\x1b[200~",
        b"\x1b[R",
        b"\x1b]a\r",
        b"\x1bOP",
        "é".as_bytes(),
    ];

    /// `^\` detaches alone, or last of the first read, and never as part of a
    /// paste, whole, or cut before its end's mark.
    #[test]
    fn only_a_typed_detach_key_detaches() {
        for (keys, first, ends) in [
            (&b"\x1c"[..], false, true),
            (b"\x1c", true, true),
            (b"jk\x1c", true, true),
            (b"jk\x1c", false, false),
            (b"\x1cjk", true, false),
            (b"\x1c\x1c", false, false),
            (b"\x1b[200~a paste\x1c", true, false),
            (b"\x1b[200~a\x1cb\x1b[201~", true, false),
            (b"\x1b[200~a paste\x1b[201~\x1c", true, true),
            (b"\x1b[200~a\x1b[201~\x1b[200~b\x1c", true, false),
        ] {
            let at = keys.iter().rposition(|b| *b == DETACH).unwrap();
            let leaves_as = if ends { Leaves::At(at) } else { Leaves::No };
            assert_eq!(
                leaves(b"", keys, first),
                leaves_as,
                "{keys:?}, first: {first}"
            );
        }
    }

    #[test]
    fn an_answer_read_with_the_detach_key_is_no_other_text() {
        for answer in ANSWERS {
            for first in [false, true] {
                let ahead = [answer, answer, b"\x1c"].concat();
                let behind = [b"\x1c", answer].concat();
                let around = [answer, b"\x1c", answer].concat();
                for (keys, at) in [
                    (ahead, 2 * answer.len()),
                    (behind, 0),
                    (around, answer.len()),
                ] {
                    assert_eq!(leaves(b"", &keys, first), Leaves::At(at), "{keys:?}");
                }
            }
        }
    }

    /// The same bytes in two reads, cut anywhere: behind the key the answer's rest is
    /// waited for, and ahead of it the read before had its start.
    #[test]
    fn an_answer_cut_by_a_read_is_no_other_text() {
        for answer in ANSWERS {
            for cut in 1..answer.len() {
                let (start, rest) = answer.split_at(cut);
                let behind = [b"\x1c", start].concat();
                assert_eq!(
                    leaves(b"", &behind, false),
                    Leaves::WithTheRest,
                    "{behind:?}"
                );
                assert_eq!(leaves(b"", start, false), Leaves::No, "{start:?}");
                let had = cut_in(b"", start);
                assert_eq!(had, start);
                // Cut twice, its start is still known.
                for again in 0..rest.len() {
                    let had = cut_in(&had, &rest[..again]);
                    let keys = [&rest[again..], b"\x1c"].concat();
                    let at = Leaves::At(rest.len() - again);
                    assert_eq!(leaves(&had, &keys, false), at, "{had:?}, {keys:?}");
                }
                assert_eq!(cut_in(&had, rest), b"");
            }
        }
    }

    #[test]
    fn what_is_typed_or_pasted_with_the_detach_key_keeps_it() {
        for typed in TYPED {
            for answer in [&b""[..], b"\x1b[1;1R"] {
                let ahead = [answer, typed, b"\x1c", answer].concat();
                assert_eq!(leaves(b"", &ahead, false), Leaves::No, "{ahead:?}");
                let behind = [b"\x1c", typed, answer, b"."].concat();
                assert_eq!(leaves(b"", &behind, false), Leaves::No, "{behind:?}");
            }
        }
        for paste in [
            &b"\x1b[200~\x1c\x1b[201~"[..],
            b"\x1b[200~\x1b[1;1R\x1c\x1b[201~",
            b"a\x1b[1;1R\x1cb",
        ] {
            for first in [false, true] {
                assert_eq!(leaves(b"", paste, first), Leaves::No, "{paste:?}");
            }
        }
    }

    /// An `Esc` or the start of a key read before the detach key isn't part of it.
    #[test]
    fn a_key_read_before_the_detach_key_takes_nothing_of_it() {
        for before in [&b"\x1b"[..], b"\x1b[", b"\x1b]", b"\x1b[1;", b"\x1bP"] {
            let cut = cut_in(b"", before);
            assert_eq!(cut, before);
            assert_eq!(leaves(&cut, b"\x1c", false), Leaves::At(0), "{before:?}");
        }
        let cut = cut_in(b"", b"\x1b[1;");
        assert_eq!(
            leaves(&cut, b"5A\x1c", false),
            Leaves::No,
            "an arrow's rest"
        );
    }
}
