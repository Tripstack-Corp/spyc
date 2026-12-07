//! A refusal's text as spyc's jar clients show it. Version 1's rule: a client
//! acts on a refusal's reason, never its text, whose wording a later jar may
//! change. The text comes off a socket, so what a tab shows of it holds no
//! control character and is bounded.
//!
//! The guard here keeps every client from comparing a refusal's text, or
//! holding a text the jar refuses with: spyc's production source and every
//! file of the jar crate but the jar's own side. It fails closed, naming the
//! clients it must find refusals handled in and texts it must find the jar
//! refusing with.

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

    /// A refusal's text with a terminal's escape sequence, line breaks, a
    /// character that reverses the text after it, and far more than a tab
    /// shows: the note holds its words, none of the rest, and a few lines at
    /// most.
    #[test]
    fn a_refusals_text_reaches_its_tab_without_control_characters_and_bounded() {
        let why = format!(
            "go\x1b]0;away\x07 \x1b[2Jnow\u{202E}\r\n{}",
            "x".repeat(100_000)
        );
        let note = note_for(&why);
        assert!(!note.chars().any(char::is_control), "{note:?}");
        assert!(!note.contains('\u{202E}'), "{note:?}");
        assert!(
            note.contains("go\\u{1b}]0;away\\u{7} \\u{1b}[2Jnow\\u{202e}\\r\\nxxx"),
            "{note:?}"
        );
        assert!(
            note.chars().count() <= spyc_jar::client::SHOWN_AT_MOST + 64,
            "{} characters",
            note.chars().count()
        );
    }

    /// The jar crate's own side, which sends refusals: every other file of
    /// the crate is scanned as a client's.
    const JAR_SIDE: [&str; 4] = ["jar/", "held.rs", "upgrade.rs", "validation.rs"];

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

    /// What compares text: any of these in a statement that holds a
    /// refusal's text acts on it.
    const COMPARISONS: [&str; 22] = [
        "==",
        "!=",
        " < ",
        " > ",
        " <= ",
        " >= ",
        ".contains(",
        ".starts_with(",
        ".ends_with(",
        ".strip_prefix(",
        ".strip_suffix(",
        ".split_once(",
        ".eq(",
        ".eq_ignore_ascii_case(",
        ".cmp(",
        ".find(",
        ".rfind(",
        ".matches(",
        "match ",
        "matches!(",
        "assert_eq!(",
        "assert_ne!(",
    ];

    /// A fixed run of words in a jar's text, or in a client's literal, at
    /// least this long and holding a space, is matched; a shorter one could be
    /// anyone's words.
    const TEXT_AT_LEAST: usize = 8;

    /// Whether a fixed run of a literal is prose long enough to match.
    fn prose(text: &str) -> bool {
        text.trim().len() >= TEXT_AT_LEAST && text.trim().contains(' ')
    }

    fn is_ident(s: &str) -> bool {
        s.starts_with(|c: char| c.is_ascii_lowercase() || c == '_')
            && s != "_"
            && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    }

    /// A pattern's name, without its `ref` or `mut`.
    fn bound(pattern: &str) -> Option<&str> {
        let name = pattern
            .trim()
            .trim_start_matches("ref ")
            .trim_start_matches("mut ")
            .trim();
        is_ident(name).then_some(name)
    }

    /// `src`'s code, comments dropped (a `//` inside a string literal is
    /// no comment), as one line.
    fn code(src: &str) -> String {
        src.lines()
            .map(|line| {
                let mut quoted = false;
                let mut escaped = false;
                let mut prev = ' ';
                for (at, c) in line.char_indices() {
                    match c {
                        '\\' if quoted && !escaped => escaped = true,
                        '"' if !escaped => quoted = !quoted,
                        '/' if !quoted && prev == '/' => return &line[..at - 1],
                        _ => escaped = false,
                    }
                    prev = c;
                }
                line
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// `src`'s statements: cut at `;`, `,`, braces and `=>`, so a comparison
    /// rustfmt splits over lines is one statement, and each arm of a match
    /// its own.
    fn statements(src: &str) -> Vec<String> {
        code(src)
            .replace("=>", ";")
            .split([';', ',', '{', '}'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect()
    }

    /// Whether `text` holds `name` as a whole word.
    fn holds(text: &str, name: &str) -> bool {
        let word = |c: char| c.is_alphanumeric() || c == '_';
        text.match_indices(name).any(|(at, _)| {
            !text[..at].chars().next_back().is_some_and(word)
                && !text[at + name.len()..].chars().next().is_some_and(word)
        })
    }

    /// Whether `text` reads a `.why` field.
    fn reads_a_field(text: &str) -> bool {
        text.match_indices(".why").any(|(at, m)| {
            !text[at + m.len()..]
                .chars()
                .next()
                .is_some_and(|c| c.is_alphanumeric() || c == '_')
        })
    }

    /// The names `src` binds a refusal's text to: the `why` of a
    /// `Refused { .. }` or a `Refusal { .. }`, what a `::Refused(..)` or
    /// `::Busy(..)` holds, and, until none is new, what a `let` binds of
    /// any of them or of a `.why`.
    fn text_bindings(src: &str) -> BTreeSet<String> {
        let src = code(src);
        let mut names = BTreeSet::new();
        for open in ["Refused {", "Refusal {"] {
            for (at, _) in src.match_indices(open) {
                let body = &src[at + open.len()..];
                for field in body[..body.find('}').unwrap_or(body.len())].split(',') {
                    let field = field.trim();
                    let name = match field.split_once(':') {
                        None if field == "why" => Some("why"),
                        Some((key, pattern)) if key.trim() == "why" => bound(pattern),
                        _ => None,
                    };
                    names.extend(name.map(String::from));
                }
            }
        }
        for open in ["::Refused(", "::Busy("] {
            for (at, _) in src.match_indices(open) {
                let body = &src[at + open.len()..];
                names
                    .extend(bound(&body[..body.find(')').unwrap_or(body.len())]).map(String::from));
            }
        }
        loop {
            let before = names.len();
            for statement in statements(&src) {
                let Some((head, value)) = statement
                    .strip_prefix("let ")
                    .and_then(|s| s.split_once('='))
                else {
                    continue;
                };
                let carries = reads_a_field(value) || names.iter().any(|n| holds(value, n));
                let name = bound(head.split(':').next().unwrap_or(head));
                if let Some(name) = name.filter(|_| carries) {
                    names.insert(name.to_string());
                }
            }
            if names.len() == before {
                return names;
            }
        }
    }

    /// The statements of `src` that compare a refusal's text: one holding a
    /// name in `names`, or a `.why`, beside an operator that compares, or
    /// after a `match` or a macro that compares.
    fn comparisons(src: &str, names: &BTreeSet<String>) -> Vec<String> {
        let carries = |s: &str| reads_a_field(s) || names.iter().any(|n| holds(s, n));
        statements(src)
            .into_iter()
            .filter(|s| {
                COMPARISONS.iter().any(|c| {
                    let subject = if c.ends_with(' ') || c.ends_with("!(") {
                        s.split_once(c).map(|(_, after)| after)
                    } else {
                        s.contains(c).then_some(s.as_str())
                    };
                    subject.is_some_and(carries)
                })
            })
            .collect()
    }

    /// The string literals of `text`, as written; a quote that is a char or
    /// byte literal (`'"'`, `b'"'`) opens none.
    fn string_literals(text: &str) -> Vec<String> {
        let text = text.replace("'\\\"'", "' '").replace("'\"'", "' '");
        let mut found = Vec::new();
        let mut rest = text.as_str();
        while let Some(open) = rest.find('"') {
            let after = &rest[open + 1..];
            let mut close = None;
            let mut escaped = false;
            for (at, c) in after.char_indices() {
                match c {
                    '\\' if !escaped => escaped = true,
                    '"' if !escaped => {
                        close = Some(at);
                        break;
                    }
                    _ => escaped = false,
                }
            }
            let Some(close) = close else { break };
            found.push(after[..close].to_string());
            rest = &after[close + 1..];
        }
        found
    }

    /// The fixed runs of `text`'s string literals: each literal cut at its
    /// format placeholders (`{..}`), its empty runs left out.
    fn literals(text: &str) -> Vec<String> {
        let mut runs = Vec::new();
        for literal in string_literals(text) {
            for (i, run) in literal.split('{').enumerate() {
                let run = if i == 0 {
                    run
                } else {
                    run.split_once('}').map_or("", |(_, r)| r)
                };
                if !run.is_empty() {
                    runs.push(run.to_string());
                }
            }
        }
        runs
    }

    /// The texts the jar side refuses with: the fixed prose runs of the
    /// literals of each of its statements that refuses or makes a `why`, cut
    /// at `;` and `}` only, so a refusal's reason and its text are one
    /// statement.
    fn jar_texts(root: &Path) -> BTreeSet<String> {
        let src = root.join("crates/spyc-jar/src");
        let mut texts = BTreeSet::new();
        for file in rust_files(&src) {
            let rel = file
                .strip_prefix(&src)
                .expect("under the crate")
                .to_string_lossy()
                .replace('\\', "/");
            if !JAR_SIDE.iter().any(|side| rel.starts_with(side)) {
                continue;
            }
            let text = std::fs::read_to_string(&file).expect("read the jar's source");
            let production = code(&crate::guard_support::production_half(&text));
            for statement in production.split([';', '}']) {
                let refuses = ["Refused {", "refuse(", "Err((reason::"]
                    .iter()
                    .any(|s| statement.contains(s));
                if refuses || holds(statement, "why") {
                    texts.extend(literals(statement).into_iter().filter(|t| prose(t)));
                }
            }
        }
        texts
    }

    /// Whether `src` makes a `Msg::Refused` with a text of its own, as only
    /// the jar's side does.
    fn sends_a_refusal(src: &str) -> bool {
        let src = code(src);
        src.match_indices("Msg::Refused {").any(|(at, m)| {
            let body = &src[at + m.len()..];
            body[..body.find('}').unwrap_or(body.len())].contains("why:")
        })
    }

    /// Whether a function's body reads a refusal: one off the socket
    /// (`Msg::Refused`), a connect's (`Refusal`), or one handed on in a
    /// `::Refused(..)` or a `::Busy(..)`.
    fn reads_a_refusal(body: &str) -> bool {
        let body = code(body);
        ["Msg::Refused", "Refusal", "::Refused(", "::Busy("]
            .iter()
            .any(|s| body.contains(s))
    }

    /// Each function of `src`, its signature and body: from a line that
    /// starts one to where its braces close.
    fn functions(src: &str) -> Vec<String> {
        let lines: Vec<&str> = src.lines().collect();
        let mut found = Vec::new();
        for (i, line) in lines.iter().enumerate() {
            let t = line.trim_start();
            let starts = [
                "fn ",
                "pub fn ",
                "pub(crate) fn ",
                "pub(super) fn ",
                "const fn ",
            ]
            .iter()
            .any(|head| t.starts_with(head));
            if !starts {
                continue;
            }
            let (mut depth, mut opened, mut body) = (0i32, false, String::new());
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
            found.push(body);
        }
        found
    }

    /// Every `.rs` file under `dir`, sorted.
    fn rust_files(dir: &Path) -> Vec<PathBuf> {
        let mut files = Vec::new();
        let mut dirs = vec![dir.to_path_buf()];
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
        files.sort();
        files
    }

    /// The guard's own reading: every way of binding a refusal's text and of
    /// comparing it is seen, and a longer name, a reason, or text only shown,
    /// is not.
    #[test]
    fn the_guard_sees_each_way_of_comparing_a_refusals_text() {
        let names = text_bindings(
            "Ok(Msg::Refused { reason, why }) => a,\n\
             Try::Refused(ref w) => b,\n\
             let copy = r.why.clone();\n\
             let again: String = copy;",
        );
        for name in ["why", "w", "copy", "again"] {
            assert!(names.contains(name), "{name} unbound: {names:?}");
        }
        for compared in [
            "if why == INPUT_REFUSED {}",
            "if why\n    == INPUT_REFUSED {}",
            "if INPUT_REFUSED != why {}",
            "why.contains(\"input\");",
            "match &*why { \"a\" => {} }",
            "match &why[..] {}",
            "matches!(why.as_str(), \"x\");",
            "if r.why.trim() == TEXT {}",
            "if TEXT != r.why {}",
            "if again == TEXT {}",
        ] {
            assert!(
                !comparisons(compared, &names).is_empty(),
                "unseen: {compared}"
            );
        }
        for shown in [
            "whys == x;",
            "if reason == why_not {}",
            "r.reason == reason::INVALID;",
            "format!(\"refused: {why}\");",
            "Some(r) if r.reason == X => Try::Refused(r.why.clone()),",
            "let why = match answer { A => x }",
            "why.chars().filter_map(|c| match c { _ => None });",
        ] {
            assert!(comparisons(shown, &names).is_empty(), "seen: {shown}");
        }
        assert_eq!(
            string_literals(r#"let q = '"'; let b = b'"'; "an owner""#),
            vec!["an owner".to_string()]
        );
        assert_eq!(
            literals(r#"refuse(reason::X, format!("jar speaks {v}")); "a \"b\" c""#),
            vec!["jar speaks ".to_string(), r#"a \"b\" c"#.to_string()]
        );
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
        let mut files = rust_files(&root.join("src"));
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
    /// text, whose wording a later jar may change, nor holds a text the jar
    /// refuses with where it reads a refusal. It acts on the reason. A
    /// string elsewhere that shares words with a jar's text is no match.
    #[test]
    fn no_client_compares_a_refusals_text() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let texts = jar_texts(root);
        for premise in [
            "the program isn't reading its input",
            "the jar already has an owner",
        ] {
            assert!(texts.contains(premise), "the jar's texts read: {texts:?}");
        }
        let crate_src = root.join("crates/spyc-jar/src");
        let mut sources = spyc_sources(root);
        sources.extend(rust_files(&crate_src).into_iter().filter(|f| {
            let rel = f.strip_prefix(&crate_src).expect("under the crate");
            let rel = rel.to_string_lossy().replace('\\', "/");
            !JAR_SIDE.iter().any(|side| rel.starts_with(side))
        }));
        let mut bound: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut handled = BTreeSet::new();
        let mut reading = BTreeSet::new();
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
            for statement in comparisons(&production, &names) {
                offences.push(format!("{file}: compares a refusal's text: {statement}"));
            }
            // A text is matched where a refusal is read: in a function that
            // reads one, with a plain literal (one with no placeholder).
            let readers: Vec<String> = functions(&production)
                .into_iter()
                .filter(|body| reads_a_refusal(body))
                .collect();
            if !readers.is_empty() {
                reading.insert(file.clone());
            }
            for body in readers.iter().map(|b| code(b)) {
                for text in texts.iter().filter(|t| body.contains(t.as_str())) {
                    offences.push(format!("{file}: holds the jar's text {text:?}"));
                }
                let plain = string_literals(&body)
                    .into_iter()
                    .filter(|l| !l.contains('{') && prose(l));
                for literal in plain {
                    if let Some(text) = texts.iter().find(|t| t.contains(literal.trim())) {
                        offences.push(format!(
                            "{file}: holds {literal:?}, of the jar's text {text:?}"
                        ));
                    }
                }
            }
            let codec = file.ends_with("spyc-jar/src/proto.rs");
            if !codec && sends_a_refusal(&production) {
                offences.push(format!(
                    "{file}: sends a refusal, which only the jar's side does"
                ));
            }
            if !names.is_empty() {
                bound.insert(file, names);
            }
        }
        for file in BINDS_TEXT {
            assert!(
                reading.contains(file),
                "the guard found no function reading a refusal in {file}: it checks no \
                 literal there (found in: {reading:?})"
            );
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
