//! #1868: a tab's label is data other code compares, so it is kept as given
//! and cleaned only where it is shown (`shown_guard` checks those places).
//! Two rules, over the production half of every `.rs` file:
//!
//! - It is stored as given: no write of a `label` field under `src/app/` or
//!   `src/pane/`, and not `TabInfo::new` or `TabInfo::relabel`, goes through
//!   the cleaner. It is shown through `TabInfo::shown_label`.
//! - It leaves its `TabLabel` as given only through `as_given`, which takes
//!   the reason for the call: an `AsGiven` variant, saying why nothing shows
//!   the text raw there. Each variant is named by one call, and the word
//!   `as_given` is used once a variant, so a new use in any shape (a method
//!   call, a path call, a function value, a macro's argument) needs a reason
//!   of its own. The type has no `Display`; this closes the way round it.

use crate::shown_guard::{Source, find_all, ident, sources, sources_in};

/// Where `AsGiven` is defined.
const REASONS: &str = "src/pane/tabs/given.rs";

/// Where the whole word `word` starts in `code`.
fn word_at(code: &[char], word: &str) -> Vec<usize> {
    let len = word.chars().count();
    find_all(code, word)
        .into_iter()
        .filter(|&at| {
            (at == 0 || !ident(code[at - 1])) && code.get(at + len).is_none_or(|&c| !ident(c))
        })
        .collect()
}

/// Each use of `as_given` in `code` but its definition: a call in any
/// shape, a function value, a macro's argument.
fn as_given_uses(code: &[char]) -> Vec<usize> {
    word_at(code, "as_given")
        .into_iter()
        .filter(|&at| !code[..at].ends_with(&['f', 'n', ' ']))
        .collect()
}

/// The reasons production code can name: `AsGiven`'s variants in `text`,
/// but one only tests compile.
fn reasons(text: &str) -> Vec<String> {
    let code = crate::guard_support::code_only(text);
    let body = code
        .split("pub enum AsGiven {")
        .nth(1)
        .and_then(|rest| rest.split('}').next())
        .expect("premise: AsGiven is defined in src/pane/tabs/given.rs");
    let mut out = Vec::new();
    let mut test_only = false;
    for line in body.lines().map(str::trim).filter(|line| !line.is_empty()) {
        if line == "#[cfg(test)]" {
            test_only = true;
        } else if let Some(name) = line.strip_suffix(',') {
            if !test_only {
                out.push(name.to_string());
            }
            test_only = false;
        }
    }
    out
}

/// What is wrong with the uses of `as_given` in `files`: a reason named by
/// no call or by more than one, or a use with no reason of its own.
fn as_given_faults(files: &[&Source], reasons: &[String]) -> Vec<String> {
    let mut faults = Vec::new();
    for reason in reasons {
        let named: usize = files
            .iter()
            .filter(|file| file.path != REASONS)
            .map(|file| word_at(&file.code, &format!("AsGiven::{reason}")).len())
            .sum();
        if named != 1 {
            faults.push(format!(
                "AsGiven::{reason} is named {named} times, not once"
            ));
        }
    }
    let mut uses = Vec::new();
    for file in files {
        for at in as_given_uses(&file.code) {
            let line = file.code[..at].iter().filter(|&&c| c == '\n').count() + 1;
            uses.push(format!("{}:{line}", file.path));
        }
    }
    if uses.len() != reasons.len() {
        faults.push(format!(
            "as_given is used {} times for {} reasons: {}",
            uses.len(),
            reasons.len(),
            uses.join(", ")
        ));
    }
    faults
}

/// A tab's label leaves its type as given only for a reason of its own
/// (#1868): `as_given` takes an `AsGiven` variant, each variant is named by
/// one call, and `as_given` is used as many times as there are variants.
#[test]
fn each_reason_to_take_a_label_as_given_has_one_call() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let given = std::fs::read_to_string(root.join(REASONS)).expect("read the reasons");
    let reasons = reasons(&given);
    let files = sources_in(&["src"]);
    let files: Vec<&Source> = files.iter().collect();
    let uses: usize = files
        .iter()
        .map(|file| as_given_uses(&file.code).len())
        .sum();
    assert!(
        files.len() > 300 && reasons.len() >= 10 && uses >= 10,
        "premise: the scan found {} files, {} reasons and {uses} uses",
        files.len(),
        reasons.len()
    );
    let faults = as_given_faults(&files, &reasons);
    assert!(
        faults.is_empty(),
        "a tab's label is taken as given without a reason of its own (#1868):\n{}",
        faults.join("\n")
    );
    for (shape, planted) in [
        (
            "a method call",
            "fn focus_label(&self) -> String { self.info().label.as_given(AsGiven::PaneContextAnswer).to_owned() }",
        ),
        (
            "a path call",
            "fn active_tab_label(&self) -> String { crate::pane::tabs::TabLabel::as_given(&t.active_info().label).to_owned() }",
        ),
        (
            "a path call with a reason",
            "fn active_tab_label(&self) -> String { crate::pane::tabs::TabLabel::as_given(&t.active_info().label, AsGiven::PaneContextAnswer).to_owned() }",
        ),
        (
            "a function path",
            "fn focus_label(&self) -> String { Some(&t.active_info().label).map(crate::pane::tabs::TabLabel::as_given).unwrap_or_default().to_owned() }",
        ),
        (
            "a closure over a path call",
            "fn focus_label(&self) -> String { Some(&t.active_info().label).map(|l| crate::pane::tabs::TabLabel::as_given(l, AsGiven::PaneContextAnswer)).unwrap_or_default().to_owned() }",
        ),
        (
            "a macro",
            "fn tab_target(&self) -> String { macro_rules! via { ($e:expr, $m:ident) => { $e.$m() }; } via!(info.label, as_given).to_owned() }",
        ),
        (
            "a macro with a reason",
            "fn tab_target(&self) -> String { macro_rules! via { ($e:expr, $m:ident, $w:expr) => { $e.$m($w) }; } via!(info.label, as_given, AsGiven::PaneContextAnswer).to_owned() }",
        ),
    ] {
        let code: Vec<char> = crate::guard_support::code_only(planted).chars().collect();
        assert_eq!(as_given_uses(&code).len(), 1, "{shape}: one use");
        let planted = Source {
            path: "src/app/pane_tabs.rs".to_string(),
            text: planted.chars().collect(),
            code,
        };
        let mut with_planted = files.clone();
        with_planted.push(&planted);
        let faults = as_given_faults(&with_planted, &reasons);
        let counted = format!("as_given is used {} times", uses + 1);
        assert!(
            faults.iter().any(|fault| fault.starts_with(&counted)),
            "{shape} is caught: {faults:?}"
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
