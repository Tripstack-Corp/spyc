use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::{Env, Part, install, remove, status};
use crate::state::sessions::AgentKind;

/// A stand-in for the `claude` CLI: logs each call's arguments and keeps
/// `.claude.json` the way `claude mcp add-json` / `remove` would. A
/// `CLAUDE_CONFIG_DIR` outside its sandbox is the test run's own, not spyc's.
const FAKE_CLAUDE: &str = r#"#!/bin/sh
echo "$*" >> "$HOME/claude-calls"
case "$CLAUDE_CONFIG_DIR" in "${0%/bin/claude}"/*) ;; *) CLAUDE_CONFIG_DIR= ;; esac
file="${CLAUDE_CONFIG_DIR:-$HOME}/.claude.json"
case "$2" in
  add-json) printf '{"mcpServers":{"%s":%s}}\n' "$5" "$6" > "$file" ;;
  remove) printf '{"mcpServers":{}}\n' > "$file" ;;
esac
"#;

struct Sandbox {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    env: Env,
}

impl Sandbox {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let home = root.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let cli = root.join("bin/claude");
        std::fs::create_dir_all(cli.parent().unwrap()).unwrap();
        crate::fork_lock::write_file(&cli, FAKE_CLAUDE).unwrap();
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
        let env = Env {
            codex_home: home.join(".codex"),
            codex_mcp: true,
            home,
            claude_config_dir: None,
            managed_mcp: vec![root.join("managed/managed-mcp.json")],
            managed_settings: vec![root.join("managed/managed-settings.json")],
            claude_cli: Some(cli),
            spyc: "spyc".to_string(),
        };
        Self {
            _tmp: tmp,
            root,
            env,
        }
    }

    fn home(&self, rel: &str) -> PathBuf {
        self.env.home.join(rel)
    }

    fn put(&self, path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn claude_calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.home("claude-calls"))
            .unwrap_or_default()
            .lines()
            .map(String::from)
            .collect()
    }
}

fn json(path: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn commands(v: &Value) -> String {
    v.to_string()
}

#[test]
fn claude_hooks_go_into_user_settings_beside_the_users_own() {
    let s = Sandbox::new();
    let settings = s.home(".claude/settings.json");
    s.put(
        &settings,
        r#"{"permissions":{"allow":["Bash"]},"hooks":{"Stop":[{"hooks":[{"type":"command","command":"echo bye"}]}]}}"#,
    );
    let st = install(AgentKind::Claude, &s.env).unwrap();
    assert_eq!(st.hooks, Part::Current, "{st:?}");
    assert_eq!(st.hooks_file, settings);
    let v = json(&settings);
    assert_eq!(v["permissions"], json!({"allow": ["Bash"]}));
    let all = commands(&v);
    assert!(all.contains("echo bye"), "{all}");
    assert!(all.contains("spyc --report-status working"), "{all}");
    assert_eq!(
        status(AgentKind::Claude, &s.env).unwrap().hooks,
        Part::Current
    );
}

/// The user's own key order survives an install and a removal: a dotfiles repo
/// would otherwise show the whole file rewritten.
#[test]
fn the_users_key_order_survives() {
    let s = Sandbox::new();
    let settings = s.home(".claude/settings.json");
    s.put(
        &settings,
        r#"{"theme":"dark","model":"opus","env":{"Z":"1","A":"2"},"hooks":{"Stop":[{"hooks":[{"type":"command","command":"echo bye"}]}]}}"#,
    );
    let keys = |v: &Value| v.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
    install(AgentKind::Claude, &s.env).unwrap();
    let v = json(&settings);
    assert_eq!(
        keys(&v),
        ["theme", "model", "env", "hooks", "statusLine"],
        "the statusline spyc adds goes last"
    );
    assert_eq!(keys(&v["env"]), ["Z", "A"]);
    remove(AgentKind::Claude, &s.env).unwrap();
    let v = json(&settings);
    assert_eq!(keys(&v), ["theme", "model", "env", "hooks"]);
    assert_eq!(keys(&v["hooks"]), ["Stop"]);
}

/// An install that changes nothing writes nothing: claude reloads its settings
/// on every change, and a dotfiles repo would show a diff.
#[test]
fn a_second_install_writes_nothing() {
    let s = Sandbox::new();
    for kind in super::KINDS {
        install(kind, &s.env).unwrap();
    }
    let files = [
        s.home(".claude/settings.json"),
        s.home(".gemini/config/hooks.json"),
        s.home(".gemini/config/mcp_config.json"),
        s.home(".gemini/antigravity-cli/settings.json"),
        s.home(".codex/hooks.json"),
        s.home(".codex/config.toml"),
    ];
    let inodes: Vec<u64> = files
        .iter()
        .map(|f| std::fs::metadata(f).unwrap().ino())
        .collect();
    for kind in super::KINDS {
        install(kind, &s.env).unwrap();
    }
    for (file, ino) in files.iter().zip(inodes) {
        assert_eq!(
            std::fs::metadata(file).unwrap().ino(),
            ino,
            "{}",
            file.display()
        );
    }
}

/// A dotfiles manager keeps `settings.json` as a link into its repo. Replacing
/// the link with a file would cut the user's config off from that repo.
#[test]
fn a_linked_settings_file_stays_a_link() {
    let s = Sandbox::new();
    let kept = s.root.join("dotfiles/settings.json");
    s.put(&kept, r#"{"model":"opus"}"#);
    let settings = s.home(".claude/settings.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&kept, &settings).unwrap();

    assert_eq!(
        install(AgentKind::Claude, &s.env).unwrap().hooks,
        Part::Current
    );
    assert!(settings.is_symlink(), "the link was replaced");
    let v = json(&kept);
    assert_eq!(v["model"], "opus");
    assert!(commands(&v).contains("--report-status"));
}

#[test]
fn an_edited_file_keeps_its_mode_and_a_new_one_is_readable() {
    let s = Sandbox::new();
    let settings = s.home(".claude/settings.json");
    s.put(&settings, "{}");
    std::fs::set_permissions(&settings, std::fs::Permissions::from_mode(0o600)).unwrap();
    install(AgentKind::Claude, &s.env).unwrap();
    install(AgentKind::Agy, &s.env).unwrap();
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&settings), 0o600);
    assert_eq!(mode(&s.home(".gemini/config/hooks.json")), 0o644);
}

#[test]
fn a_link_to_nothing_is_refused_and_left_alone() {
    let s = Sandbox::new();
    let settings = s.home(".claude/settings.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(s.root.join("gone.json"), &settings).unwrap();
    let st = install(AgentKind::Claude, &s.env).unwrap();
    assert!(matches!(st.hooks, Part::Refused(_)), "{st:?}");
    assert!(settings.is_symlink());
    assert!(!s.root.join("gone.json").exists());
}

/// A file that won't parse still holds the user's settings; rewriting it from
/// an empty document would delete them.
#[test]
fn an_unparseable_file_is_refused_byte_for_byte() {
    let s = Sandbox::new();
    let broken = "{ \"model\": \"opus\",";
    let files = [
        s.home(".claude/settings.json"),
        s.home(".gemini/config/hooks.json"),
        s.home(".gemini/config/mcp_config.json"),
        s.home(".gemini/antigravity-cli/settings.json"),
        s.home(".codex/hooks.json"),
        s.home(".codex/config.toml"),
    ];
    for f in &files {
        s.put(f, broken);
    }
    let claude = install(AgentKind::Claude, &s.env).unwrap();
    let agy = install(AgentKind::Agy, &s.env).unwrap();
    let codex = install(AgentKind::Codex, &s.env).unwrap();
    for part in [
        &claude.hooks,
        &agy.hooks,
        &agy.mcp,
        &codex.hooks,
        &codex.mcp,
    ] {
        assert!(matches!(part, Part::Refused(_)), "{part:?}");
    }
    for f in &files {
        assert_eq!(
            std::fs::read_to_string(f).unwrap(),
            broken,
            "{}",
            f.display()
        );
    }
}

/// Removal takes out only spyc's part, and never deletes the file: it may be a
/// link a dotfiles manager keeps.
#[test]
fn remove_takes_out_only_spyc_and_keeps_the_file() {
    let s = Sandbox::new();
    let settings = s.home(".claude/settings.json");
    s.put(&settings, r#"{"model":"opus"}"#);
    install(AgentKind::Claude, &s.env).unwrap();
    install(AgentKind::Agy, &s.env).unwrap();

    let claude = remove(AgentKind::Claude, &s.env).unwrap();
    let agy = remove(AgentKind::Agy, &s.env).unwrap();
    assert_eq!(claude.hooks, Part::Absent);
    assert_eq!((&agy.hooks, &agy.mcp), (&Part::Absent, &Part::Absent));
    assert_eq!(json(&settings), json!({"model": "opus"}));
    assert_eq!(json(&s.home(".gemini/config/hooks.json")), json!({}));
    assert_eq!(
        json(&s.home(".gemini/config/mcp_config.json")),
        json!({"mcpServers": {}})
    );
}

#[test]
fn claude_mcp_is_registered_and_removed_through_its_cli() {
    let s = Sandbox::new();
    let st = install(AgentKind::Claude, &s.env).unwrap();
    assert_eq!(st.mcp, Part::Current, "{st:?}");
    assert_eq!(
        s.claude_calls(),
        [r#"mcp add-json -s user spyc {"type":"stdio","command":"spyc","args":["--mcp"]}"#]
    );
    install(AgentKind::Claude, &s.env).unwrap();
    assert_eq!(s.claude_calls().len(), 1, "a current entry is left alone");

    assert_eq!(remove(AgentKind::Claude, &s.env).unwrap().mcp, Part::Absent);
    assert_eq!(s.claude_calls()[1], "mcp remove -s user spyc");
}

#[test]
fn an_older_claude_entry_is_replaced() {
    let s = Sandbox::new();
    s.put(
        &s.home(".claude.json"),
        r#"{"numStartups":7,"mcpServers":{"spyc":{"command":"/old/bin/spyc","args":["--mcp"]}}}"#,
    );
    assert_eq!(
        status(AgentKind::Claude, &s.env).unwrap().mcp,
        Part::Outdated
    );
    assert_eq!(
        install(AgentKind::Claude, &s.env).unwrap().mcp,
        Part::Current
    );
    let calls = s.claude_calls();
    assert_eq!(calls[0], "mcp remove -s user spyc");
    assert!(
        calls[1].starts_with("mcp add-json -s user spyc "),
        "{calls:?}"
    );
}

/// An organization's `managed-mcp.json` has exclusive control of claude's MCP
/// servers: spyc never runs the CLI, and still installs the hooks.
#[test]
fn a_managed_mcp_file_leaves_the_entry_to_the_organization() {
    let s = Sandbox::new();
    let managed = s.env.managed_mcp[0].clone();
    s.put(
        &managed,
        r#"{"mcpServers":{"spyc":{"command":"spyc","args":["--mcp"]}}}"#,
    );
    let st = install(AgentKind::Claude, &s.env).unwrap();
    assert_eq!((&st.hooks, &st.mcp), (&Part::Current, &Part::Managed));

    s.put(&managed, r#"{"mcpServers":{"other":{"url":"https://x"}}}"#);
    let st = install(AgentKind::Claude, &s.env).unwrap();
    assert!(matches!(st.mcp, Part::Blocked(_)), "{st:?}");
    assert!(s.claude_calls().is_empty(), "{:?}", s.claude_calls());
}

#[test]
fn managed_settings_can_block_either_half() {
    let s = Sandbox::new();
    s.put(
        &s.env.managed_settings[0],
        r#"{"allowManagedHooksOnly":true,"deniedMcpServers":[{"serverName":"spyc"}]}"#,
    );
    let st = install(AgentKind::Claude, &s.env).unwrap();
    assert!(matches!(st.hooks, Part::Blocked(_)), "{st:?}");
    assert!(matches!(st.mcp, Part::Blocked(_)), "{st:?}");
    assert!(!s.home(".claude/settings.json").exists());
    assert_eq!(s.claude_calls(), [] as [String; 0]);
}

/// An MCP server named `spyc` that runs something else isn't spyc's to replace
/// or remove.
#[test]
fn a_foreign_server_named_spyc_is_never_touched() {
    let s = Sandbox::new();
    s.put(
        &s.home(".claude.json"),
        r#"{"mcpServers":{"spyc":{"command":"/opt/other/thing","args":[]}}}"#,
    );
    let agy_mcp = s.home(".gemini/config/mcp_config.json");
    let foreign = r#"{"mcpServers":{"spyc":{"command":"/opt/other/thing"}}}"#;
    s.put(&agy_mcp, foreign);

    for st in [
        install(AgentKind::Claude, &s.env).unwrap(),
        remove(AgentKind::Claude, &s.env).unwrap(),
    ] {
        assert!(matches!(st.mcp, Part::Blocked(_)), "{st:?}");
    }
    for st in [
        install(AgentKind::Agy, &s.env).unwrap(),
        remove(AgentKind::Agy, &s.env).unwrap(),
    ] {
        assert!(matches!(st.mcp, Part::Blocked(_)), "{st:?}");
    }
    assert_eq!(s.claude_calls(), [] as [String; 0]);
    assert_eq!(std::fs::read_to_string(&agy_mcp).unwrap(), foreign);
}

#[test]
fn without_the_claude_cli_the_hooks_still_install() {
    let mut s = Sandbox::new();
    s.env.claude_cli = None;
    let st = install(AgentKind::Claude, &s.env).unwrap();
    assert_eq!(st.hooks, Part::Current);
    let Part::Refused(why) = st.mcp else {
        panic!("{st:?}");
    };
    assert!(why.contains("claude mcp add-json -s user spyc"), "{why}");
}

#[test]
fn claude_config_dir_moves_both_files() {
    let mut s = Sandbox::new();
    let dir = s.root.join("claude-config");
    s.env.claude_config_dir = Some(dir.clone());
    let st = install(AgentKind::Claude, &s.env).unwrap();
    assert_eq!(st.hooks_file, dir.join("settings.json"));
    assert_eq!(st.mcp_file, dir.join(".claude.json"));
    assert_eq!((&st.hooks, &st.mcp), (&Part::Current, &Part::Current));
    assert!(!s.home(".claude").exists());
}

#[test]
fn agy_keeps_the_users_sets_and_servers() {
    let s = Sandbox::new();
    let hooks = s.home(".gemini/config/hooks.json");
    let mcp = s.home(".gemini/config/mcp_config.json");
    s.put(
        &hooks,
        r#"{"linter":{"Stop":[{"type":"command","command":"./x.sh"}]}}"#,
    );
    s.put(&mcp, r#"{"mcpServers":{"other":{"command":"other"}}}"#);
    let st = install(AgentKind::Agy, &s.env).unwrap();
    assert_eq!((&st.hooks, &st.mcp), (&Part::Current, &Part::Current));
    assert!(json(&hooks)["linter"].is_object());
    assert!(json(&hooks)["spyc-status"].is_object());
    assert_eq!(json(&mcp)["mcpServers"]["other"]["command"], "other");
    assert_eq!(json(&mcp)["mcpServers"]["spyc"]["command"], "spyc");
}

/// agy leaves its user `mcp_config.json` as an empty file.
#[test]
fn an_empty_agy_mcp_config_is_filled_in() {
    let s = Sandbox::new();
    let mcp = s.home(".gemini/config/mcp_config.json");
    s.put(&mcp, "");
    assert_eq!(install(AgentKind::Agy, &s.env).unwrap().mcp, Part::Current);
    assert_eq!(json(&mcp)["mcpServers"]["spyc"]["args"], json!(["--mcp"]));
}

#[test]
fn agents_spyc_has_no_wiring_for_are_left_alone() {
    let s = Sandbox::new();
    for kind in [AgentKind::Zot, AgentKind::Other] {
        assert!(status(kind, &s.env).is_none());
        assert!(install(kind, &s.env).is_none());
    }
}

/// A codex `config.toml` like a real one: the user's comments, codex's own trust
/// records, and another MCP server.
const CODEX_CONFIG: &str = r#"# my codex settings
model = "gpt-5" # the default
approval_policy = "on-request"

[projects."/Users/me/src/app"]
trust_level = "trusted"

# another server
[mcp_servers.node_repl]
command = "node"
args = ["repl.js"]

[mcp_servers.node_repl.env]
NODE_ENV = "development"

[hooks.state."/Users/me/.codex/hooks.json:stop:0:0"]
trusted_hash = "abc123"
"#;

/// The MCP entry is spliced in, beside the other servers: every line the user
/// wrote survives in order, and removing spyc's table gives the file back.
#[test]
fn codex_config_keeps_every_line_the_user_wrote() {
    let s = Sandbox::new();
    let config = s.home(".codex/config.toml");
    s.put(&config, CODEX_CONFIG);
    let st = install(AgentKind::Codex, &s.env).unwrap();
    assert_eq!(st.mcp, Part::Current, "{st:?}");
    let text = std::fs::read_to_string(&config).unwrap();
    let mut lines = text.lines();
    for line in CODEX_CONFIG.lines() {
        assert!(lines.any(|l| l == line), "lost or moved {line:?}:\n{text}");
    }
    let v: toml::Value = toml::from_str(&text).unwrap();
    assert_eq!(
        v["mcp_servers"]["spyc"]["command"].as_str(),
        Some("spyc"),
        "{text}"
    );
    assert_eq!(
        v["mcp_servers"]["spyc"]["env_vars"],
        toml::Value::try_from(["SPYC_MCP_SOCK", "SPYC_PANE_ID", "SPYC_JAR_SOCKET"]).unwrap()
    );

    assert_eq!(remove(AgentKind::Codex, &s.env).unwrap().mcp, Part::Absent);
    assert_eq!(std::fs::read_to_string(&config).unwrap(), CODEX_CONFIG);
}

/// Only the keys spyc needs change; the user's own settings for the server
/// stay, and an older spyc's path is replaced by the bare name.
#[test]
fn codex_entry_update_touches_only_what_spyc_needs() {
    let s = Sandbox::new();
    let config = s.home(".codex/config.toml");
    s.put(
        &config,
        r#"[mcp_servers.spyc]
command = "/old/bin/spyc"
args = ["--mcp"]
startup_timeout_sec = 30 # slow disk
env_vars = ["FOO"]
"#,
    );
    assert_eq!(
        status(AgentKind::Codex, &s.env).unwrap().mcp,
        Part::Outdated
    );
    assert_eq!(
        install(AgentKind::Codex, &s.env).unwrap().mcp,
        Part::Current
    );
    let text = std::fs::read_to_string(&config).unwrap();
    assert!(
        text.contains("startup_timeout_sec = 30 # slow disk"),
        "{text}"
    );
    let v: toml::Value = toml::from_str(&text).unwrap();
    assert_eq!(v["mcp_servers"]["spyc"]["command"].as_str(), Some("spyc"));
    assert_eq!(
        v["mcp_servers"]["spyc"]["env_vars"],
        toml::Value::try_from(["FOO", "SPYC_MCP_SOCK", "SPYC_PANE_ID", "SPYC_JAR_SOCKET"]).unwrap()
    );
}

/// #2611: the entry a 3.0.0 spyc wrote, and the user's own settings in it,
/// gain the jar's name and nothing else, once.
#[test]
fn an_older_spycs_codex_entry_gains_the_jars_name_alone() {
    let s = Sandbox::new();
    let config = s.home(".codex/config.toml");
    let older = [
        r#"env_vars = ["SPYC_MCP_SOCK", "SPYC_PANE_ID"]"#,
        r#"env_vars = ["SPYC_MCP_SOCK", "SPYC_PANE_ID"] # mine
enabled = false
tool_timeout_sec = 90"#,
        r#"env_vars = [
    "SPYC_MCP_SOCK", # which spyc
    "SPYC_PANE_ID"
]"#,
    ];
    for vars in older {
        let entry = format!("[mcp_servers.spyc]\ncommand = \"spyc\"\nargs = [\"--mcp\"]\n{vars}\n");
        let before = format!("{CODEX_CONFIG}\n{entry}\n[tui]\ntheme = \"dark\"\n");
        s.put(&config, &before);
        assert_eq!(
            status(AgentKind::Codex, &s.env).unwrap().mcp,
            Part::Outdated
        );
        assert_eq!(
            install(AgentKind::Codex, &s.env).unwrap().mcp,
            Part::Current
        );
        let after = std::fs::read_to_string(&config).unwrap();
        assert_eq!(after.replacen(r#", "SPYC_JAR_SOCKET""#, "", 1), before);
        assert_ne!(after, before);
        install(AgentKind::Codex, &s.env).unwrap();
        assert_eq!(std::fs::read_to_string(&config).unwrap(), after);
    }
}

/// A jar's socket set by hand in the entry's `env` is one tab's, and codex
/// would give it to every session's proxy in place of its own.
#[test]
fn a_jar_pinned_in_the_codex_entrys_env_is_taken_out() {
    let s = Sandbox::new();
    let config = s.home(".codex/config.toml");
    s.put(
        &config,
        r#"[mcp_servers.spyc]
command = "spyc"
args = ["--mcp"]
env_vars = ["SPYC_MCP_SOCK", "SPYC_PANE_ID", "SPYC_JAR_SOCKET"]

[mcp_servers.spyc.env]
SPYC_JAR_SOCKET = "/run/one-tab.sock"
MINE = "kept"
"#,
    );
    install(AgentKind::Codex, &s.env).unwrap();
    let text = std::fs::read_to_string(&config).unwrap();
    let v: toml::Value = toml::from_str(&text).unwrap();
    assert_eq!(
        v["mcp_servers"]["spyc"]["env"],
        toml::from_str::<toml::Value>(r#"MINE = "kept""#).unwrap(),
        "{text}"
    );
}

#[test]
fn an_inline_spyc_table_is_edited_where_it_is() {
    let s = Sandbox::new();
    let config = s.home(".codex/config.toml");
    s.put(
        &config,
        r#"[mcp_servers]
spyc = { command = "/old/spyc", args = ["--mcp"] }
"#,
    );
    assert_eq!(
        install(AgentKind::Codex, &s.env).unwrap().mcp,
        Part::Current
    );
    let text = std::fs::read_to_string(&config).unwrap();
    let v: toml::Value = toml::from_str(&text).expect("still one valid table");
    assert_eq!(
        v["mcp_servers"]["spyc"]["command"].as_str(),
        Some("spyc"),
        "{text}"
    );
}

/// `[pane] codex_mcp = false` keeps spyc's entry out of codex: an install takes
/// it out and leaves everything else.
#[test]
fn codex_mcp_off_takes_out_only_spyc() {
    let mut s = Sandbox::new();
    let config = s.home(".codex/config.toml");
    s.put(&config, CODEX_CONFIG);
    install(AgentKind::Codex, &s.env).unwrap();
    s.env.codex_mcp = false;
    let st = install(AgentKind::Codex, &s.env).unwrap();
    assert_eq!((&st.hooks, &st.mcp), (&Part::Current, &Part::Off));
    assert_eq!(std::fs::read_to_string(&config).unwrap(), CODEX_CONFIG);
    assert_eq!(status(AgentKind::Codex, &s.env).unwrap().mcp, Part::Off);
}

#[test]
fn a_foreign_codex_server_named_spyc_is_never_touched() {
    let s = Sandbox::new();
    let config = s.home(".codex/config.toml");
    let foreign = r#"[mcp_servers.spyc]
command = "/opt/other/thing"
"#;
    s.put(&config, foreign);
    for st in [
        install(AgentKind::Codex, &s.env).unwrap(),
        remove(AgentKind::Codex, &s.env).unwrap(),
    ] {
        assert!(matches!(st.mcp, Part::Blocked(_)), "{st:?}");
    }
    assert_eq!(std::fs::read_to_string(&config).unwrap(), foreign);
}

/// #2681: a server named `spyc` that codex reaches by a `url` runs no command,
/// and is the user's all the same. What spyc says of it leaves the url out,
/// which can hold a key.
#[test]
fn a_codex_server_named_spyc_with_only_a_url_is_never_touched() {
    let theirs = r#"[mcp_servers.spyc]
url = "https://example.com/mcp?key=hunter2"
"#;
    let s = Sandbox::new();
    let config = s.home(".codex/config.toml");
    s.put(&config, theirs);
    for st in [
        status(AgentKind::Codex, &s.env).unwrap(),
        install(AgentKind::Codex, &s.env).unwrap(),
        remove(AgentKind::Codex, &s.env).unwrap(),
    ] {
        let Part::Blocked(why) = &st.mcp else {
            panic!("{st:?}");
        };
        assert!(why.contains("named spyc") && why.contains("url"), "{why}");
        assert!(!why.contains("hunter2"), "{why}");
    }
    assert_eq!(std::fs::read_to_string(&config).unwrap(), theirs);
}

fn stop_commands(path: &Path) -> Vec<String> {
    json(path)["hooks"]["Stop"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| g["hooks"][0]["command"].as_str().unwrap().to_string())
        .collect()
}

/// A fresh `hooks.json` holds only what codex's `HooksFile` accepts, with
/// spyc's group first under each event.
#[test]
fn a_fresh_codex_hooks_file_is_one_codex_reads() {
    let s = Sandbox::new();
    let st = install(AgentKind::Codex, &s.env).unwrap();
    assert_eq!(st.hooks, Part::Current);
    assert_eq!(st.hooks_file, s.home(".codex/hooks.json"));
    let v = json(&st.hooks_file);
    assert_eq!(v.as_object().unwrap().keys().collect::<Vec<_>>(), ["hooks"]);
    assert_eq!(
        v["hooks"]["PreToolUse"][0]["matcher"],
        "^request_user_input$"
    );
    assert_eq!(
        stop_commands(&st.hooks_file),
        ["spyc --report-status done 2>/dev/null || true"]
    );
    assert!(
        st.notes.iter().any(|n| n.contains("/hooks")),
        "{:?}",
        st.notes
    );
}

/// codex keys trust in a hook on its position, so nothing ever moves: spyc's
/// handler is rewritten where it stands, and a removal that would shift the
/// user's hook is refused with the file untouched.
#[test]
fn no_codex_hook_ever_moves() {
    let mut s = Sandbox::new();
    let hooks = s.home(".codex/hooks.json");
    let user = |cmd: &str| json!({"hooks": [{"type": "command", "command": cmd}]});
    s.put(
        &hooks,
        &json!({"description": "mine", "hooks": {"Stop": [user("./a.sh")]}}).to_string(),
    );
    install(AgentKind::Codex, &s.env).unwrap();
    let ours = "spyc --report-status done 2>/dev/null || true";
    assert_eq!(stop_commands(&hooks), ["./a.sh", ours]);
    assert_eq!(json(&hooks)["description"], "mine");

    s.env.spyc = "/new/bin/spyc".to_string();
    install(AgentKind::Codex, &s.env).unwrap();
    assert_eq!(
        stop_commands(&hooks),
        [
            "./a.sh",
            "/new/bin/spyc --report-status done 2>/dev/null || true"
        ]
    );

    let mut v = json(&hooks);
    v["hooks"]["Stop"]
        .as_array_mut()
        .unwrap()
        .push(user("./b.sh"));
    s.put(&hooks, &serde_json::to_string_pretty(&v).unwrap());
    install(AgentKind::Codex, &s.env).unwrap();
    assert_eq!(stop_commands(&hooks)[2], "./b.sh");

    let before = std::fs::read_to_string(&hooks).unwrap();
    let st = remove(AgentKind::Codex, &s.env).unwrap();
    assert!(matches!(st.hooks, Part::Refused(_)), "{st:?}");
    assert_eq!(std::fs::read_to_string(&hooks).unwrap(), before);
}

#[test]
fn removing_codex_hooks_after_the_users_keeps_theirs() {
    let s = Sandbox::new();
    let hooks = s.home(".codex/hooks.json");
    s.put(
        &hooks,
        &json!({"hooks": {"Stop": [{"hooks": [{"type": "command", "command": "./a.sh"}]}]}})
            .to_string(),
    );
    install(AgentKind::Codex, &s.env).unwrap();
    assert_eq!(
        remove(AgentKind::Codex, &s.env).unwrap().hooks,
        Part::Absent
    );
    assert_eq!(stop_commands(&hooks), ["./a.sh"]);
    assert_eq!(
        json(&hooks)["hooks"]
            .as_object()
            .unwrap()
            .keys()
            .collect::<Vec<_>>(),
        ["Stop"]
    );
}

/// An interrupt reports idle beside the user's own handler for it, the question
/// hooks match only codex's `request_user_input`, and a second install leaves
/// the file byte for byte as it was.
#[test]
fn codex_hooks_report_interrupts_as_idle_and_questions_narrowly() {
    use crate::agent::codex_recovery::{QUESTION_END, QUESTION_START};
    let s = Sandbox::new();
    let hooks = s.home(".codex/hooks.json");
    let user = json!({"hooks": [{"type": "command", "command": "user-reporter"}]});
    s.put(&hooks, &json!({"hooks": {"Interrupt": [user]}}).to_string());
    install(AgentKind::Codex, &s.env).unwrap();
    let v = json(&hooks);
    let interrupt: Vec<&str> = v["hooks"]["Interrupt"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| g["hooks"][0]["command"].as_str().unwrap())
        .collect();
    assert_eq!(
        interrupt,
        [
            "user-reporter",
            "spyc --report-status idle 2>/dev/null || true"
        ]
    );
    for (event, signal) in [
        ("PreToolUse", QUESTION_START),
        ("PostToolUse", QUESTION_END),
    ] {
        assert_eq!(
            v["hooks"][event][0]["matcher"], "^request_user_input$",
            "{event}"
        );
        let command = v["hooks"][event][0]["hooks"][0]["command"]
            .as_str()
            .unwrap();
        assert!(command.contains(signal), "{event}: {command}");
    }
    let once = std::fs::read(&hooks).unwrap();
    install(AgentKind::Codex, &s.env).unwrap();
    assert_eq!(std::fs::read(&hooks).unwrap(), once);
}

/// Hooks the user keeps in `config.toml` are never touched, and get a note,
/// since codex warns about two representations in one layer. Its own
/// `[hooks.state]` trust records aren't hooks.
#[test]
fn inline_codex_hooks_get_a_note_and_are_left_alone() {
    let s = Sandbox::new();
    let config = s.home(".codex/config.toml");
    s.put(&config, CODEX_CONFIG);
    let st = install(AgentKind::Codex, &s.env).unwrap();
    assert!(
        !st.notes.iter().any(|n| n.contains("declares hooks")),
        "{:?}",
        st.notes
    );

    let inline = r#"[[hooks.Stop]]
[[hooks.Stop.hooks]]
type = "command"
command = "./mine.sh"
"#;
    s.put(&config, inline);
    let st = install(AgentKind::Codex, &s.env).unwrap();
    assert!(
        st.notes.iter().any(|n| n.contains("declares hooks")),
        "{:?}",
        st.notes
    );
    let text = std::fs::read_to_string(&config).unwrap();
    assert!(text.starts_with(inline), "{text}");
}

#[test]
fn codex_home_moves_both_files() {
    let mut s = Sandbox::new();
    let home = s.root.join("work-codex");
    s.env.codex_home = home.clone();
    let st = install(AgentKind::Codex, &s.env).unwrap();
    assert_eq!(st.hooks_file, home.join("hooks.json"));
    assert_eq!(st.mcp_file, home.join("config.toml"));
    assert_eq!((&st.hooks, &st.mcp), (&Part::Current, &Part::Current));
    assert!(!s.home(".codex").exists());
}

/// Every entry and hook names spyc as a bare `spyc` when one is on `PATH`: a
/// codex workspace policy can allow MCP servers by exact command, and disables
/// an entry naming the same binary by its path (#621).
#[test]
fn spyc_is_named_bare_when_one_is_on_path() {
    let bin = tempfile::tempdir().unwrap();
    let spyc = bin.path().join("spyc");
    crate::fork_lock::write_file(&spyc, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&spyc, std::fs::Permissions::from_mode(0o755)).unwrap();
    let named =
        crate::mcp::with_search_path(bin.path(), || Env::from_process().map(|env| env.spyc));
    assert_eq!(named.as_deref(), Some("spyc"));
}

/// The user's statusline keeps running inside spyc's wrapper, and comes back
/// exactly when spyc's wiring is removed.
#[test]
fn claude_wiring_wraps_the_users_statusline_and_gives_it_back() {
    let s = Sandbox::new();
    let settings = s.home(".claude/settings.json");
    let mine = r#"bash -c 'echo "my line"'"#;
    let original = serde_json::to_string_pretty(&serde_json::json!({
        "statusLine": { "type": "command", "command": mine, "padding": 0 }
    }))
    .unwrap()
        + "\n";
    s.put(&settings, &original);
    let installed = install(AgentKind::Claude, &s.env).unwrap();
    assert_eq!(installed.hooks, Part::Current);
    let command = json(&settings)["statusLine"]["command"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(command.contains("--statusline"), "{command}");
    assert_eq!(
        super::statusline::unwrap(&command),
        Some(super::statusline::Wrapped::Command(mine.to_owned()))
    );
    assert_eq!(
        status(AgentKind::Claude, &s.env).unwrap().hooks,
        Part::Current,
        "an install already in place reads as current"
    );
    remove(AgentKind::Claude, &s.env).unwrap();
    assert_eq!(std::fs::read_to_string(&settings).unwrap(), original);
}

#[test]
fn agy_wiring_wraps_the_users_statusline_and_gives_it_back() {
    let s = Sandbox::new();
    let settings = s.home(".gemini/antigravity-cli/settings.json");
    // Clean config: Absent before install, stacked with agy's default footer after.
    assert_eq!(
        status(AgentKind::Agy, &s.env).unwrap().statusline,
        Some((Part::Absent, settings.clone()))
    );
    let clean = install(AgentKind::Agy, &s.env).unwrap();
    assert_eq!(clean.statusline, Some((Part::Current, settings.clone())));
    assert_eq!(json(&settings)["statusLine"]["stack_with_default"], true);
    let moved_env = Env {
        spyc: "/other/bin/spyc".to_string(),
        ..s.env.clone()
    };
    assert_eq!(
        status(AgentKind::Agy, &moved_env).unwrap().statusline,
        Some((Part::Outdated, settings.clone()))
    );
    let removed = remove(AgentKind::Agy, &s.env).unwrap();
    assert_eq!(removed.statusline, Some((Part::Absent, settings.clone())));

    // Existing user statusLine: wrapped verbatim without adding stack_with_default.
    let mine = r"'/opt/homebrew/bin/node' '/Users/me/.agy-powerline/statusline.js'";
    let original = serde_json::to_string_pretty(&serde_json::json!({
        "theme": "dark",
        "statusLine": { "type": "command", "command": mine }
    }))
    .unwrap()
        + "\n";
    s.put(&settings, &original);
    assert_eq!(
        status(AgentKind::Agy, &s.env).unwrap().statusline,
        Some((Part::Absent, settings.clone()))
    );
    let installed = install(AgentKind::Agy, &s.env).unwrap();
    assert_eq!(installed.hooks, Part::Current);
    assert_eq!(
        installed.statusline,
        Some((Part::Current, settings.clone()))
    );
    assert!(installed.notes.is_empty(), "{installed:?}");
    let v = json(&settings);
    assert!(v["statusLine"].get("stack_with_default").is_none());
    let command = v["statusLine"]["command"].as_str().unwrap().to_owned();
    assert!(command.contains("--statusline"), "{command}");
    assert_eq!(
        super::statusline::unwrap(&command),
        Some(super::statusline::Wrapped::Command(mine.to_owned()))
    );
    let after_remove = remove(AgentKind::Agy, &s.env).unwrap();
    assert_eq!(
        after_remove.statusline,
        Some((Part::Absent, settings.clone()))
    );
    assert_eq!(std::fs::read_to_string(&settings).unwrap(), original);
}

#[test]
fn agy_wiring_replaces_agys_empty_statusline_placeholder() {
    let s = Sandbox::new();
    let settings = s.home(".gemini/antigravity-cli/settings.json");
    let placeholder = serde_json::to_string_pretty(&serde_json::json!({
        "statusLine": { "type": "", "command": "", "enabled": true }
    }))
    .unwrap()
        + "\n";
    s.put(&settings, &placeholder);
    assert_eq!(
        status(AgentKind::Agy, &s.env).unwrap().statusline,
        Some((Part::Absent, settings.clone())),
        "agy's default empty placeholder must read as Absent, not Current"
    );
    let installed = install(AgentKind::Agy, &s.env).unwrap();
    assert_eq!(
        installed.statusline,
        Some((Part::Current, settings.clone()))
    );
    let v = json(&settings);
    assert_eq!(v["statusLine"]["type"], "command");
    assert_eq!(v["statusLine"]["enabled"], true);
    assert_eq!(v["statusLine"]["stack_with_default"], true);
    assert_eq!(
        super::statusline::unwrap(v["statusLine"]["command"].as_str().unwrap()),
        Some(super::statusline::Wrapped::Nothing)
    );

    // An explicit stack_with_default: false stays Current on later startup passes.
    let mut opted_out = v;
    opted_out["statusLine"]["stack_with_default"] = serde_json::json!(false);
    s.put(
        &settings,
        &(serde_json::to_string_pretty(&opted_out).unwrap() + "\n"),
    );
    assert_eq!(
        status(AgentKind::Agy, &s.env).unwrap().statusline,
        Some((Part::Current, settings))
    );
}

#[test]
fn agy_wiring_respects_disabled_statusline() {
    let s = Sandbox::new();
    let settings = s.home(".gemini/antigravity-cli/settings.json");
    let disabled = serde_json::to_string_pretty(&serde_json::json!({
        "statusLine": { "type": "", "command": "", "enabled": false }
    }))
    .unwrap()
        + "\n";
    s.put(&settings, &disabled);
    let st = status(AgentKind::Agy, &s.env).unwrap();
    assert!(
        matches!(st.statusline, Some((Part::Blocked(_), ref p)) if p == &settings),
        "{st:?}"
    );
    let installed = install(AgentKind::Agy, &s.env).unwrap();
    assert!(
        matches!(installed.statusline, Some((Part::Blocked(_), ref p)) if p == &settings),
        "{installed:?}"
    );
    assert_eq!(std::fs::read_to_string(&settings).unwrap(), disabled);
    let removed = remove(AgentKind::Agy, &s.env).unwrap();
    assert_eq!(removed.statusline, Some((Part::Absent, settings.clone())));
    assert_eq!(std::fs::read_to_string(&settings).unwrap(), disabled);

    // When spyc's wrapper is already installed and the user later flips
    // enabled: false, status warns via a note and remove still unwraps it.
    let mut active = json(&settings);
    active["statusLine"]["enabled"] = serde_json::json!(true);
    s.put(
        &settings,
        &(serde_json::to_string_pretty(&active).unwrap() + "\n"),
    );
    assert_eq!(
        install(AgentKind::Agy, &s.env).unwrap().statusline,
        Some((Part::Current, settings.clone()))
    );
    let mut later_disabled = json(&settings);
    later_disabled["statusLine"]["enabled"] = serde_json::json!(false);
    s.put(
        &settings,
        &(serde_json::to_string_pretty(&later_disabled).unwrap() + "\n"),
    );
    let st = status(AgentKind::Agy, &s.env).unwrap();
    assert_eq!(st.statusline, Some((Part::Current, settings.clone())));
    assert!(
        st.notes.iter().any(|n| n.contains("statusLine.enabled")),
        "{st:?}"
    );
    let after_remove = remove(AgentKind::Agy, &s.env).unwrap();
    assert_eq!(after_remove.statusline, Some((Part::Absent, settings)));
}

#[test]
fn agy_wiring_leaves_unparseable_settings_alone_as_refused() {
    let s = Sandbox::new();
    let settings = s.home(".gemini/antigravity-cli/settings.json");
    let broken = "{ \"statusLine\": ";
    s.put(&settings, broken);
    let st = install(AgentKind::Agy, &s.env).unwrap();
    assert_eq!(st.hooks, Part::Current);
    assert!(
        matches!(st.statusline, Some((Part::Refused(_), ref p)) if p == &settings),
        "{st:?}"
    );
    assert_eq!(std::fs::read_to_string(&settings).unwrap(), broken);
}
