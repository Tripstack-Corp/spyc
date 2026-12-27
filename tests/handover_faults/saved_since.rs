//! #1882: a session picked in `spyc -r` after its spyc saved it again and
//! ended. The picker keeps the record it read as it opened, the row
//! `running`; a quit saves the session once more, and so does the autosave
//! after a new tab. The pick restores what that spyc saved last, whole, as a
//! `spyc -r` started then would: its tabs' jars taken back, the new tab's
//! too, or its programs started again, its agents in their conversations. Of
//! two such picks at once, one takes the session and the other makes a copy.

use super::dead_owner::restore_noted;
use super::detach_window::{crash, hold, picker_status, spyc_r_row_in};
use super::two_restores::{read_fifo, session_file, spyc_r_held_at_read};
use super::*;

/// A program that marks each start as `name` with its arguments, and runs on.
pub fn marking(world: &World, name: &str) -> String {
    let path = world.root.join(name);
    let starts = world.starts_file();
    write_program(
        &path,
        format!(
            "#!/bin/sh\necho \"$$ {name}:$*\" >> {}\nexec cat\n",
            starts.display()
        ),
    )
    .unwrap();
    path.display().to_string()
}

/// Each start of a program, in order: its name, and whether it was asked to
/// resume a conversation.
pub fn started(world: &World) -> Vec<(String, bool)> {
    let mut all: Vec<(String, bool)> = (world.starts().into_iter())
        .map(|(_, what)| {
            let what = what.display().to_string();
            let (name, args) = what.split_once(':').expect("a name, then its arguments");
            (name.to_owned(), args.contains("resume"))
        })
        .collect();
    all.sort();
    all
}

/// How many starts of `name` there were, resuming a conversation or not.
pub fn starts_of(world: &World, name: &str, resumed: bool) -> usize {
    let is = |s: &&(String, bool)| s.0 == name && s.1 == resumed;
    started(world).iter().filter(is).count()
}

/// A spyc running a program and a codex, in jars or not, its session saved,
/// and a `-r` spyc whose picker read that session, the row `running`.
struct Read {
    owner: Spyc,
    name: String,
    file: PathBuf,
    /// The record as the picker read it.
    record: Vec<u8>,
    picker: Spyc,
    number: u8,
}

/// A spyc running a program and a codex in project `alpha`, in jars or not,
/// its session saved: it, the session's name and its file.
pub fn running(world: &World, jars: bool) -> (Spyc, String, PathBuf) {
    let home = world.root.join("ho");
    std::fs::create_dir(&home).unwrap();
    let tabs = ["program", "codex"].map(|name| format!("{:?}", marking(world, name)));
    std::fs::write(
        home.join(".spycrc.toml"),
        format!("[pane]\njars = {jars}\ntabs = [{}]\n", tabs.join(", ")),
    )
    .unwrap();
    let dir = world.project("alpha");
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let owner = Spyc::start_with(world, spyc, (&home, &dir), &[], &[]);
    let saved = |m: &Saved| {
        m.pid == Some(owner.pid())
            && m.held == TABS
            && m.jars.len() == if jars { TABS } else { 0 }
            && m.unnamed.is_empty()
    };
    let whole = |m: &Saved| saved(m) && codex_home_saved(&session_file(world, &m.name));
    eventually(
        "premise: the session is saved whole, its programs running",
        || world.saved().iter().any(whole) && world.starts().len() == TABS,
        || format!("{:?}; {}", world.saved(), owner.tail()),
    );
    let name = world.saved().into_iter().find(saved).unwrap().name;
    let file = session_file(world, &name);
    (owner, name, file)
}

fn read_while_running(world: &World, jars: bool) -> Read {
    let (owner, name, file) = running(world, jars);
    // An autosave may come while the picker opens: another is opened then.
    let read = (0..20).find_map(|n| {
        let record = saved_a_minute_ago(&file);
        let (picker, status, number) = spyc_r_row_in(world, &name, &format!("hy{n}"));
        assert!(
            status.starts_with("running"),
            "premise: the picker marks {name} running: {status:?}"
        );
        (std::fs::read(&file).unwrap() == record).then_some((picker, number, record))
    });
    let (picker, number, record) = read.expect("premise: a picker opened between two autosaves");
    Read {
        owner,
        name,
        file,
        record,
        picker,
        number,
    }
}

/// Whether the session in `file` says which home each codex runs in, which a
/// spyc learns as that tab's start lands. A codex tab saved before then
/// isn't restored: `the saved Codex home was not captured`.
pub fn codex_home_saved(file: &Path) -> bool {
    let record: serde_json::Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
    let projects = record["projects"].as_array().unwrap();
    projects.iter().all(|p| {
        let tabs = p["tabs"].as_array().unwrap();
        let mut codex = tabs.iter().filter(|t| t["agent_kind"] == "codex");
        codex.next().is_some_and(|t| t["codex_home"].is_string())
    })
}

/// Make the session in `file` one saved a minute earlier, so that its spyc's
/// next save, which says when it was made in seconds, differs from it: what
/// the file then holds.
fn saved_a_minute_ago(file: &Path) -> Vec<u8> {
    let mut record: serde_json::Value =
        serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
    let saved = record["epoch_secs"]
        .as_u64()
        .expect("premise: when it was saved");
    record["epoch_secs"] = (saved - 60).into();
    let record = serde_json::to_vec_pretty(&record).unwrap();
    std::fs::write(file, &record).unwrap();
    record
}

/// Give each codex tab of the session in `file`, its spyc gone, a conversation
/// of its own, as a spyc saves once it has matched the rollout a real codex
/// writes: a restore resumes only one it knows (#2680).
pub fn conversations_known(file: &Path) {
    let mut record: serde_json::Value =
        serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
    let projects = record["projects"].as_array_mut().unwrap();
    let tabs = (projects.iter_mut()).flat_map(|p| p["tabs"].as_array_mut().unwrap());
    let mut named = 0;
    for tab in tabs.filter(|t| t["agent_kind"] == "codex") {
        assert!(tab["agent_session_id"].is_null(), "premise: none is known");
        tab["agent_session_id"] = format!("019e8b21-9e7c-7553-a118-{named:012}").into();
        named += 1;
    }
    assert!(named > 0, "premise: the session has a codex: {record:#}");
    std::fs::write(file, serde_json::to_vec_pretty(&record).unwrap()).unwrap();
}

/// Quit spyc `s`, its programs running, and wait for it to go: it saves its
/// session and tells their jars to end them.
fn asked_to_quit(s: &mut Spyc) {
    s.type_keys(b":q\r");
    eventually(
        "spyc asks whether to quit with its programs running",
        || squeezed(&s.text()).contains("quitanyway?[y/N]"),
        || s.tail(),
    );
    s.type_keys(b"y");
    let _ = s.exit();
}

/// Quit spyc `s`, its programs running: it saves its session and ends them.
/// Then wait until each program and jar in `world` has gone: a quit tells its
/// jars to end and doesn't wait for them, and what a restore in that moment
/// does is `a_restore_in_the_moment_of_a_quit_resumes_its_agent`'s.
pub fn quit(world: &World, s: &mut Spyc) {
    let jars: Vec<PathBuf> = (world.saved().into_iter()).flat_map(|m| m.jars).collect();
    asked_to_quit(s);
    eventually(
        "the programs the quit ended have gone, and their jars",
        || {
            world.starts().iter().all(|(pid, _)| !alive(*pid))
                && jars.iter().all(|j| matches!(ask(j, "pid"), Said::Gone))
        },
        || format!("{:?}; {:?}", world.starts(), world.jars()),
    );
}

/// #2480: a session restored in the moment of its quit, each jar told to end
/// its program and still there with its exit, no owner having read it: a quit
/// waits only so long for it. Each program starts again and the agent resumes
/// its conversation, as in a tab whose jar has gone, never a tab left at
/// `[exited signal 15]`. Each jar is held with the quit's exit taken for that
/// spyc and not written to it, so no clock makes the moment.
#[test]
fn a_restore_in_the_moment_of_a_quit_resumes_its_agent() {
    let _turn = Turn::take();
    let world = World::pausing_at("exit-taken");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (mut owner, name, file) = running(&world, true);
    let jars: Vec<PathBuf> = (world.saved().into_iter()).flat_map(|m| m.jars).collect();
    let _fifo = world.pause_fifo();
    asked_to_quit(&mut owner);
    conversations_known(&file);
    eventually(
        "premise: each jar is there with its program's exit, and no owner",
        || {
            jars.iter().all(|j| {
                described(j, "exit").as_deref() == Some("signal 15")
                    && described(j, "owner").is_some_and(|o| o.starts_with("none"))
            })
        },
        || format!("{:?}; {:?}", world.starts(), world.jars()),
    );
    let (r, _, number) = spyc_r_row_in(&world, &name, "hz");
    r.type_keys(&[number]);
    eventually(
        "each tab of the restore starts its program, or stands ended",
        || world.starts().len() == 2 * TABS || r.text().contains("exited signal 15"),
        || format!("started {:?}; {}", started(&world), r.tail()),
    );
    assert_eq!(
        (
            starts_of(&world, "program", false),
            starts_of(&world, "codex", true)
        ),
        (2, 1),
        "the restore left a tab at the exit its quit gave it: {:?}; {}",
        started(&world),
        r.tail()
    );
    no_check_fired(&world, "after the restore");
}

/// The tabs of the session spyc `s` saved, as its file has them: every tab it
/// opened, one whose program is still starting too, so a program it starts
/// late is counted as well.
pub fn tabs_saved_by(world: &World, s: &Spyc) -> Vec<serde_json::Value> {
    let mut tabs = None;
    eventually(
        &format!("spyc {} saves its session", s.pid()),
        || {
            let files = std::fs::read_dir(world.state().join("spyc/sessions")).unwrap();
            tabs = (files.flatten())
                .filter_map(|e| std::fs::read(e.path()).ok())
                .filter_map(|text| serde_json::from_slice::<serde_json::Value>(&text).ok())
                .find(|record| record["pid"].as_i64() == Some(i64::from(s.pid())))
                .map(|record| {
                    let projects = record["projects"].as_array().unwrap();
                    let tabs = projects.iter().flat_map(|p| p["tabs"].as_array().unwrap());
                    tabs.cloned().collect()
                });
            tabs.is_some()
        },
        || s.tail(),
    );
    tabs.expect("found above")
}

/// The pid of the spyc the session in `file` is saved as.
fn saved_as(file: &Path) -> Option<i32> {
    let text = std::fs::read(file).unwrap();
    let pid = serde_json::from_slice::<serde_json::Value>(&text).unwrap()["pid"].as_i64();
    pid.map(|p| i32::try_from(p).unwrap())
}

/// The picker read the session while its spyc ran; that spyc quits, which
/// saves it again, and the row is picked: the session comes back whole, in
/// its own file, its program started and its agent in its conversation.
fn a_pick_after_a_quit_restores_it_whole(jars: bool) {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let mut read = read_while_running(&world, jars);
    quit(&world, &mut read.owner);
    assert!(
        std::fs::read(&read.file).unwrap() != read.record,
        "premise: the quit saved the session again"
    );
    conversations_known(&read.file);
    assert_eq!(world.starts().len(), TABS, "premise: nothing started since");
    read.picker.type_keys(&[read.number]);
    let restored = restore_noted(&world, &read.picker);
    assert!(
        !restored.contains("a copy"),
        "the pick of {}, whose spyc quit after the picker read it, restored a copy: {restored}",
        read.name
    );
    eventually(
        "the session's program starts again, and its agent",
        || world.starts().len() == 2 * TABS,
        || format!("started {:?}; {}", started(&world), read.picker.tail()),
    );
    assert_eq!(
        tabs_saved_by(&world, &read.picker).len(),
        TABS,
        "the restore opened a tab the session doesn't have"
    );
    assert_eq!(starts_of(&world, "program", false), 2);
    assert_eq!(
        starts_of(&world, "codex", true),
        1,
        "the agent didn't resume its conversation: {:?}",
        started(&world)
    );
    eventually(
        "the session's file is the -r spyc's",
        || saved_as(&read.file) == Some(read.picker.pid()),
        || format!("{:?}; {}", world.saved(), read.picker.tail()),
    );
    no_check_fired(&world, "after the restore");
}

#[test]
fn a_session_picked_after_its_spyc_quit_comes_back_whole() {
    a_pick_after_a_quit_restores_it_whole(true);
}

#[test]
fn a_session_without_jars_picked_after_its_spyc_quit_comes_back_whole() {
    a_pick_after_a_quit_restores_it_whole(false);
}

/// The picker read the session while its spyc ran; that spyc opens a tab,
/// which its autosave saves, and is killed. The row is picked: every jar is
/// taken back, the new tab's too, which the picker never read of, each with
/// the program it held.
#[test]
fn a_session_picked_after_its_spyc_opened_a_tab_and_died_takes_back_every_jar() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let mut read = read_while_running(&world, true);
    let third = marking(&world, "third");
    read.owner.type_keys(b"\x01c\x15");
    read.owner.type_keys(format!("{third}\r").as_bytes());
    let mut jars = Vec::new();
    eventually(
        "premise: the session is saved with its new tab and that tab's program",
        || {
            let saved = world.saved().into_iter().find(|m| m.name == read.name);
            let named = saved.as_ref().is_some_and(|m| m.unnamed.is_empty());
            jars = saved.map_or_default(|m| m.jars);
            named && jars.len() == TABS + 1 && world.starts().len() == TABS + 1
        },
        || read.owner.tail(),
    );
    let programs: Vec<i32> = (jars.iter())
        .map(|j| answered_pid(j, "program_pid"))
        .collect();
    crash(&mut read.owner);
    read.picker.type_keys(&[read.number]);
    let restored = restore_noted(&world, &read.picker);
    assert!(
        !restored.contains("a copy"),
        "the pick of {}, whose spyc opened a tab and died after the picker read it, restored a \
         copy: {restored}",
        read.name
    );
    wait_owned(&world, &jars, read.picker.pid());
    for (socket, program) in jars.iter().zip(programs) {
        if let Err(why) = program_held(socket, program) {
            panic!("after the restore: {why}");
        }
    }
    assert_eq!(
        (
            tabs_saved_by(&world, &read.picker).len(),
            world.starts().len()
        ),
        (TABS + 1, TABS + 1),
        "the restore started a program again beside the one its jar holds"
    );
    no_check_fired(&world, "after the restore");
}

/// Two pickers read the session while its spyc ran, and it quit. X picks it
/// and stands with it read while Y's pick restores it whole; let go, X
/// restores a copy: the file stays Y's, and no program of the session starts
/// again.
#[test]
fn of_two_picks_after_its_spyc_quit_one_takes_the_session() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let mut read = read_while_running(&world, true);
    let (pauses, fifo) = read_fifo(&world);
    let x = spyc_r_held_at_read(&world, &pauses);
    let mut number = None;
    eventually(
        "the other -r spyc lists the session running",
        || {
            let text = x.text();
            number = picker_number(&text, &read.name);
            number.is_some() && picker_status(&text, &read.name).starts_with("running")
        },
        || x.tail(),
    );
    quit(&world, &mut read.owner);
    conversations_known(&read.file);
    x.type_keys(&[number.unwrap()]);
    let gate = hold(&fifo, "X's restore stands with the session read");
    let y = &read.picker;
    y.type_keys(&[read.number]);
    let taken = restore_noted(&world, y);
    assert!(!taken.contains("a copy"), "Y restored a copy: {taken}");
    eventually(
        "Y starts the session's program and its agent",
        || world.starts().len() == 2 * TABS && saved_as(&read.file) == Some(y.pid()),
        || y.tail(),
    );
    drop(gate);
    let copied = restore_noted(&world, &x);
    assert!(
        copied.contains("a copy"),
        "X took a session Y had restored: {copied}"
    );
    eventually(
        "X's copy starts its agent fresh",
        || starts_of(&world, "codex", false) == 2,
        || format!("{:?}; {}", started(&world), x.tail()),
    );
    let tabs = tabs_saved_by(&world, &x);
    assert!(
        tabs.len() == TABS
            && (tabs.iter()).all(|t| t["agent_kind"] == "codex" || t["copy_of"].is_string()),
        "X's copy opened more than its agent: {tabs:?}"
    );
    assert_eq!(
        starts_of(&world, "program", false),
        2,
        "X's copy started the session's program again beside Y's"
    );
    assert_eq!(saved_as(&read.file), Some(y.pid()), "the file isn't Y's");
    no_check_fired(&world, "after both restores");
}
