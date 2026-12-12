//! What a session's jar that refused to run last wrote to its standard
//! error, on one line, for its start to show (#1742): the jar's last
//! `Error: ` report, or Rust's own report of a panic before the jar set its
//! hook, never Rust's hint on how to see a backtrace nor one of its frames,
//! nor any line that isn't a whole report.

/// The last report in `errors`, a jar's standard error, on one line. Read
/// as written, top to bottom: an `Error: ` report opens only at a line's
/// start and runs to `anyhow`'s backtrace or the next report; a panic,
/// Rust's own report before the jar sets its hook, runs to Rust's own end
/// of it, `Error: ` lines in its message included. The one that starts last
/// is shown; with none, nothing, and the start shows the jar's exit alone.
/// `errors` starts at a line's start (the start's `Own::tail`): a report
/// that starts more than its furthest read (`SAID_WIDE`, 64 KiB) from the
/// end, or whose first line is longer, isn't in it.
pub(super) fn jar_said(errors: &str) -> Option<String> {
    let lines: Vec<&str> = errors.lines().collect();
    let (mut at, mut last) = (0, None);
    while let Some(line) = lines.get(at) {
        at += 1;
        if let Some(report) = head(line) {
            let end = lines[at..]
                .iter()
                .position(|l| report.ends_at(l))
                .map_or(lines.len(), |n| at + n);
            last = Some((report, &lines[at - 1..end]));
            at = end;
        }
    }
    last.map(|(report, span)| match report {
        Report::Error => reported(span),
        Report::Panic => panicked(span),
    })
}

enum Report {
    Error,
    Panic,
}

impl Report {
    /// Whether `line` is past this report: for an `Error: `, `anyhow`'s
    /// backtrace or the next report's head; for a panic, Rust's own end alone.
    fn ends_at(&self, line: &str) -> bool {
        match self {
            Self::Error => line == "Stack backtrace:" || head(line).is_some(),
            Self::Panic => {
                line == "stack backtrace:"
                    || line.starts_with("note: run with `RUST_BACKTRACE=1`")
                    || line.starts_with("note: Some details are omitted")
            }
        }
    }
}

/// The report `line` opens at its first column (`anyhow` indents causes).
fn head(line: &str) -> Option<Report> {
    if line.starts_with("Error: ") {
        Some(Report::Error)
    } else if line.starts_with("thread '") && line.contains(" panicked at ") {
        Some(Report::Panic)
    } else {
        None
    }
}

/// An `Error: ` report: the error, then its causes, joined as `{:#}` does.
fn reported(lines: &[&str]) -> String {
    let mut parts = lines[1..].splitn(2, |l| *l == "Caused by:");
    let message = shown(parts.next().unwrap_or_default());
    let causes = parts.next().unwrap_or_default();
    let causes = numbered(causes).unwrap_or_else(|| shown(causes));
    let error = lines[0].strip_prefix("Error: ").unwrap_or(lines[0]);
    std::iter::once(error.to_string())
        .chain(message)
        .chain(causes)
        .collect::<Vec<_>>()
        .join(": ")
}

/// `causes` as `anyhow`'s numbered list (two or more lines `<indent>N: `
/// counting from 0; a more indented line with no number joins the cause
/// above, after a space), less its numbers; else `None`, kept as written.
fn numbered(causes: &[&str]) -> Option<Vec<String>> {
    let mut list: Vec<(usize, String)> = Vec::new();
    for line in causes.iter().filter(|l| !l.trim().is_empty()) {
        let indent = line.len() - line.trim_start().len();
        match line.trim().split_once(": ") {
            Some((n, cause)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => {
                if n.parse::<usize>() != Ok(list.len()) {
                    return None;
                }
                list.push((indent, cause.to_string()));
            }
            _ => {
                let (_, cause) = list.last_mut().filter(|(at, _)| indent > *at)?;
                cause.push(' ');
                cause.push_str(line.trim());
            }
        }
    }
    (list.len() >= 2).then(|| list.into_iter().map(|(_, cause)| cause).collect())
}

/// `lines` as shown, up to a column-0 `Stack backtrace:` (`anyhow`'s, in a
/// panic's message): trimmed, the empty ones left out.
fn shown(lines: &[&str]) -> Vec<String> {
    lines
        .iter()
        .take_while(|l| **l != "Stack backtrace:")
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect()
}

/// Rust's own report of a panic: where it panicked and its message.
fn panicked(lines: &[&str]) -> String {
    let at = lines[0]
        .split_once(" panicked at ")
        .map_or(lines[0], |(_, at)| at);
    let at = at.strip_suffix(':').unwrap_or(at);
    let message = shown(&lines[1..]);
    if message.is_empty() {
        format!("panicked at {at}")
    } else {
        format!("panicked at {at}: {}", message.join(": "))
    }
}
