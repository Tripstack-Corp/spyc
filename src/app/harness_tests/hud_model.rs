//! #2728: a model of the agent strip's mode in two projects, each with a file
//! of its own, beside one home file. The files are written whole, gone, not
//! TOML, with a wrong mode or with another value wrong, and `:agent hud` is said,
//! in an order a seed gives; the newest word is the one each project shows.

use super::broken_config::{hud, modes};
use super::project_config::{project_file, with_config};
use super::projects_open::with_three;
use crate::config::AgentHudMode;

type Hud = Option<AgentHudMode>;

/// What a file of the user's own holds.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Holds {
    Gone,
    Mode(Hud),
    /// Another of its values is wrong, which costs that one alone.
    WrongValue(Hud),
    /// Its mode is wrong.
    NoMode,
    NotToml,
}

const MODES: [Hud; 4] = [
    None,
    Some(AgentHudMode::Off),
    Some(AgentHudMode::Compact),
    Some(AgentHudMode::Full),
];

impl Holds {
    fn text(self) -> Option<String> {
        let mode = |m: Hud| m.map_or_else(|| "[pane]\n".to_string(), |m| hud(m.as_str()));
        match self {
            Self::Gone => None,
            Self::Mode(m) => Some(mode(m)),
            Self::WrongValue(m) => Some(format!("{}jars = 3\n", mode(m))),
            Self::NoMode => Some("[pane]\nagent_hud = 3\n".into()),
            Self::NotToml => Some("[pane\n".into()),
        }
    }
    const fn named(self) -> Hud {
        match self {
            Self::Mode(m) | Self::WrongValue(m) => m,
            _ => None,
        }
    }
}

struct Rng(u64);
impl Rng {
    const fn below(&mut self, n: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) as usize) % n
    }
    const fn holds(&mut self) -> Holds {
        let m = MODES[self.below(4)];
        match self.below(8) {
            0 => Holds::Gone,
            1 => Holds::WrongValue(m),
            2 => Holds::NotToml,
            3 => Holds::NoMode,
            _ => Holds::Mode(m),
        }
    }
}

/// One project in the model.
#[derive(Clone, Copy, Default, Debug)]
struct Model {
    shows: Hud,
    /// What its last whole read resolved to.
    whole: Hud,
    /// A read failed since, and a mode was said since that.
    failed: bool,
    said_in_doubt: bool,
    /// The home file's own mode as last read whole, and the same two of it.
    home: Hud,
    home_failed: bool,
    home_said_in_doubt: bool,
    /// The home file's mode was edited, and none said since.
    edited: bool,
}

impl Model {
    fn reads(&mut self, home: Holds, own: Holds) {
        let bad_home = matches!(home, Holds::NotToml | Holds::NoMode);
        // One that isn't TOML may name a mode, whether or not the project had a whole one
        // before it.
        let bad_own = matches!(own, Holds::NotToml | Holds::NoMode);
        self.home_failed = bad_home;
        if !bad_home {
            self.edited |= !self.home_said_in_doubt && home.named() != self.home;
            self.home = home.named();
            self.home_said_in_doubt = false;
        }
        if bad_home || bad_own {
            self.failed = true;
            return;
        }
        let now = own.named().or(home.named());
        let changed = now != self.whole && !self.said_in_doubt;
        if changed || (self.edited && own.named().is_none()) {
            self.shows = now;
        }
        *self = Self {
            shows: self.shows,
            whole: now,
            home: self.home,
            ..Self::default()
        };
    }
    const fn said(&mut self, mode: Hud) {
        self.shows = mode;
        self.said_in_doubt = self.failed;
        self.home_said_in_doubt |= self.home_failed;
        self.edited = false;
    }
}

#[test]
fn the_mode_goes_as_the_model_does() {
    for seed in 0..60 {
        with_three(|t| {
            with_config(t, |t, config| {
                let mut rng = Rng(seed * 7919 + 1);
                let (mut home, mut own) = (Holds::Gone, [Holds::Gone; 2]);
                let mut model = [Model::default(); 2];
                let homes = [t.x_home.clone(), t.y_home.clone()];
                let mut story = Vec::new();
                for _ in 0..60 {
                    let what = rng.below(5);
                    match what {
                        0 => {
                            let mode = MODES[1 + rng.below(3)];
                            t.app
                                .dispatch_command(&format!("agent hud {}", mode.unwrap().as_str()));
                            for m in &mut model {
                                m.said(mode);
                            }
                            story.push(format!("say {mode:?}"));
                        }
                        1 | 2 => {
                            let i = what - 1;
                            own[i] = rng.holds();
                            let name = ["ex", "why"][i];
                            let path = config.join("projects").join(format!("{name}.toml"));
                            match own[i].text() {
                                None => drop(std::fs::remove_file(path)),
                                // Not TOML, `home` line and all.
                                Some(text) => drop(project_file(config, name, &homes[i], &text)),
                            }
                            story.push(format!("own {i} {:?}", own[i]));
                        }
                        3 => {
                            home = rng.holds();
                            let path = t.home.join(".spycrc.toml");
                            match home.text() {
                                None => drop(std::fs::remove_file(path)),
                                Some(text) => std::fs::write(path, text).unwrap(),
                            }
                            story.push(format!("home {home:?}"));
                        }
                        _ => story.push("reload".into()),
                    }
                    if what != 0 {
                        t.app.reload_config();
                        for (m, own) in model.iter_mut().zip(own) {
                            m.reads(home, own);
                        }
                    }
                    assert_eq!(
                        modes(&t.app),
                        model.map(|m| m.shows),
                        "seed {seed}: {story:#?}\n{model:?}"
                    );
                }
            });
        });
    }
}
