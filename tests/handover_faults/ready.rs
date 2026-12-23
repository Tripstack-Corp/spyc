//! What runs before a handover test acts ([`running`]): every jar owned
//! and saved with its program, every program started once, and every tab
//! landed on its spyc's loop.

use super::*;

/// Wait for each spyc in `owning` to own its number of jars, and no other
/// jar to run, each program started once, and for each a saved session to
/// name all its jars, and each tab's program (its last autosave, which a
/// crash leaves behind: one made while a tab starts names its jar alone,
/// #2523), and each of its tabs to have landed on its loop (a `^d` while a
/// tab's jar is still starting is refused, ruling 89): what runs before the
/// fault. Every jar under the test's directory is in it, the ones a handover
/// moves and the ones that stay.
pub fn running(world: &World, owning: &[(i32, usize)]) -> Before {
    let total: usize = owning.iter().map(|(_, n)| n).sum();
    let owned = || {
        let jars = world.jars();
        jars.len() == total
            && world.starts().len() == total
            && owning.iter().all(|&(owner, n)| {
                let mine: Vec<&PathBuf> = jars
                    .iter()
                    .filter(|s| pid_of(s, "owner_pid") == Some(owner))
                    .collect();
                mine.len() == n
                    && world.saved().iter().any(|m| {
                        mine.iter()
                            .all(|j| m.jars.contains(j) && m.names_program_of(j))
                            && tabs_landed(world, owner)
                                >= mine.iter().filter(|j| m.tabs.contains(j)).count()
                    })
            })
    };
    eventually(&format!("{owning:?} own their jars, saved"), owned, || {
        let owners: Vec<_> = world.jars().iter().map(|s| described(s, "owner")).collect();
        let landed: Vec<_> = owning
            .iter()
            .map(|&(owner, _)| (owner, tabs_landed(world, owner)))
            .collect();
        format!(
            "jars {:?}, owners {owners:?}, tabs landed {landed:?}, saved {:?}, starts {:?}",
            world.jars(),
            world.saved(),
            std::fs::read_to_string(world.starts_file())
        )
    });
    let jars = world
        .jars()
        .into_iter()
        .map(|s| {
            let program = answered_pid(&s, "program_pid");
            (s, program)
        })
        .collect();
    let mut starts = world.starts();
    starts.sort();
    Before {
        jars,
        starts,
        owners: Vec::new(),
    }
}

/// How many of spyc `pid`'s tabs have landed on its loop, their stand-ins
/// replaced: each says so in its event log as it lands, started or taken
/// back from its jar.
fn tabs_landed(world: &World, pid: i32) -> usize {
    noted_by(world, pid)
        .iter()
        .filter(|l| l.contains("tab started: ") || l.contains(": taken back from its jar"))
        .count()
}
