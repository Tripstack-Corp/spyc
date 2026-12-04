//! A refusal's text as spyc's jar clients show it. Version 1's rule: a client
//! acts on a refusal's reason, never its text, whose wording a later jar may
//! change. The text comes off a socket, so what a tab shows of it holds no
//! control character and is bounded.
//!
//! The guard here keeps every client from comparing a refusal's text: spyc's
//! production source and the jar crate's own clients (`client.rs`,
//! `attach.rs`, `cli.rs`). It fails closed, naming the clients it must find
//! refusals handled in.

// A module of its own, which the jar's source scans read as a test's.
#[cfg(test)]
mod checks {
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use spyc_jar::proto::{Msg, reason};

    use super::super::fake::host_in_fake_jar;

    /// The note a tab takes for a refusal that reads `why`.
    fn note_for(why: &str) -> String {
        let (mut jar, host) = host_in_fake_jar(std::process::id());
        jar.send(&Msg::Refused {
            reason: reason::INVALID,
            why: why.into(),
        });
        let mut patience = crate::patience::Patience::new("the tab's note of a refusal");
        loop {
            if let Some(note) = host.take_jar_notes().into_iter().next() {
                return note;
            }
            patience.tick(|| format!("no note yet for {why:?}"));
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Two refusals of one reason are said alike, each in its own words: the
    /// note of one whose text is a full input queue's is no different.
    #[test]
    fn a_refusal_is_said_in_its_own_words_whatever_they_are() {
        let unread = "the program isn't reading its input";
        let other = "a snapshot too big to hand back";
        let (a, b) = (note_for(unread), note_for(other));
        let said = (a.strip_suffix(unread), b.strip_suffix(other));
        assert!(
            said.0.is_some() && said.0 == said.1,
            "two refusals of one reason are said alike: {a:?} and {b:?}"
        );
    }

    /// A refusal's text with a terminal's escape sequence, line breaks and
    /// far more than a tab shows: the note holds its words, no control
    /// character, and a few lines at most.
    #[test]
    fn a_refusals_text_reaches_its_tab_without_control_characters_and_bounded() {
        let why = format!("go\x1b]0;away\x07 \x1b[2Jnow\r\n{}", "x".repeat(100_000));
        let note = note_for(&why);
        assert!(!note.chars().any(char::is_control), "{note:?}");
        assert!(note.contains("go]0;away [2Jnow"), "{note:?}");
        assert!(
            note.chars().count() <= 1024,
            "{} characters",
            note.chars().count()
        );
    }

    /// The jar crate's clients; the rest of the crate is the jar.
    const JAR_CRATE_CLIENTS: [&str; 3] = [
        "crates/spyc-jar/src/client.rs",
        "crates/spyc-jar/src/attach.rs",
        "crates/spyc-jar/src/cli.rs",
    ];

    /// Clients the guard must find binding a refusal's text, and the one it
    /// must find handling a refusal by its reason alone.
    const BINDS_TEXT: [&str; 5] = [
        "src/pane/jar/link.rs",
        "src/pane/jar/take.rs",
        "src/app/jar_upgrades.rs",
        "crates/spyc-jar/src/client.rs",
        "crates/spyc-jar/src/cli.rs",
    ];
    const BY_REASON: &str = "crates/spyc-jar/src/attach.rs";

    /// The ways a name is compared on a line, each with `{}` for the name.
    const COMPARED: [&str; 12] = [
        "{} ==",
        "== {}",
        "{} !=",
        "!= {}",
        "{}.contains(",
        "{}.starts_with(",
        "{}.ends_with(",
        "{}.eq(",
        "{}.as_str()",
        "{}.find(",
        "match {}",
        "matches!({}",
    ];

    fn is_ident(s: &str) -> bool {
        s.starts_with(|c: char| c.is_ascii_lowercase() || c == '_')
            && s != "_"
            && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    }

    /// The names `src` binds a refusal's text to: the `why` of a
    /// `Refused { .. }` or a `Refusal { .. }`, and what a `::Refused(..)` or
    /// `::Busy(..)` holds.
    fn text_bindings(src: &str) -> BTreeSet<String> {
        let mut names = BTreeSet::new();
        for open in ["Refused {", "Refusal {"] {
            for (at, _) in src.match_indices(open) {
                let body = &src[at + open.len()..];
                let body = &body[..body.find('}').unwrap_or(body.len())];
                for field in body.split(',').map(str::trim) {
                    let name = match field.split_once(':') {
                        _ if field == "why" => "why",
                        Some(("why", bound)) => bound.trim(),
                        _ => continue,
                    };
                    if is_ident(name) {
                        names.insert(name.to_string());
                    }
                }
            }
        }
        for open in ["::Refused(", "::Busy("] {
            for (at, _) in src.match_indices(open) {
                let body = &src[at + open.len()..];
                let name = body[..body.find(')').unwrap_or(body.len())].trim();
                if is_ident(name) {
                    names.insert(name.to_string());
                }
            }
        }
        names
    }

    /// Whether `line` compares `name`, a whole word.
    fn compares(line: &str, name: &str) -> bool {
        COMPARED.iter().any(|shape| {
            let pattern = shape.replace("{}", name);
            line.match_indices(&pattern).any(|(at, _)| {
                let word = |c: char| c.is_alphanumeric() || c == '_';
                let before = line[..at].chars().next_back().is_some_and(word);
                let after = line[at + pattern.len()..].chars().next().is_some_and(word);
                !(shape.starts_with("{}") && before) && !(shape.ends_with("{}") && after)
            })
        })
    }

    /// Whether `line` compares a `.why` field: `r.why == ..`, `.. == r.why`.
    fn compares_a_field(line: &str) -> bool {
        let on_the_left = COMPARED.iter().any(|shape| {
            let pattern = shape.replace("{}", ".why");
            line.match_indices(&pattern).any(|(at, _)| {
                let after = line[at + pattern.len()..].chars().next();
                !(shape.ends_with("{}") && after.is_some_and(|c| c.is_alphanumeric() || c == '_'))
            })
        });
        on_the_left
            || ["== ", "!= "].iter().any(|op| {
                line.match_indices(op).any(|(at, _)| {
                    line[at + op.len()..]
                        .split(|c: char| c.is_whitespace() || ")};,{".contains(c))
                        .next()
                        .is_some_and(|operand| operand.ends_with(".why"))
                })
            })
    }

    /// The files a `#[cfg(test)]` module declaration in `file` names: a
    /// module's file, and its directory.
    fn test_modules(file: &Path, src: &str) -> Vec<PathBuf> {
        let lines: Vec<&str> = src.lines().map(str::trim).collect();
        let stem = file
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        let dir = file.parent().expect("a source file's directory");
        // Where a module this file declares lives (the reference's rule).
        let home = if ["mod", "lib", "main"].contains(&stem) {
            dir.to_path_buf()
        } else {
            dir.join(stem)
        };
        let mut found = Vec::new();
        for (i, line) in lines.iter().enumerate() {
            if !line.starts_with("#[cfg(test)]") {
                continue;
            }
            let mut path_attr = None;
            for item in &lines[i + 1..] {
                if let Some(rest) = item.strip_prefix("#[path = \"") {
                    path_attr = rest.split('"').next().map(|p| dir.join(p));
                    continue;
                }
                if item.starts_with("#[") || item.is_empty() {
                    continue;
                }
                let decl = item
                    .trim_start_matches("pub(crate) ")
                    .trim_start_matches("pub(super) ")
                    .trim_start_matches("pub ");
                if let Some(name) = decl.strip_prefix("mod ").and_then(|d| d.strip_suffix(';')) {
                    found.extend(path_attr.take().map_or_else(
                        || vec![home.join(format!("{name}.rs")), home.join(name)],
                        |p| vec![p],
                    ));
                }
                break;
            }
        }
        found
    }

    /// Every production source of spyc's own: `src/`'s `.rs` files but
    /// those a `#[cfg(test)]` declaration names, and what lies under them.
    fn spyc_sources(root: &Path) -> Vec<PathBuf> {
        let mut files = Vec::new();
        let mut dirs = vec![root.join("src")];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).expect("read a source directory") {
                let path = entry.expect("a directory entry").path();
                if path.is_dir() {
                    dirs.push(path);
                } else if path.extension().is_some_and(|x| x == "rs") {
                    files.push(path);
                }
            }
        }
        let mut test_only = BTreeSet::new();
        for file in &files {
            let src = std::fs::read_to_string(file).expect("read a source file");
            test_only.extend(test_modules(file, &src));
        }
        files.retain(|f| !test_only.iter().any(|t| f.starts_with(t)));
        files.sort();
        files
    }

    /// The version 1 rule, every client: no client compares a refusal's
    /// text, whose wording a later jar may change. It acts on the reason.
    #[test]
    fn no_client_compares_a_refusals_text() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut sources = spyc_sources(root);
        sources.extend(JAR_CRATE_CLIENTS.iter().map(|f| root.join(f)));
        let mut bound: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut handled = BTreeSet::new();
        let mut offences = Vec::new();
        for path in &sources {
            let file = path
                .strip_prefix(root)
                .expect("a source under the root")
                .to_string_lossy()
                .replace('\\', "/");
            let text = std::fs::read_to_string(path).expect("read a client's source");
            let production = crate::guard_support::production_half(&text);
            if ["Msg::Refused", "Refusal"]
                .iter()
                .any(|s| production.contains(s))
            {
                handled.insert(file.clone());
            }
            let names = text_bindings(&production);
            for (n, line) in production.lines().enumerate() {
                let code = line.trim_start();
                if code.starts_with("//") {
                    continue;
                }
                if let Some(name) = names.iter().find(|name| compares(code, name)) {
                    offences.push(format!("{file}:{}: compares `{name}`: {code}", n + 1));
                } else if compares_a_field(code) {
                    offences.push(format!("{file}:{}: compares a `.why`: {code}", n + 1));
                }
            }
            if !names.is_empty() {
                bound.insert(file, names);
            }
        }
        for file in BINDS_TEXT {
            assert!(
                bound.contains_key(file),
                "the guard found no refusal's text bound in {file}: it checks nothing there \
                 (bound in: {:?})",
                bound.keys().collect::<Vec<_>>()
            );
        }
        assert!(
            handled.contains(BY_REASON),
            "the guard found no refusal handled in {BY_REASON}"
        );
        assert!(
            offences.is_empty(),
            "a client acts on a refusal's reason, never its text:\n{}",
            offences.join("\n")
        );
    }
}
