//! Unit tests of the `app` module: registry/quit guards, refresh + post-chord
//! timing, layout, history buckets, and the pure text/format helpers.
//! Nested-module imports use `super::super::` to reach the `app` module from
//! this child.

#[cfg(test)]
mod guard_tests {
    use std::sync::LazyLock;

    /// Anti-monolith guardrail. `app/mod.rs` was a ~12k-line monolith and is
    /// now split into focused `src/app/` modules. This test fails if
    /// `mod.rs` creeps back toward that:
    /// new render/key/command/action/session logic belongs in the
    /// matching child module (or a new one), not appended here.
    ///
    /// If you hit this: extract a module, don't bump the ceiling. The
    /// ceiling sits well below the old monolith and comfortably above
    /// what legitimately stays in `mod.rs` (the `App`/`Runtime`/
    /// `ViewState`/`Message` type defs + small glue — `run` lives in
    /// run.rs, `App::new` in bootstrap.rs), so tripping it means
    /// something that should be its own module landed here instead.
    /// See AGENTS.md → "Keep `src/app/` modularized".
    ///
    /// Ratcheted 4000 → 1500 after the impl-extraction sweep left mod.rs at
    /// ~1076 lines (a guard that allows tripling isn't guarding), then 1500 →
    /// 1350 when it stood at **1495 of 1500**: five lines of headroom, which
    /// turns the next feature into a bump-or-extract decision taken under
    /// deadline.
    ///
    /// Then 1350 → 600, once the reason the file was large got addressed rather
    /// than accommodated: over half of it was `///` field docs on `Runtime` and
    /// `ViewState`, so those two moved to `runtime.rs` / `view_state.rs` and
    /// took their documentation with them. 1127 → 425.
    ///
    /// The ceiling is now generous relative to the file (425 of 600) because
    /// what remains is a genuine module root — the mod graph, the shared
    /// enums, `App` itself, and the glue — and a root should have room to
    /// declare a new module without ceremony. It is still far below what would
    /// let a feature's logic land here.
    #[test]
    fn mod_rs_stays_decomposed() {
        const CEILING: usize = 600;
        let src = include_str!("mod.rs");
        let lines = src.lines().count();
        assert!(
            lines <= CEILING,
            "src/app/mod.rs is {lines} lines, over the {CEILING}-line \
             anti-monolith ceiling. Extract logic into a src/app/ child \
             module instead of growing mod.rs (see AGENTS.md). Don't just \
             raise CEILING."
        );
    }

    /// A user-visible error must carry its CAUSE, not just its context line.
    ///
    /// anyhow's plain `Display` (`{e}`) prints only the OUTERMOST context and
    /// silently drops everything beneath it. That is how `chdir: reading
    /// directory /Users/…/Downloads` reached a user with the actual reason — a
    /// macOS privacy denial — discarded at the final step, even though the error
    /// value carried it the whole way. Fifty flash sites had independently made
    /// the same choice.
    ///
    /// `{e:#}` (the alternate form) renders the full `source()` chain. It is
    /// also safe for a plain `io::Error`, whose `Display` ignores the flag — so
    /// there is no case where the short form is the right one here.
    #[test]
    fn flashed_errors_render_their_whole_chain() {
        // Split so this guard's own source can't match its needle.
        let needle = format!("{}{}", "{e", "}");
        let app = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut offenders = Vec::new();
        scan_rs(&app, &mut |path, src| {
            let lines: Vec<&str> = src.lines().collect();
            for (i, line) in lines.iter().enumerate() {
                let flashes =
                    line.contains("flash_error(format!(") || line.contains("flash_info(format!(");
                if !flashes {
                    continue;
                }
                // Scan the whole call, not just its first line. rustfmt breaks a
                // long flash across lines, which put the opener and the `{e}` on
                // different lines — and a line-at-a-time check saw neither half
                // as a violation. One did exactly that in `effect.rs` while this
                // guard passed.
                let mut depth = 0i32;
                let mut span = String::new();
                for next in &lines[i..] {
                    span.push_str(next);
                    depth += next.chars().filter(|c| *c == '(').count() as i32;
                    depth -= next.chars().filter(|c| *c == ')').count() as i32;
                    if depth <= 0 {
                        break;
                    }
                }
                if span.contains(&needle) {
                    offenders.push(format!(
                        "{}:{}",
                        path.file_name().and_then(|n| n.to_str()).unwrap_or("?"),
                        i + 1
                    ));
                }
            }
        });
        assert!(
            offenders.is_empty(),
            "these flashes drop the error's cause — use `{{e:#}}` so the whole \
             source chain reaches the user:\n  {}",
            offenders.join("\n  ")
        );
    }

    /// What a flash or a noted event says is written to the session's event
    /// log on disk (`app::events`), which outlives the session, so a value the
    /// user meant to keep in memory must not be in it (#1434): a tab's command
    /// goes through `crate::shell::assignments::without_values`, and `:setenv`
    /// names the variable without its value. What is typed at `:` may be such a
    /// command with its `!` forgotten, or have one where an argument belongs: a
    /// function handed it (`TYPED`) names no part of it raw. The scan reads each
    /// call whole, across rustfmt's line breaks; it doesn't see what a message
    /// put together before the call holds.
    #[test]
    fn no_command_or_setenv_value_is_noted_raw() {
        const CALLS: &[&str] = &[
            "flash_info(",
            "flash_error(",
            "note_event(",
            "note_error(",
            ".note(EventKind::",
        ];
        // Names a message never gives raw, wherever it is made.
        const COMMANDS: &[&str] = &["cmd", "command", "input", "args"];
        // The parameters typed text comes in as, and what a function handed it
        // calls a part of it.
        const TYPED: &[&str] = &["args", "arg", "input", "name", "named", "typed", "rest"];
        const PARTS: &[&str] = &["arg", "name", "named", "other", "typed", "rest", "key"];
        // A name that is no typed text or is shown on purpose: its file, the
        // name and a piece of the message.
        const ALLOW: &[(&str, &str, &str)] = &[
            // A `:` command's own name, never a shell command.
            ("commands.rs", "cmd", "expected task id"),
            // A variable's name, a line with a value refused before.
            ("commands.rs", "name", "unsetenv"),
            // The name a session has: one that runs, or one the user gave it.
            ("dispatch.rs", "name", "session name: "),
            ("moved_start.rs", "name", "its session "),
            ("moved_tab.rs", "name", "detaching tab "),
            ("project_move.rs", "name", "detaching project "),
            ("project_move.rs", "name", " is open here too"),
            ("project_move.rs", "name", "attach tab: "),
            ("project_move.rs", "name", " is this session"),
            ("project_move.rs", "name", " is already on its way here"),
            ("project_move.rs", "name", "attaching "),
            // A host the configuration names.
            ("remote_host.rs", "name", ": already connecting"),
            ("remote_host.rs", "name", ": connecting to "),
            // A file's name, typed where one is made.
            ("far_folder.rs", "name", " is a name here"),
            // A command or an action a Lua script names.
            ("lua.rs", "name", " not run: "),
            ("lua.rs", "name", "lua: unknown action "),
            ("lua.rs", "name", "lua: action "),
            // A key of a menu.
            ("fire.rs", "key", "shown_name(label)"),
        ];
        // `{name}` and `{name:?}`, put together here so that this guard's own
        // source holds neither.
        let shows = |span: &str, name: &str| {
            ['}', ':']
                .iter()
                .any(|end| span.contains(&format!("{}{name}{end}", '{')))
        };
        // `{cmd_display}` is a command too, as is any name that starts as one.
        let opens = |name: &str| format!("{}{name}", '{');
        let value = format!("{}{}", "={val", "ue");
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let (mut calls, mut handed_calls, mut offenders) = (0usize, 0usize, Vec::new());
        scan_rs(&src, &mut |path, text| {
            let prod = crate::guard_support::production_half(text);
            let lines: Vec<&str> = prod.lines().collect();
            let mut handed = false;
            for (i, line) in lines.iter().enumerate() {
                if line.contains("fn ") {
                    let ends = |l: &&str| l.trim_end().ends_with(['{', ';', '}']);
                    let last = lines[i..].iter().position(ends).unwrap_or(0);
                    let signature = lines[i..=i + last].join(" ");
                    handed = TYPED
                        .iter()
                        .any(|t| signature.contains(&format!("{t}: &str")));
                }
                if !CALLS.iter().any(|c| line.contains(c)) || line.contains("fn ") {
                    continue;
                }
                calls += 1;
                handed_calls += usize::from(handed);
                let mut depth = 0i32;
                let mut span = String::new();
                for next in &lines[i..] {
                    span.push_str(next);
                    depth += next.chars().filter(|c| *c == '(').count() as i32;
                    depth -= next.chars().filter(|c| *c == ')').count() as i32;
                    if depth <= 0 {
                        break;
                    }
                }
                let file = path.file_name().and_then(|n| n.to_str()).unwrap_or("?");
                let raw = |name: &&&str| {
                    let allowed = |(f, n, piece): &(&str, &str, &str)| {
                        file == *f && **name == *n && span.contains(piece)
                    };
                    (shows(&span, name) || COMMANDS.contains(name) && span.contains(&opens(name)))
                        && !ALLOW.iter().any(allowed)
                };
                let parts = PARTS.iter().filter(|_| handed);
                let mut named: Vec<&str> =
                    COMMANDS.iter().chain(parts).filter(raw).copied().collect();
                if span.contains(&value) {
                    named.push("value");
                }
                let trimmed = |t: &&&str| span.contains(&format!("{t}.trim()"));
                if !span.contains("without_values(") {
                    named.extend(TYPED.iter().filter(|_| handed).filter(trimmed));
                }
                if !named.is_empty() {
                    offenders.push(format!(
                        "{}:{}: {}",
                        path.strip_prefix(&src).unwrap_or(path).display(),
                        i + 1,
                        named.join(", ")
                    ));
                }
            }
        });
        assert!(
            calls > 100 && handed_calls > 20,
            "found only {calls} flash and note calls to check, {handed_calls} of them in \
             functions handed typed text"
        );
        assert!(
            offenders.is_empty(),
            "these flashes or notes write a command, what was typed or a `:setenv` value to \
             the event log; elide it (`without_values`, or name the variable alone):\n  {}",
            offenders.join("\n  ")
        );
    }

    /// What is typed at a prompt is written to its history file (`History::push`), which
    /// outlives the session: a `:setenv` line goes there by its name alone
    /// (`history_entry`, #1434). Every write to a prompt history passes through
    /// `history_entry`; `J`'s jump history keeps directories only.
    #[test]
    fn every_prompt_history_write_names_a_setenv_alone() {
        const ALLOW: &[(&str, &str)] = &[("opening.rs", "jump_history.push(")];
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let (mut writes, mut offenders) = (0usize, Vec::new());
        scan_rs(&src, &mut |path, text| {
            let prod = crate::guard_support::production_half(text);
            let lines: Vec<&str> = prod.lines().collect();
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("?");
            for (i, line) in lines.iter().enumerate() {
                let code = line.split("//").next().unwrap_or_default();
                let write = (code.contains("hist.push(") || code.contains("history.push("))
                    && !code.contains("pager_history.push(");
                if !write || ALLOW.iter().any(|(f, s)| name == *f && code.contains(s)) {
                    continue;
                }
                writes += 1;
                if !lines[i.saturating_sub(4)..=i]
                    .iter()
                    .any(|l| l.contains("history_entry("))
                {
                    offenders.push(format!(
                        "{}:{}",
                        path.strip_prefix(&src).unwrap_or(path).display(),
                        i + 1
                    ));
                }
            }
        });
        assert!(writes >= 1, "found no write to a prompt history to check");
        assert!(
            offenders.is_empty(),
            "these write a prompt's text to its history without `history_entry`:\n  {}",
            offenders.join("\n  ")
        );
    }

    /// Only the loop's drain (`App::drain_pane_output`, `streaming.rs`) calls
    /// `Pane::drain_output`: it takes a program's status reports only from
    /// output it hasn't seen, so any other caller that saw the output first
    /// would leave a report unread (#1435). Every other look calls
    /// `Pane::catch_up`.
    #[test]
    fn only_the_loop_drains_a_panes_output() {
        let needle = format!(".{}(", "drain_output");
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let (mut loops, mut offenders) = (0usize, Vec::new());
        scan_rs(&src, &mut |path, text| {
            // A `tests.rs` is a test module whole.
            if path.file_name().is_some_and(|n| n == "tests.rs") {
                return;
            }
            let prod = crate::guard_support::production_half(text);
            let rel = path
                .strip_prefix(&src)
                .unwrap_or(path)
                .display()
                .to_string();
            for (i, line) in prod.lines().enumerate() {
                let code = line.split("//").next().unwrap_or_default();
                if !code.contains(&needle) {
                    continue;
                }
                if rel == "app/streaming.rs" {
                    loops += 1;
                } else {
                    offenders.push(format!("{rel}:{}", i + 1));
                }
            }
        });
        assert!(
            loops >= 3,
            "found {loops} of the loop's drains in streaming.rs"
        );
        assert!(
            offenders.is_empty(),
            "these drains use up the loop's look at a pane's output; call \
             `catch_up` instead:\n  {}",
            offenders.join("\n  ")
        );
    }

    /// The loop never waits on a PTY child's exit (SPYC-TRAP
    /// `jar-off-the-loop`): a jarred child's `wait` waits on its jar, up to
    /// `EXIT_WAIT` (#1448). A child to reap goes to a thread.
    #[test]
    fn the_loop_never_waits_on_a_pty_childs_exit() {
        let needle = format!(".child.{}(", "wait");
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/app");
        let (mut seen, mut offenders) = (0usize, Vec::new());
        scan_rs(&src, &mut |path, text| {
            seen += 1;
            let prod = crate::guard_support::production_half(text);
            let lines: Vec<&str> = prod.lines().collect();
            for (i, line) in lines.iter().enumerate() {
                let code = line.split("//").next().unwrap_or_default();
                let on_a_thread = lines[i.saturating_sub(3)..i]
                    .iter()
                    .any(|l| l.contains("thread::spawn"));
                if code.contains(&needle) && !on_a_thread {
                    offenders.push(format!(
                        "{}:{}",
                        path.strip_prefix(&src).unwrap_or(path).display(),
                        i + 1
                    ));
                }
            }
        });
        assert!(seen > 100, "scanned only {seen} files");
        assert!(
            offenders.is_empty(),
            "these wait on a PTY child on the loop; reap it on a thread:\n  {}",
            offenders.join("\n  ")
        );
    }

    /// Each `SPYC_PANIC_AT` point (`spyc_jar::panic_at`) is placed once in
    /// the code, and a test under `tests/` names it: a point nothing reaches,
    /// or no test asks for, would be a seam that shows nothing.
    #[test]
    fn every_panic_point_is_placed_and_tested() {
        use spyc_jar::panic_at::Point;
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut code = String::new();
        let mut add = |path: &std::path::Path, text: &str| {
            if !path.ends_with("panic_at.rs") {
                code.push_str(&crate::guard_support::production_half(text));
            }
        };
        scan_rs(&root.join("src"), &mut add);
        scan_rs(&root.join("crates/spyc-jar/src"), &mut add);
        let tests: String = crate::guard_support::tracked_files(root)
            .into_iter()
            .filter(|p| {
                p.strip_prefix(root).is_ok_and(|r| r.starts_with("tests"))
                    && p.extension().is_some_and(|e| e == "rs")
            })
            .filter_map(|p| std::fs::read_to_string(p).ok())
            .collect();
        assert!(!tests.is_empty(), "no tests to read");
        for point in Point::ALL {
            let placed = code
                .matches(&format!("panic_at::Point::{point:?})"))
                .count();
            assert_eq!(placed, 1, "{} is placed {placed} times", point.name());
            assert!(
                tests.contains(&format!("\"{}\"", point.name())),
                "no test under tests/ asks for {}",
                point.name()
            );
        }
    }

    /// A trap named in prose outside `src/` and the jar's crate (a test's
    /// doc, a script, the release workflow, the documents) names one the trap
    /// store keeps: `SPYC-TRAP \`slug\``, `(SPYC-TRAP slug)`,
    /// `ARCHITECTURE.md, slug` and `the \`slug\` trap anchor` all count, and
    /// `docs/architecture/<page>.md, slug` too. A file named before a slug
    /// must be the one that holds it. The code anchors are
    /// `traps_resolve_against_architecture_anchors`'s.
    #[test]
    fn traps_named_in_prose_resolve() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let (named, unknown) = prose_trap_names(root);
        assert!(
            unknown.is_empty(),
            "these name a trap that ARCHITECTURE.md and its docs/architecture/ pages don't \
             keep, or the wrong file for it:\n  {}",
            unknown.join("\n  ")
        );
        assert!(
            named.len() >= 6,
            "found only {} prose names of traps: {named:?}",
            named.len()
        );
    }

    /// The traps named in the prose of the repo at `root`: those that resolve,
    /// and, each with its file, those that don't.
    fn prose_trap_names(root: &std::path::Path) -> (Vec<String>, Vec<String>) {
        let sigil = format!("{}{}", "SPYC-", "TRAP");
        let store = match trap_store(root) {
            Ok(store) => store,
            Err(e) => return (Vec::new(), vec![e]),
        };
        const SKIP: &[&str] = &[
            "src/",
            "crates/spyc-jar/src/",
            "ARCHITECTURE.md",
            ARCH_PAGES,
            "CHANGELOG.md",
            "docs/archive/",
            "docs/drafts/",
            "docs/changelog/",
        ];
        const TEXT: &[&str] = &["md", "rs", "sh", "py", "yml", "yaml", "toml", "applescript"];
        let slug_at = |text: &str| -> Option<String> {
            let start = text.find(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())?;
            let word: String = text[start..]
                .chars()
                .take_while(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '-')
                .collect();
            let before = text[..start].chars().last();
            (word.contains('-')
                && !word.ends_with('-')
                && before != Some('#')
                && before != Some('/'))
            .then_some(word)
        };
        // A file named before a slug: the slug must be in that file.
        let store_file =
            regex::Regex::new(r"ARCHITECTURE\.md|docs/architecture/[A-Za-z0-9_-]+\.md")
                .expect("regex");
        let (mut named, mut unknown) = (Vec::new(), Vec::new());
        for path in crate::guard_support::tracked_files(root) {
            let rel = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .into_owned();
            let text_file = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| TEXT.contains(&e));
            if !text_file || SKIP.iter().any(|s| rel.starts_with(s)) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            let mut found: Vec<(String, Option<&str>)> = Vec::new();
            for (at, _) in text.match_indices(&sigil) {
                let after = &text[at + sigil.len()..];
                // Up to the slug: backticks, a parenthesis, a comment's leader.
                let gap = after
                    .find(|c: char| !(c.is_whitespace() || "`(:#-/".contains(c)))
                    .unwrap_or(after.len());
                if gap <= 12 {
                    found.extend(slug_at(&after[gap..]).map(|s| (s, None)));
                }
            }
            for m in store_file.find_iter(&text) {
                let after = &text[m.end()..];
                let lead: String = after
                    .chars()
                    .take_while(|c| ",( \n#`".contains(*c))
                    .collect();
                if lead.contains(',') || lead.contains('(') {
                    found.extend(slug_at(&after[lead.len()..]).map(|s| (s, Some(m.as_str()))));
                }
            }
            for (at, _) in text.match_indices("trap anchor") {
                let from = (at.saturating_sub(48)..at)
                    .find(|i| text.is_char_boundary(*i))
                    .unwrap_or(at);
                let before = text[from..at].trim_end();
                if let Some(inner) = before.strip_suffix('`')
                    && let Some(open) = inner.rfind('`')
                {
                    found.extend(slug_at(&inner[open + 1..]).map(|s| (s, None)));
                }
            }
            for (slug, file) in found {
                let holders: Vec<&str> = store
                    .iter()
                    .filter(|(s, _)| *s == slug)
                    .map(|(_, f)| f.as_str())
                    .collect();
                match file {
                    _ if holders.is_empty() => unknown.push(format!("{rel}: {slug}")),
                    Some(file) if !holders.contains(&file) => unknown.push(format!(
                        "{rel}: `{file}, {slug}` names the wrong file: {slug} is in {}",
                        holders.join(", ")
                    )),
                    _ => named.push(slug),
                }
            }
        }
        (named, unknown)
    }

    /// A project's `left` / `right` name a SPECIFIC column. Everywhere else a
    /// column is reached by handle — `cur()` / `cur_mut()` for the one the user
    /// is working in, `col(side)` / `get_col(side)` for a named one,
    /// `active_sides()` / `columns_mut()` for every open one — so what a column
    /// holds, or how many there are, changes in `state/mod.rs` rather than at
    /// every caller (#40). Six spawn/restore sites were once stranded on
    /// `state.left.listing.dir`; widening this guard from that one field found
    /// nine more (#502), among them a graveyard purge in `b` that trashed the
    /// entry under `a`'s cursor.
    ///
    /// The columns live on `Project` (#99), so the scan counts a column reached
    /// through one — `state.active_project().left`, a local bound to
    /// `active_project_mut()`, a loop over `open_projects()` — as named off
    /// `state` (see `column_field_receivers`). `state.projects` names a SPECIFIC
    /// project the same way; everywhere reaches the active one through
    /// `active_project()` / `active_project_mut()`, defined beside the column
    /// handles in `state/mod.rs`.
    ///
    /// `ALLOW` is the code that draws or watches each column separately, each
    /// with why. An entry that stops matching fails too, because an exemption
    /// outliving its reason is worse than none: `render/chrome.rs` stayed
    /// exempt as "anchored to the primary column" after #322 made the status bar
    /// follow focus, pre-approving the regression in the file just fixed for it.
    /// Paths are relative to `src/app`, so an entry names exactly one file.
    ///
    /// Inside `state/` the fields are `self.left` / `self.right` / `self.projects`,
    /// and only `state/mod.rs`, where the handles live, may name them.
    ///
    /// Naming the column isn't enough if its rows are then rebuilt through
    /// `rebuild_rows()`, which is the focused one's: a function that names a
    /// `side` rebuilds with `rebuild_rows_for(side)`.
    #[test]
    fn columns_are_addressed_through_handles() {
        const ALLOW: &[(&str, &str)] = &[
            (
                "pager_handler/mod.rs",
                "`active_pager_mut!` borrows `view.projects` alone, so a handler can hold \
                 `pending_history_pick` beside the pager",
            ),
            (
                "render/mod.rs",
                "each column settles its own row cache and grid, in its own rect",
            ),
            ("render/inner.rs", "each column draws into its own rect"),
            (
                "watch.rs",
                "each column's tree and gitdir are watched under their own dedup key",
            ),
        ];
        let app = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/app");
        let mut offenders = Vec::new();
        let mut matched = std::collections::BTreeSet::new();
        let mut wrong_rows = Vec::new();
        scan_rs(&app, &mut |path, src| {
            let rel = path
                .strip_prefix(&app)
                .unwrap_or(path)
                .to_string_lossy()
                .replace('\\', "/");
            let own_fields = rel.starts_with("state/") && rel != "state/mod.rs";
            let production = crate::guard_support::production_half(src);
            wrong_rows.extend(
                focused_rebuilds_naming_a_side(&production)
                    .into_iter()
                    .map(|f| format!("{rel}: {f}")),
            );
            let hits = column_field_receivers(&production)
                .into_iter()
                .filter(|r| {
                    r == "state"
                        || r.ends_with("_state")
                        || r == "view"
                        || r == "runtime"
                        || (own_fields && r == "self")
                })
                .count();
            if hits == 0 {
                return;
            }
            if ALLOW.iter().any(|(p, _)| *p == rel) {
                matched.insert(rel);
            } else {
                offenders.push(format!("{rel} ({hits})"));
            }
        });
        offenders.sort();
        assert!(
            offenders.is_empty(),
            "a column is named directly in: {offenders:?}. Reach it by handle: `cur()` / \
             `cur_mut()` for the focused column (a spawn cwd, a restore target, what an op \
             acts on), `col(side)` / `get_col(side)` for a named one, `active_sides()` / \
             `columns_mut()` for every open one. A project is reached the same way: \
             `state.active_project()`, `runtime.project()`, `view.project()`. If the file \
             draws or watches each column separately, add it to ALLOW with why."
        );
        wrong_rows.sort();
        assert!(
            wrong_rows.is_empty(),
            "these name a `side` and call `rebuild_rows()`, which rebuilds the focused \
             column whichever side they name: {wrong_rows:#?}. Use `rebuild_rows_for(side)`."
        );
        let stale: Vec<&str> = ALLOW
            .iter()
            .map(|(p, _)| *p)
            .filter(|p| !matched.contains(*p))
            .collect();
        assert!(
            stale.is_empty(),
            "these ALLOW entries no longer name a column; drop them: {stale:?}"
        );
    }

    /// A tab's agent has one source, `TabInfo::agent()`. Detecting it from the
    /// tab's `command` field elsewhere answers "what was launched" where the
    /// question is "what runs here", and those stop being the same once a shell
    /// tab can run an agent (#544). A command about to be spawned has no tab
    /// yet, so `agent::detect` on a local `cmd` is fine.
    #[test]
    fn a_tabs_agent_is_asked_of_the_tab() {
        let detect_on_field =
            regex::Regex::new(r"agent::detect\(\s*&[\w.()]*\.command(\.clone\(\))?\s*\)")
                .expect("valid regex");
        let app = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/app");
        let mut offenders = Vec::new();
        scan_rs(&app, &mut |path, src| {
            let production = crate::guard_support::production_half(src);
            for m in detect_on_field.find_iter(&production) {
                let rel = path.trim_prefix(&app).display();
                offenders.push(format!("{rel}: {}", m.as_str()));
            }
        });
        assert!(
            offenders.is_empty(),
            "ask the tab with `info.agent()`, not `agent::detect` on its command: {offenders:?}"
        );
    }

    /// The receiver of each `<recv>.left` / `<recv>.right` / `<recv>.projects`
    /// field access, comments skipped: `self.state.left.cursor` yields `state`.
    /// A longer field (`right_pager`) is not a column. `view` and `runtime`
    /// have no `left`/`right`, so for those receivers a hit is their own
    /// `projects` map named outside its `project()` accessors.
    ///
    /// The columns live on `Project`, so a column reached through a project
    /// has the receiver the project was reached from: `state` in
    /// `self.state.active_project().left`, `self` inside `state/`. That holds
    /// for the call `active_project()` / `active_project_mut()`, a local bound
    /// to one (`let p = …active_project_mut();`, until the next `fn`), and a
    /// loop variable over `open_projects()`. A rustfmt-split chain is joined
    /// first, so a `.left` on its own line sees what it hangs off.
    fn column_field_receivers(src: &str) -> Vec<String> {
        // Made once: a debug build takes longer to make one than to read a file.
        static BIND_LET: LazyLock<regex::Regex> = LazyLock::new(|| {
            regex::Regex::new(
                r"\blet\s+(?:mut\s+)?(\w+)\s*=[^;]*?\b(\w+)\.active_project(?:_mut)?\(\)\s*;",
            )
            .expect("valid regex")
        });
        static BIND_FOR: LazyLock<regex::Regex> = LazyLock::new(|| {
            regex::Regex::new(r"\bfor\s+(\w+)\s+in\s+[^{]*?\b(\w+)\.open_projects(?:_mut)?\(\)")
                .expect("valid regex")
        });
        static FN_START: LazyLock<regex::Regex> = LazyLock::new(|| {
            regex::Regex::new(r"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:(?:const|async|unsafe)\s+)*fn\s+\w")
                .expect("valid regex")
        });
        let ident = |c: char| c.is_ascii_alphanumeric() || c == '_';
        let ident_at_end = |s: &str| -> String {
            let start = s
                .char_indices()
                .rev()
                .find(|&(_, c)| !ident(c))
                .map_or(0, |(i, c)| i + c.len_utf8());
            s[start..].to_string()
        };
        let mut lines: Vec<String> = Vec::new();
        for line in src.lines() {
            let trimmed = line.trim_start();
            if trimmed.starts_with("//") {
                continue;
            }
            let code = line.find(" //").map_or(line, |i| &line[..i]);
            match lines.last_mut() {
                Some(prev) if trimmed.starts_with('.') => prev.push_str(code.trim()),
                _ => lines.push(code.to_string()),
            }
        }
        // (local name, the receiver its project was reached from)
        let mut project_locals: Vec<(String, String)> = Vec::new();
        let mut out = Vec::new();
        for code in &lines {
            if FN_START.is_match(code) {
                project_locals.clear();
            }
            for binding in BIND_LET
                .captures_iter(code)
                .chain(BIND_FOR.captures_iter(code))
            {
                project_locals.push((binding[1].to_string(), binding[2].to_string()));
            }
            for field in [".left", ".right", ".projects"] {
                for (at, _) in code.match_indices(field) {
                    let after = code[at + field.len()..].chars().next();
                    if after.is_some_and(ident) {
                        continue;
                    }
                    let before = &code[..at];
                    let through_call = ["active_project()", "active_project_mut()"]
                        .iter()
                        .find_map(|call| before.strip_suffix(call)?.strip_suffix('.'));
                    if let Some(head) = through_call {
                        out.push(ident_at_end(head));
                        continue;
                    }
                    let receiver = ident_at_end(before);
                    match project_locals
                        .iter()
                        .rev()
                        .find(|(name, _)| *name == receiver)
                    {
                        Some((_, reached_from)) => out.push(reached_from.clone()),
                        None => out.push(receiver),
                    }
                }
            }
        }
        out
    }

    /// A column reached through the active project is still a column. #698
    /// moved `left`/`right` onto `Project`, and the scan read
    /// `self.state.active_project().left` as having no receiver, so the guard
    /// passed every such access without looking.
    #[test]
    fn a_column_reached_through_the_active_project_is_a_state_column() {
        let forms = [
            "let d = &self.state.active_project().left.listing.dir;",
            "let r = self\n    .state\n    .active_project_mut()\n    .right\n    .as_mut();",
            "let p = self.state.active_project_mut();\np.left.cursor.clamp(n);",
            "for project in self.state.open_projects() {\n    seen.push(&project.left.listing.dir);\n}",
            "for project in self.state.open_projects_mut() {\n    project.left.cursor.clamp(n);\n}",
        ];
        for src in forms {
            let receivers = column_field_receivers(src);
            assert!(
                receivers.iter().any(|r| r == "state"),
                "{src:?} → {receivers:?}"
            );
        }
    }

    /// The scan's other edge: a `left` that isn't a column — a geometry
    /// field, a method, a longer field name — names no state column.
    #[test]
    fn a_left_that_is_not_a_column_is_not_a_state_column() {
        let forms = [
            "let x = rect.left + margin.left;",
            "let x = area.left();",
            "let w = self.state.left_width;",
            "let p = layout.split(area);\nlet x = p.left();",
        ];
        for src in forms {
            let receivers = column_field_receivers(src);
            assert!(
                !receivers.iter().any(|r| r == "state"),
                "{src:?} → {receivers:?}"
            );
        }
    }

    /// The functions of `src` that name a `side` and call `rebuild_rows()`, each
    /// by its first line. A field called `side` (`req.side`, `side: req.side`)
    /// isn't one the function holds.
    fn focused_rebuilds_naming_a_side(src: &str) -> Vec<String> {
        static FN_START: LazyLock<regex::Regex> = LazyLock::new(|| {
            regex::Regex::new(
                r"(?m)^[ \t]*(?:pub(?:\([^)]*\))?\s+)?(?:(?:const|async|unsafe)\s+)*fn\s+\w",
            )
            .expect("valid regex")
        });
        static SIDE: LazyLock<regex::Regex> = LazyLock::new(|| {
            regex::Regex::new(r"(?:^|[^.\w])side(?:\s*[,;)}|=]|\s+in\b|\s*:\s*(?:\w+::)*Side\b)")
                .expect("valid regex")
        });
        let code = crate::guard_support::code_only(src);
        let starts: Vec<usize> = FN_START.find_iter(&code).map(|m| m.start()).collect();
        let ends = starts.iter().skip(1).copied().chain([code.len()]);
        starts
            .iter()
            .zip(ends)
            .map(|(&from, to)| &code[from..to])
            .filter(|f| f.contains(".rebuild_rows()") && SIDE.is_match(f))
            .map(|f| f.lines().next().unwrap_or_default().trim().to_string())
            .collect()
    }

    /// Each way a function comes to hold a side is seen, and neither a
    /// neighbour's side nor a field of that name is taken for one.
    #[test]
    fn a_focused_rebuild_beside_a_side_is_seen() {
        let held = [
            "fn f(&mut self, side: Side) {\n    self.rebuild_rows();\n}",
            "pub fn f(\n    &mut self,\n    side: state::Side,\n) {\n    self.state.rebuild_rows();\n}",
            "fn f(&mut self) {\n    let side = self.focused_side();\n    self.rebuild_rows();\n}",
            "fn f(&mut self) {\n    for side in self.active_sides() {\n        self.rebuild_rows();\n    }\n}",
            "fn f(&mut self) {\n    for (side, dir) in reads {\n        self.rebuild_rows();\n    }\n}",
        ];
        for src in held {
            assert_eq!(focused_rebuilds_naming_a_side(src).len(), 1, "{src}");
        }
        let fine = [
            "fn f(&mut self, side: Side) {\n    self.rebuild_rows_for(side);\n}",
            "fn f(&mut self, side: Side) {\n    self.col(side);\n}\nfn g(&mut self) {\n    self.rebuild_rows();\n}",
            "fn f(&mut self) {\n    send(Req { side: req.side, dir });\n    self.rebuild_rows();\n}",
            "fn f(&mut self) {\n    // the other side, as it was\n    self.rebuild_rows();\n}",
        ];
        for src in fine {
            assert!(focused_rebuilds_naming_a_side(src).is_empty(), "{src}");
        }
    }

    #[test]
    fn column_field_receivers_reads_the_receiver_not_the_field() {
        let src = "let a = self.state.left.cursor;\n\
                   b(&app_state.right);\n\
                   self.view.right_pager = None;\n\
                   let r = layout.right?;\n\
                   // self.state.left in a comment\n\
                   x(); // and self.state.right after code\n";
        assert_eq!(
            column_field_receivers(src),
            ["state", "app_state", "layout"]
        );
    }

    /// Every yank goes through `deliver_clipboard`, never `clipboard::copy`.
    ///
    /// `copy` is the *local helper* — it writes the clipboard of the machine spyc
    /// runs on. Over SSH that is the server, where the user can never paste from
    /// it, and the call reports success. `deliver_clipboard` is the seam that
    /// knows about `[clipboard] via`, the user's `command` override, and OSC 52
    /// (which reaches the client terminal). Four yank verbs called `copy`
    /// directly, so `yf`/`yP` behaved and `yp`/`ya`/`^a u`/image-`Y` silently
    /// didn't — the delivery test in `app/clipboard.rs` calls that outcome
    /// "worse than an error".
    #[test]
    fn yanks_go_through_the_one_delivery_seam() {
        // The seam itself, plus the module that defines the helper.
        const ALLOW: &[&str] = &["clipboard.rs"];
        // Split so this guard's own source can't match the needle.
        let needle = format!("{}{}", "clipboard::", "copy(");
        let app = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/app");
        let mut offenders = Vec::new();
        scan_rs(&app, &mut |path, src| {
            let production = crate::guard_support::production_half(src);
            let rel = path
                .strip_prefix(&app)
                .unwrap_or(path)
                .to_string_lossy()
                .into_owned();
            if production.contains(&needle) && !ALLOW.contains(&rel.as_str()) {
                offenders.push(rel);
            }
        });
        offenders.sort();
        assert!(
            offenders.is_empty(),
            "`clipboard::copy` writes the LOCAL clipboard — over SSH that's the \
             server's, and it reports success. Call `self.deliver_clipboard(text)` \
             instead, which honours `[clipboard] via` and OSC 52. Offenders: \
             {offenders:?}"
        );
    }

    /// Every top-level `src/app/<feature>.rs` module must be named in the
    /// AGENTS.md module index: `worktree_clean.rs`, `activity.rs` and
    /// `git_view_session.rs` were once silently absent, so the "map of the
    /// codebase" had holes. A new feature module → add its bullet in the same
    /// PR. Test-only files (`mod_tests.rs` / `test_harness.rs`) are exempt.
    #[test]
    fn every_app_module_is_in_the_agents_index() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let agents = std::fs::read_to_string(root.join("AGENTS.md")).expect("read AGENTS.md");
        let mut missing = Vec::new();
        for entry in std::fs::read_dir(root.join("src/app")).expect("read src/app") {
            let path = entry.expect("dir entry").path();
            // Top-level feature modules only; subdir modules (render/, state/, …)
            // are documented as groups.
            if path.extension().and_then(|e| e.to_str()) != Some("rs") {
                continue;
            }
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if matches!(name, "mod.rs" | "mod_tests.rs" | "test_harness.rs") {
                continue;
            }
            // The index BULLET, not any mention of the name. Three ways this
            // fails open, in increasing subtlety — each one seen in this tree:
            //
            // - a bare `contains` lets a LONGER sibling satisfy a shorter name:
            //   an undocumented `route.rs` is covered by the string
            //   `archive_route.rs` appearing anywhere. So the name is delimited.
            // - a *prose* mention then still counts as documentation. AGENTS.md
            //   names "the `route.rs` template" twice in passages about
            //   `paste_capture.rs` and about pure decisions in general, so
            //   deleting `route.rs`'s own bullet left the guard green. Hence the
            //   bold bullet form, which prose doesn't use.
            // - a same-named module in a SUBDIRECTORY satisfies the top-level
            //   one regardless, because only the basename is compared. The one
            //   live collision (`mouse/route.rs`) is therefore written with its
            //   directory in AGENTS.md; a new one has to be spelled that way too
            //   or it will hold this guard open for its top-level namesake.
            if !agents.contains(&format!("**`{name}`**")) {
                missing.push(name.to_string());
            }
        }
        missing.sort();
        assert!(
            missing.is_empty(),
            "src/app/ feature modules missing from the AGENTS.md module index: {missing:?}. \
             Add a bullet for each, naming the module in BOLD backticks — **`name.rs`**, \
             the form every index entry uses (AGENTS.md → \"Architecture\"). A \
             passing mention in prose deliberately does not count, and a module absent \
             from the map is the worktree_clean.rs gap the June-2026 review caught."
        );
    }

    /// A subdirectory the index documents **per file** must document all of them.
    ///
    /// The guard above skips every subdirectory of `src/app/`, which is what let
    /// `mouse/tab_hit.rs` be added and never appear in the index. Some groups are
    /// deliberately described as a whole (`render/`, `state/`); others are
    /// enumerated file by file (`mouse/`), and only the second kind can be checked
    /// this way.
    ///
    /// Inferring which is which from the doc does not work: the index mentions
    /// files like `render/overlays.rs` and `state/archive.rs` incidentally in other
    /// bullets, so "names any file" reads almost every group as per-file. Hence two
    /// explicit lists — and every subdirectory must appear in exactly one, so a new
    /// one fails this test until someone decides which style it follows. That is
    /// the part that keeps the lists from rotting.
    #[test]
    fn a_per_file_documented_subdir_is_documented_completely() {
        /// Enumerated file-by-file in the index; every file must be named.
        const PER_FILE: &[&str] = &[
            "agent_hud",
            "agent_status",
            "archive",
            "effect",
            "mouse",
            "session_restore",
        ];
        /// Described as a whole; individual files are deliberately not listed.
        const AS_GROUP: &[&str] = &[
            "activity_diagnostics",
            "agent_board",
            "bootstrap",
            "claimed_files",
            "clipboard",
            "codex_pin",
            "commands",
            "config",
            "detach",
            "find_picker",
            "lua",
            "mcp",
            "project_move",
            "remote_hosts",
            "remote_tabs",
            "render",
            "session",
            "sources",
            "state",
            "streaming",
            "tab_completion",
            "key_dispatch",
            "navigate",
            "pager_handler",
            "harness_tests",
            "git_state",
            "git_view_session",
            "graveyard_ops",
            "recently_closed",
            "pane_input",
            "pane_starts",
            "pane_tabs",
            "capture_starts",
            "file_ops",
            "orphan_jars",
            "proc",
            "run",
            "tasks",
            "view_state",
            "watch",
            "wiring",
        ];

        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let agents = std::fs::read_to_string(root.join("AGENTS.md")).expect("read AGENTS.md");
        let mut missing = Vec::new();
        let mut unclassified = Vec::new();

        for entry in std::fs::read_dir(root.join("src/app")).expect("read src/app") {
            let dir = entry.expect("dir entry").path();
            if !dir.is_dir() {
                continue;
            }
            let dir_name = dir
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_string();
            if AS_GROUP.contains(&dir_name.as_str()) {
                continue;
            }
            if !PER_FILE.contains(&dir_name.as_str()) {
                unclassified.push(dir_name);
                continue;
            }
            for file in std::fs::read_dir(&dir).expect("read subdir") {
                let path = file.expect("dir entry").path();
                if path.extension().and_then(|e| e.to_str()) != Some("rs") {
                    continue;
                }
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if name == "tests.rs" || name.ends_with("_tests.rs") || name.starts_with("test_") {
                    continue;
                }
                // Backticked with the extension, or path-qualified — the two forms
                // the index uses for a module. A bare stem would let an unrelated
                // prose mention vouch for a file.
                if !agents.contains(&format!("`{name}`"))
                    && !agents.contains(&format!("{dir_name}/{name}"))
                {
                    missing.push(format!("{dir_name}/{name}"));
                }
            }
        }

        missing.sort();
        unclassified.sort();
        assert!(
            unclassified.is_empty(),
            "new src/app/ subdirectories {unclassified:?} are in neither PER_FILE nor \
             AS_GROUP. Decide how the AGENTS.md index documents them and add them to \
             one — that decision is what this guard exists to force."
        );
        assert!(
            missing.is_empty(),
            "these files sit in a src/app/ subdirectory the AGENTS.md index enumerates \
             file-by-file, but are not named in it: {missing:?}. Add each to its group's \
             bullet, or the group stops being a map."
        );
    }

    /// Load-bearing "trap" anchors are a sparse, machine-checked
    /// *discoverability* signal — NOT a comment-style change. An ordinary "why"
    /// comment stays inline and dense (spyc runs ~22% comment density by
    /// design); a `SPYC-TRAP(<slug>)` marks the rare invariant whose failure is
    /// *silent* — "undo this and queries return wrong rows / the session
    /// crashes only over SSH" — the kind a future edit destroys without
    /// noticing, and which is *harder*, not easier, to find buried in the
    /// comment flood. The terse code anchor derefs to the full rationale in
    /// ARCHITECTURE.md or one of its `docs/architecture/` pages, keyed by the
    /// slug — a stable join that survives the doc being reworded or moved (the
    /// heading text and the file are deliberately NOT the key).
    ///
    /// This guard pins BOTH ends against the slug so a reference can't rot
    /// green: every `SPYC-TRAP(<slug>)` in `src/` or `crates/spyc-jar/src/`
    /// must resolve to a `<!-- SPYC-TRAP: <slug> -->` marker in the store, one
    /// marker across all its files (no dangling code→doc ref, no slug marked
    /// twice), AND every marker must have at least one code
    /// referrer (no orphan store entry). See AGENTS.md → "Load-bearing trap
    /// anchors".
    #[test]
    fn traps_resolve_against_architecture_anchors() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let problems = trap_anchor_problems(root);
        assert!(
            problems.is_empty(),
            "{}\nSee AGENTS.md → \"Load-bearing trap anchors\".",
            problems.join("\n")
        );
    }

    /// What `traps_resolve_against_architecture_anchors` finds wrong in the
    /// repo at `root`: a slug marked twice, a code anchor with no marker, a
    /// marker with no code anchor.
    fn trap_anchor_problems(root: &std::path::Path) -> Vec<String> {
        // Assemble the sigil so this guard's own source (already skipped by
        // `scan_rs`) can never register as an anchor.
        let code_open = format!("{}{}(", "SPYC-", "TRAP");

        // Code side: `SPYC-TRAP(<slug>)` across production src/ and the jar's
        // crate.
        let mut code: Vec<(String, String)> = Vec::new(); // (slug, file)
        let mut collect = |path: &std::path::Path, src: &str| {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_string();
            for slug in slugs_between(src, &code_open, ")") {
                code.push((slug, name.clone()));
            }
        };
        scan_rs(&root.join("src"), &mut collect);
        scan_rs(&root.join("crates/spyc-jar/src"), &mut collect);

        let store = match trap_store(root) {
            Ok(store) => store,
            Err(e) => return vec![e],
        };
        let mut problems = Vec::new();

        // No slug marked twice: an ambiguous deref target.
        let mut marked: std::collections::BTreeMap<&str, Vec<&str>> =
            std::collections::BTreeMap::new();
        for (slug, file) in &store {
            marked.entry(slug).or_default().push(file);
        }
        for (slug, files) in marked.iter().filter(|(_, f)| f.len() > 1) {
            problems.push(format!(
                "`{slug}` is marked {} times, in {}: each slug names one rationale; merge or rename",
                files.len(),
                files.join(", ")
            ));
        }

        // Forward: every code anchor resolves to a store marker.
        let mut dangling: Vec<String> = code
            .iter()
            .filter(|(slug, _)| !marked.contains_key(slug.as_str()))
            .map(|(slug, file)| format!("{slug} ({file})"))
            .collect();
        dangling.sort();
        dangling.dedup();
        if !dangling.is_empty() {
            problems.push(format!(
                "SPYC-TRAP anchor(s) with no `<!-- SPYC-TRAP: <slug> -->` marker in \
                 {TRAP_STORE_NAMES}: {dangling:?}. Add the rationale, keyed by the slug, in \
                 the same commit."
            ));
        }

        // Reverse: every store marker has at least one code referrer.
        let mut orphans: Vec<String> = store
            .iter()
            .filter(|(slug, _)| !code.iter().any(|(s, _)| s == slug))
            .map(|(slug, file)| format!("{slug} ({file})"))
            .collect();
        orphans.sort();
        orphans.dedup();
        if !orphans.is_empty() {
            problems.push(format!(
                "orphan SPYC-TRAP marker(s), with no `SPYC-TRAP(<slug>)` referrer in src/: \
                 {orphans:?}. The code site went away: drop the rationale, or restore the anchor."
            ));
        }
        problems
    }

    /// Where the trap store lives, as a message names it.
    const TRAP_STORE_NAMES: &str = "ARCHITECTURE.md or a docs/architecture/ page";

    /// The directory of ARCHITECTURE.md's pages.
    const ARCH_PAGES: &str = "docs/architecture/";

    /// The trap store: each `<!-- SPYC-TRAP: <slug> -->` marker, with the file
    /// that holds it, in ARCHITECTURE.md and every `docs/architecture/*.md`
    /// page the repo tracks (a page not yet added anchors nothing, as in a
    /// clean clone). It fails closed: a page ARCHITECTURE.md names that the
    /// repo doesn't hold, or the directory named with no page in it, is an
    /// error, where reading the hub alone would pass with the pages unread.
    fn trap_store(root: &std::path::Path) -> Result<Vec<(String, String)>, String> {
        let open = format!("<!-- {}{}: ", "SPYC-", "TRAP");
        let read =
            |rel: &str| std::fs::read_to_string(root.join(rel)).map_err(|e| format!("{rel}: {e}"));
        let hub = read("ARCHITECTURE.md")?;
        let pages: Vec<String> = crate::guard_support::markdown_files(root)
            .into_iter()
            .filter(|f| {
                f.strip_prefix(ARCH_PAGES)
                    .is_some_and(|name| !name.contains('/'))
            })
            .collect();
        let named = regex::Regex::new(r"docs/architecture/(?:[A-Za-z0-9_-]+\.md)?").expect("regex");
        let mut missing: Vec<&str> = named
            .find_iter(&hub)
            .map(|m| m.as_str())
            .filter(|p| match *p {
                ARCH_PAGES => pages.is_empty(),
                page => !pages.iter().any(|q| q == page),
            })
            .collect();
        missing.sort_unstable();
        missing.dedup();
        if !missing.is_empty() {
            return Err(format!(
                "ARCHITECTURE.md names {missing:?}, which the repo doesn't hold, so the trap \
                 guards would read the hub alone: add the page, or fix the name"
            ));
        }
        let mut store = Vec::new();
        for file in std::iter::once("ARCHITECTURE.md".to_string()).chain(pages) {
            let text = if file == "ARCHITECTURE.md" {
                hub.clone()
            } else {
                read(&file)?
            };
            store.extend(
                slugs_between(&text, &open, " -->")
                    .into_iter()
                    .map(|slug| (slug, file.clone())),
            );
        }
        Ok(store)
    }

    /// A repo in a temp dir holding `files`, with the code directories the
    /// trap guards walk; `@T` in a file's text is the trap sigil.
    fn trap_fixture(files: &[(&str, &str)]) -> tempfile::TempDir {
        let sigil = format!("{}{}", "SPYC-", "TRAP");
        let tmp = tempfile::tempdir().expect("tempdir");
        for dir in ["src", "crates/spyc-jar/src"] {
            std::fs::create_dir_all(tmp.path().join(dir)).expect("mkdir");
        }
        for (path, text) in files {
            let path = tmp.path().join(path);
            std::fs::create_dir_all(path.parent().expect("a parent")).expect("mkdir");
            std::fs::write(path, text.replace("@T", &sigil)).expect("write");
        }
        tmp
    }

    const TRAP_HUB: &str =
        "# Hub\nPages: [jar](docs/architecture/jar.md).\n<!-- @T: hub-trap -->\n## Hub trap\n";
    const TRAP_PAGE: &str = "# Jar\n<!-- @T: jar-trap -->\n## Jar trap\n";
    const TRAP_CODE: &str = "// @T(hub-trap): one.\n// @T(jar-trap): two.\n";

    #[test]
    fn a_trap_marked_on_an_architecture_page_resolves() {
        let repo = trap_fixture(&[
            ("ARCHITECTURE.md", TRAP_HUB),
            ("docs/architecture/jar.md", TRAP_PAGE),
            ("src/a.rs", TRAP_CODE),
        ]);
        let problems = trap_anchor_problems(repo.path());
        assert!(problems.is_empty(), "{problems:#?}");
    }

    #[test]
    fn a_slug_marked_on_two_pages_names_both() {
        let repo = trap_fixture(&[
            (
                "ARCHITECTURE.md",
                "# Hub\n[jar](docs/architecture/jar.md) [mcp](docs/architecture/mcp.md)\n<!-- @T: hub-trap -->\n## Hub trap\n",
            ),
            ("docs/architecture/jar.md", TRAP_PAGE),
            ("docs/architecture/mcp.md", TRAP_PAGE),
            ("src/a.rs", TRAP_CODE),
        ]);
        let problems = trap_anchor_problems(repo.path());
        assert_eq!(problems.len(), 1, "{problems:#?}");
        assert!(
            problems[0].contains("`jar-trap` is marked 2 times")
                && problems[0].contains("docs/architecture/jar.md")
                && problems[0].contains("docs/architecture/mcp.md"),
            "{problems:#?}"
        );
    }

    /// The store fails closed: a page the hub names that the repo doesn't
    /// hold would leave the guard reading the hub alone.
    #[test]
    fn a_page_the_hub_names_must_be_there() {
        let repo = trap_fixture(&[
            ("ARCHITECTURE.md", TRAP_HUB),
            ("src/a.rs", "// @T(hub-trap): one.\n"),
        ]);
        let problems = trap_anchor_problems(repo.path());
        assert_eq!(problems.len(), 1, "{problems:#?}");
        assert!(
            problems[0].contains("docs/architecture/jar.md"),
            "{problems:#?}"
        );
        let (_, unknown) = prose_trap_names(repo.path());
        assert!(
            unknown
                .iter()
                .any(|u| u.contains("docs/architecture/jar.md")),
            "{unknown:#?}"
        );
    }

    /// With no pages, and none named, ARCHITECTURE.md is the whole store.
    #[test]
    fn with_no_pages_the_hub_is_the_store() {
        let hub = "# Hub\n<!-- @T: hub-trap -->\n## Hub trap\n";
        let repo = trap_fixture(&[("ARCHITECTURE.md", hub), ("src/a.rs", TRAP_CODE)]);
        let problems = trap_anchor_problems(repo.path());
        assert_eq!(problems.len(), 1, "{problems:#?}");
        assert!(problems[0].contains("jar-trap (a.rs)"), "{problems:#?}");
        let repo = trap_fixture(&[
            ("ARCHITECTURE.md", hub),
            ("src/a.rs", "// @T(hub-trap): one.\n"),
        ]);
        let problems = trap_anchor_problems(repo.path());
        assert!(problems.is_empty(), "{problems:#?}");
    }

    /// A page the repo doesn't track anchors nothing, as in a clean clone.
    #[test]
    fn an_untracked_page_anchors_nothing() {
        use crate::git::test_support::run_git;
        let repo = trap_fixture(&[
            (
                "ARCHITECTURE.md",
                "# Hub\n<!-- @T: hub-trap -->\n## Hub trap\n",
            ),
            ("docs/architecture/jar.md", TRAP_PAGE),
            ("src/a.rs", TRAP_CODE),
        ]);
        run_git(repo.path(), &["init", "-q", "--initial-branch=main"]);
        run_git(repo.path(), &["add", "ARCHITECTURE.md", "src"]);
        let problems = trap_anchor_problems(repo.path());
        assert_eq!(problems.len(), 1, "{problems:#?}");
        assert!(problems[0].contains("jar-trap (a.rs)"), "{problems:#?}");
    }

    /// `<page>.md, slug` names the page that holds the slug: a reference
    /// naming another page, or the hub, for a trap kept elsewhere fails.
    #[test]
    fn a_page_reference_names_the_page_that_holds_the_trap() {
        let repo = trap_fixture(&[
            ("ARCHITECTURE.md", TRAP_HUB),
            ("docs/architecture/jar.md", TRAP_PAGE),
            ("docs/architecture/build.md", "# Build\n"),
            (
                "scripts/ok.sh",
                "# docs/architecture/jar.md, jar-trap\n# ARCHITECTURE.md, hub-trap\n# @T `jar-trap`\n",
            ),
            (
                "scripts/wrong.sh",
                "# ARCHITECTURE.md, jar-trap\n# docs/architecture/build.md, jar-trap\n",
            ),
        ]);
        let (named, unknown) = prose_trap_names(repo.path());
        assert!(
            unknown.iter().all(|u| u.starts_with("scripts/wrong.sh")),
            "{unknown:#?}"
        );
        assert_eq!(unknown.len(), 2, "{unknown:#?}");
        assert_eq!(named.len(), 3, "{named:#?}");
    }

    /// A page is the store, as ARCHITECTURE.md is: its text isn't read as
    /// prose naming a trap.
    #[test]
    fn a_pages_text_is_not_prose() {
        let repo = trap_fixture(&[
            ("ARCHITECTURE.md", TRAP_HUB),
            (
                "docs/architecture/jar.md",
                "# Jar\n<!-- @T: jar-trap -->\n## Jar trap\nLike @T `not-a-trap`.\n",
            ),
        ]);
        let (_, unknown) = prose_trap_names(repo.path());
        assert!(unknown.is_empty(), "{unknown:#?}");
    }

    /// Every `<slug>` framed by `open`…`close`, where a slug is a run of
    /// `[a-z0-9-]`. Anything else (a doc template written `(<slug>)`) is skipped,
    /// so prose examples never register as real anchors.
    fn slugs_between(hay: &str, open: &str, close: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut rest = hay;
        while let Some(i) = rest.find(open) {
            let after = &rest[i + open.len()..];
            let Some(j) = after.find(close) else { break };
            let slug = &after[..j];
            if !slug.is_empty()
                && slug
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            {
                out.push(slug.to_string());
            }
            rest = &after[j + close.len()..];
        }
        out
    }

    /// Recursively read every `.rs` under `dir`, skipping whole-file test
    /// modules (`*_tests.rs`, `mod_tests.rs` / `test_harness.rs`, and `tests/` /
    /// `*_tests/` dirs — they carry no in-file `#[cfg(test)]` marker, so the
    /// production-split heuristic would misread them). Calls `f(path, source)`.
    fn scan_rs(dir: &std::path::Path, f: &mut dyn FnMut(&std::path::Path, &str)) {
        for entry in std::fs::read_dir(dir).expect("read dir") {
            let path = entry.expect("dir entry").path();
            if path.is_dir() {
                let dname = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if dname == "tests" || dname.ends_with("_tests") {
                    continue;
                }
                scan_rs(&path, f);
            } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if name == "mod_tests.rs"
                    || name == "test_harness.rs"
                    || name.ends_with("_tests.rs")
                {
                    continue;
                }
                let src = std::fs::read_to_string(&path).expect("read .rs");
                f(&path, &src);
            }
        }
    }

    /// Reasoning-leakage slop in committed comments — the "thinking out loud"
    /// that LLM authoring leaks into code. The offender that prompted this: a
    /// test debating itself above a one-line assert (five lines of "...let's
    /// check / Actually looking at the code / Wait, actually ..."). It reads as
    /// careless and taints the credibility of the genuine "why" comments around
    /// it. A curated, high-signal phrase list — NOT a density cap, and
    /// deliberately NOT the adverb "actually" (legitimate technical English,
    /// ~55 uses in this tree). See AGENTS.md → "Comments state what IS".
    #[test]
    fn comments_carry_no_reasoning_leakage() {
        // Multi-word deliberation phrases only, so a wrapped doc line or the
        // bare adverb can't false-trip (validated against the whole tree).
        const SLOP: &[&str] = &[
            "wait, actually",
            "let's check",
            "let's see",
            "let me check",
            "let me look",
            "let me think",
            "looking at the code",
            " hmm",
            "i think ",
            "i'm not sure",
            "not sure if",
            "i guess",
            "i suspect",
            "on second thought",
            "never mind",
            "nevermind",
            "scratch that",
            "as i said",
            "so basically",
            "to be honest",
            "honestly,",
            // The temporal shape AGENTS.md names first. It rots the fastest: the
            // three sites this caught all described a "for now" that had been the
            // permanent answer for over a year. The sibling shapes AGENTS.md
            // lists ("until X lands", "with the Y PR") are NOT here — they can't
            // be matched without false-tripping legitimate prose about when a
            // value settles ("holds steady until the fresh result lands"), so
            // that bullet says which half is machine-checked.
            "for now",
        ];
        let manifest = env!("CARGO_MANIFEST_DIR");
        let root = std::path::Path::new(manifest).join("src");
        let mut offenders = Vec::new();
        scan_all_rs(&root, &mut |path, src| {
            // Skip this guard's own home — it spells the phrases out above.
            if path.file_name().and_then(|n| n.to_str()) == Some("mod_tests.rs") {
                return;
            }
            let rel = path.trim_prefix(manifest).display();
            for (i, line) in src.lines().enumerate() {
                let Some(idx) = line.find("//") else { continue };
                let comment = line[idx..].to_ascii_lowercase();
                if let Some(p) = SLOP.iter().find(|p| comment.contains(**p)) {
                    offenders.push(format!("{rel}:{}  ({p})", i + 1));
                }
            }
        });
        offenders.sort();
        assert!(
            offenders.is_empty(),
            "reasoning-leakage in comments — delete it; state the decision or \
             invariant, not the thought process behind it (AGENTS.md → \
             \"Comments state what IS\"):\n{}",
            offenders.join("\n")
        );
    }

    /// No author-identity leak in source home-path literals. About a dozen
    /// fixtures once baked the author's username into a `/Users/<name>` /
    /// `/home/<name>` path — it reads as careless and is brittle. Fixtures use
    /// the `x` placeholder (`/Users/x`) or `tempfile`. This is a **denylist** of
    /// the leaked name forms, not an allowlist of placeholders, so legitimate
    /// fixtures (`/home/me`, `/home/u`, the `/home/résumé` unicode test) pass —
    /// only the author's username trips it (the realistic recurrence: an agent
    /// regenerating an example from the dev's own `$HOME`). Scans `src/**.rs`;
    /// frozen docs (CHANGELOG / docs/archive) keep their historical paths by the
    /// never-reformat convention.
    #[test]
    fn no_author_name_in_home_paths() {
        // The username forms that leaked (the project author). Lowercased match.
        const LEAKED: &[&str] = &["derek", "derekmarshall"];
        let manifest = env!("CARGO_MANIFEST_DIR");
        let root = std::path::Path::new(manifest).join("src");
        let mut offenders = Vec::new();
        scan_all_rs(&root, &mut |path, src| {
            // Skip this guard's own home — it names the denylist above.
            if path.file_name().and_then(|n| n.to_str()) == Some("mod_tests.rs") {
                return;
            }
            let rel = path.trim_prefix(manifest).display();
            for (i, line) in src.lines().enumerate() {
                for prefix in ["/Users/", "/home/"] {
                    let mut rest = line;
                    while let Some(p) = rest.find(prefix) {
                        let seg: String = rest[p + prefix.len()..]
                            .chars()
                            .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '-')
                            .collect();
                        if LEAKED.contains(&seg.to_ascii_lowercase().as_str()) {
                            offenders.push(format!("{rel}:{}  ({prefix}{seg})", i + 1));
                        }
                        rest = &rest[p + prefix.len()..];
                    }
                }
            }
        });
        offenders.sort();
        offenders.dedup();
        assert!(
            offenders.is_empty(),
            "author username baked into a src home-path literal — use the `x` \
             placeholder (`/Users/x`); FS tests use tempfile:\n{}",
            offenders.join("\n")
        );
    }

    /// Walk every `.rs` under `dir`, INCLUDING test files — comment slop in a
    /// test is still slop (the offender that prompted the guard was a test).
    /// `scan_rs`'s sibling without the production-only skip list.
    /// Every file compiled INTO the binary has to survive `cargo package`.
    ///
    /// `src/app/about.rs` does `include_str!("../../docs/ABOUT.md")` while
    /// `Cargo.toml` excluded `/docs` from the published crate, so the packaged
    /// tarball could not compile — `couldn't read src/app/../../docs/ABOUT.md`.
    /// Nothing caught it: `cargo publish` runs only on a tag, so the feature
    /// merged in June and the failure surfaced at the v2.1.0 release, after the
    /// tag was public, with crates.io skipping that version entirely.
    ///
    /// Checked structurally because the real check is a full build
    /// (`cargo publish --dry-run`): a bundled path that escapes `src/` must not
    /// be swept up by an `exclude` entry unless a `!` re-include names it back.
    #[test]
    fn every_bundled_file_survives_cargo_package() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let manifest = std::fs::read_to_string(root.join("Cargo.toml")).expect("read Cargo.toml");
        let start = manifest
            .find("exclude = [")
            .expect("Cargo.toml carries an exclude list");
        let end = start + manifest[start..].find(']').expect("exclude list closes");
        let patterns: Vec<&str> = manifest[start..end]
            .lines()
            .filter(|l| !l.trim_start().starts_with('#'))
            .filter_map(|l| l.split('"').nth(1))
            .collect();

        let mut offenders = Vec::new();
        scan_all_rs(&root.join("src"), &mut |path, src| {
            for line in src.lines() {
                let trimmed = line.trim_start();
                if trimmed.starts_with("//") {
                    continue;
                }
                for macro_call in ["include_str!(", "include_bytes!("] {
                    let Some((_, rest)) = trimmed.split_once(macro_call) else {
                        continue;
                    };
                    let Some(literal) = rest.split('"').nth(1) else {
                        continue;
                    };
                    // A path that stays inside `src/` is packaged either way.
                    if !literal.contains("../") {
                        continue;
                    }
                    let mut at = path.parent().expect("a file has a parent").to_path_buf();
                    for part in std::path::Path::new(literal).components() {
                        match part {
                            std::path::Component::ParentDir => {
                                at.pop();
                            }
                            std::path::Component::CurDir => {}
                            other => at.push(other),
                        }
                    }
                    let Ok(rel) = at.strip_prefix(root) else {
                        continue;
                    };
                    let rel = rel.to_string_lossy().replace('\\', "/");
                    let re_included = patterns
                        .iter()
                        .any(|p| p.starts_with('!') && p.trim_start_matches(['!', '/']) == rel);
                    let excluded = patterns.iter().any(|p| {
                        if p.starts_with('!') {
                            return false;
                        }
                        let base = p.trim_start_matches('/').trim_end_matches("/**");
                        let base = base.trim_end_matches('/');
                        !base.is_empty() && (rel == base || rel.starts_with(&format!("{base}/")))
                    });
                    if excluded && !re_included {
                        let by = path.file_name().and_then(|n| n.to_str()).unwrap_or("?");
                        offenders.push(format!("{rel} (bundled by {by})"));
                    }
                }
            }
        });
        offenders.sort();

        assert!(
            offenders.is_empty(),
            "these are compiled into the binary but excluded from the published crate, so \
             `cargo publish` fails its verification build — and only on a tag, once the \
             release is already public. Add a `\"!/<path>\"` re-include beside the exclude \
             entry that swallows it. Offenders: {offenders:?}"
        );
    }

    fn scan_all_rs(dir: &std::path::Path, f: &mut dyn FnMut(&std::path::Path, &str)) {
        for entry in std::fs::read_dir(dir).expect("read dir") {
            let path = entry.expect("dir entry").path();
            if path.is_dir() {
                scan_all_rs(&path, f);
            } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
                let src = std::fs::read_to_string(&path).expect("read .rs");
                f(&path, &src);
            }
        }
    }
}

#[cfg(test)]
mod refresh_debounce_tests {
    use super::super::util::should_fire_refresh;
    use std::time::{Duration, Instant};

    const QUIET: Duration = Duration::from_millis(500);
    const MAX_DEFER: Duration = Duration::from_secs(1);

    fn at(base: Instant, ms: u64) -> Instant {
        base + Duration::from_millis(ms)
    }

    /// The RefreshQuiet armed instant is pinned to the `should_fire_refresh`
    /// predicate edge: it must be true AT the armed instant and false 1 ms
    /// before, so the scheduler can never drive the recv wait to zero by arming
    /// before the predicate can fire. The `fire_at` here is the exact formula
    /// used to arm `Deadline::RefreshQuiet`.
    #[test]
    fn fires_exactly_at_the_armed_edge() {
        let base = Instant::now();
        let last_refresh = base;
        let last_event = at(base, 100);
        let first_event = at(base, 100);
        // App::run arms at: max(last_refresh+QUIET, min(last_event+QUIET,
        // first+MAX_DEFER)) = max(base+500, min(base+600, base+1100)) = base+600.
        let fire_at = (last_refresh + QUIET).max((last_event + QUIET).min(first_event + MAX_DEFER));
        assert_eq!(fire_at, at(base, 600));
        assert!(should_fire_refresh(
            Some(last_event),
            last_refresh,
            Some(first_event),
            fire_at,
            QUIET,
            MAX_DEFER
        ));
        // 1 ms before the edge (base+599): the predicate must NOT fire.
        assert!(!should_fire_refresh(
            Some(last_event),
            last_refresh,
            Some(first_event),
            at(base, 599),
            QUIET,
            MAX_DEFER
        ));
    }

    #[test]
    fn no_pending_event_never_fires() {
        let base = Instant::now();
        assert!(!should_fire_refresh(
            None,
            base,
            None,
            at(base, 5_000),
            QUIET,
            MAX_DEFER
        ));
    }

    #[test]
    fn fires_after_trailing_quiet() {
        let base = Instant::now();
        // Last event at t=0, now at t=600 ms → 600 ms of quiet → fire.
        assert!(should_fire_refresh(
            Some(base),
            base,
            Some(base),
            at(base, 600),
            QUIET,
            MAX_DEFER
        ));
    }

    #[test]
    fn waits_during_trailing_quiet_window() {
        let base = Instant::now();
        // Last event at t=400, now at t=500 → only 100 ms of quiet → wait.
        assert!(!should_fire_refresh(
            Some(at(base, 400)),
            base,
            Some(base),
            at(base, 500),
            QUIET,
            MAX_DEFER
        ));
    }

    #[test]
    fn max_defer_breaks_starvation_under_continuous_activity() {
        // The regression: events keep arriving so trailing-quiet is
        // never met, but the first-event-of-this-stretch was >= max_defer
        // ago → fire anyway so markers don't stay stale forever.
        let base = Instant::now();
        let still_active = at(base, 1_100); // last event 100 ms ago — NOT quiet
        let now = at(base, 1_200);
        let first_event = base; // 1.2 s ago, > MAX_DEFER (1 s)
        assert!(should_fire_refresh(
            Some(still_active),
            base,
            Some(first_event),
            now,
            QUIET,
            MAX_DEFER
        ));
    }

    #[test]
    fn rate_limit_blocks_back_to_back_fires() {
        let base = Instant::now();
        // Trailing quiet met but last_refresh was only 100 ms ago → wait.
        assert!(!should_fire_refresh(
            Some(base),
            at(base, 400), // last_refresh 100 ms before now
            Some(base),
            at(base, 500),
            QUIET,
            MAX_DEFER
        ));
    }

    #[test]
    fn rate_limit_also_gates_max_defer_path() {
        // Even when max-defer would fire, we still respect the rate
        // limit so we never refresh twice within `refresh_quiet`.
        let base = Instant::now();
        let now = at(base, 1_200);
        assert!(!should_fire_refresh(
            Some(at(base, 1_100)), // not quiet
            at(base, 900),         // last_refresh 300 ms ago — too recent
            Some(base),            // first_event 1.2 s ago — max_defer hit
            now,
            QUIET,
            MAX_DEFER
        ));
    }
}

#[cfg(test)]
mod post_chord_bounce_tests {
    use super::super::util::is_post_chord_bounce;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use std::time::{Duration, Instant};

    fn press(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }

    #[test]
    fn swallows_the_held_chord_key_for_as_long_as_it_is_held() {
        // `^a-j` completed and the `j` is still down: each repeat is the
        // chord's key, however late.
        for ago in [Duration::ZERO, Duration::from_secs(9)] {
            let stamp = Some((Instant::now().checked_sub(ago).unwrap(), KeyCode::Char('j')));
            let repeat = KeyEvent::new_with_kind(
                KeyCode::Char('j'),
                KeyModifiers::NONE,
                crossterm::event::KeyEventKind::Repeat,
            );
            assert!(is_post_chord_bounce(stamp, repeat, false), "{ago:?}");
        }
    }

    #[test]
    fn a_press_right_behind_the_chord_is_no_bounce() {
        // No held key repeats so soon: it was typed (#2796).
        let stamp = Some((Instant::now(), KeyCode::Char('j')));
        assert!(!is_post_chord_bounce(stamp, press('j'), false));
    }

    #[test]
    fn does_not_swallow_when_resolver_pending() {
        // The regression: a fresh `^a` made the resolver pending, so the
        // incoming `j` completes a NEW chord and must reach the resolver.
        let stamp = Some((Instant::now(), KeyCode::Char('j')));
        assert!(!is_post_chord_bounce(stamp, press('j'), true));
    }

    #[test]
    fn does_not_swallow_different_key() {
        let stamp = Some((Instant::now(), KeyCode::Char('j')));
        assert!(!is_post_chord_bounce(stamp, press('k'), false));
    }

    #[test]
    fn does_not_swallow_with_modifiers() {
        // A second `^a` (Ctrl-A) must never be swallowed as a bounce.
        let stamp = Some((Instant::now(), KeyCode::Char('a')));
        let ctrl_a = KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL);
        assert!(!is_post_chord_bounce(stamp, ctrl_a, false));
    }

    #[test]
    fn no_stamp_never_swallows() {
        assert!(!is_post_chord_bounce(None, press('j'), false));
    }
}

#[cfg(test)]
mod layout_tests {
    use super::super::App;
    use super::super::state::{Side, VSplit, VsplitMode};
    use crate::config::StatusPosition;
    use ratatui::layout::Rect;

    fn area(w: u16, h: u16) -> Rect {
        Rect::new(0, 0, w, h)
    }

    #[test]
    fn no_pane_top_status_at_row_0() {
        let l = App::compute_layout(area(80, 24), false, 50, StatusPosition::Top);
        assert_eq!(l.status.y, 0);
        assert_eq!(l.list.y, 1);
        assert_eq!(l.prompt.y, 23);
    }

    #[test]
    fn no_pane_bottom_status_at_last_row() {
        let l = App::compute_layout(area(80, 24), false, 50, StatusPosition::Bottom);
        assert_eq!(l.list.y, 0);
        assert_eq!(l.prompt.y, 22);
        assert_eq!(l.status.y, 23);
    }

    #[test]
    fn pane_open_top_status_above_list() {
        let l = App::compute_layout(area(80, 24), true, 50, StatusPosition::Top);
        assert_eq!(l.status.y, 0);
        assert!(l.list.y > l.status.y);
        let pane = l.pane.unwrap();
        let div = l.divider.unwrap();
        assert_eq!(div.y + 1, pane.y);
        // prompt sits in the top region, above the divider.
        assert!(l.prompt.y < div.y);
    }

    #[test]
    fn pane_open_bottom_status_below_pane() {
        let l = App::compute_layout(area(80, 24), true, 50, StatusPosition::Bottom);
        let pane = l.pane.unwrap();
        let div = l.divider.unwrap();
        assert_eq!(l.list.y, 0);
        assert_eq!(l.list.y + l.list.height, div.y);
        assert_eq!(div.y + 1, pane.y);
        // prompt one above status, both at the very bottom.
        assert_eq!(l.prompt.y, 22);
        assert_eq!(l.status.y, 23);
        // pane ends at the row above prompt.
        assert!(pane.y + pane.height <= l.prompt.y);
    }

    /// The top overlay / TopPane pager paints `top_unit`; it must always sit
    /// inside the frame. The bug: it was built as `status.y + Σheights`, so
    /// with bottom status (status on the last row) it anchored off-screen and
    /// panicked in `Buffer::set_string`.
    #[test]
    fn top_unit_stays_within_frame_all_configs() {
        for pane_open in [false, true] {
            for status_pos in [StatusPosition::Top, StatusPosition::Bottom] {
                let l = App::compute_layout(area(80, 24), pane_open, 50, status_pos);
                let tu = l.top_unit;
                assert_eq!(tu.x, 0);
                assert_eq!(tu.y, 0, "top_unit must anchor at the frame top");
                assert!(
                    tu.y + tu.height <= 24,
                    "top_unit overflows the frame: {tu:?} ({pane_open}, {status_pos:?})"
                );
                assert!(tu.height > 0);
            }
        }
    }

    #[test]
    fn top_unit_is_the_region_above_the_divider() {
        // With a pane open, the overlay region ends exactly at the divider
        // under both status positions.
        for status_pos in [StatusPosition::Top, StatusPosition::Bottom] {
            let l = App::compute_layout(area(80, 24), true, 50, status_pos);
            let div = l.divider.unwrap();
            assert_eq!(
                l.top_unit.y + l.top_unit.height,
                div.y,
                "top_unit should span up to the divider ({status_pos:?})"
            );
        }
    }

    /// BottomPane zoom (`pane_pct >= 100`, top status): the pane fills the
    /// frame below a single status row. status + prompt share that top row,
    /// the divider sits just below it, and there's no file list — so a zoomed
    /// session still surfaces spyc's flash / chord-arming / prompt.
    #[test]
    fn bottom_pane_zoom_keeps_one_top_status_row() {
        let l = App::compute_layout(area(80, 24), true, 100, StatusPosition::Top);
        assert_eq!(l.status.y, 0);
        assert_eq!(l.status.height, 1);
        // The flash / arming / prompt line shares the single top row.
        assert_eq!(l.prompt, l.status);
        let div = l.divider.unwrap();
        let pane = l.pane.unwrap();
        assert_eq!(div.y, 1, "divider sits just below the status row");
        assert_eq!(pane.y, 2, "pane starts below status + divider");
        assert_eq!(pane.y + pane.height, 24, "pane runs to the frame bottom");
        assert_eq!(l.list.height, 0, "no file list while the pane is zoomed");
    }

    /// TopList zoom (`pane_pct == 0`, top status): the list fills the body
    /// above a single pane **tab bar** at the very bottom (so the hidden
    /// pane's tabs stay visible and `^a <n>` can fullscreen one). There is no
    /// pane rect — the pty runs off-screen until un-zoom.
    #[test]
    fn list_zoom_keeps_bottom_tab_bar_and_no_pane() {
        let l = App::compute_layout(area(80, 24), true, 0, StatusPosition::Top);
        assert_eq!(l.status.y, 0, "status bar stays at the top");
        assert!(l.list.height > 0, "the list fills the body");
        let div = l.divider.unwrap();
        assert_eq!(div.y, 23, "tab bar at the very bottom row");
        assert_eq!(l.prompt.y, 22, "prompt sits just above the tab bar");
        assert!(
            l.pane.is_none(),
            "no pane rect — the pty runs off-screen while the list is zoomed"
        );
    }

    /// `carve_vsplit` TopOnly: splits only the list region into
    /// left | divider(1) | right; status/divider/pane stay full-width. At 80
    /// cols, pct 45 → right 36, divider at 43, left 43.
    #[test]
    fn carve_vsplit_top_only_splits_just_the_list() {
        let base = App::compute_layout(area(80, 24), true, 50, StatusPosition::Top);
        let l = App::carve_vsplit(
            base,
            VSplit {
                width_pct: 45,
                mode: VsplitMode::TopOnly,
                focus: Side::Right,
            },
            area(80, 24),
            None,
        );
        // List shrinks to the left column.
        assert_eq!(l.list.x, 0);
        assert_eq!(l.list.width, 43);
        // 1-column divider, then the right column to the frame edge.
        let vd = l.vdivider.unwrap();
        assert_eq!((vd.x, vd.width), (43, 1));
        let right = l.right.unwrap();
        assert_eq!((right.x, right.width), (44, 36));
        assert_eq!(right.x + right.width, 80, "right column reaches the edge");
        // The right column + divider mirror the left list exactly — same top,
        // same height — so they reserve the prompt row instead of claiming it,
        // keeping the two columns symmetrical.
        assert_eq!(right.y, l.list.y);
        assert_eq!(
            right.height, l.list.height,
            "right matches the left list height"
        );
        assert_eq!(
            right.y + right.height,
            l.list.y + l.list.height,
            "right ends where the left list does (prompt row reserved)"
        );
        assert_eq!(
            vd.y + vd.height,
            l.list.y + l.list.height,
            "divider ends where the left list does"
        );
        // The prompt/flash/command row is the shared lowest line BELOW both
        // columns, so it keeps the FULL frame width (a flash message or `:`
        // command line is global, not column-scoped). The status bar and pane
        // are full-width too (TopOnly).
        assert_eq!(
            l.prompt.width, 80,
            "prompt/flash row spans the full frame width"
        );
        assert_eq!(l.status.width, 80);
        assert_eq!(l.pane.unwrap().width, 80);
    }

    /// Regression: a `TopOnly` split must NOT truncate the shared bottom
    /// prompt/flash/command row at the divider — it spans the full frame width
    /// whether or not a pty pane is open (a flash like a long worktree path was
    /// being cut at the left column). The columns always end above this row, so
    /// nothing renders beside it. (`FullHeight` is different — its right column
    /// owns that row's full height, so it stays clamped, covered separately.)
    #[test]
    fn carve_vsplit_top_only_prompt_row_spans_full_width() {
        for has_pane in [false, true] {
            let l = App::carve_vsplit(
                App::compute_layout(area(80, 24), has_pane, 50, StatusPosition::Top),
                VSplit {
                    width_pct: 45,
                    mode: VsplitMode::TopOnly,
                    focus: Side::Left,
                },
                area(80, 24),
                None,
            );
            assert_eq!(
                l.prompt.width, 80,
                "TopOnly prompt/flash row must be full-width (has_pane={has_pane})"
            );
        }
    }

    /// `top_unit` (the V/D overlay + TopPane-pager region) follows the column
    /// the overlay opened in — not the current focus — so a V/D stays *inside*
    /// its column even when `^a l`/`^a h` moves focus to the other one. Scoped to
    /// the left column for an overlay in `a`, the right column's rect for `b`.
    /// Both sit below the shared status row (`y == list.y`), so the status bar
    /// stays visible.
    #[test]
    fn carve_vsplit_top_unit_follows_overlay_column() {
        let mk = |overlay_side| {
            App::carve_vsplit(
                App::compute_layout(area(80, 24), true, 50, StatusPosition::Top),
                VSplit {
                    width_pct: 45,
                    mode: VsplitMode::TopOnly,
                    // Focus deliberately opposite the overlay column, to prove
                    // `top_unit` tracks the overlay, not focus.
                    focus: Side::Left,
                },
                area(80, 24),
                overlay_side,
            )
        };
        // Overlay in the left column → scoped to the left (width 43, at x 0).
        let l = mk(Some(Side::Left));
        assert_eq!((l.top_unit.x, l.top_unit.width), (0, 43));
        // Overlay in the right column (focus still Left) → top_unit is the right
        // column's rect — the overlay stayed in `b`.
        let r = mk(Some(Side::Right));
        assert_eq!((r.top_unit.x, r.top_unit.width), (44, 36));
        assert_eq!(
            Some(r.top_unit),
            r.right,
            "top_unit == the right column rect"
        );
        // Both sit below the status row (row 0) so the status bar still renders.
        assert!(l.top_unit.y >= 1 && r.top_unit.y >= 1);
    }

    /// `carve_vsplit` FullHeight: the divider runs the whole frame height, the
    /// left-column chrome (incl. the PTY pane) is clamped to the left width,
    /// and the right column spans the full frame height.
    #[test]
    fn carve_vsplit_full_height_clamps_left_chrome() {
        let base = App::compute_layout(area(80, 24), true, 50, StatusPosition::Top);
        let l = App::carve_vsplit(
            base,
            VSplit {
                width_pct: 45,
                mode: VsplitMode::FullHeight,
                focus: Side::Right,
            },
            area(80, 24),
            None,
        );
        assert_eq!(l.status.width, 43, "status clamped to left column");
        assert_eq!(l.list.width, 43);
        assert_eq!(l.prompt.width, 43);
        assert_eq!(
            l.pane.unwrap().width,
            43,
            "PTY pane confined under left col"
        );
        let right = l.right.unwrap();
        assert_eq!((right.x, right.width), (44, 36));
        assert_eq!((right.y, right.height), (0, 24), "right spans full height");
        assert_eq!(l.vdivider.unwrap().height, 24, "divider runs full height");
    }

    /// `carve_vsplit` refuses (single-column passthrough) when the frame is too
    /// narrow to host two usable columns — never builds a 0/1-col rect.
    #[test]
    fn carve_vsplit_too_narrow_stays_single_column() {
        let base = App::compute_layout(area(30, 24), true, 50, StatusPosition::Top);
        let l = App::carve_vsplit(
            base,
            VSplit {
                width_pct: 50,
                mode: VsplitMode::TopOnly,
                focus: Side::Left,
            },
            area(30, 24),
            None,
        );
        assert!(l.right.is_none(), "no right column when too narrow");
        assert!(l.vdivider.is_none());
        assert_eq!(l.list.width, 30, "list keeps the full width");
    }
}

#[cfg(test)]
mod history_bucket_tests {
    use super::super::{HistoryBucket, PromptKind, history_bucket_for};

    #[test]
    fn pane_command_and_cwd_use_distinct_buckets() {
        // The bug this guards: both pane prompts shared one bucket, so
        // directories typed at "pane cwd:" leaked into the "pane
        // command:" Up/Down browse.
        assert_eq!(
            history_bucket_for(&PromptKind::PaneNewTabCmd { ask_cwd: false }),
            Some(HistoryBucket::PaneCmd)
        );
        assert_eq!(
            history_bucket_for(&PromptKind::PaneNewTabCwd),
            Some(HistoryBucket::PaneCwd)
        );
        assert_ne!(HistoryBucket::PaneCmd, HistoryBucket::PaneCwd);
    }

    #[test]
    fn jump_and_command_stay_isolated() {
        assert_eq!(
            history_bucket_for(&PromptKind::Jump),
            Some(HistoryBucket::Jump)
        );
        assert_eq!(
            history_bucket_for(&PromptKind::Command),
            Some(HistoryBucket::Command)
        );
    }

    /// `Space n`'s directories are their own history, not `J`'s or the shell's.
    #[test]
    fn project_open_has_its_own_bucket() {
        assert_eq!(
            history_bucket_for(&PromptKind::ProjectOpen),
            Some(HistoryBucket::Project)
        );
    }

    /// The shell's history is `!`'s and `;`'s alone, as `!?` runs a line of it.
    #[test]
    fn a_prompt_for_a_place_or_a_name_has_no_bucket() {
        for kind in [PromptKind::ShellCmd, PromptKind::ShellCmdCaptured] {
            assert_eq!(history_bucket_for(&kind), Some(HistoryBucket::Shell));
        }
        for kind in [
            PromptKind::CopyTo,
            PromptKind::MoveTo,
            PromptKind::MakeDir,
            PromptKind::PaneRenameTab,
            PromptKind::WorktreeNewBranch,
        ] {
            assert_eq!(history_bucket_for(&kind), None);
        }
    }
}

#[cfg(test)]
mod format_uptime_tests {
    use super::super::format_uptime;

    #[test]
    fn seconds_only() {
        assert_eq!(format_uptime(0), "0s");
        assert_eq!(format_uptime(59), "59s");
    }

    #[test]
    fn minutes_and_seconds() {
        assert_eq!(format_uptime(60), "1m 0s");
        assert_eq!(format_uptime(125), "2m 5s");
    }

    #[test]
    fn hours_and_minutes() {
        assert_eq!(format_uptime(3600), "1h 00m");
        assert_eq!(format_uptime(3725), "1h 02m");
    }

    #[test]
    fn days_and_hours() {
        assert_eq!(format_uptime(86_400), "1d 0h");
        assert_eq!(format_uptime(90_000), "1d 1h");
    }
}

#[cfg(test)]
mod format_elapsed_hms_tests {
    use super::super::format_elapsed_hms;

    #[test]
    fn seconds_then_minutes() {
        assert_eq!(format_elapsed_hms(0), "0s");
        assert_eq!(format_elapsed_hms(59), "59s");
        assert_eq!(format_elapsed_hms(60), "1m 0s");
        assert_eq!(format_elapsed_hms(125), "2m 5s");
    }

    /// The deliberate divergence from `format_uptime`: past one hour the
    /// live timer keeps seconds (and never coarsens to days), so a long
    /// `!make` keeps ticking second-by-second.
    #[test]
    fn hours_keep_seconds_and_never_roll_to_days() {
        assert_eq!(format_elapsed_hms(3600), "1h 0m 0s");
        assert_eq!(format_elapsed_hms(3725), "1h 2m 5s");
        assert_eq!(format_elapsed_hms(90_000), "25h 0m 0s");
    }
}

#[cfg(test)]
mod eof_marker_tests {
    use super::super::eof_marker_line;

    fn flat(line: &ratatui::text::Line<'_>) -> String {
        line.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    #[test]
    fn exit_zero_renders_with_tail() {
        let line = eof_marker_line("exit 0");
        assert_eq!(flat(&line), "[EOF — exit 0]");
    }

    #[test]
    fn killed_status_renders() {
        let line = eof_marker_line("killed (12s)");
        assert_eq!(flat(&line), "[EOF — killed (12s)]");
    }

    #[test]
    fn marker_is_dim() {
        use ratatui::style::Modifier;
        let line = eof_marker_line("exit 1");
        assert!(line.spans[0].style.add_modifier.contains(Modifier::DIM));
    }
}

#[cfg(test)]
mod strip_crlf_tests {
    use super::super::util::strip_crlf;

    #[test]
    fn crlf_collapses_to_lf() {
        assert_eq!(strip_crlf(b"a\r\nb\r\nc"), b"a\nb\nc");
    }

    #[test]
    fn passthrough_when_no_carriage_return() {
        assert_eq!(
            strip_crlf(b"hello world\nplain text"),
            b"hello world\nplain text"
        );
    }

    #[test]
    fn bare_cr_collapses_to_last_frame() {
        // git/npm/cargo progress: same line, multiple updates separated
        // by bare CR. We keep only the final frame.
        let input = b"Counting: 18%\rCounting: 27%\rCounting: 100%, done.\n";
        assert_eq!(strip_crlf(input), b"Counting: 100%, done.\n");
    }

    #[test]
    fn bare_cr_with_no_trailing_newline() {
        // Mid-stream view: last frame still wins, no terminator yet.
        assert_eq!(
            strip_crlf(b"Counting: 18%\rCounting: 50%"),
            b"Counting: 50%"
        );
    }

    #[test]
    fn mixed_crlf_and_bare_cr_across_lines() {
        let input = b"line1\r\nProgress: 10%\rProgress: 100%\r\nline3";
        assert_eq!(strip_crlf(input), b"line1\nProgress: 100%\nline3");
    }

    #[test]
    fn strips_soh_from_git_log_commit_message() {
        // Real-world: git log emits \x01 (SOH) in some commit-message
        // rendering paths -- e.g. when the original message contained
        // pasted control bytes. Without stripping, ratatui draws a
        // visible-but-zero-width glyph the host terminal consumes,
        // misaligning the rest of the line.
        let input = b"    \x01\tsrc/Foo.cs\n    \x01\tsrc/Bar.cs";
        assert_eq!(strip_crlf(input), b"    \tsrc/Foo.cs\n    \tsrc/Bar.cs");
    }

    #[test]
    fn strips_other_ascii_control_bytes() {
        // \b (BS), \v (VT), \f (FF), \x1c (FS), \x7f (DEL).
        let input = b"a\x08b\x0bc\x0cd\x1ce\x7ff";
        assert_eq!(strip_crlf(input), b"abcdef");
    }

    #[test]
    fn keeps_tab_newline_and_esc() {
        // \t, \n, and \x1b (ESC for ANSI) survive pass 3.
        let input = b"a\tb\nc\x1b[31md";
        assert_eq!(strip_crlf(input), b"a\tb\nc\x1b[31md");
    }

    #[test]
    fn cr_run_before_lf_collapses_to_one_lf() {
        // `ssh -v` writes its own `\r\n` to stderr, and the capture pty's
        // ONLCR turns that into `\r\r\n` -- so every line arrives with a CR
        // still ahead of the LF. Collapsing only the LAST pair leaves each
        // segment ending in a CR, which pass 2 reads as "the line was
        // overwritten by nothing" and blanks it. Real bytes off a live
        // `ssh -v` capture.
        let input = b"debug1: OpenSSH_10.3p1, LibreSSL 3.3.6\r\r\n\
debug1: Connecting to 127.0.0.1 [127.0.0.1] port 22.\r\r\n";
        assert_eq!(
            strip_crlf(input),
            b"debug1: OpenSSH_10.3p1, LibreSSL 3.3.6\n\
debug1: Connecting to 127.0.0.1 [127.0.0.1] port 22.\n"
        );
    }

    #[test]
    fn trailing_cr_does_not_erase_its_line() {
        // A CR moves the cursor to column 0; it erases nothing. A segment
        // whose last CR sits at its end therefore keeps its text -- both
        // mid-stream (a progress frame whose overwrite hasn't arrived) and
        // when a CR run precedes the terminator.
        assert_eq!(strip_crlf(b"Counting: 50%\r"), b"Counting: 50%");
        assert_eq!(strip_crlf(b"Counting: 50%\r\r\r"), b"Counting: 50%");
        // The overwrite still wins when there IS text after the CR.
        assert_eq!(
            strip_crlf(b"Counting: 18%\rCounting: 50%\r"),
            b"Counting: 50%"
        );
    }
}

#[cfg(test)]
mod git_key_tests {
    use super::super::RowData;
    use crate::fs::EntryKind;
    use std::path::PathBuf;

    fn row(name: &str, display: &str, kind: EntryKind) -> RowData {
        RowData {
            path: PathBuf::from("/repo").join(name),
            display: display.to_string(),
            kind,
            deleted: false,
            away: false,
            entry_id: None,
        }
    }

    /// `git.files` keys files by bare basename and dirs by `basename/` — which
    /// equals `display` for every kind except executables, whose `*` decoration
    /// the git map never carries. `git_key` must strip exactly that suffix so
    /// the lookup matches; everything else passes `display` through untouched.
    #[test]
    fn strips_only_the_executable_star() {
        // Executable: the `*` is stripped back to the bare basename key.
        assert_eq!(row("run", "run*", EntryKind::Executable).git_key(), "run");
        // Regular file / symlink / other: display is the key already.
        assert_eq!(row("a.rs", "a.rs", EntryKind::File).git_key(), "a.rs");
        assert_eq!(row("link", "link", EntryKind::Symlink).git_key(), "link");
        // Directory: the trailing `/` IS the key (it's how the map stores dirs),
        // so it must survive.
        assert_eq!(row("sub", "sub/", EntryKind::Dir).git_key(), "sub/");
    }

    /// A file genuinely named `foo*` decorates to `foo**`; stripping one `*`
    /// still yields its real basename key `foo*`.
    #[test]
    fn strips_just_one_star_for_a_starred_name() {
        assert_eq!(
            row("foo*", "foo**", EntryKind::Executable).git_key(),
            "foo*"
        );
    }
}

#[cfg(test)]
mod hud_constant_tests {
    use super::super::App;

    // The activity-HUD process constants must be snapshotted at construction
    // so the pure render pass reads no OS/env per frame.
    #[test]
    fn view_snapshots_pid_and_term_at_construction() {
        let app = App::test_app(std::env::temp_dir());
        assert_eq!(app.view.hud_pid, std::process::id());
        // `hud_term` mirrors $TERM, or "?" when unset — never reads env again.
        let expected = std::env::var("TERM").unwrap_or_else(|_| "?".to_string());
        assert_eq!(app.view.hud_term, expected);
    }
}
