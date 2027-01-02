//! The moves, and the order a seed draws.

use super::world::World;

/// One move of a tab's: a key or a `:` command, a spyc that goes and the next
/// one, or something that befalls a program, a jar or spyc.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Move {
    /// `^a c`, and a program that a hangup ends.
    Open,
    /// `^a c`, and a program that outlives its terminal.
    OpenStubborn,
    /// `^a c`, and a claude in a conversation.
    OpenClaude,
    /// `^a c` whose jar can't be started.
    OpenFails,
    Type,
    Paste,
    CtrlZ,
    /// The program ends by itself: `exit` is typed to it.
    Exits,
    /// `^a R`, and `y`.
    Restart,
    /// `^a R`, and `n`.
    RestartNo,
    /// `^a R` and `y`, and the start fails once the program it replaces has ended.
    RestartFails,
    /// `^a R` and `y` where no jar can have a socket: a program that runs goes on.
    RestartRefused,
    /// `^a R` and `y`, with only so many threads to be had. Never drawn.
    RestartWithThreads(usize),
    /// `^a R` and `y`, and the start fails once its program runs, which spyc then
    /// tells to end.
    RestartStops,
    /// `^a R` and `y`, and the jar is killed as it is told to end the program.
    RestartJarDies,
    /// claude's `/resume`, typed by spyc once its time has come.
    ResumeTyped,
    /// `^a x`, and `y`.
    Close,
    /// `^a x`, and `n`.
    CloseNo,
    NextTab,
    /// `:pane-to-task`
    ToTask,
    /// `:task-to-pane`
    ToPane,
    /// `:pane-to-task`, then `:task-to-pane`.
    TaskAndBack,
    /// The same, with spyc killed and its session restored in between.
    TaskAndBackOverACrash,
    /// `:pause`
    Pause,
    /// `:resume`
    Resume,
    /// `:fg`
    Fg,
    /// `^z` in the pager `:fg` opened.
    Bg,
    NextProject,
    /// `Space x`, and `y`.
    CloseProject,
    /// The closed project, from `Space j`.
    Reopen,
    /// `^d`, and the session's own spyc takes it.
    Detach,
    /// `:upgrade`
    Upgrade,
    /// `:detach tab`, and the new session's spyc takes it.
    DetachTab,
    /// `:attach` of that session.
    Attach,
    /// The user goes to the other spyc's terminal.
    SwitchSpyc,
    /// From here on nothing started or taken back is there yet.
    Hold,
    Release,
    /// The next start of the tab in front waits before it looks for what the tab
    /// had, as on a busy machine, until `Release` or until spyc has gone. Never
    /// drawn.
    LateStart,
    /// The jar ends spyc's lease, which spyc has yet to see.
    Lapse,
    /// spyc is killed, and `spyc -r` takes its session.
    SpycKilled,
    /// Another session's file names the tabs too, unopened, as a restore of part
    /// of the session keeps those whose jars didn't answer.
    Copied,
    /// So does a third session's, as things stand by then.
    CopiedAgain,
    /// spyc is killed, and `spyc -r` takes that other session; the one it had is
    /// the other from then on, after the third where there is one.
    CopyRestored,
    JarKilled,
    /// The program is killed.
    Killed,
}

use Move::*;

/// Each move and how often it is drawn beside the others.
pub(super) const ALL: [(Move, u64); 43] = [
    (Open, 6),
    (OpenStubborn, 5),
    (OpenClaude, 4),
    (OpenFails, 1),
    (Type, 8),
    (Paste, 3),
    (CtrlZ, 7),
    (Exits, 3),
    (Restart, 6),
    (RestartNo, 1),
    (RestartFails, 2),
    (RestartRefused, 2),
    (RestartStops, 3),
    (RestartJarDies, 3),
    (ResumeTyped, 3),
    (Close, 3),
    (CloseNo, 1),
    (NextTab, 4),
    (ToTask, 4),
    (ToPane, 4),
    (TaskAndBack, 2),
    (TaskAndBackOverACrash, 4),
    (Pause, 4),
    (Resume, 3),
    (Fg, 2),
    (Bg, 6),
    (NextProject, 2),
    (CloseProject, 1),
    (Reopen, 4),
    (Detach, 4),
    (Upgrade, 5),
    (DetachTab, 3),
    (Attach, 4),
    (SwitchSpyc, 2),
    (Hold, 4),
    (Release, 6),
    (Lapse, 5),
    (SpycKilled, 5),
    (Copied, 4),
    (CopiedAgain, 12),
    (CopyRestored, 12),
    (JarKilled, 3),
    (Killed, 3),
];

/// A seed's numbers (SplitMix64).
pub(super) struct Dice(u64);

impl Dice {
    pub(super) const fn new(seed: u64) -> Self {
        Self(seed)
    }

    const fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// One of the moves that can be made in `world`.
    pub(super) fn draw(&mut self, world: &World) -> Move {
        let front = world.front();
        let holds = front.as_ref().is_some_and(|f| f.holds_input);
        let live = front.as_ref().is_some_and(|f| !f.starting && !f.closed);
        let back = front.is_some_and(|f| f.starting) && world.held;
        // Rare by chance: a tab typed into while it is taken back, and an upgrade
        // just then.
        let often = |m, n| match m {
            Upgrade if holds => n * 10,
            Type if back => n * 10,
            Hold if live => n * 3,
            Lapse if world.held => n * 6,
            _ => n,
        };
        let can: Vec<(Move, u64)> = (ALL.into_iter())
            .filter(|(m, _)| world.can(*m))
            .map(|(m, n)| (m, often(m, n)))
            .collect();
        let mut at = self.next() % can.iter().map(|(_, n)| n).sum::<u64>();
        for (m, often) in can {
            if at < often {
                return m;
            }
            at -= often;
        }
        unreachable!("a number under the sum")
    }
}
