//! A debug build's pause points, for a test that holds spyc between two steps
//! whose order matters and looks, from another spyc, at what the order
//! protects (the SPYC-TRAPs `jar-start-marked-first` and
//! `jar-look-reads-sessions-last`), the window between a take-back's
//! tries (#1793), `app.new`, just before `App::new` with the terminal
//! already taken (#1448), and a spyc giving its session up (#1943):
//! `release.answer`, its socket thread holding the loop's answer to
//! `spyc/release` before it writes it, `release.written`, once that write
//! has returned, `upgrade.answer` and `shutdown.answer`, the same thread
//! holding the answer to `spyc/upgrade` and `spyc/shutdown` (#2697),
//! `release.severed`, every jar let go and the context files
//! still there (a `^d` and an `:upgrade` pass it too, #2164), and
//! `release.let-go`, every jar let go and the context
//! files removed, before spyc quits (#2155); `move.resaved`, `:detach
//! project` with every moved jar let go and this session saved without the
//! project (#1965), and `move-tab.resaved`, `:detach tab`'s (#2037); a
//! handover's start of a session's own jar (#2037), on its worker:
//! `detach.jar-starting` (`^d`) and `move.jar-starting` (`:detach project`,
//! `:detach tab`) before the jar starts, and `move.jar-started` once it
//! runs, before this spyc hears so and lets anything go;
//! `detach.says`, a `^d` done and its line still to print (#2529);
//! `foreground.spawned`, a foreground child (`$`, the editor) started and
//! spyc's own hand-over of the terminal to it still to come (#2136);
//! `upgrade.left-loop`, the loop ended (an `:upgrade` in place among the
//! ways) and its MCP socket still bound, answering nothing, at the top of
//! `finish`; `upgrade.exec`, an `:upgrade` in place with its jars let go
//! and its MCP socket removed, just before it `exec`s the new image; and in
//! `spyc attach`, `look.<n>`, its `n`th look at the session's spyc
//! connected and not yet sent, and `upgrade.connected`, its upgrade asked
//! the same way (#1991); and `capture.jar-started`, a `!` capture's jar
//! owned and its program running, its host not yet landed on the loop
//! (#2230); `tab.jar-started`, a tab's start (not a take-back) with its
//! jar owned and its program running, its pane not yet landed on the loop;
//! `start.looks`, a start about to look whether the program its tab had has
//! ended, and marked nowhere yet (#2563);
//! `jar-marked`, a start marked and its jar not yet started, and
//! `jar-spawned`, its jar started and not yet answered (#2541);
//! `jar-told-marked`, a start that failed with its mark saying that its jar was
//! told to end and the kill not yet queued (#2050);
//! and `restore.asking`, the `-r` picker with its sessions read, before it
//! asks their jars, `restore.read`, a restore with its session read, before
//! it acts on it, `restore.started`, one whose tabs have started and not yet
//! been saved, and `restore.saved`, one that left some of its session
//! with its copy saved, before it takes what it has out of that session's
//! record (#2481) and gives its claim up (#1882), and `restore.cuts`, about to
//! write that record;
//! `archive.written`, an archive's write run and its outcome not yet landed,
//! `archive.held`, the changed copies held aside for its re-read and the
//! staging tree not yet emptied, `archive.read-back`, that archive about to be
//! read again, and `archive.extracted`, that archive read again and the
//! mount it makes not yet recorded, all on their worker (#2545, #2562);
//! `archive.restored`, the changes held aside put back in that mount and not
//! yet in the list beside it;
//! `shutdown.asked`, `spyc shutdown` with its session's spyc having said it
//! will end, before it looks whether it has (#2491), and `attach.connects`,
//! `spyc attach` about to connect to a session with no terminal attached
//! (#2617), and `attach.ended`, with its attach over, before it looks whether
//! the session ended;
//! `restart.before-kill`, a `^a R` with every check that can refuse it
//! passed and its kill not yet sent, and `app.gone`, the loop ended and the
//! `App` dropped, the process still to exit, a panic's unwinding included
//! (#2556);
//! `terminal.writes`, the terminal's writer about to write what it holds, once
//! the test has made the point's FIFO (#2209);
//! `terminal.restored`, the loop ended and the terminal put back as it was,
//! before the tabs are ended or left (#2268);
//! `reader.stops`, the loop ended and the input reader not yet told to stop
//! (#2530); `input.looks`, the input reader about to look for a key, once the
//! test has made the point's FIFO (#2574), `input.parks`, that reader asked to
//! leave the terminal be and not yet waited for, and `foreground.parks`, a
//! foreground child about to take the terminal, the reader not yet asked, once
//! it has made theirs (#2617); `continued.modes`, spyc continued after a stop
//! from outside and setting its terminal's modes again, once the test has made
//! its FIFO (#2620);
//! `autosave.writing`, the first autosave's worker about to write once the
//! test has made the point's FIFO ([`at_once_made`]), and `session.writing`,
//! any other save of a session about to write, on the thread that syncs it,
//! once the test has made its FIFO (#2549); `git.excludes`, a look at an
//! exclude file outside the worktree, once the test has made its FIFO (#2558);
//! `copy.begun`, a `c` on its worker with nothing copied yet, or a put with its
//! file made beside its place and still empty, once the test has made its FIFO;
//! `copy.made`, a file copied or put beside its place and not yet renamed there,
//! once the test has made its FIFO; `restore.halfway`, a restore from the graveyard
//! with some of its archive read, and `restore.joins`, one with the first of what
//! goes into a folder that is there in it, once the test has made its FIFO;
//! `graveyard.packed`, an entry of the graveyard with its archive whole and its `.json`
//! still to come, and `inventory.copied`, an item of the inventory with its copy there
//! and its `.json` still to come, and `graveyard.removes`, what `R` has put in the
//! graveyard about to be removed, once the test has made its FIFO;
//! `copy.folder-made`, a copy that has just made its folder and not yet said so,
//! `copy.mark-held`, one whose mark there is locked and empty, `copy.folder-going`,
//! one about to remove it, `copy.mark-closed`, one that couldn't and has let its mark go
//! to try again, and `move.arrived`, a move to another disk with all of it
//! there and nothing removed yet, once the test has made theirs; `git.look`, a look
//! at a repository's own files (its lock, index,
//! `HEAD` and config), once the test has made its FIFO; `process.cwd`, the
//! process about to follow the focused column to its folder, once the test has
//! made its FIFO; `folder.list`, a folder about to be listed, as on a disk
//! that doesn't answer (#60); `remote.master-starts`, a remote host's
//! master `ssh` about to be started; and `remote.master-started`, that one started and
//! its pid not yet noted by spyc. They are the jar's mechanism (`spyc_jar::pause`),
//! asked for by spyc's own variables: spyc stops at a
//! point named in `SPYC_PAUSE` (comma-separated), once per process, when the
//! test has made a FIFO named after it in `SPYC_PAUSE_DIR`, until the test
//! writes it a byte, or every copy of the test's end has closed.
//! No clock ends the pause. spyc passes neither variable on to anything it
//! starts but the spyc it runs in a session's jar, which it hands every knob
//! (`spyc_jar::knobs::spyc_args`). A release build holds no pause point.

/// Stop at the pause point `name` when a debug build is asked to.
#[cfg(debug_assertions)]
pub fn at(name: &'static str) {
    spyc_jar::pause::at_in(&spyc_jar::pause::SPYC, name);
}

#[cfg(not(debug_assertions))]
pub const fn at(_: &'static str) {}

/// [`at`] once the test has made the point's FIFO: what passes it before then
/// passes freely, and the first to come after stops.
#[cfg(debug_assertions)]
pub fn at_once_made(name: &'static str) {
    let made = spyc_jar::knobs::var_os(spyc_jar::pause::SPYC.dir)
        .is_some_and(|dir| std::path::Path::new(&dir).join(name).exists());
    if made {
        at(name);
    }
}

#[cfg(not(debug_assertions))]
pub const fn at_once_made(_: &'static str) {}
