//! #2003: a content search hit's `text` is the line as the file has it, so an
//! agent that hands part of it back, to an edit or a search, names what is
//! there: its tabs kept, and only what an answer never carries raw escaped.

use super::handed_back::{call, with_project};
use super::*;

/// Every content search tool, over a file of `text`: each hit.
fn hits(text: &str) -> Vec<(&'static str, Value)> {
    let mut out = Vec::new();
    with_project(&[("a.txt", text)], |ctx_path| {
        for tool in ["search_content", "search_picks", "search_inventory"] {
            let hits = call(ctx_path, None, tool, &json!({"pattern": "needle"}));
            let hits: Vec<Value> = serde_json::from_str(&hits).unwrap();
            assert_eq!(hits.len(), 1, "{tool}: {hits:?}");
            out.push((tool, hits[0].clone()));
        }
    });
    out
}

/// Tabs stay tabs, and an escape the line itself holds stays as written. A
/// control or format character is escaped as in any answer, never drawn as a
/// dot, which a line may hold itself.
#[test]
fn a_search_hits_text_is_the_line_as_the_file_has_it() {
    let line = "\tif x {\t// needle · '\\u{200B}' \u{1b}[2J\u{202e}\r\n";
    let want = "\tif x {\t// needle · '\\u{200B}' \\u{1b}[2J\\u{202e}";
    for (tool, hit) in hits(line) {
        assert_eq!(hit["text"], want, "{tool}");
        assert_eq!(hit["cut"], false, "{tool}: {hit}");
    }
}

/// A tab counts as the one character it is toward the 400 a hit shows.
#[test]
fn a_long_lines_text_is_its_first_400_characters() {
    let line = "\t".repeat(300) + "needle" + &"é".repeat(200);
    let want: String = line.chars().take(400).chain(['…']).collect();
    for (tool, hit) in hits(&line) {
        assert_eq!(hit["text"], want, "{tool}");
        assert_eq!(hit["cut"], true, "{tool}: {hit}");
    }
}
