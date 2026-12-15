//! #1965: `:detach project` lets the moved jars go before the spyc in the
//! new session's own jar takes them back. A spyc started in between finds
//! them with no owner, and offers none of them as jars no spyc owns: `d` and
//! `Y` there would end the moved tabs' programs, and `r` would take them
//! from the new session.

use super::*;

/// The line a spyc's debug log (`SPYC_DEBUG`) gives its look for jars no
/// spyc owns once it lands, the count after it.
const LOOKED: &str = "orphan jars: the look offers ";

/// The line in this world's debug logs that starts with [`LOOKED`]: only
/// the third spyc here writes one.
fn looked(world: &World) -> Option<String> {
    std::fs::read_dir(world.state().join("spyc"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("spyc-debug-"))
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .find_map(|text| {
            text.lines()
                .find(|l| l.starts_with(LOOKED))
                .map(str::to_string)
        })
}

/// Whether the jar at `socket` says it has no owner, asked until it answers.
fn ownerless(socket: &Path) -> bool {
    matches!(ask(socket, "owner"), Said::Is(Some(o)) if o.starts_with("none"))
}

/// A spyc started while `:detach project alpha` stands with every moved
/// jar let go and the new session's own jar not yet started
/// (`move.resaved`) offers none of them; let go on, the new session's spyc
/// takes each back, its program the one that ran.
#[test]
fn a_spyc_started_mid_detach_offers_none_of_the_moved_jars() {
    assert!(
        include_str!("../../src/app/orphan_jars.rs")
            .contains(&format!("spyc_debug!(\"{LOOKED}{{offered}}\")")),
        "src/app/orphan_jars.rs no longer logs {LOOKED:?}, which this test reads"
    );
    let _turn = Turn::take();
    let (world, fifo) = World::pausing_spyc_at("move.resaved");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let (a, _) = plain(&world, spyc, ("ha", "alpha"), Runs::Tabs, None);
    let beta = world.project("beta");
    a.type_keys(b" n\x15");
    a.type_keys(format!("{}\r", beta.display()).as_bytes());
    a.wait_drawn("beta-files.txt");
    let before = running(&world, &[(a.pid(), 2 * TABS)]);
    a.type_keys(b":detach project alpha\r");
    let mut gate = None;
    eventually(
        "the detaching spyc stands at move.resaved",
        || {
            gate = gate.take().or_else(|| opened_to_write(&fifo));
            gate.is_some()
        },
        || a.tail(),
    );
    let moved: Vec<PathBuf> = world
        .saved()
        .into_iter()
        .find(|m| m.pid.is_none())
        .map_or_default(|m| m.jars);
    assert_eq!(
        moved.len(),
        TABS,
        "premise: the moved session, no running spyc's, names alpha's jars: {:?}",
        world.saved()
    );
    eventually(
        "every moved jar hears the detaching spyc let it go",
        || moved.iter().all(|s| ownerless(s)),
        || {
            format!(
                "{:?}",
                moved
                    .iter()
                    .map(|s| described(s, "owner"))
                    .collect::<Vec<_>>()
            )
        },
    );

    let home = world.home("hc", 0);
    let gamma = world.project("gamma");
    let c = Spyc::start_with(&world, spyc, (&home, &gamma), &[], &[("SPYC_DEBUG", "1")]);
    c.wait_drawn("gamma-files.txt");
    let mut said = None;
    eventually(
        "the third spyc's look for jars no spyc owns lands",
        || {
            said = looked(&world);
            said.is_some()
        },
        || c.tail(),
    );
    assert_eq!(
        said.as_deref(),
        Some(format!("{LOOKED}0").as_str()),
        "a spyc started while :detach handed the moved jars over offered them as no \
         spyc's; {}",
        c.tail()
    );

    drop(gate);
    eventually(
        "the moved session's own jar runs its spyc",
        || world.sessions().len() == 1 && pid_of(&world.sessions()[0], "program_pid").is_some(),
        || a.tail(),
    );
    let taker = answered_pid(&world.sessions()[0], "program_pid");
    wait_owned(&world, &moved, taker);
    nothing_lost(
        &world,
        &before,
        "a spyc started while :detach handed jars over",
    );
    assert!(
        !squeezed(&c.text()).contains("nospycowns"),
        "the third spyc offered jars no spyc owns: {}",
        c.tail()
    );
    no_check_fired(&world, "after the detach");
}
