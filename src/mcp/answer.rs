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
//! neither cut nor respaced. JSON bounds it, not a screen. Nothing upstream
//! of the answer cuts it either: a tab's label reaches `report_status`'s
//! answer as given, not through `TabInfo::shown_label`.
//!
//! One difference from `seen`, in answers only: a zero-width joiner or
//! non-joiner (U+200D, U+200C), one or two between characters that are seen,
//! is kept, so an emoji sequence (woman technologist) or a Persian or Indic word comes back
//! as the name on disk. A run of three or more, or one at the text's start or
//! end, is escaped as `seen` escapes it ([`cleaned_text`]).
//!
//! The paths and headers spyc writes around a file's bytes are cleaned:
//! `git_diff`'s `diff --git`, `---`/`+++`, rename, copy, binary and
//! submodule lines name each file through [`cleaned_text`].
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
        _ => cleaned_text(answer),
    }
}

/// `text` as an answer carries it, read as text whatever it holds: each
/// control and format character escaped as `spyc_jar::clean::seen` escapes
/// it, but a zero-width joiner or non-joiner, one or two between characters
/// that are seen, kept. Nothing is cut or respaced. Cleaned again, it is
/// unchanged.
pub(super) fn cleaned_text(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut escaped = String::new();
    let mut at = 0;
    while at < chars.len() {
        let run = chars[at..].iter().take_while(|&&c| joiner(c)).count();
        if run == 0 {
            escaped.push(chars[at]);
            at += 1;
            continue;
        }
        let before = at.checked_sub(1).map(|i| chars[i]);
        let after = chars.get(at + run).copied();
        let joins = run <= 2 && before.is_some_and(visible) && after.is_some_and(visible);
        if joins {
            out.push_str(&spyc_jar::clean::seen(&escaped));
            escaped.clear();
            out.extend(&chars[at..at + run]);
        } else {
            escaped.extend(&chars[at..at + run]);
        }
        at += run;
    }
    out.push_str(&spyc_jar::clean::seen(&escaped));
    out
}

/// A zero-width joiner or non-joiner: ordinary text in an emoji sequence or
/// a Persian or Indic word, which an answer keeps between seen characters.
const fn joiner(c: char) -> bool {
    matches!(c, '\u{200C}' | '\u{200D}')
}

/// A character `seen` keeps that takes a place of its own: a joiner beside
/// one joins it to its neighbour.
const fn visible(c: char) -> bool {
    !(c.is_control() || c.is_whitespace() || spyc_jar::clean::unseen(c))
}

/// The one call to the cleaner.
fn clean(text: &str) -> String {
    cleaned_text(text)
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

    use super::{cleaned, cleaned_text};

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
    #[test]
    fn a_top_level_array_stays_json() {
        let answer = json!([HOSTILE, {"k": HOSTILE}]).to_string();
        let back: Value = serde_json::from_str(&cleaned(&answer)).expect("still JSON");
        assert!(back.is_array(), "{back}");
        assert_eq!(back[1]["k"], r"a\u{9b}\u{202e}\u{200b}\u{1b}[2J\nb");
    }

    /// `seen`, never `shown`: a run of spaces is kept and the ends aren't
    /// trimmed, so a name handed back still names the file.
    #[test]
    fn spacing_is_kept_never_joined_or_trimmed() {
        let name = "  two  spaces\t ";
        assert_eq!(
            cleaned(&json!([name]).to_string()),
            json!([r"  two  spaces\t "]).to_string()
        );
        assert_eq!(cleaned(name), r"  two  spaces\t ");
    }

    /// Ruling 7: one or two joiners between seen characters are kept; three
    /// in a row, or one at either end, are escaped.
    #[test]
    fn a_joiner_between_seen_characters_is_kept() {
        for kept in [
            "zwj-\u{1F469}\u{200D}\u{1F4BB}",
            "\u{0645}\u{06CC}\u{200C}\u{062E}\u{0648}\u{0627}\u{0647}\u{0645}",
            "\u{1F3F3}\u{FE0F}\u{200D}\u{1F308}",
            "a\u{200D}\u{200C}b",
        ] {
            assert_eq!(cleaned_text(kept), kept, "{kept:?}");
            assert_eq!(
                cleaned(&json!({"p": kept}).to_string()),
                json!({"p": kept}).to_string()
            );
        }
        for (raw, out) in [
            ("a\u{200D}\u{200D}\u{200D}b", r"a\u{200d}\u{200d}\u{200d}b"),
            ("\u{200D}lead", r"\u{200d}lead"),
            ("trail\u{200C}", r"trail\u{200c}"),
            ("a \u{200D}b", r"a \u{200d}b"),
            ("a\u{202e}\u{200D}b", r"a\u{202e}\u{200d}b"),
            ("\u{200D}", r"\u{200d}"),
        ] {
            assert_eq!(cleaned_text(raw), out, "{raw:?}");
            assert_eq!(cleaned_text(out), out, "cleaned again, unchanged");
        }
    }
}
