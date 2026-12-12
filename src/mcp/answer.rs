//! What an MCP answer carries out (#1977).
//!
//! An answer carries text spyc didn't write: a tab's or a project's label, a
//! file, branch or worktree name, a commit's subject and author, a scope
//! claim's tab, note and PR, a lock's reason, the filter or session name the
//! user set, a path an agent named, echoed in an error. Each of its strings
//! goes through the one cleaner, `spyc_jar::clean::seen`, here, on its way
//! out, so a control or format character reaches the agent escaped
//! (`\u{202e}`) and does nothing. Where it is stored, saved, restored or
//! told to the jar it stays as given: only what leaves in an answer is
//! cleaned.
//!
//! `seen`, not `shown`: an answer is data an agent may hand back, a path to
//! `claim_worktree` or a branch to `create_worktree`, so it is escaped but
//! neither cut nor respaced. JSON bounds it, not a screen.
//!
//! The bytes of a file an agent asked to read leave as they are
//! (`framing::send_file_bytes`): `get_file_content`'s text and `git_diff`'s
//! patch, whose line breaks would otherwise read `\n` and which `git apply`
//! must take back. `mcp_answer_guard` pins those sites, and that every other
//! answer leaves through [`cleaned`].

use serde_json::Value;

/// `answer` as it may leave: every string in it cleaned, keys included,
/// when it is a JSON object or array, else the whole text. Cleaned again, it
/// is unchanged.
pub(super) fn cleaned(answer: &str) -> String {
    match serde_json::from_str::<Value>(answer) {
        Ok(mut data @ (Value::Object(_) | Value::Array(_))) => {
            clean_strings(&mut data);
            data.to_string()
        }
        _ => clean(answer),
    }
}

/// The one call to the cleaner.
fn clean(text: &str) -> String {
    spyc_jar::clean::seen(text)
}

/// Clean every string in `data`, each key of an object's too.
fn clean_strings(data: &mut Value) {
    match data {
        Value::String(text) => *text = clean(text),
        Value::Array(items) => items.iter_mut().for_each(clean_strings),
        Value::Object(fields) => {
            *fields = std::mem::take(fields)
                .into_iter()
                .map(|(key, mut value)| {
                    clean_strings(&mut value);
                    (clean(&key), value)
                })
                .collect();
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::cleaned;

    const HOSTILE: &str = "a\u{9b}\u{202e}\u{200b}\u{1b}[2J\nb";

    fn raw(c: char) -> bool {
        c.is_control() || spyc_jar::clean::unseen(c)
    }

    #[test]
    fn every_string_of_a_json_answer_is_cleaned_at_any_depth() {
        let answer = json!({
            HOSTILE: [HOSTILE, {"deep": [[HOSTILE]]}],
            "n": 3,
            "ok": true,
            "none": null,
        })
        .to_string();
        let out = cleaned(&answer);
        assert!(!out.chars().any(raw), "{out}");
        let back: Value = serde_json::from_str(&out).expect("still JSON");
        let escaped = r"a\u{9b}\u{202e}\u{200b}\u{1b}[2J\nb";
        assert_eq!(back[escaped][0], escaped, "{back}");
        assert_eq!(back[escaped][1]["deep"][0][0], escaped, "{back}");
        assert_eq!(
            (back["n"].clone(), back["ok"].clone()),
            (json!(3), json!(true))
        );
        assert!(back["none"].is_null());
        assert_eq!(cleaned(&out), out, "cleaned again, unchanged");
    }

    #[test]
    fn a_text_answer_is_cleaned_whole_and_never_cut() {
        let long = format!("claimed worktree /tmp/{HOSTILE} {}", "x".repeat(500));
        let out = cleaned(&long);
        assert!(!out.chars().any(raw), "{out}");
        assert!(out.ends_with(&"x".repeat(500)), "never cut: {out}");
        assert_eq!(cleaned(&out), out);
        assert_eq!(cleaned("42"), "42", "a bare number is text");
    }
}
