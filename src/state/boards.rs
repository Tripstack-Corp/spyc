//! The boards on disk (#817): `<state>/boards/NAME.HASH.jsonl`, one file for
//! each project, which every spyc on the project shares.
//!
//! One thread reads and writes them, so the loop never waits on the disk. An
//! agent is answered only once its post is in the file, or told that nothing
//! was posted and why. So a post that was answered is there after `:upgrade`, a
//! crash of spyc and `spyc -r`. A power cut may lose the last seconds: a post
//! isn't synced.
//!
//! `HASH` is of the project's whole path, by SHA-256, which no Rust version
//! changes. The file doesn't follow a project folder that is moved, and a spyc
//! that has it open writes on under the path it had.
//!
//! # The lines
//!
//! Each is one JSON object. The first says whose board it is, and the number
//! the next post gets at least:
//!
//! ```text
//! {"board":1,"project":"/Users/me/web","next":1}
//! ```
//!
//! `project_bytes` stands beside a path that isn't UTF-8. A `board` above
//! [`FORM`] is a later spyc's, and a file with another path another
//! project's: such a file is neither read nor written.
//!
//! ```text
//! {"post":38,"at":1798495200,"kind":"result","title":"…","tab":"…","agent":"codex","place":"web:3","branch":"feat/csv"}
//! {"tab":"…","was":"…","at":1798495200}
//! {"off":38,"at":1798495200}
//! {"go_on":38,"at":1798495200}
//! ```
//!
//! A post with more to it has `body`, the whole result, Markdown or a diff, as
//! one string, and one that answers another `answers`, that one's number. The
//! second line is a tab that goes on under another id, as `^a R` gives it one.
//! The third says that the thread of #38 was taken off, its own lines gone by a
//! rewrite, and the fourth that the user lets it take more answers: the lines
//! after it are counted anew ([`ANSWERS`]). A line with `at` alone gives the time
//! of lines that have gone, for a later one that a clock set back wrote.
//!
//! This name is taken, so a later spyc can write it in a file that this
//! one reads, with no new version:
//!
//! | Line | Says |
//! |---|---|
//! | a post's `kind` `note` | the user wrote it; its `agent` is `user` |
//!
//! A reader passes over a field, a kind and a line it doesn't know, and still
//! counts such a post's number. A rewrite keeps them as they are written, and
//! keeps or drops a thread whole. What isn't JSON, a line cut off by a crash,
//! goes at the next rewrite.
//!
//! # Two spycs
//!
//! What changes a file, and what reads it, holds the `flock` on
//! `boards/changing.lock`: read what the other added, take the next number,
//! append. The watcher (`app::watch`) tells each of the other's posts.
//!
//! Where the file system has no `flock` two may write at the same moment, and
//! two posts may get one number: both are kept and shown. There nothing is taken
//! out of a file but by `:board clear` and by `x` on a thread, as a rewrite could
//! lose the other's post, and no old file is removed.
//!
//! # How long
//!
//! A thread goes [`KEPT_FOR`] after its last post, and past [`CAP`] the thread
//! silent the longest goes first, or before it those of a tab that began more
//! than [`crate::agent::board_posts::A_TAB`] of them. That is looked at as a board is opened and as
//! it is posted on. A board's file that nothing has written for as long goes as
//! a spyc starts, unless a later spyc wrote it. The lines count as written in
//! the order they are in, so a clock set back takes no post off.
//!
//! A file that other users could write isn't believed: `state::private` moves
//! it aside, which the agent that posts and the user are told, and the next
//! post starts a new one.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use crate::agent::board_posts::{ANSWERS, Post, Said, Whose};
use crate::fs::WakingSender;

mod file;
mod lines;
#[cfg(test)]
mod tests;

use file::{File, Read};

/// The form of file this spyc writes, and the latest it reads.
pub const FORM: u64 = 1;

/// The most a board's file holds before its oldest threads go.
pub const CAP: u64 = 4 << 20;

/// How far under [`CAP`] a trim goes, so that a full board isn't rewritten for
/// each post.
const ROOM: u64 = CAP / 16;

/// How long a thread is kept after its last post, in seconds.
pub const KEPT_FOR: i64 = 30 * 24 * 60 * 60;

/// How long after its call a post is still written: well inside the time the
/// agent's connection waits for the answer, so an agent that was told nothing
/// has no post that comes later.
const ANSWERED_WITHIN: Duration = Duration::from_secs(3);

/// What the thread is told.
pub enum Write {
    /// Read this board, and say all of it.
    Open(Whose),
    /// Look at these boards again, as their files may have changed.
    Look(Vec<Whose>),
    /// Look at this board again for `:board`, and say once it is done.
    LookFor(Whose),
    /// Put this on the board, under the next number and the time.
    Post(Box<Posting>),
    /// The tab `was` goes on under the id `tab`: written on a board that names it.
    Renamed {
        whose: Whose,
        was: String,
        tab: String,
    },
    /// Look at this board now, for the read of this number.
    Read(Whose, u64),
    /// Let the thread of the post `root` take more answers.
    GoOn(Whose, u64),
    /// Take the thread of the post `root` off this board.
    TakeOff(TakeOff),
    /// Take every post off this board.
    Clear(Whose),
    /// Answer once everything told before this is done.
    Flush(Sender<()>),
}

/// A thread to be taken off.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TakeOff {
    pub whose: Whose,
    pub root: u64,
    /// The number it was shown by: its first post's that this spyc can show.
    pub number: u64,
    /// The number of its last post, as it was shown: with a later one it stays.
    pub newest: u64,
}

/// A post to be written.
pub struct Posting {
    whose: Whose,
    post: Post,
    /// When the agent called.
    asked: Instant,
    /// Told the post's number, or why nothing was posted. What the board says
    /// has landed by then.
    answer: Box<dyn FnOnce(Result<u64, String>) + Send>,
}

impl Posting {
    /// `post`, from an agent that calls at this moment.
    pub fn new(
        whose: Whose,
        post: Post,
        answer: impl FnOnce(Result<u64, String>) + Send + 'static,
    ) -> Self {
        Self {
            whose,
            post,
            asked: Instant::now(),
            answer: Box::new(answer),
        }
    }
}

/// What the thread tells the loop.
#[derive(Debug, PartialEq, Eq)]
pub enum Note {
    /// The folder the files are in, for the watcher.
    Folder(PathBuf),
    /// All that a board says.
    Whole(Whose, Vec<Said>),
    /// What a board says more.
    More(Whose, Vec<Said>),
    /// A board's file can't be read, and why.
    Unread(Whose, String),
    /// A board was looked at, as [`Write::LookFor`] asked: what it says, or why it
    /// can't be read, has landed by then.
    LookedFor(Whose),
    /// A post of this spyc's was written.
    Posted(Whose, Box<Post>),
    /// The board was looked at for the read of this number, and what it says has
    /// landed; or why it can't be read.
    Looked(u64, Result<(), String>),
    /// The thread of `root` takes more answers, or why it doesn't.
    WentOn(Whose, u64, Result<(), String>),
    /// The thread was taken off its board, so many posts of it, or why it
    /// wasn't. What the board says without it has landed by then, but that
    /// of a board in memory.
    TakenOff(TakeOff, Result<usize, String>),
    /// A board was cleared of so many posts, or why it wasn't.
    Cleared(Whose, Result<usize, String>),
}

/// Seconds since 1970: the machine's, or a test's.
pub type Clock = Box<dyn Fn() -> i64 + Send>;

/// The machine's clock.
pub fn clock() -> Clock {
    Box::new(|| jiff::Timestamp::now().as_second())
}

/// Start the thread for the files in `dir`; with none each board is in memory.
/// It ends once its sender is gone and it has done what it was told.
pub fn spawn(
    dir: Option<PathBuf>,
    clock: Clock,
    notes: WakingSender<Note>,
) -> std::io::Result<Sender<Write>> {
    let (tx, rx) = channel();
    let thread = std::thread::Builder::new().name("boards".into());
    crate::threads::refusable(thread).spawn(move || run(dir.as_deref(), &rx, &clock, &notes))?;
    Ok(tx)
}

/// Why an answer to post `number` isn't posted.
pub fn not_there(number: u64) -> String {
    format!("`answers` names #{number}, which isn't on your project's board")
}

/// Why an answer to post `number` isn't posted, its thread having had enough.
pub fn stopped(number: u64) -> String {
    format!(
        "the thread of #{number} has had {ANSWERS} answers and takes no more until the user lets \
         it go on. Leave it, start no other on the same point and say in your own tab what is open"
    )
}

/// Why a thread that post `number` came in stays.
pub fn newer(number: u64) -> String {
    format!("#{number} came in it since")
}

/// Every board the thread has been told of.
struct Boards<'a> {
    dir: Option<&'a Path>,
    clock: &'a Clock,
    notes: &'a WakingSender<Note>,
    files: HashMap<Whose, File>,
    /// The last number given on each board in memory.
    counts: HashMap<Whose, u64>,
}

fn run(dir: Option<&Path>, rx: &Receiver<Write>, clock: &Clock, notes: &WakingSender<Note>) {
    let mut untold = dir;
    tell_folder(&mut untold, notes);
    if let Some(dir) = dir {
        file::sweep(dir, clock());
    }
    let mut boards = Boards {
        dir,
        clock,
        notes,
        files: HashMap::new(),
        counts: HashMap::new(),
    };
    for told in rx {
        match told {
            Write::Open(whose) => boards.open(&whose),
            Write::Look(all) => all.iter().for_each(|whose| boards.look(whose)),
            Write::LookFor(whose) => {
                boards.look(&whose);
                boards.say_unread();
                let _ = notes.send(Note::LookedFor(whose));
            }
            Write::Post(posting) => boards.post(*posting),
            Write::Renamed { whose, was, tab } => boards.renamed(&whose, &was, &tab),
            Write::Read(whose, number) => boards.read(&whose, number),
            Write::GoOn(whose, root) => boards.go_on(whose, root),
            Write::TakeOff(thread) => boards.take_off(thread),
            Write::Clear(whose) => boards.clear(whose),
            Write::Flush(done) => {
                let _ = done.send(());
            }
        }
        boards.say_unread();
        tell_folder(&mut untold, notes);
    }
}

/// Tell of the folder that is `untold`, once it is there. That it can't be made is
/// said to the first who posts.
fn tell_folder(untold: &mut Option<&Path>, notes: &WakingSender<Note>) {
    if let Some(dir) = *untold
        && crate::state::private::make_dir(dir).is_ok()
    {
        let heard = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        let _ = notes.send(Note::Folder(heard));
        *untold = None;
    }
}

impl Boards<'_> {
    /// The board's file; `None` for one in memory.
    fn file(&mut self, whose: &Whose) -> Option<&mut File> {
        let (Some(dir), Whose::Home(home)) = (self.dir, whose) else {
            return None;
        };
        let file = self.files.entry(whose.clone());
        Some(file.or_insert_with(|| File::of(dir, home)))
    }

    fn say(&self, whose: &Whose, read: Read) {
        let _ = match read {
            Read::Same => return,
            Read::More(said) => self.notes.send(Note::More(whose.clone(), said)),
            Read::Whole(said) => self.notes.send(Note::Whole(whose.clone(), said)),
        };
    }

    /// Say which files couldn't be read just now.
    fn say_unread(&mut self) {
        for (whose, file) in &mut self.files {
            if let Some(why) = file.unread.take() {
                let _ = self.notes.send(Note::Unread(whose.clone(), why));
            }
        }
    }

    fn open(&mut self, whose: &Whose) {
        let now = (self.clock)();
        let Some(file) = self.file(whose) else {
            return;
        };
        file.forget();
        let read = file.open(now).unwrap_or(Read::Same);
        self.say(whose, read);
    }

    fn look(&mut self, whose: &Whose) {
        // Why one can't be read is said by `say_unread`.
        if let Some(Ok(read)) = self.file(whose).map(File::look) {
            self.say(whose, read);
        }
    }

    fn read(&mut self, whose: &Whose, number: u64) {
        let looked = match self.file(whose).map(File::look) {
            Some(Err(why)) => Err(why),
            Some(Ok(read)) => {
                self.say(whose, read);
                Ok(())
            }
            None => Ok(()),
        };
        let _ = self.notes.send(Note::Looked(number, looked));
    }

    fn go_on(&mut self, whose: Whose, root: u64) {
        let at = (self.clock)();
        // A board in memory has no line for it.
        let went = self.file(&whose).map(|file| file.go_on(root, at));
        let (others, went) = went.unwrap_or((Read::Same, Ok(())));
        self.say(&whose, others);
        let _ = self.notes.send(Note::WentOn(whose, root, went));
    }

    fn post(&mut self, posting: Posting) {
        let Posting {
            whose,
            mut post,
            asked,
            answer,
        } = posting;
        if asked.elapsed() > ANSWERED_WITHIN {
            answer(Err("the disk is too slow now: post it again".to_owned()));
            return;
        }
        post.at = (self.clock)();
        let Some(file) = self.file(&whose) else {
            let count = self.counts.entry(whose.clone()).or_default();
            *count += 1;
            post.number = *count;
            let _ = self.notes.send(Note::Posted(whose, Box::new(post)));
            answer(Ok(*count));
            return;
        };
        let (others, written) = file.post(&mut post);
        self.say(&whose, others);
        match written {
            Ok(trimmed) => {
                let number = post.number;
                let _ = self.notes.send(Note::Posted(whose.clone(), Box::new(post)));
                self.say(&whose, trimmed);
                answer(Ok(number));
            }
            Err(why) => answer(Err(why)),
        }
    }

    fn renamed(&mut self, whose: &Whose, was: &str, tab: &str) {
        let at = (self.clock)();
        if let Some(Ok(read)) = self.file(whose).map(|file| file.renamed(was, tab, at)) {
            self.say(whose, read);
        }
    }

    fn take_off(&mut self, thread: TakeOff) {
        let at = (self.clock)();
        // A board in memory is the loop's to take it off.
        let taken = self
            .file(&thread.whose)
            .map(|file| file.take_off(thread.root, thread.newest, at));
        let (read, gone) = taken.unwrap_or((Read::Same, Ok(0)));
        self.say(&thread.whose, read);
        let _ = self.notes.send(Note::TakenOff(thread, gone));
    }

    fn clear(&mut self, whose: Whose) {
        // A board in memory is the loop's to clear.
        let cleared = self.file(&whose).map_or(Ok(0), File::clear);
        let _ = self.notes.send(Note::Cleared(whose, cleared));
    }
}
