//! The saved sessions this build can't read, ones a later spyc wrote: named
//! where this spyc would offer their jars, so they aren't taken for lost.

use super::{parse_manifest, sessions_dir};

/// A saved session this build can't read: one a later spyc wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unreadable {
    pub name: String,
    /// The version it says it is, if any.
    pub version: Option<u64>,
}

impl Unreadable {
    /// What a spyc says of it.
    pub fn said(&self) -> String {
        let version = self
            .version
            .map_or_else(String::new, |v| format!(" (version {v})"));
        format!(
            "a session named {} was saved in a form this spyc can't read{version}; \
             a spyc at least as new as the one that saved it restores it with `spyc -r`",
            self.name
        )
    }
}

/// Every saved session in `dir` this build can't read, by the name it gives.
pub fn unreadable_in(dir: &std::path::Path) -> Vec<Unreadable> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter(|e| e.path().extension().is_some_and(|ext| ext == "json"))
        .filter_map(|e| {
            let text = std::fs::read_to_string(e.path()).ok()?;
            let value: serde_json::Value = serde_json::from_str(&text).ok()?;
            let name = value["name"].as_str()?.to_owned();
            let version = value["version"].as_u64();
            parse_manifest(value)
                .is_none()
                .then_some(Unreadable { name, version })
        })
        .collect()
}

/// [`unreadable_in`] the [`sessions_dir`].
pub fn unreadable() -> Vec<Unreadable> {
    sessions_dir().map_or_else(Vec::new, |dir| unreadable_in(&dir))
}
