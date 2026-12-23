//! Guard: how long a `.rs` file may get, and how large AGENTS.md may get.
//!
//! Two limits. A file's non-test code stays under [`PRODUCTION`]'s, because
//! that is the code a reader, a reviewer and an agent's context have to hold
//! at once. The whole file, tests included, stays under [`WHOLE_FILE`]'s, the
//! ceiling rust-lang/rust's `tidy` sets: tests are flat lists of independent
//! cases, so their length costs far less.
//!
//! Until this guard only `app/mod.rs` had a limit (`mod_rs_stays_decomposed`),
//! and the documented one went unenforced long enough for dozens of files to
//! pass it. Enforcing the limits outright would first need every one of those
//! refactored, so this is a ratchet: each file over a limit when the guard
//! landed is pinned at its length then, and from there it may only shrink.
//! Every way a pin can drift from its file fails:
//!
//! - a file without a pin goes over a limit;
//! - a pinned file grows past its pin;
//! - a pinned file sits more than [`SLACK`] lines below its pin, so the pin
//!   follows it down and the freed room can't be regrown;
//! - a pinned file is back under the limit, or gone, so its entry is deleted.
//!
//! Raising a pin defeats the guard. Extract a cohesive child module instead: a
//! verbatim, behaviour-identical relocation (AGENTS.md → "Conventions").

use std::path::Path;

/// How far a pinned file may sit below its pin before the pin must come down.
/// An extraction always exceeds it; a fix that deletes a few lines doesn't.
const SLACK: usize = 25;

/// Where the repo's Rust lives. `spikes/` is left out: throwaway experiments
/// outside the workspace, which nobody maintains.
const ROOTS: &[&str] = &["src", "crates", "tests", "fuzz/fuzz_targets", "build.rs"];

/// Files no limit applies to, with the reason. `fn_size_guard` skips them too.
pub const EXEMPT: &[(&str, &str)] = &[(
    "crates/spyc-vt-sys/src/bindings.rs",
    "bindgen output, checked in so the build needs neither bindgen nor libclang",
)];

/// One limit and the things pinned over it: files here, functions in
/// `fn_size_guard`.
pub struct Rule {
    /// The pin list's name, as error messages tell the reader to edit it.
    pub list: &'static str,
    /// What a counted line is, for error messages.
    pub unit: &'static str,
    pub limit: usize,
    /// How far a pinned item may sit below its pin before the pin must follow.
    pub slack: usize,
    /// What to do instead of raising a pin, for error messages.
    pub advice: &'static str,
    /// Items over `limit` when the guard landed, sorted by name, each pinned at
    /// its length. An entry only ever moves down, then out.
    pub pins: &'static [(&'static str, usize)],
}

/// Non-test code: everything `guard_support::production_half` keeps, and
/// nothing of a whole-file test module.
const PRODUCTION: Rule = Rule {
    list: "PRODUCTION",
    unit: "non-test lines",
    limit: 1000,
    slack: SLACK,
    advice: "Split out a cohesive module",
    pins: &[],
};

/// Every line of the file.
const WHOLE_FILE: Rule = Rule {
    list: "WHOLE_FILE",
    unit: "lines",
    limit: 3000,
    slack: SLACK,
    advice: "Split out a cohesive module",
    pins: &[],
};

impl Rule {
    fn pin(&self, name: &str) -> Option<usize> {
        self.pins
            .iter()
            .find(|(pinned, _)| *pinned == name)
            .map(|&(_, pin)| pin)
    }

    /// What is wrong with `name` at `lines`, or `None` when it satisfies the
    /// ratchet.
    pub fn verdict(&self, name: &str, lines: usize) -> Option<String> {
        let (list, unit, limit, advice) = (self.list, self.unit, self.limit, self.advice);
        let Some(pin) = self.pin(name) else {
            return (lines > limit).then(|| {
                format!("{name}: {lines} {unit}, over the {limit}-line limit. {advice}.")
            });
        };
        if lines > pin {
            Some(format!(
                "{name}: grew to {lines} {unit}, past its {list} pin of {pin}. {advice}; \
                 don't raise the pin."
            ))
        } else if lines <= limit {
            Some(format!(
                "{name}: down to {lines} {unit}, under the {limit}-line limit. Delete its \
                 {list} pin."
            ))
        } else if pin - lines > self.slack {
            Some(format!(
                "{name}: shrank to {lines} {unit}. Lower its {list} pin from {pin} to {lines}."
            ))
        } else {
            None
        }
    }
}

/// A whole-file test module, reached through `#[cfg(test)] mod name;` and so
/// carrying no in-file marker for `production_half` to find. The repo's naming
/// convention, as `git::no_subprocess_git_in_production` reads it too.
pub fn is_test_module(path: &str) -> bool {
    let p = Path::new(path);
    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let under_tests = p.parent().is_some_and(|dir| {
        dir.components()
            .filter_map(|c| c.as_os_str().to_str())
            .any(|c| c == "tests" || c.ends_with("_tests"))
    });
    name == "tests.rs" || name == "test_support.rs" || name.ends_with("_tests.rs") || under_tests
}

/// Every `.rs` file under [`ROOTS`]: `(repo-relative path, lines, non-test lines)`.
fn rust_files(repo: &Path) -> Vec<(String, usize, usize)> {
    rust_sources(repo)
        .into_iter()
        .map(|(rel, src)| {
            let production = if is_test_module(&rel) {
                0
            } else {
                crate::guard_support::production_half(&src).lines().count()
            };
            let lines = src.lines().count();
            (rel, lines, production)
        })
        .collect()
}

/// Every `.rs` file under [`ROOTS`]: `(repo-relative path, contents)`.
pub fn rust_sources(repo: &Path) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for root in ROOTS {
        collect(repo, &repo.join(root), &mut found);
    }
    found
}

fn collect(repo: &Path, path: &Path, found: &mut Vec<(String, String)>) {
    if path.is_dir() {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        if name == "target" || name.starts_with('.') {
            return;
        }
        let entries =
            std::fs::read_dir(path).unwrap_or_else(|e| panic!("reading {}: {e}", path.display()));
        for entry in entries {
            collect(repo, &entry.expect("directory entry").path(), found);
        }
    } else if path.extension().is_some_and(|ext| ext == "rs") {
        let src = std::fs::read_to_string(path)
            .unwrap_or_else(|e| panic!("reading {}: {e}", path.display()));
        let rel = path.strip_prefix(repo).expect("walked from the repo root");
        found.push((rel.to_string_lossy().replace('\\', "/"), src));
    }
}

#[test]
fn no_rust_file_grows_past_its_limits() {
    let files = rust_files(Path::new(env!("CARGO_MANIFEST_DIR")));
    // A walk that finds nothing passes everything.
    assert!(
        files.len() > 100 && files.iter().any(|(path, ..)| path == "src/lib.rs"),
        "the walk found {} files; it is looking in the wrong place",
        files.len()
    );
    let mut problems: Vec<String> = Vec::new();
    for (path, lines, production) in &files {
        if EXEMPT.iter().any(|(exempt, _)| exempt == path) {
            continue;
        }
        problems.extend(PRODUCTION.verdict(path, *production));
        problems.extend(WHOLE_FILE.verdict(path, *lines));
    }
    let found = |name: &str| files.iter().any(|(path, ..)| path == name);
    let listed = PRODUCTION
        .pins
        .iter()
        .chain(WHOLE_FILE.pins)
        .map(|(path, _)| *path);
    for path in listed.chain(EXEMPT.iter().map(|(path, _)| *path)) {
        if !found(path) {
            problems.push(format!(
                "{path}: listed in src/size_guard.rs but not found. Delete it."
            ));
        }
    }
    assert!(
        problems.is_empty(),
        "file-size ratchet (src/size_guard.rs):\n{}",
        problems.join("\n")
    );
}

#[test]
fn the_ratchet_turns_one_way() {
    const RULE: Rule = Rule {
        list: "TEST",
        unit: "lines",
        limit: 800,
        slack: SLACK,
        advice: "Split it",
        pins: &[("pinned.rs", 1000)],
    };
    // Unpinned: the limit itself passes, one line more fails.
    assert_eq!(RULE.verdict("free.rs", 800), None);
    assert!(RULE.verdict("free.rs", 801).is_some());
    // Pinned: at the pin, or up to SLACK below it, passes.
    assert_eq!(RULE.verdict("pinned.rs", 1000), None);
    assert_eq!(RULE.verdict("pinned.rs", 1000 - SLACK), None);
    // Growth fails, even by one line.
    let grew = RULE.verdict("pinned.rs", 1001).expect("growth fails");
    assert!(grew.contains("past its TEST pin"), "{grew}");
    // A shrink past SLACK fails until the pin follows it down.
    let shrank = RULE
        .verdict("pinned.rs", 1000 - SLACK - 1)
        .expect("a stale pin fails");
    assert!(shrank.contains("Lower its TEST pin"), "{shrank}");
    // Back under the limit, the entry goes.
    let paid = RULE
        .verdict("pinned.rs", 800)
        .expect("a paid-off pin fails");
    assert!(paid.contains("Delete its TEST pin"), "{paid}");
}

#[test]
fn whole_file_test_modules_are_recognized_by_name() {
    for test in [
        "src/ui/diff_render/tests.rs",
        "src/app/mod_tests.rs",
        "src/app/state/tests/mod.rs",
        "src/app/harness_tests/archive.rs",
        "src/git/test_support.rs",
        "tests/filesystem.rs",
    ] {
        assert!(is_test_module(test), "{test} is a test module");
    }
    for production in ["src/app/effect.rs", "src/lib.rs", "src/testing_ground.rs"] {
        assert!(!is_test_module(production), "{production} is production");
    }
}

#[test]
fn pins_are_sorted_with_one_entry_per_file() {
    for rule in [&PRODUCTION, &WHOLE_FILE] {
        assert!(
            rule.pins.windows(2).all(|pair| pair[0].0 < pair[1].0),
            "keep {} sorted by path, one entry per file",
            rule.list
        );
    }
}

/// AGENTS.md is in context on every agent turn in this repo, so every byte of it
/// is paid on each one. Unguarded, it went from 34 KB to 76 KB in ten weeks
/// after a trim.
const AGENTS_MD_BYTES: usize = 26_000;

#[test]
fn agents_md_stays_slim() {
    let bytes = std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("AGENTS.md"))
        .expect("read AGENTS.md")
        .len();
    assert!(bytes > 4_000, "AGENTS.md is {bytes} bytes: the wrong file?");
    assert!(
        bytes <= AGENTS_MD_BYTES,
        "AGENTS.md is {bytes} bytes, over its {AGENTS_MD_BYTES}-byte cap. Move a feature's \
         detail to docs/features/, a module's to its `//!` doc, a procedure to \
         CONTRIBUTING.md; don't raise the cap."
    );
}

/// ARCHITECTURE.md, FEATURES.md, CONFIGURATION.md and docs/COMPETITIVE_REVIEW.md are
/// overviews that link out to their pages; one that takes its pages' detail back
/// stops being an overview, as FEATURES.md had at 109 KB and the review at 177 KB.
const HUB_BYTES: &[(&str, usize)] = &[
    ("ARCHITECTURE.md", 16_000),
    ("CONFIGURATION.md", 26_000),
    ("FEATURES.md", 14_000),
    ("docs/COMPETITIVE_REVIEW.md", 48_000),
];

#[test]
fn hub_pages_stay_overviews() {
    for &(hub, cap) in HUB_BYTES {
        let bytes = std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join(hub))
            .unwrap_or_else(|e| panic!("read {hub}: {e}"))
            .len();
        assert!(bytes > 2_000, "{hub} is {bytes} bytes: the wrong file?");
        assert!(
            bytes <= cap,
            "{hub} is {bytes} bytes, over its {cap}-byte cap. Put the detail on its \
             pages (docs/architecture/, docs/features/, docs/config/, docs/competitive/) \
             and keep a summary here; don't raise the cap."
        );
    }
}
