//! A session a later spyc saved, as this build reads it (#1438): a value it
//! doesn't know degrades, and the session still loads, since `spyc -r` and a
//! jarred spyc's own restore skip a file that fails to parse.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::{Value, json};

use super::{AgentKind, Manifest, SavedProgramState, SavedTab, load_manifests_in};
use crate::config::AgentHudMode;
use crate::state::scope_registry::{ScopeClaim, ScopeIntent};

/// A value no spyc has written.
const LATER: &str = "a-later-value";

/// A session of one project holding a claude tab, with a HUD choice and a
/// merge claim, as JSON.
fn saved() -> Value {
    let tab: SavedTab = serde_json::from_value(json!({
        "command": "claude", "label": "claude", "cwd": "/w",
        "agent_kind": "claude", "agent_hint": "claude"
    }))
    .expect("a tab");
    let mut m = Manifest::one_project(1_700_000_000_000, 100, "CUMIN_TEST", "/w", vec![tab]);
    m.projects[0].agent_hud = Some(AgentHudMode::Full);
    m.scope_claims.push(ScopeClaim {
        id: 1,
        owner: "owner-1".into(),
        owner_label: "claude".into(),
        paths: vec!["src/*.rs".into()],
        intent: ScopeIntent::Merging,
        pr: None,
        note: None,
        claimed_at_secs: 100,
    });
    serde_json::to_value(&m).expect("a manifest serializes")
}

/// The sessions `spyc -r` finds in a directory holding `file` alone.
fn loaded(file: &Value) -> Vec<Manifest> {
    let dir = tempfile::tempdir().expect("a temp dir");
    std::fs::write(dir.path().join("1700000000000.json"), file.to_string()).expect("written");
    load_manifests_in(dir.path())
}

/// The one session `file` holds, once the same file with the value this
/// build knows is seen to load.
fn the_session(file: &Value, what: &str) -> Manifest {
    assert_eq!(loaded(&saved()).len(), 1, "premise: the session loads");
    let mut found = loaded(file);
    assert_eq!(found.len(), 1, "the session was lost to {what}");
    found.remove(0)
}

/// A HUD mode this build doesn't know reads as none, which leaves the config
/// file's preference, and the session loads.
#[test]
fn an_unknown_hud_mode_reads_as_none_and_the_session_loads() {
    let mut file = saved();
    file["projects"][0]["agent_hud"] = json!(LATER);
    let session = the_session(&file, "an unknown HUD mode");
    assert_eq!(session.projects[0].agent_hud, None);
}

/// A project's remote hosts are read back, less any that names none. A session
/// without them has none, one with something else there still loads, and a 3.0
/// spyc reads the project they are saved in.
#[test]
fn a_projects_remote_hosts_cost_no_session() {
    let hosts = |file: &Value| {
        the_session(file, "its remote hosts").projects[0]
            .remote_hosts
            .clone()
    };
    let mut file = saved();
    assert!(file["projects"][0].get("remote_hosts").is_none());
    assert_eq!(hosts(&file), [""; 0]);
    file["projects"][0]["remote_hosts"] = json!(["box", 3, "a b", "", "gpu"]);
    assert_eq!(hosts(&file), ["box", "gpu"]);
    let old: super::frozen_v3::SavedProject =
        serde_json::from_value(file["projects"][0].clone()).expect("a 3.0 spyc reads it");
    assert_eq!(old.tabs.len(), 1);
    for odd in [json!("box"), json!({"box": 1}), json!(null)] {
        file["projects"][0]["remote_hosts"] = odd;
        assert_eq!(hosts(&file), [""; 0]);
    }
}

/// The same in a version 1 session, whose one project is flat.
#[test]
fn an_unknown_hud_mode_in_a_version_1_session_reads_as_none() {
    let v1 = json!({
        "id": 1, "saved_at": "", "epoch_secs": 100, "cwd": "/w", "tabs": [],
        "active_tab": 0, "pane_height_pct": 30, "pane_focused": false,
        "agent_hud": "full"
    });
    assert_eq!(
        loaded(&v1).first().map(|m| m.projects[0].agent_hud),
        Some(Some(AgentHudMode::Full)),
        "premise: a version 1 session with a known mode loads"
    );
    let mut file = v1;
    file["agent_hud"] = json!(LATER);
    let found = loaded(&file);
    assert_eq!(
        found.len(),
        1,
        "the session was lost to an unknown HUD mode"
    );
    assert_eq!(found[0].projects[0].agent_hud, None);
}

/// A scope intent this build doesn't know works as `editing`, which blocks
/// no one, shows as `unknown`, and the session loads with the claim.
#[test]
fn an_unknown_scope_intent_reads_as_editing_and_the_session_loads() {
    let mut file = saved();
    file["scope_claims"][0]["intent"] = json!(LATER);
    let session = the_session(&file, "an unknown scope intent");
    assert_eq!(session.scope_claims.len(), 1, "the claim was dropped");
    assert_eq!(session.scope_claims[0].intent.as_str(), "unknown");
}

/// A scope intent this build doesn't know is saved again as it was read, so
/// the later spyc that wrote it gets its own value back.
#[test]
fn an_unknown_scope_intent_is_saved_again_as_read() {
    let mut file = saved();
    file["scope_claims"][0]["intent"] = json!(LATER);
    let session = the_session(&file, "an unknown scope intent");
    let written = serde_json::to_value(&session).expect("a manifest serializes");
    assert_eq!(written["scope_claims"][0]["intent"], json!(LATER));
}

/// An agent this build doesn't know reads as `other`, a tab restored without
/// resuming its agent, whether it is the tab's kind or its `[[pane.tab]]`
/// hint, and the session loads.
#[test]
fn an_unknown_agent_reads_as_other_and_the_session_loads() {
    for field in ["agent_kind", "agent_hint"] {
        let mut file = saved();
        file["projects"][0]["tabs"][0][field] = json!(LATER);
        let session = the_session(&file, &format!("an unknown {field}"));
        let tab = &session.projects[0].tabs[0];
        let read = if field == "agent_kind" {
            Some(tab.agent_kind)
        } else {
            tab.agent_hint
        };
        assert_eq!(read, Some(AgentKind::Other), "{field}");
    }
}

/// What a tab's save knew of its program, a state this build doesn't know,
/// reads as `running`: a restore looks for the program the save names, and
/// with none named refuses to start the tab. The session loads.
#[test]
fn an_unknown_program_state_reads_as_running_and_the_session_loads() {
    let mut file = saved();
    file["projects"][0]["tabs"][0]["program_state"] = json!("ended");
    let known = the_session(&file, "a known program state");
    assert_eq!(
        known.projects[0].tabs[0].program_state,
        SavedProgramState::Ended,
        "premise: a known program state reads as itself"
    );
    file["projects"][0]["tabs"][0]["program_state"] = json!(LATER);
    let session = the_session(&file, "an unknown program state");
    assert_eq!(
        session.projects[0].tabs[0].program_state,
        SavedProgramState::Running
    );
}

/// A vim mode this build doesn't know, or a record of another shape, is not
/// known, and the session loads.
#[test]
fn an_unknown_vim_mode_reads_as_not_known_and_the_session_loads() {
    use crate::agent::claude_statusline::VimMode;
    use crate::state::sessions::SavedVim;
    let vim = |value: serde_json::Value| {
        let mut file = saved();
        file["projects"][0]["tabs"][0]["vim"] = value;
        the_session(&file, "a vim prompt").projects[0].tabs[0].vim
    };
    let known = SavedVim {
        mode: Some(VimMode::VisualLine),
        turn_open: true,
    };
    assert_eq!(
        vim(json!({"mode": "VISUAL LINE", "turn_open": true})),
        Some(known),
        "premise: a known mode reads as itself"
    );
    let unknown = SavedVim {
        mode: None,
        ..known
    };
    let later = json!({"mode": LATER, "turn_open": true, "more": 1});
    assert_eq!(vim(later), Some(unknown));
    let mistyped = json!({"mode": 7, "turn_open": "yes"});
    assert_eq!(vim(mistyped), Some(SavedVim::default()));
    for shape in [json!(null), json!("NORMAL"), json!(7)] {
        assert_eq!(vim(shape.clone()), None, "{shape}");
    }
}

/// The files that define the types a manifest holds. A type the walk meets
/// in none of them, and not in [`LEAVES`], fails it: its file goes here.
const FILES: &[&str] = &[
    "src/state/sessions/manifest.rs",
    "src/state/sessions/mod.rs",
    "src/state/sessions/program_state.rs",
    "src/state/sessions/remote.rs",
    "src/state/sessions/vim.rs",
    "src/agent/claude_statusline.rs",
    "src/state/scope_registry.rs",
    "src/config/agent_hud.rs",
    "src/project_id.rs",
    "src/proc_group/exact.rs",
    "src/proc_group/table.rs",
];

/// What a leaf type can hold, as the place rule reads it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Leaf {
    /// A path, or a jar's socket as text or bytes: a field holding one,
    /// directly or through another type, may hold a jar's socket.
    MayHoldAPath,
    /// No path: a flag, a number, an id, or a wrapper whose type arguments
    /// the walk reads as types of their own.
    HoldsNoPath,
}

use Leaf::{HoldsNoPath, MayHoldAPath};

/// Types from outside spyc that a manifest holds, none of them an enum of
/// values a later spyc may add to, each with whether it can hold a path, or
/// a jar's socket as text or bytes, and why. This table is where that
/// decision is made, and the one place: [`path_types`] is read from it. A
/// leaf the walk meets fails it until it is here, and an entry without a
/// decision doesn't compile. No test checks a decision itself, so a
/// reviewer reads each one: a type that can hold a path decided as one that
/// can't is the one way a socket's field gets past [`jar_socket_places`].
const LEAVES: &[(&str, Leaf, &str)] = &[
    ("PathBuf", MayHoldAPath, "a path"),
    ("Path", MayHoldAPath, "a path, boxed or borrowed"),
    ("OsString", MayHoldAPath, "a path's bytes"),
    ("OsStr", MayHoldAPath, "a path's bytes, boxed or borrowed"),
    (
        "String",
        MayHoldAPath,
        "text: version 3 saved every path as text",
    ),
    ("str", MayHoldAPath, "text, boxed or borrowed"),
    (
        "char",
        MayHoldAPath,
        "a character: text can be saved as a list of them",
    ),
    (
        "u8",
        MayHoldAPath,
        "a byte: a path can be saved as a list of them, as `jar_socket_bytes` is",
    ),
    ("bool", HoldsNoPath, "a flag"),
    ("u16", HoldsNoPath, "a number"),
    ("u32", HoldsNoPath, "a number"),
    ("u64", HoldsNoPath, "a number"),
    ("usize", HoldsNoPath, "a number"),
    ("Uuid", HoldsNoPath, "an id, parsed as 128 bits"),
    ("Option", HoldsNoPath, "the walk reads what it holds"),
    ("Vec", HoldsNoPath, "the walk reads what it holds"),
    ("BTreeMap", HoldsNoPath, "the walk reads what it holds"),
];

/// Whether an enum's own `Deserialize` reads a value this build doesn't know.
type ReadsLater = fn() -> bool;

/// The enums whose own `Deserialize` reads a value this build doesn't know,
/// so every field holding one does, each with that check.
const TOLERANT_TYPES: &[(&str, ReadsLater)] = &[
    ("AgentKind", agent_kind_reads_a_later_value),
    ("ScopeIntent", scope_intent_reads_a_later_value),
    ("SavedProgramState", program_state_reads_a_later_value),
];

fn agent_kind_reads_a_later_value() -> bool {
    serde_json::from_value::<AgentKind>(json!(LATER)).is_ok_and(|kind| kind == AgentKind::Other)
}

fn program_state_reads_a_later_value() -> bool {
    serde_json::from_value::<SavedProgramState>(json!(LATER))
        .is_ok_and(|state| state == SavedProgramState::Running)
}

fn scope_intent_reads_a_later_value() -> bool {
    serde_json::from_value::<ScopeIntent>(json!(LATER))
        .is_ok_and(|intent| intent == ScopeIntent::Unknown(LATER.into()))
}

/// The enums strict as a type (`AgentHudMode`: the config file's typo is an
/// error; `VimMode`), each with the reader that degrades a value this build doesn't
/// know. Every field a manifest holds one in names that reader as its
/// `deserialize_with`.
const FIELD_READERS: &[(&str, &str)] = &[
    ("AgentHudMode", "known_hud_mode"),
    ("VimMode", "known_vim_mode"),
];

/// Each enum a manifest reaches, with the test that a value of it this
/// build doesn't know reads, degraded, and the session loads.
const PROBES: &[(&str, fn())] = &[
    (
        "AgentKind",
        an_unknown_agent_reads_as_other_and_the_session_loads,
    ),
    (
        "AgentHudMode",
        an_unknown_hud_mode_reads_as_none_and_the_session_loads,
    ),
    (
        "ScopeIntent",
        an_unknown_scope_intent_reads_as_editing_and_the_session_loads,
    ),
    (
        "SavedProgramState",
        an_unknown_program_state_reads_as_running_and_the_session_loads,
    ),
    (
        "VimMode",
        an_unknown_vim_mode_reads_as_not_known_and_the_session_loads,
    ),
];

/// Whether `attrs` hold `#[cfg(test)]`.
fn test_only(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|a| {
        a.path().is_ident("cfg") && a.parse_args::<syn::Ident>().is_ok_and(|i| i == "test")
    })
}

/// The structs and enums [`FILES`] define outside their tests, by name.
fn defined() -> BTreeMap<String, syn::Item> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut found = BTreeMap::new();
    for file in FILES {
        let src = std::fs::read_to_string(root.join(file)).expect("a file of FILES");
        let parsed = syn::parse_file(&src).expect("a file of FILES parses");
        for item in parsed.items {
            let (name, attrs) = match &item {
                syn::Item::Struct(s) => (s.ident.to_string(), &s.attrs),
                syn::Item::Enum(e) => (e.ident.to_string(), &e.attrs),
                _ => continue,
            };
            if test_only(attrs) {
                continue;
            }
            let again = found.insert(name.clone(), item);
            assert!(again.is_none(), "two types named {name} in FILES");
        }
    }
    found
}

/// The last segment's name of each type path in `ty`, a field of `owner`,
/// its type arguments' included.
fn names_in(owner: &str, ty: &syn::Type, out: &mut Vec<String>) {
    let syn::Type::Path(path) = ty else {
        panic!("a field of {owner} has a type of a shape the walk doesn't read: read it here");
    };
    let last = path
        .path
        .segments
        .last()
        .expect("a type path has a segment");
    out.push(last.ident.to_string());
    if let syn::PathArguments::AngleBracketed(args) = &last.arguments {
        for arg in &args.args {
            if let syn::GenericArgument::Type(ty) = arg {
                names_in(owner, ty, out);
            }
        }
    }
}

/// One field the walk met: the type it is in, its name (its position, in a
/// tuple), the types its type names, the reader its serde attribute names,
/// and its serde attributes' text. Copied out of the parsed field:
/// `syn::Field` is `Clone` only with syn's `clone-impls` feature, which the
/// macOS build doesn't turn on.
pub(super) struct Walked {
    pub(super) owner: String,
    /// The variant it is in, for a field of an enum.
    variant: Option<String>,
    pub(super) name: String,
    pub(super) holds: Vec<String>,
    reader: Option<String>,
    pub(super) serde: String,
}

/// What a walk of the types a manifest holds found.
pub(super) struct Walk {
    /// Every type walked, outside spyc's included.
    types: BTreeSet<String>,
    pub(super) structs: BTreeSet<String>,
    enums: BTreeSet<String>,
    /// Every field of every struct and enum variant walked.
    pub(super) fields: Vec<Walked>,
}

/// The types of spyc's that `from` hold, of any version this build reads,
/// found by walking the types of their fields.
pub(super) fn walk(from: &[&str]) -> Walk {
    let defined = defined();
    let mut walk = Walk {
        types: BTreeSet::new(),
        structs: BTreeSet::new(),
        enums: BTreeSet::new(),
        fields: Vec::new(),
    };
    let mut todo: Vec<String> = from.iter().map(|name| (*name).to_string()).collect();
    while let Some(name) = todo.pop() {
        if !walk.types.insert(name.clone()) {
            continue;
        }
        let fields: Vec<(Option<String>, usize, &syn::Field)> = match defined.get(&name) {
            Some(syn::Item::Struct(s)) => {
                walk.structs.insert(name.clone());
                (s.fields.iter().enumerate())
                    .map(|(at, field)| (None, at, field))
                    .collect()
            }
            Some(syn::Item::Enum(e)) => {
                walk.enums.insert(name.clone());
                (e.variants.iter())
                    .flat_map(|v| {
                        let variant = v.ident.to_string();
                        (v.fields.iter().enumerate())
                            .map(move |(at, field)| (Some(variant.clone()), at, field))
                    })
                    .collect()
            }
            Some(_) => unreachable!("defined() holds structs and enums"),
            None => {
                assert!(
                    LEAVES.iter().any(|(leaf, _, _)| *leaf == name),
                    "a manifest holds {name}, which no file of FILES defines: add its file"
                );
                continue;
            }
        };
        for (variant, at, field) in fields {
            names_in(&name, &field.ty, &mut todo);
            let mut holds = Vec::new();
            names_in(&name, &field.ty, &mut holds);
            walk.fields.push(Walked {
                owner: name.clone(),
                variant,
                name: field
                    .ident
                    .as_ref()
                    .map_or_else(|| at.to_string(), ToString::to_string),
                holds,
                reader: reader_of(field),
                serde: serde_text(field),
            });
        }
    }
    walk
}

/// The text inside a field's `#[serde(…)]` attributes.
fn serde_text(field: &syn::Field) -> String {
    (field.attrs.iter())
        .filter(|a| a.path().is_ident("serde"))
        .filter_map(|a| a.meta.require_list().ok())
        .map(|list| list.tokens.to_string())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The leaf types [`LEAVES`] decides may hold a path.
fn path_types() -> BTreeSet<&'static str> {
    (LEAVES.iter())
        .filter(|(_, leaf, _)| *leaf == MayHoldAPath)
        .map(|(name, _, _)| *name)
        .collect()
}

/// The fields of the types a manifest holds, as [`place_of`] names them,
/// that hold a type that may hold a path but hold no jar's socket, each
/// with what it holds.
const NOT_SOCKETS: &[(&str, &str)] = &[
    ("Manifest.name", "the session's name, `:name`'s spice pair"),
    ("Manifest.saved_at", "when the session was saved, as text"),
    ("ManifestV1.cwd", "the version 1 session's directory"),
    ("ManifestV1.name", "the version 1 session's name"),
    (
        "ManifestV1.project_home",
        "the version 1 session's `PROJECT_HOME`",
    ),
    (
        "ManifestV1.saved_at",
        "when the version 1 session was saved, as text",
    ),
    ("SavedColumn.cursor", "the file under a column's cursor"),
    ("SavedColumn.filter", "a column's `=` filter"),
    ("SavedColumn.picks", "a column's picked files"),
    (
        "SavedLive.blocked_on",
        "what the agent last said it is blocked on",
    ),
    ("SavedLive.note", "the note of the agent's last report"),
    ("SavedLive.status", "the agent's last reported state"),
    (
        "SavedProject.env",
        "`:setenv -p`'s variables, which no restore takes a jar from",
    ),
    ("SavedProject.home", "the project's `PROJECT_HOME`"),
    ("SavedProject.label", "the project's label"),
    ("SavedProject.left_cwd", "column `a`'s directory"),
    (
        "SavedProject.remote_hosts",
        "the names of the hosts on the project's list",
    ),
    (
        "SavedProject.start_dir",
        "the directory the project opened in",
    ),
    (
        "SavedRemote.host",
        "the host's name, as `[remote.hosts]` names it",
    ),
    ("SavedRemote.instance", "the far jar's instance id"),
    ("SavedTab.agent_session_id", "the agent's resume token"),
    ("SavedTab.agent_session_name", "the agent's session name"),
    (
        "SavedTab.claim_owner",
        "the key the tab's scope claims are restored onto",
    ),
    ("SavedTab.claude_home", "the tab's Claude Code home"),
    ("SavedTab.codex_home", "the tab's `CODEX_HOME`"),
    (
        "SavedTab.command",
        "the tab's command line, which a restore runs again",
    ),
    (
        "SavedTab.copy_of",
        "the host a copied session's tab may still run on",
    ),
    ("SavedTab.cwd", "the directory the tab's program starts in"),
    ("SavedTab.label", "the tab's label"),
    ("SavedTab.pane_id", "the tab's `SPYC_PANE_ID`"),
    ("SavedTask.cmd_display", "the task's command, as shown"),
    ("SavedTask.title", "the task's title"),
    ("SavedVsplit.preview_path", "the file the split previews"),
    ("SavedVsplit.right_cwd", "column `b`'s directory"),
    ("ScopeClaim.note", "a scope claim's note"),
    ("ScopeClaim.owner", "the key of the tab holding the claim"),
    ("ScopeClaim.owner_label", "that tab's label"),
    ("ScopeClaim.paths", "the files and globs the claim covers"),
    ("ScopeClaim.pr", "the pull request the claim is for"),
    ("ScopeIntent::Unknown.0", "an intent a later spyc saved"),
    ("Table.host", "the host's name, to show"),
    ("Table.place", "the machine's id"),
];

/// The fields that hold a jar's socket on another host, each with why no
/// sweep here reads it: the jars there are that host's, and this machine's
/// sweep reads its own directories alone. A field named here that the walk
/// doesn't find fails [`jar_socket_places`].
const FAR_SOCKETS: &[(&str, &str)] = &[(
    "SavedRemote.socket",
    "a remote tab's jar's socket on its host (#2182), reached through a forward",
)];

/// A walked field as `Type.field`, or `Enum::Variant.field` for a field of
/// an enum's variant, so one name names one field.
fn place_of(walked: &Walked) -> String {
    match &walked.variant {
        Some(variant) => format!("{}::{variant}.{}", walked.owner, walked.name),
        None => format!("{}.{}", walked.owner, walked.name),
    }
}

/// Whether a walked field's type names a leaf [`LEAVES`] decides may hold a
/// path: a path, text or bytes.
fn holds_a_path(walked: &Walked) -> bool {
    let paths = path_types();
    walked.holds.iter().any(|h| paths.contains(h.as_str()))
}

/// Whether a walked field's name or serde attribute names a socket, in any
/// case.
fn names_a_socket(walked: &Walked) -> bool {
    walked.name.to_lowercase().contains("socket") || walked.serde.to_lowercase().contains("socket")
}

/// Whether a walked field holds a jar's socket on this machine: its name or
/// serde attribute names a socket, or it may hold a path and [`NOT_SOCKETS`]
/// doesn't name it; never one [`FAR_SOCKETS`] names.
fn is_a_socket(walked: &Walked) -> bool {
    let listed = NOT_SOCKETS
        .iter()
        .any(|(field, _)| *field == place_of(walked));
    let far = FAR_SOCKETS
        .iter()
        .any(|(field, _)| *field == place_of(walked));
    !far && (names_a_socket(walked) || (holds_a_path(walked) && !listed))
}

/// Where a saved session of any version this build reads may hold a jar's
/// socket, as [`place_of`] names a field. A place starts from a field's
/// type, not its name: each field of a type a manifest holds whose type
/// names a leaf [`LEAVES`] decides may hold a path (a path, text or bytes,
/// directly or through `Option`, `Vec`, a map or a newtype) and that
/// [`NOT_SOCKETS`] doesn't name, and each field whose name or serde
/// attribute names a socket in any case. Then each field whose type names a
/// type holding a place, to a fixed point. Found by the walk from
/// `Manifest` and `ManifestV1`, so a field reads as the compiler reads it,
/// however rustfmt lays it out, an enum's variants are read as a struct's
/// fields, and an alias, a `Box` or a leaf [`LEAVES`] doesn't decide fails
/// the walk. It fails closed: when [`LEAVES`] decides a type twice, two
/// fields share a name, the walk finds no field that may hold a path, or
/// [`NOT_SOCKETS`] names a field that holds none (#1934).
pub fn jar_socket_places() -> BTreeSet<String> {
    let mut decided = BTreeSet::new();
    let twice: Vec<&str> = (LEAVES.iter())
        .map(|(name, _, _)| *name)
        .filter(|name| !decided.insert(*name))
        .collect();
    assert!(
        twice.is_empty(),
        "LEAVES decides these more than once: {twice:?}"
    );
    let walk = walk(&["Manifest", "ManifestV1"]);
    let mut named = BTreeSet::new();
    let shared: Vec<String> = (walk.fields.iter())
        .map(place_of)
        .filter(|place| !named.insert(place.clone()))
        .collect();
    assert!(
        shared.is_empty(),
        "fields that share a name, so one NOT_SOCKETS entry would cover each: {shared:?}"
    );
    let paths: BTreeSet<String> = (walk.fields.iter())
        .filter(|walked| holds_a_path(walked))
        .map(place_of)
        .collect();
    assert!(
        !paths.is_empty(),
        "premise: the walk finds the fields that may hold a path: types {:?}",
        walk.types
    );
    let gone: Vec<&str> = (NOT_SOCKETS.iter())
        .map(|(field, _)| *field)
        .filter(|field| !paths.contains(*field))
        .collect();
    assert!(
        gone.is_empty(),
        "NOT_SOCKETS names fields that hold nothing that may hold a path: {gone:?}"
    );
    let far_gone: Vec<&str> = (FAR_SOCKETS.iter())
        .map(|(field, _)| *field)
        .filter(|field| !paths.contains(*field))
        .collect();
    assert!(
        far_gone.is_empty(),
        "FAR_SOCKETS names fields that hold nothing that may hold a path: {far_gone:?}"
    );
    let sockets: Vec<&Walked> = (walk.fields.iter())
        .filter(|walked| is_a_socket(walked))
        .collect();
    let mut holders: BTreeSet<String> = sockets.iter().map(|w| w.owner.clone()).collect();
    let mut places: BTreeSet<String> = sockets.into_iter().map(place_of).collect();
    loop {
        let mut grew = false;
        for walked in &walk.fields {
            if walked.holds.iter().any(|name| holders.contains(name))
                && places.insert(place_of(walked))
            {
                holders.insert(walked.owner.clone());
                grew = true;
            }
        }
        if !grew {
            return places;
        }
    }
}

/// The function a field's `#[serde(deserialize_with = "…")]` names, if any.
fn reader_of(field: &syn::Field) -> Option<String> {
    let mut reader = None;
    for attr in field.attrs.iter().filter(|a| a.path().is_ident("serde")) {
        attr.parse_nested_meta(|meta| {
            if meta.input.peek(syn::Token![=]) {
                let value: syn::LitStr = meta.value()?.parse()?;
                if meta.path.is_ident("deserialize_with") {
                    reader = Some(value.value());
                }
            }
            Ok(())
        })
        .expect("a serde attribute of a manifest's field parses");
    }
    reader
}

/// #1449's pin for #1438: every enum a manifest holds reads a value this
/// build doesn't know, in every field that holds it, so a later spyc that
/// adds one loses no session here. A new enum in a manifest fails this until
/// it has a tolerant read, in [`TOLERANT_TYPES`] or [`FIELD_READERS`], and a
/// probe in [`PROBES`]; a new field holding an enum of [`FIELD_READERS`]
/// fails it until the field reads through that enum's reader.
#[test]
fn every_enum_a_manifest_holds_reads_an_unknown_value() {
    let walk = walk(&["Manifest", "ManifestV1"]);
    let enums = &walk.enums;
    assert!(
        walk.types.len() >= 12 && enums.contains("AgentKind"),
        "premise: the walk reaches the manifest's types: {:?}, enums {enums:?}",
        walk.types
    );
    let tolerant: BTreeSet<String> = (TOLERANT_TYPES.iter().map(|(name, _)| *name))
        .chain(FIELD_READERS.iter().map(|(name, _)| *name))
        .map(String::from)
        .collect();
    assert_eq!(
        enums, &tolerant,
        "the enums a manifest holds and the ones with a tolerant read differ: each \
         needs a read that degrades a value it doesn't know, in TOLERANT_TYPES or FIELD_READERS"
    );
    for (name, reads) in TOLERANT_TYPES {
        assert!(
            reads(),
            "{name} doesn't read a value this build doesn't know"
        );
    }
    let mut checked = 0;
    let mut unread = Vec::new();
    for walked in &walk.fields {
        for (strict, reader) in FIELD_READERS {
            if !walked.holds.iter().any(|name| name == strict) {
                continue;
            }
            checked += 1;
            if walked.reader.as_deref() != Some(*reader) {
                unread.push(format!("{}.{} ({strict})", walked.owner, walked.name));
            }
        }
    }
    assert!(
        checked >= 2,
        "premise: the fields holding a strict enum are found (SavedProject's and the \
         version 1 form's agent_hud): {checked}"
    );
    assert!(
        unread.is_empty(),
        "fields holding an enum strict as a type that don't read through the reader \
         FIELD_READERS names for it, so an unknown value loses the session: {unread:?}"
    );
    let probed: BTreeSet<String> = PROBES.iter().map(|(name, _)| (*name).to_string()).collect();
    assert_eq!(
        enums, &probed,
        "the enums a manifest holds and the ones probed differ: each needs a probe here"
    );
    for (_, probe) in PROBES {
        probe();
    }
}

/// Whether `attrs` hold `#[serde(deny_unknown_fields)]`.
fn refuses_unknown_fields(attrs: &[syn::Attribute]) -> bool {
    attrs
        .iter()
        .filter(|a| a.path().is_ident("serde"))
        .any(|a| {
            a.meta.require_list().is_ok_and(|list| {
                list.tokens
                    .to_string()
                    .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                    .any(|word| word == "deny_unknown_fields")
            })
        })
}

/// #1438: no type a manifest holds refuses a field it doesn't know, so a
/// field a later spyc adds is dropped on reading and loses no session here.
#[test]
fn no_type_a_manifest_holds_refuses_a_field_it_doesnt_know() {
    let walk = walk(&["Manifest", "ManifestV1"]);
    assert!(
        walk.structs.len() >= 13,
        "premise: the walk reaches the manifest's structs: {:?}",
        walk.structs
    );
    let defined = defined();
    let refusing: Vec<&String> = walk
        .structs
        .iter()
        .chain(&walk.enums)
        .filter(|name| match defined.get(*name) {
            Some(syn::Item::Struct(s)) => refuses_unknown_fields(&s.attrs),
            Some(syn::Item::Enum(e)) => refuses_unknown_fields(&e.attrs),
            _ => false,
        })
        .collect();
    assert!(
        refusing.is_empty(),
        "types a manifest holds that refuse a field they don't know, so a later \
         spyc's new field loses the session: {refusing:?}"
    );
}

/// What a reader of the same version that drops a field runs, given the
/// file: a field it doesn't know, it drops.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Loss {
    /// The same programs: what differs is the view, a label, or bookkeeping
    /// that errs toward starting nothing.
    Same,
    /// Other programs: one started afresh beside the jar or program that
    /// runs it, one left out, or one started with another command,
    /// directory, environment or conversation. Such a field comes with a
    /// `MANIFEST_VERSION` an older reader skips.
    Runs,
}

use Loss::{Runs, Same};

/// Each field of each struct a manifest holds as version 3 has them, with
/// what losing it does.
const AT_3: &[(&str, &[(&str, Loss)])] = &[
    (
        "Manifest",
        &[
            // Which reader reads the file at all.
            ("version", Runs),
            ("id", Same),
            ("epoch_secs", Same),
            ("saved_at", Same),
            // Names the session's jar, whose lock says whether its spyc runs.
            ("name", Runs),
            // Whether the spyc that saved it runs, so a restore would put a
            // second one on its tabs.
            ("pid", Runs),
            ("process_started", Runs),
            // Without it the seconds decide, as before #1708; a pid reused
            // within them is taken for the spyc, and the session is left.
            ("process_exact", Same),
            // Where the spyc that saved it ran (#1848): without it a session
            // another machine runs is judged by a pid that names nothing here,
            // taken for gone, and restored with no question. It came after
            // version 3 reached main, before any release read version 3.
            ("process_table", Runs),
            ("active_project", Same),
            ("projects", Runs),
            ("scope_claims", Same),
            ("closed_projects", Same),
            // Each task's jar, taken back (#1349).
            ("tasks", Runs),
        ],
    ),
    (
        "SavedTab",
        &[
            ("command", Runs),
            ("label", Same),
            ("cwd", Runs),
            // Which agent, so which resume.
            ("agent_kind", Runs),
            ("agent_session_id", Runs),
            ("agent_session_name", Same),
            // `CODEX_HOME` for the tab's codex, and whether it opens at all.
            ("codex_home", Runs),
            ("codex_home_unresolved", Runs),
            // Where spyc reads the tab's Claude Code home; the restore's
            // resume looks in spyc's own.
            ("claude_home", Same),
            ("claim_owner", Same),
            ("pane_id", Same),
            // A wrapper relaunched as written.
            ("agent_hint", Runs),
            // A record no restore opens.
            ("unopened", Runs),
            // The jar a restore takes back, never one started afresh (#1349).
            ("jar_socket", Runs),
            // The jar's process, which holds a jar whose files are gone
            // (#1647), and the program's, which holds what outlived a lost
            // jar (#1654): without them a restore starts the program again
            // beside it. Both came after version 3 reached main, before any
            // release read version 3.
            ("jar_process", Runs),
            ("jar_program", Runs),
            // What the save knew of its program (#1869): without it a save
            // taken mid-start reads as one written before spyc saved it,
            // naming the program that start replaced, and a restore starts a
            // copy beside the start's. It came after version 3 reached main,
            // before any release read version 3.
            ("program_state", Runs),
            ("live", Same),
            // A tab a copy of a session saved elsewhere left unstarted (#1848):
            // a reader without it starts the program that may still run on
            // that host, and its next save writes the record without it. It
            // came after version 3 reached main, before any release read
            // version 3.
            ("copy_of", Runs),
            // A tab whose command spyc built itself, which a copy starts
            // fresh (#1848). Losing it changes only convenience: a reader
            // without it holds that tab in a copy, as an older file's tabs are
            // held, until `^a R` starts it, and starts nothing the record
            // would hold. It came after version 3 reached main, before any
            // release read version 3.
            ("built_by_spyc", Same),
        ],
    ),
    (
        "SavedProject",
        &[
            ("id", Same),
            // Where a tab whose own directory has gone starts.
            ("home", Runs),
            ("label", Same),
            ("start_dir", Runs),
            ("left_cwd", Same),
            ("vsplit", Same),
            ("left_column", Same),
            ("pane_height_pct", Same),
            ("pane_focused", Same),
            ("tabs", Runs),
            ("active_tab", Same),
            ("agent_hud", Same),
            // `:setenv -p`, in each program's environment.
            ("env", Runs),
        ],
    ),
    // A closed project is reopened by the person, its programs started then.
    ("ClosedProject", &[("closed_secs", Same), ("project", Same)]),
    (
        "SavedTask",
        &[("title", Same), ("cmd_display", Same), ("jar_socket", Runs)],
    ),
    // An exact start (#1708): without it the seconds decide, erring toward
    // holding what may still run.
    (
        "ProcessExact",
        &[("boot_id", Same), ("start_ticks", Same), ("start_us", Same)],
    ),
    (
        "Exact",
        &[("boot_id", Same), ("start_ticks", Same), ("start_us", Same)],
    ),
    // Without the boot, the record reads as an older spyc's, judged by its
    // pid. Without the pid namespace or the machine, the record reads as
    // another table's, held; the host only names it.
    (
        "Table",
        &[
            ("boot", Runs),
            ("pid_ns", Same),
            ("place", Same),
            ("host", Same),
        ],
    ),
    (
        "JarProcess",
        &[("pid", Runs), ("started", Runs), ("exact", Same)],
    ),
    (
        "SavedLive",
        &[
            ("status", Same),
            ("note", Same),
            ("blocked_on", Same),
            ("left_ms", Same),
        ],
    ),
    (
        "SavedVsplit",
        &[
            ("width_pct", Same),
            ("full_height", Same),
            ("focus_right", Same),
            ("preview_path", Same),
            ("right_cwd", Same),
            ("right_column", Same),
        ],
    ),
    (
        "SavedColumn",
        &[("cursor", Same), ("picks", Same), ("filter", Same)],
    ),
    // Advisory: a claim blocks a wait, never a program.
    (
        "ScopeClaim",
        &[
            ("id", Same),
            ("owner", Same),
            ("owner_label", Same),
            ("paths", Same),
            ("intent", Same),
            ("pr", Same),
            ("note", Same),
            ("claimed_at_secs", Same),
        ],
    ),
    ("ProjectId", &[("0", Same)]),
];

/// Each field added to a struct a manifest holds since version 3, as
/// `Struct.field`, with what losing it does and the `MANIFEST_VERSION` it
/// came with. One whose loss [`Runs`] other programs came with a version past
/// 3, so an older reader skips the file, as #1349 did for `jar_socket` and
/// `tasks`.
const ADDED_SINCE_3: &[(&str, Loss, u32)] = &[
    // A tab on another host (#2182). A reader without it reads `copy_of`, set
    // to the host in the same save, and leaves the tab unstarted
    // (`app::remote_tabs::saved_copy_of`).
    ("SavedTab.remote", Same, 3),
    ("SavedRemote.host", Same, 3),
    ("SavedRemote.instance", Same, 3),
    ("SavedRemote.socket", Same, 3),
    // The `Esc` guard's: without it every `Esc` goes through until Claude's next
    // status line.
    ("SavedTab.vim", Same, 3),
    ("SavedVim.mode", Same, 3),
    ("SavedVim.turn_open", Same, 3),
    // The hosts `Space h` lists as the project's: nothing starts by them.
    ("SavedProject.remote_hosts", Same, 3),
];

/// An unknown field is dropped (#1438, #1449), so each field of each struct a
/// manifest holds, found by the walk from `Manifest`, is listed with whether
/// its loss changes what runs, and one added anywhere fails this until it is
/// listed in [`ADDED_SINCE_3`].
#[test]
fn every_manifest_field_has_a_decision_on_the_version() {
    let walk = walk(&["Manifest"]);
    let actual: BTreeSet<String> = (walk.fields.iter())
        .filter(|walked| walk.structs.contains(&walked.owner))
        .map(|walked| format!("{}.{}", walked.owner, walked.name))
        .collect();
    let listed: BTreeSet<String> = (AT_3.iter())
        .flat_map(|(owner, fields)| fields.iter().map(move |(f, _)| format!("{owner}.{f}")))
        .chain(ADDED_SINCE_3.iter().map(|(f, _, _)| (*f).to_string()))
        .collect();
    assert!(
        walk.structs.len() >= 13 && actual.len() >= 70,
        "premise: the fields read: {actual:?}"
    );
    let unlisted: Vec<_> = actual.difference(&listed).collect();
    let gone: Vec<_> = listed.difference(&actual).collect();
    assert!(
        unlisted.is_empty() && gone.is_empty(),
        "fields with no decision on whether losing them changes what runs, for \
         ADDED_SINCE_3: {unlisted:?}; listed fields that are gone: {gone:?}"
    );
    for (field, loss, version) in ADDED_SINCE_3 {
        assert!(
            *version <= super::MANIFEST_VERSION,
            "{field} came with version {version}, past MANIFEST_VERSION"
        );
        if *loss == Runs {
            assert!(
                *version > 3,
                "{field} changes what runs when lost, so MANIFEST_VERSION went past 3 with it"
            );
        }
    }
}
