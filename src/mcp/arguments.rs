//! The arguments a tool call may name: those `tool_schemas` gives its tool. A
//! name that isn't one is refused with those that are, as an argument left out
//! in silence changes what the answer means (a `path` for `paths` gets the
//! whole diff). So is a true-or-false argument that is neither, which would
//! read as left out, and a `paths` that holds no list of paths.

use serde_json::Value;

type Object = serde_json::Map<String, Value>;

/// What a client or its model adds to a call of its own accord, beside any
/// name that starts with `_`. MCP's own `_meta` belongs next to the arguments,
/// where Claude Code and codex put it. Antigravity has its model label each of
/// its own tools' calls with these two, and a label slipped in here is no
/// mistake about spyc's tool.
const ADDED: [&str; 2] = ["toolAction", "toolSummary"];

/// What spyc's status hook adds to its `report_status`. A connection that has
/// a tab may send them, and they are dropped (`report_status_command`).
const HOOKS: [&str; 4] = [
    "claude_credential",
    "claude_home",
    "hook_event",
    "session_id",
];

/// Why `tool` can't take `args`: a name in them that isn't an argument of its
/// own, or a true-or-false one that is neither. `None` for a call to serve, or
/// a tool spyc doesn't have.
pub(super) fn refusal(tool: &str, args: &Value) -> Option<String> {
    let args = args.as_object()?;
    let catalogue = super::tool_schemas::tools();
    let schema = (catalogue["tools"].as_array()?.iter()).find(|t| t["name"] == tool)?;
    let properties = schema["inputSchema"]["properties"].as_object();
    let mut takes: Vec<&str> =
        properties.map_or_default(|p| p.keys().map(String::as_str).collect());
    let unknown: Vec<&str> = (args.keys().map(String::as_str))
        .filter(|name| {
            let is_let_by = name.starts_with('_')
                || ADDED.contains(name)
                || (tool == "report_status" && HOOKS.contains(name));
            !is_let_by && !takes.contains(name)
        })
        .collect();
    let Some(first) = unknown.first() else {
        return not_a_boolean(tool, args, properties?);
    };
    takes.sort_by_key(|name| distance(first, name));
    let quoted = |names: &[&str]| {
        let each: Vec<String> = names.iter().map(|name| format!("`{name}`")).collect();
        each.join(", ")
    };
    let takes = if takes.is_empty() {
        "no arguments".to_string()
    } else {
        quoted(&takes)
    };
    Some(format!(
        "{tool} doesn't take {}, so nothing was done. It takes {takes}",
        quoted(&unknown)
    ))
}

/// Why `tool` can't take `args` when one that `properties` has as a boolean is
/// something else. `null` is one left out.
fn not_a_boolean(tool: &str, args: &Object, properties: &Object) -> Option<String> {
    let (name, given) = args.iter().find(|(name, given)| {
        let is_flag = properties
            .get(*name)
            .is_some_and(|p| p["type"] == "boolean");
        is_flag && !given.is_boolean() && !given.is_null()
    })?;
    Some(format!(
        "{tool}: `{name}` is true or false, not {given}, so nothing was done. \
         Write `{name}: true` or `{name}: false`, with no quotes"
    ))
}

/// The paths in `given`, `tool`'s `paths`: a list, or one alone as a string.
/// A list written as text is refused, as it would be the name of one odd file.
pub(super) fn paths(tool: &str, given: &Value) -> Result<Vec<String>, String> {
    let wrong = |write: &str| format!("{tool}: `paths` is a list of paths. Write it as `{write}`");
    let listed = |list: &Value| -> Option<Vec<String>> {
        let each = list.as_array()?.iter();
        each.map(|path| path.as_str().map(String::from)).collect()
    };
    match given {
        Value::Null => Ok(Vec::new()),
        Value::String(path) => match serde_json::from_str::<Value>(path) {
            Ok(list) if listed(&list).is_some() => Err(format!(
                "{}, with no quotes around it",
                wrong(&list.to_string())
            )),
            _ => Ok(vec![path.clone()]),
        },
        list => listed(list).ok_or_else(|| wrong("[\"src\", \"a.txt\"]")),
    }
}

/// How many characters put in, taken out or changed make `a` into `b`, in
/// either case.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.to_lowercase().chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, from) in a.to_lowercase().chars().enumerate() {
        let mut across = i;
        row[0] = i + 1;
        for (j, to) in b.iter().enumerate() {
            let changed = across + usize::from(from != *to);
            across = row[j + 1];
            row[j + 1] = changed.min(across + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
}
