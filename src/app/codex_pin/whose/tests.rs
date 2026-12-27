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
    /// Whether it left its tab before spyc was moved: the new spyc never had it.
    forgotten: bool,
    /// Whether it is in another spyc's tab since a `:detach`.
    away: bool,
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
            made_secs: Some(self.now),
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
            forgotten: false,
            away: false,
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

    /// `:upgrade`, or `^d` and an attach: the new spyc knows only the tabs still
    /// open, when each program started and the conversations that were known.
    fn moves(&mut self) {
        for codex in &mut self.codexes {
            codex.forgotten |= !codex.open;
            let mut run = CodexRun::new(&codex.run.pane, self.now, CWD.into());
            (run.from, run.process) = (codex.launched, codex.run.process);
            if let Some(id) = &codex.id {
                run.is_in(id);
            }
            if codex.open {
                codex.run = run;
            }
        }
    }

    /// `:detach` takes some of the tabs to a spyc of their own, or the rest: the
    /// one looked at from now on knows of those only as saves name them. One
    /// whose codex has ended is seen to have only now.
    fn parts(&mut self) {
        for at in 0..self.codexes.len() {
            let goes = self.numbers.below(3) == 0;
            let codex = &mut self.codexes[at];
            codex.away |= codex.open && goes;
        }
        self.moves();
        for codex in self.codexes.iter_mut().filter(|codex| codex.away) {
            let gone = (!codex.open).then_some(self.now);
            let mut run = CodexRun::new(&codex.run.pane, codex.launched, CWD.into());
            (run.process, run.moved) = (Some(*ENDED), true);
            (run.left, run.gone) = (gone, gone);
            (codex.run, codex.forgotten) = (run, false);
        }
    }

    /// The saves of the other spycs name what each of their codexes is in.
    fn is_saved_elsewhere(&mut self) {
        for codex in self.codexes.iter_mut().filter(|codex| codex.away) {
            for file in codex.wrote.iter().rev().take(1) {
                codex.run.is_in(&self.files[*file].uuid);
            }
        }
    }

    /// `^a R`: in its conversation again if spyc knows it.
    fn restarts(&mut self, at: usize) {
        self.closes(at);
        if self.codexes[at].away {
            return;
        }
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
            .filter(|(_, codex)| codex.open && !codex.away && codex.id.is_none())
            .map(|(idx, codex)| UnpinnedTab {
                idx,
                cwd: CWD.into(),
                spawn: codex.run.start,
            })
            .collect();
        let seen: Vec<Seen> = (self.codexes.iter().enumerate())
            .filter(|(_, codex)| !codex.forgotten)
            .map(|(idx, codex)| Seen {
                elsewhere: codex.away,
                ..(codex.run).seen((codex.open && !codex.away).then_some(idx), &files)
            })
            .collect();
        for (tab, id) in assign_codex_sessions(&unpinned, &seen, &files, true) {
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
/// however often spyc is moved, and whenever spyc looks and whatever files it finds then, no tab is given a
/// conversation its codex never wrote in.
#[test]
fn no_tab_is_ever_given_a_conversation_it_never_wrote_in() {
    let mut given = 0;
    for seed in 1..=SEEDS {
        let mut world = World::new(seed, true, true);
        let mut looks = Numbers(seed.wrapping_mul(0xD134_2543_DE82_EF95) | 1);
        for _ in 0..25 {
            world.steps();
            if seed.is_multiple_of(3) && looks.below(8) == 0 {
                world.moves();
            }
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

/// The same where a `:detach`, once or more, leaves some of the tabs in another
/// spyc's hands, in use there: with every save up to date, and, for the tabs
/// there were then, however late the saves are.
#[test]
fn no_tab_is_given_a_conversation_of_a_tab_that_left() {
    for late in [false, true] {
        let mut given = 0;
        for seed in 1..=SEEDS {
            let mut world = World::new(seed, true, true);
            let mut looks = Numbers(seed.wrapping_mul(0xD134_2543_DE82_EF95) | 1);
            for step in 0..30 {
                if late && step > 10 {
                    if let Some(one) = world.an_open_one() {
                        world.now += 1 + world.numbers.below(4) as u64;
                        world.types(one);
                    }
                } else {
                    world.steps();
                }
                if step == 10 || (step > 10 && looks.below(8) == 0) {
                    // No tab opens in the second one is detached.
                    world.now += 1;
                    world.parts();
                    world.now += 1;
                }
                if !late || looks.below(4) == 0 {
                    world.is_saved_elsewhere();
                }
                if looks.below(2) == 0 {
                    world.is_looked_at(|| true, seed);
                }
            }
            let guessed = |codex: &&Codex| codex.run.guessed.is_some();
            given += world.codexes.iter().filter(guessed).count();
        }
        assert!(given > 100, "only {given} tabs were given one");
    }
}

/// Where nobody goes back to an older conversation, a single look at the end
/// comes to what a look after every step does, each of those finding only some
/// of the files. It may come to less where conversations are gone on in, for a
/// file keeps only its last write, and that hides those before it, or where
/// codex notes a start before it makes the file: an early look can't find one
/// begun meanwhile. It never comes to another.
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
            if !goes_on && !World::new(seed, false, goes_on).notes_its_start {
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

/// Tabs whose codexes start three seconds apart or more, some used at once and
/// the rest only after spyc was moved, once or more, each in its first
/// conversation only: once all have been used each is known in its own,
/// whichever is used first.
#[test]
fn tabs_moved_before_their_first_prompts_each_get_their_own() {
    for seed in 1..=SEEDS {
        let mut world = World::new(seed, false, true);
        world.notes_its_start = true;
        let tabs = 2 + world.numbers.below(3);
        let at_once = world.numbers.below(tabs);
        for at in 0..tabs {
            world.opens();
            world.codexes[at].hooked = false;
            if at < at_once {
                world.types(at);
            }
            world.now += 3 + world.numbers.below(3) as u64;
            world.is_looked_at(|| true, seed);
        }
        for _ in 0..=world.numbers.below(2) {
            world.moves();
            world.now += 1;
        }
        let mut turns: Vec<usize> = (0..12).map(|_| world.numbers.below(tabs)).collect();
        turns.extend(0..tabs);
        for at in turns {
            world.types(at);
            world.now += 1 + world.numbers.below(2) as u64;
            world.is_looked_at(|| true, seed);
        }
        let own = |codex: &Codex| Some(world.files[codex.wrote[0]].uuid.clone());
        let want: Vec<_> = world.codexes.iter().map(own).enumerate().collect();
        assert_eq!(world.known(), want, "seed {seed}");
    }
}

/// A tab taken back from its jar is given the conversation begun as its
/// program started, once its file is made here, unless another codex started in
/// those seconds.
#[test]
fn a_tab_taken_back_is_given_what_its_codex_began_as_it_started() {
    let back = |pane: &str, from: u64, id: Option<&str>| {
        let mut run = CodexRun::new(pane, 200, CWD.into());
        run.from = from;
        if let Some(id) = id {
            run.is_in(id);
        }
        run
    };
    let waits = || back("0", 100, None);
    let its = file("its", 90, 250);
    let new = |started: u64, made: u64| RolloutMeta {
        made_secs: Some(made),
        ..file("new", started, 240)
    };
    let of = |runs: &[CodexRun], started: u64, made: u64| {
        given(&[tab(0, 200)], runs, &[its.clone(), new(started, made)])
    };
    let want = [(0, "new".to_owned())];
    let beside = |from: u64| [waits(), back("1", from, Some("its"))];
    assert_eq!(of(&beside(90), 100, 210), want);
    assert_eq!(of(&beside(90), 102, 210), want);
    assert_eq!(of(&beside(90), 103, 210), NONE, "too long after its start");
    assert_eq!(of(&beside(90), 99, 210), NONE, "before its start");
    assert_eq!(of(&beside(90), 100, 200), NONE, "not made here");
    for other in [98, 100] {
        assert_eq!(of(&beside(other), 100, 210), NONE, "another's start");
    }
    let mut elsewhere = beside(90).to_vec();
    elsewhere.push(back("2", 100, None));
    elsewhere[2].cwd = "/elsewhere".into();
    assert_eq!(of(&elsewhere, 100, 210), want);
    let older = file("older", 50, 260);
    let files = [its.clone(), older, new(100, 210)];
    assert_eq!(given(&[tab(0, 200)], &beside(90), &files), NONE, "in doubt");
    let files = [its.clone(), file("older", 150, 260), file("new", 210, 210)];
    assert_eq!(
        given(&[tab(0, 200)], &beside(90), &files),
        NONE,
        "in either"
    );
    let untold = [its, file("new", 100, 240)];
    assert_eq!(
        given(&[tab(0, 200)], &beside(90), &untold),
        NONE,
        "made when?"
    );
}

/// A codex in another spyc's tab, not known in a conversation yet.
fn away(from: u64) -> CodexRun {
    let mut run = CodexRun::new("away", from, CWD.into());
    (run.process, run.moved) = (Some(*ENDED), true);
    run
}

/// A tab detached before its first prompt gets the conversation its codex noted
/// the start of, though the tab left behind still waits. One begun or gone on in
/// at any other time may be either's.
#[test]
fn a_detached_tab_beside_a_waiting_one_elsewhere_gets_only_its_first() {
    let mut back = CodexRun::new("0", 200, CWD.into());
    back.from = 100;
    let of = |others: &[CodexRun], file: RolloutMeta| {
        let runs: Vec<_> = std::iter::once(back.clone())
            .chain(others.iter().cloned())
            .collect();
        given(&[tab(0, 200)], &runs, &[file])
    };
    let new = |started: u64| RolloutMeta {
        made_secs: Some(210),
        ..file("new", started, 210)
    };
    let want = [(0, "new".to_owned())];
    assert_eq!(of(&[away(90)], new(100)), want);
    assert_eq!(of(&[], new(205)), want, "premise");
    assert_eq!(of(&[away(90)], new(205)), NONE, "`/new` in either");
    assert_eq!(of(&[away(90)], file("new", 1, 210)), NONE, "`/resume`");
    assert_eq!(of(&[away(99)], new(100)), NONE, "started as one");
    let mut known = away(90);
    known.is_in("new");
    assert_eq!(of(&[known.clone()], new(100)), NONE, "it is that one's");
    known.gone = Some(220);
    assert_eq!(of(&[known.clone()], file("new", 1, 220)), NONE, "its last");
    let want = [(0, "new".to_owned())];
    assert_eq!(of(&[known], file("new", 1, 221)), want, "free since");
}

/// A codex opened here, beside one that waits in another spyc, gets what it
/// begins or goes back to, but never what that one noted as it started.
#[test]
fn a_tab_opened_beside_a_waiting_one_elsewhere_gets_its_own() {
    let here = CodexRun::new("0", 200, CWD.into());
    let of = |file: RolloutMeta| {
        let runs = [here.clone(), away(100)];
        given(&[tab(0, 200)], &runs, &[file])
    };
    let want = [(0, "it".to_owned())];
    assert_eq!(of(file("it", 200, 210)), want);
    assert_eq!(of(file("it", 1, 210)), want);
    assert_eq!(of(file("it", 101, 210)), NONE);
    // Nor once that one is known only in an older one it went back to.
    let mut gone_back = away(100);
    gone_back.is_in("older");
    let files = [file("older", 1, 205), file("it", 101, 210)];
    let runs = [CodexRun::new("0", 101, CWD.into()), gone_back];
    assert_eq!(given(&[tab(0, 101)], &runs, &files), NONE);
}

/// Linux counts a program's start from the boot's start as the boot's first
/// spyc read it. With the clock set back by 3 s since, two codexes started at
/// 100 and 103 count as started at 103 and 106, while codex notes 100 and 103.
/// Then no tab taken back is given one by when its codex started, whichever is
/// used, or both.
#[test]
fn a_clock_set_back_gives_no_tab_the_next_ones() {
    let back = |pane: &str, from: u64| {
        let mut run = CodexRun::new(pane, 200, CWD.into());
        run.from = from;
        run
    };
    let begun = |uuid: &str, started: u64, made: u64| RolloutMeta {
        made_secs: Some(made),
        ..file(uuid, started, made)
    };
    let tabs = [tab(0, 200), tab(1, 200)];
    let first = begun("the first's", 100, 220);
    let second = begun("the second's", 103, 210);
    let set_back = [back("0", 103), back("1", 106)];
    for files in [vec![second.clone()], vec![second.clone(), first.clone()]] {
        assert_eq!(given_where(false, &tabs, &set_back, &files), NONE);
    }
    let right = [back("0", 100), back("1", 103)];
    let want = [(0, "the first's".into()), (1, "the second's".into())];
    let files = [first, second];
    assert_eq!(given(&tabs, &right, &files), want, "the clock as it was");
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
        made_secs: None,
    }
}

const NONE: [(usize, String); 0] = [];

fn given(tabs: &[UnpinnedTab], runs: &[CodexRun], files: &[RolloutMeta]) -> Vec<(usize, String)> {
    given_where(true, tabs, runs, files)
}

/// [`given`], a program's start as counted being by the clock codex notes its
/// own by or not.
fn given_where(
    starts_hold: bool,
    tabs: &[UnpinnedTab],
    runs: &[CodexRun],
    files: &[RolloutMeta],
) -> Vec<(usize, String)> {
    let index = |run: &CodexRun| run.pane.parse().ok();
    let seen: Vec<Seen> = (runs.iter())
        .map(|run| Seen {
            elsewhere: run.moved,
            ..run.seen(index(run), files)
        })
        .collect();
    assign_codex_sessions(tabs, &seen, files, starts_hold)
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

/// An older conversation gone on in since the tab started isn't given to it
/// where one was begun there meanwhile that may be the tab's own.
#[test]
fn an_older_conversation_beside_one_the_tab_may_have_begun_is_not_given() {
    let mut closed = CodexRun::new("closed", 100, CWD.into());
    closed.leaves(200);
    let runs = [closed, CodexRun::new("0", 110, CWD.into())];
    let files = [file("older", 1, 300), file("new", 120, 120)];
    let want = [(0, "older".to_owned())];
    assert_eq!(given(&[tab(0, 110)], &runs, &files[..1]), want);
    assert_eq!(given(&[tab(0, 110)], &runs, &files), NONE);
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
