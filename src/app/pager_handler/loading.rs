//! A large file, read into its pager behind the user's back: the first screen
//! of it comes at once and the rest lands under it, then its colours and its
//! other side (`m`). A worker reads it, so the loop never waits for the disk,
//! and each thing it sends costs the loop the lines in it and not the file.
//!
//! [`load`] is the worker's half and [`take_in`] the loop's. Off the loop
//! [`load_whole`] runs both, so a reload shows what an open does.
//!
//! The view says which load is its own ([`PagerView::loading`]). Wherever it is
//! kept, in a column, under the help or among the closed ones, the load goes on;
//! once it is dropped, the worker ends at its next send.

mod table;

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{Arc, Weak};

use ratatui::text::Line;

use super::closed::{back_to_a_row, found_again, look_again};
use super::file_view::{TAB_STOPS, hex_view, json_laid_out, markdown_side, plain_lines};
use crate::app::App;
use crate::fs::WakingSender;
use crate::fs::file_parts::{FileParts, Stamp};
use crate::ui::pager::PagerView;
use crate::ui::pager::below::OtherSide;
use crate::ui::pager::panel::Look;
use crate::ui::pager::table::rows::{Rows, is_table_path};
use crate::ui::plain_line;
use crate::ui::room::{Room, Stop};
use crate::ui::syntax::Highlighter;
use crate::ui::theme::Theme;

/// A file larger than this is read behind its pager. A smaller one is read as
/// it opens: that takes a millisecond or two and shows no half-filled view.
pub(super) const READ_BEHIND: u64 = 256 * 1024;

/// The largest file that gets colours, or its markdown or JSON laid out. Each
/// coloured word takes some fifty bytes beside its text.
const LAID_OUT: usize = 5 * 1024 * 1024;

/// The most of a CSV or TSV file that is shown as a table. Its rows take
/// little more memory than the file itself, unlike a text's lines.
const TABLE: u64 = 256 * 1024 * 1024;

/// What the first part and each later one read, in bytes.
const FIRST: usize = 64 * 1024;
const NEXT: usize = 1024 * 1024;

/// The most lines, and bytes of text, coloured at a time: what the loop takes
/// in at once, and what a closed view's worker may still do.
const COLOURED_AT_ONCE: (usize, usize) = (500, 64 * 1024);

/// The most of a file that is shown.
#[derive(Clone, Copy)]
pub(super) struct Limits {
    pub bytes: u64,
    pub lines: usize,
    /// The bytes of a table.
    pub table: u64,
}

impl Limits {
    /// The pager's own, or what a test put in their place on this thread.
    #[cfg_attr(
        not(test),
        expect(clippy::missing_const_for_fn, reason = "a test's isn't")
    )]
    pub(super) fn current() -> Self {
        #[cfg(test)]
        if let Some(limits) = TEST_LIMITS.get() {
            return limits;
        }
        Self {
            bytes: crate::fs::ops::MAX_PAGER_BYTES,
            lines: crate::fs::ops::MAX_PAGER_LINES,
            table: TABLE,
        }
    }
}

#[cfg(test)]
thread_local! {
    static TEST_LIMITS: std::cell::Cell<Option<Limits>> = const { std::cell::Cell::new(None) };
}

/// Run `body` with pagers that show no more than `bytes` and `lines` of a
/// file, so that a test needs no file of that size.
#[cfg(test)]
pub(in crate::app) fn with_limits<T>(bytes: u64, lines: usize, body: impl FnOnce() -> T) -> T {
    let before = TEST_LIMITS.replace(Some(Limits {
        bytes,
        lines,
        table: bytes,
    }));
    let done = body();
    TEST_LIMITS.set(before);
    done
}

/// The file to read and how to show it.
pub(super) struct Request {
    pub path: PathBuf,
    pub theme: Theme,
    /// Whether the file opens on its other side, if it has one: its markdown
    /// rendered, its JSON laid out, its rows as a table.
    pub other_side: bool,
    /// The columns markdown is wrapped to.
    pub width: u16,
    /// The outline that is to be beside it, which takes some of them.
    pub outline: Look,
    pub limits: Limits,
}

/// What a worker sends, in this order, but for what it leaves out.
pub enum Piece {
    /// A closed file to be read again is there, as this.
    Found(Option<Stamp>),
    /// More of the file. `first_again` when the last line sent was only the
    /// start of the first of these. `expected` is a guess at all the lines the
    /// file has.
    Text {
        lines: Vec<Line<'static>>,
        first_again: bool,
        expected: usize,
    },
    /// More of a table, whose fields `separator` parts. `expected` is as above.
    Rows {
        separator: u8,
        rows: Rows,
        expected: usize,
    },
    /// The file isn't a table after all. Its text comes next.
    NotATable,
    /// All of the text is sent. `changed` when the file did as it was read
    /// ([`FileParts::changed`]).
    End {
        not_utf8: bool,
        cut: Option<Line<'static>>,
        changed: bool,
        file: Option<Stamp>,
    },
    /// The file is binary after all.
    Instead(Box<PagerView>),
    Side(Option<Box<OtherSide>>),
    /// Its other side or its colours would take too much (`ui::room`): the
    /// text without either, if some of it has colours already.
    Plain(Option<Vec<Line<'static>>>),
    Colours {
        other: bool,
        from: usize,
        lines: Vec<Line<'static>>,
    },
    /// The worker is done.
    Done,
    /// It couldn't read the file, or the rest of it.
    Failed(String),
}

/// A load whose view is open, on the project whose view it is.
pub struct FileLoad {
    id: u32,
    pieces: Receiver<Piece>,
    /// The worker lays a file out only while somebody holds this.
    _wanted: Arc<()>,
}

/// The text a view shows, whose colours and other side are still to come.
pub(in crate::app) struct ToLayOut {
    /// By the name the file has where it is.
    request: Request,
    text: String,
}

impl ToLayOut {
    /// A view of `text`, all that is read of the file `request` names, without
    /// its colours, and what is left to do for it.
    pub(super) fn plain(request: Request, text: String) -> (PagerView, Self) {
        let name = name_of(&request.path);
        // As `Lines` makes them, whose `\r` stays in a file that has colours.
        let lines = if Highlighter::for_file(&name, text.lines().next()).is_some() {
            uncoloured_lines(&text)
        } else {
            plain_lines(&text)
        };
        let mut view = PagerView::new_styled(name, lines);
        view.tab_stops = Some(TAB_STOPS);
        (view, Self { request, text })
    }

    /// Whether it is done as fast as the text is shown.
    pub(super) const fn is_small(&self) -> bool {
        self.text.len() as u64 <= READ_BEHIND
    }

    /// Do it on this thread, into the `view` it is of.
    pub(super) fn finish(&self, view: &mut PagerView, wanted: &Weak<()>) {
        view.start_laying_out(0, self.request.other_side);
        self.send(wanted, &mut |piece| {
            take_in(view, piece);
            true
        });
        view.loading = None;
    }

    fn send(&self, wanted: &Weak<()>, send: &mut dyn FnMut(Piece) -> bool) {
        let name = name_of(&self.request.path);
        let colours = Highlighter::for_file(&name, self.text.lines().next());
        let room = Room::for_file(self.text.len()).while_held(wanted);
        lay_out(&self.request, &name, &self.text, colours, room, send);
    }
}

/// `text`'s lines without colours, as those with them are: a `\r` stays.
fn uncoloured_lines(text: &str) -> Vec<Line<'static>> {
    let line = |line: &str| plain_line(line.strip_suffix('\n').unwrap_or(line).to_owned());
    text.split_inclusive('\n').map(line).collect()
}

/// Whether the file at `path` has another side that is the one to open on.
pub(super) fn opens_on_its_other_side(path: &Path, open_as_rendered: bool) -> bool {
    crate::ui::json::is_json_path(path)
        || is_table_path(path)
        || (open_as_rendered && crate::ui::markdown::is_markdown_path(path))
}

/// Whether the pager shows all of the file at `path`, `size` bytes long. The
/// start of one too long for text is looked at, as a table has more room.
pub(super) fn has_room_for(path: &Path, size: u64) -> bool {
    let limits = Limits::current();
    size <= limits.bytes || (size <= limits.table && is_table_path(path) && table::is_one(path))
}

fn name_of(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default();
    name.to_string_lossy().into_owned()
}

/// An empty view of the file at `path` that load `id` is to fill.
pub(super) fn empty_view(path: &Path, id: u32, other_side: bool) -> PagerView {
    let mut view = PagerView::new_styled(name_of(path), Vec::new());
    view.tab_stops = Some(TAB_STOPS);
    view.source_path = Some(path.to_path_buf());
    view.start_loading(id, other_side);
    view
}

/// The view of a large file, read on this thread.
pub(super) fn load_whole(request: &Request) -> Result<PagerView, String> {
    let mut view = empty_view(&request.path, 0, request.other_side);
    let wanted = Arc::new(());
    let taken = load(request, NEXT, &Arc::downgrade(&wanted), &mut |piece| {
        take_in(&mut view, piece);
        true
    });
    taken?;
    view.loading = None;
    Ok(view)
}

/// The lines of a file, made of its text as it comes.
struct Lines {
    /// The start of a line whose end isn't in yet, in the parts it came in.
    /// They are put together once, with room for just that: a buffer that
    /// grows with the line is a larger allocation at each step, and macOS
    /// keeps every one of them.
    open: Vec<String>,
    /// How much of `open` was sent, when it was.
    sent: Option<usize>,
    /// The `\r` of a Windows line break stays, as it does in coloured lines.
    keep_cr: bool,
    /// The lines sent, `open` not counted.
    count: usize,
    /// All of the text while it is short enough to lay out and colour.
    whole: Option<String>,
}

impl Lines {
    /// Take in `text`: the lines to send, and whether the first of them starts
    /// with the last one sent before.
    fn feed(&mut self, text: &str) -> Option<(Vec<Line<'static>>, bool)> {
        let first_again = self.sent.is_some();
        let mut lines = Vec::new();
        if let Some(whole) = &mut self.whole {
            whole.push_str(text);
        }
        for piece in text.split_inclusive('\n') {
            let end = piece.strip_suffix('\n');
            let part = end.unwrap_or(piece);
            if !part.is_empty() {
                self.open.push(part.to_owned());
            }
            if end.is_some() {
                let mut line = self.take_open();
                if !self.keep_cr && line.ends_with('\r') {
                    line.pop();
                }
                lines.push(plain_line(line));
                self.count += 1;
            }
        }
        if self
            .whole
            .as_ref()
            .is_some_and(|text| text.len() > LAID_OUT)
        {
            self.whole = None;
        }
        // The start of a long line is sent again only once it is twice as
        // long, or a line of 20 MB would be copied twenty times.
        let open = self.open_len();
        if open > 0 && (!lines.is_empty() || open >= 2 * self.sent.unwrap_or(0)) {
            lines.push(plain_line(self.open.concat()));
            self.sent = Some(open);
        }
        (!lines.is_empty()).then_some((lines, first_again))
    }

    /// The last line, if the file doesn't end in a line break and not all of
    /// it was sent.
    fn finish(&mut self) -> Option<(Vec<Line<'static>>, bool)> {
        let sent = self.sent;
        if self.open.is_empty() {
            return None;
        }
        self.count += 1;
        if sent == Some(self.open_len()) {
            return None;
        }
        Some((vec![plain_line(self.take_open())], sent.is_some()))
    }

    fn open_len(&self) -> usize {
        self.open.iter().map(String::len).sum()
    }

    fn take_open(&mut self) -> String {
        self.sent = None;
        let line = match self.open.len() {
            1 => self.open.pop().unwrap_or_default(),
            _ => self.open.concat(),
        };
        self.open.clear();
        line
    }
}

/// Read the file and `send` what the view is made of, `part` bytes at a time
/// after the first. It ends early, and quietly, once `send` says that no one
/// is there.
pub(super) fn load(
    request: &Request,
    part: usize,
    wanted: &Weak<()>,
    send: &mut dyn FnMut(Piece) -> bool,
) -> Result<(), String> {
    let failed = |e: std::io::Error| format!("read {}: {e}", request.path.display());
    let read = crate::state::private::member_path(&request.path)
        .map_err(|e| format!("{}: {e:#}", request.path.display()))?;
    #[cfg(test)]
    crate::fs::read_watch::on_read(&read);
    let name = name_of(&request.path);
    let binary = || {
        let view = hex_view(&read, &name, &request.theme)?;
        Ok::<_, String>(Piece::Instead(Box::new(view)))
    };
    if request.other_side
        && is_table_path(&request.path)
        && table::load(request, &read, part, send)?
    {
        return Ok(());
    }
    let size = std::fs::metadata(&read).map_or(0, |m| m.len());
    let mut parts = FileParts::open(&read, request.limits.bytes).map_err(failed)?;
    let mut colours = None;
    let mut lines = Lines {
        open: Vec::new(),
        sent: None,
        keep_cr: false,
        count: 0,
        whole: (size <= LAID_OUT as u64).then(|| String::with_capacity(size as usize)),
    };
    let (mut taken, mut expected, mut too_many) = (0, 0, false);
    while let Some(text) = parts
        .next(if taken == 0 { FIRST.min(part) } else { part })
        .map_err(failed)?
    {
        if parts.is_binary() {
            send(binary()?);
            return Ok(());
        }
        if taken == 0 && size <= LAID_OUT as u64 {
            colours = Highlighter::for_file(&name, text.lines().next());
            lines.keep_cr = colours.is_some();
        }
        taken += text.len();
        let Some((mut new, first_again)) = lines.feed(&text) else {
            continue;
        };
        if expected == 0 {
            let whole = size.min(request.limits.bytes) as usize;
            let lines = (whole / taken.max(1) + 1).saturating_mul(new.len());
            expected = lines.min(request.limits.lines);
        }
        let over = lines.count.saturating_sub(request.limits.lines);
        too_many = over > 0;
        if too_many {
            let open = usize::from(lines.sent.is_some());
            new.truncate(new.len() - open - over);
        }
        let text = Piece::Text {
            lines: new,
            first_again,
            expected,
        };
        if !send(text) {
            return Ok(());
        }
        if too_many {
            break;
        }
    }
    if !too_many
        && let Some((new, first_again)) = lines.finish()
        && !send(Piece::Text {
            lines: new,
            first_again,
            expected,
        })
    {
        return Ok(());
    }
    let cut = too_many || parts.cut;
    let shown = lines.count.min(request.limits.lines);
    let end = Piece::End {
        not_utf8: parts.not_utf8,
        cut: cut.then(|| cut_line(shown, "lines", size, &request.theme)),
        changed: parts.changed(),
        file: parts.stamp,
    };
    if !send(end) {
        return Ok(());
    }
    match lines.whole.filter(|_| !cut) {
        Some(text) => {
            let room = Room::for_file(text.len()).while_held(wanted);
            lay_out(request, &name, &text, colours, room, send);
        }
        None => {
            send(Piece::Side(None));
        }
    }
    Ok(())
}

/// What a view that doesn't hold the whole file says at its end.
fn cut_line(count: usize, what: &str, size: u64, theme: &Theme) -> Line<'static> {
    let style = ratatui::style::Style::default()
        .fg(theme.pick)
        .add_modifier(ratatui::style::Modifier::BOLD);
    let said = format!(
        "[truncated at {count} {what} · {} MB total · press p to open in $PAGER]",
        size / (1024 * 1024)
    );
    Line::styled(said, style)
}

/// Send the file's other side if it has one, then the colours of both, those
/// of the one shown first before the other's. A file that takes more than its
/// share of the memory (`ui::room`) is plain text instead, and of one nobody
/// wants any more nothing comes.
fn lay_out(
    request: &Request,
    name: &str,
    text: &str,
    colours: Option<Highlighter>,
    mut room: Room,
    send: &mut dyn FnMut(Piece) -> bool,
) {
    let (side, laid_out) = match other_side(request, text, &mut room) {
        Ok(sides) => sides,
        Err(Stop::GivenUp) => return,
        Err(Stop::Full) => {
            send(Piece::Plain(None));
            return;
        }
    };
    if !send(Piece::Side(side.map(Box::new))) {
        return;
    }
    if let Some(laid_out) = laid_out
        && let Some(colours) = Highlighter::for_file(name, laid_out.lines().next())
    {
        match colour(&laid_out, colours, true, &mut room, send) {
            Ok(true) => {}
            Ok(false) | Err(Stop::GivenUp) => return,
            Err(Stop::Full) => {
                send(Piece::Plain(None));
                return;
            }
        }
    }
    if let Some(colours) = colours
        && colour(text, colours, false, &mut room, send) == Err(Stop::Full)
    {
        send(Piece::Plain(Some(uncoloured_lines(text))));
    }
}

/// The file's other side if it has one, and its JSON laid out, in `room`.
fn other_side(
    request: &Request,
    text: &str,
    room: &mut Room,
) -> Result<(Option<OtherSide>, Option<String>), Stop> {
    let laid_out = json_laid_out(&request.path, text, room)?.filter(|laid_out| laid_out != text);
    if let Some(laid_out) = laid_out {
        // Its colours take the place of these lines, and spend what both do.
        room.has_for_lines_of(&laid_out)?;
        let side = OtherSide {
            lines: plain_lines(&laid_out),
            mermaid_blocks: Vec::new(),
            fold: None,
        };
        return Ok((Some(side), Some(laid_out)));
    }
    if !crate::ui::markdown::is_markdown_path(&request.path) {
        return Ok((None, None));
    }
    let (theme, width) = (&request.theme, request.width);
    let side = markdown_side(text, theme, width, request.outline, room)?;
    Ok((Some(side), None))
}

/// Send `text`'s lines in colour, a piece at a time, for as long as there is
/// `room`. `false` once no one is there to take them.
fn colour(
    text: &str,
    mut colours: Highlighter,
    other: bool,
    room: &mut Room,
    send: &mut dyn FnMut(Piece) -> bool,
) -> Result<bool, Stop> {
    let (most_lines, most_bytes) = COLOURED_AT_ONCE;
    let (mut rest, mut from) = (text, 0);
    while !rest.is_empty() {
        let (mut end, mut count) = (0, 0);
        for line in rest.split_inclusive('\n').take(most_lines) {
            end += line.len();
            count += 1;
            if end > most_bytes {
                break;
            }
        }
        let Some(lines) = colours.lines(&rest[..end]) else {
            return Ok(true);
        };
        for line in &lines {
            room.take_line(line)?;
        }
        if !send(Piece::Colours { other, from, lines }) {
            return Ok(false);
        }
        rest = &rest[end..];
        from += count;
    }
    Ok(true)
}

/// Take `piece` into its `view`. Whether the screen may show it.
fn take_in(view: &mut PagerView, piece: Piece) -> bool {
    if matches!(
        piece,
        Piece::Text { .. } | Piece::Rows { .. } | Piece::End { .. } | Piece::Instead(_)
    ) {
        view.let_go = None;
    }
    match piece {
        Piece::Found(file) => found_again(view, file.as_ref()),
        Piece::Failed(why) if view.let_go.is_some() => back_to_a_row(view, &why),
        Piece::Text {
            lines,
            first_again,
            expected,
        } => {
            // Room for all of them once, since growing it moves every line.
            if expected > view.lines.capacity() {
                view.lines
                    .reserve(expected - view.lines.len().min(expected));
            }
            view.line_count_hint = Some(expected);
            view.append(lines, first_again);
        }
        Piece::Rows {
            separator,
            rows,
            expected,
        } => {
            view.line_count_hint = Some(expected);
            view.append_rows(separator, rows);
        }
        Piece::NotATable => view.show_as_text(),
        Piece::End {
            not_utf8,
            cut,
            changed,
            file,
        } => {
            view.file = file;
            if let Some(line) = cut {
                view.title.push_str(" \u{26a0} truncated");
                view.flash = Some("truncated · press p for the full file in $PAGER".into());
                view.say_it_ends_here(line);
            }
            if not_utf8 {
                view.title.push_str(crate::ui::pager::NOT_UTF8);
                view.not_utf8 = true;
            }
            view.line_count_hint = None;
            view.no_more_below();
            if changed {
                view.title.push_str(" \u{26a0} changed as it was read");
                view.flash =
                    Some("the file changed as it was read: close and open it again".into());
            }
        }
        Piece::Instead(other) => {
            view.line_count_hint = None;
            view.show_instead(*other);
        }
        Piece::Side(Some(side)) => view.add_other_side(*side),
        Piece::Side(None) => view.no_other_side(),
        Piece::Plain(lines) => view.show_plain(lines),
        Piece::Colours { other, from, lines } => return view.colour(other, from, lines),
        Piece::Done => {
            view.loading = None;
            return false;
        }
        Piece::Failed(why) => {
            let lost = view.wait_no_more();
            view.say_it_ends_here(Line::from(format!("[the rest is missing: {why}]")));
            view.flash = Some(why);
            if lost {
                view.say_too("nothing was copied");
            }
            view.line_count_hint = None;
            view.no_other_side();
            view.no_more_below();
            view.loading = None;
        }
    }
    view.take_up_what_was_kept();
    true
}

impl App {
    /// An empty view of the large file at `path`, and a worker that fills it
    /// wherever it is then shown. A closed one read `again` is looked for first.
    pub(super) fn view_loading(
        &mut self,
        path: &Path,
        wrap_width: Option<u16>,
        other_side: bool,
        again: bool,
    ) -> PagerView {
        let request = Request {
            path: path.to_path_buf(),
            theme: self.view.theme.clone(),
            other_side,
            width: wrap_width
                .unwrap_or_else(|| crate::ui::pager::centered_body_width(self.view.term_size.0)),
            outline: self.outline_look(),
            limits: Limits::current(),
        };
        let id = self.start_load(move |wanted, to_view| {
            if again
                && to_view
                    .send(Piece::Found(look_again(&request.path)?))
                    .is_err()
            {
                return Ok(());
            }
            load(&request, NEXT, wanted, &mut |piece| {
                to_view.send(piece).is_ok()
            })
        });
        empty_view(path, id, other_side)
    }

    /// Have a worker do what is `left` for `view`, wherever it is then shown.
    pub(in crate::app) fn lay_out_behind(&mut self, view: &mut PagerView, left: ToLayOut) {
        let other_side = left.request.other_side;
        let id = self.start_load(move |wanted, to_view| {
            left.send(wanted, &mut |piece| to_view.send(piece).is_ok());
            Ok(())
        });
        view.start_laying_out(id, other_side);
    }

    /// Start a worker that sends the pieces of a view: the load's id.
    fn start_load(
        &mut self,
        work: impl FnOnce(&Weak<()>, &WakingSender<Piece>) -> Result<(), String> + Send + 'static,
    ) -> u32 {
        let id = self.runtime.next_stream_id;
        self.runtime.next_stream_id = id.wrapping_add(1);
        let (tx, pieces) = std::sync::mpsc::channel();
        let sender = || WakingSender::new(tx.clone(), self.make_pager_stream_wake());
        let (to_view, at_the_end) = (sender(), sender());
        let cooking = self.start_cooking();
        let wanted = Arc::new(());
        let still_wanted = Arc::downgrade(&wanted);
        crate::app::landing::spawn_worker(
            at_the_end,
            move || {
                let _cooking = cooking;
                work(&still_wanted, &to_view).map_or_else(Piece::Failed, |()| Piece::Done)
            },
            |message| Piece::Failed(format!("the read stopped: {message}")),
        );
        self.runtime.project_mut().file_loads.push(FileLoad {
            id,
            pieces,
            _wanted: wanted,
        });
        id
    }

    /// Take what the project's loads have sent into their views. A load whose
    /// view is gone is dropped, which ends its worker. Whether the screen
    /// changed.
    pub(crate) fn drain_file_loads(&mut self) -> bool {
        let (mut changed, mut left_a_copy) = (false, false);
        let active = self.active_pager_ref().map(std::ptr::from_ref);
        for load in std::mem::take(&mut self.runtime.project_mut().file_loads) {
            let Some(view) = self.view.project_mut().view_of_load(load.id) else {
                continue;
            };
            let over = loop {
                match load.pieces.try_recv() {
                    Ok(Piece::Failed(why)) if view.has_nothing_yet() && view.let_go.is_none() => {
                        self.close_unread_view(load.id, why);
                        changed = true;
                        break true;
                    }
                    Ok(piece) => {
                        changed |= take_in(view, piece);
                        // Keys may not act that were pressed for a view the
                        // user has left.
                        if active != Some(std::ptr::from_ref(view)) {
                            let copies = view.holds_a_copy();
                            left_a_copy |= !view.take_due_keys().is_empty() && copies;
                        }
                    }
                    Err(TryRecvError::Empty) => break false,
                    Err(TryRecvError::Disconnected) => break true,
                }
            };
            if !over {
                self.runtime.project_mut().file_loads.push(load);
            }
        }
        if left_a_copy {
            self.say_left_too_early();
        }
        changed
    }

    /// Close the view of load `id`, none of whose file could be read, and say
    /// `why`.
    fn close_unread_view(&mut self, id: u32, mut why: String) {
        // `why` says it, if a copy waited there.
        self.view.asked_copy = None;
        let is_it = |view: &Option<PagerView>| {
            let loading = view.as_ref().and_then(|view| view.loading.as_ref());
            loading.is_some_and(|loading| loading.id == id)
        };
        let project = self.view.project_mut();
        if project
            .view_of_load(id)
            .is_some_and(PagerView::wait_no_more)
        {
            why.push_str(" · nothing was copied");
        }
        if is_it(&project.pager) {
            project.pager = None;
            self.unpin_overlay_column();
        } else if is_it(&project.pager_right) {
            project.pager_right = None;
        } else if let Some(view) = project.view_of_load(id) {
            take_in(view, Piece::Failed(why));
            return;
        }
        self.recompute_focus();
        self.view.needs_full_repaint = true;
        self.state.flash_error(why);
    }
}

#[cfg(test)]
mod feed_tests;

#[cfg(test)]
mod tests {
    use super::*;

    /// `text` in a file called `name`, read `part` bytes at a time.
    fn view_in_parts(name: &str, text: &[u8], part: usize, limits: Limits) -> PagerView {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(name);
        std::fs::write(&path, text).unwrap();
        let other_side = opens_on_its_other_side(&path, true);
        let mut view = empty_view(&path, 0, other_side);
        let request = Request {
            path,
            theme: Theme::default(),
            other_side,
            width: 80,
            outline: Look::default(),
            limits,
        };
        let send = &mut |piece| {
            take_in(&mut view, piece);
            true
        };
        let wanted = Arc::new(());
        load(&request, part, &Arc::downgrade(&wanted), send).unwrap();
        view
    }

    fn rows(view: &PagerView) -> Vec<String> {
        view.lines.iter().map(ToString::to_string).collect()
    }

    /// A line without colours has room for its one span and no more, which is
    /// most of what a large log takes beside its text.
    #[test]
    fn a_plain_line_holds_one_span() {
        let text = "a line of a log\n".repeat(1000) + "\nand the start of one";
        for part in [100, 3000, 1 << 20] {
            let view = view_in_parts("a.unknown", text.as_bytes(), part, Limits::current());
            assert_eq!(view.lines.len(), 1002);
            let room = |line: &Line<'_>| line.spans.capacity();
            assert_eq!(view.lines.iter().map(room).max(), Some(1));
        }
    }

    /// Wherever the parts end, the view has the file's lines: its tabs, a
    /// Windows line break as one, wide and odd characters whole, and a last
    /// line without a break.
    #[test]
    fn a_file_read_in_parts_of_any_size_has_the_same_lines() {
        let text = b"a\tbc\t\xe6\xbc\xa2\tx\r\n\r\n\n1234567\t8\tcaf\xe9 \rmid\nlast\t\xf0\x9f\x98\x80 one";
        let lines = [
            "a\tbc\t漢\tx",
            "",
            "",
            "1234567\t8\tcaf\u{fffd} \rmid",
            "last\t😀 one",
        ];
        for part in 1..=text.len() + 1 {
            let view = view_in_parts("notes.unknown", text, part, Limits::current());
            assert_eq!(rows(&view), lines, "in parts of {part}");
            assert!(view.not_utf8 && !view.streaming && !view.more_below());
        }
    }

    /// So does one cut at either limit, and it says where it ends.
    #[test]
    fn a_file_cut_at_a_limit_is_cut_there_in_parts_of_any_size() {
        let text = b"one\ntwo\nthree\nfour\n";
        for (bytes, lines, shown, said) in [
            (100, 2, &["one", "two"][..], "truncated at 2 lines"),
            (10, 100, &["one", "two", "th"][..], "truncated at 3 lines"),
            (19, 4, &["one", "two", "three", "four"][..], ""),
        ] {
            for part in 1..=text.len() + 1 {
                let view = view_in_parts(
                    "a.unknown",
                    text,
                    part,
                    Limits {
                        bytes,
                        lines,
                        table: bytes,
                    },
                );
                let mut rows = rows(&view);
                if !said.is_empty() {
                    let last = rows.pop().unwrap();
                    assert!(last.contains(said), "{last}, in parts of {part}");
                    assert_eq!(rows.pop().as_deref(), Some(""));
                }
                assert_eq!(rows, shown, "in parts of {part}");
                assert_eq!(view.title.contains("truncated"), !said.is_empty());
            }
        }
    }

    /// The colours, and both sides of a file that has two, come out the same.
    #[test]
    fn the_parts_change_no_colour_and_neither_side() {
        for (name, text) in [
            ("a.rs", "fn a() {\r\n\t/* one\n two */ 1\n}\n"),
            ("a.json", "{\"a\":[1,2],\"b\":\"\u{e9}\"}\n"),
            ("a.md", "# A\n\ntwo *words*\n\n- one\n- two\n"),
        ] {
            let whole = view_in_parts(name, text.as_bytes(), NEXT, Limits::current());
            assert!(
                whole.lines.iter().any(|line| line.spans.len() > 1),
                "{name}"
            );
            for part in 1..=text.len() {
                let view = view_in_parts(name, text.as_bytes(), part, Limits::current());
                assert_eq!(view.lines, whole.lines, "{name} in parts of {part}");
                assert_eq!(view.alt_lines, whole.alt_lines, "{name} in parts of {part}");
            }
        }
    }
}
