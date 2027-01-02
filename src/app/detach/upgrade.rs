//! What `:upgrade` goes by: the binary spyc started from and whether a
//! newer one is installed there, `spyc/upgrade`'s answer, and the arguments
//! an upgrade in place runs the new binary with. The upgrade itself is a
//! handover, in [`super`].

use super::super::App;
use super::{HANDED_OVER_BY, HANDED_OVER_SESSION};

/// The binary spyc runs from, as it was when spyc started: an install puts a
/// new file at the path, with another inode or another modification time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BinaryStamp {
    pub(super) path: std::path::PathBuf,
    inode: u64,
    modified: Option<std::time::SystemTime>,
}

impl BinaryStamp {
    /// The file at `path` now.
    pub fn of(path: &std::path::Path) -> Option<Self> {
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::metadata(path).ok()?;
        Some(Self {
            path: path.to_path_buf(),
            inode: meta.ino(),
            modified: meta.modified().ok(),
        })
    }

    /// Whether `now`, an open file's, is this file as it was.
    pub fn is_of(&self, now: &std::fs::Metadata) -> bool {
        use std::os::unix::fs::MetadataExt;
        self.inode == now.ino() && self.modified == now.modified().ok()
    }

    /// The file this process runs, at the path it was started by.
    ///
    /// Linux gives that file whatever is at the path since. Elsewhere it is
    /// the one at the path at the first call, which `run` makes first of all,
    /// so an install as spyc starts isn't taken for its own (#2615). Not told
    /// by when the file changed against when the process started: an upgrade
    /// in place keeps the process, and would be offered itself for ever.
    pub fn running() -> Option<Self> {
        static RUNNING: std::sync::OnceLock<Option<BinaryStamp>> = std::sync::OnceLock::new();
        RUNNING
            .get_or_init(|| {
                let at = Self::installed();
                let path = crate::paths::installed_spyc().ok()?;
                cfg!(target_os = "linux")
                    .then(|| Self::of(std::path::Path::new("/proc/self/exe")))
                    .flatten()
                    .map(|own| Self { path, ..own })
                    .or(at)
            })
            .clone()
    }

    /// The binary at the path spyc runs from, now.
    pub fn installed() -> Option<Self> {
        crate::paths::installed_spyc()
            .ok()
            .and_then(|p| Self::of(&p))
    }

    /// Whether `now` is another file than this one: a new install.
    pub fn replaced_by(&self, now: &Self) -> bool {
        self.inode != now.inode || self.modified != now.modified
    }
}

/// `:upgrade`: hand the session to the spyc installed since this one started.
pub(in crate::app) fn cmd_upgrade(app: &mut App, _args: &str) -> Vec<super::super::Effect> {
    app.runtime.handover_state.upgrade_ask.agree_to(None);
    app.runtime.upgrade_pending = true;
    Vec::new()
}

impl App {
    /// `spyc/upgrade`, from `spyc attach`: answered before anything starts
    /// (#1408), `{"upgrading": true}` with the upgrade under way, or why it
    /// won't be, which `spyc attach` says and attaches at once. It begins once
    /// that answer to `ask` is written (`super::upgrade_answer`).
    pub(in crate::app) fn accept_upgrade(&mut self, ask: u64) -> crate::mcp_cmd::McpResponse {
        use crate::mcp_cmd::McpResponse;
        // A question would go unanswered: no terminal need be attached.
        let refused = (self.leaves_already())
            .or_else(|| self.upgrade_refusal())
            .or_else(|| self.unwritten_archives())
            .or_else(|| self.work_cut_short())
            .or_else(|| self.unread_input());
        if let Some(why) = refused {
            let said = format!("upgrade: {why}");
            self.state
                .note_event(&format!("refused spyc/upgrade: {why}"));
            self.state.flash_error(said.clone());
            return McpResponse::Error { message: said };
        }
        self.agree_to_installed();
        self.runtime.upgrade_pending = true;
        self.await_upgrade_answer(ask);
        McpResponse::Ok {
            message: serde_json::json!({ "upgrading": true }).to_string(),
        }
    }

    /// Why `:upgrade` can't start now, as [`Self::upgrade`] would find: no
    /// newer spyc installed, a session with no name, a tab, capture or task
    /// outside a jar, or a `/resume` still to be typed; outside a session jar of
    /// its own, one whose jar is still starting too, and in one,
    /// [`Self::upgrade_too_soon`].
    fn upgrade_refusal(&mut self) -> Option<String> {
        let (newer, now) = self.newer_install();
        if !newer {
            let at = now.map_or_else(String::new, |n| format!(" at {}", n.path.display()));
            return Some(format!("no newer spyc is installed{at}"));
        }
        if self.state.session_name.is_none() {
            return Some("the session has no name".into());
        }
        if self.runtime.own_jar.is_some() {
            return (self.would_end_in_place())
                .or_else(Self::terminal_unread)
                .or_else(|| self.upgrade_too_soon())
                .or_else(|| self.closed_start_goes());
        }
        self.cant_go_now()
            .or_else(|| self.not_in_its_conversation())
    }

    /// Why a handover asked for from elsewhere can't start now: what would end
    /// with spyc, or a start under way, which only a `^d` here waits for as
    /// long as it takes.
    pub(in crate::app) fn cant_go_now(&mut self) -> Option<String> {
        self.open_in_front()
            .or_else(|| {
                let what = self.unjarred()?;
                Some(what.said(" and would end with spyc", "; try again in a moment"))
            })
            .or_else(|| self.closed_start_goes())
    }

    /// Why an upgrade in place is refused, when it would end something.
    pub(super) fn would_end_in_place(&mut self) -> Option<String> {
        self.open_in_front()
            .or_else(|| Some(self.ends_in_place()?.said(" and would end", "")))
    }

    /// Why an upgrade in place waits for the terminal: one that hasn't taken what
    /// spyc wrote within the probe's wait, as after a `^s` or with a frozen window,
    /// would hold the next image too, before it answers any agent (#2860).
    pub(super) fn terminal_unread() -> Option<String> {
        (!crate::term_out::drained_within(crate::terminal::READS_WITHIN)).then(|| {
            "the terminal isn't reading what spyc writes, and would hold up the new spyc; \
             try again once it does"
                .into()
        })
    }

    /// Why a session isn't let go while a closed tab's start goes on.
    pub(in crate::app) fn closed_start_goes(&self) -> Option<String> {
        let what = self.closed_start()?;
        Some(format!("{what} is still starting; try again in a moment"))
    }

    /// Why an upgrade in place, in spyc's own jar, must wait: the new image
    /// isn't told which spyc this one took the session from
    /// ([`upgrade_args`]), so it would take a jar that spyc still holds for
    /// another spyc's and leave its tab detached (#2153). Nor does it type a
    /// `/resume` this one hasn't, or check that it was entered.
    pub(in crate::app) fn upgrade_too_soon(&self) -> Option<String> {
        self.runtime.own_jar.as_ref()?;
        let Some(what) = self.still_taken_back() else {
            return self.not_in_its_conversation();
        };
        Some(format!(
            "{what} is still being restored; try again in a moment, or close it, which ends its \
             program"
        ))
    }

    /// Note the binary spyc runs from, at its start, and publish its path and
    /// how the socket thread tells whether a newer one is installed there
    /// since: it answers `spyc/behind` itself, so a loop that waits on a
    /// foreground child still answers it (#1991).
    pub(in crate::app) fn note_started_from(&mut self) {
        let started = BinaryStamp::running();
        let published = started.clone();
        let runs_from = started.as_ref().map(|s| s.path.clone());
        crate::mcp::publish_behind(runs_from, move || newer_than(published.as_ref()).0);
        self.runtime.started_from = started;
    }

    /// Whether a spyc newer than this one is installed where it runs from, and
    /// the file there now: `:upgrade`'s test, and what `spyc attach` asks.
    pub(in crate::app) fn newer_install(&self) -> (bool, Option<BinaryStamp>) {
        newer_than(self.runtime.started_from.as_ref())
    }
}

/// Whether a spyc other than `started`, the binary spyc ran from at its start,
/// is installed there now, and the file there now: `:upgrade`'s test, and
/// what `spyc attach` asks (`mcp::publish_behind`).
fn newer_than(started: Option<&BinaryStamp>) -> (bool, Option<BinaryStamp>) {
    let now = BinaryStamp::installed();
    let newer = match (started, &now) {
        (Some(then), Some(now)) => then.replaced_by(now),
        _ => false,
    };
    (newer, now)
}

/// Say on the terminal, which the full screen has left, that the session goes
/// to `exe`: a new binary's first run can take seconds before it draws
/// (#2502). Written so that a terminal gone since stops nothing.
pub(super) fn say_it_upgrades(exe: &std::path::Path) {
    use std::io::Write as _;
    let exe = spyc_jar::clean::seen(&exe.display().to_string());
    let mut out = std::io::stdout();
    let _ = writeln!(out, "[upgrading to the spyc at {exe}…]");
    let _ = out.flush();
}

/// `exe` as an `:upgrade` in place `exec`s it: with this spyc's arguments
/// ([`upgrade_args`]), and told it is the upgrade's image and this spyc's
/// instance, which it keeps even where it can't link to its jar (#2390).
pub(super) fn next_image(exe: &std::path::Path) -> std::process::Command {
    let mut image = std::process::Command::new(exe);
    image
        .args(upgrade_args(spyc_jar::knobs::args_os().into_iter().skip(1)))
        .env(
            crate::stderr_capture::UPGRADED_IN_PLACE,
            std::process::id().to_string(),
        )
        .env(
            crate::pane::jar::HANDED_INSTANCE,
            crate::pane::jar::instance_to_hand(),
        );
    image
}

/// The arguments an `:upgrade` in place runs the new binary with: this
/// spyc's, less the pid of the spyc it took the session from, which no
/// longer holds anything ([`App::upgrade_too_soon`]) and whose number may be
/// another's by now, and the id of the save it restored: the upgrade restores
/// the one it makes.
pub(super) fn upgrade_args(
    mut args: impl Iterator<Item = std::ffi::OsString>,
) -> Vec<std::ffi::OsString> {
    let handed = [HANDED_OVER_BY, HANDED_OVER_SESSION];
    let mut out = Vec::new();
    while let Some(arg) = args.next() {
        let text = arg.to_string_lossy();
        if handed.iter().any(|flag| text == *flag) {
            args.next();
        } else if !handed
            .iter()
            .any(|flag| text.starts_with(&format!("{flag}=")))
        {
            out.push(arg);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::next_image;
    use crate::fork_lock::Fork;
    use crate::pane::jar::{in_own_jar, own_spyc};

    /// Set in the copy of the test binary
    /// [`an_upgraded_spyc_that_cant_link_keeps_its_instance`] runs.
    const UPGRADED_CHILD: &str = "SPYC_INSTANCE_UPGRADE_CHILD";

    /// #2390: an `:upgrade` in place whose image can't link to its session's
    /// jar, which gives a spyc its instance, still names itself to its jars
    /// as the image before it did: a jar that still holds that image's
    /// connection names this spyc, never another one, and its tab is taken
    /// back.
    #[test]
    fn an_upgraded_spyc_that_cant_link_keeps_its_instance() {
        use std::os::unix::process::CommandExt;
        let args = [
            "--exact",
            "app::detach::upgrade::tests::an_upgraded_spyc_that_cant_link_keeps_its_instance",
            "--nocapture",
            "--test-threads=1",
        ];
        if std::env::var_os(UPGRADED_CHILD).is_some() {
            if !crate::stderr_capture::upgraded_in_place() {
                // Linked to its jar, whose instance it takes; the next
                // image links to none.
                in_own_jar("00000000000000b6");
                println!("named {}", own_spyc());
                let err = next_image(&std::env::current_exe().unwrap()).exec();
                panic!("exec: {err}");
            }
            println!("named {}", own_spyc());
            return;
        }
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(args)
            .env(UPGRADED_CHILD, "1")
            .fork_output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(out.status.success(), "the child failed: {said}");
        let words: Vec<&str> = said
            .split("named ")
            .skip(1)
            .filter_map(|rest| rest.lines().next())
            .collect();
        assert!(
            words.len() == 2 && words[0].contains("#00000000000000b6@"),
            "premise: each image names itself, the first by its jar's instance: {said}"
        );
        assert_eq!(
            words[0], words[1],
            "the upgraded spyc, its link failed, is another owner to its own jars"
        );
    }
}
