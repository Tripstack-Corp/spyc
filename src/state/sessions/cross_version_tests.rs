//! A session a later spyc saved, as this build reads it (#1438): a value it
//! doesn't know degrades, and the session still loads, since `spyc -r` and a
//! jarred spyc's own restore skip a file that fails to parse.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::{Value, json};

use super::{AgentKind, Manifest, SavedTab, load_manifests_in};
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

/// The files that define the types a manifest holds. A type the walk meets
/// in none of them, and not in [`LEAVES`], fails it: its file goes here.
const FILES: &[&str] = &[
    "src/state/sessions/manifest.rs",
    "src/state/sessions/mod.rs",
    "src/state/scope_registry.rs",
    "src/config/agent_hud.rs",
    "src/project_id.rs",
    "src/proc_group/exact.rs",
];

/// Types from outside spyc that a manifest holds, none of them an enum of
/// values a later spyc may add to.
const LEAVES: &[&str] = &[
    "Option", "Vec", "BTreeMap", "String", "PathBuf", "Uuid", "bool", "u16", "u32", "u64", "usize",
];

/// Whether an enum's own `Deserialize` reads a value this build doesn't know.
type ReadsLater = fn() -> bool;

/// The enums whose own `Deserialize` reads a value this build doesn't know,
/// so every field holding one does, each with that check.
const TOLERANT_TYPES: &[(&str, ReadsLater)] = &[
    ("AgentKind", agent_kind_reads_a_later_value),
    ("ScopeIntent", scope_intent_reads_a_later_value),
];

fn agent_kind_reads_a_later_value() -> bool {
    serde_json::from_value::<AgentKind>(json!(LATER)).is_ok_and(|kind| kind == AgentKind::Other)
}

fn scope_intent_reads_a_later_value() -> bool {
    serde_json::from_value::<ScopeIntent>(json!(LATER))
        .is_ok_and(|intent| intent == ScopeIntent::Unknown(LATER.into()))
}

/// The enums strict as a type (`AgentHudMode`: the config file's typo is an
/// error), each with the reader that degrades a value this build doesn't
/// know. Every field a manifest holds one in names that reader as its
/// `deserialize_with`.
const FIELD_READERS: &[(&str, &str)] = &[("AgentHudMode", "known_hud_mode")];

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
/// tuple), the types its type names, and the reader its serde attribute
/// names. Copied out of the parsed field: `syn::Field` is `Clone` only with
/// syn's `clone-impls` feature, which the macOS build doesn't turn on.
struct Walked {
    owner: String,
    name: String,
    holds: Vec<String>,
    reader: Option<String>,
}

/// What a walk of the types a manifest holds found.
struct Walk {
    /// Every type walked, outside spyc's included.
    types: BTreeSet<String>,
    structs: BTreeSet<String>,
    enums: BTreeSet<String>,
    /// Every field of every struct and enum variant walked.
    fields: Vec<Walked>,
}

/// The types of spyc's that `from` hold, of any version this build reads,
/// found by walking the types of their fields.
fn walk(from: &[&str]) -> Walk {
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
        let fields: Vec<&syn::Field> = match defined.get(&name) {
            Some(syn::Item::Struct(s)) => {
                walk.structs.insert(name.clone());
                s.fields.iter().collect()
            }
            Some(syn::Item::Enum(e)) => {
                walk.enums.insert(name.clone());
                e.variants.iter().flat_map(|v| v.fields.iter()).collect()
            }
            Some(_) => unreachable!("defined() holds structs and enums"),
            None => {
                assert!(
                    LEAVES.contains(&name.as_str()),
                    "a manifest holds {name}, which no file of FILES defines: add its file"
                );
                continue;
            }
        };
        for (at, field) in fields.into_iter().enumerate() {
            names_in(&name, &field.ty, &mut todo);
            let mut holds = Vec::new();
            names_in(&name, &field.ty, &mut holds);
            walk.fields.push(Walked {
                owner: name.clone(),
                name: field
                    .ident
                    .as_ref()
                    .map_or_else(|| at.to_string(), ToString::to_string),
                holds,
                reader: reader_of(field),
            });
        }
    }
    walk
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
