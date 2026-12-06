//! Which refusals a client can meet as it connects. A jar answers a `hello`
//! from `jar/accept.rs`'s `serve`, or, while an upgrade holds it, from
//! `held.rs`'s `lookup`; every other refusal answers a frame sent after the
//! welcome. A client that acts on a connect's refusal by a reason neither
//! sends acts on nothing: the guard here keeps such an arm out, and fails
//! closed, naming the clients it must find.

// A module of its own, which the jar's source scans read as a test's.
#[cfg(test)]
mod checks {
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::{Path, PathBuf};

    /// Where a jar answers a `hello`: a file and its function.
    const HELLO_ANSWERS: [(&str, &str); 2] = [
        ("crates/spyc-jar/src/jar/accept.rs", "serve"),
        ("crates/spyc-jar/src/held.rs", "lookup"),
    ];

    /// Clients the guard must find acting on a connect's refusal.
    const MUST_FIND: [(&str, &str); 2] = [
        ("crates/spyc-jar/src/attach.rs", "reconnect"),
        ("src/pane/jar/take.rs", "try_once"),
    ];

    /// Each function of `src` (a production half), by name, with its body.
    fn functions(src: &str) -> Vec<(String, String)> {
        let lines: Vec<&str> = src.lines().collect();
        let mut found = Vec::new();
        for (i, line) in lines.iter().enumerate() {
            let t = line.trim_start();
            let Some(rest) = [
                "fn ",
                "pub fn ",
                "pub(crate) fn ",
                "pub(super) fn ",
                "const fn ",
            ]
            .iter()
            .find_map(|head| t.strip_prefix(head)) else {
                continue;
            };
            let name: String = rest
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            let mut depth = 0i32;
            let mut opened = false;
            let mut body = String::new();
            for l in &lines[i..] {
                body.push_str(l);
                body.push('\n');
                for c in l.chars() {
                    match c {
                        '{' => {
                            depth += 1;
                            opened = true;
                        }
                        '}' => depth -= 1,
                        _ => {}
                    }
                }
                if (opened && depth <= 0) || (!opened && l.trim_end().ends_with(';')) {
                    break;
                }
            }
            found.push((name, body));
        }
        found
    }

    /// The `reason::NAME`s `text` names.
    fn reasons(text: &str) -> BTreeSet<String> {
        text.match_indices("reason::")
            .map(|(at, m)| {
                text[at + m.len()..]
                    .chars()
                    .take_while(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == '_')
                    .collect::<String>()
            })
            .filter(|name| !name.is_empty())
            .collect()
    }

    fn production(root: &Path, file: &str) -> String {
        let text = std::fs::read_to_string(root.join(file)).expect("read a source");
        crate::guard_support::production_half(&text)
    }

    /// Every `.rs` file under `dir` but a test's own (`*tests.rs`, the
    /// test jar, test directories), as paths from `root`.
    fn sources(root: &Path, dir: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut dirs = vec![root.join(dir)];
        while let Some(d) = dirs.pop() {
            for entry in std::fs::read_dir(&d).expect("read a source directory") {
                let path: PathBuf = entry.expect("a directory entry").path();
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or_default();
                if path.is_dir() {
                    if !name.ends_with("tests") && name != "tests" {
                        dirs.push(path);
                    }
                } else if path.extension().is_some_and(|x| x == "rs")
                    && !name.ends_with("tests.rs")
                    && !["fake.rs", "test_dir.rs"].contains(&name)
                {
                    let rel = path.strip_prefix(root).expect("under the root");
                    out.push(rel.to_string_lossy().replace('\\', "/"));
                }
            }
        }
        out.sort();
        out
    }

    /// Every reason a client acts on as a connect is refused is one a jar
    /// answers a `hello` with.
    #[test]
    fn a_client_acts_only_on_reasons_a_jar_answers_a_hello_with() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut answered = BTreeSet::new();
        for (file, function) in HELLO_ANSWERS {
            let body = functions(&production(root, file))
                .into_iter()
                .find(|(name, _)| name == function)
                .unwrap_or_else(|| panic!("no fn {function} in {file}: the guard reads nothing"))
                .1;
            answered.extend(reasons(&body));
        }
        for premise in ["OWNER_PRESENT", "WRONG_TOKEN", "VERSION_NOT_SERVED"] {
            assert!(
                answered.contains(premise),
                "premise: a hello is refused {premise}: {answered:?}"
            );
        }
        let mut acting: BTreeMap<(String, String), BTreeSet<String>> = BTreeMap::new();
        let files = [sources(root, "src"), sources(root, "crates/spyc-jar/src")].concat();
        for file in files {
            for (name, body) in functions(&production(root, &file)) {
                let at_connect = body.contains("downcast_ref::<") && body.contains("Refusal>");
                if at_connect {
                    acting.insert((file.clone(), name), reasons(&body));
                }
            }
        }
        for (file, function) in MUST_FIND {
            assert!(
                acting.contains_key(&(file.to_string(), function.to_string())),
                "the guard found no connect refusal acted on in {file}::{function}: {:?}",
                acting.keys().collect::<Vec<_>>()
            );
        }
        let never_sent: Vec<String> = acting
            .iter()
            .flat_map(|((file, function), reasons)| {
                reasons
                    .difference(&answered)
                    .map(move |r| format!("{file}::{function} acts on {r}"))
            })
            .collect();
        assert!(
            never_sent.is_empty(),
            "no jar refuses a hello with these, so the arm acts on nothing \
             (a hello is refused only with {answered:?}):\n{}",
            never_sent.join("\n")
        );
    }
}
