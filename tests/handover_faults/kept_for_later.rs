//! #2239: a jar a restore left alone because it didn't answer, kept saved
//! for a later restore as the restore's flash says, stays that later
//! restore's. Once it answers again, the look for jars no spyc owns in the
//! spyc that kept it doesn't offer it, so `d` then `Y` there can't end the
//! program the flash said was kept; nor does the look of a spyc started
//! while a take-over's taker runs, which asks the taker. The program runs
//! on, `spyc --jars` lists it, and a later `spyc -r` takes it back. Both
//! ways a restore keeps a jar: `t`, the take-over of a session saved
//! elsewhere, and the pick of a crashed spyc's session.
//!
//! #2325, #2326: the jar stays kept beyond the spyc that kept it. A spyc
//! started while that spyc runs offers it no more after a pick than after a
//! take-over, and when that spyc hands its session on (`^d`, `:upgrade`),
//! the spyc that takes the session takes the jar back: neither its look nor
//! that of a spyc started afterwards offers it.
//!
//! #2340: the spyc that kept the jar has saved its session, naming it, by
//! the time its restore says it kept it, so a spyc started at once finds the
//! jar listed by a running spyc's session.

use super::detach_window::{
    FRAME_END, LOOKED, Stopped, crashed_plain, crashed_plain_in, crashed_with_a_task,
    each_session_takes_back_its_own, hold, jars_kept_unopened_by, listed, made_elsewhere,
    ownerless, signal, spyc_r_picks, spyc_r_row_in,
};
use super::saved_since::tabs_saved_by;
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
    let made = std::process::Command::new(crate::fork_lock::tool("mkfifo"))
        .arg(&fifo)
        .fork_status()
        .unwrap();
    assert!(made.success(), "mkfifo {}", fifo.display());
    fifo
}

/// A `-r` spyc run from `exe`, its home `home`, logging its look
/// (`SPYC_DEBUG`), which stands before its reads while the test holds
/// [`look_fifo`]'s gate. A spyc it hands its session to stands there too.
fn spyc_r_looking_late(world: &World, home: &str, exe: &Path) -> Spyc {
    let home = world.home(home, 0);
    let pauses = pauses(world);
    Spyc::start_with(
        world,
        exe,
        (&home, &world.root),
        &["-r"],
        &[
            ("SPYC_DEBUG", "1"),
            ("SPYC_PAUSE", BEFORE_READS),
            ("SPYC_PAUSE_DIR", pauses.to_str().unwrap()),
        ],
    )
}

/// A spyc in a project of its own, `project`, its home `home` with no
/// tabs, logging its look.
pub fn another_spyc(world: &World, home: &str, project: &str) -> Spyc {
    let home = world.home(home, 0);
    let dir = world.project(project);
    Spyc::start_with(
        world,
        Path::new(env!("CARGO_BIN_EXE_spyc")),
        (&home, &dir),
        &[],
        &[("SPYC_DEBUG", "1"), ("SPYC_PAUSE", "none-such")],
    )
}

/// Every look line (`LOOKED`) the spycs here logged.
pub fn looks(world: &World) -> Vec<String> {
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
pub fn looks_landed(world: &World, n: usize, at: &Spyc) -> Vec<String> {
    looks_landed_while(world, n, || at.tail())
}

/// [`looks_landed`], `seen` saying what the spyc that looks shows.
pub fn looks_landed_while(world: &World, n: usize, seen: impl Fn() -> String) -> Vec<String> {
    let mut said = Vec::new();
    eventually(
        &format!("{n} look(s) for jars no spyc owns land"),
        || {
            said = looks(world);
            said.len() >= n
        },
        seen,
    );
    said
}

/// How many of the looks here offered a jar.
fn offering(world: &World) -> usize {
    let none = format!("{LOOKED}0");
    looks(world).iter().filter(|l| **l != none).count()
}

/// What `spyc --jars` prints in `world`.
pub fn jars_listed(world: &World) -> String {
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
/// later `spyc -r` of the session takes it back, its program the one that ran.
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
    let d = spyc_r_looking_late(&world, "hd", Path::new(env!("CARGO_BIN_EXE_spyc")));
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
        let c = another_spyc(&world, "hc", "gamma");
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
    let status = each_session_takes_back_its_own(&world, d, &name, &jars);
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

/// How the spyc that kept a jar hands its session on.
#[derive(Clone, Copy, Debug)]
enum By {
    /// `^d`.
    CtrlD,
    /// `:upgrade`, a newer spyc installed where the spyc started from: in a
    /// spyc not in a session's jar, `^d`'s handover.
    Upgrade,
}

/// spyc installed in the test's own directory, its `spyc-jar` beside it,
/// as an `:upgrade` needs, for [`newer_installed`] to replace.
fn installed(world: &World) -> PathBuf {
    let bin = world.root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let installed = bin.join("spyc");
    copy_program(env!("CARGO_BIN_EXE_spyc"), &installed).unwrap();
    copy_program(env!("CARGO_BIN_EXE_spyc-jar"), bin.join("spyc-jar")).unwrap();
    let _ = std::process::Command::new(&installed)
        .arg("--version")
        .fork_output();
    installed
}

/// The last of what `text` shows.
fn last_of(text: &str) -> &str {
    let at = text.len().saturating_sub(2000);
    let at = (at..text.len())
        .find(|&i| text.is_char_boundary(i))
        .unwrap_or(0);
    &text[at..]
}

/// A newer install at `exe`: the file there now other than the one a spyc
/// started from.
fn newer_installed(exe: &Path) {
    let file = std::fs::File::open(exe).unwrap();
    file.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(3600))
        .unwrap();
}

/// #2325, #2326: a crashed spyc's session, the jar of its first tab
/// stopped, which a `-r` spyc (K) restores, by `t` or by its pick, keeping
/// the stopped jar for a later restore. The jar answers again, and K's look
/// offers nothing. Once K has saved its session, a spyc started while K runs
/// offers nothing either (#2326). K then hands its session on (`by`) to the
/// spyc in the session's jar (K'), which takes the kept jar back: the look
/// of K' offers nothing, in its log or on the screen `spyc attach` shows,
/// and neither does a spyc started after the handover (#2325). The program runs
/// on throughout, the one that ran, in the jar that held it.
fn a_kept_jar_stays_kept_across_spycs_and_a_handover(take_over: bool, by: By) {
    let _turn = Turn::take();
    stays_kept_across_spycs_and_a_handover(crashed_plain(), take_over, by);
}

/// [`a_kept_jar_stays_kept_across_spycs_and_a_handover`], for the first jar
/// of the crashed session given.
fn stays_kept_across_spycs_and_a_handover(
    (world, name, jars): (World, String, Vec<PathBuf>),
    take_over: bool,
    by: By,
) {
    let program = answered_pid(&jars[0], "program_pid");
    let jar = answered_pid(&jars[0], "pid");
    if take_over {
        made_elsewhere(&world, &name);
    }
    let exe = match by {
        By::CtrlD => PathBuf::from(env!("CARGO_BIN_EXE_spyc")),
        By::Upgrade => installed(&world),
    };
    let go = look_fifo(&world);
    let stopped = Stopped::jars(&jars[..1]);
    let mut k = spyc_r_looking_late(&world, "hd", &exe);
    let number = listed(&k, &name);
    let asked = k.text().len();
    let after = |k: &Spyc| squeezed(k.text().get(asked..).unwrap_or_default());
    let keys = if take_over {
        vec![number, b't']
    } else {
        vec![number]
    };
    k.type_keys(&keys);
    eventually(
        "K says it kept the jar that didn't answer for a later restore",
        || after(&k).contains("keptsavedforalaterrestore"),
        || k.tail(),
    );
    let gate = hold(&go, "K's look stands before its reads");
    drop(stopped);
    eventually(
        "the kept jar answers again",
        || described(&jars[0], "pid").is_some(),
        String::new,
    );
    drop(gate);
    looks_landed(&world, 1, &k);
    let mut offered = vec![("K", offering(&world))];
    eventually(
        "K has saved its session",
        || world.saved().iter().any(|m| m.pid == Some(k.pid())),
        || k.tail(),
    );
    let c = another_spyc(&world, "hc", "gamma");
    looks_landed(&world, 2, &c);
    offered.push(("a spyc started while K ran", offering(&world)));
    drop(c);
    match by {
        By::CtrlD => k.type_keys(b"\x04\x04"),
        By::Upgrade => {
            newer_installed(&exe);
            k.type_keys(b":upgrade\r");
        }
    }
    let status = k.exit();
    assert!(status.success(), "K's {by:?} failed: {}", k.tail());
    drop(hold(
        &go,
        "K', the spyc in the session's jar, stands before its look's reads",
    ));
    eventually(
        "the session's jar runs its spyc",
        || world.sessions().len() == 1 && pid_of(&world.sessions()[0], "program_pid").is_some(),
        String::new,
    );
    let socket = world.sessions().remove(0);
    let taker = answered_pid(&socket, "program_pid");
    let terminal = Terminal::attach(&world, &socket);
    looks_landed_while(&world, 3, || terminal.text());
    offered.push(("K', in the session's jar", offering(&world)));
    let c = another_spyc(&world, "hc2", "delta");
    looks_landed(&world, 4, &c);
    offered.push(("a spyc started after the handover", offering(&world)));
    drop(c);
    let on_screen = squeezed(&terminal.text()).contains("nospycowns");
    let none: Vec<(&str, usize)> = offered.iter().map(|(who, _)| (*who, 0)).collect();
    assert_eq!(
        (offered, on_screen),
        (none, false),
        "how many looks had offered a jar once each had looked, and whether K' offered jars \
         no spyc owns on the screen `spyc attach` shows, after K's {by:?}: a look that offers \
         the jar K said it kept for a later restore lets d then Y end its program; {}",
        last_of(&terminal.text())
    );
    eventually(
        "K' takes the kept jar back",
        || answered_owner(&jars[0]) == Some(taker),
        || terminal.text(),
    );
    assert_eq!(
        (
            answered_pid(&jars[0], "pid"),
            answered_pid(&jars[0], "program_pid")
        ),
        (jar, program),
        "the kept jar's program didn't run on as it ran"
    );
    drop(terminal);
}

/// [`a_kept_jar_stays_kept_across_spycs_and_a_handover`]: `spyc -r`'s
/// pick, then `^d`.
#[test]
fn a_picks_kept_jar_stays_kept_across_spycs_and_a_ctrl_d() {
    a_kept_jar_stays_kept_across_spycs_and_a_handover(false, By::CtrlD);
}

/// [`a_kept_jar_stays_kept_across_spycs_and_a_handover`]: `t`, then `^d`.
#[test]
fn a_take_overs_kept_jar_stays_kept_across_spycs_and_a_ctrl_d() {
    a_kept_jar_stays_kept_across_spycs_and_a_handover(true, By::CtrlD);
}

/// [`a_kept_jar_stays_kept_across_spycs_and_a_handover`]: `spyc -r`'s
/// pick, then `:upgrade`.
#[test]
fn a_picks_kept_jar_stays_kept_across_spycs_and_an_upgrade() {
    a_kept_jar_stays_kept_across_spycs_and_a_handover(false, By::Upgrade);
}

/// [`a_kept_jar_stays_kept_across_spycs_and_a_handover`]: `t`, then
/// `:upgrade`.
#[test]
fn a_take_overs_kept_jar_stays_kept_across_spycs_and_an_upgrade() {
    a_kept_jar_stays_kept_across_spycs_and_a_handover(true, By::Upgrade);
}

/// #2339: [`a_kept_jar_stays_kept_across_spycs_and_a_handover`] for a
/// background task's jar: the spyc that kept it has no tab to save it by.
#[test]
fn a_kept_task_jar_is_carried_across_a_handover() {
    let _turn = Turn::take();
    stays_kept_across_spycs_and_a_handover(crashed_with_a_task(), false, By::CtrlD);
}

/// The point a spyc's first autosave stands at before it writes, on its worker:
/// a start that lands is saved at once (#2539), so held on the loop it could
/// stop spyc before it drew what its restore says.
const AUTOSAVE: &str = "autosave.writing";

/// A pause point's FIFO in [`pauses`], held open to read and write by the
/// test: a spyc that reaches the point opens it at once and waits there for
/// the byte [`Held::go`] writes, whenever it comes there, and one that
/// never does waits for nothing.
struct Held(std::fs::File);

impl Held {
    fn at(world: &World, point: &str) -> Self {
        let dir = pauses(world);
        std::fs::create_dir_all(&dir).unwrap();
        let fifo = dir.join(point);
        let made = std::process::Command::new(crate::fork_lock::tool("mkfifo"))
            .arg(&fifo)
            .fork_status()
            .unwrap();
        assert!(made.success(), "mkfifo {}", fifo.display());
        let end = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&fifo)
            .unwrap_or_else(|e| panic!("open {}: {e}", fifo.display()));
        Self(end)
    }

    /// Let the spyc at the point, or the one that comes to it, go on.
    fn go(&mut self) {
        use std::io::Write as _;
        self.0.write_all(b"!").expect("the pause point's byte");
    }
}

/// A `-r` spyc in home `home`, logging its look (`SPYC_DEBUG`), whose
/// debounced autosave stands before it writes until the test lets it go
/// ([`Held`] at [`AUTOSAVE`]).
fn spyc_r_saving_late(world: &World, home: &str) -> Spyc {
    let home = world.home(home, 0);
    let pauses = pauses(world);
    Spyc::start_with(
        world,
        Path::new(env!("CARGO_BIN_EXE_spyc")),
        (&home, &world.root),
        &["-r"],
        &[
            ("SPYC_DEBUG", "1"),
            ("SPYC_PAUSE", AUTOSAVE),
            ("SPYC_PAUSE_DIR", pauses.to_str().unwrap()),
        ],
    )
}

/// #2340: a crashed spyc's session, the jar of its first tab stopped, which
/// a `-r` spyc (K) restores by its pick, keeping the stopped jar for a later
/// restore. K's debounced autosave stands held before it writes, so only a
/// save the restore itself makes is on disk: once K says it kept the jar,
/// K's saved session lists it, its tab unopened. Then the jar answers again
/// and a spyc started at that point finds it listed by K's session, asks K,
/// and offers nothing; the program runs on.
#[test]
fn a_picks_kept_jar_is_saved_by_the_time_the_restore_says_so() {
    let _turn = Turn::take();
    let (world, name, jars) = crashed_plain();
    let program = answered_pid(&jars[0], "program_pid");
    let mut autosave = Held::at(&world, AUTOSAVE);
    let stopped = Stopped::jars(&jars[..1]);
    let k = spyc_r_saving_late(&world, "hd");
    let number = listed(&k, &name);
    let asked = k.text().len();
    let after = |k: &Spyc| squeezed(k.text().get(asked..).unwrap_or_default());
    k.type_keys(&[number]);
    eventually(
        "K says it kept the jar that didn't answer for a later restore",
        || after(&k).contains("keptsavedforalaterrestore"),
        || k.tail(),
    );
    let unopened = jars_kept_unopened_by(&world, k.pid());
    assert!(
        unopened.contains(&jars[0]),
        "K's restore said it kept {} for a later restore before any save of K's listed it: \
         until one does, a look in another spyc finds the jar in no running spyc's session \
         and offers it, and d then Y there ends its program; K's saves keep unopened \
         {unopened:?}; {}",
        jars[0].display(),
        k.tail()
    );
    autosave.go();
    drop(stopped);
    eventually(
        "the kept jar answers again",
        || described(&jars[0], "pid").is_some(),
        String::new,
    );
    assert!(
        ownerless(&jars[0]),
        "premise: the kept jar has no owner; {}",
        k.tail()
    );
    looks_landed(&world, 1, &k);
    let c = another_spyc(&world, "hc", "gamma");
    let said = looks_landed(&world, 2, &c);
    assert!(
        said.iter().all(|l| *l == format!("{LOOKED}0")),
        "a spyc started once K said it kept the jar offered it, which d then Y there would \
         end: {said:?}; {}",
        c.tail()
    );
    assert!(
        !squeezed(&c.text()).contains("nospycowns"),
        "the spyc started then offered jars no spyc owns: {}",
        c.tail()
    );
    assert!(alive(program), "the kept jar's program was ended");
    drop(c);
}

/// The line a spyc's debug log gives a key a pop-up about jars no spyc owns
/// dropped, read before the frame that drew it was written.
const DROPPED: &str = "orphan jars: key dropped: read before the pop-up was drawn";

/// Type `key` at `at`'s pop-up about jars no spyc owns until `done` holds,
/// typing it again once for each key the pop-up logs it dropped
/// ([`DROPPED`]), so one key is in flight at a time.
pub fn answer(world: &World, at: &Spyc, key: &[u8], what: &str, done: impl Fn() -> bool) {
    assert!(
        include_str!("../../src/app/orphan_jars.rs")
            .contains(&format!("spyc_debug!(\"{DROPPED}\")")),
        "src/app/orphan_jars.rs no longer logs {DROPPED:?}, which this test counts"
    );
    let dropped = || -> usize {
        let logs = std::fs::read_dir(world.state().join("spyc"));
        (logs.into_iter().flatten().flatten())
            .filter(|e| e.file_name().to_string_lossy().starts_with("spyc-debug-"))
            .map(|e| std::fs::read_to_string(e.path()).unwrap_or_default())
            .map(|log| log.matches(DROPPED).count())
            .sum()
    };
    let (before, typed) = (dropped(), std::cell::Cell::new(1));
    at.type_keys(key);
    eventually(
        what,
        || {
            if done() {
                return true;
            }
            if dropped() - before >= typed.get() {
                typed.set(typed.get() + 1);
                at.type_keys(key);
            }
            false
        },
        || at.tail(),
    );
}

/// #2380: a `-r` spyc's picker (D) asks a crashed session's jars as it
/// opens; the first tab's jar, stopped, doesn't answer, and its row says
/// `no answer`. The jar then answers while the picker is open, and a spyc
/// started meanwhile (C) offers it as a jar no spyc owns. C's user types
/// `d`; the jar stops again, D's user picks the row, and D's restore keeps
/// the jar saved for a later restore and saves. C's user types `Y`:
/// the discard reads the saved sessions again and asks the spyc whose
/// session lists the jar, which holds it, so it ends nothing and says why.
#[test]
fn a_discard_ends_no_jar_a_pick_kept_while_its_question_stood() {
    let _turn = Turn::take();
    let (world, name, jars) = crashed_plain();
    let program = answered_pid(&jars[0], "program_pid");
    let stopped = Stopped::jars(&jars[..1]);
    let (d, status, number) = spyc_r_row_in(&world, &name, "hd");
    assert!(
        squeezed(&status).starts_with("noanswer"),
        "premise: the picker's row of the session whose jar is stopped says no answer: \
         {status:?}"
    );
    drop(stopped);
    eventually(
        "the stopped jar answers again, with no owner",
        || described(&jars[0], "pid").is_some() && ownerless(&jars[0]),
        String::new,
    );
    let c = another_spyc(&world, "hc", "gamma");
    eventually(
        "C offers the jar that answered as one no spyc owns",
        || squeezed(&c.text()).contains("nospycowns"),
        || c.tail(),
    );
    let offered = c.text().len();
    answer(
        &world,
        &c,
        b"d",
        "C asks whether to end the programs",
        || squeezed(c.text().get(offered..).unwrap_or_default()).contains("endtheirprograms?"),
    );
    let stopped = Stopped::jars(&jars[..1]);
    let asked = d.text().len();
    spyc_r_picks(&world, &d, number);
    // The restore saves before it says what it kept (#2340), so the flash
    // may come a frame after the save.
    eventually(
        "premise: the pick keeps the jar that didn't answer for a later restore",
        || {
            squeezed(d.text().get(asked..).unwrap_or_default())
                .contains("keptsavedforalaterrestore")
        },
        || d.tail(),
    );
    drop(stopped);
    eventually(
        "the kept jar answers again",
        || described(&jars[0], "pid").is_some(),
        String::new,
    );
    let shown = c.text().len();
    let refused = || squeezed(c.text().get(shown..).unwrap_or_default()).contains("notended");
    answer(
        &world,
        &c,
        b"Y",
        "C ends the program or says why not",
        || !alive(program) || refused(),
    );
    assert!(
        alive(program),
        "d then Y in C ended the program of the jar D's pick said it kept saved for a \
         later restore; C: {}",
        c.tail()
    );
    eventually("C says why it ended nothing", refused, || c.tail());
    let said = squeezed(c.text().get(shown..).unwrap_or_default());
    assert!(
        said.contains(&format!("heldbyspyc{}", d.pid())),
        "C's refusal names the spyc that holds the jar: {said}"
    );
}

/// What a `-r` pick says of the programs of a picked session's jars that
/// have gone since the picker asked them: neither ended by this spyc nor
/// kept, and no word of when they ended.
const ENDED: &str = "ended,notbythisspyc";

/// #2380: a `-r` spyc's picker (D) asks a crashed session's jars as it opens;
/// the first tab's jar, stopped, doesn't answer, and its row says
/// `no answer`. The jar then answers while the picker is open, and a spyc
/// started meanwhile (C) offers both tabs' jars as no spyc's. Before any
/// pick, C's user types `d` then `Y`, and C ends both programs: no spyc holds
/// them, as a listing is not a claim. D's user then picks the row. The pick
/// names both programs as ended, as the offer named them: the one whose jar
/// didn't answer the picker and the one whose jar did. It never says it kept
/// either jar, both gone, for a later restore.
#[test]
fn a_pick_says_each_program_ended_since_its_picker_asked() {
    let _turn = Turn::take();
    let (world, name, jars) = crashed_plain();
    let programs: Vec<i32> = jars
        .iter()
        .map(|j| answered_pid(j, "program_pid"))
        .collect();
    let stopped = Stopped::jars(&jars[..1]);
    let (d, status, number) = spyc_r_row_in(&world, &name, "hd");
    assert!(
        squeezed(&status).starts_with("noanswer"),
        "premise: the picker's row of the session whose jar is stopped says no answer: \
         {status:?}"
    );
    drop(stopped);
    eventually(
        "the stopped jar answers again, with no owner",
        || described(&jars[0], "pid").is_some() && ownerless(&jars[0]),
        String::new,
    );
    let c = another_spyc(&world, "hc", "gamma");
    ends_every_program(&world, &c, &jars, &programs);
    let said = pick(&world, &d, number, &jars);
    assert!(
        !said.contains("keptsavedforalaterrestore"),
        "D's pick says it kept a jar C ended since the picker asked, for a later \
         restore: {}",
        d.tail()
    );
    assert!(
        said.contains(&format!("sh(inalpha),sh(inalpha){ENDED}")),
        "D's pick doesn't name both programs C ended since the picker asked, as the \
         offer named them: {}",
        d.tail()
    );
}

/// #2380: every jar of a crashed session answers the picker of a `-r` spyc
/// (D), with no owner. A spyc started while the picker is open (C) offers
/// them, and its `d` then `Y` end both programs. D's pick then names both as
/// ended, and keeps neither jar: it never says `session restored` alone of
/// programs another spyc ended.
#[test]
fn a_pick_says_the_programs_ended_whose_jars_answered_its_picker() {
    let _turn = Turn::take();
    let (world, name, jars) = crashed_plain();
    let programs: Vec<i32> = jars
        .iter()
        .map(|j| answered_pid(j, "program_pid"))
        .collect();
    let (d, status, number) = spyc_r_row_in(&world, &name, "hd");
    assert!(
        !squeezed(&status).starts_with("noanswer"),
        "premise: every jar answers the picker: {status:?}"
    );
    let c = another_spyc(&world, "hc", "gamma");
    ends_every_program(&world, &c, &jars, &programs);
    let said = pick(&world, &d, number, &jars);
    assert!(
        said.contains(&format!("sh(inalpha),sh(inalpha){ENDED}")),
        "D's pick doesn't name the programs C ended after their jars answered the \
         picker: {}",
        d.tail()
    );
    assert!(
        jars_kept_unopened_by(&world, d.pid()).is_empty(),
        "D keeps a jar C ended: {:?}",
        world.saved()
    );
}

/// #2380: a jar of a crashed session already gone when a `-r` spyc's picker
/// (D) asks, its lock free, was ended before anyone asked: a pick leaves its
/// tab ended and says nothing of it, as of a crash's jar.
#[test]
fn a_pick_says_nothing_of_a_jar_gone_before_its_picker_asked() {
    let _turn = Turn::take();
    let (world, name, jars) = crashed_plain();
    let jar = answered_pid(&jars[0], "pid");
    let program = answered_pid(&jars[0], "program_pid");
    signal(jar, rustix::process::Signal::KILL);
    signal(program, rustix::process::Signal::KILL);
    eventually(
        "premise: the killed jar's lock is free",
        || !alive(jar) && spyc_jar::lock::state(&jars[0]) != spyc_jar::lock::LockState::Held,
        String::new,
    );
    let (d, _, number) = spyc_r_row_in(&world, &name, "hd");
    let said = pick(&world, &d, number, &jars[..1]);
    assert!(said.contains("sessionrestored"), "D's pick: {}", d.tail());
    assert!(
        !said.contains("notbythisspyc") && !said.contains("endedelsewhere"),
        "D's pick says a program ended that had gone before its picker asked: {}",
        d.tail()
    );
}

/// #2380: a crashed session's program ends, and its jar, keeping the exit,
/// still answers as a `-r` spyc's picker (D) asks. The jar has gone by the
/// pick, which names the program as ended and says nothing of when: it had
/// ended before its jar was asked.
#[test]
fn a_pick_claims_no_time_for_a_program_ended_before_its_picker_asked() {
    let _turn = Turn::take();
    let (world, name, jars) = crashed_plain();
    let jar = answered_pid(&jars[0], "pid");
    let program = answered_pid(&jars[0], "program_pid");
    signal(program, rustix::process::Signal::KILL);
    eventually(
        "premise: the jar keeps the exit of its program, which has ended",
        || !alive(program) && described(&jars[0], "exit").is_some(),
        String::new,
    );
    let (d, _, number) = spyc_r_row_in(&world, &name, "hd");
    assert!(
        described(&jars[0], "exit").is_some(),
        "premise: the jar still answered once D's picker had judged the row"
    );
    signal(jar, rustix::process::Signal::KILL);
    eventually(
        "premise: the killed jar's lock is free",
        || !alive(jar) && spyc_jar::lock::state(&jars[0]) != spyc_jar::lock::LockState::Held,
        String::new,
    );
    let said = pick(&world, &d, number, &jars[..1]);
    assert!(
        said.contains(&format!("sessionrestored;sh(inalpha){ENDED}")),
        "D's pick doesn't say the program ended, and no more: {said}"
    );
}

/// #2380: of two jars that didn't answer a `-r` spyc's picker (D), one has
/// gone by the pick and one is still silent. The pick is a copy, kept for a
/// later restore, under a name of its own. On a 120-column screen the program
/// that ended is named right after what the pick kept, before the copy's
/// name, which would push it off the line.
#[test]
fn a_pick_names_an_ended_program_before_the_copys_name() {
    let _turn = Turn::take();
    let (world, name, jars) = crashed_plain();
    let jar = answered_pid(&jars[0], "pid");
    let programs: Vec<i32> = jars
        .iter()
        .map(|j| answered_pid(j, "program_pid"))
        .collect();
    let stopped = Stopped::jars(&jars);
    let (d, status, number) = spyc_r_row_in(&world, &name, "hd");
    assert!(
        squeezed(&status).starts_with("noanswer"),
        "premise: the picker's row says no answer: {status:?}"
    );
    signal(jar, rustix::process::Signal::KILL);
    signal(programs[0], rustix::process::Signal::KILL);
    eventually(
        "premise: the killed jar's lock is free",
        || !alive(jar) && spyc_jar::lock::state(&jars[0]) != spyc_jar::lock::LockState::Held,
        String::new,
    );
    let asked = d.text().len();
    spyc_r_picks(&world, &d, number);
    // To the end of a frame: its line is drawn whole by then.
    let said = || {
        let text = d.text();
        let since = text.get(asked..).unwrap_or_default();
        squeezed(&since[..since.rfind(FRAME_END).unwrap_or(0)])
    };
    eventually(
        "D's pick says what it kept",
        || said().contains("keptsavedforalaterrestore"),
        || d.tail(),
    );
    leaves_ended(&world, &d, 1);
    assert_eq!(world.starts().len(), TABS, "{}", d.tail());
    assert!(
        said().contains("laterrestore;sh(in"),
        "D's pick doesn't name the program that ended right after what it kept, on a \
         120-column screen: {}",
        d.tail()
    );
    assert!(
        jars_kept_unopened_by(&world, d.pid()) == [jars[1].clone()],
        "D keeps only the silent jar: {:?}",
        world.saved()
    );
    assert!(alive(programs[1]), "the silent jar's program was ended");
    drop(stopped);
}

/// #2523: a jar that ends takes its socket away, then lets its lock go.
/// [`ends_every_program`] returns once both have gone, however long the jar
/// stands between them: a pick made before then finds a jar that may run.
#[test]
fn a_program_ended_has_let_its_jars_lock_go() {
    let _turn = Turn::take();
    let (world, _, jars) = crashed_plain_in(World::pausing_at("socket-gone"), |_, _| ());
    let programs: Vec<i32> = jars
        .iter()
        .map(|j| answered_pid(j, "program_pid"))
        .collect();
    let between = world.pause_fifo();
    let c = another_spyc(&world, "hc", "gamma");
    ends_every_program_while(&world, &c, &jars, &programs, |point| {
        if point == "socket-gone" {
            drop(opened_to_write(&between));
        }
    });
    assert!(
        jars.iter().all(|j| !lock_held(j)),
        "a jar C ended still holds its lock: {jars:?}"
    );
}

/// #2523: a jar that ends lets its lock go, then its process ends.
/// [`ends_every_program`] returns once that has gone too, however long the
/// jar stands before it, so a pick made then leaves every tab ended. One made
/// sooner doesn't: it leaves the tab `detached`, a fault of spyc's own
/// (#2553), which this wait keeps out of the tests of what a pick says.
#[test]
fn a_program_ended_has_seen_its_jars_process_go() {
    let _turn = Turn::take();
    let (world, name, jars) = crashed_plain_in(World::pausing_at("files-gone"), |_, _| ());
    let pids = |key: &str| -> Vec<i32> { jars.iter().map(|j| answered_pid(j, key)).collect() };
    let (programs, processes) = (pids("program_pid"), pids("pid"));
    let (d, _, number) = spyc_r_row_in(&world, &name, "hd");
    let between = world.pause_fifo();
    let c = another_spyc(&world, "hc", "gamma");
    ends_every_program_while(&world, &c, &jars, &programs, |point| {
        if point == "files-gone" {
            drop(opened_to_write(&between));
        }
    });
    let _ = pick(&world, &d, number, &jars);
    assert!(
        processes.iter().all(|p| !alive(*p)),
        "a jar C ended still ran as D picked: {processes:?}"
    );
}

/// A test's jar that stands at its pause as the test ends, as one does when
/// the test fails there, goes on and ends: at `files-gone` its socket has
/// gone, so nothing else finds it to end it.
#[test]
fn a_world_that_ends_lets_its_paused_jars_go() {
    let _turn = Turn::take();
    let world = World::pausing_at("files-gone");
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let (a, n) = plain(&world, spyc, ("ha", "alpha"), Runs::Tabs, None);
    let before = running(&world, &[(a.pid(), n)]);
    let (socket, program) = before.jars.first_key_value().expect("a tab's jar");
    let jar = answered_pid(socket, "pid");
    let _between = world.pause_fifo();
    signal(*program, rustix::process::Signal::KILL);
    eventually(
        "premise: the ended program's jar has let its files go",
        || !socket.exists() && !lock_held(socket),
        || a.tail(),
    );
    assert!(alive(jar), "premise: the jar stands at its pause");
    drop(a);
    drop(world);
    eventually(
        "the paused jar ends with the test's world",
        || !alive(jar),
        String::new,
    );
}

/// Whether the jar at `socket` holds its lock: it may run.
fn lock_held(socket: &Path) -> bool {
    spyc_jar::lock::state(socket) == spyc_jar::lock::LockState::Held
}

/// In `c`, `d` then `Y` until every one of `programs`, of `jars`, has
/// ended and the jars have gone, their locks free and their processes ended.
fn ends_every_program(world: &World, c: &Spyc, jars: &[PathBuf], programs: &[i32]) {
    ends_every_program_while(world, c, jars, programs, |_| ());
}

/// [`ends_every_program`], `waiting` run at each look at what the ended jars
/// have still to do, given the jars' pause point just before it.
fn ends_every_program_while(
    world: &World,
    c: &Spyc,
    jars: &[PathBuf],
    programs: &[i32],
    mut waiting: impl FnMut(&str),
) {
    let processes: Vec<i32> = jars.iter().map(|j| answered_pid(j, "pid")).collect();
    eventually(
        "C offers the jars as no spyc's",
        || squeezed(&c.text()).contains("nospycowns"),
        || c.tail(),
    );
    let offered = c.text().len();
    answer(world, c, b"d", "C asks whether to end the programs", || {
        squeezed(c.text().get(offered..).unwrap_or_default()).contains("endtheirprograms?")
    });
    answer(world, c, b"Y", "C ends the programs", || {
        programs.iter().all(|p| !alive(*p))
    });
    eventually(
        "premise: the ended jars' sockets have gone",
        || jars.iter().all(|j| !j.exists()),
        || c.tail(),
    );
    // A jar lets its lock go after its socket (#2523).
    eventually(
        "premise: the ended jars have let their locks go",
        || {
            waiting("socket-gone");
            jars.iter().all(|j| !lock_held(j))
        },
        || c.tail(),
    );
    // Its process ends last. A pick made before then leaves the tab
    // `detached` for good (#2553).
    eventually(
        "premise: the ended jars' processes have gone",
        || {
            waiting("files-gone");
            processes.iter().all(|p| !alive(*p))
        },
        || c.tail(),
    );
}

/// Wait until the session `d` saved has `n` tabs left ended.
fn leaves_ended(world: &World, d: &Spyc, n: usize) {
    let ended = || {
        let tabs = tabs_saved_by(world, d);
        (tabs.iter().filter(|t| t["program_state"] == "ended")).count()
    };
    eventually(
        &format!("D's pick leaves {n} tabs ended"),
        || ended() == n,
        || format!("{:?}; {}", tabs_saved_by(world, d), d.tail()),
    );
}

/// `d` picks the row `number`; what it then says, squeezed, once its flash is
/// drawn, to the end of a frame, and the tab of each of `jars`, all gone, is
/// left ended: the pick starts none.
fn pick(world: &World, d: &Spyc, number: u8, jars: &[PathBuf]) -> String {
    let before = world.starts().len();
    let asked = d.text().len();
    spyc_r_picks(world, d, number);
    let said = || {
        let text = d.text();
        let since = text.get(asked..).unwrap_or_default();
        squeezed(&since[..since.rfind(FRAME_END).unwrap_or(0)])
    };
    eventually(
        "D's pick says that it restored the session",
        || said().contains("sessionrestored"),
        || d.tail(),
    );
    leaves_ended(world, d, jars.len());
    assert_eq!(world.starts().len(), before, "D's pick started a tab again");
    // Read once the tabs have come back, for a caller that asks what isn't said.
    said()
}

/// #2380 with #2225: a plain spyc (A) runs its session, with `two` projects
/// (alpha, beta) or one, and a `-r` spyc's picker (D) marks its row
/// `running`. A then crashes, and its jars read the close and have no owner.
/// A spyc started then (C) offers them, and its `d` then `Y` end every
/// program, or with `!all` every one but the last tab's, whose jar is stopped
/// while C looks. D's pick asks the jars again, A having gone, and restores
/// the session whole: it takes back the jar C didn't end, leaves each ended
/// tab ended, and names each program C ended as ended, not by this spyc.
fn a_pick_of_a_running_row_names_what_ended_since(two: bool, all: bool) {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let (a, n) = plain(&world, spyc, ("ha", "alpha"), Runs::Tabs, None);
    let want = if two { 2 * TABS } else { TABS };
    if two {
        let beta = world.project("beta");
        a.type_keys(b" n\x15");
        a.type_keys(format!("{}\r", beta.display()).as_bytes());
        a.wait_drawn("beta-files.txt");
    }
    let _before = running(&world, &[(a.pid(), n + want - TABS)]);
    let mut saved = None;
    eventually(
        "premise: A's session names every jar",
        || {
            saved = (world.saved().into_iter())
                .find(|m| m.pid == Some(a.pid()) && m.jars.len() == want);
            saved.is_some()
        },
        || a.tail(),
    );
    let saved = saved.expect("found above");
    let jars = saved.jars.clone();
    let (d, status, number) = spyc_r_row_in(&world, &saved.name, "hd");
    assert!(
        squeezed(&status).starts_with("running"),
        "premise: the picker's row of A's session says running: {status:?}"
    );
    let mut a = a;
    signal(a.pid(), rustix::process::Signal::KILL);
    let _ = a.exit();
    eventually(
        "premise: every jar of the crashed session has no owner",
        || jars.iter().all(|j| ownerless(j)),
        String::new,
    );
    let kept: Vec<PathBuf> = if all {
        Vec::new()
    } else {
        jars[jars.len() - 1..].to_vec()
    };
    let ended: Vec<PathBuf> = (jars.iter())
        .filter(|j| !kept.contains(j))
        .cloned()
        .collect();
    let programs: Vec<i32> = ended
        .iter()
        .map(|j| answered_pid(j, "program_pid"))
        .collect();
    let kept_programs: Vec<i32> = kept
        .iter()
        .map(|j| answered_pid(j, "program_pid"))
        .collect();
    let stopped = Stopped::jars(&kept);
    let c = another_spyc(&world, "hc", "gamma");
    ends_every_program(&world, &c, &ended, &programs);
    drop(c);
    drop(stopped);
    let before = world.starts().len();
    let _ = pick(&world, &d, number, &ended);
    wait_owned(&world, &kept, d.pid());
    for (j, p) in kept.iter().zip(&kept_programs) {
        program_held(j, *p).unwrap_or_else(|why| panic!("D lost a jar C didn't end: {why}"));
    }
    let mut line = None;
    eventually(
        "D notes what its pick restored",
        || {
            line = (noted_by(&world, d.pid()).into_iter())
                .find(|l| l.contains("restored") && !l.contains("being restored"));
            line.is_some()
        },
        || d.tail(),
    );
    let said = squeezed(&line.expect("found above"));
    let names = match (two, ended.len()) {
        (false, 1) => format!("sh(inalpha){ENDED}"),
        (false, _) => format!("sh(inalpha),sh(inalpha){ENDED}"),
        (true, count) => format!("and{}more{ENDED}", count - 2),
    };
    assert!(
        said.contains(&names),
        "D's pick doesn't name the programs C ended after its picker asked their jars \
         ({names}): {said}"
    );
    assert!(!said.contains("acopy"), "D's pick is a copy: {said}");
    assert_eq!(
        world.starts().len(),
        before,
        "D starts no ended tab again: {:?}",
        world.starts()
    );
}

#[test]
fn a_pick_of_a_running_row_names_what_ended_since_one_project_all() {
    a_pick_of_a_running_row_names_what_ended_since(false, true);
}

#[test]
fn a_pick_of_a_running_row_names_what_ended_since_one_project_some() {
    a_pick_of_a_running_row_names_what_ended_since(false, false);
}

#[test]
fn a_pick_of_a_running_row_names_what_ended_since_two_projects_some() {
    a_pick_of_a_running_row_names_what_ended_since(true, false);
}

/// #2380: a program of a running spyc's session (A) ends, and A keeps its
/// tab, so its saved session goes on naming the jar, which has gone. A `-r`
/// spyc's picker (D) opens after that and marks the row `running`; then A is
/// killed. With `another_since`, a spyc started then (C) ends the other
/// program. D's pick restores the session whole, each ended tab left ended,
/// and names only what C ended: the program that ended before the picker
/// opened is said as nothing.
fn a_pick_of_a_running_row_whose_program_ended_before(another_since: bool) {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let (mut a, n) = plain(&world, spyc, ("ha", "alpha"), Runs::Tabs, None);
    let _before = running(&world, &[(a.pid(), n)]);
    let pid = a.pid();
    let saved_by_a =
        || (world.saved().into_iter()).find(|m| m.pid == Some(pid) && m.jars.len() == TABS);
    let saved = saved_by_a().expect("premise: A's session names its jars");
    let jars = saved.jars;
    let programs: Vec<i32> = jars
        .iter()
        .map(|j| answered_pid(j, "program_pid"))
        .collect();
    let jar = answered_pid(&jars[0], "pid");
    signal(programs[0], rustix::process::Signal::KILL);
    eventually(
        "premise: the ended program's jar has gone",
        || !alive(jar) && !jars[0].exists() && !lock_held(&jars[0]),
        || a.tail(),
    );
    let (d, status, number) = spyc_r_row_in(&world, &saved.name, "hd");
    assert!(
        squeezed(&status).starts_with("running"),
        "premise: the picker's row of A's session says running: {status:?}"
    );
    signal(pid, rustix::process::Signal::KILL);
    let _ = a.exit();
    assert_eq!(
        saved_by_a().map(|m| m.jars).as_ref(),
        Some(&jars),
        "premise: A's session still names the jar of the program that ended"
    );
    eventually(
        "premise: the crashed session's other jar has no owner",
        || ownerless(&jars[1]),
        String::new,
    );
    let gone = if another_since { &jars[..] } else { &jars[..1] };
    if another_since {
        let c = another_spyc(&world, "hc", "gamma");
        ends_every_program(&world, &c, &jars[1..], &programs[1..]);
    }
    let before = world.starts().len();
    let _ = pick(&world, &d, number, gone);
    if !another_since {
        wait_owned(&world, &jars[1..], d.pid());
        program_held(&jars[1], programs[1]).unwrap_or_else(|why| panic!("D lost a jar: {why}"));
    }
    let mut line = None;
    eventually(
        "D notes what its pick restored",
        || {
            line = (noted_by(&world, d.pid()).into_iter())
                .find(|l| l.contains("restored") && !l.contains("being restored"));
            line.is_some()
        },
        || d.tail(),
    );
    let said = squeezed(&line.expect("found above"));
    if another_since {
        assert!(
            said.contains(&format!("sessionrestored;sh(inalpha){ENDED}")),
            "D's pick doesn't name the one program C ended since its picker opened: {said}"
        );
    } else {
        assert!(
            said.contains("sessionrestored") && !said.contains("ended"),
            "D's pick says a program ended that had gone before its picker opened: {said}"
        );
    }
    assert!(!said.contains("acopy"), "D's pick is a copy: {said}");
    assert_eq!(
        world.starts().len(),
        before,
        "D starts no ended tab again: {:?}",
        world.starts()
    );
}

#[test]
fn a_pick_of_a_running_row_says_nothing_of_a_program_ended_before_its_picker() {
    a_pick_of_a_running_row_whose_program_ended_before(false);
}

#[test]
fn a_pick_of_a_running_row_names_only_the_program_ended_since_its_picker() {
    a_pick_of_a_running_row_whose_program_ended_before(true);
}

/// #2380 with #1882: A saves its session again, with a tab the picker (D)
/// never read of, and is killed; a spyc started then (C) ends every program.
/// D's pick restores the record saved last, whole, and names the programs
/// whose jars its picker found there, not the new tab's, whose jar it never
/// looked at.
#[test]
fn a_pick_of_a_session_saved_since_names_what_ended_since_its_picker() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let (mut a, n) = plain(&world, spyc, ("ha", "alpha"), Runs::Tabs, None);
    let _before = running(&world, &[(a.pid(), n)]);
    let pid = a.pid();
    let saved_by_a = || (world.saved().into_iter()).find(|m| m.pid == Some(pid));
    let read = saved_by_a().expect("premise: A's session is saved");
    assert_eq!(read.jars.len(), TABS, "premise: it names its jars");
    let (d, status, number) = spyc_r_row_in(&world, &read.name, "hd");
    assert!(
        squeezed(&status).starts_with("running"),
        "premise: the picker's row of A's session says running: {status:?}"
    );
    a.type_keys(b"\x01c\x15");
    a.type_keys(b"cat\r");
    let mut jars = Vec::new();
    eventually(
        "premise: A saves its session again with its new tab and that tab's program",
        || {
            let saved = saved_by_a();
            let named = saved.as_ref().is_some_and(|m| m.unnamed.is_empty());
            jars = saved.map_or_default(|m| m.jars);
            named
                && jars.len() == TABS + 1
                && jars.iter().all(|j| pid_of(j, "program_pid").is_some())
        },
        || a.tail(),
    );
    let programs: Vec<i32> = jars
        .iter()
        .map(|j| answered_pid(j, "program_pid"))
        .collect();
    signal(pid, rustix::process::Signal::KILL);
    let _ = a.exit();
    eventually(
        "premise: every jar of the crashed session has no owner",
        || jars.iter().all(|j| ownerless(j)),
        String::new,
    );
    let c = another_spyc(&world, "hc", "gamma");
    ends_every_program(&world, &c, &jars, &programs);
    let _ = pick(&world, &d, number, &jars);
    let mut line = None;
    eventually(
        "D notes what its pick restored",
        || {
            line = (noted_by(&world, d.pid()).into_iter())
                .find(|l| l.contains("restored") && !l.contains("being restored"));
            line.is_some()
        },
        || d.tail(),
    );
    let said = squeezed(&line.expect("found above"));
    assert!(
        said.contains(&format!("sessionrestored;sh(inalpha),sh(inalpha){ENDED}")),
        "D's pick doesn't name the two programs whose jars its picker found there: {said}"
    );
}

/// #2339: a `spyc -r` (K) keeps a crashed session's silent jar, the first of
/// `jars`, for a later restore, and runs on, its saves naming it. The jar
/// answers again: a later `spyc -r` of that session (L) is that restore, and
/// takes the jar back, its program the one that ran. K has no part of it any
/// more: its quit ends nothing there and leaves L owning it.
fn a_later_restore_takes_the_jar_its_running_keeper_kept(
    (world, name, jars): (World, String, Vec<PathBuf>),
) {
    let program = answered_pid(&jars[0], "program_pid");
    let stopped = Stopped::jars(&jars[..1]);
    let (mut k, _, number) = spyc_r_row_in(&world, &name, "hd");
    let asked = k.text().len();
    k.type_keys(&[number]);
    eventually(
        "K says it kept the jar for a later restore",
        || {
            let said = squeezed(k.text().get(asked..).unwrap_or_default());
            said.contains("keptsavedforalaterrestore")
        },
        || k.tail(),
    );
    drop(stopped);
    eventually(
        "premise: the jar answers again, with no owner, and K's session names it",
        || {
            ownerless(&jars[0])
                && (world.saved().iter())
                    .any(|m| m.pid == Some(k.pid()) && m.jars.contains(&jars[0]))
        },
        || format!("{:?}; {}", world.saved(), k.tail()),
    );
    let (l, _, number) = spyc_r_row_in(&world, &name, "he");
    l.type_keys(&[number]);
    eventually(
        "the later restore takes the kept jar back",
        || answered_owner(&jars[0]) == Some(l.pid()),
        || format!("{:?}; {}", world.saved(), l.tail()),
    );
    super::panics::quit(&mut k);
    assert_eq!(
        (
            answered_owner(&jars[0]),
            answered_pid(&jars[0], "program_pid")
        ),
        (Some(l.pid()), program),
        "the jar's owner and program once K has quit"
    );
    assert!(alive(program), "K's quit ended the program L took back");
}

#[test]
fn a_later_restore_takes_back_a_task_its_running_keeper_kept() {
    let _turn = Turn::take();
    a_later_restore_takes_the_jar_its_running_keeper_kept(crashed_with_a_task());
}

#[test]
fn a_later_restore_takes_back_a_tab_its_running_keeper_kept() {
    let _turn = Turn::take();
    a_later_restore_takes_the_jar_its_running_keeper_kept(crashed_plain());
}
