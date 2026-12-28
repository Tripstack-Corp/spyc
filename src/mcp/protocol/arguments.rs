//! A tool call's arguments against the types its schema gives them. One of the
//! wrong type is refused by name: read as absent, it would leave the call to
//! its default, as if the agent had asked for that.

use serde_json::Value;

use super::commands::tab_number;

/// `args`, a call of `tool`, as its handler reads them: a whole number written
/// as a float is one. Else why the tool can't take them: they are no object,
/// or the first one its schema lists with another type. `null` is an argument
/// left out, or all of them. One the schema doesn't list is let by, as a
/// status hook sends its own.
pub(super) fn checked(tool: &str, mut args: Value) -> Result<Value, String> {
    if args.is_null() {
        return Ok(args);
    }
    let Some(given) = args.as_object_mut() else {
        return Err(format!(
            "{tool}: `arguments` must be an object of arguments by name"
        ));
    };
    let catalogue = super::super::tool_schemas::tools();
    let mut tools = catalogue["tools"].as_array().into_iter().flatten();
    let Some(schema) = tools.find(|t| t["name"] == tool) else {
        return Ok(args);
    };
    let listed = &schema["inputSchema"]["properties"];
    for (name, value) in given.iter_mut().filter(|(_, value)| !value.is_null()) {
        let wants = &listed[name.as_str()]["type"];
        // `["string", "null"]` is a string that may be left out.
        let Some(wants) = wants.as_str().or_else(|| wants[0].as_str()) else {
            continue;
        };
        let (fits, wanted) = match wants {
            "string" => (value.is_string(), "a string"),
            "boolean" => (value.is_boolean(), "true or false"),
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
            "array" => {
                let items = value.as_array();
                let strings = items.is_some_and(|items| items.iter().all(Value::is_string));
                (strings, "a list of strings")
            }
            _ => continue,
        };
        if !fits {
            return Err(format!("{tool}: `{name}` must be {wanted}"));
        }
    }
    Ok(args)
}

/// `value` as a whole number, 0 or more. JSON Schema counts `5.0` as one. A
/// float past what a `u64` holds is the most it does.
pub(in crate::mcp) fn whole_number(value: &Value) -> Option<u64> {
    let float = || value.as_f64().filter(|n| *n >= 0.0 && n.fract() == 0.0);
    value.as_u64().or_else(|| float().map(|n| n as u64))
}
