//! Memory-only clipboard images awaiting an accepted pane submission.

use std::collections::BTreeSet;

/// An image spyc captured off the system clipboard as the user pasted it into
/// an agent pane — before the agent has sent it, and therefore before it exists
/// anywhere else spyc can read.
///
/// Memory-only, deliberately: these are the user's screenshots, and nothing
/// writes them to disk unless the user asks (`s` in the overlay).
pub struct PendingImage {
    /// 1-based within the tab, counting from the last submitted prompt.
    pub seq: usize,
    /// PNG. `arboard` returns RGBA, so this was encoded once on the worker
    /// rather than kept raw — a 4K screenshot is 33 MB unencoded.
    /// Shared with the worker that builds its preview.
    pub encoded: std::sync::Arc<Vec<u8>>,
    pub dims: (u32, u32),
    pub captured_at: u64,
    /// The agent's own number for it, `[Image #N]`, once that is known.
    pub label: Option<u32>,
    /// Its label has gone from the message, so it isn't about to be sent. An
    /// agent can put it back, as Claude Code does with a message it stashed.
    pub taken_out: bool,
}

/// Settle which of `images`, oldest first, are in a message that names `seen`.
/// `before` are the numbers named before an image was pasted, so none of these.
///
/// An agent counts up and spyc keeps images in the order they were pasted, so
/// new numbers go to the images without one, in order, when there are as many.
/// Otherwise nothing is known, and an image without a number stays in.
pub fn settle_labels(images: &mut [PendingImage], before: &BTreeSet<u32>, seen: &BTreeSet<u32>) {
    let known: BTreeSet<u32> = images.iter().filter_map(|image| image.label).collect();
    let new: Vec<u32> = (seen.iter().copied())
        .filter(|n| !known.contains(n) && !before.contains(n))
        .collect();
    let mut unnamed: Vec<_> = images.iter_mut().filter(|i| i.label.is_none()).collect();
    if unnamed.len() == new.len() {
        for (image, number) in unnamed.iter_mut().zip(new) {
            image.label = Some(number);
        }
    }
    for image in images {
        image.taken_out = image.label.is_some_and(|number| !seen.contains(&number));
    }
}

/// Most uncommitted images kept per tab. Past this the oldest is dropped: a
/// prompt carrying more than a handful of images is not a case worth spending
/// hundreds of MB on.
pub const MAX_PENDING_IMAGES_PER_TAB: usize = 8;
