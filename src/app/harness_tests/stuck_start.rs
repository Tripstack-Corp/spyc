//! What a tab's start is doing when a wait for its pane reaches the hang guard
//! (#1911), for the failure to say.

use std::path::Path;

use super::*;

/// What a tab's start is doing when a wait for its pane reaches the hang
/// guard (#1911): this process's threads and the processes below it, the
/// jars' directories, each jar's record, and the tab's screen.
pub(in crate::app) fn pane_start_dump(app: &mut App) -> String {
    use std::fmt::Write as _;
    let mut out = String::from("\n=== what the tab's start is doing\n");
    dump_threads(&mut out);
    dump_processes(&mut out);
    if let Some(place) = app.runtime.jar_place.clone() {
        for dir in place.dirs.iter().chain([&place.tokens]) {
            dump_listing(&mut out, dir);
        }
        if let Some(sockets) = place.dirs.last() {
            dump_records(&mut out, sockets);
        }
    }
    let shown = app.runtime.project_mut().pane_tabs.as_mut().map(|t| {
        t.active()
            .with_screen(crate::pane::engine::TerminalScreen::contents)
    });
    let _ = writeln!(
        out,
        "--- the tab's screen\n{}",
        shown.unwrap_or_default().trim_end()
    );
    out
}

/// `path`'s text, trimmed, or why it can't be read.
fn dump_read(path: &Path) -> String {
    std::fs::read_to_string(path).map_or_else(|e| format!("<{e}>"), |s| s.trim_end().to_owned())
}

/// The numbered entries of `dir`, in order.
fn numbered(dir: &Path) -> Vec<u32> {
    let mut ids: Vec<u32> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|e| e.file_name().to_str()?.parse().ok())
        .collect();
    ids.sort_unstable();
    ids
}

/// Each thread of this process: its name, state, what the kernel has it
/// wait in, its system call, and its kernel stack where that can be read.
fn dump_threads(out: &mut String) {
    use std::fmt::Write as _;
    let _ = writeln!(out, "--- threads of pid {}", std::process::id());
    let tasks = Path::new("/proc/self/task");
    for tid in numbered(tasks) {
        let d = tasks.join(tid.to_string());
        let stat = dump_read(&d.join("stat"));
        let state = stat
            .rsplit_once(')')
            .and_then(|(_, rest)| rest.split_whitespace().next())
            .unwrap_or("?")
            .to_owned();
        let _ = writeln!(
            out,
            "thread {tid} {} state={state} wchan={} syscall={}",
            dump_read(&d.join("comm")),
            dump_read(&d.join("wchan")),
            dump_read(&d.join("syscall")),
        );
        let stack = dump_read(&d.join("stack"));
        if !stack.starts_with('<') {
            for line in stack.lines() {
                let _ = writeln!(out, "    {line}");
            }
        }
    }
}

/// Every process below this one: pid, parent, state, wait and command line.
fn dump_processes(out: &mut String) {
    use std::fmt::Write as _;
    let proc_dir = Path::new("/proc");
    let rows: Vec<(u32, u32, String)> = numbered(proc_dir)
        .into_iter()
        .filter_map(|pid| {
            let stat = std::fs::read_to_string(proc_dir.join(pid.to_string()).join("stat")).ok()?;
            let rest = stat.rsplit_once(')')?.1.to_owned();
            let ppid = rest.split_whitespace().nth(1)?.parse().ok()?;
            Some((pid, ppid, rest))
        })
        .collect();
    let mut ours = vec![std::process::id()];
    let mut grew = true;
    while grew {
        grew = false;
        for (pid, ppid, _) in &rows {
            if ours.contains(ppid) && !ours.contains(pid) {
                ours.push(*pid);
                grew = true;
            }
        }
    }
    let _ = writeln!(out, "--- processes below this one");
    for (pid, ppid, rest) in rows.iter().filter(|(p, _, _)| ours[1..].contains(p)) {
        let d = proc_dir.join(pid.to_string());
        let cmdline: String = std::fs::read(d.join("cmdline"))
            .unwrap_or_default()
            .iter()
            .map(|&b| if b == 0 { ' ' } else { char::from(b) })
            .take(200)
            .collect();
        let state = rest.split_whitespace().next().unwrap_or("?");
        let _ = writeln!(
            out,
            "pid {pid} ppid {ppid} state={state} wchan={} syscall={} {cmdline}",
            dump_read(&d.join("wchan")),
            dump_read(&d.join("syscall")),
        );
    }
}

/// What `dir` holds: each entry's name, type and size.
fn dump_listing(out: &mut String, dir: &Path) {
    use std::fmt::Write as _;
    let _ = writeln!(out, "--- {}", dir.display());
    let Ok(entries) = std::fs::read_dir(dir) else {
        let _ = writeln!(out, "    <can't read>");
        return;
    };
    let mut lines: Vec<String> = entries
        .filter_map(Result::ok)
        .map(|e| {
            let kind = e.file_type().map_or("?", |t| {
                if t.is_dir() {
                    "dir"
                } else if t.is_symlink() {
                    "link"
                } else if std::os::unix::fs::FileTypeExt::is_socket(&t) {
                    "socket"
                } else {
                    "file"
                }
            });
            let size = e.metadata().map_or(0, |m| m.len());
            format!("    {} {kind} {size}", e.file_name().to_string_lossy())
        })
        .collect();
    lines.sort();
    for line in lines {
        let _ = writeln!(out, "{line}");
    }
}

/// Each jar's record in `sockets`, its last 3,000 characters.
fn dump_records(out: &mut String, sockets: &Path) {
    use std::fmt::Write as _;
    for entry in std::fs::read_dir(sockets)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
    {
        let path = entry.path();
        if path.extension().is_some_and(|x| x == "log") {
            let text = dump_read(&path);
            let from = text.char_indices().rev().nth(2999).map_or(0, |(i, _)| i);
            let tail = &text[from..];
            let _ = writeln!(out, "--- record {}\n{tail}", path.display());
        }
    }
}
