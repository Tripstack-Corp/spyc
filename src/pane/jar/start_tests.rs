//! A jar's start reaches it whatever else this spyc starts meanwhile (#1350).
//! spyc hands each jar its start on its standard input, and the jar reads it
//! to its end. On a pipe, that end comes only once every copy of the pipe's
//! writer is closed, and Rust on macOS makes a pipe with `pipe`, marking it
//! close-on-exec a moment later: a child another thread spawns in that moment
//! keeps a writer for its life, the jar never sees the end of its start,
//! never binds, and its tab fails "didn't answer". The test does by
//! construction what that race does: while a jar's start is under way it
//! hands every pipe writer this process holds to a long-lived child of its
//! own, in a process of its own so no other test's pipes are touched.

// A module of its own, which the jar's source scans read as a test's.
#[cfg(test)]
mod checks {
    use crate::fork_lock::Fork;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use super::super::place::{HOLD, Place};
    use super::super::start_bytes;
    use super::super::test_dir::TestDir;
    use super::super::tests::{built_jar, place_in, short_dir};

    /// The pipes this process holds open, by descriptor.
    fn pipes() -> Vec<PathBuf> {
        use std::os::unix::fs::FileTypeExt;
        let dir = if Path::new("/proc/self/fd").is_dir() {
            Path::new("/proc/self/fd")
        } else {
            Path::new("/dev/fd")
        };
        let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| std::fs::metadata(p).is_ok_and(|m| m.file_type().is_fifo()))
            .collect();
        found.sort();
        found
    }

    /// Run in a process of its own by the tests below: start a jar, a tab's
    /// or a session's as `JAR_TEST_START_LEAK` says, whose start is held up
    /// until every pipe writer this process holds has gone to a long-lived
    /// child, as the race leaves one, then see the jar answer.
    #[test]
    #[ignore = "run in a process of its own: it hands this process's pipes to other processes"]
    fn a_jar_started_while_its_pipes_leak() {
        let Some(kind) = std::env::var_os("JAR_TEST_START_LEAK") else {
            return;
        };
        let dir = TestDir::new("sp");
        let began = dir.path().join("began");
        let go = dir.path().join("go");
        let jar = super::super::warmed(
            std::env::current_exe()
                .unwrap()
                .ancestors()
                .skip(1)
                .map(|d| d.join("spyc-jar"))
                .find(|j| j.is_file())
                .expect("a built spyc-jar: make test builds it"),
        );
        let gated = dir.path().join("gated-jar");
        crate::fork_lock::write_file(
            &gated,
            crate::test_programs::gated_jar(Some(&began), &go, &jar),
        )
        .unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&gated, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let place = Place {
            binary: gated,
            dirs: vec![
                dir.path().join("spyc"),
                dir.path().join("spyc").join("jars"),
            ],
            tokens: dir.path().join("tokens"),
            hold: HOLD,
            repaint_hold: Duration::from_secs(2),
        };
        let before = pipes();
        // A start longer than a pipe holds, so a writer is still at it once the
        // jar begins, in one argument Linux still takes (`MAX_ARG_STRLEN`,
        // 128 KiB).
        let command = format!("exec cat # {}", "x".repeat(100 * 1024));
        let cwd = dir.path().to_path_buf();
        let starting = std::thread::spawn(move || -> Result<Started, String> {
            if kind == "session" {
                return super::super::session::start_in(
                    &place,
                    "leak",
                    (
                        super::super::session::Program(
                            vec!["/bin/sh".into(), "-c".into(), command],
                            Vec::new(),
                        ),
                        &cwd,
                    ),
                    (24, 80),
                    || {},
                )
                .map(Started::Session)
                .map_err(|e| format!("{e:#}"));
            }
            crate::pane::pty_host::PtyHost::spawn(crate::pane::pty_host::PtySpec {
                project_env: &[],
                shell: None,
                command: &command,
                rows: 24,
                cols: 80,
                cwd: &cwd,
                env: &[],
                term: "dumb",
                nudge_winch: false,
                debug_dump: false,
                exec_replace: false,
                capture_launch_env: false,
                jar: Some(super::super::Spec {
                    place,
                    name: "0123456789abcdef".into(),
                    adopt: None,
                    adopt_process: None,
                    retake: false,
                    only_back: false,
                    after_quit: None,
                    replay_from: None,
                    exit_linger: None,
                    watch: None,
                    info: Vec::new(),
                }),
                earlier: crate::pane::earlier::Earlier::None,
                forget: crate::pane::earlier::Forget::default(),
                keep_unfinished: false,
            })
            .map(|host| Started::Tab(Box::new(host)))
            .map_err(|e| format!("{e:#}"))
        });
        // A start that fails, or ends, before its jar has begun is said below.
        crate::patience::until("the jar to begin", Duration::from_millis(10), || {
            began.exists() || starting.is_finished()
        });
        // Once no process is being started: musl's `posix_spawn`, and std's fork,
        // wait on a pipe of their own for the child's `exec`. A writer of that one
        // kept elsewhere would hold the start up, though spyc's own pipes do not.
        crate::fork_lock::starts_over();
        let mut holders = Holders(Vec::new());
        for pipe in pipes().into_iter().filter(|p| !before.contains(p)) {
            if let Ok(writer) = std::fs::OpenOptions::new().write(true).open(&pipe) {
                holders.0.push(held_by_another(writer));
            }
        }
        eprintln!(
            "pipe writers handed to other processes: {}",
            holders.0.len()
        );
        std::fs::write(&go, "").unwrap();
        crate::patience::until("the jar's start to end", Duration::from_millis(10), || {
            starting.is_finished()
        });
        let started = starting.join().unwrap();
        drop(holders);
        match started.expect("the jar never saw the end of its start") {
            Started::Tab(mut host) => host.shutdown(Duration::from_millis(500)),
            // The session's jar, which this test started, holds for a
            // terminal: end it.
            Started::Session(socket) => {
                let pid = spyc_jar::client::describe(&socket)
                    .unwrap()
                    .into_iter()
                    .find_map(|(k, v)| (k == "pid").then(|| v.parse::<i32>().unwrap()))
                    .expect("the jar says its pid");
                let _ = rustix::process::kill_process(
                    rustix::process::Pid::from_raw(pid).unwrap(),
                    rustix::process::Signal::TERM,
                );
            }
        }
    }

    /// Programs that hold what they were given, ended with this, a panic too.
    struct Holders(Vec<std::process::Child>);

    impl Drop for Holders {
        fn drop(&mut self) {
            for holder in &mut self.0 {
                let _ = holder.kill();
                let _ = holder.wait();
            }
        }
    }

    /// A long-lived program that holds `writer`, and nothing the test's caller waits
    /// for the end of.
    fn held_by_another(writer: std::fs::File) -> std::process::Child {
        std::process::Command::new("/bin/sleep")
            .arg("600")
            .stdin(std::process::Stdio::null())
            .stdout(writer)
            .stderr(std::process::Stdio::null())
            .fork_spawn()
            .unwrap()
    }

    /// What a start under way became.
    enum Started {
        Tab(Box<crate::pane::pty_host::PtyHost>),
        Session(PathBuf),
    }

    /// Run [`a_jar_started_while_its_pipes_leak`] for `kind`, and say what it
    /// printed and whether it passed.
    fn leaked_start(kind: &str) -> (bool, String) {
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "pane::jar::start_tests::checks::a_jar_started_while_its_pipes_leak",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("JAR_TEST_START_LEAK", kind)
            .fork_output()
            .unwrap();
        let said = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (said.contains("1 passed"), said)
    }

    /// The race, by construction: a tab's jar's start still reaches it when
    /// another process holds a copy of every pipe writer this spyc held while
    /// starting it.
    #[test]
    fn a_jars_start_reaches_it_whatever_else_holds_this_spycs_pipes() {
        let (passed, said) = leaked_start("tab");
        assert!(passed, "{said}");
    }

    /// The same for a session's own jar, which `^d` and `:detach project`
    /// start.
    #[test]
    fn a_sessions_jar_start_reaches_it_whatever_else_holds_this_spycs_pipes() {
        let (passed, said) = leaked_start("session");
        assert!(passed, "{said}");
    }

    /// Run by [`shell_in_a_jar`]: start a program in a jar, in a project that
    /// sets `JAR_TEST_TABS_SHELL` as its `SHELL` when that is given.
    #[test]
    #[ignore = "run in a process of its own, with a SHELL of its own or none"]
    fn a_program_says_its_shell() {
        let Some(said) = std::env::var_os("JAR_TEST_SAYS_SHELL") else {
            return;
        };
        let tabs: Vec<(String, String)> = (std::env::var("JAR_TEST_TABS_SHELL").into_iter())
            .map(|shell| ("SHELL".to_string(), shell))
            .collect();
        let dir = short_dir();
        let place = place_in(dir.path(), built_jar());
        let (said, whole) = (PathBuf::from(said), dir.path().join("whole"));
        let command = format!(
            "printenv SHELL > {0}; mv {0} {1}",
            whole.display(),
            said.display()
        );
        let mut host = crate::pane::pty_host::PtyHost::spawn(crate::pane::pty_host::PtySpec {
            project_env: &tabs,
            // Neither SHELL the test names need be there to run the command.
            shell: Some("/bin/sh"),
            command: &command,
            rows: 24,
            cols: 80,
            cwd: dir.path(),
            env: &[],
            term: "dumb",
            nudge_winch: false,
            debug_dump: false,
            exec_replace: false,
            capture_launch_env: false,
            jar: Some(super::super::Spec {
                place,
                name: "shell".into(),
                adopt: None,
                adopt_process: None,
                retake: false,
                only_back: false,
                after_quit: None,
                replay_from: None,
                exit_linger: None,
                watch: None,
                info: Vec::new(),
            }),
            earlier: crate::pane::earlier::Earlier::None,
            forget: crate::pane::earlier::Forget::default(),
            keep_unfinished: false,
        })
        .unwrap();
        crate::patience::until("the program to run", Duration::from_millis(20), || {
            said.exists()
        });
        host.shutdown(Duration::from_millis(500));
    }

    /// The `SHELL` a program in a jar has, started by a spyc whose own is
    /// `spycs` in a project that sets `tabs`.
    fn shell_in_a_jar(spycs: Option<&Path>, tabs: Option<&Path>) -> String {
        let dir = short_dir();
        let said = dir.path().join("shell");
        let mut spyc = std::process::Command::new(std::env::current_exe().unwrap());
        for (name, shell) in [("SHELL", spycs), ("JAR_TEST_TABS_SHELL", tabs)] {
            match shell {
                Some(shell) => spyc.env(name, shell),
                None => spyc.env_remove(name),
            };
        }
        let out = spyc
            .args([
                "--exact",
                "pane::jar::start_tests::checks::a_program_says_its_shell",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("JAR_TEST_SAYS_SHELL", &said)
            .fork_output()
            .unwrap();
        let printed = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(printed.contains("1 passed"), "{printed}");
        std::fs::read_to_string(&said).unwrap()
    }

    /// #2537: a program in a jar is given the user's own shell when spyc was
    /// started with no `SHELL`, as by a service manager or in a container, and as
    /// one outside a jar is.
    #[test]
    fn a_program_in_a_jar_has_a_shell_though_spyc_has_none() {
        let shell = shell_in_a_jar(None, None);
        assert!(
            Path::new(shell.trim()).is_absolute(),
            "the program's SHELL: {shell:?}"
        );
    }

    /// The user's own shell only fills a gap: a program in a jar keeps the
    /// `SHELL` spyc was started with.
    #[test]
    fn a_program_in_a_jar_keeps_the_shell_spyc_has() {
        let spycs = Path::new("/spycs/own/sh");
        assert_eq!(shell_in_a_jar(Some(spycs), None).trim(), "/spycs/own/sh");
    }

    /// Nor does it take the place of the one the project sets (`:setenv SHELL`),
    /// whether spyc has one or not.
    #[test]
    fn a_program_in_a_jar_keeps_the_shell_its_project_sets() {
        let tabs = Path::new("/the/projects/sh");
        for spycs in [None, Some(Path::new("/spycs/own/sh"))] {
            let shell = shell_in_a_jar(spycs, Some(tabs));
            assert_eq!(shell.trim(), "/the/projects/sh", "spyc's own: {spycs:?}");
        }
    }

    /// Whether `attrs` hold `#[cfg(test)]`: the parsed form of
    /// `guard_support::production_half`, whose text cut can leave a file syn can't read.
    fn test_only(attrs: &[syn::Attribute]) -> bool {
        attrs.iter().any(|a| {
            a.path().is_ident("cfg") && a.parse_args::<syn::Ident>().is_ok_and(|i| i == "test")
        })
    }

    /// An item's attributes, for the kinds that carry `#[cfg(test)]` here.
    fn item_attrs(item: &syn::Item) -> &[syn::Attribute] {
        match item {
            syn::Item::Fn(i) => &i.attrs,
            syn::Item::Mod(i) => &i.attrs,
            syn::Item::Impl(i) => &i.attrs,
            syn::Item::Const(i) => &i.attrs,
            syn::Item::Static(i) => &i.attrs,
            syn::Item::Use(i) => &i.attrs,
            syn::Item::Struct(i) => &i.attrs,
            syn::Item::Enum(i) => &i.attrs,
            syn::Item::Trait(i) => &i.attrs,
            syn::Item::Type(i) => &i.attrs,
            syn::Item::Macro(i) => &i.attrs,
            _ => &[],
        }
    }

    /// What makes a pipe, or a pair whose reader waits for every copy of its
    /// other end to close: a call or a function named for one, in code or in
    /// a macro's tokens, and the calls a renamed import of one makes.
    fn pipe_makers(src: &str, path: &Path) -> usize {
        use syn::visit::Visit;
        const NAMES: [&str; 7] = [
            "piped",
            "pipe",
            "pipe2",
            "pipe_with",
            "socketpair",
            "openpty",
            "openpt",
        ];
        /// Methods: `Command::output`, `Child::wait_with_output`, and a
        /// PTY system's `openpty`.
        const METHODS: [&str; 3] = ["output", "wait_with_output", "openpty"];
        struct Makers {
            names: std::collections::BTreeSet<String>,
            /// What a bare call of a `pair` is named: `pair` itself, and
            /// each name a `use` gives one.
            pairs: std::collections::BTreeSet<String>,
            found: usize,
        }
        impl Makers {
            fn named(&self, segments: &[String]) -> bool {
                match segments {
                    [.., last] if self.names.contains(last) => true,
                    [one] => self.pairs.contains(one),
                    // A socketpair at each call: `UnixStream::pair`, the jar's
                    // own by any path or alias, and any `pair` the guard can't
                    // place, which fails it closed.
                    [.., ty, last] => last == "pair" && !ty.is_empty(),
                    _ => false,
                }
            }
        }
        impl<'a> Visit<'a> for Makers {
            fn visit_item(&mut self, item: &'a syn::Item) {
                if !test_only(item_attrs(item)) {
                    syn::visit::visit_item(self, item);
                }
            }
            fn visit_impl_item_fn(&mut self, f: &'a syn::ImplItemFn) {
                if !test_only(&f.attrs) {
                    syn::visit::visit_impl_item_fn(self, f);
                }
            }
            fn visit_use_rename(&mut self, rename: &'a syn::UseRename) {
                if self.names.contains(&rename.ident.to_string()) {
                    self.names.insert(rename.rename.to_string());
                }
                if rename.ident == "pair" {
                    self.pairs.insert(rename.rename.to_string());
                }
            }
            fn visit_path(&mut self, path: &'a syn::Path) {
                let segments: Vec<String> =
                    path.segments.iter().map(|s| s.ident.to_string()).collect();
                if segments.len() > 1 && self.named(&segments) {
                    self.found += 1;
                }
                syn::visit::visit_path(self, path);
            }
            fn visit_expr_call(&mut self, call: &'a syn::ExprCall) {
                if let syn::Expr::Path(callee) = &*call.func
                    && callee.path.segments.len() == 1
                    && self.named(&[callee.path.segments[0].ident.to_string()])
                {
                    self.found += 1;
                }
                syn::visit::visit_expr_call(self, call);
            }
            fn visit_expr_method_call(&mut self, call: &'a syn::ExprMethodCall) {
                let method = call.method.to_string();
                if METHODS.contains(&method.as_str())
                    && (method != "output" || call.args.is_empty())
                {
                    self.found += 1;
                }
                syn::visit::visit_expr_method_call(self, call);
            }
            fn visit_macro(&mut self, mac: &'a syn::Macro) {
                fn walk(makers: &mut Makers, tokens: proc_macro2::TokenStream) {
                    use proc_macro2::{Delimiter, TokenTree};
                    let tokens: Vec<TokenTree> = tokens.into_iter().collect();
                    // The ident before, across a path's `::`, and whether a
                    // `.` came just before.
                    let (mut before, mut dot) = (String::new(), false);
                    for (at, token) in tokens.iter().enumerate() {
                        match token {
                            TokenTree::Group(g) => walk(makers, g.stream()),
                            TokenTree::Ident(i) => {
                                let name = i.to_string();
                                // A method is called, not a field read: `(` next,
                                // and `output` takes no arguments.
                                let called = matches!(
                                    tokens.get(at + 1),
                                    Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Parenthesis
                                        && (name != "output" || g.stream().is_empty())
                                );
                                // A bare name is a path only when it isn't a
                                // method's and is called.
                                let path = if before.is_empty() {
                                    makers.names.contains(&name)
                                        || (!dot
                                            && called
                                            && makers.named(std::slice::from_ref(&name)))
                                } else {
                                    makers.named(&[before, name.clone()])
                                };
                                if path || (dot && called && METHODS.contains(&name.as_str())) {
                                    makers.found += 1;
                                }
                                (before, dot) = (name, false);
                                continue;
                            }
                            TokenTree::Punct(p) if p.as_char() == ':' => {
                                dot = false;
                                continue;
                            }
                            TokenTree::Punct(p) => {
                                (before, dot) = (String::new(), p.as_char() == '.');
                                continue;
                            }
                            TokenTree::Literal(_) => {}
                        }
                        (before, dot) = (String::new(), false);
                    }
                }
                walk(self, mac.tokens.clone());
            }
        }
        let file = syn::parse_file(src).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        if test_only(&file.attrs) {
            return 0;
        }
        let mut makers = Makers {
            names: NAMES.iter().map(ToString::to_string).collect(),
            pairs: std::iter::once("pair".to_string()).collect(),
            found: 0,
        };
        // Renamed imports first, then the calls they make.
        makers.visit_file(&file);
        makers.found = 0;
        makers.visit_file(&file);
        makers.found
    }

    /// The same race wherever spyc reads a child's pipe to its end, or a child
    /// reads one from spyc: spyc spawns from many threads, so a child another
    /// thread starts as the pipe is made can keep its writer, and the reader waits
    /// as long as that child lives. No production code makes such a pipe. Found
    /// by `rg -n 'piped|pipe(2|_with)?\(|socketpair|openpty|pair\(|\.output\(\)|wait_with_output' src crates`,
    /// production halves only; [`pipe_makers`] says what counts. Fails closed:
    /// it must find the code it scans, and each exception must still be there.
    #[test]
    fn no_reader_waits_for_the_end_of_a_pipe_another_spawn_can_hold() {
        /// Where a pipe stays, and why.
        const EXCEPTIONS: [(&str, usize, &str); 16] = [
            (
                "crates/spyc-jar/src/cli.rs",
                3,
                "`spyc-jar --detach` (#2182), a process of its own that spawns its one \
                 child, the jar, from its one thread: no other spawn can take a writer",
            ),
            (
                "src/clipboard.rs",
                2,
                "a paste's helper's stdout and stderr: filed as #1323",
            ),
            (
                "src/clipboard/helper.rs",
                1,
                "a copy's helper's stdin: filed as #1323. spyc waits for no end of it: \
                 the text is with the helper once it has read it all, and the next copy \
                 ends a helper that still waits",
            ),
            (
                "src/pane/pty_host/native.rs",
                1,
                "the PTY spyc opens for a program of its own: both ends close-on-exec \
                 from their open (#1844), so no process another thread starts can hold it",
            ),
            (
                "src/terminal/close_watch.rs",
                1,
                "the terminal's close watch's stop line (#2242): it ends by `shutdown`, \
                 which reaches the watch whoever else holds a copy",
            ),
            (
                "src/pane/jar/exit_watch.rs",
                1,
                "a jar's exit watch's stop line (#1800): it ends by `shutdown`, which \
                 reaches the reader whoever else holds a copy",
            ),
            (
                "src/mcp/far.rs",
                1,
                "a far agent's door's stop line (#2182): it ends by `shutdown`, which \
                 reaches the accepting thread whoever else holds a copy",
            ),
            (
                "src/remote/behind.rs",
                1,
                "the input of the `ssh` that takes `spyc` to a host (#2874), written at the \
                 pace of the answers: its script counts the bytes and ends at the last, and a \
                 copy given up has its `ssh` killed, so none waits for the pipe's end",
            ),
            (
                "src/remote/tools_dir.rs",
                1,
                "the script that keeps a host's tools directory (#2182): its answer is \
                 waited for by a clock and by its `ssh` ending, never by the pair's end, \
                 which `shutdown` makes whoever else holds a copy. A file in its place \
                 would be the host's to fill, or its standard input would end at once",
            ),
            (
                "src/mcp/statusline.rs",
                1,
                "`spyc --statusline`, a process of its own that spawns this one child \
                 from its one spawning thread: no other spawn can take the writer",
            ),
            (
                "crates/spyc-jar/src/upgrade.rs",
                4,
                "the jar's handover, slice C's: the blob's pipe, its helper and its one \
                 call (made, then marked close-on-exec, while no other thread can start \
                 a process: the held program has started, under the lock the upgrade \
                 holds, and the validator and holder start on the upgrade's own path), \
                 and `jar::pair` to the new image and to the holder",
            ),
            (
                "crates/spyc-jar/src/validation.rs",
                4,
                "the jar's validation of a new binary, slice C's: the validator's \
                 standard input, output and error, each a `jar::pair` (the helper and \
                 its three calls), which the jar shuts down as the validation ends, so \
                 no reader waits for an end another process holds (#1721)",
            ),
            (
                "crates/spyc-jar/src/jar/accept.rs",
                1,
                "`jar::pair`, the socketpair every slice C caller takes (to the new \
                 image, to the holder, to a validator), each end set `SO_NOSIGPIPE`",
            ),
            (
                "crates/spyc-jar/src/pty.rs",
                1,
                "the jar's PTY, opened as the jar starts, before it has a thread that \
                 spawns",
            ),
            (
                "crates/spyc-jar/src/jar/mod.rs",
                1,
                "the jar's bells (issue #1425), made as the jar is set up, before it has \
                 a thread that spawns; nobody waits for their end",
            ),
            (
                "src/pane/jar/fake.rs",
                1,
                "the test jar's wake (#2187): its reading thread waits for a byte a \
                 vanish writes, never for the end, and holds the writer itself",
            ),
        ];
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut dirs = vec![root.join("src"), root.join("crates")];
        let (mut scanned, mut found) = (0, std::collections::BTreeMap::new());
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                let name = path.file_name().unwrap().to_string_lossy().into_owned();
                if path.is_dir() {
                    // `harness_tests` is a `#[cfg(test)]` module of `app`.
                    if !matches!(name.as_str(), "tests" | "harness_tests" | "target" | "fuzz") {
                        dirs.push(path);
                    }
                    continue;
                }
                // Test-only modules, by their names.
                if path.extension().is_none_or(|x| x != "rs")
                    || name.ends_with("tests.rs")
                    || name == "test_support.rs"
                {
                    continue;
                }
                scanned += 1;
                let src = std::fs::read_to_string(&path).unwrap();
                let n = pipe_makers(&src, &path);
                if n > 0 {
                    let rel = path.strip_prefix(root).unwrap().display().to_string();
                    found.insert(rel, n);
                }
            }
        }
        assert!(
            scanned > 100,
            "premise: the scan reads the code ({scanned} files)"
        );
        let allowed: std::collections::BTreeMap<String, usize> = EXCEPTIONS
            .iter()
            .map(|(file, n, _)| ((*file).to_string(), *n))
            .collect();
        assert_eq!(
            found, allowed,
            "a pipe a reader waits on the end of, beside spawns on other threads: use a file"
        );
    }

    /// The guard's reading: each way to make a pipe counts, renamed or not.
    #[test]
    fn every_way_to_make_a_pipe_is_counted() {
        for (src, n) in [
            ("fn f() { let (r, w) = std::io::pipe().unwrap(); }", 1),
            ("use std::io::pipe as p; fn f() { let _ = p(); }", 1),
            ("use std::io::pipe; fn f() { let _ = pipe(); }", 1),
            (
                "fn f() { let _ = rustix::pipe::pipe_with(Default::default()); }",
                1,
            ),
            ("fn f() { let _ = nix::unistd::pipe2(0); }", 1),
            ("fn f() { let _ = unsafe { libc::pipe(p) }; }", 1),
            ("fn f() { let _ = UnixStream::pair(); }", 1),
            ("fn f() { c.stdin(Stdio::piped()).spawn(); }", 1),
            (
                "fn f() { let o = c.output(); let o = k.wait_with_output(); }",
                2,
            ),
            ("fn f() { let p = native_pty_system().openpty(size); }", 1),
            ("fn f() { assert!(c.output().is_ok()); }", 1),
            (
                "fn f() { drop(vec![UnixStream::pair(), Ok(std::io::pipe())]); }",
                2,
            ),
            (
                "fn f() { drop(format!(\"{}{}\", t.output, p.pair(1))); }",
                0,
            ),
            (
                "fn f() { drop(vec![c.output(), k.wait_with_output()]); }",
                2,
            ),
            ("fn f() { let pipe = 1; let _ = pipe + w.output(x); }", 0),
        ] {
            assert_eq!(pipe_makers(src, Path::new("t.rs")), n, "{src}");
        }
    }

    /// `jar::pair` makes a socketpair at each call, so each call counts,
    /// however it is named (#1378), as well as the `UnixStream::pair` inside it:
    /// from inside the jar's own modules too, and through an alias of its
    /// module. A call of a `pair` the guard can't place counts as one.
    #[test]
    fn every_call_of_the_jars_socketpair_is_counted() {
        for (src, n) in [
            ("fn f() { let _ = crate::jar::pair(); }", 1),
            ("fn f() { let _ = super::super::jar::pair(); }", 1),
            ("use crate::jar::pair; fn f() { let _ = pair(); }", 1),
            (
                "use crate::jar::pair as socketpair; fn f() { let _ = socketpair(); }",
                1,
            ),
            ("use crate::jar::{self}; fn f() { let _ = jar::pair(); }", 1),
            ("fn f() { drop(vec![crate::jar::pair()]); }", 1),
            ("fn f() { let _ = super::pair(); }", 1),
            ("fn f() { let _ = accept::pair(); }", 1),
            ("fn f() { let _ = pair(); }", 1),
            ("use super::accept::pair; fn f() { let _ = pair(); }", 1),
            ("use super::accept::pair as sp; fn f() { let _ = sp(); }", 1),
            ("use crate::jar as j; fn f() { let _ = j::pair(); }", 1),
            ("fn f() { drop(vec![pair(), j::pair()]); }", 2),
            ("fn f() { let _ = other::pair(); }", 1),
            ("fn f() { let _ = p.pair(); }", 0),
        ] {
            let path = Path::new("crates/spyc-jar/src/jar/conn.rs");
            assert_eq!(pipe_makers(src, path), n, "{src}");
        }
    }

    /// A capture's start that fits a jar's standard input without what the jar
    /// holds still fits with it (#2230): a long command, said again as the jar's
    /// `command` and `label`, must not make a jar refuse a start it took before.
    /// The loop's `SetInfo` names such a jar instead.
    #[test]
    fn a_start_that_fits_without_what_its_jar_holds_still_fits() {
        let command = format!("echo {}", "x".repeat(400 * 1024));
        let start = spyc_jar::cli::Start {
            token: vec![b't'; 16],
            socket: PathBuf::from("/tmp/a-jar.sock"),
            cwd: Some(PathBuf::from("/tmp")),
            rows: 24,
            cols: 80,
            hold: None,
            exit_linger: Some(spyc_jar::cli::UNTIL_READ),
            argv: vec!["/bin/sh".into(), "-c".into(), command.clone()],
        };
        assert!(start.encode().len() as u64 <= spyc_jar::cli::START_MAX);
        let told: spyc_jar::cli::Info = vec![
            ("is".into(), "capture".into()),
            ("command".into(), command.clone()),
            ("label".into(), format!("! {command}")),
        ];
        let bytes = start_bytes(&start, &told);
        assert!(
            bytes.len() as u64 <= spyc_jar::cli::START_MAX,
            "a start of {} bytes, over the jar's {}",
            bytes.len(),
            spyc_jar::cli::START_MAX
        );
        assert_eq!(spyc_jar::cli::Start::parse(&bytes).unwrap(), start);
    }

    /// A start well under the cap still carries what its jar holds.
    #[test]
    fn a_short_start_carries_what_its_jar_holds() {
        let start = spyc_jar::cli::Start {
            token: vec![b't'; 16],
            socket: PathBuf::from("/tmp/a-jar.sock"),
            cwd: None,
            rows: 24,
            cols: 80,
            hold: None,
            exit_linger: None,
            argv: vec!["/bin/sh".into(), "-c".into(), "make".into()],
        };
        let told: spyc_jar::cli::Info = vec![("command".into(), "make".into())];
        let (_, _, info) =
            spyc_jar::cli::Start::parse_with_info(&start_bytes(&start, &told), false).unwrap();
        assert_eq!(info, told);
    }
}
