use super::*;

/// The numbers a seed gives, the same in every run (xorshift).
struct Numbers(u64);

impl Numbers {
    fn below(&mut self, end: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 >> 33).unwrap() % end
    }
}

/// A codex as it is, and as spyc knows it.
struct Codex {
    run: CodexRun,
    /// When its program started.
    launched: u64,
    /// Whether its hooks tell spyc its conversation.
    hooked: bool,
    open: bool,
    /// The files it wrote in, the present one last.
    wrote: Vec<usize>,
    /// The conversation spyc has for its tab.
    id: Option<String>,
}

/// One directory, its tabs and who really wrote each file.
struct World {
    numbers: Numbers,
    now: u64,
    codexes: Vec<Codex>,
    files: Vec<RolloutMeta>,
    /// Whether a person goes back to older conversations, and spyc restarts a
    /// tab in its own.
    goes_back: bool,
    /// Whether a conversation is written in again after it began.
    goes_on: bool,
    /// Whether codex notes a first conversation's start at its own, and not at
    /// the first prompt.
    notes_its_start: bool,
}

const CWD: &str = "/repo";

/// A program that has ended.
static ENDED: std::sync::LazyLock<JarProcess> =
    std::sync::LazyLock::new(crate::pane::jar::test_dir::gone_jar);

/// How many worlds a random test goes through.
const SEEDS: u64 = 800;

impl World {
    fn new(seed: u64, goes_back: bool, goes_on: bool) -> Self {
        let mut world = Self {
            numbers: Numbers(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1),
            now: 10,
            codexes: Vec::new(),
            files: Vec::new(),
            goes_back,
            goes_on,
            notes_its_start: seed.is_multiple_of(2),
        };
        for _ in 0..3 {
            world.new_file(world.now);
        }
        world.now = 100;
        world
    }

    fn new_file(&mut self, started: u64) -> usize {
        self.files.push(RolloutMeta {
            uuid: format!("file {}", self.files.len()),
            cwd: CWD.into(),
            started_secs: started,
            mtime_secs: self.now,
        });
        self.files.len() - 1
    }

    /// One of the open tabs.
    fn an_open_one(&mut self) -> Option<usize> {
        let open = (0..self.codexes.len()).filter(|i| self.codexes[*i].open);
        let open: Vec<usize> = open.collect();
        (!open.is_empty()).then(|| open[self.numbers.below(open.len())])
    }

    fn opens(&mut self) {
        let pane = format!("pane {}", self.codexes.len());
        let mut run = CodexRun::new(&pane, self.now, CWD.into());
        // A program spyc can look for, and will see to have ended.
        run.process = (self.numbers.below(4) > 0).then(|| *ENDED);
        self.codexes.push(Codex {
            run,
            launched: self.now,
            hooked: self.numbers.below(4) == 0,
            open: true,
            wrote: Vec::new(),
            id: None,
        });
    }

    fn writes(&mut self, file: usize) {
        if self.goes_on {
            self.files[file].mtime_secs = self.now;
        }
    }

    fn closes(&mut self, at: usize) {
        if let Some(file) = self.codexes[at].wrote.last() {
            self.writes(*file);
        }
        let codex = &mut self.codexes[at];
        codex.open = false;
        codex.run.leaves(self.now);
    }

    /// `^a R`: in its conversation again if spyc knows it.
    fn restarts(&mut self, at: usize) {
        self.closes(at);
        let known = self.codexes[at].id.clone().filter(|_| self.goes_back);
        self.opens();
        if let Some(id) = known {
            let file = self.files.iter().position(|f| f.uuid == id).unwrap();
            let codex = self.codexes.last_mut().unwrap();
            codex.run.is_in(&id);
            (codex.id, codex.wrote) = (Some(id), vec![file]);
        }
    }

    /// A person types in the tab.
    fn types(&mut self, at: usize) {
        let codex = &self.codexes[at];
        let present = codex.wrote.last().copied();
        // One in a conversation stays there but for a tab whose hooks tell.
        let stays = present.filter(|_| !codex.hooked || self.numbers.below(2) == 0);
        let its_first = self.notes_its_start && present.is_none();
        let began = if its_first { codex.launched } else { self.now };
        let file = stays.unwrap_or_else(|| {
            let back = self.numbers.below(self.files.len());
            let used = |c: &Codex| c.open && c.wrote.last() == Some(&back);
            if self.goes_back && self.numbers.below(2) == 0 && !self.codexes.iter().any(used) {
                back
            } else {
                self.new_file(began)
            }
        });
        self.writes(file);
        let codex = &mut self.codexes[at];
        codex.wrote.push(file);
        if codex.hooked {
            let id = self.files[file].uuid.clone();
            codex.run.is_in(&id);
            codex.id = Some(id);
        }
    }

    fn steps(&mut self) {
        self.now += 1 + self.numbers.below(4) as u64;
        let what = self.numbers.below(12);
        let one = self.an_open_one();
        match (what, one) {
            (0..=2, _) | (_, None) => self.opens(),
            (3, Some(one)) => self.closes(one),
            (4, Some(one)) => self.restarts(one),
            (_, Some(one)) => self.types(one),
        }
    }

    /// spyc's look at the files `shown` says it finds. What it gives each tab
    /// must be a file that tab's codex wrote in.
    fn is_looked_at(&mut self, mut shown: impl FnMut() -> bool, seed: u64) {
        let files: Vec<RolloutMeta> = self.files.iter().filter(|_| shown()).cloned().collect();
        let unpinned: Vec<UnpinnedTab> = (self.codexes.iter().enumerate())
            .filter(|(_, codex)| codex.open && codex.id.is_none())
            .map(|(idx, codex)| UnpinnedTab {
                idx,
                cwd: CWD.into(),
                spawn: codex.run.start,
            })
            .collect();
        let seen: Vec<Seen> = (self.codexes.iter().enumerate())
            .map(|(idx, codex)| codex.run.seen(codex.open.then_some(idx), &files))
            .collect();
        for (tab, id) in assign_codex_sessions(&unpinned, &seen, &files) {
            let codex = &mut self.codexes[tab];
            let its = codex
                .wrote
                .iter()
                .find(|file| self.files[**file].uuid == id);
            assert!(
                its.is_some(),
                "seed {seed}, at {}: tab {tab} was given {id}, which it never wrote in: {:#?}",
                self.now,
                self.files
            );
            let written = its.map_or(0, |file| self.files[*file].mtime_secs);
            codex.run.guess(&id, written);
            codex.id = Some(id);
        }
    }

    /// What spyc has for each tab still open.
    fn known(&self) -> Vec<(usize, Option<String>)> {
        let open = self.codexes.iter().enumerate().filter(|(_, c)| c.open);
        open.map(|(at, codex)| (at, codex.id.clone())).collect()
    }
}

/// However tabs open, close, restart, begin conversations and go back to them,
/// and whenever spyc looks and whatever files it finds then, no tab is given a
/// conversation its codex never wrote in.
#[test]
fn no_tab_is_ever_given_a_conversation_it_never_wrote_in() {
    let mut given = 0;
    for seed in 1..=SEEDS {
        let mut world = World::new(seed, true, true);
        let mut looks = Numbers(seed.wrapping_mul(0xD134_2543_DE82_EF95) | 1);
        for _ in 0..25 {
            world.steps();
            if looks.below(3) == 0 {
                world.is_looked_at(|| looks.below(4) > 0, seed);
            }
        }
        world.is_looked_at(|| true, seed);
        let guessed = |codex: &&Codex| codex.run.guessed.is_some();
        given += world.codexes.iter().filter(guessed).count();
    }
    assert!(given > 200, "only {given} tabs were given one");
}

/// Where nobody goes back to an older conversation, a single look at the end
/// comes to what a look after every step does, each of those finding only some
/// of the files. Where conversations are gone on in it may come to less: a
/// file keeps only its last write, and that hides those before it. It never
/// comes to another.
#[test]
fn when_spyc_looks_never_changes_whose_a_conversation_is() {
    let mut given = 0;
    for seed in 1..=SEEDS {
        for goes_on in [true, false] {
            let [often, once] = [true, false].map(|often| {
                let mut world = World::new(seed, false, goes_on);
                let mut looks = Numbers(seed.wrapping_mul(0xD134_2543_DE82_EF95) | 1);
                for _ in 0..25 {
                    world.steps();
                    if often {
                        world.is_looked_at(|| looks.below(3) > 0, seed);
                    }
                }
                world.is_looked_at(|| true, seed);
                world.known()
            });
            if !goes_on {
                assert_eq!(often, once, "seed {seed}");
            }
            for ((_, often), (tab, once)) in often.iter().zip(&once) {
                assert!(
                    once.is_none() || once == often,
                    "seed {seed}: tab {tab} is in {once:?}, or {often:?}"
                );
            }
            given += once.iter().filter(|(_, id)| id.is_some()).count();
        }
    }
    assert!(given > 200, "only {given} tabs were given one");
}

/// Where one codex tab is open at a time, no codex runs elsewhere and none has
/// two conversations, each is known in its own from its first prompt on: begun
/// there, or gone back to with `/resume`, a closed tab's among them, and the
/// same if spyc took the tab back from its jar before that prompt.
#[test]
fn a_tab_that_is_the_only_one_always_gets_its_conversation() {
    for seed in 1..=SEEDS {
        let mut world = World::new(seed, true, true);
        for _ in 0..6 {
            world.opens();
            let at = world.codexes.len() - 1;
            let codex = &mut world.codexes[at];
            (codex.hooked, codex.run.process) = (false, Some(*ENDED));
            world.now += 1 + world.numbers.below(3) as u64;
            if world.numbers.below(3) == 0 {
                // The new spyc knows of no other.
                world.codexes[..at].iter_mut().for_each(|codex| {
                    codex.run.had.clear();
                });
                let run = &mut world.codexes[at].run;
                (run.start, run.from) = (world.now, run.start);
                world.now += 1;
            }
            world.is_looked_at(|| true, seed);
            for _ in 0..world.numbers.below(4) {
                world.types(at);
                world.is_looked_at(|| true, seed);
                let codex = &world.codexes[at];
                let own = codex.wrote.last().map(|file| &world.files[*file].uuid);
                assert_eq!(codex.id.as_ref(), own, "seed {seed}, at {}", world.now);
                world.now += 1;
            }
            world.closes(at);
            world.now += 1 + world.numbers.below(2) as u64;
        }
    }
}

fn tab(idx: usize, spawn: u64) -> UnpinnedTab {
    UnpinnedTab {
        idx,
        cwd: CWD.into(),
        spawn,
    }
}

fn file(uuid: &str, started_secs: u64, mtime_secs: u64) -> RolloutMeta {
    RolloutMeta {
        uuid: uuid.into(),
        cwd: CWD.into(),
        started_secs,
        mtime_secs,
    }
}

const NONE: [(usize, String); 0] = [];

fn given(tabs: &[UnpinnedTab], runs: &[CodexRun], files: &[RolloutMeta]) -> Vec<(usize, String)> {
    let index = |run: &CodexRun| run.pane.parse().ok();
    let seen: Vec<Seen> = runs.iter().map(|run| run.seen(index(run), files)).collect();
    assign_codex_sessions(tabs, &seen, files)
}

/// Somebody, in a terminal beside spyc or another spyc, goes on in an older
/// conversation: a new one may be theirs or the tab's, and the older one the
/// tab's by `/resume`.
#[test]
fn an_older_conversation_gone_on_with_leaves_the_tab_in_doubt() {
    let run = [CodexRun::new("0", 100, CWD.into())];
    let files = [file("older", 1, 150), file("new", 120, 160)];
    assert_eq!(given(&[tab(0, 100)], &run, &files), NONE);
}

/// A tab goes on in a closed tab's conversation once that one's program was
/// seen to end. Until then, and for one spyc can't look for, it may be that
/// program's last write.
#[test]
fn a_closed_tabs_conversation_is_free_once_its_program_has_ended() {
    let mut closed = CodexRun::new("closed", 100, CWD.into());
    closed.is_in("its");
    let files = [file("its", 100, 220)];
    let of = |closed: &CodexRun| {
        let runs = [closed.clone(), CodexRun::new("0", 200, CWD.into())];
        given(&[tab(0, 200)], &runs, &files)
    };
    let mut unseen = closed.clone();
    unseen.leaves(210);
    assert_eq!(of(&unseen), NONE, "spyc can't look for it");
    closed.process = Some(*ENDED);
    let mut later = closed.clone();
    later.leaves(220);
    assert_eq!(of(&later), NONE, "it may have written that");
    closed.leaves(210);
    assert_eq!(of(&closed), [(0, "its".to_owned())]);

    let mut gone_on = CodexRun::new("0", 200, CWD.into());
    gone_on.guess("its", 220);
    assert_eq!(gone_on.wrongly_in(&[closed]), None);
    assert_eq!(gone_on.wrongly_in(&[later]).as_deref(), Some("its"));
    assert_eq!(gone_on.wrongly_in(&[unseen]).as_deref(), Some("its"));
}

/// A closed tab's program that a jar still runs may be in use by another spyc:
/// what begins after may be its.
#[test]
fn a_program_that_outlives_its_tab_still_counts() {
    let mut closed = CodexRun::new("closed", 100, CWD.into());
    let open = CodexRun::new("0", 200, CWD.into());
    let files = [file("new", 300, 300)];
    closed.process = crate::pane::jar::process_of(std::process::id());
    assert!(closed.process.is_some(), "premise: this process is known");
    closed.leaves(150);
    let runs = [closed.clone(), open.clone()];
    assert_eq!(given(&[tab(0, 200)], &runs, &files), NONE);
    closed.process = Some(*ENDED);
    closed.leaves(160);
    let runs = [closed, open];
    let want = [(0, "new".to_owned())];
    assert_eq!(given(&[tab(0, 200)], &runs, &files), want);
}

/// A program taken back from its jar may have begun a conversation before its
/// tab here opened: it counts as one that may have. The tab isn't given it, for
/// which codexes ran beside it then isn't known, until it is written again.
#[test]
fn a_program_taken_back_counts_from_its_own_start() {
    let mut back = CodexRun::new("0", 200, CWD.into());
    back.from = 100;
    let files = [file("new", 150, 160)];
    assert_eq!(given(&[tab(0, 200)], &[back.clone()], &files), NONE);
    let again = [file("new", 150, 210)];
    let want = [(0, "new".to_owned())];
    assert_eq!(given(&[tab(0, 200)], &[back.clone()], &again), want);
    let runs = [back, CodexRun::new("1", 120, CWD.into())];
    let tabs = [tab(0, 200), tab(1, 120)];
    for files in [files, again] {
        assert_eq!(given(&tabs, &runs, &files), NONE);
    }
}

/// A conversation begun in the second `^a R` replaced the tab's codex is the
/// new one's.
#[test]
fn a_restart_and_a_conversation_in_one_second() {
    let mut before = CodexRun::new("before", 100, CWD.into());
    before.leaves(200);
    let runs = [before, CodexRun::new("0", 200, CWD.into())];
    let want = [(0, "new".to_owned())];
    let files = [file("new", 200, 210)];
    assert_eq!(given(&[tab(0, 200)], &runs, &files), want);
}
