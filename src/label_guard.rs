//! #1868: a tab's label is data other code compares, so it is kept as given
//! and cleaned only where it is shown (`shown_guard` checks those places).
//! Two rules, over the production half of every `.rs` file:
//!
//! - It is stored as given: no write of a `label` field under `src/app/` or
//!   `src/pane/`, and not `TabInfo::new` or `TabInfo::relabel`, goes through
//!   the cleaner. It is shown through `TabInfo::shown_label`.
//! - It leaves its `TabLabel` as given, through `as_given`, only where
//!   [`AS_GIVEN`] lists the file and function, with why nothing shows it raw
//!   there. The type has no `Display`; this closes the way round it.

use crate::shown_guard::{find_all, function_start, ident, sources, sources_in};

/// Each production call of `TabLabel::as_given`, by its file and function,
/// one entry a call, and why the text it takes isn't shown raw there. The
/// type has no `Display`, so a label can't be formatted as it is;
/// `as_given` is the way round that, so a new call fails
/// [`every_as_given_caller_is_listed`] until it is listed here with its
/// reason.
const AS_GIVEN: &[(&str, &str, &str)] = &[
    (
        "src/app/actions.rs",
        "apply_inner",
        "`^a r`: the rename prompt's buffer starts as the label stored, the text being edited",
    ),
    (
        "src/app/events.rs",
        "tab_label_of",
        "inside `shown_label`: cleaned at the call",
    ),
    (
        "src/app/jar_info.rs",
        "settle_jar_info",
        "told to the jar, which stores it",
    ),
    (
        "src/app/mcp.rs",
        "execute_mcp_command",
        "a scope claim's `owner_label`, stored; `:agent registry` cleans it where it shows it",
    ),
    (
        "src/app/mcp_routing.rs",
        "pane_context",
        "`get_spyc_context`'s `pane.label`, data an agent reads back",
    ),
    (
        "src/app/pane_starts.rs",
        "land_pane_start",
        "inside `shown_label`: cleaned at the call",
    ),
    (
        "src/app/pane_starts.rs",
        "settle_landed_tab",
        "stored back without its `[exited N]`",
    ),
    (
        "src/app/pane_tabs.rs",
        "restart_tab_now",
        "a rename kept across the restart, stored back",
    ),
    (
        "src/app/session.rs",
        "saved_tab",
        "the saved tab's label, stored for `-r`",
    ),
    (
        "src/app/tasks.rs",
        "demote_pane_to_task",
        "the task's title, stored; the flash naming the tab goes through `shown_label`",
    ),
    (
        "src/pane/tabs.rs",
        "mark_exited",
        "compared, to see whether the label is marked already",
    ),
    (
        "src/pane/tabs.rs",
        "mark_exited",
        "stored with spyc's `[exited N]` after it",
    ),
];

/// The function holding each `.as_given(` call in `code`.
fn as_given_callers(code: &[char]) -> Vec<String> {
    find_all(code, ".as_given(")
        .into_iter()
        .map(|at| {
            let start = function_start(code, at);
            if code[start..].starts_with(&['f', 'n', ' ']) {
                code[start + 3..]
                    .iter()
                    .take_while(|&&c| ident(c))
                    .collect()
            } else {
                String::new()
            }
        })
        .collect()
}

/// Each `(file, function)` among `calls` that calls `as_given` more often
/// than [`AS_GIVEN`] lists it, and each entry listed more often than it is
/// called.
fn unlisted_as_given(calls: &[(String, String)]) -> (Vec<String>, Vec<String>) {
    let count =
        |path: &str, name: &str| calls.iter().filter(|(p, n)| p == path && n == name).count();
    let listed = |path: &str, name: &str| {
        AS_GIVEN
            .iter()
            .filter(|(p, n, _)| *p == path && *n == name)
            .count()
    };
    let mut unlisted: Vec<String> = calls
        .iter()
        .filter(|(path, name)| count(path, name) > listed(path, name))
        .map(|(path, name)| {
            format!(
                "{path}: {name} calls it {} times, listed {}",
                count(path, name),
                listed(path, name)
            )
        })
        .collect();
    unlisted.sort();
    unlisted.dedup();
    let mut stale: Vec<String> = AS_GIVEN
        .iter()
        .filter(|(path, name, _)| listed(path, name) > count(path, name))
        .map(|(path, name, _)| format!("{path}: {name}"))
        .collect();
    stale.sort();
    stale.dedup();
    (unlisted, stale)
}

/// Every production call of `TabLabel::as_given` is listed with why it
/// shows nothing raw (#1868): a label handed out as given and shown is the
/// one way past the type.
#[test]
fn every_as_given_caller_is_listed() {
    let files = sources_in(&["src"]);
    let mut calls = Vec::new();
    for file in &files {
        for name in as_given_callers(&file.code) {
            calls.push((file.path.clone(), name));
        }
    }
    assert!(
        files.len() > 300 && calls.len() >= 10,
        "premise: the scan found {} files and {} calls",
        files.len(),
        calls.len()
    );
    let (unlisted, stale) = unlisted_as_given(&calls);
    assert!(
        stale.is_empty(),
        "AS_GIVEN lists calls that are gone: {stale:?}"
    );
    assert!(
        unlisted.is_empty(),
        "a tab's label is taken as given where AS_GIVEN doesn't say why (#1868):\n{}",
        unlisted.join("\n")
    );
    let planted: Vec<char> = crate::guard_support::code_only(
        "fn focus_label(&self) -> String { self.info().label.as_given().to_owned() }",
    )
    .chars()
    .collect();
    let mut with_planted = calls.clone();
    with_planted.extend(
        as_given_callers(&planted)
            .into_iter()
            .map(|name| ("src/app/pane_tabs.rs".to_string(), name)),
    );
    assert_eq!(
        unlisted_as_given(&with_planted).0,
        ["src/app/pane_tabs.rs: focus_label calls it 1 times, listed 0"],
        "a new caller fails until it is listed"
    );
    for (shape, name, planted) in [
        (
            "a path call",
            "active_tab_label",
            "fn active_tab_label(&self) -> String { crate::pane::tabs::TabLabel::as_given(&t.active_info().label).to_owned() }",
        ),
        (
            "a function path",
            "focus_label",
            "fn focus_label(&self) -> String { Some(&t.active_info().label).map(crate::pane::tabs::TabLabel::as_given).unwrap_or_default().to_owned() }",
        ),
        (
            "a macro",
            "tab_target",
            "fn tab_target(&self) -> String { macro_rules! via { ($e:expr, $m:ident) => { $e.$m() }; } via!(info.label, as_given).to_owned() }",
        ),
    ] {
        let planted: Vec<char> = crate::guard_support::code_only(planted).chars().collect();
        assert_eq!(
            as_given_callers(&planted),
            [name],
            "{shape} takes the label as given"
        );
    }
}

/// A tab's label is data other code compares: it is stored as given and
/// cleaned only where it is shown (#1868).
#[test]
fn no_tab_label_is_cleaned_where_it_is_set() {
    let files = sources();
    let mut writes = 0;
    let mut offenders = Vec::new();
    for file in &files {
        let code: String = file.code.iter().collect();
        let text: String = file.text.iter().collect();
        for (line, code_line) in text.lines().zip(code.lines()) {
            let assigns = code_line.match_indices(".label").any(|(at, _)| {
                let rest = code_line[at + ".label".len()..].trim_start();
                (rest.starts_with('=') && !rest.starts_with("=="))
                    || rest.starts_with(".clone_from(")
                    || rest.starts_with(".push")
            });
            if !assigns {
                continue;
            }
            writes += 1;
            if code_line.contains("clean::") {
                offenders.push(format!("{}: {}", file.path, line.trim()));
            }
        }
    }
    let tabs = files
        .iter()
        .find(|f| f.path == "src/pane/tabs.rs")
        .expect("premise: src/pane/tabs.rs is scanned");
    let code: String = tabs.code.iter().collect();
    for (opening, what) in [
        ("pub fn new(command: impl Into<String>", "TabInfo::new"),
        ("pub fn relabel(", "TabInfo::relabel"),
    ] {
        let body = code
            .split(opening)
            .nth(1)
            .and_then(|body| body.split("\n    pub ").next())
            .unwrap_or_else(|| panic!("premise: {what} is there"));
        assert!(
            !body.contains("clean::"),
            "{what} cleans the label it stores (#1868)"
        );
    }
    assert!(writes >= 3, "premise: the scan found {writes} label writes");
    assert!(
        offenders.is_empty(),
        "a tab's label is cleaned where it is set, not where it is shown (#1868):\n{}",
        offenders.join("\n")
    );
}
