//! Clipboard / selection plumbing: yank paths or the last pane prompt to the
//! system clipboard, put inventory items to cwd, send/pipe the selection into
//! the active pane, and the copy/move file-op runner. All entry points are
//! `pub` — called from `actions`/`key_dispatch`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::landing::{Landing, spawn_worker};
use super::{App, ClipMsg, Effect, PaneInput, PaneTarget, Prompt, PromptKind, Wake};
use crate::clipboard::helper::{Copied, Copies, Copying};
use crate::fs::EntryKind;
use crate::keymap::PanePrefix;
use crate::remote::far_path;
use crate::ui::prompt::PromptLine;
use crate::ui::status::truncate_middle;

pub(super) mod answer;

/// The most columns of a folder's name that a prompt says it goes into.
const INTO_NAME: usize = 30;

/// What a `p` says that waits for what a yank still copies.
pub(super) const PUT_WAITS: &str = "p waits for the inventory";

/// Where the user hears how a copy went.
#[derive(Debug, Clone, Copy)]
pub(super) enum SaidIn {
    /// The status bar.
    Status,
    /// The title of the pager they are in, which covers the status bar.
    Pager,
    /// The image over the screen.
    Image,
}

/// What a copy's worker lands: what to say, `Err` why there is no copy.
#[derive(Debug)]
pub(super) struct CopySaid {
    place: SaidIn,
    said: Result<String, String>,
}

/// The copies helpers make off the loop.
#[derive(Default)]
pub(super) struct CopyWork {
    /// What to say of each, `None` if there is nothing more to. A helper that
    /// stays to serve the text, as an X11 one can, lands twice: once it has the
    /// text, and as it ends.
    pub said: Landing<Option<CopySaid>>,
    /// They take turns, and the newest wins.
    pub turns: Arc<Copies>,
    /// The answers `:copy-answer` reads, to be copied.
    pub answers: answer::AnswerReads,
}

/// How far a copy is as its key returns.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Delivery {
    /// The terminal was sent it.
    Sent,
    /// A helper is given it, and its worker says how that went.
    UnderWay,
}

impl App {
    /// yf — yank the cursor entry's absolute path, file or directory, to
    /// the system clipboard. When picks are active, yanks all of them
    /// newline-separated. Always absolute paths so the receiving
    /// shell resolves them correctly regardless of where the user
    /// pastes them, and one on another host with its host in front.
    /// The user's recurring real-world ask was a clean way to grab a
    /// path for one-off shell commands like `git restore <path>`
    /// without opening a pane.
    pub fn yank_paths_to_clipboard(&mut self) -> Vec<Effect> {
        let paths = self.state.selection_paths();
        if paths.is_empty() {
            self.state.flash_error("no path to yank");
            return Vec::new();
        }
        let text: String = paths
            .iter()
            .map(|p| far_path::copied(p))
            .collect::<Vec<_>>()
            .join("\n");
        let ok = if paths.len() == 1 {
            ClipMsg::SinglePath
        } else {
            ClipMsg::MultiPath { count: paths.len() }
        };
        vec![Effect::CopyToClipboard { text, ok }]
    }

    /// yd — yank the focused column's directory as the column lists it, so
    /// inside an archive mount the path inside the archive. Picks don't change
    /// it.
    pub fn yank_dir_to_clipboard(&self) -> Vec<Effect> {
        vec![Effect::CopyToClipboard {
            text: far_path::copied(&self.state.cur().listing.dir),
            ok: ClipMsg::SinglePath,
        }]
    }

    /// yP — yank the last prompt the user typed into the pane.
    pub fn yank_last_prompt_to_clipboard(&mut self) -> Vec<Effect> {
        let Some(text) = self.state.active_project().pane.last_pane_prompt.as_ref() else {
            self.state.flash_error("no prompt to yank");
            return Vec::new();
        };
        vec![Effect::CopyToClipboard {
            text: text.clone(),
            ok: ClipMsg::Prompt,
        }]
    }

    /// Put inventory items to the current working directory.
    /// Picked items only if any picks exist, else all.
    /// Items are removed from inventory after successful put.
    ///
    /// "All" takes in what a yank still copies, so the put waits for that
    /// ([`App::take_due_put`]).
    pub fn put_inventory_to_cwd(&mut self) -> Vec<Effect> {
        let dest = self.state.cur().listing.dir.clone();
        if self.state.inventory.picks.is_empty() && self.runtime.inventory_results.awaited() > 0 {
            self.state.put_waits = Some((self.state.active, dest));
            self.state.flash_info(PUT_WAITS);
            return Vec::new();
        }
        self.put_inventory_in(dest)
    }

    pub(super) fn put_inventory_in(&mut self, dest: PathBuf) -> Vec<Effect> {
        let ids: Vec<String> = if self.state.inventory.picks.is_empty() {
            self.state.inventory.items().map(|i| i.id.clone()).collect()
        } else {
            self.state.inventory.picks.iter().cloned().collect()
        };
        if ids.is_empty() {
            self.state.flash_error("inventory is empty");
            return Vec::new();
        }
        vec![Effect::Inventory(super::inventory_ops::InventoryOp::put(
            dest, ids,
        ))]
    }

    /// ^W s — write the current selection as shell-quoted paths to the
    /// pane's stdin, anchored on that pane's cwd ([`pane_path_payload`]), a
    /// directory ending in `/`; each as the tab's own machine has it
    /// (`as_the_tab_has`). A trailing space is appended so the user can keep
    /// typing without concatenating against the last path. No newline — let the
    /// user decide when to submit.
    pub fn send_selection_to_pane(&mut self) -> Vec<Effect> {
        if self.runtime.project().pane_tabs.is_none() {
            self.state.flash_error(super::pane_tabs::NO_PANE);
            return Vec::new();
        }
        if self.refused_while_opening() {
            return Vec::new();
        }
        let paths = self.state.selection_pane_paths();
        if paths.is_empty() {
            self.state.flash_error("nothing selected");
            return Vec::new();
        }
        let paths = match self.as_the_tab_has(paths) {
            Ok(paths) => paths,
            Err(why) => {
                self.state.flash_error(why);
                return Vec::new();
            }
        };
        let count = paths.len();
        // The anchor is the pane's cwd at delivery, which only the executor
        // can read, so the paths travel unrendered.
        vec![Effect::SendToPane {
            target: PaneTarget::Active,
            input: PaneInput::Paths(paths),
            on_ok: Some(format!(
                "sent {} to the tab",
                crate::words::counted(count, "path")
            )),
            err_prefix: Some("couldn't send to the tab"),
        }]
    }

    /// `^a ↓`, `^w ↓` and `^w ^w` — send one literal `prefix` key (Ctrl-A
    /// 0x01, Ctrl-W 0x17) to the active pane. Both are spyc's pane prefix, so
    /// the child never receives them through normal input; this is the tmux
    /// `send-prefix` escape hatch (Claude binds ^a, e.g. to expand notes, and
    /// a shell's ^w erases a word).
    pub fn send_prefix_to_pane(&mut self, prefix: PanePrefix) -> Vec<Effect> {
        if self.runtime.project().pane_tabs.is_none() {
            self.state.flash_error(super::pane_tabs::NO_PANE);
            return Vec::new();
        }
        vec![Effect::SendToPane {
            target: PaneTarget::Active,
            input: PaneInput::Bytes(vec![prefix.byte()]),
            on_ok: None,
            err_prefix: Some("couldn't send to the tab"),
        }]
    }

    /// ^W p / ^W i — read file contents of selection (or inventory) and
    /// send them to the active pane tab as bracketed paste. Each file is
    /// wrapped with a header so the recipient (e.g. Claude) knows what
    /// it's looking at.
    pub fn pipe_content_to_pane(&mut self, use_inventory: bool) -> Vec<Effect> {
        if self.runtime.project().pane_tabs.is_none() {
            self.state.flash_error("no tab is open (^a c opens one)");
            return Vec::new();
        }
        if !use_inventory && self.refused_while_opening() {
            return Vec::new();
        }
        let (inventory_ids, paths) = if use_inventory {
            let ids = self.state.inventory.selected_ids();
            if ids.is_empty() {
                self.state.flash_error("inventory is empty");
                return Vec::new();
            }
            (ids, Vec::new())
        } else {
            let paths: Vec<PathBuf> = self
                .state
                .selection_paths()
                .into_iter()
                .map(Path::to_path_buf)
                .collect();
            if paths.is_empty() {
                self.state.flash_error("nothing selected");
                return Vec::new();
            }
            (Vec::new(), paths)
        };

        vec![Effect::FileOp(super::file_ops::FileOp::PipeContent {
            use_inventory,
            inventory_ids,
            paths,
        })]
    }

    /// Resolve `raw_dest` and run a copy-like or move-like operation across
    /// the current selection. Flash a success / error message afterwards
    /// and refresh the listing so results are visible immediately.
    ///
    /// `%` in the destination refers to each source file's own basename (a
    /// literal percent is `%%`), spy-style: `M %.o` on `Makefile` renames it
    /// to `Makefile.o`, and a multi-pick `%.bak` batch-renames every selected
    /// file to its own `<name>.bak`. Without a `%` the destination is a single
    /// target (a directory to move into, or a rename when one file is selected)
    /// exactly as before.
    pub fn run_selection_to(&mut self, raw_dest: &str, is_move: bool) -> Vec<Effect> {
        let dest_trim = raw_dest.trim();
        if dest_trim.is_empty() {
            return Vec::new();
        }
        let paths: Vec<PathBuf> = self
            .state
            .selection_paths()
            .into_iter()
            .map(std::path::Path::to_path_buf)
            .collect();
        if paths.is_empty() {
            self.state.flash_error("nothing selected");
            return Vec::new();
        }
        let what = if is_move { "move files" } else { "copy files" };
        let Some(dest) = self.typed_to_make(dest_trim, what) else {
            return Vec::new();
        };
        let dest_trim = dest.as_str();
        let picked: Vec<_> = paths.iter().map(PathBuf::as_path).collect();
        self.state.will_work_on(&picked);
        // A copy loses nothing of its source, whichever file that is by now.
        let seen = is_move.then(|| self.state.seen_at(picked.iter().copied()));
        let work = &mut self.state.folders.work;
        work.was_seen(picked.iter().copied(), seen.unwrap_or_default());
        let base_dir = self.state.asked_dir().to_path_buf();

        // Per-file `%` expansion: each source resolves the destination against
        // its OWN name. Single source reuses the plain Copy/Move op (keeping
        // its "to <dest>" flash); multiple sources fan out via RenameEach.
        if dest_references_name(dest_trim) {
            let pairs: Vec<(PathBuf, PathBuf)> = paths
                .into_iter()
                .map(|src| {
                    let name = src
                        .file_name()
                        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                    let dest = resolve_dest(&expand_dest_name(dest_trim, &name), &base_dir);
                    (src, dest)
                })
                .collect();
            if pairs.len() == 1 {
                let (src, dest) = pairs.into_iter().next().expect("len == 1");
                let paths = vec![src];
                return vec![Effect::FileOp(if is_move {
                    super::file_ops::FileOp::Move { paths, dest }
                } else {
                    super::file_ops::FileOp::Copy { paths, dest }
                })];
            }
            return vec![Effect::FileOp(super::file_ops::FileOp::RenameEach {
                pairs,
                is_move,
            })];
        }

        let dest = resolve_dest(dest_trim, &base_dir);
        if is_move {
            vec![Effect::FileOp(super::file_ops::FileOp::Move {
                paths,
                dest,
            })]
        } else {
            vec![Effect::FileOp(super::file_ops::FileOp::Copy {
                paths,
                dest,
            })]
        }
    }

    /// `p` as it is drawn. A `c` or an `M` says which folder that is there it goes into,
    /// as `M conf.o` would else read as a new name.
    pub(super) fn prompt_line<'a>(&'a self, p: &'a Prompt) -> PromptLine<'a> {
        let into = matches!(p.kind, PromptKind::CopyTo | PromptKind::MoveTo)
            .then(|| self.goes_into(p.buffer.trim()))
            .flatten();
        p.line(&self.view.theme, into)
    }

    /// `into conf.o/` for a copy or a move to `dest`, a folder that an open column lists,
    /// hidden or not. The lists alone are asked: this is for the draw, and a disk may not
    /// answer. So a folder in none of them is passed over, and so is a link, which may lead
    /// to no folder.
    fn goes_into(&self, dest: &str) -> Option<String> {
        if dest.is_empty() {
            return None;
        }
        let sources = self.state.selection_paths();
        let dest = match sources.as_slice() {
            [only] if dest_references_name(dest) => {
                expand_dest_name(dest, &only.file_name()?.to_string_lossy())
            }
            _ if dest_references_name(dest) => return None,
            _ => dest.to_owned(),
        };
        let at = super::file_ops::plain(&resolve_dest(&dest, self.state.asked_dir()));
        // One onto itself is refused.
        if sources.contains(&at.as_path()) {
            return None;
        }
        let (folder, name) = (at.parent()?, at.file_name()?.to_str()?);
        let mut lists = (self.state.active_sides()).map(|side| &self.state.col(side).listing);
        let there = lists.any(|list| {
            let is_it = |e: &crate::fs::Entry| e.kind == EntryKind::Dir && e.name == name;
            list.dir == folder && list.entries.iter().any(is_it)
        });
        let shown = truncate_middle(&spyc_jar::clean::shown(name, usize::MAX), INTO_NAME);
        there.then(|| format!("into {shown}/"))
    }

    /// Set the flash message based on the result of a mutating operation.
    pub fn run_and_flash(&mut self, result: std::io::Result<()>, success_msg: String) {
        match result {
            Ok(()) => self.state.flash_info(success_msg),
            Err(e) => self
                .state
                .flash_error(format!("couldn't change permissions: {e:#}")),
        }
    }
}

/// True when `template` contains a `%` that references the source name — an
/// unescaped `%` (a literal percent is written `%%`). Drives whether a
/// copy/move destination is expanded per source file.
fn dest_references_name(template: &str) -> bool {
    let mut chars = template.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '%' {
            if chars.peek() == Some(&'%') {
                chars.next(); // `%%` is a literal percent, not a name reference
            } else {
                return true;
            }
        }
    }
    false
}

/// Expand `%` in a copy/move destination to `name` (a source file's basename);
/// `%%` is a literal percent. Mirrors [`crate::shell::expand_percent`]'s escape
/// rule but substitutes a single bare name with no shell quoting, so the result
/// is a plain path — `M %.o` on `Makefile` yields `Makefile.o`.
fn expand_dest_name(template: &str, name: &str) -> String {
    let mut out = String::with_capacity(template.len() + name.len());
    let mut chars = template.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '%' {
            if chars.peek() == Some(&'%') {
                chars.next();
                out.push('%');
            } else {
                out.push_str(name);
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// Resolve a (possibly `~`/env-bearing) destination string against `base_dir`:
/// tilde/env expansion first, then anchor a relative result on the listing dir.
fn resolve_dest(dest: &str, base_dir: &Path) -> PathBuf {
    let expanded = crate::paths::expand(dest);
    if expanded.is_absolute() {
        expanded
    } else {
        base_dir.join(expanded)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dest_references_name_detects_unescaped_percent() {
        assert!(dest_references_name("%.o"));
        assert!(dest_references_name("backup/%"));
        assert!(dest_references_name("%%-%")); // literal then a real ref
        assert!(!dest_references_name("plain.txt"));
        assert!(!dest_references_name("100%%done")); // only an escaped literal
        assert!(!dest_references_name(""));
    }

    #[test]
    fn expand_dest_name_substitutes_basename() {
        assert_eq!(expand_dest_name("%.o", "Makefile"), "Makefile.o");
        assert_eq!(expand_dest_name("%.o", "SECURITY.md"), "SECURITY.md.o");
        // Multiple refs all expand.
        assert_eq!(expand_dest_name("%/%", "a"), "a/a");
        // `%%` stays a literal percent; a bare `%` is the name.
        assert_eq!(expand_dest_name("%%-%", "x"), "%-x");
        // No ref → unchanged.
        assert_eq!(expand_dest_name("plain.txt", "x"), "plain.txt");
    }

    /// The user's exact case: `M %.o` on the cursor file renames it to
    /// `<name>.o`, in the listing dir — reusing the plain Move op for one file.
    #[test]
    fn run_selection_to_expands_percent_for_cursor_file() {
        use super::super::file_ops::FileOp;
        let mut app = App::test_app(std::env::temp_dir());
        app.state.active_project_mut().left.listing.dir = PathBuf::from("/projects/demo");
        app.seed_rows(&["Makefile", "README.md"]); // cursor at 0 = Makefile
        let fx = app.run_selection_to("%.o", true);
        match fx.as_slice() {
            [Effect::FileOp(FileOp::Move { paths, dest })] => {
                assert_eq!(paths, &[PathBuf::from("/projects/demo/Makefile")]);
                assert_eq!(dest, &PathBuf::from("/projects/demo/Makefile.o"));
            }
            _ => panic!("expected a single Move to Makefile.o"),
        }
    }

    /// Multi-pick `%` fans out per file: `%.bak` renames every picked file to
    /// its OWN `<name>.bak`, via the RenameEach op.
    #[test]
    fn run_selection_to_batch_renames_picks_via_percent() {
        use super::super::View;
        use super::super::file_ops::FileOp;
        let mut app = App::test_app(std::env::temp_dir());
        app.state.active_project_mut().left.listing.dir = PathBuf::from("/projects/demo");
        app.seed_rows(&["a.txt", "b.txt"]);
        app.state.active_project_mut().left.view = View::Dir;
        app.state
            .active_project_mut()
            .left
            .picks
            .insert(Path::new("/projects/demo/a.txt"));
        app.state
            .active_project_mut()
            .left
            .picks
            .insert(Path::new("/projects/demo/b.txt"));
        let fx = app.run_selection_to("%.bak", false);
        match fx.as_slice() {
            [Effect::FileOp(FileOp::RenameEach { pairs, is_move })] => {
                assert!(!is_move, "copy, not move");
                assert_eq!(pairs.len(), 2);
                for (src, dest) in pairs {
                    let want = PathBuf::from(format!("{}.bak", src.display()));
                    assert_eq!(dest, &want, "each picked file → its own .bak");
                }
            }
            _ => panic!("expected RenameEach for a multi-pick %"),
        }
    }
}

/// Which delivery mechanisms a copy should use, given `[clipboard] via` and whether
/// spyc is running over SSH. Returns `(local_helper, osc52)`.
///
/// Pure, and the exact counterpart of `agent_status::desktop_delivery` — the same
/// question ("does this belong on the client or the host?") with the same answer
/// shape, so the two can be reasoned about together.
///
/// `Auto` is the whole point: `pbcopy`/`xclip` set the clipboard of the machine spyc
/// runs on, which over SSH is the *server* — text the user can never paste. OSC 52
/// travels back up the connection to the terminal they're actually typing at.
pub(super) const fn clipboard_delivery(
    via: crate::config::ClipboardVia,
    is_ssh: bool,
) -> (bool, bool) {
    use crate::config::ClipboardVia as V;
    match via {
        // Over SSH the local helper is worse than useless (it silently succeeds on
        // the wrong machine), so Auto swaps to the escape rather than adding it.
        V::Auto => {
            if is_ssh {
                (false, true)
            } else {
                (true, false)
            }
        }
        V::System => (true, false),
        V::Osc52 => (false, true),
        V::Both => (true, true),
    }
}

impl super::App {
    /// Deliver `text` to the clipboard per `[clipboard] via`.
    ///
    /// Succeeds if ANY enabled mechanism succeeded — with `Both`, a terminal that
    /// ignores OSC 52 shouldn't make a working local copy look like a failure. The
    /// error carries every attempt's reason, since "yank failed" with no cause is
    /// the report that wastes an afternoon.
    ///
    /// Under `Both`, an oversized selection's OSC-52 refusal goes with the local
    /// helper's success: the user is told that the text is on this machine's
    /// clipboard only, and why, which over SSH is the server's (#2793).
    ///
    /// OSC 52 is attempted first under `Both`: it can fail *knowably* (payload over
    /// the size limit), and a real error beats the local helper's silent
    /// success-on-the-wrong-machine.
    ///
    /// `[clipboard].command` / `$SPYC_CLIPBOARD` is an exclusive top-priority tier,
    /// not one more mechanism to also try: when set, it's the ONLY thing run —
    /// `via`/OSC-52 are skipped entirely rather than layered underneath.
    ///
    /// A helper runs on a worker, and its answer lands with `ok`, what to say
    /// once it has the text, and `place`, where. OSC 52 is written here, to
    /// spyc's own stdout.
    pub(super) fn deliver_clipboard(
        &self,
        text: String,
        ok: &str,
        place: SaidIn,
    ) -> Result<Delivery, String> {
        if let Some(cmd) = crate::clipboard::resolve_override(
            self.state
                .active_project()
                .config
                .clipboard
                .command
                .as_deref(),
        ) {
            let says = Some((ok.to_owned(), place));
            self.spawn_clipboard_write(says, None, move |copying, taken| {
                crate::clipboard::copy_via_user_command(&cmd, &Arc::new(text), copying, taken)
            });
            return Ok(Delivery::UnderWay);
        }
        let (local, osc52) = clipboard_delivery(
            self.state.active_project().config.clipboard.via,
            self.view.is_ssh,
        );
        let mut refused = None;
        let mut sent = false;
        if osc52 {
            match crate::clipboard::copy_osc52(&text) {
                Ok(()) => sent = true,
                Err(e) => refused = Some(e),
            }
        }
        if sent {
            self.runtime.copies.turns.overtake();
        }
        if local {
            // With `both`, what the terminal was sent is on the user's
            // clipboard, so the helper has nothing to add to that. What the
            // terminal refused, as a copy too large for it, is only here.
            let ok = match &refused {
                Some(why) => format!("{ok}, on this machine's clipboard only: {why}"),
                None => ok.to_owned(),
            };
            let says = (!sent).then_some((ok, place));
            self.spawn_clipboard_write(says, refused.clone(), move |copying, taken| {
                crate::clipboard::copy(&Arc::new(text), copying, taken)
            });
        }
        match refused {
            _ if sent => Ok(Delivery::Sent),
            _ if local => Ok(Delivery::UnderWay),
            Some(why) => Err(why),
            None => Err("no clipboard mechanism enabled ([clipboard] via)".to_string()),
        }
    }

    /// Copy `text` and say `ok` in `place` once the clipboard has it, or why it
    /// doesn't.
    pub(super) fn copy_and_say(&mut self, text: String, ok: String, place: SaidIn) {
        self.give_up_waiting_copies();
        let said = match self.deliver_clipboard(text, &ok, place) {
            Ok(Delivery::Sent) => Ok(ok),
            Ok(Delivery::UnderWay) => return self.say_it_copies(place),
            Err(e) => Err(format!("yank failed: {e}")),
        };
        self.say_of_copy(CopySaid { place, said });
    }

    /// Copy the image `encoded` and say `ok` in the image's footer once the
    /// clipboard has it, or why it doesn't.
    pub(super) fn copy_image_and_say(&mut self, encoded: Arc<Vec<u8>>, ok: &str) {
        self.give_up_waiting_copies();
        let says = Some((ok.to_owned(), SaidIn::Image));
        self.say_it_copies(SaidIn::Image);
        self.spawn_clipboard_write(says, None, move |copying, _taken| {
            crate::clipboard::copy_image(&encoded, copying)
        });
    }

    fn say_it_copies(&mut self, place: SaidIn) {
        const COPIES: &str = "copying to the clipboard\u{2026}";
        match place {
            SaidIn::Pager => self.set_active_pager_flash(COPIES.to_owned()),
            SaidIn::Image => {
                if let Some(image) = &mut self.view.image_view {
                    image.flash = Some(COPIES.to_owned());
                }
            }
            SaidIn::Status => self.state.flash_progress(COPIES),
        }
    }

    /// Say how a copy went where the user asked for it, or in the status bar if
    /// that has closed since.
    fn say_of_copy(&mut self, CopySaid { place, said }: CopySaid) {
        if matches!(place, SaidIn::Pager) && self.active_pager_ref().is_some() {
            self.set_active_pager_flash(said.unwrap_or_else(|why| why));
        } else if let (SaidIn::Image, Some(image)) = (place, &mut self.view.image_view) {
            image.flash = Some(said.unwrap_or_else(|why| why));
        } else {
            match said {
                Ok(ok) => self.state.flash_info(ok),
                Err(why) => self.state.flash_error(why),
            }
        }
    }

    /// Run a clipboard write on a detached worker (the `graveyard_ops`
    /// template), which lands what `says` once the helper has the text, and why
    /// if it doesn't get it, with why the terminal `refused` it first. The worker
    /// lives as long as the helper: an X11 one stays to serve the text.
    fn spawn_clipboard_write(
        &self,
        says: Option<(String, SaidIn)>,
        refused: Option<String>,
        write: impl FnOnce(&mut Copying, &mut dyn FnMut()) -> std::io::Result<Copied> + Send + 'static,
    ) {
        let results = || {
            let landing = &self.runtime.copies.said;
            landing.sender(self.runtime.pane_wake_tx.clone(), Wake::ClipboardCopy)
        };
        let early = results();
        let mut copying = self.runtime.copies.turns.begin();
        let place = says.as_ref().map(|(_, place)| *place);
        let failed = move |why: String| {
            let first = refused.map_or_else(String::new, |refused| format!("{refused}; "));
            place.map(|place| CopySaid {
                place,
                said: Err(format!("clipboard: {first}{why}")),
            })
        };
        let stopped = failed.clone();
        let work = move || {
            let mut ok = says.map(|(ok, place)| CopySaid {
                place,
                said: Ok(ok),
            });
            let copied = write(&mut copying, &mut || {
                let _ = early.send(ok.take());
            });
            match copied {
                Ok(Copied::Taken) => ok,
                Ok(Copied::GivenUp) => None,
                Err(e) => failed(format!("{e:#}")),
            }
        };
        spawn_worker(results(), work, stopped);
    }

    /// Copy the answer that was read, and drain what each clipboard write landed
    /// and say it. Called each pre-recv scan, so both landings are always
    /// emptied whichever wake survived coalescing. Returns whether the frame is
    /// dirty.
    ///
    /// The clipboard is process-wide, so a copy whose pager is gone is told of
    /// where the user is, whichever project copied.
    pub(crate) fn apply_clipboard_writes(&mut self) -> bool {
        let mut dirty = self.copy_landed_answer();
        let landed = self.runtime.copies.said.drain();
        for said in landed.into_iter().flatten() {
            self.say_of_copy(said);
            dirty = true;
        }
        dirty
    }

    /// spyc leaves the terminal: a copy that its helper is still reading, or an
    /// image's, gets a moment for the rest, and one that isn't done is given up,
    /// out loud.
    pub(super) fn end_copies(&self) {
        if self.runtime.copies.turns.end() {
            crate::stderr_capture::say("spyc: the last copy may not be on the clipboard");
        }
    }

    /// Kick the middle-click clipboard read onto a detached worker
    /// (`Effect::PasteFromClipboard`'s whole body).
    ///
    /// Reading the clipboard means spawning `pbpaste`/`xclip -o`/`wl-paste` and
    /// waiting for it — up to [`crate::clipboard::PASTE_READ_BUDGET`] against a
    /// helper that never answers. On the loop thread that is a total freeze: the
    /// input reader keeps reading, but nothing dispatches and no frame is drawn,
    /// with no key to break out. So this is the `graveyard_ops` template — the
    /// worker lands its result on `runtime.pastes.clipboard` and wakes
    /// the loop; `apply_clipboard_pastes` does the routing in the pre-recv scan.
    pub(super) fn spawn_clipboard_read(&self) {
        let results = self
            .runtime
            .pastes
            .clipboard
            .sender(self.runtime.pane_wake_tx.clone(), Wake::ClipboardPaste);
        spawn_worker(results, crate::clipboard::paste, |why| {
            Err(std::io::Error::other(why))
        });
    }

    /// Drain + route every landed clipboard read. Called every pre-recv scan, so
    /// the landing is ALWAYS emptied regardless of which wake survived
    /// coalescing.
    /// Returns whether the frame is dirty plus the effects the paste produced —
    /// the caller runs them, matching `apply_archive_outcomes`.
    ///
    /// Routing happens HERE rather than at kick time: `handle_paste` decides by
    /// the focus and mode of the moment, and a read that took a second lands in a
    /// different moment than it started in. Deciding late is what makes the text
    /// go where the user is now, and it costs nothing — a middle click doesn't
    /// move focus (only the left button does), so in practice "now" and "then"
    /// are the same place.
    pub(crate) fn apply_clipboard_pastes(&mut self) -> (bool, Vec<Effect>) {
        let landed = self.runtime.pastes.clipboard.drain();
        if landed.is_empty() {
            return (false, Vec::new());
        }
        let mut effects = Vec::new();
        for read in landed {
            match read {
                Ok(text) if text.is_empty() => self.state.flash_info("paste: clipboard is empty"),
                // Reuse the paste path rather than sending bytes: routing,
                // bracketed-paste wrapping, and prompt handling are all already
                // decided there.
                Ok(text) => effects.extend(self.handle_paste(text)),
                Err(e) => self.state.flash_error(format!("paste: {e:#}")),
            }
        }
        (true, effects)
    }
}

#[cfg(test)]
mod delivery_tests {
    use super::clipboard_delivery;
    use crate::config::ClipboardVia as V;

    /// The headline: over SSH, `Auto` must NOT use the local helper. `pbcopy` on the
    /// server succeeds and puts the text somewhere the user can never paste from,
    /// which is worse than an error.
    #[test]
    fn auto_routes_to_the_client_terminal_over_ssh() {
        assert_eq!(clipboard_delivery(V::Auto, true), (false, true));
    }

    /// Locally, `Auto` stays on the helper: OSC 52 is unverifiable (no reply) and
    /// some terminals disable it, and there's no SSH problem to trade that for.
    #[test]
    fn auto_stays_local_without_ssh() {
        assert_eq!(clipboard_delivery(V::Auto, false), (true, false));
    }

    /// The explicit modes ignore SSH entirely — that's what makes them an override.
    #[test]
    fn explicit_modes_do_not_depend_on_ssh() {
        for ssh in [false, true] {
            assert_eq!(
                clipboard_delivery(V::System, ssh),
                (true, false),
                "ssh={ssh}"
            );
            assert_eq!(
                clipboard_delivery(V::Osc52, ssh),
                (false, true),
                "ssh={ssh}"
            );
            assert_eq!(clipboard_delivery(V::Both, ssh), (true, true), "ssh={ssh}");
        }
    }
}

#[cfg(test)]
mod paste_tests {
    use super::App;
    use std::time::{Duration, Instant};

    /// How long the stubbed clipboard "takes" — long enough that a read on the
    /// loop thread is unmistakable, short enough not to drag the suite.
    const SLOW_READ: Duration = Duration::from_millis(1500);

    /// Drain until the read lands, or give up. Returns the effects it produced.
    fn wait_for_paste(app: &mut App) -> Vec<super::Effect> {
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            let (dirty, fx) = app.apply_clipboard_pastes();
            if dirty {
                return fx;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the clipboard read never landed");
    }

    /// The headline: a middle-click paste must not stall the loop waiting on a
    /// clipboard helper. A wedged `xclip -o` (or a hung pasteboard server) held
    /// the whole UI — no dispatch, no frame, no key out of it — for as long as
    /// it took. The kick returns immediately; the text arrives through the landing.
    #[test]
    fn a_middle_click_paste_does_not_read_the_clipboard_on_the_loop() {
        let tmp = tempfile::tempdir().expect("tempdir");
        crate::state::with_state_root(tmp.path(), || {
            let mut app = App::test_app(std::path::PathBuf::from("/tmp/harness"));
            crate::clipboard::with_paste_stub(SLOW_READ, "pasted text", || {
                let start = Instant::now();
                app.spawn_clipboard_read();
                let kick = start.elapsed();
                assert!(
                    kick < SLOW_READ / 3,
                    "the kick waited {kick:?} on the clipboard"
                );
                // Nothing has been routed yet — the read is still running.
                assert!(!app.apply_clipboard_pastes().0);
                assert!(app.flash_text().is_none());

                wait_for_paste(&mut app);
                // File-list normal mode has nowhere to put a paste, and says so
                // with the length — which is how we know the *text* arrived and
                // not just the wake.
                assert_eq!(
                    app.flash_text(),
                    Some("paste ignored (11 chars); open `:` or `^\\` to paste")
                );
            });
        });
    }

    /// An empty clipboard is a distinct answer, not a silent no-op — and it must
    /// still come back through the landing rather than short-circuit at kick time.
    #[test]
    fn an_empty_clipboard_reports_itself() {
        let tmp = tempfile::tempdir().expect("tempdir");
        crate::state::with_state_root(tmp.path(), || {
            let mut app = App::test_app(std::path::PathBuf::from("/tmp/harness"));
            crate::clipboard::with_paste_stub(Duration::ZERO, "", || {
                app.spawn_clipboard_read();
                let fx = wait_for_paste(&mut app);
                assert!(fx.is_empty());
                assert_eq!(app.flash_text(), Some("paste: clipboard is empty"));
            });
        });
    }

    /// Two clicks, two reads: each lands its own result, so a second read
    /// can't drop the first (a middle click is cheap to repeat, and they overlap).
    #[test]
    fn overlapping_reads_both_land() {
        let tmp = tempfile::tempdir().expect("tempdir");
        crate::state::with_state_root(tmp.path(), || {
            let mut app = App::test_app(std::path::PathBuf::from("/tmp/harness"));
            crate::clipboard::with_paste_stub(Duration::from_millis(200), "ab", || {
                app.spawn_clipboard_read();
                app.spawn_clipboard_read();
                // Count what landed, not how many drains saw something:
                // one drain takes everything that landed since the last.
                let deadline = Instant::now() + Duration::from_secs(20);
                loop {
                    let landed = app.runtime.pastes.clipboard.len();
                    if landed == 2 {
                        break;
                    }
                    assert!(
                        Instant::now() < deadline,
                        "only {landed} of 2 reads landed — one clobbered the other"
                    );
                    std::thread::sleep(Duration::from_millis(10));
                }
                assert!(app.apply_clipboard_pastes().0);
            });
        });
    }
}

#[cfg(test)]
mod copy_tests {
    use super::{App, SaidIn};
    use std::time::{Duration, Instant};

    /// A helper that reads the payload and then keeps running, the way
    /// `xclip`/`xsel` do to serve the X11 selection until another app claims it.
    #[cfg(unix)]
    fn persisting_helper(dir: &std::path::Path) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let stub = dir.join("stub-persist.sh");
        crate::fork_lock::write_file(&stub, "#!/bin/sh\ncat > /dev/null\nsleep 10\n")
            .expect("write stub");
        let mut perms = std::fs::metadata(&stub).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&stub, perms).unwrap();
        stub
    }

    /// Copy "hello" by a helper that is the shell script `body`, "yanked 1 line"
    /// to be said of it, and give `then` the app.
    #[cfg(unix)]
    fn copying_by(body: &str, then: impl FnOnce(&mut App)) {
        let tmp = tempfile::tempdir().expect("tempdir");
        crate::state::with_state_root(tmp.path(), || {
            let stub = tmp.path().join("stub.sh");
            crate::fork_lock::write_program(&stub, format!("#!/bin/sh\n{body}\n"))
                .expect("write stub");
            let mut app = App::test_app(tmp.path().to_path_buf());
            // A local session's yank: over SSH, `via = "auto"` writes OSC 52
            // and runs no helper, so nothing would land.
            app.view.is_ssh = false;
            crate::clipboard::with_clipboard_override(&stub, || {
                app.copy_and_say("hello".into(), "yanked 1 line".into(), SaidIn::Status);
                assert_eq!(app.flash_text(), Some("copying to the clipboard\u{2026}"));
                then(&mut app);
            });
        });
    }

    /// What the next thing to land says.
    #[cfg(unix)]
    fn said_next(app: &mut App) -> String {
        crate::patience::until("the copy to be told of", Duration::from_millis(10), || {
            app.apply_clipboard_writes()
        });
        app.flash_text().unwrap_or_default().to_string()
    }

    #[cfg(unix)]
    fn says_why(said: &str) {
        assert!(
            said.contains("clipboard:") && said.contains("exited"),
            "the failure must be said, got {said:?}"
        );
    }

    /// **A write that fails still reaches the user, after the fact** (#350), in
    /// place of what they were told as it began. The helper reads none of the
    /// text, so it is never said to have it.
    #[cfg(unix)]
    #[test]
    fn a_failed_write_flashes_its_reason() {
        copying_by("exit 3", |app| says_why(&said_next(app)));
    }

    /// A helper that has read all may be one that stays to serve the text, so
    /// the user is told "yanked"; if it fails after all, however late, they are
    /// told that too.
    #[cfg(unix)]
    #[test]
    fn a_failure_after_the_text_was_read_is_said_when_it_comes() {
        let dir = tempfile::tempdir().expect("tempdir");
        let fails = dir.path().join("fails");
        let held = crate::test_programs::held_until(&fails);
        copying_by(&format!("cat > /dev/null\n{held}\nexit 3"), |app| {
            assert_eq!(said_next(app), "yanked 1 line");
            std::fs::write(&fails, "").expect("let the helper fail");
            says_why(&said_next(app));
        });
    }

    /// **A yank must not stall the loop while a helper persists.**
    ///
    /// A helper may stay alive after a successful copy, to serve the selection.
    ///
    /// Measured, not structural: what matters is that dispatching a yank returns
    /// promptly, wherever the waiting ends up living.
    #[cfg(unix)]
    #[test]
    fn a_yank_does_not_wait_out_a_persisting_helper_on_the_loop() {
        let tmp = tempfile::tempdir().expect("tempdir");
        crate::state::with_state_root(tmp.path(), || {
            let stub = persisting_helper(tmp.path());
            let mut app = App::test_app(tmp.path().to_path_buf());
            // A local session's yank: over SSH, `via = "auto"` writes OSC 52
            // and runs no helper, so nothing would land.
            app.view.is_ssh = false;

            crate::clipboard::with_clipboard_override(&stub, || {
                let start = Instant::now();
                app.copy_and_say("hello".into(), "yanked".into(), SaidIn::Status);
                let spent = start.elapsed();
                assert!(
                    spent < Duration::from_millis(50),
                    "the yank blocked the loop for {spent:?}"
                );

                // …and the write still really happens, reported from wherever
                // it ran. A dispatch that returns fast by doing nothing would
                // pass the assertion above.
                let deadline = Instant::now() + Duration::from_secs(20);
                loop {
                    if app.apply_clipboard_writes() {
                        assert_eq!(
                            app.flash_text(),
                            Some("yanked"),
                            "a helper that read the payload and persisted is a success"
                        );
                        return;
                    }
                    assert!(
                        Instant::now() < deadline,
                        "the clipboard write never reported back"
                    );
                    std::thread::sleep(Duration::from_millis(10));
                }
            });
        });
    }
}
