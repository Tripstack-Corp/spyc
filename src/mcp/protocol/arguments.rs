//! A tool call's arguments against the types its schema gives them. One of the
//! wrong type is refused by name: read as absent, it would leave the call to
//! its default, as if the agent had asked for that.

use serde_json::Value;

use super::commands::whole_number;

/// Why `tool` can't take `args`: the first argument its schema lists with
/// another type. `null` is an argument left out. One the schema doesn't list
/// is let by, as a status hook sends its own.
pub(super) fn wrong_type(tool: &str, args: &Value) -> Option<String> {
    let given = args.as_object().filter(|given| !given.is_empty())?;
    let catalogue = super::super::tool_schemas::tools();
    let schema = (catalogue["tools"].as_array()?.iter()).find(|t| t["name"] == tool)?;
    let listed = schema["inputSchema"]["properties"].as_object()?;
    given
        .iter()
        .filter(|(_, value)| !value.is_null())
        .find_map(|(name, value)| {
            let wants = &listed.get(name)?["type"];
            // `["string", "null"]` is a string that may be left out.
            let wants = wants.as_str().or_else(|| wants[0].as_str())?;
            let (fits, wanted) = match wants {
                "string" => (value.is_string(), "a string"),
                "boolean" => (value.is_boolean(), "true or false"),
                // It alone may be `2.0`: read elsewhere, that is taken for none given.
                "integer" if name == "pane" => (
                    whole_number(value).is_some(),
                    "a tab's number, a whole number such as 1",
                ),
                "integer" => (value.is_u64(), "a whole number"),
                "array" => {
                    let items = value.as_array();
                    let strings = items.is_some_and(|items| items.iter().all(Value::is_string));
                    (strings, "a list of strings")
                }
                _ => return None,
            };
            (!fits).then(|| format!("{tool}: `{name}` must be {wanted}"))
        })
}
