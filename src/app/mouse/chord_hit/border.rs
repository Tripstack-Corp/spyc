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
