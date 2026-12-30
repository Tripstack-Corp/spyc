//! An agent's tools and hooks in a session whose window was closed: they go on
//! reaching its spyc, by the real `spyc --mcp` and `spyc --report-status` in the
//! agent's tab, and the next terminal shows what they did. The agent is a script.

use super::attached_ways_out::{Window, let_go};
use super::tied::open_tab;
use super::*;

#[test]
fn an_agents_tools_and_hooks_work_with_no_terminal_attached() {
    let dirs = Dirs::new();
    let at = |name: &str| dirs.root.path().join(name);
    let sub = dirs.project.join("sub");
    std::fs::create_dir(&sub).unwrap();
    std::fs::write(sub.join("shown-by-the-tool"), "").unwrap();
    let jar = session(&dirs, NAME);
    let first = Attached::start(&dirs, &["attach", NAME]);
    first.wait_drawn(NAME);
    let go = at("go");
    let _tab = open_tab(&dirs, &first, &test_programs::runs_once_written(&go));
    first.type_keys(&[0x1c]);
    let_go(&dirs, &jar);
    Window::attach(&dirs).close();
    let_go(&dirs, &jar);

    // The agent calls a tool, waits for its answer and its hook reports.
    let (asks, answers, open, hooked) = (at("asks"), at("answers"), at("open"), at("hooked"));
    let calls = [
        serde_json::json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
        serde_json::json!({
            "jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": { "name": "navigate_to", "arguments": { "path": sub } },
        }),
    ];
    std::fs::write(&asks, calls.map(|call| format!("{call}\n")).concat()).unwrap();
    own_jar::fifo(dirs.root.path(), "open");
    let spyc = env!("CARGO_BIN_EXE_spyc").replace('\'', r"'\''");
    let spyc = format!("'{spyc}'");
    let script = format!(
        "{spyc} --report-status blocked < /dev/null; echo $?. > {hooked}; \
         cat {asks} {open} | {spyc} --mcp > {answers}\n",
        asks = asks.display(),
        open = open.display(),
        answers = answers.display(),
        hooked = hooked.display(),
    );
    std::fs::write(at("go.new"), script).unwrap();
    std::fs::rename(at("go.new"), &go).unwrap();
    let held_open = held_at(open);
    let mut ended = String::new();
    eventually("the hook to have reported", || {
        ended = std::fs::read_to_string(&hooked).unwrap_or_default();
        ended.ends_with(".\n")
    });
    assert_eq!(ended, "0.\n", "the hook's status");
    let answered = || std::fs::read_to_string(&answers).unwrap_or_default();
    patience::until_seen(
        "the tool to answer",
        Duration::from_millis(50),
        || answered().contains("\"id\":2"),
        answered,
    );
    drop(held_open);
    assert!(!answered().contains("isError"), "{}", answered());
    eventually("spyc to show what the tool asked for", || {
        dirs.context_shows("shown-by-the-tool")
    });

    let mut back = Attached::start(&dirs, &["attach", NAME]);
    back.wait_drawn("shown-by-the-tool");
    // The report itself: only a tab spyc sees an agent in takes its dot from one.
    back.type_keys(b"\x01k:activity dump\r");
    let screen = || screen::shown(&back.text(), (30, 100));
    patience::until_seen(
        "the hook's report on its tab",
        Duration::from_millis(50),
        || screen().contains("last_report: status=blocked"),
        screen,
    );
    back.type_keys(b"q");
    back.quit_spyc();
}
