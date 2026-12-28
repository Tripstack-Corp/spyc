//! App-layer glue for the installable agent skill (`crate::skill`): the startup
//! update offer and the `:skill` command.

use std::path::PathBuf;
use std::time::Duration;

use crate::app::landing::spawn_worker;
use crate::app::{App, Effect, Mode, Prompt, PromptKind, Wake};
use crate::skill;
use crate::ui::pager::PagerView;

/// How long spyc, leaving, waits for the skill's files before it says so, and
/// in all: a few small files, each synced.
const SAY_AFTER: Duration = Duration::from_secs(1);
const LEAVE_AFTER: Duration = Duration::from_secs(10);

/// What the skill's worker is asked to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SkillOp {
    /// `:skill update`.
    Install,
    /// `:skill update replace`, and whose if it said.
    Replace(Option<skill::Host>),
    /// A `y` to the startup offer, which said whether it is `over_edits`.
    Refresh {
        over_edits: bool,
    },
    Remove,
}

/// What it did.
#[derive(Debug, Default)]
pub(super) struct SkillDone {
    /// The hosts it was done for.
    hosts: Vec<&'static str>,
    /// Those whose skill is the user's own or edited, and was left.
    kept: Vec<&'static str>,
    /// The folders where it replaced the user's own.
    replaced: Vec<PathBuf>,
    /// Whether notes of the user's stay in a folder it was removed from.
    notes: bool,
    /// Whether [`skill::copy_left`] has something to say, once it was done.
    left: bool,
    /// Whether [`skill::no_claude_folder`] has.
    unplaced: bool,
}

impl SkillDone {
    fn of(done: skill::Outcome, left: bool) -> Self {
        Self {
            hosts: done.done.iter().map(|(host, _)| host.label()).collect(),
            kept: done.kept.iter().map(|(host, ..)| host.label()).collect(),
            replaced: done.replaced,
            notes: done.notes,
            left,
            unplaced: skill::no_claude_folder().is_some(),
        }
    }

    /// `said`, and in a few words what wasn't touched: a message row is short,
    /// so `:skill` has the folders, the reasons and what to do.
    fn with_rest(&self, mut said: String) -> String {
        if self.notes {
            said.push_str("; your notes stay");
        }
        let mut kept: Vec<String> = self.kept.iter().map(|host| format!("{host}'s")).collect();
        if self.left {
            kept.push("an old copy".into());
        }
        let mut rest = Vec::new();
        if self.unplaced {
            rest.push("none for claude".to_string());
        }
        if !kept.is_empty() {
            rest.push(format!("kept {}", kept.join(" + ")));
        }
        if rest.is_empty() {
            return said;
        }
        format!("{said}; {}: see `:skill`", rest.join(", "))
    }
}

pub(super) type SkillOutcome = (SkillOp, anyhow::Result<SkillDone>);

/// A host's skill in a word or two.
fn state_of(status: &skill::Status) -> String {
    match status {
        skill::Status::NotInstalled => "not installed".into(),
        skill::Status::NotOurs => "not spyc's".into(),
        skill::Status::UpToDate { version } => format!("v{version} ok"),
        skill::Status::Stale { version } => format!("v{version} STALE"),
        skill::Status::Modified {
            version,
            stale: true,
        } => format!("v{version} EDITED + STALE"),
        skill::Status::Modified { version, .. } => format!("v{version} EDITED"),
    }
}

/// What to say once the user's copy in each of `folders` is replaced. The
/// folder comes first, as a long one may not leave room for the rest.
fn replaced(folders: &[String]) -> String {
    format!(
        "replaced your copy in {}; `:graveyard` has the old one",
        folders.join(", ")
    )
}

/// Why a bare `:skill update replace` did nothing: each of `kept` has a copy of
/// the user's own, and it named none.
fn whose_to_replace(kept: &[&str]) -> String {
    let (first, rest) = kept.split_first().unwrap_or((&"claude", &[]));
    let rest: Vec<String> = rest.iter().map(|host| format!("{host}'s")).collect();
    format!(
        "nothing replaced: say whose, as `:skill update replace {first}` (you also have {})",
        rest.join(" + ")
    )
}

/// The update offer's question for `who` (e.g. `claude + codex skill`).
/// Staleness is a content hash, and a `-CURRENT` build keeps one version for
/// the whole cycle, so equal versions still mean this build's copy changed.
fn offer_text(who: &str, installed: &str, available: &str, overwrites_edits: bool) -> String {
    let why = if installed == available {
        format!("this build's copy changed; both say {available}")
    } else {
        format!("installed {installed}, available {available}")
    };
    if overwrites_edits {
        format!(
            "{who} 'spyc' is out of date ({why}) — but you have local edits an update would REPLACE. Update anyway?"
        )
    } else {
        format!("{who} 'spyc' is out of date ({why}). Update it?")
    }
}

impl App {
    /// Raise the `[Y/n]` update offer if there is one to make. Called once at
    /// startup; the decision of *whether* to offer is
    /// [`skill::startup_offer`] (pure, tested there).
    pub(super) fn maybe_offer_skill_update(&mut self) {
        // Don't displace a prompt already on screen (e.g. a project's
        // startup-tabs consent) — the skill offer is the least urgent thing
        // spyc could ask about.
        if !matches!(self.state.mode, Mode::Normal) {
            return;
        }
        let fingerprint = skill::embedded_fingerprint();
        let statuses = skill::status_all();
        let declined = crate::state::skill_prompt::declined(&fingerprint);
        let Some(overwrites_edits) = skill::startup_offer(&statuses, declined) else {
            return;
        };
        // Name the hosts that are actually behind, so the prompt says whose skill
        // is being touched rather than a vague "your skill".
        let behind: Vec<&str> = statuses
            .iter()
            .filter(|(_, s)| {
                !matches!(
                    s,
                    skill::Status::NotInstalled
                        | skill::Status::NotOurs
                        | skill::Status::UpToDate { .. }
                )
            })
            .map(|(h, _)| h.label())
            .collect();
        let who = if behind.is_empty() {
            "skill".to_string()
        } else {
            format!("{} skill", behind.join(" + "))
        };
        let installed = statuses
            .iter()
            .find_map(|(_, s)| s.installed_version())
            .unwrap_or("unknown");
        let prompt = offer_text(&who, installed, skill::embedded_version(), overwrites_edits);
        self.state.mode = Mode::Prompting(Prompt::simple(
            PromptKind::SkillUpdate {
                fingerprint,
                overwrites_edits,
            },
            prompt,
        ));
    }

    /// Bare `:skill`: each agent's skill, on the message row. What it can't
    /// hold, as whose is kept and why, is said in the pager.
    fn say_skill_status(&mut self) {
        let embedded = skill::embedded_version();
        let hosts = skill::hosts();
        let states: Vec<_> = hosts
            .iter()
            .map(|(host, dir)| (host.label(), dir, state_of(&skill::status_in(dir))))
            .collect();
        let kept = hosts
            .iter()
            .filter_map(|(host, dir)| Some(skill::Kept::of(dir)?.says(*host, dir)));
        let left = skill::copy_left(skill::default_claude_dir().as_deref(), &hosts);
        let more: Vec<String> = kept.chain(skill::no_claude_folder()).chain(left).collect();
        if more.is_empty() {
            let parts: Vec<String> = states.iter().map(|(h, _, s)| format!("{h}: {s}")).collect();
            self.state.flash_info(format!(
                "spyc skill (v{embedded} available) — {} — `:skill update`",
                parts.join(", ")
            ));
            return;
        }
        let mut lines = vec![format!("spyc skill (v{embedded} available)"), String::new()];
        lines.extend(
            states
                .iter()
                .map(|(host, dir, state)| format!("{host}: {state}, in {}", dir.display())),
        );
        for line in more {
            lines.extend([String::new(), line]);
        }
        let mut view = PagerView::new_plain("skill", lines);
        view.wrap = true;
        self.set_pager(view);
    }

    /// `:skill [status|update [replace [AGENT]]|remove|ask]` — manage the installed
    /// skill. Bare `:skill` reports status, which is the common case.
    pub(super) fn cmd_skill(&mut self, arg: &str) -> Vec<Effect> {
        let words: Vec<&str> = arg.split_whitespace().collect();
        match words[..] {
            [] | ["status"] => self.say_skill_status(),
            ["update" | "install"] => self.start_skill_work(SkillOp::Install),
            ["update" | "install", "replace"] => self.start_skill_work(SkillOp::Replace(None)),
            ["update" | "install", "replace", agent] => match skill::Host::named(agent) {
                Some(host) => self.start_skill_work(SkillOp::Replace(Some(host))),
                None => self.state.flash_error(format!(
                    "no agent '{agent}' has a spyc skill — {}",
                    skill::Host::ALL.map(skill::Host::label).join(" | ")
                )),
            },
            ["remove" | "uninstall"] => self.start_skill_work(SkillOp::Remove),
            ["ask"] => {
                crate::state::skill_prompt::clear();
                self.state
                    .flash_info("skill update will be offered again on next launch");
            }
            _ => {
                let got = crate::shell::assignments::without_values(arg.trim());
                self.state.flash_error(format!(
                    "unknown :skill arg '{got}' — status | update [replace [AGENT]] | remove | ask"
                ));
            }
        }
        Vec::new()
    }

    /// Write or remove the skill's files on a worker: each is synced, which a
    /// slow disk makes long. One at a time, as both change the same files.
    pub(super) fn start_skill_work(&mut self, op: SkillOp) {
        if self.runtime.skill_work.awaited() > 0 {
            self.state.flash_error(
                "the spyc skill's files are still being written; try again in a moment",
            );
            return;
        }
        let targets = skill::hosts();
        let default = skill::default_claude_dir();
        let cooking = self.start_cooking();
        let landed = self
            .runtime
            .skill_work
            .sender_awaited(self.loop_waker(Wake::Skill));
        spawn_worker(
            landed,
            crate::state::on_this_root(move || {
                let _cooking = cooking;
                let install = |which| skill::install_to(targets.clone(), which);
                let done = match op {
                    SkillOp::Install => install(skill::Install::All),
                    SkillOp::Replace(whose) => install(skill::Install::Replacing(whose)),
                    SkillOp::Refresh { over_edits } => {
                        install(skill::Install::Installed { over_edits })
                    }
                    SkillOp::Remove => skill::remove_from(targets.clone()),
                };
                let done = done.map(|done| {
                    let left = skill::copy_left(default.as_deref(), &targets);
                    SkillDone::of(done, left.is_some())
                });
                (op, done)
            }),
            move |why| (op, Err(anyhow::anyhow!(why))),
        );
    }

    /// Say what the skill's worker did. Whether anything landed.
    pub(super) fn apply_skill_outcomes(&mut self) -> bool {
        let landed = self.runtime.skill_work.drain();
        let any = !landed.is_empty();
        for (op, done) in landed {
            self.apply_skill_outcome(op, done);
        }
        any
    }

    fn apply_skill_outcome(&mut self, op: SkillOp, done: anyhow::Result<SkillDone>) {
        let done = match done {
            Ok(done) => done,
            Err(e) => {
                let what = if op == SkillOp::Remove {
                    "remove"
                } else {
                    "install"
                };
                self.state
                    .flash_error(format!("skill {what} failed: {e:#}"));
                return;
            }
        };
        if !done.replaced.is_empty() {
            self.reload_graveyard_rows();
        }
        let where_ = done.hosts.join(" + ");
        let none = done.hosts.is_empty();
        let said = match op {
            SkillOp::Replace(_) if !done.kept.is_empty() => {
                self.state.flash_error(whose_to_replace(&done.kept));
                return;
            }
            SkillOp::Replace(_) if !done.replaced.is_empty() => {
                crate::state::skill_prompt::clear();
                let folders: Vec<String> = (done.replaced.iter())
                    .map(|dir| crate::paths::display_tilde(dir))
                    .collect();
                replaced(&folders)
            }
            SkillOp::Install | SkillOp::Replace(_) => {
                // A manual update is an explicit decision, so clear any
                // remembered decline — otherwise a later edit to the skill
                // would stay silenced by a stale "no".
                crate::state::skill_prompt::clear();
                if none {
                    "spyc skill not installed".to_string()
                } else {
                    format!(
                        "spyc skill v{} installed for {where_}",
                        skill::embedded_version(),
                    )
                }
            }
            SkillOp::Refresh { .. } if none => "spyc skill not updated".to_string(),
            SkillOp::Refresh { .. } if !done.replaced.is_empty() => {
                let copies = if done.replaced.len() > 1 {
                    "copies"
                } else {
                    "copy"
                };
                format!("spyc skill updated for {where_}; `:graveyard` has your old {copies}")
            }
            SkillOp::Refresh { .. } => {
                format!("spyc skill updated for {where_} (`:skill` to manage)")
            }
            SkillOp::Remove if none && !done.kept.is_empty() => {
                "spyc skill not removed".to_string()
            }
            SkillOp::Remove if none => "spyc skill was not installed".to_string(),
            SkillOp::Remove => format!("spyc skill removed from {where_}"),
        };
        self.state.flash_info(done.with_rest(said));
    }

    /// Wait for the skill's worker, if one runs, as spyc leaves (`leaving`, as
    /// the event log names it): half its files written would read as the
    /// user's edits at the next start. A disk that doesn't answer in
    /// [`LEAVE_AFTER`] is left to it, and the user told.
    pub(super) fn finish_skill_work(&mut self, leaving: &str) {
        let mut left = LEAVE_AFTER;
        while self.runtime.skill_work.awaited() > 0 {
            let first = left == LEAVE_AFTER;
            let wait = if first { SAY_AFTER } else { left };
            if self.runtime.skill_work.wait(wait) {
                self.apply_skill_outcomes();
            } else if first {
                left -= wait;
                self.say_it_waits(leaving, "the spyc skill's files");
            } else {
                let said =
                    "the spyc skill's files weren't done in time: `:skill` says how they are";
                crate::stderr_capture::say(format_args!("spyc: {said}"));
                self.state.note_event(&format!("{leaving}: {said}"));
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{offer_text, replaced, whose_to_replace};
    use crate::app::{App, Mode, Prompt, PromptKind};
    use crate::fs::atomic::steps_of;
    use crate::skill;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    /// Whether every host's skill is this build's.
    fn up_to_date() -> bool {
        let each = skill::status_all();
        each.iter()
            .all(|(_, s)| matches!(s, skill::Status::UpToDate { .. }))
    }

    /// #2552: the skill's files are synced, so spyc's first thread writes none
    /// of them: neither `:skill update` nor a `y` to the startup offer.
    #[test]
    fn the_first_thread_writes_none_of_the_skills_files() {
        let tmp = tempfile::tempdir().unwrap();
        let written = |what| {
            crate::patience::until(what, std::time::Duration::from_millis(5), up_to_date);
        };
        crate::state::with_state_root(&tmp.path().join("state"), || {
            skill::with_hosts_under(&tmp.path().join("skills"), || {
                let mut app = App::test_app(tmp.path().to_path_buf());
                let steps = steps_of(|| {
                    app.cmd_skill("update");
                });
                assert!(steps.is_empty(), ":skill update: {steps:?}");
                written("the skill's files");
                app.finish_skill_work("quit");

                let edited = tmp.path().join("skills/claude/SKILL.md");
                std::fs::write(edited, "an older copy").unwrap();
                app.state.mode = Mode::Prompting(Prompt::simple(
                    PromptKind::SkillUpdate {
                        fingerprint: "f".into(),
                        overwrites_edits: true,
                    },
                    "Update it?".to_string(),
                ));
                let y = KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE);
                let steps = steps_of(|| {
                    let _ = app.handle_key(y).unwrap();
                });
                assert!(steps.is_empty(), "y: {steps:?}");
                app.finish_skill_work("quit");
                written("the edited file, written again");
                assert_eq!(
                    app.flash_text(),
                    Some("spyc skill updated for claude + agy; `:graveyard` has your old copy")
                );
            });
        });
    }

    /// The columns of a small terminal's message row.
    const ROW: usize = 100;

    /// The message `:skill ARG` left, once its files are done.
    fn done_by(app: &mut App, arg: &str) -> String {
        app.view.project_mut().pager = None;
        app.state.flash = None;
        app.cmd_skill(arg);
        app.finish_skill_work("quit");
        app.flash_text().unwrap_or_default().to_string()
    }

    /// `:skill ARG` and, once its files are done, the message it left, which
    /// a row of [`ROW`] holds.
    fn said_to(app: &mut App, arg: &str) -> String {
        let said = done_by(app, arg);
        assert!(said.chars().count() <= ROW, ":skill {arg} is cut: {said}");
        said
    }

    /// What bare `:skill` opens, a paragraph a line.
    fn opened(app: &mut App) -> Vec<String> {
        said_to(app, "");
        let pager = app.view.project().pager.as_ref().expect("a pager");
        (pager.lines.iter())
            .map(|line| line.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect()
    }

    /// An app whose agents' skill folders are under the folder `body` gets.
    fn with_skills(body: impl FnOnce(&mut App, &std::path::Path)) {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let skills = tmp.path().join("skills");
            skill::with_hosts_under(&skills, || {
                body(&mut App::test_app(tmp.path().to_path_buf()), &skills);
            });
        });
    }

    /// A copy in `~/.claude` that Claude Code no longer reads, as
    /// `CLAUDE_CONFIG_DIR` names another folder, is told of and left as it is.
    /// The message says where to read more, and `:skill` has the folder and
    /// the reason.
    #[test]
    fn a_copy_in_the_old_place_is_named_and_left() {
        with_skills(|app, skills| {
            let old = skills.join("old-claude");
            skill::install_in(&old).unwrap();
            for arg in ["update", "remove"] {
                let said = said_to(app, arg);
                assert!(
                    said.contains("an old copy") && said.ends_with("see `:skill`"),
                    ":skill {arg}: {said}"
                );
                assert!(old.join("SKILL.md").is_file(), ":skill {arg} took it");
            }
            let lines = opened(app);
            let line = lines
                .iter()
                .find(|line| line.contains(&old.display().to_string()))
                .unwrap_or_else(|| panic!("{lines:?}"));
            assert!(line.contains("CLAUDE_CONFIG_DIR"), "{line}");
        });
    }

    /// A `spyc` skill of the user's own, and one of spyc's they edited, are
    /// neither replaced nor removed until they say `replace`. The other
    /// agents' are, and `:skill` says whose is what and what to do.
    #[test]
    fn a_skill_of_the_users_own_is_kept_until_they_say_replace() {
        for edited in [false, true] {
            with_skills(|app, skills| {
                let (own, agy) = (skills.join("claude"), skills.join("agy"));
                if edited {
                    skill::install_in(&own).unwrap();
                } else {
                    std::fs::create_dir_all(&own).unwrap();
                }
                let words = || std::fs::read_to_string(own.join("SKILL.md")).unwrap();
                std::fs::write(own.join("SKILL.md"), "my own words").unwrap();

                for (arg, theirs) in [("update", true), ("remove", false)] {
                    let said = said_to(app, arg);
                    assert_eq!(words(), "my own words", ":skill {arg}: {said}");
                    assert_eq!(agy.join("SKILL.md").exists(), theirs, "{said}");
                    assert!(
                        said.contains("kept claude's") && said.ends_with("see `:skill`"),
                        ":skill {arg}: {said}"
                    );
                }

                let lines = opened(app);
                let of_it = |words: &str| {
                    let named = |l: &&String| l.contains(&own.display().to_string());
                    lines.iter().filter(named).any(|l| l.contains(words))
                };
                let whose = if edited { "EDITED" } else { "not spyc's" };
                assert!(of_it(whose), "{lines:?}");
                assert!(of_it("`:skill update replace claude`"), "{lines:?}");

                done_by(app, "update replace");
                assert!(up_to_date(), "replace");
            });
        }
    }

    /// The user's own words in `skills`' `host` folder, where spyc's go.
    fn write_own(skills: &std::path::Path, host: &str) -> std::path::PathBuf {
        let dir = skills.join(host);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("SKILL.md"), format!("my {host}")).unwrap();
        dir
    }

    /// `replace` takes one copy of the user's: the only one, or that of the
    /// agent it names. With more and none named it touches nothing and says
    /// what to type.
    #[test]
    fn replace_takes_the_copy_it_was_told_to() {
        with_skills(|app, skills| {
            let (claude, agy) = (write_own(skills, "claude"), write_own(skills, "agy"));
            let own = |dir: &std::path::Path| {
                let words = std::fs::read_to_string(dir.join("SKILL.md")).unwrap();
                words.starts_with("my ")
            };
            let said = said_to(app, "update replace");
            assert!(own(&claude) && own(&agy), "{said}");
            assert!(
                said.contains("`:skill update replace claude`") && said.contains("agy's"),
                "{said}"
            );

            let said = done_by(app, "update replace agy");
            assert!(own(&claude) && !own(&agy), "{said}");
            let folder = crate::paths::display_tilde(&agy);
            assert!(
                said.contains(&format!("replaced your copy in {folder}")),
                "{said}"
            );

            let said = done_by(app, "update replace");
            assert!(!own(&claude), "the only one left: {said}");
            let folder = crate::paths::display_tilde(&claude);
            assert!(
                said.contains(&format!("replaced your copy in {folder}")),
                "{said}"
            );

            // None is the user's: nothing is said to be replaced.
            let said = said_to(app, "update replace agy");
            assert!(!said.contains("replaced"), "{said}");

            write_own(skills, "claude");
            let said = said_to(app, "update replace clod");
            assert!(own(&claude), "{said}");
            for whose in ["clod", "claude", "codex", "agy"] {
                assert!(said.contains(whose), "{whose}: {said}");
            }
        });
    }

    /// Said of a usual folder, or with three copies to choose from, the message
    /// is whole.
    #[test]
    fn what_replace_says_fits_the_row() {
        let usual = replaced(&["~/.gemini/config/skills/spyc".to_string()]);
        let asked = whose_to_replace(&["claude", "codex", "agy"]);
        for said in [usual, asked] {
            assert!(said.chars().count() <= ROW, "{said}");
        }
    }

    /// What is replaced is in the graveyard first, whole, be the folder a link
    /// or not; with no graveyard to take it, it stays.
    #[test]
    fn a_replaced_copy_is_in_the_graveyard() {
        use crate::state::graveyard::Graveyard;
        with_skills(|app, skills| {
            let real = write_own(skills, "real");
            std::fs::write(real.join("mine.md"), "a note").unwrap();
            std::os::unix::fs::symlink(&real, skills.join("claude")).unwrap();
            let graveyard = crate::state::state_root().unwrap().join("graveyard");
            std::fs::create_dir_all(graveyard.parent().unwrap()).unwrap();
            std::fs::write(&graveyard, "in its way").unwrap();
            let said = done_by(app, "update replace claude");
            let words = || std::fs::read_to_string(real.join("SKILL.md")).unwrap();
            assert_eq!(words(), "my real", "{said}");

            std::fs::remove_file(&graveyard).unwrap();
            let said = done_by(app, "update replace claude");
            assert_ne!(words(), "my real", "{said}");
            let kept = Graveyard::load().entries;
            assert_eq!(kept.len(), 1, "{said}");
            let back = tempfile::tempdir().unwrap();
            Graveyard::restore(&kept[0], back.path()).unwrap();
            let kept = back.path().join(&kept[0].filename);
            for (name, text) in [("SKILL.md", "my real"), ("mine.md", "a note")] {
                assert_eq!(std::fs::read_to_string(kept.join(name)).unwrap(), text);
            }
        });
    }

    /// What is replaced through a folder of the copy that is a link, as one a
    /// dotfiles manager makes, is in the graveyard too, or is left alone.
    #[test]
    fn a_replaced_copy_with_a_linked_folder_loses_no_words() {
        use crate::state::graveyard::Graveyard;
        with_skills(|app, skills| {
            let dir = write_own(skills, "claude");
            let dotfiles = skills.join("dotfiles");
            std::fs::create_dir_all(&dotfiles).unwrap();
            let words = dotfiles.join("git.md");
            std::fs::write(&words, "my git notes").unwrap();
            std::os::unix::fs::symlink(&dotfiles, dir.join("references")).unwrap();
            let said = done_by(app, "update replace claude");

            let left = std::fs::read_to_string(&words).unwrap();
            let back = tempfile::tempdir().unwrap();
            let kept = Graveyard::load().entries;
            for entry in &kept {
                Graveyard::restore(entry, back.path()).unwrap();
            }
            let buried = kept.iter().any(|entry| {
                let refs = back.path().join(&entry.filename).join("references");
                !refs.is_symlink()
                    && std::fs::read_to_string(refs.join("git.md"))
                        .is_ok_and(|text| text == "my git notes")
            });
            assert!(
                left == "my git notes" || buried,
                "the user's words are gone, and it said: {said}"
            );
        });
    }

    /// A `y` to the startup offer that names edits, and the message it left.
    fn yes_over_edits(app: &mut App) -> String {
        app.state.flash = None;
        app.state.mode = Mode::Prompting(Prompt::simple(
            PromptKind::SkillUpdate {
                fingerprint: "f".into(),
                overwrites_edits: true,
            },
            "Update it?".to_string(),
        ));
        let y = KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE);
        let _ = app.handle_key(y).unwrap();
        app.finish_skill_work("quit");
        app.flash_text().unwrap_or_default().to_string()
    }

    /// All there is under `dir`, no link followed: a file's text, where a link
    /// leads, and nothing for a folder.
    fn tree(dir: &std::path::Path) -> std::collections::BTreeMap<std::path::PathBuf, String> {
        let mut all = std::collections::BTreeMap::new();
        let mut folders = vec![dir.to_path_buf()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap() {
                let at = entry.unwrap().path();
                let holds = if at.is_symlink() {
                    std::fs::read_link(&at).unwrap().display().to_string()
                } else if at.is_dir() {
                    folders.push(at.clone());
                    String::new()
                } else {
                    std::fs::read_to_string(&at).unwrap()
                };
                all.insert(at, holds);
            }
        }
        all
    }

    /// Where a folder spyc writes in is a link, neither form of `replace` nor
    /// the `y` that names edits changes anything, the other agents' copies
    /// included, and each names the link. The graveyard would hold the link
    /// alone, not what it leads to.
    #[test]
    fn a_linked_folder_in_the_copy_is_named_and_nothing_is_changed() {
        use crate::state::graveyard::Graveyard;
        type Do = fn(&mut App) -> String;
        let ways: [(&str, Do); 3] = [
            ("replace agy", |app| done_by(app, "update replace agy")),
            ("replace", |app| done_by(app, "update replace")),
            ("y", yes_over_edits),
        ];
        // To a folder beside the copy, to nothing, back into the copy, to itself.
        for to in ["../dotfiles", "../nowhere", ".", "references"] {
            for whole_is_a_link in [false, true] {
                for (way, ask) in ways {
                    with_skills(|app, skills| {
                        done_by(app, "update");
                        // The copy written before it has something to be done too.
                        std::fs::remove_file(skills.join("claude/SKILL.md")).unwrap();
                        let mut dir = skills.join("agy");
                        if whole_is_a_link {
                            let real = skills.join("real");
                            std::fs::rename(&dir, &real).unwrap();
                            std::os::unix::fs::symlink(&real, &dir).unwrap();
                            dir = real;
                        }
                        let dotfiles = skills.join("dotfiles");
                        std::fs::create_dir_all(&dotfiles).unwrap();
                        std::fs::write(dotfiles.join("git.md"), "my git notes").unwrap();
                        std::fs::write(dir.join("SKILL.md"), "my words").unwrap();
                        std::fs::remove_dir_all(dir.join("references")).unwrap();
                        std::os::unix::fs::symlink(to, dir.join("references")).unwrap();

                        let before = tree(skills);
                        let said = ask(app);
                        let case = format!("{way}, a link to {to}, {whole_is_a_link}: {said}");
                        assert_eq!(tree(skills), before, "{case}");
                        assert!(said.contains("agy/references is a link"), "{case}");
                        assert!(Graveyard::load().entries.is_empty(), "{case}");
                    });
                }
            }
        }
    }

    /// A link in a folder of the copy that spyc writes nothing through, two
    /// levels down, stops no `replace`, and what it leads to stays.
    #[test]
    fn a_linked_folder_spyc_writes_nothing_in_stays() {
        with_skills(|app, skills| {
            let dir = write_own(skills, "claude");
            let dotfiles = write_own(skills, "dotfiles");
            std::fs::create_dir_all(dir.join("references")).unwrap();
            let link = dir.join("references/mine");
            std::os::unix::fs::symlink(&dotfiles, &link).unwrap();
            let before = tree(&dotfiles);
            let said = done_by(app, "update replace claude");
            assert!(said.contains("replaced your copy"), "{said}");
            assert_eq!(std::fs::read_link(&link).unwrap(), dotfiles);
            assert_eq!(tree(&dotfiles), before);
        });
    }

    /// An agent's name is taken in any letter case.
    #[test]
    fn replace_takes_an_agents_name_in_any_case() {
        with_skills(|app, skills| {
            for name in ["Claude", "CLAUDE"] {
                write_own(skills, "claude");
                let said = done_by(app, &format!("update replace {name}"));
                assert!(said.contains("replaced your copy"), "{name}: {said}");
            }
        });
    }

    /// `:skill remove` takes the files spyc wrote. Notes the user keeps beside
    /// them stay, and don't stand in the way of the next install.
    #[test]
    fn notes_beside_spycs_files_outlive_them() {
        with_skills(|app, skills| {
            said_to(app, "update");
            let note = skills.join("claude/references/mine.md");
            std::fs::write(&note, "a note").unwrap();
            let said = said_to(app, "remove");
            assert_eq!(std::fs::read_to_string(&note).unwrap_or_default(), "a note");
            assert!(said.contains("your notes stay"), "{said}");
            assert!(!skills.join("claude/SKILL.md").exists(), "{said}");
            assert!(!skills.join("claude/references/git.md").exists(), "{said}");
            assert!(!skills.join("agy").exists(), "an empty folder goes: {said}");
            assert_eq!(said_to(app, "remove"), "spyc skill was not installed");

            said_to(app, "update");
            assert!(up_to_date(), "installed again beside the note");
            assert_eq!(std::fs::read_to_string(&note).unwrap(), "a note");
        });
    }

    /// The startup offer that didn't say there are edits doesn't replace any.
    #[test]
    fn an_offer_that_named_no_edits_replaces_none() {
        with_skills(|app, skills| {
            said_to(app, "update");
            let file = skills.join("claude/SKILL.md");
            std::fs::write(&file, "my edit").unwrap();
            for (overwrites_edits, after) in [(false, true), (true, false)] {
                app.state.mode = Mode::Prompting(Prompt::simple(
                    PromptKind::SkillUpdate {
                        fingerprint: "f".into(),
                        overwrites_edits,
                    },
                    "Update it?".to_string(),
                ));
                let y = KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE);
                let _ = app.handle_key(y).unwrap();
                app.finish_skill_work("quit");
                let kept = std::fs::read_to_string(&file).unwrap() == "my edit";
                assert_eq!(kept, after, "{overwrites_edits}: {:?}", app.flash_text());
            }
        });
    }

    /// A quit waits for the skill's files, but not for ever: a disk that
    /// doesn't answer, as a lost mount's, would hold it. Here the worker is
    /// done after a minute.
    #[test]
    fn a_quit_leaves_a_skills_worker_that_never_answers() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            let landed = (app.runtime.skill_work).sender_awaited(std::sync::Arc::new(|| {}));
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_mins(1));
                let _ = landed.send((super::SkillOp::Install, Ok(super::SkillDone::default())));
            });
            app.see_closes_out("quit");
            assert_eq!(
                app.runtime.skill_work.awaited(),
                1,
                "it waited the worker out"
            );
        });
    }

    /// One that is only slow is waited for past the word that spyc waits.
    #[test]
    fn a_quit_waits_for_a_slow_skills_worker() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            let landed = (app.runtime.skill_work).sender_awaited(std::sync::Arc::new(|| {}));
            std::thread::spawn(move || {
                std::thread::sleep(super::SAY_AFTER * 2);
                let _ = landed.send((super::SkillOp::Install, Ok(super::SkillDone::default())));
            });
            app.see_closes_out("quit");
            assert_eq!(
                app.runtime.skill_work.awaited(),
                0,
                "left before it was done"
            );
        });
    }

    /// Staleness is a content hash, and a `-CURRENT` build keeps one version
    /// string for the whole cycle, so an offer between two copies of that build
    /// must not read "installed X, available X" — which says nothing changed.
    #[test]
    fn an_offer_between_equal_versions_says_the_contents_changed() {
        let text = offer_text("claude skill", "2.2.0-CURRENT", "2.2.0-CURRENT", false);
        assert_eq!(text.matches("2.2.0-CURRENT").count(), 1, "{text}");
        assert!(text.contains("changed"), "{text}");
        assert!(text.ends_with("Update it?"), "{text}");
    }

    #[test]
    fn an_offer_between_versions_names_both() {
        let text = offer_text("claude skill", "2.1.1", "2.2.0", false);
        assert!(text.contains("installed 2.1.1, available 2.2.0"), "{text}");
    }

    #[test]
    fn an_offer_over_local_edits_says_they_would_be_replaced() {
        for (installed, available) in [("2.2.0-CURRENT", "2.2.0-CURRENT"), ("2.1.1", "2.2.0")] {
            let text = offer_text("codex skill", installed, available, true);
            assert!(
                text.contains("local edits an update would REPLACE"),
                "{text}"
            );
            assert!(text.ends_with("Update anyway?"), "{text}");
        }
    }
}
