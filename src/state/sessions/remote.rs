//! Where a remote tab's jar runs (#2182), as its session saves it.
//!
//! A record that is there but can't be read whole is still a remote tab's: it
//! names what it can, and a restore of it starts nothing. Read as a local tab
//! it would start the program here, and failing the parse would lose the
//! session (#1438).

use serde::{Deserialize, Deserializer, Serialize};

/// Where a remote tab's jar runs (`SavedTab::remote`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SavedRemote {
    /// The host, as `[remote.hosts]` names it.
    #[serde(default, deserialize_with = "text")]
    pub host: String,
    /// The jar's instance, as the jar says it; empty when its start was sent
    /// and no answer came.
    #[serde(default, deserialize_with = "text")]
    pub instance: String,
    /// The jar's socket on that host; empty before any start was sent.
    #[serde(default, deserialize_with = "text")]
    pub socket: String,
}

impl SavedRemote {
    /// Whether a restore can go by the record: it names a host, and either no
    /// jar or one by a socket spyc would have named, its directory absolute.
    pub fn is_whole(&self) -> bool {
        let named = |socket: &str| {
            socket.starts_with('/')
                && !socket.contains(|c: char| c == ':' || c.is_control())
                && socket
                    .rsplit_once('/')
                    .and_then(|(_, file)| file.strip_suffix(".sock"))
                    .is_some_and(|name| {
                        name.len() == 16 && name.bytes().all(|b| b.is_ascii_hexdigit())
                    })
        };
        !self.host.is_empty()
            && (named(&self.socket) || (self.socket.is_empty() && self.instance.is_empty()))
    }
}

/// A string, or empty for a value of any other type.
fn text<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(match serde_json::Value::deserialize(d)? {
        serde_json::Value::String(s) => s,
        _ => String::new(),
    })
}

/// The names of hosts, any that isn't one left out; none for a value that is no
/// list.
pub(super) fn hosts<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    let serde_json::Value::Array(names) = serde_json::Value::deserialize(d)? else {
        return Ok(Vec::new());
    };
    let names = names.into_iter().filter_map(|name| match name {
        serde_json::Value::String(name) => Some(name),
        _ => None,
    });
    let named = |name: &String| crate::config::remote::usable(name, "x").is_ok();
    Ok(names.filter(named).collect())
}

/// A tab's `remote` record: `null` is none, as absent is; anything else is a
/// remote tab's, whole or not.
pub(super) fn record<'de, D: Deserializer<'de>>(d: D) -> Result<Option<SavedRemote>, D::Error> {
    Ok(match serde_json::Value::deserialize(d)? {
        serde_json::Value::Null => None,
        // A mark with no jar that no whole record holds.
        value => Some(serde_json::from_value(value).unwrap_or_default()),
    })
}

#[cfg(test)]
#[path = "remote_tests.rs"]
mod tests;
