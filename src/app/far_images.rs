//! A paste key at an agent in a tab on another host (#2182).
//!
//! That agent reads its own host's clipboard, never this one. So the key is
//! held back while a worker looks at the clipboard here. With no image there the
//! key goes to the agent as it would have. With one, the image goes to the host
//! (`pane::jar::remote::images`) and its path there is pasted to the agent in
//! place of the key: the agent never has both.
//!
//! One image is on its way for a tab at a time. The prompt row says so, and `Esc`
//! gives it up. `Enter` does too, as its path would come into the next message.
//! What comes back goes to the tab the key was pressed in, whichever is in front
//! by then, and to none once that has closed or its program was started again. Nor
//! is it pasted while the agent asks something: the image then goes from the host.

use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent};

use super::effect::{PaneInput, PaneTarget};
use super::landing::spawn_worker;
use super::paste_capture::{PasteSnapshot, should_capture};
use super::remote_host::Work;
use super::state::ProjectId;
use super::{App, Effect, Wake};
use crate::agent::detect_rules::scan;
use crate::clipboard::ClipboardImage;
use crate::pane::AgentActivity;
use crate::pane::jar::remote::{FarTab, GivenUp};
use crate::remote::images::MOST;
use crate::ui::format_size;

/// Which paste, into which tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paste {
    project: ProjectId,
    tab: String,
    number: u64,
}

/// An image's bytes, which no log is to hold.
#[derive(Clone, PartialEq, Eq)]
pub struct Bytes(Arc<Vec<u8>>);

impl std::fmt::Debug for Bytes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Bytes({})", self.0.len())
    }
}

/// What a worker does with a paste.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageWork {
    /// Read the clipboard here, `KeyEvent` having been pressed.
    Read(Paste, KeyEvent),
    /// Send what it held.
    Send(Paste, Bytes),
    /// Take away the image at this path there, given up as it came.
    Remove(Paste, String),
}

impl ImageWork {
    const fn paste(&self) -> &Paste {
        match self {
            Self::Read(paste, _) | Self::Send(paste, _) | Self::Remove(paste, _) => paste,
        }
    }
}

/// What came of it.
pub struct ImageLanded {
    paste: Paste,
    what: What,
}

enum What {
    /// The clipboard here, and the key pressed.
    Read(KeyEvent, Result<Option<ClipboardImage>, String>),
    /// The image's path there, or why it has none, and its size.
    Sent(Result<String, Why>, u64),
    Removed,
}

/// Why an image isn't there.
struct Why {
    shown: String,
    /// The same with no path, no host's name and no word of the host's, for the
    /// event log.
    kept: String,
}

impl From<anyhow::Error> for Why {
    /// The outermost says it in spyc's own words, what it wraps in any.
    fn from(why: anyhow::Error) -> Self {
        Self {
            shown: format!("{why:#}"),
            kept: why.to_string(),
        }
    }
}

impl From<String> for Why {
    fn from(why: String) -> Self {
        Self {
            shown: why.clone(),
            kept: why,
        }
    }
}

/// `says` with the host's name, as it is shown, and with none, as the event log
/// has it.
fn of_host(host: &str, says: impl Fn(&str) -> String) -> (String, String) {
    (says(host), says("the host"))
}

impl App {
    /// `key`, on its way to the active tab, is taken for an image: the paste key
    /// of an agent on another host, or the `Esc` that gives up the image on its
    /// way there. `None` when it goes on to the tab.
    pub(super) fn image_key(&mut self, key: KeyEvent) -> Option<Vec<Effect>> {
        let info = self.runtime.project().pane_tabs.as_ref()?.active_info();
        let far = info.far.as_ref()?;
        let host = spyc_jar::clean::shown_name(&far.host);
        let plain = |code| key.modifiers.is_empty() && key.code == code;
        if plain(KeyCode::Enter)
            && let Some(was) = far.gives_image_up()
        {
            let why = match was {
                GivenUp::OnItsWay => "which was still on its way to",
                GivenUp::Unread => "if the clipboard holds one: it wasn't read yet for",
            };
            let (shown, kept) = of_host(&host, |host| {
                format!("sent without the image, {why} {host}")
            });
            self.state.flash_info_noting(shown, &kept);
            return None;
        }
        if plain(KeyCode::Esc) && far.gives_image_up().is_some() {
            self.took_key(key.code);
            let (shown, kept) =
                of_host(&host, |host| format!("gave up sending the image to {host}"));
            self.state.flash_info_noting(shown, &kept);
            return Some(Vec::new());
        }
        let snap = PasteSnapshot {
            paste_keys: info.named_agent().image_paste_keys(),
            enabled: true,
        };
        if !should_capture(snap, key) {
            return None;
        }
        let begun = far.image_begins().map(|number| Paste {
            project: self.state.active,
            tab: info.id.clone(),
            number,
        });
        self.took_key(key.code);
        let Some(paste) = begun else {
            let (shown, kept) = of_host(&host, |host| {
                format!(
                    "an image is still on its way to {host}, so this key did nothing. \
                     Esc gives it up"
                )
            });
            self.state.flash_info_noting(shown, &kept);
            return Some(Vec::new());
        };
        Some(vec![Effect::Remote(Work::Image(ImageWork::Read(
            paste, key,
        )))])
    }

    /// The prompt row's line while an image is on its way for the active tab.
    /// How to give it up comes first, where a long name can't push it off.
    pub(super) fn image_notice(&self) -> Option<String> {
        let tabs = self.runtime.project().pane_tabs.as_ref()?;
        let far = tabs.active_info().far.as_ref()?;
        let size = format_size(far.image_on_its_way()?);
        let host = spyc_jar::clean::shown_name(&far.host);
        Some(format!(
            "sending (Esc gives up): an image, {size}, to {host}"
        ))
    }

    fn far_of(&self, tab: &str) -> Option<FarTab> {
        self.runtime.tab_of_pane(tab)?.1.info.far.clone()
    }

    /// Why no path is pasted into `tab` now. An agent that asks something, by its
    /// report or by its screen, could take one for the answer, and to a program
    /// that takes no marked paste it is so many keys (`p` and `y` allow a command
    /// in Codex).
    fn takes_no_path(&self, tab: &str) -> Option<&'static str> {
        let entry = self.runtime.tab_of_pane(tab)?.1;
        let blocked = |said| said == Some(AgentActivity::Blocked);
        let on_screen = || {
            let rules = entry.info.named_agent().detection_rules();
            scan(&entry.pane.visible_lines(), rules).map(|(state, _)| state)
        };
        if blocked(entry.info.said_activity()) || blocked(on_screen()) {
            return Some(
                "the agent asks something, and a path could answer it. Answer it, then press \
                 the key again",
            );
        }
        (entry.pane.known_paste_mode() == Some(false))
            .then_some("the agent takes no paste now. Press the key again once it does")
    }

    /// Say that an image didn't get to its agent, and why.
    fn image_failed(&mut self, far: &FarTab, why: &Why) {
        let host = spyc_jar::clean::shown_name(&far.host);
        self.state.flash_error_noting(
            format!("the image wasn't sent to {host}: {}", why.shown),
            &format!("the image wasn't sent to the host: {}", why.kept),
        );
    }

    /// Say that an image isn't given to its agent, `why` being its own doing.
    fn image_not_pasted(&mut self, why: &str) {
        self.state
            .flash_error(format!("the image wasn't pasted: {why}"));
    }

    /// `work`, on a worker.
    pub(super) fn spawn_image_there(&self, work: ImageWork) {
        let paste = work.paste().clone();
        let Some(far) = self.far_of(&paste.tab) else {
            return;
        };
        let sender = self
            .runtime
            .pastes
            .far_images
            .sender(self.runtime.pane_wake_tx.clone(), Wake::Remote);
        let cooking = self.start_cooking();
        let stopped = paste.clone();
        match work {
            ImageWork::Read(_, key) => spawn_worker(
                sender,
                move || {
                    let _cooking = cooking;
                    let what = What::Read(key, crate::clipboard::read_image());
                    ImageLanded { paste, what }
                },
                move |why| ImageLanded {
                    paste: stopped,
                    what: What::Read(key, Err(why)),
                },
            ),
            ImageWork::Send(_, Bytes(image)) => {
                let size = image.len() as u64;
                spawn_worker(
                    sender,
                    move || {
                        let _cooking = cooking;
                        let went = far.put_image(paste.number, &image);
                        let what = What::Sent(went.map_err(Why::from), size);
                        ImageLanded { paste, what }
                    },
                    move |why| ImageLanded {
                        paste: stopped,
                        what: What::Sent(Err(why.into()), size),
                    },
                );
            }
            ImageWork::Remove(_, path) => spawn_worker(
                sender,
                move || {
                    let _cooking = cooking;
                    far.remove_image(&path);
                    let what = What::Removed;
                    ImageLanded { paste, what }
                },
                move |_| ImageLanded {
                    paste: stopped,
                    what: What::Removed,
                },
            ),
        }
    }

    /// Pre-recv drain: what came of each paste. Whether any did, and what is to
    /// be done for it.
    pub(super) fn apply_far_images(&mut self) -> (bool, Vec<Effect>) {
        let landed = self.runtime.pastes.far_images.drain();
        let any = !landed.is_empty();
        let mut effects = Vec::new();
        for ImageLanded { paste, what } in landed {
            let next = self.land_in(paste.project, |app| match what {
                What::Read(key, read) => app.image_was_read(paste, key, read),
                What::Sent(went, size) => app.image_was_sent(paste, went, size),
                What::Removed => None,
            });
            effects.extend(next.flatten());
        }
        (any, effects)
    }

    fn image_was_read(
        &mut self,
        paste: Paste,
        key: KeyEvent,
        read: Result<Option<ClipboardImage>, String>,
    ) -> Option<Effect> {
        let far = self.far_of(&paste.tab)?;
        let Ok(Some((image, _))) = read else {
            if !far.image_landed(paste.number) {
                return None;
            }
            if let Err(why) = read {
                self.state
                    .flash_error(format!("the clipboard couldn't be read: {why}"));
            }
            return Some(Effect::SendToPane {
                target: PaneTarget::Tab(paste.tab),
                input: PaneInput::Key(key),
                on_ok: None,
                err_prefix: None,
            });
        };
        if image.len() > MOST {
            if far.image_landed(paste.number) {
                let why = format!(
                    "it is {}, and spyc sends at most {}",
                    format_size(image.len() as u64),
                    format_size(MOST as u64)
                );
                self.image_failed(&far, &why.into());
            }
            return None;
        }
        if let Some(why) = self.takes_no_path(&paste.tab) {
            if far.image_landed(paste.number) {
                self.image_not_pasted(why);
            }
            return None;
        }
        // Given up, which was said then, or its program was started again.
        if !far.image_goes(paste.number, image.len() as u64) {
            return None;
        }
        // Its line in the prompt row shows once no message does.
        self.state.flash = None;
        let image = Bytes(Arc::new(image));
        Some(Effect::Remote(Work::Image(ImageWork::Send(paste, image))))
    }

    fn image_was_sent(
        &mut self,
        paste: Paste,
        went: Result<String, Why>,
        size: u64,
    ) -> Option<Effect> {
        let far = self.far_of(&paste.tab)?;
        // Given up, which was said then: one that came all the same goes.
        if !far.image_landed(paste.number) {
            let path = went.ok()?;
            return Some(Effect::Remote(Work::Image(ImageWork::Remove(paste, path))));
        }
        let lost = "the link was lost as it came. Press the key again once the tab is back";
        let text = match went {
            Ok(path) if far.image_is_there(&path) => path,
            Ok(_) => {
                self.image_failed(&far, &lost.to_string().into());
                return None;
            }
            Err(why) => {
                self.image_failed(&far, &why);
                return None;
            }
        };
        if let Some(why) = self.takes_no_path(&paste.tab) {
            self.image_not_pasted(why);
            return Some(Effect::Remote(Work::Image(ImageWork::Remove(paste, text))));
        }
        Some(Effect::SendToPane {
            target: PaneTarget::Tab(paste.tab),
            input: PaneInput::Paste { text },
            // The event log has this too, so it names no host.
            on_ok: Some(format!(
                "the image, {}, is on the tab's host, and its path was pasted",
                format_size(size)
            )),
            err_prefix: Some("the image's path wasn't pasted"),
        })
    }
}
