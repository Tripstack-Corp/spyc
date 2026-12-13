//! Where a write is, for `mcp_answer_guard`: a file's production half read
//! by words and brackets, not parsed as Rust. A place is the function whose
//! body holds a write, the arm of the outermost `match` there, and the
//! `macro_rules!` and the closure that hold it.

use crate::shown_guard::{find_all, ident};

/// Where `fn name` is defined in `code`, at the `fn`.
pub(super) fn definition(code: &[char], name: &str) -> Option<usize> {
    find_all(code, &format!("fn {name}"))
        .into_iter()
        .find(|&at| {
            code.get(at + 3 + name.chars().count())
                .is_none_or(|&c| !ident(c))
        })
}

/// The body of the function defined at `at`: from its first `{` to the
/// brace that closes it, literals and comments blanked.
pub(super) fn body(code: &[char], at: usize) -> String {
    let (open, close) = block_after(code, at).expect("a function has a body");
    code[open..=close].iter().collect()
}

/// The place [`enclosing`] names for what is in no function's body: a
/// macro's body between two functions, say.
const OUTSIDE: &str = "(outside every function)";

/// The bracket that closes the `(`, `[` or `{` at `open`, in code whose
/// literals and comments are blank.
fn closing(code: &[char], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (i, &c) in code.iter().enumerate().skip(open) {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

/// The first `{` after `from` outside parentheses and brackets, and the
/// brace that closes it; `None` when a `;` comes first (a declaration).
fn block_after(code: &[char], from: usize) -> Option<(usize, usize)> {
    let mut depth = 0usize;
    for (i, &c) in code.iter().enumerate().skip(from) {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            '{' if depth == 0 => return Some((i, closing(code, i)?)),
            ';' if depth == 0 => return None,
            _ => {}
        }
    }
    None
}

/// Each place in `code[..upto]` that `keyword` is written as a word, with
/// whitespace after it.
fn keywords(code: &[char], keyword: &str, upto: usize) -> Vec<usize> {
    let len = keyword.chars().count();
    find_all(&code[..upto], keyword)
        .into_iter()
        .filter(|&i| i == 0 || !ident(code[i - 1]))
        .filter(|&i| code.get(i + len).is_some_and(|c| c.is_whitespace()))
        .collect()
}

/// The function whose body holds `at`, the innermost when one is defined
/// inside another, and that body's braces; [`OUTSIDE`] and the whole file
/// when no function's body holds it, whatever `fn` comes before it.
fn enclosing(code: &[char], at: usize) -> (String, (usize, usize)) {
    keywords(code, "fn", at)
        .into_iter()
        .rev()
        .find_map(|i| {
            let name: String = code[i + 2..]
                .iter()
                .skip_while(|c| c.is_whitespace())
                .take_while(|&&c| ident(c))
                .collect();
            let (open, close) = block_after(code, i)?;
            (!name.is_empty() && open < at && at < close).then_some((name, (open, close)))
        })
        .unwrap_or_else(|| (OUTSIDE.to_owned(), (0, code.len())))
}

/// A file's production half as the scan reads it: its text with comments
/// blanked and literals kept, and its code with both blanked, char for char.
pub(super) struct Source {
    pub(super) path: String,
    pub(super) text: Vec<char>,
    pub(super) code: Vec<char>,
}

/// `src`, the file at `path`, as the scan reads it.
pub(super) fn source(path: &str, src: &str) -> Source {
    let half = crate::guard_support::production_half(src);
    let text: Vec<char> = crate::guard_support::without_comments(&half)
        .chars()
        .collect();
    let code: Vec<char> = crate::guard_support::code_only(&half).chars().collect();
    assert_eq!(
        text.len(),
        code.len(),
        "premise: both keep each char's place"
    );
    Source {
        path: path.into(),
        text,
        code,
    }
}

/// One arm of a match: where its pattern starts, its `=>`, and where its
/// body ends. `arrow` is `None` when the arm can't be told from the next:
/// no `=>`, or one met in its body, which a missing comma lets through.
struct Arm {
    from: usize,
    arrow: Option<usize>,
    end: usize,
}

/// The first `=>` in `code[from..to]` outside brackets.
fn arrow_in(code: &[char], from: usize, to: usize) -> Option<usize> {
    let mut depth = 0i32;
    for (i, &c) in code.iter().enumerate().take(to).skip(from) {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            '=' if depth == 0 && code.get(i + 1) == Some(&'>') => return Some(i),
            _ => {}
        }
    }
    None
}

/// Where an arm's body that isn't a block ends: at its `,` outside
/// brackets, or at `to`; false when a `=>` comes first.
fn expression_end(code: &[char], from: usize, to: usize) -> (usize, bool) {
    let mut depth = 0i32;
    for (i, &c) in code.iter().enumerate().take(to).skip(from) {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            ',' if depth == 0 => return (i, true),
            '=' if depth == 0 && code.get(i + 1) == Some(&'>') => return (i, false),
            _ => {}
        }
    }
    (to, true)
}

/// The arms of the match whose braces are at `open` and `close`.
fn arms(file: &Source, open: usize, close: usize) -> Vec<Arm> {
    let (code, text) = (&file.code, &file.text);
    let skip = |mut i: usize, commas: bool| {
        while i < close && (text[i].is_whitespace() || (commas && text[i] == ',')) {
            i += 1;
        }
        i
    };
    let mut out = Vec::new();
    let mut i = skip(open + 1, true);
    while i < close {
        let from = i;
        let Some(arrow) = arrow_in(code, from, close) else {
            out.push(Arm {
                from,
                arrow: None,
                end: close,
            });
            break;
        };
        let start = skip(arrow + 2, false);
        let (end, whole) = if code[start] == '{' {
            (closing(code, start).map_or(close, |c| c + 1), true)
        } else {
            expression_end(code, start, close)
        };
        out.push(Arm {
            from,
            arrow: whole.then_some(arrow),
            end,
        });
        if !whole {
            break;
        }
        i = skip(end, true);
    }
    out
}

/// The arm of the outermost `match` inside `within` whose braces hold
/// `at`: its pattern as written, every name of an or-pattern and a guard
/// included, quotes dropped and spaces collapsed (`release_worktree |
/// git_diff`); `?` when that match's arms can't be told apart; `None`
/// when no match holds `at`.
fn arm(file: &Source, within: (usize, usize), at: usize) -> Option<String> {
    let code = &file.code;
    let (open, close) = keywords(code, "match", at)
        .into_iter()
        .filter(|&m| m > within.0)
        .find_map(|m| block_after(code, m).filter(|&(open, close)| open < at && at < close))?;
    let found = arms(file, open, close)
        .into_iter()
        .find(|a| a.from <= at && at < a.end);
    let Some(Arm {
        from,
        arrow: Some(arrow),
        ..
    }) = found
    else {
        return Some("?".into());
    };
    let pattern: String = file.text[from..arrow]
        .iter()
        .filter(|&&c| c != '"')
        .collect();
    Some(pattern.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// Each `macro_rules!` body in `code`: its name and its brackets.
pub(super) fn macro_bodies(code: &[char]) -> Vec<(String, usize, usize)> {
    find_all(code, "macro_rules!")
        .into_iter()
        .filter(|&i| i == 0 || !ident(code[i - 1]))
        .filter_map(|i| {
            let after = i + "macro_rules!".len();
            let name: String = code[after..]
                .iter()
                .skip_while(|c| c.is_whitespace())
                .take_while(|&&c| ident(c))
                .collect();
            let open = (after..code.len()).find(|&j| matches!(code[j], '{' | '(' | '['))?;
            Some((name, open, closing(code, open)?))
        })
        .collect()
}

/// Each closure's body in `file`, by its first and last char: a `|` that
/// follows `(`, `,`, `=`, `=>`, `{`, `;`, `[`, `&`, `:`, `move`, `mut` or
/// `return`, its parameters to the next `|`, then a block, or an expression
/// to its `,`, its `;` or the bracket around it.
fn closures(file: &Source) -> Vec<(usize, usize)> {
    let (code, text) = (&file.code, &file.text);
    let mut out = Vec::new();
    let mut i = 0;
    while i < code.len() {
        if code[i] != '|' || (i > 0 && code[i - 1] == '|') || !opens_closure(text, i) {
            i += 1;
            continue;
        }
        let mut j = if code.get(i + 1) == Some(&'|') {
            i + 2
        } else {
            (closure_params_end(code, i + 1) + 1).min(code.len())
        };
        while j < code.len() && code[j].is_whitespace() {
            j += 1;
        }
        if code[j..].starts_with(&['-', '>']) {
            j = (j..code.len())
                .find(|&k| code[k] == '{')
                .unwrap_or(code.len());
        }
        let end = if code.get(j) == Some(&'{') {
            closing(code, j).unwrap_or(code.len())
        } else {
            closure_expression_end(code, j)
        };
        out.push((i, end));
        i = j.max(i + 1);
    }
    out
}

/// Whether the `|` at `at` opens a closure's parameters, by what comes
/// before it: not a value, a literal's quote or a pattern's `)`.
fn opens_closure(text: &[char], at: usize) -> bool {
    let Some(p) = text[..at].iter().rposition(|c| !c.is_whitespace()) else {
        return true;
    };
    match text[p] {
        '(' | ',' | '=' | '{' | ';' | '[' | '&' | ':' => true,
        '>' => p > 0 && text[p - 1] == '=',
        c if ident(c) => {
            let start = text[..p]
                .iter()
                .rposition(|&c| !ident(c))
                .map_or(0, |s| s + 1);
            let word: String = text[start..=p].iter().collect();
            word == "move" || word == "mut" || word == "return"
        }
        _ => false,
    }
}

/// The `|` that closes a closure's parameters begun at `from`.
fn closure_params_end(code: &[char], from: usize) -> usize {
    let mut depth = 0i32;
    for (i, &c) in code.iter().enumerate().skip(from) {
        match c {
            '(' | '[' | '<' => depth += 1,
            ')' | ']' => depth -= 1,
            '>' if code[i - 1] != '-' => depth -= 1,
            '|' if depth <= 0 => return i,
            _ => {}
        }
    }
    code.len()
}

/// Where a closure's body that isn't a block ends.
fn closure_expression_end(code: &[char], from: usize) -> usize {
    let mut depth = 0i32;
    for (i, &c) in code.iter().enumerate().skip(from) {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' | ',' | ';' if depth == 0 => return i,
            ')' | ']' | '}' => depth -= 1,
            _ => {}
        }
    }
    code.len()
}

/// Where `at` is: its function (or [`OUTSIDE`]); the arm of the outermost
/// match there that holds it; the `macro_rules!` whose body holds it; and
/// `closure` when a closure's body holds it, which can carry it anywhere.
pub(super) fn place(file: &Source, at: usize) -> String {
    let (function, body) = enclosing(&file.code, at);
    let mut place = function;
    if let Some(arm) = arm(file, body, at) {
        place = format!("{place}/{arm}");
    }
    if let Some((name, ..)) = macro_bodies(&file.code)
        .into_iter()
        .find(|&(_, open, close)| open < at && at < close)
    {
        place = format!("{place}/macro_rules! {name}");
    }
    if closures(file)
        .iter()
        .any(|&(from, to)| from < at && at < to)
    {
        place.push_str("/closure");
    }
    place
}

/// Whether the name that ends at `end` is called: `(` next, past any
/// whitespace (a blanked comment is whitespace) and a turbofish
/// (`send_result::<W>(`).
pub(super) fn called(code: &[char], end: usize) -> bool {
    let next = |from: usize| (from..code.len()).find(|&i| !code[i].is_whitespace());
    let Some(mut at) = next(end) else {
        return false;
    };
    if code[at..].starts_with(&[':', ':']) {
        let Some(open) = next(at + 2).filter(|&i| code[i] == '<') else {
            return false;
        };
        let mut depth = 0usize;
        let Some(close) = (open..code.len()).find(|&i| {
            match code[i] {
                '<' => depth += 1,
                '>' if code[i - 1] != '-' => depth -= 1,
                _ => {}
            }
            depth == 0
        }) else {
            return false;
        };
        let Some(after) = next(close + 1) else {
            return false;
        };
        at = after;
    }
    code[at] == '('
}

/// Whether the word at `at` is a function's name where it is defined:
/// `fn`, as a word, before it.
pub(super) fn defined_at(code: &[char], at: usize) -> bool {
    let Some(end) = code[..at].iter().rposition(|c| !c.is_whitespace()) else {
        return false;
    };
    end >= 1 && code[end - 1] == 'f' && code[end] == 'n' && (end < 2 || !ident(code[end - 2]))
}

/// Whether `at` is inside a `use` declaration.
pub(super) fn in_use(code: &[char], at: usize) -> bool {
    find_all(&code[..at], "use ")
        .into_iter()
        .rfind(|&i| i == 0 || !ident(code[i - 1]))
        .is_some_and(|i| !code[i..at].contains(&';'))
}

/// Whether the word that ends at `end` is followed by `as`, a rename.
pub(super) fn renamed(code: &[char], end: usize) -> bool {
    let Some(at) = (end..code.len()).find(|&i| !code[i].is_whitespace()) else {
        return false;
    };
    code[at..].starts_with(&['a', 's']) && code.get(at + 2).is_none_or(|&c| !ident(c))
}
