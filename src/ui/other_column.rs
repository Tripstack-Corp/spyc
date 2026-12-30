//! The words for the other column's host on the status bar: `buildbox:/srv`,
//! cut to the room the bar has left. The host comes first, as it is what the
//! column's own rows don't say. The path gives way before it, from its start,
//! since its last folder tells more. A cut host could be another one's name, so
//! it is whole or not there.

use super::{display_truncate_tail, display_width};

/// The fewest columns of a folder's name that still tell something.
const LEAST_NAME: usize = 4;

/// `path` on `host` in `room` columns: `host:/srv/app`, else `host:…/app`, else
/// `host:…`; `None` where not even that fits.
pub fn fitted(host: &str, path: &str, room: usize) -> Option<String> {
    let named = display_width(host) + 1;
    if named + display_width(path) <= room {
        return Some(format!("{host}:{path}"));
    }
    let left = room.checked_sub(named + 1)?;
    let tail = display_truncate_tail(path, left);
    // Whole folders where one fits, else the end of the last one's name.
    let tail = match tail.find('/') {
        Some(at) => &tail[at..],
        None if display_width(tail) >= LEAST_NAME => tail,
        None => "",
    };
    Some(format!("{host}:…{tail}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_path_gives_way_from_its_start_and_the_host_never() {
        for (room, want) in [
            (40, Some("box:/srv/app/releases")),
            (21, Some("box:/srv/app/releases")),
            (20, Some("box:…/app/releases")),
            (18, Some("box:…/app/releases")),
            (17, Some("box:…/releases")),
            (14, Some("box:…/releases")),
            (13, Some("box:…releases")),
            (9, Some("box:…ases")),
            (8, Some("box:…")),
            (5, Some("box:…")),
            (4, None),
            (0, None),
        ] {
            let got = fitted("box", "/srv/app/releases", room);
            assert_eq!(got.as_deref(), want, "in {room}");
        }
        assert_eq!(fitted("box", "/", 5).as_deref(), Some("box:/"));
    }

    /// It never takes more than its room, also where a character is two wide.
    #[test]
    fn it_never_takes_more_than_its_room() {
        for room in 0..40 {
            if let Some(text) = fitted("box", "/srv/日本語/資料/日本語", room) {
                assert!(display_width(&text) <= room, "{text:?} in {room}");
                assert!(text.starts_with("box:"), "{text:?} in {room}");
            }
        }
    }
}
