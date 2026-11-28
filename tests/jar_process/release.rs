//! An owner's going, as the jar reports it while it happens.

use super::*;

/// Issue #1398: an owner going is never reported half-gone. While the jar
/// releases an owner (paused at `owner-released`), a lookup's `describe`
/// reads either the owner with its pid, or no owner: never an owner
/// `connected` with no pid, which spyc once took for another spyc's.
#[test]
#[ignore = "red until #1398 (fix/jar-release-owner-1398)"]
fn a_query_during_an_owners_release_sees_it_whole_or_gone() {
    let pause = Pause::new(&["owner-released"]);
    let mut jar = Jar::start_env(&pause.env(), &[], &["/bin/cat"]);
    let owner = jar.connect(Role::Owner);
    let pid = described(&jar, "owner_pid");
    assert!(
        !pid.is_empty(),
        "premise: a connected owner's pid is described"
    );
    drop(owner);
    let at = pause.reached("owner-released");
    let fields = describe_within(&jar.socket).expect("a describe during the release");
    drop(at);
    let (owner, owner_pid) = (field(&fields, "owner"), field(&fields, "owner_pid"));
    assert!(
        (owner == "connected" && owner_pid == pid) || owner.starts_with("none"),
        "a query during the release read owner {owner:?} with pid {owner_pid:?}"
    );
}
