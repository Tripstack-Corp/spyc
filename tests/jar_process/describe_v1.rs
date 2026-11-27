//! H9 (#1449): the `describe` keys a spyc of any later release reads from a
//! version-1 jar, and the grammar of each value, from a jar of this build.
//! `crates/spyc-jar/tests/wire_v1.rs` pins the `Description` frame's bytes;
//! this pins what spyc reads out of it, for as long as a 3.0.0 jar runs: the
//! orphan finder, a takeover, `spyc shutdown`, the store's sweep, jar
//! upgrades and a proxy that follows its jar. A key renamed, or a value
//! written another way, fails here.

use super::*;

/// What spyc tells a tab's jar, which a later spyc reads back
/// (`pane::jar::orphans`), and the attach client's `terminal`.
const TOLD: &[(&str, &str)] = &[
    ("is", "pane"),
    ("label", "a tab"),
    ("command", "claude --resume"),
    ("agent", "claude"),
    ("project", "proj"),
    ("project_home", "/w/proj"),
    ("pane_id", "0192f0e4-0000-7000-8000-0000000000aa"),
    ("owner_mcp", "/tmp/spyc/mcp-4242.sock"),
    ("terminal", "ssh"),
];

fn digits(v: &str) -> bool {
    !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit())
}

/// `none`, or `none for N s`: how long the jar has had no owner.
fn ownerless(v: &str) -> bool {
    v == "none"
        || v.strip_prefix("none for ")
            .and_then(|rest| rest.strip_suffix(" s"))
            .is_some_and(digits)
}

#[test]
fn every_key_spyc_reads_is_described_in_its_grammar() {
    let mut jar = Jar::start(&[], &sh("sleep 1000"));
    let owner = jar.connect(Role::Owner);
    for (key, value) in TOLD {
        owner
            .send(&Msg::SetInfo {
                key: (*key).into(),
                value: (*value).into(),
            })
            .expect("tell the jar");
    }
    eventually("the jar to be told", || {
        described(&jar, "terminal") == "ssh"
    });
    let said = spyc_jar::client::describe(&jar.socket).expect("describe");
    let says = |key: &str| field(&said, key);
    assert_eq!(says("owner"), "connected");
    assert_eq!(says("owner_pid"), std::process::id().to_string());
    assert!(digits(&says("program_pid")), "{said:?}");
    assert_eq!(says("program"), "/bin/sh -c sleep 1000");
    // `<version> <path>`: the version orders builds (H4).
    let jar_field = says("jar");
    let (version, path) = jar_field.split_once(' ').unwrap_or_default();
    assert_eq!(version, spyc_jar::PACKAGE_VERSION, "{jar_field}");
    assert!(path.starts_with('/'), "{jar_field}");
    // A store entry's name, or nothing for a jar run from outside a store.
    let build = says("build");
    assert!(
        !build.contains(['/', ' ']),
        "the store's sweep matches it to an entry's name: {build:?}"
    );
    for (key, value) in TOLD {
        assert_eq!(says(key), *value, "{key} reads back as told");
    }
    // The program's directory, as the start named it; empty for the jar's own.
    let cwd = said
        .iter()
        .find(|(k, _)| k == "cwd")
        .map(|(_, v)| v.as_str());
    assert!(
        cwd.is_some_and(|c| c.is_empty() || c.starts_with('/')),
        "{said:?}"
    );

    drop(owner);
    eventually("the jar to have no owner", || {
        ownerless(&described(&jar, "owner"))
    });
    let said = spyc_jar::client::describe(&jar.socket).expect("describe");
    assert!(ownerless(&field(&said, "owner")), "{said:?}");
    assert_eq!(field(&said, "owner_pid"), "");
    assert!(
        ["detached", "silent", "closed"].contains(&field(&said, "owner_left").as_str()),
        "owner_left names why its owner went: {said:?}"
    );
    assert_eq!(
        field(&said, "owner_mcp"),
        "",
        "a gone owner's MCP socket is forgotten"
    );

    let ended = Jar::keeping_its_exit(&[], &sh("exit 7"));
    eventually("the program's exit to be kept", || {
        described(&ended, "exit") == "7"
    });
    let signaled = Jar::keeping_its_exit(&[], &sh("kill -TERM $$"));
    eventually("the program's signal to be kept", || {
        described(&signaled, "exit") == "signal 15"
    });
}
