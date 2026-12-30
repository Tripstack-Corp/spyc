//! The small preview of an image pasted into an agent's tab and not sent yet,
//! in the pane's bottom right corner.
//!
//! `paste_capture` keeps the image; this decides whether, where and how big
//! its preview shows. Three steps, none of them in the draw pass:
//!
//! - **Built** once for each image and size, on the image worker
//!   ([`App::kick_paste_preview`]). What it makes is the *cells* the image
//!   takes, not a `Protocol`: ratatui's diff sends them when they differ from
//!   the last frame's, once and again after a clear. iTerm2 and Sixel have the
//!   whole image in the first cell. Kitty's are placeholders that name the image
//!   by its id, and its data is kept apart.
//! - **Settled** before each frame ([`App::settle_paste_preview`]): the box's
//!   place, or none while something covers the pane. Kitty's data goes then, if
//!   the terminal hasn't got it ([`App::send_preview_images`]).
//! - **Drawn** by `render/overlays.rs`, a copy of cells.
//!
//! An image taken out of the message takes its preview along where the agent's
//! screen says so for sure: its label was seen in the message, and the message,
//! shown whole, no longer has it, or for an agent that renumbers its images no
//! longer has any (`settle_labels`). Otherwise the preview stays
//! till the message is sent. The image stays in `^a g` either way.
//!
//! A preview that goes needs no full repaint. The cells iTerm2 and Sixel paint
//! over are marked `Skip`, which ratatui's diff counts as a difference, so the
//! next frame writes each of them.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use ratatui::buffer::Buffer;
use ratatui::layout::{Rect, Size};
use ratatui_image::picker::{Picker, ProtocolType};

use super::state::PendingImage;
use super::{App, Effect, FrameLayout, Mode, image_ops};

/// The box's least and most columns and rows, its border counted.
const COLS: (u16, u16) = (16, 40);
const ROWS: (u16, u16) = (5, 12);

/// The least columns of a pane with a preview: in fewer, the narrowest box
/// would hide more than a third of what the agent says.
const MIN_PANE_COLS: u16 = 45;

/// Rows left free at the pane's bottom where the agent's prompt can't be found.
const PROMPT_ROWS: u16 = 8;

/// Which image a preview is of, for what room and what terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewKey {
    tab_id: String,
    /// The draft it was pasted into (`PaneLayout::image_capture_epochs`), as
    /// `seq` counts from 1 in each.
    epoch: u64,
    seq: usize,
    /// The most cells the image may take.
    room: Size,
    protocol: ProtocolType,
    /// The terminal's cell in pixels.
    cell: (u16, u16),
    /// Which of the terminals attached to spyc's own jar it is for: one in tmux
    /// takes the same image in its passthrough.
    attach: u64,
}

impl PreviewKey {
    /// Whether the terminal takes the whole image in one escape, over cells
    /// that nothing else may write.
    const fn is_one_escape(&self) -> bool {
        matches!(self.protocol, ProtocolType::Iterm2 | ProtocolType::Sixel)
    }
}

/// What the worker made for a key; nothing for an image it can't show.
pub struct BuiltPreview {
    key: PreviewKey,
    image: Option<BuiltImage>,
}

struct BuiltImage {
    cells: Buffer,
    /// What the cells name, in Kitty's protocol.
    kept: Option<KeptImage>,
}

/// An image that the terminal keeps by its id once it has the data.
#[derive(Debug, PartialEq, Eq)]
struct KeptImage {
    id: u32,
    /// The escapes that hand it over.
    data: String,
}

impl KeptImage {
    /// The image whose data is in `first`, the text of its first cell as
    /// `ratatui-image` draws it at first, and no more in `again`, as it draws it
    /// from then on.
    fn between(first: &str, again: &str) -> Option<Self> {
        let data = first.strip_suffix(again)?;
        let (_, id) = data.split_once(",i=")?;
        Some(Self {
            id: id.split(',').next()?.parse().ok()?,
            data: data.to_owned(),
        })
    }
}

/// The preview as the next frame has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShownPreview {
    key: PreviewKey,
    /// The box, border and all.
    pub rect: Rect,
    /// How many unsent images the message has.
    pub of: usize,
}

/// `ViewState`'s part of the previews.
#[derive(Default)]
pub struct PastePreviews {
    /// Each tab's newest, by tab id.
    built: HashMap<String, BuiltPreview>,
    /// A worker is at one. One at a time, so a window dragged through many
    /// sizes builds the first and the last.
    building: bool,
    shown: Option<ShownPreview>,
    /// What the last frame showed, and in a terminal of what size.
    drawn: Option<(ShownPreview, (u16, u16))>,
}

impl PastePreviews {
    pub const fn shown(&self) -> Option<&ShownPreview> {
        self.shown.as_ref()
    }

    /// Whether a worker has yet to bring one.
    #[cfg(test)]
    pub const fn is_building(&self) -> bool {
        self.building
    }

    /// spyc's screen was cleared outside a frame, as it is after a program that
    /// had the terminal: the next frame sends the image again.
    pub fn screen_was_cleared(&mut self) {
        self.drawn = None;
    }

    /// The image's cells for what is shown.
    pub fn cells(&self, shown: &ShownPreview) -> Option<&Buffer> {
        self.image(shown).map(|image| &image.cells)
    }

    fn image(&self, shown: &ShownPreview) -> Option<&BuiltImage> {
        self.built
            .get(&shown.key.tab_id)
            .filter(|built| built.key == shown.key)?
            .image
            .as_ref()
    }

    /// Whether a tab's preview is of the image the terminal keeps as `id`.
    fn wants(&self, id: u32) -> bool {
        let mut kept = (self.built.values()).filter_map(|b| b.image.as_ref()?.kept.as_ref());
        kept.any(|image| image.id == id)
    }
}

/// The most cells an image may take in a pane of this size: an eighth of its
/// width, half its height at most, and what [`PROMPT_ROWS`] leaves of it. `None` in a pane too small for a preview.
fn room_in(pane: Rect) -> Option<Size> {
    if pane.width < MIN_PANE_COLS {
        return None;
    }
    let cols = (pane.width / 8).clamp(COLS.0, COLS.1);
    let free = pane.height.saturating_sub(PROMPT_ROWS);
    let rows = (pane.height / 2).min(free).clamp(ROWS.0, ROWS.1);
    Some(Size::new(cols - 2, rows - 2))
}

/// The box around an image of `image` cells, at the right of `pane` and over
/// its first `free` rows only. `None` where it doesn't fit.
fn place(pane: Rect, free: u16, image: Size) -> Option<Rect> {
    let width = (image.width + 2).max(COLS.0);
    let height = (image.height + 2).max(ROWS.0);
    if width > pane.width || height > free.min(pane.height) {
        return None;
    }
    Some(Rect {
        x: pane.right() - width,
        y: pane.y + free.min(pane.height) - height,
        width,
        height,
    })
}

/// `encoded` as the cells it takes in `room`. On the image worker.
fn build(encoded: &[u8], picker: &Picker, room: Size) -> Option<BuiltImage> {
    let (image, _) = crate::fs::picture::decode(encoded).ok()?;
    let font = picker.font_size();
    let wide = u32::from(room.width) * u32::from(font.width);
    let tall = u32::from(room.height) * u32::from(font.height);
    // `raster_to_protocol` takes the nearest pixel of each, which makes specks
    // of a screenshot's text; an average of them reads as text.
    let image = if image.width() > wide || image.height() > tall {
        image.thumbnail(wide, tall)
    } else {
        image
    };
    let protocol = image_ops::raster_to_protocol(image, picker, room.width, room.height).ok()?;
    let size = protocol.size();
    let area = Rect::new(0, 0, size.width, size.height);
    if area.is_empty() {
        return None;
    }
    let draw = || {
        let mut cells = Buffer::empty(area);
        ratatui::widgets::Widget::render(ratatui_image::Image::new(&protocol), area, &mut cells);
        cells
    };
    let first = draw();
    if picker.protocol_type() == ProtocolType::Kitty {
        let again = draw();
        if let Some(kept) = KeptImage::between(first[(0, 0)].symbol(), again[(0, 0)].symbol()) {
            return Some(BuiltImage {
                cells: again,
                kept: Some(kept),
            });
        }
    }
    Some(BuiltImage {
        cells: first,
        kept: None,
    })
}

impl App {
    /// The active tab's unsent images, oldest first.
    fn active_unsent_images(&self) -> &[PendingImage] {
        let Some(tabs) = self.runtime.project().pane_tabs.as_ref() else {
            return &[];
        };
        let pending = &self.state.active_project().pane.pending_images;
        pending
            .get(&tabs.active_info().id)
            .map_or(&[], Vec::as_slice)
    }

    /// The active tab's unsent images that are still in the message, as far as
    /// is known, oldest first.
    fn previewed_images(&self) -> impl DoubleEndedIterator<Item = &PendingImage> {
        self.active_unsent_images()
            .iter()
            .filter(|image| !image.taken_out)
    }

    /// The numbers of the images named in the active tab's message, if all of
    /// it is on the screen.
    pub(super) fn typed_image_labels(&self) -> Option<BTreeSet<u32>> {
        let tabs = self.runtime.project().pane_tabs.as_ref()?;
        let tab = tabs.active();
        if tab.is_scrolling() || tab.is_closed() {
            return None;
        }
        tabs.active_info()
            .agent()
            .typed_image_labels(&tab.visible_lines())
    }

    /// An image is being pasted: settle the ones before it while the message
    /// is still without it.
    pub(super) fn settle_images_before_paste(&mut self) {
        self.settle_taken_out_images();
        let Some(tabs) = self.runtime.project().pane_tabs.as_ref() else {
            return;
        };
        let info = tabs.active_info();
        let pane = &mut self.state.active_project_mut().pane;
        if info.agent().renumbers_images()
            && let Some(images) = pane.pending_images.get_mut(&info.id)
        {
            super::state::forget_labels_of_taken_out(images);
        }
    }

    /// Settle which unsent images the active tab's message still names. A
    /// message that can't be read whole changes nothing.
    fn settle_taken_out_images(&mut self) {
        if self.active_unsent_images().is_empty() {
            return;
        }
        let Some(seen) = self.typed_image_labels() else {
            return;
        };
        let Some(tabs) = self.runtime.project().pane_tabs.as_ref() else {
            return;
        };
        let info = tabs.active_info();
        let pane = &mut self.state.active_project_mut().pane;
        let being_read = pane.image_reads.contains_key(&info.id);
        if let Some(images) = pane.pending_images.get_mut(&info.id) {
            let renumbers = info.agent().renumbers_images();
            super::state::settle_labels(images, &seen, being_read, renumbers);
        }
    }

    /// The preview the active tab should have, whatever covers it: its newest
    /// unsent image, for the pane as `layout` has it.
    fn paste_preview_wanted(&self, layout: &FrameLayout) -> Option<PreviewKey> {
        let project = self.state.active_project();
        if !project.config.pane.preview_pasted_images {
            return None;
        }
        let picker = self.runtime.picker.as_ref()?;
        let protocol = picker.protocol_type();
        // Kitty is told which image by a cell's 24-bit colour, and half blocks
        // are colour alone.
        if !self.view.shows_image_colours(protocol) {
            return None;
        }
        let newest = self.previewed_images().next_back()?;
        let info = self.runtime.project().pane_tabs.as_ref()?.active_info();
        // An agent that was started from a shell and has ended took its
        // message along.
        if info.agent().image_paste_keys().is_empty() {
            return None;
        }
        let tab_id = &info.id;
        let font = picker.font_size();
        Some(PreviewKey {
            tab_id: tab_id.clone(),
            epoch: (project.pane.image_capture_epochs.get(tab_id))
                .copied()
                .unwrap_or(0),
            seq: newest.seq,
            room: room_in(layout.pane?)?,
            protocol,
            cell: (font.width, font.height),
            attach: self.runtime.attach.seen,
        })
    }

    /// The layout of the terminal as it is, or `None` while it is too small for
    /// any preview, and maybe to lay a frame out in.
    fn preview_layout(&self) -> Option<FrameLayout> {
        let (cols, rows) = self.view.term_size;
        (cols >= MIN_PANE_COLS && rows >= ROWS.0)
            .then(|| self.frame_layout(Rect::new(0, 0, cols, rows)))
    }

    /// Have the worker build the preview the active tab should have, if it
    /// isn't built, and let go of each whose image was sent.
    pub(super) fn kick_paste_preview(&mut self) {
        self.settle_taken_out_images();
        let projects = &self.state;
        self.view.paste_previews.built.retain(|tab_id, _| {
            projects
                .open_projects()
                .any(|p| p.pane.pending_images.contains_key(tab_id))
        });
        if self.view.paste_previews.building || self.active_unsent_images().is_empty() {
            return;
        }
        let Some(key) = self
            .preview_layout()
            .and_then(|layout| self.paste_preview_wanted(&layout))
        else {
            return;
        };
        let built = self.view.paste_previews.built.get(&key.tab_id);
        if built.is_some_and(|built| built.key == key) {
            return;
        }
        let Some(newest) = self.previewed_images().next_back() else {
            return;
        };
        let encoded = Arc::clone(&newest.encoded);
        self.view.paste_previews.building = true;
        let (room, failed) = (key.room, key.clone());
        self.spawn_image_work_or(
            move |picker| {
                let image = picker.and_then(|picker| build(&encoded, &picker, room));
                image_ops::ImageOutcome::Previewed(BuiltPreview { key, image })
            },
            // The image can still be opened from `^a g`, which says why not.
            move |_why| {
                image_ops::ImageOutcome::Previewed(BuiltPreview {
                    key: failed,
                    image: None,
                })
            },
        );
    }

    /// A preview the worker built. One whose image was sent meanwhile is let
    /// go by the next [`Self::kick_paste_preview`].
    pub(super) fn apply_built_preview(&mut self, built: BuiltPreview) {
        let previews = &mut self.view.paste_previews;
        previews.building = false;
        previews.built.insert(built.key.tab_id.clone(), built);
    }

    /// Decide the next frame's preview, `cleared` if the screen is cleared
    /// first. Whether the frame must go without its synchronized update: it
    /// sends an image iTerm2 would drop inside one.
    pub(super) fn settle_paste_preview(&mut self, cleared: bool) -> bool {
        let shown = self.preview_to_show();
        let now = shown.clone().map(|s| (s, self.view.term_size));
        let previews = &mut self.view.paste_previews;
        let sends = cleared || previews.drawn != now;
        previews.drawn = now;
        previews.shown = shown;
        sends && (previews.shown.as_ref()).is_some_and(|s| s.key.is_one_escape())
    }

    /// Have the terminal delete the images that no preview is of any more, and
    /// hand it the shown one's data unless it has it. For a frame about to be
    /// drawn, after its clear if it is `cleared` first: the data goes ahead of
    /// the cells that name it.
    pub(super) fn send_preview_images(
        &self,
        cleared: bool,
        out: &mut impl std::io::Write,
    ) -> std::io::Result<()> {
        use crate::terminal::held_images;
        if cleared {
            held_images::screen_was_cleared();
        }
        // A full-screen image is never deleted, and a terminal whose store is
        // full drops the oldest image: enough of them push the preview's out.
        if self.view.image_view.is_some() {
            held_images::may_be_lost();
        }
        let previews = &self.view.paste_previews;
        out.write_all(held_images::delete_unless(|id| previews.wants(id)).as_bytes())?;
        let shown = previews.shown().and_then(|shown| previews.image(shown));
        if let Some(image) = shown.and_then(|image| image.kept.as_ref())
            && !held_images::has(image.id)
        {
            out.write_all(image.data.as_bytes())?;
            held_images::sent(image.id);
        }
        Ok(())
    }

    fn preview_to_show(&self) -> Option<ShownPreview> {
        if self.active_unsent_images().is_empty() || self.something_covers_the_pane() {
            return None;
        }
        let layout = self.preview_layout()?;
        let key = self.paste_preview_wanted(&layout)?;
        let built = self.view.paste_previews.built.get(&key.tab_id)?;
        let image = built.image.as_ref().filter(|_| built.key == key)?;
        let pane = layout.pane?;
        let rect = place(
            pane,
            self.rows_above_the_prompt(pane)?,
            image.cells.area.as_size(),
        )?;
        let of = self.previewed_images().count();
        let covered = rect.intersects(layout.prompt) || self.activity_hud_covers(rect);
        (!covered).then_some(ShownPreview { key, rect, of })
    }

    /// Whether the last frame's preview is at this cell.
    pub(super) fn paste_preview_at(&self, column: u16, row: u16) -> bool {
        let shown = self.view.paste_previews.shown();
        shown.is_some_and(|s| s.rect.contains(ratatui::layout::Position::new(column, row)))
    }

    /// A click on the preview: its image full-screen, unless it was sent or
    /// its tab left since that frame.
    pub(super) fn open_shown_preview(&self) -> Vec<Effect> {
        let shown = self.view.paste_previews.shown().map(|shown| &shown.key);
        let image = shown.filter(|key| self.is_of_this_draft(key));
        let image = image.and_then(|key| {
            let images = self.active_unsent_images().iter();
            images.rev().find(|image| image.seq == key.seq)
        });
        image
            .map(|image| self.show_unsent_image(image))
            .into_iter()
            .collect()
    }

    /// Whether `key` is of an image pasted into the message that the tab in
    /// front has now.
    fn is_of_this_draft(&self, key: &PreviewKey) -> bool {
        let tabs = self.runtime.project().pane_tabs.as_ref();
        let epochs = &self.state.active_project().pane.image_capture_epochs;
        tabs.is_some_and(|tabs| tabs.active_info().id == key.tab_id)
            && epochs.get(&key.tab_id).copied().unwrap_or(0) == key.epoch
    }

    /// Whether a pager, a menu or a question is over the pane, or its
    /// scrollback in its place.
    fn something_covers_the_pane(&self) -> bool {
        let view = self.view.project();
        self.modal_now().is_some()
            || self.modal_pager_open()
            || view.scroll_pager.is_some()
            || self.view.chord_hint.is_some()
            || matches!(&self.state.mode, Mode::Prompting(p) if p.kind.draws_as_popup())
    }

    /// The rows of `pane` above the agent's prompt and status lines, or above
    /// its lowest [`PROMPT_ROWS`] where they can't be found. `None` for a tab
    /// that is scrolled back or has ended, and for an agent that asks in the
    /// prompt's place: its question, a command to allow say, is read to the
    /// edge of the pane.
    fn rows_above_the_prompt(&self, pane: Rect) -> Option<u16> {
        let tabs = self.runtime.project().pane_tabs.as_ref()?;
        let tab = tabs.active();
        if tab.is_scrolling() || tab.is_closed() {
            return None;
        }
        let lines = tab.visible_lines();
        let said = tabs.active_info().agent().output_len(&lines);
        if said < lines.len() {
            return Some(u16::try_from(said).unwrap_or(u16::MAX));
        }
        let asks = tabs.active_info().activity == crate::pane::tabs::AgentActivity::Blocked;
        (!asks).then(|| pane.height.saturating_sub(PROMPT_ROWS))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_room_is_an_eighth_of_the_pane_within_its_bounds() {
        let room = |w, h| room_in(Rect::new(0, 0, w, h)).map(|s| (s.width + 2, s.height + 2));
        assert_eq!(room(80, 14), Some((16, 6)));
        assert_eq!(room(200, 30), Some((25, 12)));
        assert_eq!(room(400, 60), Some((40, 12)));
        assert_eq!(room(120, 8), Some((16, 5)));
        assert_eq!(room(44, 30), None);
    }

    #[test]
    fn the_box_is_at_the_right_above_the_prompt_or_nowhere() {
        let pane = Rect::new(3, 10, 80, 14);
        let image = Size::new(14, 4);
        assert_eq!(place(pane, 9, image), Some(Rect::new(67, 13, 16, 6)));
        assert_eq!(place(pane, 6, image), Some(Rect::new(67, 10, 16, 6)));
        assert_eq!(place(pane, 5, image), None);
        // A small image has the least box, not a smaller one.
        let least = place(pane, 9, Size::new(2, 1)).unwrap();
        assert_eq!((least.width, least.height), (16, 5));
    }

    /// Whatever the shape of the image, it is whole and within its room.
    #[test]
    fn an_images_cells_keep_its_shape() {
        let picker = Picker::halfblocks();
        let room = Size::new(14, 5);
        for ((w, h), cells) in [
            ((1400, 1000), (14, 5)),
            ((2800, 200), (14, 1)),
            ((100, 1000), (1, 5)),
            ((20, 20), (2, 1)),
        ] {
            let mut png = std::io::Cursor::new(Vec::new());
            image::DynamicImage::new_rgb8(w, h)
                .write_to(&mut png, image::ImageFormat::Png)
                .unwrap();
            let area = build(png.get_ref(), &picker, room)
                .expect("cells")
                .cells
                .area;
            assert_eq!((area.width, area.height), cells, "{w}x{h}");
        }
        assert!(build(b"no image", &picker, room).is_none());
    }

    /// The data is all that `ratatui-image` puts in front of the first
    /// placeholder, and the cells name the image by the id in it.
    #[test]
    fn kittys_data_is_apart_from_its_cells() {
        let mut picker = Picker::halfblocks();
        picker.set_protocol_type(ProtocolType::Kitty);
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(800, 400)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let built = build(png.get_ref(), &picker, Size::new(14, 5)).expect("an image");
        let kept = built.kept.expect("its data apart");
        assert!(kept.data.contains(&format!("i={},a=T,U=1,", kept.id)));
        assert!(kept.data.ends_with("\x1b\\"), "whole escapes");
        assert!(!kept.data.contains('\u{10EEEE}'));
        let mut cells = built.cells.content().iter();
        assert!(cells.all(|cell| cell.symbol().starts_with('\u{10EEEE}')));
        let [_, r, g, b] = kept.id.to_be_bytes();
        assert_eq!(built.cells[(0, 0)].fg, ratatui::style::Color::Rgb(r, g, b));
        assert_eq!(KeptImage::between("x", "x"), None);
    }

    /// tmux gives all its programs' images to the one terminal outside it, and
    /// most programs count theirs from 1: an id is any of 32 bits.
    #[test]
    fn no_two_images_have_an_id_and_none_is_a_small_number() {
        let mut picker = Picker::halfblocks();
        picker.set_protocol_type(ProtocolType::Kitty);
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(20, 20)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let id = |_| {
            let built = build(png.get_ref(), &picker, Size::new(14, 5)).expect("an image");
            built.kept.expect("its data apart").id
        };
        let ids: BTreeSet<u32> = (0..16).map(id).collect();
        assert_eq!(ids.len(), 16, "{ids:?}");
        // Sixteen random ones: all of them this low once in 2^128.
        assert!(ids.iter().any(|id| *id > 0x00ff_ffff), "{ids:?}");
    }

    #[test]
    fn only_an_image_sent_as_one_escape_asks_for_no_sync_wrap() {
        let key = |protocol| PreviewKey {
            tab_id: "t".into(),
            epoch: 0,
            seq: 1,
            room: Size::new(14, 5),
            protocol,
            cell: (10, 20),
            attach: 0,
        };
        assert!(key(ProtocolType::Iterm2).is_one_escape());
        assert!(key(ProtocolType::Sixel).is_one_escape());
        assert!(!key(ProtocolType::Kitty).is_one_escape());
        assert!(!key(ProtocolType::Halfblocks).is_one_escape());
    }
}
