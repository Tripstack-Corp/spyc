//! A tool call's arguments against what `tool_schemas` gives its tool. One
//! that can't be read as its handler reads it is refused, with what to write:
//! left out in silence, it changes what the answer means (a `path` for `paths`
//! gets the whole diff), as if the agent had asked for the default.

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

/// `args`, a call of `tool`, as its handler reads them: a whole number written
/// as a float is one, and `paths` a list. Else why the tool can't take them:
/// they are no object, they have a name the tool doesn't take (when `names` are
/// looked at), or one its schema lists with another type. `null` is an argument
/// left out, or all of them.
pub(super) fn checked(tool: &str, mut args: Value, names: bool) -> Result<Value, String> {
    if args.is_null() {
        return Ok(args);
    }
    let Some(given) = args.as_object_mut() else {
        return Err(format!(
            "{tool}: `arguments` must be an object of arguments by name"
        ));
    };
    let catalogue = super::tool_schemas::tools();
    let mut tools = catalogue["tools"].as_array().into_iter().flatten();
    let Some(schema) = tools.find(|t| t["name"] == tool) else {
        return Ok(args);
    };
    let listed = &schema["inputSchema"]["properties"];
    if names && let Some(why) = unknown(tool, given, listed) {
        return Err(why);
    }
    for (name, value) in given.iter_mut().filter(|(_, value)| !value.is_null()) {
        read(tool, name, value, &listed[name.as_str()]["type"])?;
    }
    Ok(args)
}

/// Make of `value`, `tool`'s argument `name`, what its handler reads for the
/// type its schema `wants`, or say why it is none of those. One the schema
/// doesn't list is let by.
fn read(tool: &str, name: &str, value: &mut Value, wants: &Value) -> Result<(), String> {
    // `["string", "null"]` is a string that may be left out.
    let Some(wants) = wants.as_str().or_else(|| wants[0].as_str()) else {
        return Ok(());
    };
    let (fits, wanted) = match wants {
        "string" => (value.is_string(), "a string"),
        "boolean" if !value.is_boolean() => {
            return Err(format!(
                "{tool}: `{name}` must be true or false. Write `{name}: true` or \
                 `{name}: false`, with no quotes"
            ));
        }
        "integer" if name == "pane" => {
            let number = tab_number(value);
            if let Some(number) = number {
                *value = number.into();
            }
            (number.is_some(), "a tab's number, a whole number such as 1")
        }
        "integer" => {
            let number = whole_number(value);
            // `scope_wait_ms` bounds a wait by how it was written.
            if let Some(number) = number.filter(|_| name != "timeout_ms") {
                *value = number.into();
            }
            (number.is_some(), "a whole number, 0 or more")
        }
        "array" if name == "paths" => {
            *value = paths(tool, value)?.into();
            return Ok(());
        }
        "array" => {
            let items = value.as_array();
            let strings = items.is_some_and(|items| items.iter().all(Value::is_string));
            (strings, "a list of strings")
        }
        _ => return Ok(()),
    };
    if fits {
        Ok(())
    } else {
        Err(format!("{tool}: `{name}` must be {wanted}"))
    }
}

/// `value` as a whole number, 0 or more. JSON Schema counts `5.0` as one. A
/// float past what a `u64` holds is the most it does.
pub(super) fn whole_number(value: &Value) -> Option<u64> {
    let float = || value.as_f64().filter(|n| *n >= 0.0 && n.fract() == 0.0);
    value.as_u64().or_else(|| float().map(|n| n as u64))
}

/// `value` as a tab's number, a [`whole_number`]. A float too great to be one
/// is none, not the greatest there is.
pub(super) fn tab_number(value: &Value) -> Option<u64> {
    whole_number(value).filter(|n| value.is_u64() || u32::try_from(*n).is_ok())
}

/// Why `tool` can't take `args`: a name in them that isn't one of the arguments
/// `listed` for it.
fn unknown(tool: &str, args: &Object, listed: &Value) -> Option<String> {
    let mut takes: Vec<&str> =
        (listed.as_object()).map_or_default(|p| p.keys().map(String::as_str).collect());
    let unknown: Vec<&str> = (args.keys().map(String::as_str))
        .filter(|name| {
            let is_let_by = name.starts_with('_')
                || ADDED.contains(name)
                || (tool == "report_status" && HOOKS.contains(name));
            !is_let_by && !takes.contains(name)
        })
        .collect();
    let first = unknown.first()?;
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
