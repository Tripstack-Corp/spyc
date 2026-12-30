//! What isn't on this Mac yet is passed by in a search rather than downloaded
//! (#2837), and the answer says how much was.

use super::handed_back::{call, with_project};
use super::*;
use crate::fs::not_here::stand_in::NotHere;

fn answer(ctx_path: &Path, tool: &str, args: &Value) -> Vec<Value> {
    let text = call(ctx_path, None, tool, args);
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{tool}: {text} ({e})"))
}

fn root(ctx_path: &Path) -> PathBuf {
    let context = call(ctx_path, None, "get_spyc_context", &json!({}));
    let context: Value = serde_json::from_str(&context).unwrap();
    PathBuf::from(context["project_home"].as_str().unwrap())
}

const SEARCHES: [&str; 3] = ["search_content", "search_picks", "search_inventory"];

#[test]
fn a_search_reads_no_file_that_isnt_here_and_counts_it() {
    let files = [("away.txt", "needle\n"), ("here.txt", "needle\n")];
    with_project(&files, |ctx_path| {
        let needle = json!({"pattern": "needle"});
        for tool in SEARCHES {
            assert_eq!(answer(ctx_path, tool, &needle).len(), 2, "{tool}");
        }
        let _away = NotHere::of(&root(ctx_path).join("away.txt"));
        for tool in SEARCHES {
            let found = answer(ctx_path, tool, &needle);
            let [hit, last] = &found[..] else {
                panic!("{tool}: {found:?}");
            };
            assert!(
                hit["path"].as_str().unwrap().ends_with("here.txt"),
                "{tool}"
            );
            let passed = json!({"not_on_this_mac": {"files": 1, "folders": 0}});
            assert_eq!(*last, passed, "{tool}");
        }
        // By its name, it is read.
        let args = json!({"path": "away.txt"});
        assert_eq!(call(ctx_path, None, "get_file_content", &args), "needle\n");
    });
}

/// Neither search opens a folder that isn't here. One that can't be opened, and
/// so would be an error to a walk that tried, is counted.
#[test]
fn a_search_opens_no_folder_that_isnt_here_and_counts_it() {
    use std::os::unix::fs::PermissionsExt as _;
    with_project(&[("here.txt", "needle\n")], |ctx_path| {
        let folder = root(ctx_path).join("away");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("in.txt"), "needle\n").unwrap();
        let _away = NotHere::of(&folder);
        for mode in [0o700, 0o000] {
            let mode = std::fs::Permissions::from_mode(mode);
            std::fs::set_permissions(&folder, mode).unwrap();
            for (tool, args) in [
                ("search_content", json!({"pattern": "needle"})),
                ("search_paths", json!({"query": "txt"})),
            ] {
                let found = answer(ctx_path, tool, &args);
                assert_eq!(found.len(), 2, "{tool}: {found:?}");
                let passed = json!({"not_on_this_mac": {"files": 0, "folders": 1}});
                assert_eq!(found[1], passed, "{tool}");
            }
        }
        let mode = std::fs::Permissions::from_mode(0o700);
        std::fs::set_permissions(&folder, mode).unwrap();
    });
}

/// Each of them says what it does with what isn't on this Mac.
#[test]
fn the_tools_say_what_they_do_with_what_isnt_here() {
    let tools = crate::mcp::tool_schemas::tools();
    let tools = tools["tools"].as_array().unwrap();
    let passes = "the array then ends with `{not_on_this_mac: {files, folders}}`";
    let named = |name: &str| {
        let tool = tools.iter().find(|tool| tool["name"] == name).unwrap();
        tool["description"].as_str().unwrap()
    };
    for tool in SEARCHES.into_iter().chain(["search_paths"]) {
        assert!(named(tool).contains(passes), "{tool}");
    }
    assert!(named("get_file_content").contains("is downloaded first"));
    for tool in ["git_status", "git_diff"] {
        assert!(named(tool).contains("can download a file"), "{tool}");
    }
}
