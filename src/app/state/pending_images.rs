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
    /// Which press of a paste key it is of, counting up. A large image can be
    /// read after one pasted later.
    pub paste: u64,
    /// The images the message named as this one was pasted, none of them this
    /// one. `None` if the message couldn't be read.
    pub others: Option<BTreeSet<u32>>,
    /// The agent's own number for it, `[Image #N]`, once that is known.
    pub label: Option<u32>,
    /// Its label has gone from the message, so it isn't about to be sent. An
    /// agent can put it back, as Claude Code does with a message it stashed.
    pub taken_out: bool,
}

/// Settle which of `images`, oldest first, are in a message that names `seen`.
///
/// spyc keeps images in the order they were pasted, which is the order of
/// their numbers, so the new numbers go to the images without one when there
/// are as many. Otherwise nothing is known, and an image without one stays in.
///
/// While an image is still `being_read`, a new number may be that one's, and
/// goes to none.
///
/// With `renumbers`, a number that has gone doesn't say which image has, so
/// only a message that names none has lost any.
pub fn settle_labels(
    images: &mut [PendingImage],
    seen: &BTreeSet<u32>,
    being_read: bool,
    renumbers: bool,
) {
    let known: BTreeSet<u32> = images.iter().filter_map(|image| image.label).collect();
    let mut unnamed: Vec<_> = (images.iter_mut())
        .filter(|image| image.label.is_none() && !image.taken_out)
        .collect();
    // The first pasted has the fewest others.
    let others = unnamed.first().and_then(|image| image.others.clone());
    let new: Vec<u32> = (seen.iter().copied())
        .filter(|n| !known.contains(n) && others.as_ref().is_some_and(|o| !o.contains(n)))
        .collect();
    let fits = |(image, n): (&&mut PendingImage, &u32)| {
        (image.others.as_ref()).is_some_and(|others| !others.contains(n))
    };
    if !being_read && unnamed.len() == new.len() && unnamed.iter().zip(&new).all(fits) {
        for (image, number) in unnamed.iter_mut().zip(new) {
            image.label = Some(number);
        }
    }
    for image in images {
        if let Some(number) = image.label {
            image.taken_out = if renumbers {
                seen.is_empty()
            } else {
                !seen.contains(&number)
            };
        }
    }
}

/// An image is being pasted: with an agent that renumbers, the numbers of
/// those taken out before may now be other images', so they stay out.
pub fn forget_labels_of_taken_out(images: &mut [PendingImage]) {
    for image in images.iter_mut().filter(|image| image.taken_out) {
        image.label = None;
    }
}

/// Most uncommitted images kept per tab. Past this the oldest is dropped: a
/// prompt carrying more than a handful of images is not a case worth spending
/// hundreds of MB on.
pub const MAX_PENDING_IMAGES_PER_TAB: usize = 8;
