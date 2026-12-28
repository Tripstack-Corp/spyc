//! The pane strip's preference; collection is owned by its visible consumer.

use std::path::Path;

use serde::de::{Deserializer, Error, Unexpected, Visitor};
use serde::{Deserialize, Serialize};

pub const HUD_STALE_AFTER_SECS: i64 = 60;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentHudMode {
    Off,
    Compact,
    #[default]
    Full,
}

impl AgentHudMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Compact => "compact",
            Self::Full => "full",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "off" => Some(Self::Off),
            "compact" => Some(Self::Compact),
            "full" => Some(Self::Full),
            _ => None,
        }
    }
}

/// A config file's `agent_hud`. Any other value, `false` as much as a typo,
/// fails with the words there are.
pub(super) fn in_file<'de, D: Deserializer<'de>>(d: D) -> Result<Option<AgentHudMode>, D::Error> {
    struct Word;
    impl Visitor<'_> for Word {
        type Value = AgentHudMode;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str(r#""off", "compact" or "full""#)
        }
        fn visit_str<E: Error>(self, word: &str) -> Result<AgentHudMode, E> {
            AgentHudMode::parse(word).ok_or_else(|| E::invalid_value(Unexpected::Str(word), &self))
        }
    }
    d.deserialize_any(Word).map(Some)
}

/// The config file is there, and what its `agent_hud` is can't be told: it
/// can't be read, isn't TOML, or names no mode there is.
#[derive(Debug)]
pub(super) struct Untold;

/// The mode the config file at `path` names, if any, though the rest of it may
/// be wrong.
pub(super) fn named_in(path: &Path) -> Result<Option<AgentHudMode>, Untold> {
    if !path.is_file() {
        return Ok(None);
    }
    let text = std::fs::read_to_string(path).map_err(|_| Untold)?;
    let file: toml::Table = text.parse().map_err(|_| Untold)?;
    let Some(named) = file.get("pane").and_then(|pane| pane.get("agent_hud")) else {
        return Ok(None);
    };
    let mode = named.as_str().and_then(AgentHudMode::parse);
    mode.map(Some).ok_or(Untold)
}

/// How far a mode a config holds is what its files say.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AgentHudKnown {
    /// It is what the last read found.
    #[default]
    Read,
    /// A read since failed, so it may be out of date: `:agent hud` said now is
    /// newer than what the next whole read brings.
    Unread,
    /// So it was said, or no read ever told: what the next whole read brings is
    /// no edit.
    Untold,
}

impl AgentHudKnown {
    fn failed(&mut self) {
        if *self == Self::Read {
            *self = Self::Unread;
        }
    }

    fn said(&mut self) {
        if *self == Self::Unread {
            *self = Self::Untold;
        }
    }
}

/// What may be newer than the modes a config holds.
#[derive(Debug, Clone, Copy, Default)]
pub struct Doubt {
    /// Of `agent_hud`, which a read of all the project's files tells.
    pub files: AgentHudKnown,
    /// Of `agent_hud_home`, which `~/.spycrc.toml` tells alone.
    pub home: AgentHudKnown,
    /// `~/.spycrc.toml`'s mode was edited while another file kept the project
    /// from a whole read, and `:agent hud` not said since.
    pub home_edited: bool,
}

impl Doubt {
    /// `:agent hud` was said.
    pub fn said(&mut self) {
        self.files.said();
        self.home.said();
        self.home_edited = false;
    }
}

impl super::PaneConfig {
    /// Where the home file didn't tell its mode, go by the one it gave
    /// `beside`, the config of a project open already.
    pub fn agent_hud_as_beside(&mut self, beside: &Self) {
        if self.agent_hud_doubt.home == AgentHudKnown::Untold
            && beside.agent_hud_doubt.home != AgentHudKnown::Untold
        {
            self.agent_hud_doubt.files = AgentHudKnown::Unread;
            self.agent_hud_doubt.home = AgentHudKnown::Unread;
            self.agent_hud_home = beside.agent_hud_home;
            self.agent_hud = self.agent_hud.or(beside.agent_hud_home);
        }
    }

    /// A read of the project's files failed. `home` is the mode the home file
    /// names, an error when it can't be loaded. Whether that is an edit of it.
    pub fn agent_hud_unread(&mut self, home: anyhow::Result<Option<AgentHudMode>>) -> bool {
        let doubt = &mut self.agent_hud_doubt;
        doubt.files.failed();
        let Ok(named) = home else {
            doubt.home.failed();
            return false;
        };
        let edited = doubt.home != AgentHudKnown::Untold && named != self.agent_hud_home;
        doubt.home = AgentHudKnown::Read;
        doubt.home_edited |= edited;
        self.agent_hud_home = named;
        edited
    }
}

/// How the strip says when a plan window resets.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentHudResets {
    /// The local clock time. Never goes stale, so it needs no redraw.
    #[default]
    Clock,
    /// The time left, which costs a redraw each time it ticks over.
    Countdown,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, load::Trust};

    #[test]
    fn resets_show_clock_time_unless_a_file_asks_for_a_countdown() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home.toml");
        let project = dir.path().join("project.toml");
        assert_eq!(
            Config::default().pane.agent_hud_resets,
            AgentHudResets::Clock
        );
        std::fs::write(&home, "[pane]\nagent_hud_resets = 'countdown'\n").unwrap();
        std::fs::write(&project, "[pane]\n").unwrap();
        let config = Config::load_layered(Some(&home), &project).unwrap();
        assert_eq!(config.pane.agent_hud_resets, AgentHudResets::Countdown);
        std::fs::write(&home, "[pane]\nagent_hud_resets = 'soon'\n").unwrap();
        let config = Config::load_layered(Some(&home), &project).unwrap();
        assert_eq!(config.pane.agent_hud_resets, AgentHudResets::Clock);
        assert!(config.warnings[0].contains("agent_hud_resets"));
    }

    #[test]
    fn agent_hud_is_full_by_default_and_only_your_own_files_decide() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home.toml");
        let project = dir.path().join("project.toml");
        assert_eq!(AgentHudMode::default(), AgentHudMode::Full);
        assert_eq!(Config::default().pane.agent_hud, None);
        std::fs::write(&home, "[pane]\nagent_hud = 'compact'\n").unwrap();
        std::fs::write(
            &project,
            "[pane]\nagent_hud = 'off'\npreview_pasted_images = false\n",
        )
        .unwrap();
        let mut config = Config::load_layered(Some(&home), &project).unwrap();
        assert_eq!(config.pane.agent_hud, Some(AgentHudMode::Compact));
        assert!(
            !config.pane.preview_pasted_images,
            "ordinary pane preferences still merge"
        );
        assert_eq!(
            Config::load_layered(None, &project).unwrap().pane.agent_hud,
            None,
            "a repo can't turn the default off"
        );
        std::fs::write(&project, "[pane]\nagent_hud = 'full'\n").unwrap();
        std::fs::write(&home, "[pane]\nagent_hud = 'off'\n").unwrap();
        assert_eq!(
            Config::load_layered(Some(&home), &project)
                .unwrap()
                .pane
                .agent_hud,
            Some(AgentHudMode::Off),
            "nor on"
        );
        std::fs::write(&home, "[pane]\nagent_hud = 'full'\n").unwrap();
        config.load_one(&home, Trust::Trusted).unwrap();
        assert_eq!(config.pane.agent_hud, Some(AgentHudMode::Full));
        for (value, named) in [("'typo'", "typo"), ("false", "false"), ("4", "4")] {
            std::fs::write(&home, format!("[pane]\nagent_hud = {value}\n")).unwrap();
            let said = Config::load_layered(Some(&home), &project).unwrap_err();
            let said = format!("{said:#}");
            // Past the line it quotes, which has the value too.
            let said = said.lines().last().unwrap_or_default();
            assert!(
                [named, "off", "compact", "full"]
                    .iter()
                    .all(|w| said.contains(w)),
                "it names the value and the ones there are: {said}"
            );
        }
    }
}
