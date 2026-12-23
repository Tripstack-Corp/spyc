//! #2236: a spyc's look for jars no spyc owns never offers a jar that same
//! spyc is starting. A `!` capture typed while the look reads has its jar
//! running with no owner until the capture's start takes it, its socket not
//! yet known to the loop; offered, `r` took it back a second time, a tab
//! beside the task that held it.

use super::*;

/// The line a spyc's debug log gives a look it makes again, a jar start of
/// its own under way when the look landed.
const LOOKED_AGAIN: &str = "orphan jars: the look is made again";

/// #2236: the look stands before its reads (`orphans-before-reads`) while a
/// `!` capture's start stands with its jar running and unowned
/// (`jar-spawned`). Let go, the look offers nothing; the capture takes its
/// jar, and the look made after offers nothing either.
#[test]
fn the_look_offers_no_jar_its_own_spyc_is_starting() {
    let _turn = Turn::take();
    let (mut world, look) = World::pausing_spyc_at("orphans-before-reads");
    let start = look.with_file_name("jar-spawned");
    let made = std::process::Command::new(crate::fork_lock::tool("mkfifo"))
        .arg(&start)
        .fork_status()
        .unwrap();
    assert!(made.success(), "mkfifo {}", start.display());
    world.spyc_pausing = Some("orphans-before-reads,jar-spawned".to_string());
    world.knobs.push(("SPYC_DEBUG", "1".into()));
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    // macOS scans a new executable on its first run: not inside the waits.
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    // No startup tab: the capture's is the first jar this spyc starts.
    let home = world.home("ha", 0);
    let a = Spyc::start(&world, spyc, (&home, &world.project("alpha")), &[], None);
    a.wait_drawn("alpha-files.txt");
    let mut held_look = None;
    eventually(
        "the look stands before its reads",
        || {
            held_look = held_look.take().or_else(|| opened_to_write(&look));
            held_look.is_some()
        },
        || a.tail(),
    );
    a.type_keys(
        format!(
            "!echo $$ $(pwd -P) >> {}; exec cat\r",
            world.starts_file().display()
        )
        .as_bytes(),
    );
    let mut held_start = None;
    eventually(
        "the capture's start stands, its jar running",
        || {
            held_start = held_start.take().or_else(|| opened_to_write(&start));
            held_start.is_some()
        },
        || a.tail(),
    );
    eventually(
        "the capture's jar listens with no owner",
        || {
            world
                .jars()
                .iter()
                .any(|s| described(s, "owner").is_some_and(|o| o.starts_with("none")))
        },
        || format!("jars {:?}; {}", world.jars(), a.tail()),
    );
    drop(held_look);
    let debug = || {
        let dir = world.state().join("spyc");
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("spyc-debug-"))
            .filter_map(|e| std::fs::read_to_string(e.path()).ok())
            .collect::<String>()
    };
    eventually(
        "the look lands",
        || {
            let said = debug();
            said.contains(detach_window::LOOKED) || said.contains(LOOKED_AGAIN)
        },
        || a.tail(),
    );
    drop(held_start);
    eventually(
        "the capture's program starts",
        || !world.starts().is_empty(),
        || a.tail(),
    );
    let mut offered = None;
    eventually(
        "a look lands with no jar start under way",
        || {
            offered = detach_window::looked(&world);
            offered.is_some()
        },
        || a.tail(),
    );
    assert_eq!(
        offered.as_deref(),
        Some("orphan jars: the look offers 0"),
        "the look offered a jar its own spyc is starting; {}",
        a.tail()
    );
}
