//! Guard: production jar-path clock readings carry an `// EXPIRY:` comment
//! saying what happens when the bound runs out, and none concludes a state or
//! destroys a live process on time alone (#1912).
//!
//! `deadline_guard` covers test code. In production jar, session, handover and
//! MCP-follow paths, clocks still appear legitimately — poll intervals, pacing
//! sleeps, progress notices (`START_NOTICE`), and lease windows — alongside
//! waits whose expiry decides what happens next. A bare timeout hides the
//! consequence at the call site: an exhausted bound has claimed
//! `"a jar already runs"` on a shared reader lock (`lock.rs`), dropped an
//! attached terminal (`attach.rs`), ended a held program on a stalled socket
//! write (`held.rs`), and killed a freshly spawned jar (`pane/jar/mod.rs`).
//!
//! Three checks work together over the non-test items of every covered jar,
//! session, handover and PTY-host source file (test modules and items under
//! `#[test]`, `#[cfg(test)]` or `#[cfg(all(test, …))]` excluded):
//!
//! 1. **Untagged clock ratchet (`PINS`).** Counts every reading in [`SHAPES`]
//!    (`Instant::now`, `.elapsed(`, `.recv_timeout(`, `.wait_timeout(`,
//!    `.wait_timeout_while(`, `.set_read_timeout(`, `.set_write_timeout(`, and
//!    word-bounded `poll(`) that has no valid `// EXPIRY: <consequence>`
//!    comment within [`TAG_WINDOW`] lines above it in the same block. A new
//!    reading with a valid `// EXPIRY:` comment adds zero to the untagged
//!    count; an untagged one fails at once; and as existing sites gain their
//!    tags, each pin moves down and out until `PINS` is empty.
//! 2. **Tag quality check ([`bad_expiry_tags`]).** Every `// EXPIRY:` comment
//!    (read via `guard_support::line_comments`, never confused by strings, raw
//!    strings, block comments or multi-byte UTF-8) must state a concrete
//!    consequence (at least three alphabetic words, never a placeholder or
//!    repeated word) and sit within [`TAG_WINDOW`] lines above a real reading
//!    in the same block, reporting exact 1-based file line numbers.
//! 3. **Timeout-verdict ratchet (`VERDICT_PINS`).** Parses each covered file
//!    with `syn` and checks each non-test function's own character span (nested
//!    `fn`, `impl`, `trait` and `mod` items blanked and visited under their own
//!    qualified scope, with `#2` numbering on duplicate names) for a clock or
//!    timeout guard (`SHAPES` plus `.is_zero()`, `ErrorKind::TimedOut`,
//!    `ErrorKind::WouldBlock`) paired with a destructive or state-concluding
//!    outcome (`LockError::NameTaken`, string literal `"already runs"` across
//!    line continuations, `.kill(`, `JarSignal::Kill`, `Signal::KILL`, or
//!    word-bounded `kill_process(` / `kill_process_group(`, never
//!    `test_kill_process`).
//!
//! What this scan cannot see:
//!
//! - a clock hidden behind an alias (`use std::time::Instant as Clock`) or a
//!   deadline/duration passed in from outside [`JAR_PREFIXES`] and [`JAR_FILES`];
//! - a split verdict where helper A bounds the wait and returns `None`, `Err`
//!   or an enum while caller B kills or concludes without naming a clock token
//!   in B's own body (for example `spawn` calling `answer` and killing on `Err`);
//! - `SystemTime::now()` wall-clock metadata stamps;
//! - a second timeout verdict added inside a function already named in
//!   [`VERDICT_PINS`];
//! - two clock readings within the same [`TAG_WINDOW`]-line block sharing one
//!   `// EXPIRY:` comment above them;
//! - an `// EXPIRY:` comment that is grammatically complete yet misstates what
//!   the code below it actually does.

use crate::guard_support::{
    cfg_is_test, code_only, line_comments, string_literals, test_module_files, test_spans,
};
use crate::size_guard::{is_test_module, rust_sources};
use proc_macro2::LineColumn;
use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use syn::visit::Visit;

/// A token pattern with optional identifier-boundary checks on either side.
#[derive(Clone, Copy)]
struct Token {
    text: &'static str,
    word_start: bool,
    word_end: bool,
}

impl Token {
    const fn plain(text: &'static str) -> Self {
        Self {
            text,
            word_start: false,
            word_end: false,
        }
    }

    const fn start_bounded(text: &'static str) -> Self {
        Self {
            text,
            word_start: true,
            word_end: false,
        }
    }

    const fn both_bounded(text: &'static str) -> Self {
        Self {
            text,
            word_start: true,
            word_end: true,
        }
    }

    fn valid_bounds(self, bytes: &[u8], start: usize, end: usize) -> bool {
        let is_ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
        if self.word_start && start > 0 && is_ident(bytes[start - 1]) {
            return false;
        }
        if self.word_end && end < bytes.len() && is_ident(bytes[end]) {
            return false;
        }
        true
    }

    fn count_in(self, line: &str) -> usize {
        let bytes = line.as_bytes();
        let mut matches = 0;
        let mut from = 0;
        while let Some(rel) = line[from..].find(self.text) {
            let start = from + rel;
            let end = start + self.text.len();
            from = start + 1;
            if self.valid_bounds(bytes, start, end) {
                matches += 1;
            }
        }
        matches
    }

    fn first_in(self, line: &str) -> Option<usize> {
        let bytes = line.as_bytes();
        let mut from = 0;
        while let Some(rel) = line[from..].find(self.text) {
            let start = from + rel;
            let end = start + self.text.len();
            if self.valid_bounds(bytes, start, end) {
                return Some(start);
            }
            from = start + 1;
        }
        None
    }

    fn matches(self, line: &str) -> bool {
        self.first_in(line).is_some()
    }
}

/// Clock and bounded-wait operations counted in production jar paths.
const SHAPES: &[Token] = &[
    Token::both_bounded("Instant::now"),
    Token::plain(".elapsed("),
    Token::plain(".recv_timeout("),
    Token::plain(".wait_timeout("),
    Token::plain(".wait_timeout_while("),
    Token::plain(".set_read_timeout("),
    Token::plain(".set_write_timeout("),
    Token::start_bounded("poll("),
];

/// Extra timeout-branch guards checked alongside [`SHAPES`] in [`timeout_verdicts`].
const EXTRA_CLOCK_GUARDS: &[Token] = &[
    Token::plain(".is_zero()"),
    Token::plain("ErrorKind::TimedOut"),
    Token::plain("ErrorKind::WouldBlock"),
];

/// Destructive or state-concluding code tokens that must not rest on time alone.
const VERDICT_CODE_ACTIONS: &[Token] = &[
    Token::plain("LockError::NameTaken"),
    Token::plain(".kill("),
    Token::plain("JarSignal::Kill"),
    Token::plain("Signal::KILL"),
    Token::start_bounded("kill_process("),
    Token::start_bounded("kill_process_group("),
];

/// String-literal claims that must not rest on time alone.
const VERDICT_STRING_ACTIONS: &[&str] = &["already runs"];

/// Directory prefixes whose non-test files belong to the jar and session paths.
const JAR_PREFIXES: &[&str] = &[
    "crates/spyc-jar/src/",
    "src/pane/jar/",
    "src/pane/pty_host/",
    "src/state/sessions/",
];

/// Individual files outside [`JAR_PREFIXES`] that drive jars, sessions,
/// handovers, MCP jar-follow or process identity.
const JAR_FILES: &[&str] = &[
    "src/app/capture_starts.rs",
    "src/app/detach.rs",
    "src/app/jar_info.rs",
    "src/app/jar_upgrades.rs",
    "src/app/jarless.rs",
    "src/app/jarred_tasks.rs",
    "src/app/orphan_jars.rs",
    "src/app/pane_fork.rs",
    "src/app/pane_restart.rs",
    "src/app/pane_starts.rs",
    "src/app/pane_tabs.rs",
    "src/app/project_move.rs",
    "src/app/session.rs",
    "src/app/session_restore.rs",
    "src/bin/spyc-jar.rs",
    "src/child_io.rs",
    "src/handover_fault.rs",
    "src/mcp/follow.rs",
    "src/mcp/mod.rs",
    "src/mcp/moved.rs",
    "src/mcp/server.rs",
    "src/pane/kitty.rs",
    "src/pane/pty_host.rs",
    "src/pane/ssh_agent.rs",
    "src/proc_group.rs",
    "src/state/session_names.rs",
];

/// How many lines above a clock reading its `// EXPIRY:` comment may sit.
const TAG_WINDOW: usize = 3;

/// Words rejected anywhere in an `// EXPIRY:` comment.
const BANNED_WORDS: &[&str] = &["todo", "tbd", "fixme", "xxx", "placeholder"];

/// Words that cannot make up an entire `// EXPIRY:` comment on their own.
const VAGUE_WORDS: &[&str] = &["timeout", "none", "na", "wait"];

/// Test-only support modules inside [`JAR_PREFIXES`] that sit behind a
/// `test-support` feature rather than `#[cfg(test)]`, and never ship.
const EXEMPT: &[&str] = &["crates/spyc-jar/src/patience.rs"];

/// Production jar-path files with untagged clock readings when the guard
/// landed, sorted, at their counts then. Entries only move down, then out.
const PINS: &[(&str, usize)] = &[
    ("crates/spyc-jar/src/attach.rs", 6),
    ("crates/spyc-jar/src/cli.rs", 3),
    ("crates/spyc-jar/src/client.rs", 13),
    ("crates/spyc-jar/src/handover.rs", 2),
    ("crates/spyc-jar/src/held.rs", 5),
    ("crates/spyc-jar/src/holder.rs", 2),
    ("crates/spyc-jar/src/jar/accept.rs", 3),
    ("crates/spyc-jar/src/jar/conn.rs", 9),
    ("crates/spyc-jar/src/jar/describe.rs", 1),
    ("crates/spyc-jar/src/jar/life.rs", 10),
    ("crates/spyc-jar/src/jar/mod.rs", 12),
    ("crates/spyc-jar/src/lock.rs", 2),
    ("crates/spyc-jar/src/resume.rs", 3),
    ("crates/spyc-jar/src/threads.rs", 2),
    ("crates/spyc-jar/src/upgrade.rs", 11),
    ("crates/spyc-jar/src/validation.rs", 5),
    ("src/app/jar_upgrades.rs", 1),
    ("src/app/jarred_tasks.rs", 1),
    ("src/app/pane_restart.rs", 1),
    ("src/app/pane_starts.rs", 1),
    ("src/app/pane_tabs.rs", 1),
    ("src/app/project_move.rs", 2),
    ("src/app/session.rs", 2),
    ("src/app/session_restore.rs", 1),
    ("src/mcp/follow.rs", 4),
    ("src/mcp/mod.rs", 3),
    ("src/mcp/server.rs", 3),
    ("src/pane/jar/attach.rs", 6),
    ("src/pane/jar/ending.rs", 2),
    ("src/pane/jar/link.rs", 6),
    ("src/pane/jar/mod.rs", 5),
    ("src/pane/jar/orphans.rs", 4),
    ("src/pane/jar/place.rs", 3),
    ("src/pane/jar/session.rs", 4),
    ("src/pane/jar/shutdown.rs", 2),
    ("src/pane/jar/snapshots.rs", 5),
    ("src/pane/jar/store.rs", 3),
    ("src/pane/jar/take.rs", 19),
    ("src/pane/pty_host.rs", 5),
];

/// Production jar-path functions (`path::fn` or `path::Type::fn`) combining a
/// clock/timeout condition with a destructive or state-concluding outcome when
/// the guard landed, sorted. Entries only move out.
const VERDICT_PINS: &[&str] = &[
    "crates/spyc-jar/src/held.rs::end",
    "crates/spyc-jar/src/jar/life.rs::end_program",
    "crates/spyc-jar/src/lock.rs::take",
    "src/pane/jar/attach.rs::take_over",
    "src/pane/jar/orphans.rs::discard",
    "src/pane/jar/session.rs::start_in",
    "src/pane/jar/store.rs::build_info",
    "src/pane/jar/take.rs::end_through",
    "src/pane/pty_host.rs::PtyHost::reap_exit",
    "src/pane/pty_host.rs::PtyHost::shutdown_reporting",
];

/// Whether `src` opens with a crate-level `#![cfg(test)]` or `#![cfg(all(test, …))]`.
fn file_is_test_cfg(src: &str) -> bool {
    src.lines()
        .map(str::trim_start)
        .find(|l| !l.is_empty() && !l.starts_with("//"))
        .is_some_and(|l| l.starts_with("#![") && cfg_is_test(l))
}

/// Whether `path` (with contents `src`) is a covered production module.
fn in_jar_scope(path: &str, src: &str, test_file: impl Fn(&str) -> bool) -> bool {
    if EXEMPT.contains(&path) || test_file(path) || file_is_test_cfg(src) {
        return false;
    }
    JAR_PREFIXES.iter().any(|p| path.starts_with(p)) || JAR_FILES.contains(&path)
}

/// Whether a stripped code line is a `mod name;` declaration, with any visibility.
fn is_mod_decl(trimmed_code: &str) -> bool {
    let rest = if let Some(after_pub) = trimmed_code.strip_prefix("pub") {
        let after_pub = after_pub.trim_start();
        if let Some(in_vis) = after_pub.strip_prefix('(') {
            let Some(close) = in_vis.find(')') else {
                return false;
            };
            in_vis[close + 1..].trim_start()
        } else {
            after_pub
        }
    } else {
        trimmed_code
    };
    rest.starts_with("mod ") && rest.ends_with(';')
}

/// Line-for-line `code_only(src)` alongside a mask marking 0-based lines that
/// belong to test-only items (`test_spans` and `#[cfg(test)] mod name;`).
fn production_mask(src: &str) -> (Vec<String>, Vec<bool>) {
    let code = code_only(src);
    let raw_lines: Vec<&str> = src.split('\n').collect();
    let code_lines: Vec<String> = code.split('\n').map(String::from).collect();
    let mut is_test = vec![false; code_lines.len()];
    for span in test_spans(src) {
        is_test[span].fill(true);
    }
    let mut i = 0;
    while i < code_lines.len() {
        let t = code_lines[i].trim();
        if t.starts_with("#[") && cfg_is_test(t) {
            let rest = t[t.find(']').map_or(t.len(), |e| e + 1)..].trim();
            if !rest.is_empty() {
                if is_mod_decl(rest) {
                    is_test[i] = true;
                }
                i += 1;
                continue;
            }
            let mut j = i + 1;
            while j < code_lines.len() {
                let raw_t = raw_lines[j].trim();
                let code_t = code_lines[j].trim();
                if raw_t.is_empty() || code_t.starts_with("#[") {
                    j += 1;
                } else {
                    break;
                }
            }
            if j < code_lines.len() && is_mod_decl(code_lines[j].trim()) {
                is_test[i..=j].fill(true);
                i = j + 1;
                continue;
            }
        }
        i += 1;
    }
    (code_lines, is_test)
}

/// How many [`SHAPES`] appear on one line of stripped code.
fn line_readings(code_line: &str) -> usize {
    SHAPES.iter().map(|s| s.count_in(code_line)).sum()
}

/// Whether `body` (the text after `// EXPIRY:`) states a concrete consequence.
fn valid_expiry_body(body: &str) -> Result<(), &'static str> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return Err("empty `// EXPIRY:` comment: state what happens when the bound runs out");
    }
    let alpha: Vec<String> = trimmed
        .split_whitespace()
        .map(|w| {
            w.trim_matches(|c: char| !c.is_ascii_alphabetic())
                .to_ascii_lowercase()
        })
        .filter(|w| !w.is_empty())
        .collect();
    if alpha.len() < 3 {
        return Err(
            "`// EXPIRY:` needs at least 3 alphabetic words stating what happens on expiry",
        );
    }
    if alpha.iter().any(|w| BANNED_WORDS.contains(&w.as_str())) {
        return Err("placeholder `// EXPIRY:` comment: state the real expiry behaviour");
    }
    let all_same = alpha.windows(2).all(|w| w[0] == w[1]);
    let all_vague = alpha.iter().all(|w| VAGUE_WORDS.contains(&w.as_str()));
    if all_same || all_vague {
        return Err("vague `// EXPIRY:` comment: state the concrete expiry behaviour");
    }
    Ok(())
}

/// Whether a comment at 0-based `comment_idx` can attach to a reading at
/// `reading_idx` without crossing `{`, `}` or test-item boundaries.
fn same_block_window(
    code_lines: &[String],
    is_test: &[bool],
    comment_idx: usize,
    reading_idx: usize,
) -> bool {
    if reading_idx < comment_idx || reading_idx - comment_idx > TAG_WINDOW {
        return false;
    }
    if (comment_idx..=reading_idx).any(|k| is_test[k]) {
        return false;
    }
    for line in &code_lines[comment_idx..reading_idx] {
        if line.contains('{') || line.contains('}') {
            return false;
        }
    }
    let first_shape = SHAPES
        .iter()
        .filter_map(|s| s.first_in(&code_lines[reading_idx]))
        .min()
        .unwrap_or(code_lines[reading_idx].len());
    let before = &code_lines[reading_idx][..first_shape];
    if comment_idx < reading_idx {
        !before.contains('{') && !before.contains('}')
    } else {
        !before.contains('}')
    }
}

/// Valid `// EXPIRY:` comment 0-based line indices in `src`.
fn valid_expiry_lines(src: &str, is_test: &[bool]) -> BTreeSet<usize> {
    line_comments(src)
        .into_iter()
        .filter_map(|(line_no, comment)| {
            let idx = line_no - 1;
            if *is_test.get(idx)? {
                return None;
            }
            let body = comment.trim_start().strip_prefix("EXPIRY:")?;
            valid_expiry_body(body).ok().map(|()| idx)
        })
        .collect()
}

/// Count clock readings in `src`'s production lines that have no valid
/// `// EXPIRY:` comment within [`TAG_WINDOW`] lines above them in the same block.
fn untagged_readings(src: &str) -> usize {
    let (code_lines, is_test) = production_mask(src);
    let tags = valid_expiry_lines(src, &is_test);
    let mut untagged = 0;
    for (idx, code_line) in code_lines.iter().enumerate() {
        if is_test[idx] {
            continue;
        }
        let n = line_readings(code_line);
        if n == 0 {
            continue;
        }
        let from = idx.saturating_sub(TAG_WINDOW);
        let tagged = (from..=idx)
            .any(|c| tags.contains(&c) && same_block_window(&code_lines, &is_test, c, idx));
        if !tagged {
            untagged += n;
        }
    }
    untagged
}

/// Every malformed or orphaned `// EXPIRY:` comment in `src`'s production
/// lines, as `(exact 1-based line, reason)`.
fn bad_expiry_tags(src: &str) -> Vec<(usize, &'static str)> {
    let (code_lines, is_test) = production_mask(src);
    let mut bad = Vec::new();
    for (line_no, comment) in line_comments(src) {
        let idx = line_no - 1;
        if is_test.get(idx).copied().unwrap_or(true) {
            continue;
        }
        let Some(body) = comment.trim_start().strip_prefix("EXPIRY:") else {
            continue;
        };
        if let Err(why) = valid_expiry_body(body) {
            bad.push((line_no, why));
            continue;
        }
        let until = (idx + TAG_WINDOW + 1).min(code_lines.len());
        let covers = (idx..until).any(|r| {
            !is_test[r]
                && line_readings(&code_lines[r]) > 0
                && same_block_window(&code_lines, &is_test, idx, r)
        });
        if !covers {
            bad.push((
                line_no,
                "orphaned `// EXPIRY:` comment with no clock reading in the same block within 3 lines",
            ));
        }
    }
    bad
}

/// Whether `attrs` compile an item only under test (`#[test]`, `#[cfg(test)]`,
/// or `#[cfg(all(…, test, …))]`).
fn attrs_are_test(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| {
        if attr.path().is_ident("test") {
            return true;
        }
        if !attr.path().is_ident("cfg") {
            return false;
        }
        let syn::Meta::List(list) = &attr.meta else {
            return false;
        };
        let compact: String = format!("#[cfg({})]", list.tokens)
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        cfg_is_test(&compact)
    })
}

struct FnSpan {
    name: String,
    start: LineColumn,
    end: LineColumn,
    nested: Vec<(LineColumn, LineColumn)>,
}

struct FnCollector {
    scope: Vec<String>,
    nested_stack: Vec<Vec<(LineColumn, LineColumn)>>,
    functions: Vec<FnSpan>,
}

impl FnCollector {
    fn within(&mut self, name: String, visit: impl FnOnce(&mut Self)) {
        self.scope.push(name);
        visit(self);
        self.scope.pop();
    }

    fn record_nested_range(&mut self, start: LineColumn, end: LineColumn) {
        if let Some(parent) = self.nested_stack.last_mut() {
            parent.push((start, end));
        }
    }

    fn record_nested_item(&mut self, item: &syn::Item) {
        match item {
            syn::Item::Fn(i) => self.record_nested_range(
                i.sig.fn_token.span.start(),
                i.block.brace_token.span.close().end(),
            ),
            syn::Item::Impl(i) => self
                .record_nested_range(i.impl_token.span.start(), i.brace_token.span.close().end()),
            syn::Item::Trait(i) => self
                .record_nested_range(i.trait_token.span.start(), i.brace_token.span.close().end()),
            syn::Item::Mod(i) => {
                if let Some((brace, _)) = &i.content {
                    self.record_nested_range(i.mod_token.span.start(), brace.span.close().end());
                }
            }
            _ => {}
        }
    }

    fn record_fn(
        &mut self,
        sig: &syn::Signature,
        block: &syn::Block,
        visit: impl FnOnce(&mut Self),
    ) {
        let qualified = format!("{}::{}", self.scope.join("::"), sig.ident);
        let braces = block.brace_token.span;
        let (start, end) = (braces.open().start(), braces.close().end());
        self.nested_stack.push(Vec::new());
        self.within(sig.ident.to_string(), visit);
        let nested = self.nested_stack.pop().unwrap_or_default();
        self.functions.push(FnSpan {
            name: qualified,
            start,
            end,
            nested,
        });
    }
}

fn impl_name(item: &syn::ItemImpl) -> String {
    let last = |path: &syn::Path| {
        path.segments
            .last()
            .map_or_else(|| "_".to_string(), |s| s.ident.to_string())
    };
    let ty = match &*item.self_ty {
        syn::Type::Path(p) => last(&p.path),
        syn::Type::Reference(r) => match &*r.elem {
            syn::Type::Path(p) => last(&p.path),
            _ => "_".to_string(),
        },
        _ => "_".to_string(),
    };
    match &item.trait_ {
        Some((trait_path, _)) => format!("<{ty} as {}>", last(trait_path)),
        None => ty,
    }
}

impl<'ast> Visit<'ast> for FnCollector {
    fn visit_item(&mut self, item: &'ast syn::Item) {
        let attrs = match item {
            syn::Item::Fn(i) => &i.attrs[..],
            syn::Item::Mod(i) => &i.attrs[..],
            syn::Item::Impl(i) => &i.attrs[..],
            syn::Item::Trait(i) => &i.attrs[..],
            syn::Item::Const(i) => &i.attrs[..],
            syn::Item::Static(i) => &i.attrs[..],
            _ => &[],
        };
        if attrs_are_test(attrs) {
            self.record_nested_item(item);
            return;
        }
        self.record_nested_item(item);
        syn::visit::visit_item(self, item);
    }

    fn visit_item_mod(&mut self, item: &'ast syn::ItemMod) {
        if !attrs_are_test(&item.attrs) {
            self.within(item.ident.to_string(), |c| {
                syn::visit::visit_item_mod(c, item);
            });
        }
    }

    fn visit_item_impl(&mut self, item: &'ast syn::ItemImpl) {
        if !attrs_are_test(&item.attrs) {
            self.within(impl_name(item), |c| {
                syn::visit::visit_item_impl(c, item);
            });
        }
    }

    fn visit_item_trait(&mut self, item: &'ast syn::ItemTrait) {
        if !attrs_are_test(&item.attrs) {
            self.within(item.ident.to_string(), |c| {
                syn::visit::visit_item_trait(c, item);
            });
        }
    }

    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        if !attrs_are_test(&item.attrs) {
            self.record_fn(&item.sig, &item.block, |c| {
                syn::visit::visit_item_fn(c, item);
            });
        }
    }

    fn visit_impl_item_fn(&mut self, item: &'ast syn::ImplItemFn) {
        if !attrs_are_test(&item.attrs) {
            self.record_fn(&item.sig, &item.block, |c| {
                syn::visit::visit_impl_item_fn(c, item);
            });
        }
    }

    fn visit_trait_item_fn(&mut self, item: &'ast syn::TraitItemFn) {
        if attrs_are_test(&item.attrs) {
            return;
        }
        if let Some(block) = &item.default {
            self.record_fn(&item.sig, block, |c| {
                syn::visit::visit_trait_item_fn(c, item);
            });
        } else {
            self.within(item.sig.ident.to_string(), |c| {
                syn::visit::visit_trait_item_fn(c, item);
            });
        }
    }
}

/// Whether `(line, col)` (`1`-based line, `0`-based char column) falls inside `(start, end)`.
fn in_span(pos: (usize, usize), (start, end): (LineColumn, LineColumn)) -> bool {
    pos >= (start.line, start.column) && pos < (end.line, end.column)
}

/// Extract `func`'s own source text from `raw_lines`, replacing nested item
/// spans and `is_test` lines with spaces so character positions and line breaks
/// stay intact.
fn own_fn_source(raw_lines: &[&str], is_test: &[bool], func: &FnSpan) -> String {
    let mut out = String::new();
    for line_no in func.start.line..=func.end.line {
        let text = raw_lines[line_no - 1];
        let test_line = is_test.get(line_no - 1).copied().unwrap_or(false);
        for (col, ch) in text.chars().enumerate() {
            let pos = (line_no, col);
            let inside_fn = in_span(pos, (func.start, func.end));
            let inside_nested = func.nested.iter().any(|span| in_span(pos, *span));
            if !test_line && inside_fn && !inside_nested {
                out.push(ch);
            } else {
                out.push(' ');
            }
        }
        if line_no != func.end.line {
            out.push('\n');
        }
    }
    out
}

/// Normalize a raw Rust string literal by removing `\` + newline continuations
/// and collapsing whitespace runs.
fn normalize_literal(raw: &str) -> String {
    let mut joined = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' && chars.peek() == Some(&'\n') {
            chars.next();
            while chars.peek().is_some_and(char::is_ascii_whitespace) {
                chars.next();
            }
        } else {
            joined.push(ch);
        }
    }
    joined.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Non-test functions in `(path, src)` whose own source combines a
/// clock/timeout guard with a destructive or state-concluding outcome, plus
/// total functions parsed.
fn timeout_verdicts(path: &str, src: &str) -> (Vec<String>, usize) {
    let syntax = syn::parse_file(src).unwrap_or_else(|e| panic!("parse {path}: {e}"));
    let mut collector = FnCollector {
        scope: vec![path.to_string()],
        nested_stack: Vec::new(),
        functions: Vec::new(),
    };
    collector.visit_file(&syntax);

    // Disambiguate `#[cfg]` sibling functions sharing a qualified name (`name#2`).
    let mut counts: HashMap<String, usize> = HashMap::new();
    for func in &mut collector.functions {
        let entry = counts.entry(func.name.clone()).or_insert(0);
        *entry += 1;
        if *entry > 1 {
            func.name = format!("{}#{entry}", func.name);
        }
    }

    let raw_lines: Vec<&str> = src.split('\n').collect();
    let (_, is_test) = production_mask(src);
    let mut verdicts = Vec::new();
    for func in &collector.functions {
        let own = own_fn_source(&raw_lines, &is_test, func);
        let own_code = code_only(&own);
        let has_clock = own_code.lines().any(|line| {
            SHAPES.iter().any(|s| s.matches(line))
                || EXTRA_CLOCK_GUARDS.iter().any(|g| g.matches(line))
        });
        if !has_clock {
            continue;
        }
        let mut has_verdict = own_code
            .lines()
            .any(|line| VERDICT_CODE_ACTIONS.iter().any(|a| a.matches(line)));
        if !has_verdict {
            has_verdict = string_literals(&own).into_iter().any(|(_, raw)| {
                let norm = normalize_literal(&raw);
                VERDICT_STRING_ACTIONS.iter().any(|s| norm.contains(s))
            });
        }
        if has_verdict {
            verdicts.push(func.name.clone());
        }
    }
    verdicts.sort();
    (verdicts, collector.functions.len())
}

/// Compare one file's measured count against its pin in `table`.
fn against_pin(
    what: &str,
    table: &str,
    advice: &str,
    path: &str,
    found: usize,
    pin: Option<usize>,
) -> Option<String> {
    match pin {
        None if found > 0 => Some(format!("{path}: {found} {what}, and no pin: {advice}")),
        Some(p) if found > p => Some(format!(
            "{path}: {found} {what}, over its pin {p}: {advice}; never raise a pin"
        )),
        Some(p) if found < p => Some(format!(
            "{path}: {found} {what}, under its pin {p}: lower the pin in \
             `jar_clock_guard::{table}`{}",
            if found == 0 {
                " (delete the entry)"
            } else {
                ""
            }
        )),
        _ => None,
    }
}

/// Covered `(path, src)` pairs across the workspace, failing closed if any
/// configured prefix/file is missing or if the walk finds too little.
fn covered_sources() -> Vec<(String, String)> {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"));
    let sources = rust_sources(repo);
    for exempt in EXEMPT {
        assert!(
            sources.iter().any(|(p, _)| p == exempt),
            "`EXEMPT` entry `{exempt}` does not exist: update `jar_clock_guard`"
        );
    }
    let declared = test_module_files(&sources, is_test_module);
    let test_file = |p: &str| is_test_module(p) || declared.contains(p);
    let mut covered: Vec<(String, String)> = sources
        .into_iter()
        .filter(|(p, src)| in_jar_scope(p, src, test_file))
        .collect();
    covered.sort();

    for prefix in JAR_PREFIXES {
        assert!(
            covered.iter().any(|(p, _)| p.starts_with(prefix)),
            "`JAR_PREFIXES` entry `{prefix}` matched 0 production files: update `jar_clock_guard`"
        );
    }
    for file in JAR_FILES {
        assert!(
            covered.iter().any(|(p, _)| p == file),
            "`JAR_FILES` entry `{file}` is missing from covered production files: update `jar_clock_guard`"
        );
    }

    let total_readings: usize = covered
        .iter()
        .map(|(_, src)| {
            let (code_lines, is_test) = production_mask(src);
            code_lines
                .iter()
                .enumerate()
                .filter(|(i, _)| !is_test[*i])
                .map(|(_, l)| line_readings(l))
                .sum::<usize>()
        })
        .sum();
    assert!(
        covered.len() >= 50 && total_readings >= 80,
        "read {} jar-path production files and {total_readings} clock readings: \
         the walk or `production_mask` would check nothing",
        covered.len()
    );
    covered
}

/// Run `measure` across every covered file and check against `pins`.
fn ratchet(
    what: &str,
    table: &str,
    advice: &str,
    pins: &[(&str, usize)],
    measure: fn(&str) -> usize,
) -> Option<String> {
    let covered = covered_sources();
    let found: Vec<(String, usize)> = covered
        .iter()
        .map(|(p, src)| (p.clone(), measure(src)))
        .collect();
    let pin = |p: &str| pins.iter().find(|(f, _)| *f == p).map(|(_, n)| *n);
    let mut wrong: Vec<String> = found
        .iter()
        .filter_map(|(p, n)| against_pin(what, table, advice, p, *n, pin(p)))
        .collect();
    for (p, _) in pins {
        if !found.iter().any(|(f, _)| f == p) {
            wrong.push(format!(
                "{p}: pinned in `{table}`, and gone: delete its entry"
            ));
        }
    }
    let now: Vec<String> = found
        .iter()
        .filter(|(_, n)| *n > 0)
        .map(|(p, n)| format!("    (\"{p}\", {n}),"))
        .collect();
    (!wrong.is_empty()).then(|| {
        format!(
            "{}\n\nthe counts now:\n{}",
            wrong.join("\n"),
            now.join("\n")
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pins_are_sorted_unique_and_nonzero() {
        for w in PINS.windows(2) {
            assert!(w[0].0 < w[1].0, "`PINS` out of order or duplicate: {w:?}");
        }
        for (path, count) in PINS {
            assert!(*count > 0, "`PINS` holds a zero entry for `{path}`");
        }
        for w in VERDICT_PINS.windows(2) {
            assert!(
                w[0] < w[1],
                "`VERDICT_PINS` out of order or duplicate: {w:?}"
            );
        }
    }

    #[test]
    fn no_jar_path_gains_an_untagged_clock_reading() {
        let advice = "document what happens when the bound runs out with `// EXPIRY: <consequence>` \
                      above the reading, and never conclude a fact from the clock (#1912)";
        if let Some(wrong) = ratchet(
            "untagged clock reading(s)",
            "PINS",
            advice,
            PINS,
            untagged_readings,
        ) {
            panic!("{wrong}");
        }
    }

    #[test]
    fn every_expiry_tag_in_jar_paths_is_well_formed_and_attached() {
        let covered = covered_sources();
        let mut problems = Vec::new();
        for (path, src) in &covered {
            for (line, why) in bad_expiry_tags(src) {
                problems.push(format!("{path}:{line}: {why}"));
            }
        }
        assert!(
            problems.is_empty(),
            "malformed or orphaned `// EXPIRY:` comments (#1912):\n{}",
            problems.join("\n")
        );
    }

    #[test]
    fn no_jar_path_gains_a_timeout_verdict() {
        let covered = covered_sources();
        let mut found = Vec::new();
        let mut parsed_fns = 0;
        for (path, src) in &covered {
            let (verdicts, fns) = timeout_verdicts(path, src);
            parsed_fns += fns;
            found.extend(verdicts);
        }
        assert!(
            parsed_fns >= 200,
            "parsed only {parsed_fns} functions across covered jar files: `FnCollector` is broken"
        );
        found.sort();

        let pinned: BTreeSet<&str> = VERDICT_PINS.iter().copied().collect();
        let actual: BTreeSet<&str> = found.iter().map(String::as_str).collect();
        let mut wrong = Vec::new();
        for added in actual.difference(&pinned) {
            wrong.push(format!(
                "{added}: combines a clock/timeout guard with a kill or state claim, and has no \
                 pin (#1912)"
            ));
        }
        for gone in pinned.difference(&actual) {
            wrong.push(format!(
                "{gone}: no longer combines a clock/timeout guard with a verdict: delete its \
                 entry from `jar_clock_guard::VERDICT_PINS`"
            ));
        }
        if !wrong.is_empty() {
            let now: Vec<String> = found.iter().map(|f| format!("    \"{f}\",")).collect();
            panic!(
                "{}\n\nthe verdict functions now:\n{}",
                wrong.join("\n"),
                now.join("\n")
            );
        }
    }

    #[test]
    fn the_ratchet_turns_one_way() {
        let check = |n, p| against_pin("reading(s)", "PINS", "tag it", "a.rs", n, p);
        assert_eq!(check(0, None), None);
        assert!(check(1, None).is_some_and(|w| w.contains("no pin")));
        assert!(check(3, Some(2)).is_some_and(|w| w.contains("over its pin")));
        assert_eq!(check(2, Some(2)), None);
        assert!(check(1, Some(2)).is_some_and(|w| w.contains("lower the pin")));
        assert!(check(0, Some(2)).is_some_and(|w| w.contains("delete the entry")));
    }

    #[test]
    fn expiry_tags_handle_strings_blocks_placeholders_and_exact_lines() {
        let tagged = "fn f() {\n    let u = \"unix://jar\"; // EXPIRY: paces the poll loop; checks lock state.\n    let t = Instant::now();\n    let g = last.unwrap_or_else(Instant::now);\n}\n";
        assert_eq!(untagged_readings(tagged), 0);
        assert_eq!(bad_expiry_tags(tagged), Vec::<(usize, &str)>::new());

        // Fake `// EXPIRY:` inside strings or block comments never clears a reading.
        let string_fake = "fn f() {\n    let s = \"header\n    // EXPIRY: fake tag inside string literal\";\n    let t = Instant::now();\n}\n";
        assert_eq!(untagged_readings(string_fake), 1);
        let block_fake = "fn f() {\n    /*\n    // EXPIRY: fake tag inside block comment\n    */\n    let t = Instant::now();\n}\n";
        assert_eq!(untagged_readings(block_fake), 1);

        // Multi-word placeholders, punctuation-only and repeated vague words fail.
        for bad in [
            "fn f() {\n    // EXPIRY: todo fill this in\n    let t = Instant::now();\n}\n",
            "fn f() {\n    // EXPIRY: FIXME check timeout\n    let t = Instant::now();\n}\n",
            "fn f() {\n    // EXPIRY: --- --- ---\n    let t = Instant::now();\n}\n",
            "fn f() {\n    // EXPIRY: wait wait wait\n    let t = Instant::now();\n}\n",
        ] {
            assert_eq!(untagged_readings(bad), 1, "{bad}");
            assert_eq!(bad_expiry_tags(bad).len(), 1, "{bad}");
        }

        // Cross-function and outer-of-fn comments never cross `{` or `}`, even past `my_poll()`.
        let cross_fn = "#[cfg(test)]\nmod some_tests;\nfn a() {\n    // EXPIRY: paces the poll loop; checks lock state.\n    my_poll(); } fn b() { let t = Instant::now();\n}\n";
        assert_eq!(untagged_readings(cross_fn), 1);
        assert_eq!(bad_expiry_tags(cross_fn)[0].0, 4);

        let outside_fn = "// EXPIRY: orphaned comment outside function body.\nfn b() { let t = Instant::now(); }\n";
        assert_eq!(untagged_readings(outside_fn), 1);
        assert_eq!(bad_expiry_tags(outside_fn)[0].0, 1);

        // A production comment after single-line `#[cfg(test)] mod tests;` is never masked.
        let after_single_mod = "#[cfg(test)] mod tests;\n// EXPIRY: todo\nmod real_prod;\n";
        assert_eq!(bad_expiry_tags(after_single_mod).len(), 1);
    }

    #[test]
    fn test_items_comments_and_strings_are_ignored() {
        let src = "fn prod() {\n    let s = \"Instant::now(\";\n    // Instant::now()\n}\n\
                   #[cfg(test)]\nfn multi_param(\n    a: usize,\n    b: usize,\n) {\n    let _ = Instant::now();\n}\n\
                   #[cfg(all(test, unix))]\nmod linux_tests {\n    fn t() {\n        let _ = Instant::now();\n    }\n}\n";
        assert_eq!(untagged_readings(src), 0);
        assert_eq!(timeout_verdicts("t.rs", src).0, Vec::<String>::new());
    }

    #[test]
    fn verdict_scan_catches_real_verdicts_and_spares_liveness_probes() {
        let cases = [
            // Multi-line array signature + `.kill()`.
            (
                "fn read_frame(\n    buf: &mut [u8;\n        4096],\n) {\n    if started.elapsed() > w {\n        let _ = jar.kill();\n    }\n}\n",
                vec!["t.rs::read_frame"],
            ),
            // Line-continued `"already \\\n runs"` string literal (`lock.rs`).
            (
                "fn take() -> anyhow::Result<()> {\n    if Instant::now() >= until {\n        anyhow::bail!(\"at {}: a jar already \\\n            runs\", p);\n    }\n    Ok(())\n}\n",
                vec!["t.rs::take"],
            ),
            // Same-line nested `fn` does not hide `child.kill()` in `outer`.
            (
                "fn outer() {\n    if Instant::now() >= until {\n        fn noop() {} let _ = child.kill();\n    }\n}\n",
                vec!["t.rs::outer"],
            ),
            // Duplicate `fn` names in submodules and `#[cfg]` arms stay distinct.
            (
                "#[cfg(unix)]\nfn take() { if Instant::now() >= u { c.kill(); } }\n#[cfg(windows)]\nfn take() { if Instant::now() >= u { c.kill(); } }\nmod sub {\n    fn take() { if Instant::now() >= u { c.kill(); } }\n}\n",
                vec!["t.rs::sub::take", "t.rs::take", "t.rs::take#2"],
            ),
            // Trait impl vs inherent impl stay distinct.
            (
                "impl Drop for H {\n    fn drop(&mut self) {\n        if self.t.elapsed() > w { self.c.kill(); }\n    }\n}\n",
                vec!["t.rs::<H as Drop>::drop"],
            ),
        ];
        for (src, expected) in cases {
            assert_eq!(timeout_verdicts("t.rs", src).0, expected, "{src}");
        }

        // `test_kill_process` / `test_kill_process_group` are non-destructive liveness probes.
        let liveness_probe = "fn alive(pid: Pid) -> bool {\n    if Instant::now() < until {\n        return rustix::process::test_kill_process(pid).is_ok()\n            && test_kill_process_group(pid).is_ok();\n    }\n    false\n}\n";
        assert_eq!(
            timeout_verdicts("t.rs", liveness_probe).0,
            Vec::<String>::new()
        );

        // Nested local RAII `impl Drop` does not taint enclosing `outer` with its `.kill()`.
        let local_raii = "fn outer() {\n    let _ = Instant::now();\n    struct G; impl Drop for G { fn drop(&mut self) { c.kill(); } }\n}\n";
        assert_eq!(timeout_verdicts("t.rs", local_raii).0, Vec::<String>::new());
    }
}
