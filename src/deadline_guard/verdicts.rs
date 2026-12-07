//! The clock verdicts in a test's code: each place where a test concludes a
//! fact from the clock rather than from what it waited for (#1839). Read
//! from `guard_support::code_only`'s copy, so comments and strings are
//! never code, and one function at a time, so a name is the binding it has
//! there.
//!
//! A *clock value* is a reading (`Instant::now()`, `.elapsed()`), a
//! parameter of type `Instant`, or a `let` whose value has one outside any
//! call's arguments: `let until = Instant::now() + WAIT`, `let until =
//! start + WAIT`, `start.checked_add(WAIT)`, `let spent = t.elapsed()`,
//! `let late = now > until`. A clock handed to the code under test
//! (`f(Instant::now())`) is an input, not a verdict, so call arguments are
//! left out. A verdict is:
//!
//! - an `assert!` whose condition holds a clock value, or an `assert_eq!`
//!   or `assert_ne!` comparing one (`assert_eq!(now < until, true)`);
//! - an `if` on a clock value whose block, or its `else`, fails
//!   (`panic!`, `unreachable!`, `return Err`, `bail!`);
//! - a `while` on a clock value, or a `while` or `loop` that an `if` on one
//!   breaks, with a failure or an assert later in its block: the loop that
//!   runs out of time and falls through, or breaks out, to the verdict;
//! - a `recv_timeout` read as "it came": `.is_ok()`, `.unwrap()`,
//!   `.expect(…)`, `.ok().expect(…)` or `?` on it, a failing
//!   `.unwrap_or_else(…)`, `matches!(…, Ok(…))` around it, or
//!   `assert_eq!(…, Ok(…))`, there or on the `let` that holds it;
//! - a `recv_timeout` whose timeout fails: a `match` on it with an `Err` or
//!   `Timeout` arm that fails or returns `Err(…)`, an `if let Err(…)` on it
//!   whose block fails, and an `if let Ok(…)` or `let Ok(…) = … else` on it
//!   whose `else` fails.
//!
//! `deadline_guard`'s module doc lists what it can't see.

use crate::guard_support::code_only;

/// The readings of the clock.
const READINGS: &[&str] = &["Instant::now()", ".elapsed()"];

/// What a block that gives up on a deadline does.
const FAILS: &[&str] = &[
    "panic!",
    "unreachable!",
    "return Err",
    "bail!",
    "assert!(false",
];

/// What, later in its block, makes a loop that ran out of time a verdict.
const AFTER_A_LOOP: &[&str] = &["panic!", "unreachable!", "return Err", "bail!", "assert"];

/// The clock verdicts in `src`.
pub fn verdicts(src: &str) -> usize {
    let code = code_only(src);
    functions(&code)
        .into_iter()
        .map(|(signature, body)| {
            let clocks = clock_values(signature, body);
            asserts(body, &clocks)
                + failing_ifs(body, &clocks)
                + loops_that_run_out(body, &clocks)
                + arrivals(body)
                + timeouts_that_fail(body)
        })
        .sum()
}

const fn is_ident(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Where `word` stands in `text` as a word of its own.
fn word_at(text: &str, word: &str) -> Vec<usize> {
    text.match_indices(word)
        .map(|(at, _)| at)
        .filter(|&at| {
            let before = text[..at].bytes().next_back();
            let after = text.as_bytes().get(at + word.len()).copied();
            !before.is_some_and(is_ident) && !after.is_some_and(is_ident)
        })
        .collect()
}

/// Whether `name` stands in `text` as a variable: a word that isn't a
/// field (`.end`) or a path's tail (`::end`).
fn names_variable(text: &str, name: &str) -> bool {
    word_at(text, name)
        .into_iter()
        .any(|at| !text[..at].ends_with('.') && !text[..at].ends_with(':'))
}

/// The index of the bracket closing the one `open` indexes, or the end.
fn closing(text: &str, open: usize) -> usize {
    let mut depth = 0i32;
    for (i, b) in text.bytes().enumerate().skip(open) {
        match b {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                depth -= 1;
                if depth == 0 {
                    return i;
                }
            }
            _ => {}
        }
    }
    text.len()
}

/// The index of the first of `stops` in `text` outside any brackets.
fn top_level(text: &str, stops: &[u8]) -> Option<usize> {
    let mut depth = 0i32;
    for (i, b) in text.bytes().enumerate() {
        match b {
            b'(' | b'[' => depth += 1,
            b')' | b']' => depth -= 1,
            _ if depth == 0 && stops.contains(&b) => return Some(i),
            _ => {}
        }
    }
    None
}

/// Each function of `code`: its signature and its body, outermost only.
fn functions(code: &str) -> Vec<(&str, &str)> {
    let mut out = Vec::new();
    let mut from = 0;
    for at in word_at(code, "fn") {
        if at < from {
            continue;
        }
        let rest = &code[at..];
        let Some(open) = top_level(rest, b"{;").filter(|&o| rest.as_bytes()[o] == b'{') else {
            continue;
        };
        let close = closing(rest, open);
        out.push((&rest[..open], &rest[(open + 1).min(close)..close]));
        from = at + close;
    }
    out
}

/// `text` with every call's arguments left out: `f(a, b)` reads `f()`,
/// as does a macro's. A parenthesized expression keeps its inside.
fn without_arguments(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    let mut kept = 0;
    while i < bytes.len() {
        let call = bytes[i] == b'('
            && i > 0
            && (is_ident(bytes[i - 1])
                || bytes[i - 1] == b'>'
                || (bytes[i - 1] == b'!' && i > 1 && is_ident(bytes[i - 2])));
        if call {
            out.push_str(&text[kept..=i]);
            i = closing(text, i);
            kept = i;
        } else {
            i += 1;
        }
    }
    out.push_str(&text[kept.min(text.len())..]);
    out
}

/// Whether `expr` holds a clock value outside any call's arguments.
fn holds_clock(expr: &str, clocks: &[&str]) -> bool {
    let bare = without_arguments(expr);
    READINGS.iter().any(|r| bare.contains(r)) || clocks.iter().any(|c| names_variable(&bare, c))
}

/// The names that hold a clock value in a function: its `Instant`
/// parameters, then each `let` in order whose value holds one.
fn clock_values<'a>(signature: &'a str, body: &'a str) -> Vec<&'a str> {
    let mut names = Vec::new();
    if let Some(open) = signature.find('(') {
        let params = &signature[open + 1..closing(signature, open).min(signature.len())];
        for param in params.split(',') {
            if let Some((name, ty)) = param.split_once(':')
                && ty.contains("Instant")
            {
                names.push(name.trim().trim_start_matches("mut ").trim());
            }
        }
    }
    for at in word_at(body, "let") {
        let rest = body[at + 3..].trim_start();
        let rest = rest.strip_prefix("mut ").unwrap_or(rest).trim_start();
        let len = rest.bytes().take_while(|b| is_ident(*b)).count();
        let after = rest[len..].trim_start();
        if len == 0 || !(after.starts_with('=') || after.starts_with(':')) {
            continue;
        }
        let Some(eq) = after.find('=') else { continue };
        let value = &after[eq + 1..];
        let value = &value[..top_level(value, b";").unwrap_or(value.len())];
        if holds_clock(value, &names) {
            names.push(&rest[..len]);
        }
    }
    names
}

/// A macro call's arguments, split at their top-level commas.
fn macro_arguments(text: &str, open: usize) -> Vec<&str> {
    let inner = &text[open + 1..closing(text, open).min(text.len())];
    let mut args = Vec::new();
    let mut rest = inner;
    while let Some(comma) = top_level(rest, b",") {
        args.push(&rest[..comma]);
        rest = &rest[comma + 1..];
    }
    args.push(rest);
    args
}

/// Whether `expr` compares: a `<` or `>` that isn't an arrow.
fn compares(expr: &str) -> bool {
    let plain = expr.replace("->", "").replace("=>", "");
    plain.contains('<') || plain.contains('>')
}

/// The asserts that conclude from a clock value.
fn asserts(body: &str, clocks: &[&str]) -> usize {
    let plain = body
        .match_indices("assert!(")
        .filter(|(at, m)| {
            let open = at + m.len() - 1;
            macro_arguments(body, open)
                .first()
                .is_some_and(|cond| holds_clock(cond, clocks))
        })
        .count();
    let paired = ["assert_eq!(", "assert_ne!("]
        .iter()
        .flat_map(|m| body.match_indices(m))
        .filter(|(at, m)| {
            let open = at + m.len() - 1;
            macro_arguments(body, open)
                .iter()
                .take(2)
                .any(|arg| holds_clock(arg, clocks) && compares(&without_arguments(arg)))
                || came_as_ok(&macro_arguments(body, at + m.len() - 1))
        })
        .count();
    plain + paired
}

/// Whether a pair of `assert_eq!` arguments takes a `recv_timeout` as having
/// come: one receives, the other is `Ok(…)`.
fn came_as_ok(args: &[&str]) -> bool {
    let pair = &args[..args.len().min(2)];
    pair.iter().any(|a| a.contains(".recv_timeout("))
        && pair.iter().any(|a| a.trim_start().starts_with("Ok("))
}

/// The condition and block of each `keyword` (`if`, `while`) in `body`
/// that isn't a `let` pattern: (condition, block start, block end).
fn conditionals<'a>(body: &'a str, keyword: &str) -> Vec<(&'a str, usize, usize)> {
    let mut out = Vec::new();
    for at in word_at(body, keyword) {
        let start = at + keyword.len();
        let rest = &body[start..];
        if rest.trim_start().starts_with("let ") {
            continue;
        }
        let Some(open) = top_level(rest, b"{;").filter(|&o| rest.as_bytes()[o] == b'{') else {
            continue;
        };
        let close = closing(body, start + open);
        out.push((&rest[..open], start + open, close));
    }
    out
}

/// Whether `block` gives up: a failure anywhere in it.
fn fails(block: &str) -> bool {
    FAILS.iter().any(|f| block.contains(f))
}

/// The `if`s on a clock value whose block, or its `else`, fails.
fn failing_ifs(body: &str, clocks: &[&str]) -> usize {
    conditionals(body, "if")
        .into_iter()
        .filter(|(cond, open, close)| {
            if !holds_clock(cond, clocks) {
                return false;
            }
            let block = &body[*open..*close];
            let after = body[(*close + 1).min(body.len())..].trim_start();
            let otherwise = after
                .strip_prefix("else")
                .map(str::trim_start)
                .filter(|e| e.starts_with('{'))
                .map_or("", |e| &e[..closing(e, 0).min(e.len())]);
            fails(block) || fails(otherwise)
        })
        .count()
}

/// The loops that end on a clock value with a verdict later in their block.
fn loops_that_run_out(body: &str, clocks: &[&str]) -> usize {
    let breaks_on_clock = |inner: &str| {
        conditionals(inner, "if").into_iter().any(|(cond, o, c)| {
            holds_clock(cond, clocks) && !word_at(&inner[o..c], "break").is_empty()
        })
    };
    let timed_whiles = conditionals(body, "while")
        .into_iter()
        .filter(|(cond, open, close)| {
            holds_clock(cond, clocks) || breaks_on_clock(&body[(*open + 1).min(*close)..*close])
        })
        .map(|(_, _, close)| close);
    let timed_loops = word_at(body, "loop").into_iter().filter_map(|at| {
        let open = at + body[at + 4..].find('{')? + 4;
        if !body[at + 4..open].trim().is_empty() {
            return None;
        }
        let close = closing(body, open);
        breaks_on_clock(&body[open + 1..close.min(body.len())]).then_some(close)
    });
    timed_whiles
        .chain(timed_loops)
        .filter(|&close| verdict_follows(&body[(close + 1).min(body.len())..]))
        .count()
}

/// Whether the rest of a loop's block, up to the brace that closes it,
/// holds a verdict.
fn verdict_follows(after: &str) -> bool {
    let mut depth = 0i32;
    let mut end = after.len();
    for (i, b) in after.bytes().enumerate() {
        match b {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                depth -= 1;
                if depth < 0 {
                    end = i;
                    break;
                }
            }
            _ => {}
        }
    }
    AFTER_A_LOOP.iter().any(|v| after[..end].contains(v))
}

/// The `recv_timeout`s read as "it came".
fn arrivals(body: &str) -> usize {
    let count = body
        .match_indices(".recv_timeout(")
        .filter(|&(at, m)| came(after_call(body, at, m)) || inside_ok_match(body, at))
        .count();
    count
        + held(body)
            .into_iter()
            .map(|name| {
                word_at(body, name)
                    .into_iter()
                    .filter(|&at| came(&body[at + name.len()..]) || inside_ok_match(body, at))
                    .count()
            })
            .sum::<usize>()
}

/// The text after the call to the method `m` at `at`.
fn after_call<'a>(body: &'a str, at: usize, m: &str) -> &'a str {
    let close = closing(body, at + m.len() - 1);
    body[(close + 1).min(body.len())..].trim_start()
}

/// The names `let` binds to a `recv_timeout`'s result, left to be read
/// later (`let got = rx.recv_timeout(W);`).
fn held(body: &str) -> Vec<&str> {
    body.match_indices(".recv_timeout(")
        .filter(|&(at, m)| !came(after_call(body, at, m)) && !inside_ok_match(body, at))
        .filter_map(|(at, m)| let_holding(body, at, after_call(body, at, m)))
        .collect()
}

/// Whether the rest of the block `after` runs in gives up: a failure in
/// it, or an `Err(…)` as its value.
fn rest_gives_up(after: &str) -> bool {
    let mut depth = 0i32;
    let mut tail = 0;
    let mut end = after.len();
    for (i, b) in after.bytes().enumerate() {
        match b {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b';' if depth == 0 => tail = i + 1,
            _ => {}
        }
        if depth < 0 {
            end = i;
            break;
        }
    }
    let rest = &after[..end];
    FAILS.iter().any(|f| rest.contains(f)) || rest[tail.min(end)..].trim_start().starts_with("Err(")
}

/// Whether a result is taken as having come: `.is_ok()`, `.unwrap()`,
/// `.expect(…)`, `.ok().expect(…)` or `?` right after it, or an
/// `.unwrap_or_else(…)` that gives up.
fn came(after: &str) -> bool {
    let otherwise = ".unwrap_or_else(";
    [
        ".is_ok()",
        ".unwrap()",
        ".expect(",
        ".ok().expect(",
        ".ok().unwrap()",
        "?",
    ]
    .iter()
    .any(|c| after.starts_with(c))
        || (after.starts_with(otherwise)
            && gives_up(&after[..closing(after, otherwise.len() - 1).min(after.len())]))
}

/// Whether `text` gives up: a failure in it, or an `Err(…)` it returns.
fn gives_up(text: &str) -> bool {
    let value = text.trim_start().trim_start_matches('{').trim_start();
    FAILS.iter().any(|f| text.contains(f)) || value.starts_with("Err(")
}

/// The block of the `else` that `after` opens with, or nothing.
fn else_block(after: &str) -> &str {
    after
        .trim_start()
        .strip_prefix("else")
        .map(str::trim_start)
        .filter(|e| e.starts_with('{'))
        .map_or("", |e| &e[..(closing(e, 0) + 1).min(e.len())])
}

/// The index of `needle` in `text` outside any brackets.
fn level_find(text: &str, needle: &str) -> Option<usize> {
    let mut depth = 0i32;
    for (i, b) in text.bytes().enumerate() {
        if depth == 0 && text.as_bytes()[i..].starts_with(needle.as_bytes()) {
            return Some(i);
        }
        match b {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            _ => {}
        }
    }
    None
}

/// A `match` block's arms: (pattern, body).
fn arms(inner: &str) -> Vec<(&str, &str)> {
    let mut out = Vec::new();
    let mut rest = inner;
    while let Some(arrow) = level_find(rest, "=>") {
        let after = rest[arrow + 2..].trim_start();
        let used = if after.starts_with('{') {
            (closing(after, 0) + 1).min(after.len())
        } else {
            level_find(after, ",").unwrap_or(after.len())
        };
        out.push((&rest[..arrow], &after[..used]));
        let next = after[used..].trim_start();
        rest = next.strip_prefix(',').unwrap_or(next);
    }
    out
}

/// The `recv_timeout`s whose timeout gives up, called in place or read
/// through a name `let` holds it in: a `match` with a failing arm other
/// than an `Ok(…)`, an `if let Err(…)` or an `if … .is_err()` whose block
/// fails, an `if let Ok(…)` or `let Ok(…) = … else` whose `else` fails,
/// and an `if let Ok(…)` that returns, after which the block gives up.
fn timeouts_that_fail(body: &str) -> usize {
    let held = held(body);
    let receives = |text: &str| {
        text.contains(".recv_timeout(") || held.iter().any(|name| names_variable(text, name))
    };
    let read_at_end = |before: &str| {
        before
            .rfind(".recv_timeout(")
            .is_some_and(|at| closing(before, at + 13) + 1 == before.len())
            || held.iter().any(|name| {
                before.ends_with(name)
                    && !before[..before.len() - name.len()].ends_with(|c: char| {
                        c == '.' || c == ':' || c == '_' || c.is_ascii_alphanumeric()
                    })
            })
    };
    let block_after = |rest: &str| top_level(rest, b"{;").filter(|&o| rest.as_bytes()[o] == b'{');
    let matches = word_at(body, "match")
        .into_iter()
        .filter(|&at| {
            let rest = &body[at + 5..];
            let Some(open) = block_after(rest) else {
                return false;
            };
            let close = closing(rest, open).min(rest.len());
            receives(&rest[..open])
                && arms(&rest[(open + 1).min(close)..close])
                    .iter()
                    .any(|(pattern, arm)| {
                        pattern
                            .split('|')
                            .map(str::trim)
                            .any(|alt| !alt.is_empty() && !alt.starts_with("Ok"))
                            && gives_up(arm)
                    })
        })
        .count();
    let if_lets = word_at(body, "if")
        .into_iter()
        .filter(|&at| {
            let Some(rest) = body[at + 2..].trim_start().strip_prefix("let ") else {
                return false;
            };
            let Some(open) = block_after(rest) else {
                return false;
            };
            let Some((pattern, value)) = rest[..open].split_once('=') else {
                return false;
            };
            let close = closing(rest, open).min(rest.len());
            let pattern = pattern.trim();
            receives(value)
                && ((pattern.starts_with("Err") && gives_up(&rest[open..close]))
                    || (pattern.starts_with("Ok") && {
                        let after = &rest[(close + 1).min(rest.len())..];
                        let otherwise = else_block(after);
                        if otherwise.is_empty() {
                            rest[open..close].contains("return") && rest_gives_up(after)
                        } else {
                            gives_up(otherwise)
                        }
                    }))
        })
        .count();
    let is_errs = word_at(body, "if")
        .into_iter()
        .filter(|&at| {
            let rest = body[at + 2..].trim_start();
            let Some(open) = block_after(rest).filter(|_| !rest.starts_with("let ")) else {
                return false;
            };
            let condition = &rest[..open];
            let close = closing(rest, open).min(rest.len());
            condition
                .match_indices(".is_err()")
                .any(|(i, _)| read_at_end(condition[..i].trim_end()))
                && gives_up(&rest[open..close])
        })
        .count();
    let let_elses = word_at(body, "let")
        .into_iter()
        .filter(|&at| {
            let before = body[..at].trim_end();
            if before.ends_with("if") || before.ends_with("while") {
                return false;
            }
            let rest = &body[at + 3..];
            let statement = &rest[..level_find(rest, ";").unwrap_or(rest.len())];
            let Some(otherwise) = level_find(statement, "else") else {
                return false;
            };
            receives(&statement[..otherwise]) && gives_up(else_block(&statement[otherwise..]))
        })
        .count();
    matches + if_lets + let_elses + is_errs
}

/// Whether `at` is inside a `matches!(…, Ok(…))`.
fn inside_ok_match(body: &str, at: usize) -> bool {
    body[..at].match_indices("matches!(").any(|(m, s)| {
        let open = m + s.len() - 1;
        let close = closing(body, open);
        close > at && body[open..close].contains("Ok(")
    })
}

/// The name of the `let` whose whole value is the `recv_timeout` at `at`.
fn let_holding<'a>(body: &'a str, at: usize, after: &str) -> Option<&'a str> {
    if !after.starts_with(';') {
        return None;
    }
    let statement_start = body[..at].rfind([';', '{', '}']).map_or(0, |s| s + 1);
    let statement = body[statement_start..at].trim_start();
    let rest = statement.strip_prefix("let ")?.trim_start();
    let rest = rest.strip_prefix("mut ").unwrap_or(rest);
    let len = rest.bytes().take_while(|b| is_ident(*b)).count();
    (len > 0).then(|| &rest[..len])
}

#[cfg(test)]
mod tests {
    use super::verdicts;

    #[test]
    fn each_shape_that_concludes_from_the_clock_counts_once() {
        for verdict in [
            "fn t() { assert!(Instant::now() < until, \"never\"); }",
            "fn t() { debug_assert!(start.elapsed() < LIMIT); }",
            "fn t() { let until = Instant::now() + WAIT; let now = Instant::now(); assert!(now < until); }",
            "fn t() { let mut end = std::time::Instant::now()\n    + WAIT;\nassert!(\n    end > now,\n    \"x\"\n); }",
            "fn t() { if t.elapsed() >= d { panic!(\"never\") } }",
            "fn t() { let until = Instant::now() + WAIT; if now > until {\n    eprintln!(\"late\");\n    panic!(\"never\");\n} }",
            "fn t() { if ok() { } else if Instant::now() > d { unreachable!() } }",
            "fn t() -> anyhow::Result<()> { if Instant::now() > d { return Err(anyhow!(\"late\")) } Ok(()) }",
            "fn t() { let start = Instant::now(); let until = start + WAIT; assert!(Instant::now() <= until); }",
            "fn t() { let start = Instant::now(); let until = start.checked_add(WAIT).unwrap(); assert!(Instant::now() <= until); }",
            "fn t() { let spent = started.elapsed(); f(); assert!(spent < Duration::from_millis(10)); }",
            "fn t() { let timed_out = start.elapsed() > WAIT; assert!(!timed_out); }",
            "fn t() { assert_eq!(Instant::now() < d, true); }",
            "fn t() { let d = Instant::now() + W; while Instant::now() < d { if done() { return; } sleep(T); } panic!(\"never\"); }",
            "fn t() { let d = Instant::now() + W; while Instant::now() < d { if done() { break; } } assert!(done(), \"x\"); }",
            "fn t() { loop { if done() { break; } if Instant::now() > d { break; } } assert!(done()); }",
            "fn t() { assert!(rx.recv_timeout(W).is_ok(), \"no wake\"); }",
            "fn t() { let got = rx.recv_timeout(W).unwrap(); }",
            "fn t() { rx.recv_timeout(W).expect(\"a message\"); }",
            "fn t() { assert!(matches!(rx.recv_timeout(W), Ok(Event::Done))); }",
            "fn t() { let got = rx.recv_timeout(W); assert!(got.is_ok()); }",
            "fn t(until: Instant) { assert!(Instant::now() < until); }",
            "fn t(until: std::time::Instant) { if now() > until { panic!() } }",
            "fn t() { loop { match rx.recv_timeout(Duration::from_secs(20)) { Ok(Ev::Bytes(b)) => seen.extend(b), Ok(Ev::Closed) => break, Err(e) => panic!(\"never: {e}\"), } } }",
            "fn t() { while !full() { match rx.recv_timeout(WAIT) { Ok(Ev::Bytes(b)) => got.extend(b), Ok(Ev::Closed) | Err(_) => {\n panic!(\"never\")\n } } } }",
            "fn t() -> Result<(), String> { match lines.recv_timeout(WAIT) { Ok(_) => Ok(()), Err(RecvTimeoutError::Disconnected) => Err(\"ended\".into()), Err(RecvTimeoutError::Timeout) => Err(\"stopped\".into()), } }",
            "fn t() { if let Err(e) = rx.recv_timeout(W) { panic!(\"{e}\") } }",
            "fn t() { if let Ok(v) = rx.recv_timeout(W) { use_it(v) } else { panic!() } }",
            "fn t() { let Ok(ev) = rx.recv_timeout(W) else { panic!(\"never\") }; }",
            "fn t() { let v = rx.recv_timeout(W).unwrap_or_else(|e| panic!(\"{e}\")); }",
            "fn t() { let v = rx.recv_timeout(W).ok().expect(\"came\"); }",
            "fn t() { assert_eq!(rx.recv_timeout(W), Ok(3)); }",
            "fn t() { let d = Instant::now() + W; while Instant::now() < d { drain(); if seen() { break; } }\n let out = f();\n assert!(!out.is_empty()); }",
            "fn t() { while !done() { if Instant::now() > d { break } } assert!(done()); }",
            "fn t() { let until = Instant::now() + W; loop { if !busy() || Instant::now() >= until { break; } } let h = read().unwrap_or_else(|| panic!(\"never\")); }",
            "fn t() { if Instant::now() > d { assert!(false, \"late\") } }",
            "fn t() { match rx.recv_timeout(W) { Ok(v) => keep(v), _ => panic!(\"never\") } }",
            "fn t() { match rx.recv_timeout(W) { Ok(v) => keep(v), other => panic!(\"never\") } }",
            "fn t() { let r = rx.recv_timeout(W); match r { Ok(v) => keep(v), Err(e) => panic!(\"{e}\") } }",
            "fn t() { let r = rx.recv_timeout(W); if let Err(e) = r { panic!(\"{e}\") } }",
            "fn t() -> Result<(), String> { let parked = rx.recv_timeout(W); let_go(); if let Ok(at) = parked { drop(at); return Ok(()); }\n poke();\n Err(\"never\".to_string()) }",
            "fn t() -> u8 { if let Ok(v) = rx.recv_timeout(W) { return v; } panic!(\"never\") }",
            "fn t() { if rx.recv_timeout(W).is_err() { panic!(\"never\") } }",
            "fn t() { let r = rx.recv_timeout(W); if r.is_err() { panic!(\"never\") } }",
        ] {
            assert_eq!(verdicts(verdict), 1, "{verdict}");
        }
    }

    #[test]
    fn a_clock_that_concludes_nothing_is_not_counted() {
        for reading in [
            "fn t() { app.started = Instant::now(); }",
            "fn t() { assert!(window_open(Some(Instant::now()), long_ago)); }",
            "fn t() { let n = window(Instant::now()); assert!(n.is_open()); }",
            "fn t() { let until = Instant::now() + WAIT; assert!(seen.end > PRINTED); }",
            "fn t() { let until = Instant::now() + WAIT; assert!(until_done < 3); }",
            "fn t() { if Instant::now() < next { tick(); } }",
            "fn t() { assert_eq!(n, 3); let x = a < b; }",
            "fn a() { let until = Instant::now() + W; }\nfn b() { let until = 3; assert!(until > 2); }",
            "fn t() { // assert!(Instant::now() < until)\n }",
            "fn t() { let s = \"assert!(Instant::now() < until)\"; }",
            "fn t() { assert!(rx.recv_timeout(W).is_err(), \"nothing came\"); }",
            "fn t() { assert_eq!(app.at, Some(Instant::now())); }",
            "fn t() { match rx.recv_timeout(W) { Ok(v) => keep(v), Err(_) => return } }",
            "fn t() { if let Ok(v) = rx.recv_timeout(W) { use_it(v) } }",
            "fn t() { while let Ok(v) = rx.recv_timeout(W) { seen.push(v) } }",
            "fn t() { let d = Instant::now() + W; while Instant::now() < d { tick(); } }",
            "fn t() { loop { if done() { break; } } assert!(done()); }",
            "fn t() { match rx.recv_timeout(W) { Ok(v) => keep(v), _ => {} } }",
            "fn t() { match rx.recv_timeout(W) { Ok(v) => keep(v), Ok(other) => panic!(\"never\"), Err(_) => return } }",
            "fn t() { let r = rx.recv_timeout(W); match r { Ok(v) => keep(v), Err(_) => return } }",
            "fn t() { if let Ok(v) = rx.recv_timeout(W) { return v; } fallback() }",
            "fn t() { if rx.recv_timeout(W).is_err() { retry() } }",
            "fn t() { if other.is_err() { panic!(\"x\") } let r = rx.recv_timeout(W); }",
        ] {
            assert_eq!(verdicts(reading), 0, "{reading}");
        }
    }

    /// The shape #1839 found in `streaming.rs`'s `drain_tests`, as it stood:
    /// a fixed `DEADLINE` and an assert that concludes from it.
    #[test]
    fn the_capture_tests_old_deadline_is_a_verdict() {
        let old = r#"
    const DEADLINE: Duration = Duration::from_secs(20);
    fn drain_until(app: &mut App, what: &str) -> Vec<bool> {
        let deadline = Instant::now() + DEADLINE;
        let mut answers = Vec::new();
        while !done(app) {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            answers.push(drain(app));
        }
        answers
    }
    fn a_capture_past_the_buffer_cap_still_opens_at_its_first_line() {
            let deadline = Instant::now() + DEADLINE;
            while app.runtime.pending_capture.is_some() {
                assert!(Instant::now() < deadline, "the capture never finished");
                app.drain_pending_capture();
            }
    }
    "#;
        assert_eq!(verdicts(old), 2);
    }
}
