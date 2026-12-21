//! #2239: a jar a restore left alone because it didn't answer, kept saved
//! for a later restore as the restore's flash says, stays that later
//! restore's. Once it answers again, the look for jars no spyc owns in the
//! spyc that kept it doesn't offer it, so `d` then `Y` there can't end the
//! program the flash said was kept; nor does the look of a spyc started
//! while a take-over's taker runs, which asks the taker. The program runs
//! on, `spyc --jars` lists it, and a later `spyc -r` takes it back. Both
//! ways a restore keeps a jar: `t`, the take-over of a session saved
//! elsewhere, and the pick of a crashed spyc's session.

use super::detach_window::{
    LOOKED, Stopped, crashed_plain, hold, listed, made_elsewhere, ownerless, signal, spyc_r_picks,
    spyc_r_row_in,
};
use super::*;

/// The point the `-r` spyc's look stands at before it reads any jar.
const BEFORE_READS: &str = "orphans-before-reads";

/// The `-r` spyc's pause points' directory (`SPYC_PAUSE_DIR`).
fn pauses(world: &World) -> PathBuf {
    world.root.join("kp")
}

/// The FIFO that holds the `-r` spyc's look before its reads.
fn look_fifo(world: &World) -> PathBuf {
    let dir = pauses(world);
    std::fs::create_dir_all(&dir).unwrap();
    let fifo = dir.join(BEFORE_READS);
    let made = std::process::Command::new("mkfifo")
        .arg(&fifo)
        .fork_status()
        .unwrap();
    assert!(made.success(), "mkfifo {}", fifo.display());
    fifo
}

/// A `-r` spyc, its home `home`, logging its look (`SPYC_DEBUG`), which
/// stands before its reads while the test holds [`look_fifo`]'s gate.
fn spyc_r_looking_late(world: &World, home: &str) -> Spyc {
    let home = world.home(home, 0);
    let pauses = pauses(world);
    Spyc::start_with(
        world,
        Path::new(env!("CARGO_BIN_EXE_spyc")),
        (&home, &world.root),
        &["-r"],
        &[
            ("SPYC_DEBUG", "1"),
            ("SPYC_PAUSE", BEFORE_READS),
            ("SPYC_PAUSE_DIR", pauses.to_str().unwrap()),
        ],
    )
}

/// A spyc in a project of its own, its home with no tabs, logging its look.
fn another_spyc(world: &World) -> Spyc {
    let home = world.home("hc", 0);
    let dir = world.project("gamma");
    Spyc::start_with(
        world,
        Path::new(env!("CARGO_BIN_EXE_spyc")),
        (&home, &dir),
        &[],
        &[("SPYC_DEBUG", "1"), ("SPYC_PAUSE", "none-such")],
    )
}

/// Every look line (`LOOKED`) the spycs here logged.
fn looks(world: &World) -> Vec<String> {
    std::fs::read_dir(world.state().join("spyc"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("spyc-debug-"))
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .flat_map(|text| {
            (text.lines())
                .filter(|l| l.starts_with(LOOKED))
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .collect()
}

/// The look lines once there are `n`.
fn looks_landed(world: &World, n: usize, at: &Spyc) -> Vec<String> {
    let mut said = Vec::new();
    eventually(
        &format!("{n} look(s) for jars no spyc owns land"),
        || {
            said = looks(world);
            said.len() >= n
        },
        || at.tail(),
    );
    said
}

/// What `spyc --jars` prints in `world`.
fn jars_listed(world: &World) -> String {
    let home = world.root.join("hd");
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_spyc"))
        .arg("--jars")
        .env_clear()
        .env(test_jars::LIFELINE, test_jars::lifeline())
        .envs(world.env(&home))
        .fork_output()
        .unwrap();
    assert!(out.status.success(), "spyc --jars: {out:?}");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// A crashed spyc's session, the jar of its first tab stopped (`SIGSTOP`);
/// with `take_over`, its record made to read as saved on another table, as
/// #1848's take-over finds one. A `-r` spyc restores it, by `t` or by its
/// pick, and says it left the stopped jar alone, kept for a later restore.
/// Its look for jars no spyc owns stands before its reads until the jar
/// answers again, then looks: it offers none, and the program runs on. With
/// `take_over`, a spyc started then, whose look asks the taker, offers none
/// either. `spyc --jars` lists the jar, and once the `-r` spyc has ended a
/// later `spyc -r` takes it back, its program the one that ran.
fn a_kept_jar_is_offered_by_no_look(take_over: bool) {
    assert!(
        include_str!("../../src/app/orphan_jars.rs")
            .contains(&format!("spyc_debug!(\"{LOOKED}{{offered}}\")")),
        "src/app/orphan_jars.rs no longer logs {LOOKED:?}, which this test reads"
    );
    let _turn = Turn::take();
    let (world, name, jars) = crashed_plain();
    let program = answered_pid(&jars[0], "program_pid");
    let jar = answered_pid(&jars[0], "pid");
    if take_over {
        made_elsewhere(&world, &name);
    }
    let go = look_fifo(&world);
    let stopped = Stopped::jars(&jars[..1]);
    let mut d = spyc_r_looking_late(&world, "hd");
    let number = listed(&d, &name);
    let asked = d.text().len();
    let after = |d: &Spyc| squeezed(d.text().get(asked..).unwrap_or_default());
    if take_over {
        d.type_keys(&[number, b't']);
    } else {
        d.type_keys(&[number]);
    }
    eventually(
        "the restore says it kept the jar that didn't answer for a later restore",
        || after(&d).contains("keptsavedforalaterrestore"),
        || d.tail(),
    );
    let gate = hold(&go, "the -r spyc's look stands before its reads");
    drop(stopped);
    eventually(
        "the kept jar answers again",
        || described(&jars[0], "pid").is_some(),
        String::new,
    );
    assert!(
        ownerless(&jars[0]),
        "premise: the kept jar has no owner; {}",
        d.tail()
    );
    drop(gate);
    let said = looks_landed(&world, 1, &d);
    assert_eq!(
        said,
        [format!("{LOOKED}0")],
        "the -r spyc's look offered the jar its restore said it kept for a later \
         restore, which d then Y there would end; {}",
        d.tail()
    );
    assert!(alive(program), "the kept jar's program was ended");
    if take_over {
        let c = another_spyc(&world);
        let said = looks_landed(&world, 2, &c);
        assert!(
            said.iter().all(|l| *l == format!("{LOOKED}0")),
            "a spyc started while the taker runs offered the jar the take-over kept: \
             {said:?}; {}",
            c.tail()
        );
        drop(c);
    }
    let stem = jars[0].file_stem().unwrap().to_string_lossy().into_owned();
    let listing = jars_listed(&world);
    assert!(
        (listing.lines())
            .any(|l| l.trim_start().starts_with(&stem) && l.contains(&format!("pid {program} "))),
        "spyc --jars doesn't list the kept jar {stem} running {program}: {listing}"
    );
    assert!(
        !squeezed(&d.text()).contains("nospycowns"),
        "the -r spyc offered jars no spyc owns: {}",
        d.tail()
    );
    signal(d.pid(), rustix::process::Signal::KILL);
    let _ = d.exit();
    eventually(
        "every jar of the session has no owner",
        || jars.iter().all(|j| ownerless(j)),
        String::new,
    );
    let (e, status, number) = spyc_r_row_in(&world, &name, "he");
    spyc_r_picks(&world, &e, number);
    eventually(
        "the later restore takes every jar back",
        || jars.iter().all(|j| answered_owner(j) == Some(e.pid())),
        || e.tail(),
    );
    assert_eq!(
        (
            answered_pid(&jars[0], "pid"),
            answered_pid(&jars[0], "program_pid")
        ),
        (jar, program),
        "the kept jar's program didn't come back as it ran; row {status:?}"
    );
}

/// [`a_kept_jar_is_offered_by_no_look`], by `t`: the take-over of a
/// session saved elsewhere.
#[test]
fn a_take_overs_kept_jar_is_offered_by_no_look() {
    a_kept_jar_is_offered_by_no_look(true);
}

/// [`a_kept_jar_is_offered_by_no_look`], by `spyc -r`'s pick of a crashed
/// spyc's session.
#[test]
fn a_restores_kept_jar_is_offered_by_no_look() {
    a_kept_jar_is_offered_by_no_look(false);
}
