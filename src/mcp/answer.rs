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
//! An escape reads back (#1994): a `\u{` the text holds itself is written
//! `\u{5c}u{`, so each `\u{…}` in an answer stands for one character, and a
//! tool reads it so in each argument that names a file, a directory or a
//! branch ([`handed_back`]). A line break, a carriage return and a tab are
//! `\n`, `\r` and `\t`, which don't. A `\u{` in a sentence or in
//! `get_pane_info`'s view stays as it is, as what they quote may be escaped
//! already. A search hit's [`LINE`] is a file's, no name: its tabs and its own
//! `\u{` stay as the file has them (#2003).
//!
//! The paths and headers spyc writes around a file's bytes are cleaned:
//! `git_diff`'s `diff --git`, `---`/`+++`, rename, copy, binary and
//! submodule lines name each file through [`cleaned_text`].
//!
//! The bytes of a file an agent asked to read leave as they are
//! (`framing::send_file_bytes`): `get_file_content`'s text and `git_diff`'s
//! patch, whose line breaks would otherwise read `\n` and which `git apply`
//! must take back. `mcp_answer_guard` pins those sites, and that every other
//! answer leaves through [`cleaned`]; a test or a debug build stops on one
//! that didn't (`uncleaned`, #2005).

use serde_json::Value;

/// The field a content search hit has its line in (`grep_matches_to_json`).
const LINE: &str = "text";

/// `answer` as it may leave: every string in it cleaned, keys included,
/// when it is a JSON object or array, else the whole text: a sentence, whose
/// `\u{` stays as it is, since what it quotes may be escaped already.
/// Cleaned once: an escape in JSON is itself escaped the next time.
pub(super) fn cleaned(answer: &str) -> String {
    match serde_json::from_str::<Value>(answer) {
        Ok(mut data @ (Value::Object(_) | Value::Array(_))) => {
            clean_strings(&mut data);
            data.to_string()
        }
        _ => escaped(answer),
    }
}

/// `text` as an answer carries it, read as text whatever it holds: each
/// control and format character escaped as `spyc_jar::clean::seen` escapes
/// it, but a zero-width joiner or non-joiner, one or two between characters
/// that are seen, kept; and the `\u{` of its own so that no reader takes it
/// for an escape. Nothing is cut or respaced.
pub(super) fn cleaned_text(text: &str) -> String {
    escaped(&text.replace(r"\u{", r"\u{5c}u{"))
}

/// A search hit's line as an answer carries it: [`cleaned_text`], but for
/// its tabs and a `\u{` of its own, left as they are.
fn cleaned_line(line: &str) -> String {
    let parts: Vec<String> = line.split('\t').map(escaped).collect();
    parts.join("\t")
}

/// [`cleaned_text`], but for a `\u{` in `text`, left as it is.
fn escaped(text: &str) -> String {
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

/// The arguments of a tool call that name files, directories or branches.
const NAMES: [&str; 6] = ["base", "branch", "path", "paths", "patterns", "root"];

/// `args`, a tool call's, with each `\u{…}` in its [`NAMES`] read as the
/// character [`cleaned_text`] wrote it for, so a name an answer carried names
/// the same thing handed back.
pub(super) fn handed_back(args: &Value) -> Value {
    fn read(data: &mut Value) {
        match data {
            Value::String(text) => *text = unescaped(text),
            Value::Array(items) => items.iter_mut().for_each(read),
            _ => {}
        }
    }
    let mut args = args.clone();
    for name in NAMES {
        if let Some(named) = args.get_mut(name) {
            read(named);
        }
    }
    args
}

/// `text` with each `\u{…}` that spells a character read as it.
fn unescaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once(r"\u{") {
        out.push_str(before);
        let spelled = after.split_once('}').and_then(|(hex, then)| {
            let hex = Some(hex).filter(|h| h.bytes().all(|b| b.is_ascii_hexdigit()))?;
            let c = u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)?;
            Some((c, then))
        });
        if let Some((c, then)) = spelled {
            out.push(c);
            rest = then;
        } else {
            out.push_str(r"\u{");
            rest = after;
        }
    }
    out + rest
}

/// Clean a list's item inside a list: a line of `get_pane_info`'s view, whose
/// names the screen's cleaner has already escaped.
fn clean_line_of_view(line: &mut Value) {
    match line {
        Value::String(line) => *line = escaped(line),
        line => clean_strings(line),
    }
}

/// The first string in `answer`, a result or an error about to be sent, that
/// holds a control or format character [`cleaned`] escapes, keys included; a
/// tool's or a resource's text is read as the JSON it may be. A tab, which a
/// hit's line keeps, and a line break, which spyc's instructions have, aren't
/// looked at.
#[cfg(any(test, debug_assertions))]
pub(super) fn uncleaned(answer: &Value) -> Option<String> {
    fn raw(text: &str) -> Option<String> {
        let clean = text.split(['\t', '\n']).all(|part| escaped(part) == part);
        (!clean).then(|| text.to_owned())
    }
    fn look(data: &Value, texts: bool) -> Option<String> {
        match data {
            Value::String(text) => raw(text),
            Value::Array(items) => items.iter().find_map(|item| look(item, texts)),
            Value::Object(fields) => fields.iter().find_map(|(key, value)| {
                let json = value
                    .as_str()
                    .filter(|_| texts && key == "text")
                    .and_then(|text| serde_json::from_str::<Value>(text).ok())
                    .filter(|json| json.is_object() || json.is_array());
                let inside = json.and_then(|json| look(&json, false));
                inside.or_else(|| raw(key)).or_else(|| look(value, texts))
            }),
            Value::Null | Value::Bool(_) | Value::Number(_) => None,
        }
    }
    look(answer, true)
}

/// Clean every string in `data`, each key of an object's too.
fn clean_strings(data: &mut Value) {
    match data {
        Value::String(text) => *text = clean(text),
        Value::Array(items) => {
            for item in items {
                match item {
                    Value::Array(lines) => lines.iter_mut().for_each(clean_line_of_view),
                    item => clean_strings(item),
                }
            }
        }
        Value::Object(fields) => {
            *fields = std::mem::take(fields)
                .into_iter()
                .map(|(key, mut value)| {
                    match &mut value {
                        Value::String(line) if key == LINE => *line = cleaned_line(line),
                        value => clean_strings(value),
                    }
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

    use super::{cleaned, cleaned_text, handed_back, unescaped};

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
    }

    #[test]
    fn a_text_answer_is_cleaned_whole_and_never_cut() {
        let long = format!("claimed worktree /tmp/{HOSTILE} {}", "x".repeat(500));
        let out = cleaned(&long);
        assert!(!out.chars().any(raw), "{out}");
        assert!(out.ends_with(&"x".repeat(500)), "never cut: {out}");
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

    /// #1994: every text without a line break or a tab reads back as it was,
    /// an escape it holds itself among them, and a hit's line keeps its own.
    #[test]
    fn a_cleaned_text_reads_back_as_it_was() {
        for text in [
            "a\u{202e}b",
            r"a\u{202e}b",
            r"a\u{5c}u{202e}b",
            "a\\\u{202e}b",
            r"\u{",
            r"\u{}\u{110000}\u{+41}\u{zz}\u{41",
            r"C:\users\u",
            "\u{0}\u{7f}\u{9b}\u{feff}",
            "plain",
        ] {
            let out = cleaned_text(text);
            assert!(!out.chars().any(raw), "{out}");
            assert_eq!(unescaped(&out), text, "through {out:?}");
        }
        let none = r"\u{}\u{+41}\u{zz}\u{41";
        assert_eq!(unescaped(none), none);
        let hit = json!([{"path": r"\u{41}", "text": "\\u{41} \u{202e}"}]).to_string();
        let back: Value = serde_json::from_str(&cleaned(&hit)).expect("still JSON");
        assert_eq!(back[0]["path"], r"\u{5c}u{41}");
        assert_eq!(back[0]["text"], r"\u{41} \u{202e}");
        for view in [r#"[["tab a\\u{202e}b"]]"#, r"no file a\u{202e}b"] {
            assert_eq!(cleaned(view), view, "escaped twice");
        }
        assert_eq!(handed_back(&json!({"path": 3})), json!({"path": 3}));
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
            assert_eq!(unescaped(out), raw, "read back");
        }
    }
}
