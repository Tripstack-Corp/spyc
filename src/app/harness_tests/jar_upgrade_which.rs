//! Which jars spyc upgrades, with real ones: a jar that runs a copy of the
//! entry it was asked to take runs this build (#2069).

use super::super::jar_upgrades::{JarUpgrades, Looked};
use super::jar_start::{built_jar, jar_app, short_dir};
use super::jar_upgrade_silent::{entry, flashed, next_look, open, says, upgrades};
use crate::pane::jar::UPGRADE_WAIT;

/// #2069: a jar started from outside any store takes an upgrade by copying the
/// entry beside its socket, and names the copy. That is the build it was asked
/// to take: the next tab's jar is asked too, and the next spyc finds both on
/// this build.
#[test]
fn a_jar_that_resumed_as_its_own_copy_of_the_entry_counts_as_upgraded() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let new = entry(&dir.path().join("store"), "new-build");
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (a, a_socket) = open(&mut app, dir.path());
        let (b, _) = open(&mut app, dir.path());
        assert_eq!(
            says(&a_socket, "build").as_deref(),
            Some(""),
            "premise: the jar runs from outside a store"
        );
        let program = says(&a_socket, "program_pid");

        upgrades(&mut app, &new, &a);
        let copy = says(&a_socket, "build").unwrap_or_default();
        assert!(
            copy.starts_with("spyc-jar."),
            "premise: it runs a copy of its own: {copy:?}"
        );
        assert_eq!(
            says(&a_socket, "program_pid"),
            program,
            "its program ran on"
        );
        let said = flashed(&app);
        assert!(said.contains("its jar runs new-build now"), "{said}");
        upgrades(&mut app, &new, &b);

        app.runtime.jar_upgrades = JarUpgrades::default();
        for id in [a, b] {
            assert_eq!(
                next_look(&mut app, &new, UPGRADE_WAIT),
                Some((id, Looked::Current)),
                "the next spyc finds it on this build"
            );
        }
    });
}
