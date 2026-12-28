//! How much a view of a file may take, and who still wants it.
//!
//! A file can grow many times over as it is laid out: each row of a deep list
//! or of nested JSON starts with its indent, and each coloured word is a span
//! of its own. So whatever lays one out spends a [`Room`] as it goes, and
//! stops where that ends rather than where the memory does. It stops too once
//! nobody wants the view (`Esc`).
//!
//! The room is a share of the file's size, so what a view may take grows no
//! faster than its file.

use std::sync::Weak;

use ratatui::text::{Line, Span};

/// What a view may take for each byte of its file: code takes some 45, the densest JSON 173, brackets 120 deep 440.
const FOR_EACH_BYTE: usize = 200;

/// What the view of any file may take, however small.
const AT_LEAST: usize = 1024 * 1024;

/// Why a view isn't laid out to its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    /// It takes more than its room.
    Full,
    /// Nobody wants it any more.
    GivenUp,
}

/// The room left to a view being built.
#[derive(Debug, Clone)]
pub struct Room {
    left: usize,
    /// The view is wanted for as long as somebody holds this.
    wanted: Option<Weak<()>>,
}

impl Room {
    /// For the view of a file of `size` bytes.
    pub const fn for_file(size: usize) -> Self {
        Self {
            left: size.saturating_mul(FOR_EACH_BYTE).saturating_add(AT_LEAST),
            wanted: None,
        }
    }

    /// For text of spyc's own, or of a size already held to.
    pub const fn endless() -> Self {
        Self {
            left: usize::MAX,
            wanted: None,
        }
    }

    /// The same room, until nobody holds `wanted`.
    pub fn while_held(self, wanted: &Weak<()>) -> Self {
        Self {
            wanted: Some(wanted.clone()),
            ..self
        }
    }

    /// Whether the view is still wanted.
    pub fn wanted(&self) -> Result<(), Stop> {
        match &self.wanted {
            Some(wanted) if wanted.strong_count() == 0 => Err(Stop::GivenUp),
            _ => Ok(()),
        }
    }

    /// Whether there is room for `bytes` more, none of them spent.
    pub fn has_for(&self, bytes: usize) -> Result<(), Stop> {
        self.wanted()?;
        (bytes <= self.left).then_some(()).ok_or(Stop::Full)
    }

    /// Whether there is room for the lines of `text`, which take no less than
    /// this once they are coloured.
    pub fn has_for_lines_of(&self, text: &str) -> Result<(), Stop> {
        let line = size_of::<Line<'_>>() + size_of::<Span<'_>>();
        self.has_for(text.len() + text.lines().count() * line)
    }

    /// Spend `bytes`.
    pub fn take(&mut self, bytes: usize) -> Result<(), Stop> {
        self.wanted()?;
        let left = self.left.checked_sub(bytes);
        self.left = left.unwrap_or(0);
        left.map(|_| ()).ok_or(Stop::Full)
    }

    /// Spend what `line` takes.
    pub fn take_line(&mut self, line: &Line<'_>) -> Result<(), Stop> {
        let span = |span: &Span<'_>| size_of_val(span) + span.content.len();
        self.take(size_of_val(line) + line.spans.iter().map(span).sum::<usize>())
    }
}

/// The lines laid out so far, in a room. Past its end none is kept, and
/// [`Rows::stopped`] says why.
pub struct Rows<'r> {
    lines: Vec<Line<'static>>,
    room: &'r mut Room,
    stop: Option<Stop>,
}

impl<'r> Rows<'r> {
    pub const fn new(room: &'r mut Room) -> Self {
        Self {
            lines: Vec::new(),
            room,
            stop: None,
        }
    }

    pub fn push(&mut self, line: Line<'static>) {
        if self.stop.is_some() {
            return;
        }
        match self.room.take_line(&line) {
            Ok(()) => self.lines.push(line),
            Err(stop) => self.stop = Some(stop),
        }
    }

    pub fn pop(&mut self) {
        self.lines.pop();
    }

    /// Add what `lay_out` makes, which spends the room itself. `None` when it
    /// has nothing to add.
    pub fn extend_with(
        &mut self,
        lay_out: impl FnOnce(&mut Room) -> Result<Option<Vec<Line<'static>>>, Stop>,
    ) -> Option<()> {
        if self.stop.is_some() {
            return Some(());
        }
        match lay_out(self.room) {
            Ok(lines) => self.lines.extend(lines?),
            Err(stop) => self.stop = Some(stop),
        }
        Some(())
    }

    /// Why no more is laid out, if so.
    pub fn stopped(&self) -> Result<(), Stop> {
        self.stop.map_or_else(|| self.room.wanted(), Err)
    }

    pub fn into_lines(self) -> Vec<Line<'static>> {
        self.lines
    }
}

impl std::ops::Deref for Rows<'_> {
    type Target = [Line<'static>];

    fn deref(&self) -> &Self::Target {
        &self.lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn a_room_ends_and_stays_ended() {
        let mut room = Room::for_file(0);
        assert_eq!(room.take(AT_LEAST), Ok(()));
        assert_eq!(room.take(1), Err(Stop::Full));
        assert_eq!(room.take(1), Err(Stop::Full));
        let mut room = Room::for_file(usize::MAX);
        assert_eq!(room.take(usize::MAX), Ok(()), "no overflow");
    }

    /// Empty lines aren't free: a file may hold nothing else.
    #[test]
    fn rows_are_kept_up_to_the_end_of_the_room() {
        let mut room = Room::for_file(0);
        let mut rows = Rows::new(&mut room);
        let mut pushed = 0;
        while rows.stopped().is_ok() && pushed < AT_LEAST {
            rows.push(Line::default());
            pushed += 1;
        }
        assert_eq!(rows.stopped(), Err(Stop::Full));
        assert_eq!(rows.len(), pushed - 1);
        assert!(rows.len() * size_of::<Line<'_>>() <= AT_LEAST);
        rows.push(Line::default());
        assert_eq!(rows.len(), pushed - 1, "none after the end");
    }

    #[test]
    fn asking_for_room_spends_none() {
        let room = Room::for_file(0);
        for _ in 0..2 {
            assert_eq!(room.has_for(AT_LEAST), Ok(()));
        }
        assert_eq!(room.has_for(AT_LEAST + 1), Err(Stop::Full));
        assert_eq!(room.has_for_lines_of(&"\n".repeat(1000)), Ok(()));
        let many = "\n".repeat(AT_LEAST / 20);
        assert_eq!(room.has_for_lines_of(&many), Err(Stop::Full));
    }

    #[test]
    fn a_view_nobody_wants_stops_at_once() {
        let wanted = Arc::new(());
        let mut room = Room::endless().while_held(&Arc::downgrade(&wanted));
        assert_eq!(room.take(1), Ok(()));
        drop(wanted);
        assert_eq!(room.take(1), Err(Stop::GivenUp));
        assert_eq!(Rows::new(&mut room).stopped(), Err(Stop::GivenUp));
    }
}
