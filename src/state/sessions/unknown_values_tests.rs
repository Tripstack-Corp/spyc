//! H3 (#1438): a session a later spyc saved reads in this one when it holds a
//! value one of this build's enums doesn't know. Every enum a `Manifest`
//! reaches, found by walking its types in the source, reads an unknown value
//! as a degraded one, and the session still loads, as `spyc -r` and a
//! handover's restore read it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::{Value, json};

use super::{AgentKind, MANIFEST_VERSION, Manifest, load_manifests_in};
use crate::state::scope_registry::ScopeIntent;

/// A value no build of spyc has written.
const UNKNOWN: &str = "a-value-from-a-later-spyc";

/// A small session with one project, one tab and one scope claim.
fn session() -> Value {
    json!({
        "version": MANIFEST_VERSION,
        "id": 1,
        "epoch_secs": 1,
        "projects": [{
            "id": "0192f0e4-7c3a-7b2e-9a51-5d6e7f809a1b",
            "start_dir": "/p",
            "pane_height_pct": 40,
            "agent_hud": "full",
            "tabs": [{"command": "claude", "label": "claude", "cwd": "/p",
                      "agent_kind": "claude", "agent_hint": "claude"}],
        }],
        "scope_claims": [{"id": 1, "owner": "o", "owner_label": "claude",
                          "paths": ["src/**"], "intent": "merging", "pr": null,
                          "note": null, "claimed_at_secs": 1}],
    })
}

/// `session` with the value at each of `pointers` set to [`UNKNOWN`], as
/// the sessions directory hands it to a restore.
fn loaded_with_unknown(pointers: &[&str]) -> Result<Manifest, String> {
    let mut saved = session();
    for pointer in pointers {
        *saved
            .pointer_mut(pointer)
            .ok_or_else(|| format!("no {pointer} in the session"))? = json!(UNKNOWN);
    }
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    std::fs::write(dir.path().join("1.json"), saved.to_string()).map_err(|e| e.to_string())?;
    load_manifests_in(dir.path())
        .pop()
        .ok_or_else(|| format!("the session didn't load with {pointers:?} unknown"))
}

type Probe = fn() -> Result<(), String>;

/// Each enum a manifest reaches, and how an unknown value of it reads.
fn probes() -> BTreeMap<&'static str, Probe> {
    BTreeMap::from([
        (
            "AgentKind",
            (|| {
                let m = loaded_with_unknown(&[
                    "/projects/0/tabs/0/agent_kind",
                    "/projects/0/tabs/0/agent_hint",
                ])?;
                let tab = &m.projects[0].tabs[0];
                (tab.agent_kind == AgentKind::Other && tab.agent_hint == Some(AgentKind::Other))
                    .then_some(())
                    .ok_or_else(|| format!("read as {:?} and {:?}", tab.agent_kind, tab.agent_hint))
            }) as Probe,
        ),
        ("AgentHudMode", || {
            let m = loaded_with_unknown(&["/projects/0/agent_hud"])?;
            // The project then follows the config file's mode.
            m.projects[0]
                .agent_hud
                .is_none()
                .then_some(())
                .ok_or_else(|| format!("read as {:?}", m.projects[0].agent_hud))
        }),
        ("ScopeIntent", || {
            let m = loaded_with_unknown(&["/scope_claims/0/intent"])?;
            // The claim stays, as the kind that blocks no one's merge.
            (m.scope_claims[0].intent == ScopeIntent::Editing)
                .then_some(())
                .ok_or_else(|| format!("read as {:?}", m.scope_claims[0].intent))
        }),
    ])
}

/// What one item of the source is, for the walk.
enum Kind {
    /// Its fields' names, and the names their types mention.
    Struct(Vec<String>, Vec<String>),
    Enum,
}

fn is_test_only(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|a| {
        a.path().is_ident("cfg")
            && a.meta
                .require_list()
                .is_ok_and(|l| l.tokens.to_string() == "test")
    })
}

/// Every struct and enum the crate's production source defines, by name.
fn definitions() -> BTreeMap<String, Vec<Kind>> {
    fn collect(items: &[syn::Item], out: &mut BTreeMap<String, Vec<Kind>>) {
        for item in items {
            match item {
                syn::Item::Struct(s) if !is_test_only(&s.attrs) => {
                    let mut names = Vec::new();
                    s.fields.iter().for_each(|f| names_in(&f.ty, &mut names));
                    let fields = s
                        .fields
                        .iter()
                        .filter_map(|f| f.ident.as_ref().map(ToString::to_string))
                        .collect();
                    out.entry(s.ident.to_string())
                        .or_default()
                        .push(Kind::Struct(fields, names));
                }
                syn::Item::Enum(e) if !is_test_only(&e.attrs) => {
                    out.entry(e.ident.to_string()).or_default().push(Kind::Enum);
                }
                syn::Item::Mod(m) if !is_test_only(&m.attrs) => {
                    if let Some((_, items)) = &m.content {
                        collect(items, out);
                    }
                }
                _ => {}
            }
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut out = BTreeMap::new();
    for file in crate::guard_support::repo_files(root, &["rs"]) {
        if !file.starts_with("src/") {
            continue;
        }
        let text = std::fs::read_to_string(root.join(&file)).expect("a source file");
        let parsed = syn::parse_file(&text).unwrap_or_else(|e| panic!("{file}: {e}"));
        collect(&parsed.items, &mut out);
    }
    out
}

/// Every name a type mentions: `Option<Vec<SavedTab>>` gives `Option`, `Vec`
/// and `SavedTab`.
fn names_in(ty: &syn::Type, out: &mut Vec<String>) {
    match ty {
        syn::Type::Path(p) => {
            for segment in &p.path.segments {
                out.push(segment.ident.to_string());
                if let syn::PathArguments::AngleBracketed(args) = &segment.arguments {
                    for arg in &args.args {
                        if let syn::GenericArgument::Type(t) = arg {
                            names_in(t, out);
                        }
                    }
                }
            }
        }
        syn::Type::Array(a) => names_in(&a.elem, out),
        syn::Type::Slice(s) => names_in(&s.elem, out),
        syn::Type::Tuple(t) => t.elems.iter().for_each(|e| names_in(e, out)),
        syn::Type::Reference(r) => names_in(&r.elem, out),
        _ => {}
    }
}

/// The enums `Manifest` reaches through its fields, and the structs walked.
fn reachable_enums() -> (BTreeSet<String>, BTreeSet<String>) {
    let (enums, structs) = reachable();
    (enums, structs.into_keys().collect())
}

/// The enums `Manifest` reaches through its fields, and each struct walked
/// with its named fields.
pub(super) fn reachable() -> (BTreeSet<String>, BTreeMap<String, Vec<String>>) {
    let defined = definitions();
    let (mut enums, mut structs) = (BTreeSet::new(), BTreeMap::new());
    let mut next = vec!["Manifest".to_owned()];
    while let Some(name) = next.pop() {
        let Some(kinds) = defined.get(&name) else {
            continue; // a std or library type
        };
        assert_eq!(
            kinds.len(),
            1,
            "{name} is defined more than once: the walk can't tell which a manifest holds"
        );
        match &kinds[0] {
            Kind::Enum => {
                enums.insert(name);
            }
            Kind::Struct(fields, names) => {
                if let std::collections::btree_map::Entry::Vacant(walked) = structs.entry(name) {
                    walked.insert(fields.clone());
                    next.extend(names.iter().cloned());
                }
            }
        }
    }
    (enums, structs)
}

#[test]
fn every_enum_a_manifest_reaches_reads_an_unknown_value() {
    let (enums, structs) = reachable_enums();
    for expected in ["Manifest", "SavedProject", "SavedTab", "ScopeClaim"] {
        assert!(
            structs.contains(expected),
            "the walk never reached {expected}: {structs:?}"
        );
    }
    assert!(
        enums.contains("AgentKind"),
        "the walk found no enum: {enums:?}"
    );
    let probes = probes();
    let unprobed: Vec<&String> = enums
        .iter()
        .filter(|e| !probes.contains_key(e.as_str()))
        .collect();
    assert!(
        unprobed.is_empty(),
        "{unprobed:?} reached from Manifest with no probe here: give each a tolerant Deserialize and a probe"
    );
    let failed: Vec<String> = enums
        .iter()
        .filter_map(|e| probes[e.as_str()]().err().map(|why| format!("{e}: {why}")))
        .collect();
    assert!(
        failed.is_empty(),
        "a session with an unknown value is lost: {failed:#?}"
    );
}
