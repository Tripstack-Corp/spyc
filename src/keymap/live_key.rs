//! The key that does what a row says, as the user has the keys bound: what an
//! object's menu, a which-key row's hint and `?` name. A user binding is for
//! one key and wins on a key's first press, never mid-chord, so a default is
//! gone once its first key is bound to something else.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::action::Action;
use super::user::{BoundAction, UserKeymap};

/// Where a key is named.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// An object's menu over the file list: the user's own key is the one to
    /// teach.
    List,
    /// An object's menu over the pane, where only the `^a` keys and `^z` reach
    /// spyc: a key for the list says `(list)`.
    Pane,
    /// A chord's own popup, whose keys the user is already typing.
    Chord,
}

/// The key that fires `action` under `user`, where a default row names `keys`.
/// `None` when no key does.
pub fn live_key(keys: &str, action: &Action, user: &UserKeymap, place: Place) -> Option<String> {
    let bare = keys.trim_end_matches(" (list)");
    let note = if place == Place::Pane { " (list)" } else { "" };
    // The pane's keys reach the keymap through `^a` alone.
    let past_the_keymap = place == Place::Pane && bare == keys && !keys.starts_with("^a ");
    let default = (past_the_keymap || is_live(bare, action, user)).then(|| keys.to_string());
    let own = user
        .key_for(action)
        .map(|chord| format!("{}{note}", chord.display()));
    let default_first = match place {
        Place::List => false,
        Place::Pane => bare == keys,
        Place::Chord => true,
    };
    let found = if default_first {
        default.or(own)
    } else {
        own.or(default)
    };
    // `^a Space` is the leader too.
    let ctrl_a = KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL);
    found.or_else(|| {
        (bare.starts_with("Space ") && user.find(&ctrl_a).is_none()).then(|| format!("^a {bare}"))
    })
}

/// Whether `keys`, a default for `action`, still fires it: its first key is
/// not the user's, or is bound to the same.
fn is_live(keys: &str, action: &Action, user: &UserKeymap) -> bool {
    first_key(keys)
        .and_then(|(_, press)| user.find(&press))
        .is_none_or(|bound| matches!(bound, BoundAction::Plain(a) if a == action))
}

/// The first key of `keys` as spyc writes them (`gd`, `g d`, `^a z`,
/// `Space w l`, `m{a-z}`): as written, and its press. `None` for a `:`
/// command, a range, and what is no key.
pub fn first_key(keys: &str) -> Option<(&str, KeyEvent)> {
    let word = keys.split_whitespace().next()?;
    let plain = |code| KeyEvent::new(code, KeyModifiers::NONE);
    let named = match word {
        "Enter" => Some(KeyCode::Enter),
        "Space" => Some(KeyCode::Char(' ')),
        "Tab" => Some(KeyCode::Tab),
        "Esc" => Some(KeyCode::Esc),
        "Home" => Some(KeyCode::Home),
        "End" => Some(KeyCode::End),
        "PageUp" => Some(KeyCode::PageUp),
        "PageDown" => Some(KeyCode::PageDown),
        "↑" => Some(KeyCode::Up),
        "↓" => Some(KeyCode::Down),
        "←" => Some(KeyCode::Left),
        "→" => Some(KeyCode::Right),
        _ => word
            .strip_prefix('F')
            .and_then(|n| n.parse().ok())
            .map(KeyCode::F),
    };
    if let Some(code) = named {
        return Some((word, plain(code)));
    }
    let chars: Vec<char> = word.chars().collect();
    match chars[..] {
        ['^', key] => Some((
            word,
            KeyEvent::new(
                KeyCode::Char(key.to_ascii_lowercase()),
                KeyModifiers::CONTROL,
            ),
        )),
        [':', _, ..] => None,
        [key] | [key, _] | [key, '{', ..] => {
            Some((&word[..key.len_utf8()], plain(KeyCode::Char(key))))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keymap::menu::{Target, every_target, menu_for};
    use crate::keymap::{ChordEntry, Resolver, ResolverOutcome};
    use std::collections::BTreeSet;

    fn keymap(lines: &[&str]) -> UserKeymap {
        UserKeymap::from_bindings(
            lines
                .iter()
                .map(|line| crate::config::dsl::parse(line).unwrap().unwrap())
                .collect(),
        )
    }

    /// The presses `keys` stands for, a row's or the user's (`<F5>`).
    fn presses(keys: &str) -> Vec<KeyEvent> {
        let keys = keys.trim_end_matches(" (list)");
        let mut out = Vec::new();
        for word in keys.split_whitespace() {
            let word = word.trim_start_matches('<').trim_end_matches('>');
            let (written, press) = first_key(word).unwrap_or_else(|| panic!("{keys}: {word}"));
            out.push(press);
            let rest = word[written.len()..].chars();
            out.extend(rest.map(|c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)));
        }
        out
    }

    /// Whatever the user has bound, a row's key fires the row's action when
    /// typed, and a row shows none only where no default is left.
    #[test]
    fn every_menu_rows_live_key_fires_its_action() {
        let g_and_e = vec!["unmap g", "map e git_blame", "map <F5> git_diff"];
        for (lines, lost) in [
            (vec![], Some(vec![])),
            (g_and_e, Some(vec!["e", "gM", "gr"])),
            (vec!["map <Space> down", "map Y yank_prompt"], Some(vec![])),
            // Every key of the pane's and the leader's.
            (vec!["map ^A home", "map <Space> down"], None),
        ] {
            let user = keymap(&lines);
            let (mut checked, mut keyless) = (0, BTreeSet::new());
            for target in every_target() {
                let place = match target {
                    Target::PaneTab(_) | Target::Divider(_) | Target::VDivider(_) => Place::Pane,
                    _ => Place::List,
                };
                for row in menu_for(target) {
                    let ChordEntry::Act(keys, action) = row else {
                        panic!("{target:?}: {row:?}");
                    };
                    let Some(key) = live_key(keys, &action, &user, place) else {
                        keyless.insert(keys);
                        continue;
                    };
                    if key.starts_with(':') || key == "^z" {
                        continue;
                    }
                    let mut resolver = Resolver::new();
                    let fired = presses(&key)
                        .into_iter()
                        .map(|press| resolver.feed(press, &user))
                        .last();
                    let (default, own) = (
                        ResolverOutcome::Action(action.clone()),
                        ResolverOutcome::User(BoundAction::Plain(action)),
                    );
                    assert!(
                        fired == Some(default) || fired == Some(own),
                        "{lines:?}: {key} for {keys} fires {fired:?}"
                    );
                    checked += 1;
                }
            }
            assert!(checked > 300, "{lines:?}: only {checked} rows checked");
            match lost {
                Some(lost) => assert_eq!(keyless, BTreeSet::from_iter(lost), "{lines:?}"),
                None => assert!(
                    keyless
                        .iter()
                        .all(|k| k.starts_with("^a ") || k.starts_with("Space ")),
                    "{lines:?}: no key for {keyless:?}"
                ),
            }
        }
    }

    /// The user's key is named where the list has the keyboard; over the pane
    /// and in a chord's popup, a default that works comes first.
    #[test]
    fn the_key_named_depends_on_where() {
        let user = keymap(&["map x pane_close_tab", "map b git_blame", "map b down"]);
        let close = |place| live_key("^a x", &Action::PaneCloseTab, &user, place);
        assert_eq!(close(Place::List).as_deref(), Some("x"));
        assert_eq!(close(Place::Pane).as_deref(), Some("^a x"));
        assert_eq!(close(Place::Chord).as_deref(), Some("^a x"));
        // A binding a later one took is nobody's key.
        let blame = live_key("gb", &Action::GitBlame, &user, Place::List);
        assert_eq!(blame.as_deref(), Some("gb"));

        let user = keymap(&["map ^A down", "map x pane_close_tab"]);
        let close = |place| live_key("^a x", &Action::PaneCloseTab, &user, place);
        assert_eq!(close(Place::Pane).as_deref(), Some("x (list)"));
        assert_eq!(close(Place::Chord).as_deref(), Some("x"));
        let zoom = live_key("^a z", &Action::TogglePaneZoom, &user, Place::Pane);
        assert_eq!(zoom, None);
        // The pane's own.
        let suspend = live_key("^z", &Action::PaneToggleSuspend, &user, Place::Pane);
        assert_eq!(suspend.as_deref(), Some("^z"));
    }

    #[test]
    fn the_first_key_as_written() {
        for (keys, written) in [
            ("gd", Some("g")),
            ("g d", Some("g")),
            ("^a z", Some("^a")),
            ("Space w l|n|d", Some("Space")),
            ("m{a-z}", Some("m")),
            ("F10", Some("F10")),
            ("F", Some("F")),
            ("!!", Some("!")),
            (":", Some(":")),
            (":q", None),
            (":exec", None),
            ("0–9 <motion>", None),
            ("Ctrl+drag (pane)", None),
        ] {
            assert_eq!(first_key(keys).map(|(w, _)| w), written, "{keys}");
        }
    }
}
