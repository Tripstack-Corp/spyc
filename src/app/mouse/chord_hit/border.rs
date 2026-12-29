//! What a menu's top border says: its title, and where the head's lines have no
//! room, who claimed its entry: `a.rs · claimed: ^a 1 claude +2 · ? all keys`.
//! The parts are the one-line form's of the head and fire the same entries.
//!
//! What gives way, in order: `? all keys`; the agent's name, cut to no fewer
//! than [`AGENT_LEAST`] columns; the key and the name; then the end of the
//! file's name. The count stays, as it says that there are more agents. What is
//! claimed inside a directory isn't said if the directory's name has to be cut
//! for it.

use super::head::{HeadLine, HeadPart, HeadRow, INSIDE, Part, cut_end, forms};
use crate::ui::display_width;

/// The fewest columns an agent's name is cut to.
const AGENT_LEAST: usize = 6;

const fn part(entry: Option<usize>, part: Part, text: String) -> HeadPart {
    HeadPart { entry, part, text }
}

/// `title` alone, uncut: the border ends it.
fn plain(title: &str) -> HeadRow {
    HeadRow {
        parts: vec![part(None, Part::Plain, format!(" {title} "))],
    }
}

/// The border of a menu titled `title`, which starts with its entry's `name`,
/// in `width` columns between the corners. `unsaid` is the head that has no
/// line, and `keys` its entries'.
pub fn lay_out(
    title: &str,
    name: &str,
    unsaid: &[HeadLine],
    keys: &[&str],
    width: usize,
) -> HeadRow {
    let all_keys = title.strip_prefix(name).unwrap_or_default();
    claimed(name, all_keys, unsaid, keys, width).unwrap_or_else(|| plain(title))
}

/// [`lay_out`] with who claimed the entry, `all_keys` being the title after its
/// name; `None` where nobody did or a directory's has no room.
fn claimed(
    name: &str,
    all_keys: &str,
    unsaid: &[HeadLine],
    keys: &[&str],
    width: usize,
) -> Option<HeadRow> {
    let shortest = forms(unsaid).pop()?;
    let Some(HeadLine::Short {
        heading,
        entry,
        name: agent,
        more,
    }) = shortest.first()
    else {
        return None;
    };
    let is_inside = *heading == INSIDE;
    let word = if is_inside {
        "claimed inside"
    } else {
        "claimed"
    };
    let count = more.map(|(entry, more)| (entry, format!("+{more}")));
    let count_w = count
        .as_ref()
        .map_or(0, |(_, words)| 1 + display_width(words));
    // A space at each end.
    let room = width.saturating_sub(2);

    let key = keys.get(*entry).filter(|key| !key.is_empty());
    let key = key.map_or_else(String::new, |key| format!("{key} "));
    let before = format!(" {name} · {word}: ");
    let around = display_width(&before) - 1 + display_width(&key) + count_w;
    let agent_room = room.saturating_sub(around);
    let agent_w = display_width(agent);
    let mut after = String::new();
    let mut parts = if agent_w.min(AGENT_LEAST) <= agent_room {
        if around + agent_w + display_width(all_keys) <= room {
            all_keys.clone_into(&mut after);
        }
        vec![
            part(None, Part::Plain, before),
            part(Some(*entry), Part::Key, key),
            part(Some(*entry), Part::Plain, cut_end(agent, agent_room)),
        ]
    } else {
        let left = room.saturating_sub(display_width(&format!(" · {word}")) + count_w);
        if left == 0 || (is_inside && display_width(name) > left) {
            return None;
        }
        vec![
            part(None, Part::Plain, format!(" {} · ", cut_end(name, left))),
            part(Some(*entry), Part::Plain, word.to_owned()),
        ]
    };
    if let Some((entry, words)) = count {
        parts.push(part(None, Part::Plain, " ".to_owned()));
        parts.push(part(Some(entry), Part::Plain, words));
    }
    parts.push(part(None, Part::Plain, format!("{after} ")));
    Some(HeadRow { parts })
}

#[cfg(test)]
mod tests {
    use super::super::head::{Facts, ON_IT};
    use super::*;

    /// What a head of `agents` agents under `heading`, the first named `agent`,
    /// has.
    fn head(heading: &'static str, agent: &str, agents: usize) -> Vec<HeadLine> {
        let mut head = vec![
            HeadLine::Heading(heading),
            HeadLine::Agent {
                entry: 0,
                name: agent.to_owned(),
                facts: Facts::default(),
            },
        ];
        if agents > 1 {
            let more = agents - 1;
            head.push(HeadLine::More { entry: 1, more });
        }
        head
    }

    /// In every box, from the least to one 200 columns wide, a claim is said,
    /// with its count, and nothing runs into the corner.
    #[test]
    fn a_claim_and_its_count_are_said_at_every_width() {
        let long = "a_long_name_".repeat(12);
        let names = [
            "a.rs",
            ".",
            " ",
            "",
            " · claimed",
            "数据处理的文件名",
            &long,
        ];
        let mut wrong = Vec::new();
        for (heading, word) in [(ON_IT, "claimed"), (INSIDE, "claimed inside")] {
            for (name, agent, agents) in names.iter().flat_map(|name| {
                let each = names
                    .iter()
                    .flat_map(|agent| [1, 2, 10].map(|n| (*agent, n)));
                each.map(move |(agent, n)| (*name, agent, n))
            }) {
                let head = head(heading, agent, agents);
                let title = format!("{name} · ? all keys");
                for (width, key) in (22..=198).flat_map(|w| ["^a 1", ""].map(|key| (w, key))) {
                    let row = lay_out(&title, name, &head, &[key, ""], width);
                    let text: String = row.parts.iter().map(|part| part.text.as_str()).collect();
                    let words = text.strip_prefix(&format!(" {name}")).unwrap_or(&text);
                    let count = format!(" +{} ", agents - 1);
                    let is_whole = display_width(&text) <= width
                        && words.contains(word)
                        && (agents == 1 || words.contains(&count));
                    if !is_whole {
                        wrong.push(format!("{width}: {text:?} of {agents}"));
                    }
                }
            }
        }
        let some = &wrong[..wrong.len().min(12)];
        assert!(
            wrong.is_empty(),
            "{} wrong:\n{}",
            wrong.len(),
            some.join("\n")
        );
    }
}
