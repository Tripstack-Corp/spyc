//! What a tool call is to do, as a hash: a question's hook names no call id, but
//! it has the call's tool and input, and so has the call's line in Claude Code's
//! session file.
//!
//! The input can hold private text, so the hash alone goes from the hook to
//! spyc and is kept, in memory. It is no secret either, since a short command
//! can be guessed from it: no log, trace or saved file has it.

use serde::{Serialize, Serializer};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// The hash of a tool's name and its input.
#[derive(Clone, PartialEq, Eq)]
pub struct CallHash([u8; 16]);

impl CallHash {
    /// `input`'s keys count in any order.
    pub fn of(tool: &str, mut input: Value) -> Option<Self> {
        input.sort_all_objects();
        let input = serde_json::to_vec(&input).ok()?;
        let hash = Sha256::new()
            .chain_update(tool)
            .chain_update([0])
            .chain_update(input)
            .finalize();
        hash.first_chunk().copied().map(Self)
    }

    /// The hash as [`Serialize`] writes it, in hex.
    pub fn from_wire(text: &str) -> Option<Self> {
        let digits = text.len() == 32 && text.bytes().all(|b| b.is_ascii_hexdigit());
        let number = digits.then(|| u128::from_str_radix(text, 16).ok())??;
        Some(Self(number.to_be_bytes()))
    }
}

impl std::fmt::Display for CallHash {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:032x}", u128::from_be_bytes(self.0))
    }
}

impl std::fmt::Debug for CallHash {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CallHash(..)")
    }
}

impl Serialize for CallHash {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn hash(tool: &str, input: &str) -> CallHash {
        CallHash::of(tool, serde_json::from_str(input).unwrap()).unwrap()
    }

    #[test]
    fn a_call_is_known_by_its_tool_and_input_in_any_order_of_keys() {
        let call = hash("Bash", r#"{"command":"make","more":{"a":1,"b":[2]}}"#);
        let same = r#"{"more":{"b":[2],"a":1}, "command":"\u006dake"}"#;
        assert_eq!(call, hash("Bash", same));
        for (tool, input) in [
            ("Write", r#"{"command":"make","more":{"a":1,"b":[2]}}"#),
            ("Bash", r#"{"command":"make","more":{"a":1,"b":[3]}}"#),
            ("Bash", r#"{"command":"make"}"#),
        ] {
            assert_ne!(call, hash(tool, input), "{tool} {input}");
        }
    }

    #[test]
    fn the_wire_has_the_hash_and_the_debug_form_nothing_of_it() {
        let call = hash("Bash", r#"{"command":"make"}"#);
        let wire = json!(call);
        let text = wire.as_str().unwrap();
        assert_eq!(text.len(), 32);
        assert_eq!(CallHash::from_wire(text), Some(call.clone()));
        assert_eq!(format!("{call:?}"), "CallHash(..)");
        for bad in ["", "+123456789012345678901234567890a", &text[1..]] {
            assert_eq!(CallHash::from_wire(bad), None, "{bad}");
        }
    }
}
