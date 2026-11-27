//! `spyc --session-versions` (H6, #1449): the session versions this build
//! reads, which a handover's giver asks of the spyc installed before it hands
//! it the session. A later giver parses this line, so its form is pinned:
//! numbers, one space apart, on one line.

#[test]
fn spyc_says_which_session_versions_it_reads() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_spyc"))
        .arg("--session-versions")
        .env_remove("SPYC_PANE_ID")
        .output()
        .expect("spyc runs");
    assert!(out.status.success(), "{out:?}");
    let said = String::from_utf8(out.stdout).unwrap();
    let reads: Vec<u32> = said
        .trim_end_matches('\n')
        .split(' ')
        .map(|v| v.parse().unwrap())
        .collect();
    assert_eq!(reads, [1, 2, 3], "{said:?}");
}
