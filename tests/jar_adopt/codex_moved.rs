//! #2753: `:detach tab` of an idle codex tab beside one in use, codex a
//! stand-in that notes a conversation's start as it starts and makes its file
//! at the first prompt, as codex does.

use super::held_calls::*;
use super::*;

const LOOKED: &str = "codex tabs: a look at their conversations landed";
/// The stand-ins' conversations, in the order they start.
const IDS: [&str; 2] = [
    "019e8b21-9e7c-7553-a118-d1cdada725fd",
    "019e8b21-9e7c-7553-a118-d1cdada725fe",
];

/// Directories with a stand-in codex at the path returned, and a spyc told
/// not to wire any agent up.
fn dirs_with_codex() -> (Dirs, PathBuf) {
    let dirs = dirs();
    let root = dirs.root.path().canonicalize().unwrap();
    let day = root.join("h/.codex/sessions/2026/12/01");
    std::fs::create_dir_all(&day).unwrap();
    let state = dirs.state.join("spyc");
    std::fs::create_dir_all(&state).unwrap();
    let no = r#"{"claude": false, "codex": false, "agy": false, "zot": false}"#;
    std::fs::write(state.join("wiring.json"), no).unwrap();
    let codex = root.join("codex");
    let script = test_programs::codex_noting_conversations(&root, &day, IDS);
    write_program(&codex, script).unwrap();
    (dirs, codex)
}

/// Whether the stand-in in conversation `id` was told `said`.
fn heard(dirs: &Dirs, id: &str, said: &str) -> bool {
    let day = dirs.home.join(".codex/sessions/2026/12/01");
    let file = day.join(format!("rollout-2026-12-01T00-00-00-{id}.jsonl"));
    std::fs::read_to_string(file).is_ok_and(|text| text.contains(&format!("\"{said}\"")))
}

/// Each codex tab saved, in no order: its jar and its conversation.
fn saved(dirs: &Dirs) -> Vec<(PathBuf, Option<String>)> {
    let mut out = Vec::new();
    for path in saved_session_files(&dirs.state) {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let Ok(session) = serde_json::from_str::<serde_json::Value>(&text) else {
            continue;
        };
        let projects = session["projects"].as_array().into_iter().flatten();
        for tab in projects.flat_map(|p| p["tabs"].as_array().into_iter().flatten()) {
            if let (Some("codex"), Some(jar)) =
                (tab["agent_kind"].as_str(), tab["jar_socket"].as_str())
            {
                let id = tab["agent_session_id"].as_str().map(str::to_owned);
                out.push((PathBuf::from(jar), id));
            }
        }
    }
    out
}

/// The conversation the tab in `jar` is saved with.
fn conversation(dirs: &Dirs, jar: &Path) -> Option<String> {
    let mut tabs = saved(dirs).into_iter();
    tabs.find_map(|(its, id)| id.filter(|_| its == jar))
}

/// Open the `count`th codex tab in `spyc`: its jar, once a save names it.
fn opens(spyc: &Spyc, dirs: &Dirs, codex: &Path, count: usize) -> PathBuf {
    let before: Vec<PathBuf> = saved(dirs).into_iter().map(|(jar, _)| jar).collect();
    spyc.type_keys(b"\x01c");
    spyc.type_keys(format!("\x15{}\r", codex.display()).as_bytes());
    let started = dirs.root.path().join("started");
    spyc.eventually("codex starts", || noted(&started).len() == count);
    let mut jar = None;
    spyc.eventually("a save names the codex tab", || {
        let mut now = saved(dirs).into_iter().map(|(jar, _)| jar);
        jar = now.find(|jar| !before.contains(jar));
        jar.is_some()
    });
    // The next codex starts in other seconds than this one.
    seconds_after(started.metadata().unwrap().modified().unwrap());
    jar.unwrap()
}

/// Wait for a time some seconds after `at`: spyc and codex count in whole ones.
fn seconds_after(at: std::time::SystemTime) {
    eventually("later seconds", || {
        let since = std::time::SystemTime::now().duration_since(at);
        since.is_ok_and(|since| since.as_secs() > 3)
    });
}

/// The debug logs under `dirs`.
fn logs(dirs: &Dirs) -> Vec<PathBuf> {
    let state = std::fs::read_dir(dirs.state.join("spyc")).unwrap();
    let named = |path: &PathBuf| path.to_string_lossy().contains("/spyc-debug-");
    state.flatten().map(|e| e.path()).filter(named).collect()
}

/// Tab 1 is in use, tab 2 idle. `:detach tab` takes the idle one, tab 1 is gone
/// on in, and the detached one is attached to, looked at and then used: it is
/// saved with its own conversation, never the one of the tab left behind.
#[test]
fn a_detached_idle_codex_is_saved_with_its_own_conversation() {
    let (dirs, codex) = dirs_with_codex();
    let mut left = Leftovers(Vec::new());
    let debug: [(&str, &std::ffi::OsStr); 1] = [("SPYC_DEBUG", "1".as_ref())];
    let first = Spyc::start_env(&dirs, &[], &debug);
    left.0.push(first.pid());
    first.eventually("the startup tab's output shows", || {
        first.shows("ready-mark")
    });
    let one = opens(&first, &dirs, &codex, 1);
    first.type_keys(b"one\r");
    first.eventually("the first is saved with its own", || {
        saved(&dirs).contains(&(one.clone(), Some(IDS[0].into())))
    });
    let two = opens(&first, &dirs, &codex, 2);
    left.0.extend(noted(&dirs.root.path().join("started")));

    let before = logs(&dirs);
    first.type_keys(b"\x01k");
    let moved = detach_active_tab(&first, &dirs, &two, &mut left);
    first.eventually("the spyc it left has saved without it", || {
        saved(&dirs).iter().filter(|(jar, _)| *jar == two).count() == 1
    });
    // The first is written after the second was taken back, by whole seconds.
    seconds_after(std::time::SystemTime::now());
    first.type_keys(b"\x01j\x012one again\r");
    first.eventually("the first hears it", || heard(&dirs, IDS[0], "one again"));

    let (name, _) = session_jar(&dirs).unwrap();
    let there = Spyc::start(&dirs, &["attach", &name]);
    left.0.push(there.pid());
    there.eventually("the session drawn", || there.shows(&name));
    // A look may have begun before the first tab was gone on in: the second to
    // land from here on saw it. There are no more once it is given one.
    let looks = || -> usize {
        let new = logs(&dirs).into_iter().filter(|log| !before.contains(log));
        new.map(|log| std::fs::read_to_string(log).unwrap_or_default())
            .map(|text| text.matches(LOOKED).count())
            .sum()
    };
    let so_far = looks();
    there.eventually("the detached one is looked at", || {
        there.type_keys(b"\x01j\r");
        looks() > so_far + 1 || conversation(&dirs, &two).is_some()
    });
    there.type_keys(b"two\r");
    there.eventually("the second hears it", || heard(&dirs, IDS[1], "two"));
    there.type_keys(b"\x01k:q\r");
    there.eventually("spyc asks whether to quit", || {
        squeezed(&there.since_last_screen()).contains("quitanyway?[y/N]")
    });
    there.type_keys(b"y");
    let moved = i32::try_from(moved).unwrap();
    eventually("the session's spyc has gone", || !alive(moved));
    // None, on a machine so slow that codex noted its start too late.
    let its = conversation(&dirs, &two);
    assert_ne!(its.as_deref(), Some(IDS[0]), "the other tab's");
    assert_eq!(conversation(&dirs, &one).as_deref(), Some(IDS[0]));
}
