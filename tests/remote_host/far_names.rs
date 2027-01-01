//! Far names spyc puts in its commands: a far `HOME` of non-ASCII
//! letters is readied like any other, and a far variable spyc can't use is
//! named readably.

use std::path::{Path, PathBuf};

use super::{Far, Setup, build_info, holds_this_build, names_in, this_builds_info, with_config};

/// A directory of the test's, `0700`, by its real path.
fn scratch() -> (tempfile::TempDir, PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::Builder::new()
        .prefix("rw")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .expect("a directory of the test's");
    let root = std::fs::canonicalize(dir.path()).expect("its real path");
    (dir, root)
}

/// A host whose client sends it `var`.
fn sends(var: &str) -> Setup<'static> {
    Setup {
        runtime_sent: var == "XDG_RUNTIME_DIR",
        ..Setup::default()
    }
}

/// A runtime directory of this machine's whose path leaves ssh no room for its
/// socket is said so, with the variables that name it.
#[test]
fn a_runtime_directory_too_long_for_ssh_is_said_plainly() {
    let Some(mut far) = Far::start() else { return };
    let (_dir, root) = scratch();
    far.ssh.control_dir = root.join("x".repeat(90));
    match far.connect() {
        Err(spyc::remote::Failure::Other(said)) => {
            for word in ["too long", "XDG_RUNTIME_DIR", "TMPDIR"] {
                assert!(said.contains(word), "no {word}: {said}");
            }
        }
        other => panic!("{other:?}"),
    }
}

/// A far `HOME` whose name ends in a non-ASCII letter, two bytes in UTF-8
/// (`é`) or three (`中`): spyc readies it, puts this build in its store
/// there whole, the entry runs as this build, and the next connect finds it
/// there and trusts it.
#[test]
fn a_far_home_of_non_ascii_letters_is_readied_and_runs_this_build_whole() {
    for name in ["home-é", "home-中"] {
        let (_dir, root) = scratch();
        let home = root.join(name);
        std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700)
            .create(&home)
            .expect("the far HOME");
        let home = home.to_str().expect("premise: a UTF-8 path").to_string();
        let Some(far) = Far::start_far_env(&[("HOME", &home)]) else {
            return;
        };
        let ready = far
            .connect()
            .unwrap_or_else(|f| panic!("{name}: connect: {f}\n{}", far.host.said()));
        assert!(
            ready.pushed,
            "{name}: an empty far side gets the build: {ready:?}"
        );
        assert_eq!(ready.state, format!("{home}/.local/state/spyc"), "{name}");
        assert!(
            holds_this_build(Path::new(&ready.entry)),
            "{name}: this build whole in {}",
            ready.entry
        );
        assert_eq!(
            build_info(&PathBuf::from(&ready.jar)),
            Ok(this_builds_info()),
            "{name}: the far entry runs as this build"
        );
        let again = far
            .connect()
            .unwrap_or_else(|f| panic!("{name}: again: {f}\n{}", far.host.said()));
        assert!(!again.pushed, "{name}: the build was there: {again:?}");
    }
}

/// A far `XDG_STATE_HOME` or `XDG_RUNTIME_DIR` holding a line break, as a
/// client that sends it (`SendEnv`) can make it, one forging a line of
/// spyc's question's answer: the connect names the variable and the line
/// break, never the far side's answer, and makes nothing.
#[test]
fn a_far_variable_holding_a_line_break_is_named_readably() {
    for var in ["XDG_STATE_HOME", "XDG_RUNTIME_DIR"] {
        let (_dir, root) = scratch();
        let value = format!("{}/a\nuid=0", root.display());
        let Some(mut far) = Far::start_set_up(&sends(var)) else {
            return;
        };
        with_config(&mut far, &format!("  SendEnv {var}\n"));
        far.ssh.env.push((var.into(), Some(value.into())));
        let said = match far.connect() {
            Err(failure) => failure.to_string(),
            Ok(ready) => panic!("{var}: a line break is refused: {ready:?}"),
        };
        assert!(
            said.contains(&format!("${var}")) && said.contains("line break"),
            "{var}: names the variable and the line break: {said:?}"
        );
        assert!(
            !said.contains("uid=0") && !said.contains('\n'),
            "{var}: not the far side's answer: {said:?}"
        );
        assert_eq!(
            names_in(&root),
            Vec::<String>::new(),
            "{var}: nothing made beside it"
        );
    }
}

/// A far `XDG_STATE_HOME` or `XDG_RUNTIME_DIR` ending in a carriage
/// return: the connect names the character, and makes no directory of the
/// name without it (#2294).
#[test]
fn a_far_variable_ending_in_a_carriage_return_is_refused_and_makes_nothing() {
    for var in ["XDG_STATE_HOME", "XDG_RUNTIME_DIR"] {
        let (_dir, root) = scratch();
        let value = format!("{}/a\r", root.display());
        let Some(mut far) = Far::start_set_up(&sends(var)) else {
            return;
        };
        with_config(&mut far, &format!("  SendEnv {var}\n"));
        far.ssh.env.push((var.into(), Some(value.into())));
        let said = match far.connect() {
            Err(failure) => failure.to_string(),
            Ok(ready) => panic!("{var}: a carriage return is refused: {ready:?}"),
        };
        assert!(
            said.contains("U+000D"),
            "{var}: names the character: {said:?}"
        );
        assert_eq!(
            names_in(&root),
            Vec::<String>::new(),
            "{var}: nothing made without it"
        );
    }
}
