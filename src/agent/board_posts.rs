//! What agents post on their project's board with `post_to_board` (#817): one
//! line each, what it is doing, a result or a question, and with it the whole
//! result, if the agent gives that.
//!
//! Pure: how a post is checked and cleaned, how often a tab may post, whose
//! board a post is on, which thread it is in and in what order posts are read.
//! The boards here are what this spyc has read of them; `crate::state::boards`
//! keeps them on disk.
//!
//! A post that answers another is in that one's thread, one level deep: an
//! answer to an answer is in the thread of the first.
//!
//! A post is what an agent claims. It is only ever shown, as the agent's own
//! words, to the user and to the project's other agents that ask
//! ([`super::board_reads`]). Nothing in spyc acts on one.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::project_id::ProjectId;

/// The longest line an agent may post, in characters as it wrote them.
pub const TEXT_CHARS: usize = 300;
/// The posts kept of a board that has no file: past it the oldest go.
pub const KEPT_IN_MEMORY: usize = 2_000;
/// The bytes of text such a board keeps, as much as a file does.
const BYTES_IN_MEMORY: usize = 4 << 20;
/// The longest body a post may have, in characters as the agent wrote them.
pub const BODY_CHARS: usize = 20_000;
/// The same once it is cleaned, in bytes: an escape is longer than what it
/// stands for.
pub const BODY_BYTES: usize = 64 << 10;
/// The marks that a letter of a body keeps, as an accent is one. No script
/// needs so many, and some terminals choke on thousands in one cell.
const MARKS: usize = 30;
/// The posts one tab may make in any [`MINUTE`], and in any [`HOUR`].
pub const A_MINUTE: usize = 10;
pub const AN_HOUR: usize = 30;
pub(super) const MINUTE: Duration = Duration::from_secs(60);
const HOUR: Duration = Duration::from_hours(1);
/// The answers a thread takes before it stops, until the user lets it go on:
/// two rounds of two agents and a last word from each.
pub const ANSWERS: usize = 6;
/// The bytes that the threads one tab began may have on a board that is full
/// before they go first.
pub const A_TAB: u64 = 1 << 20;

/// What a post is about.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Progress,
    Result,
    Question,
}

impl Kind {
    pub const ALL: [Self; 3] = [Self::Progress, Self::Result, Self::Question];

    /// Its name in `post_to_board` and on the page of an agent's posts.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Progress => "progress",
            Self::Result => "result",
            Self::Question => "question",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }
}

/// Whose board it is.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Whose {
    /// The project's at this path, kept in a file.
    Home(PathBuf),
    /// A project's that has no home, or with no state directory to keep it in:
    /// in memory only.
    Project(ProjectId),
}

/// One post.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Post {
    /// `#38`: counts up on its board and is never given twice.
    pub number: u64,
    /// When it was written, in seconds since 1970.
    pub at: i64,
    pub kind: Kind,
    /// Cleaned by [`line`].
    pub text: String,
    /// The id of its writer's tab.
    pub tab: String,
    /// Its writer's name and place as it wrote, `codex` and `web:3`.
    pub agent: String,
    pub place: String,
    /// The branch its writer was on, empty where spyc hadn't looked.
    pub branch: String,
    /// The whole result, cleaned by [`body`]; empty without one.
    pub body: String,
    /// The number of the post it answers, an earlier one.
    pub answers: Option<u64>,
}

impl Post {
    /// How long its body is, in pages of 3,000 characters or 60 lines, any part
    /// of one counted: 0 without a body.
    pub fn pages(&self) -> usize {
        if self.body.is_empty() {
            return 0;
        }
        let by_length = self.body.chars().count().div_ceil(3_000);
        by_length.max(self.body.lines().count().div_ceil(60))
    }

    /// The bytes of what its agent wrote.
    const fn bytes(&self) -> usize {
        self.text.len() + self.body.len()
    }
}

/// What a line of a board's file says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Said {
    Post(Post),
    /// The tab `was` goes on under the id `tab`.
    Renamed {
        was: String,
        tab: String,
    },
    /// A post that this spyc can't show.
    Passed {
        number: u64,
        answers: Option<u64>,
    },
    /// The user lets the thread of this post go on, past its [`ANSWERS`].
    GoOn {
        number: u64,
    },
}

/// `raw` as a post keeps it: its ends trimmed, and cleaned as a notification's
/// text is, so nothing in it moves the cursor, makes a link or reorders what is
/// around it. `Err` says what `text` has to be.
pub fn line(raw: &str) -> Result<String, String> {
    let text = raw.trim();
    if text.is_empty() {
        return Err(format!(
            "`text` is missing: one line, {TEXT_CHARS} characters at most"
        ));
    }
    if text.contains([
        '\n', '\r', '\u{b}', '\u{c}', '\u{85}', '\u{2028}', '\u{2029}',
    ]) {
        return Err("`text` must be one line".to_owned());
    }
    let long = text.chars().count();
    if long > TEXT_CHARS {
        return Err(format!(
            "`text` is {long} characters long, and {TEXT_CHARS} is the most"
        ));
    }
    Ok(spyc_jar::clean::shown(text, usize::MAX))
}

/// `raw` as a post keeps it whole, or `Err` says what `body` has to be.
pub fn body(raw: &str) -> Result<String, String> {
    let long = raw.chars().count();
    if long > BODY_CHARS {
        return Err(format!(
            "`body` is {long} characters long, and {BODY_CHARS} is the most: name a commit or a \
             file for the rest"
        ));
    }
    let clean = clean_body(raw);
    if clean.len() > BODY_BYTES {
        return Err(format!(
            "`body` is {} bytes long with its control and hidden characters written out, and \
             {BODY_BYTES} is the most",
            clean.len()
        ));
    }
    Ok(clean)
}

/// `raw` cleaned as [`line`] cleans a title, but for its tabs, its spaces and
/// the ends of its lines, each of which is `\n`. Marks past [`MARKS`] on one
/// letter are written out too. No blank line is before it or after it. Cleaned
/// again it is unchanged.
pub fn clean_body(raw: &str) -> String {
    use unicode_width::UnicodeWidthChar as _;
    let raw = raw.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::with_capacity(raw.len());
    for (n, line) in raw.split('\n').enumerate() {
        if n > 0 {
            out.push('\n');
        }
        for (n, cell) in line.split('\t').enumerate() {
            if n > 0 {
                out.push('\t');
            }
            let mut marks = 0;
            for c in spyc_jar::clean::seen(cell).chars() {
                marks = if c.width() == Some(0) { marks + 1 } else { 0 };
                if marks > MARKS {
                    out.extend(c.escape_unicode());
                } else {
                    out.push(c);
                }
            }
        }
    }
    let end = out.trim_end().len();
    out.truncate(end);
    let blank = |line: &&str| line.trim().is_empty();
    let before: usize = out
        .split_inclusive('\n')
        .take_while(blank)
        .map(str::len)
        .sum();
    out.split_off(before)
}

/// Posts that belong together: the first, then its answers in the order they
/// were written.
#[derive(Debug, PartialEq, Eq)]
pub struct Thread<'a> {
    /// The number of its first post, though that one may have gone.
    pub root: u64,
    /// At least one.
    pub posts: Vec<&'a Post>,
    /// It takes no more answers until the user lets it go on.
    pub stopped: bool,
}

/// The thread each number of a board is in, by that of its first post. The file
/// and the Model both ask this, so what is taken off is what was shown.
pub struct Roots(HashMap<u64, u64>);

impl Roots {
    /// From each post's number and what it answers. Of two posts with one number
    /// the first is what an answer to it answers.
    pub fn of(posts: impl Iterator<Item = (u64, Option<u64>)>) -> Self {
        let mut answers = BTreeMap::new();
        for (number, to) in posts {
            answers.entry(number).or_insert(to);
        }
        let mut roots = Self(HashMap::with_capacity(answers.len()));
        // Each answers a lower number, whose thread is known by then.
        for (number, to) in answers {
            let root = roots.root(number, to);
            roots.0.insert(number, root);
        }
        roots
    }

    /// The thread of a post `number` that answers `to`.
    pub fn root(&self, number: u64, to: Option<u64>) -> u64 {
        match to.filter(|to| *to < number) {
            Some(to) => self.of_number(to),
            None => number,
        }
    }

    /// The thread of the first post `number`.
    pub fn of_number(&self, number: u64) -> u64 {
        self.0.get(&number).copied().unwrap_or(number)
    }
}

/// One board, as this spyc has read it.
#[derive(Debug, Default)]
struct Board {
    /// By number, so the latest is last. Where two spycs gave one number twice,
    /// each such post has a place of its own.
    posts: BTreeMap<(u64, usize), Post>,
    /// The place in `posts` of each tab's latest.
    newest: HashMap<String, (u64, usize)>,
    /// What each post answers, by its number, those that this spyc can't show
    /// too. Of two with one number it is the one read first, as in the file.
    answers: HashMap<u64, Option<u64>>,
    /// The places of the posts that were in a thread as the user let it go on:
    /// only answers that came later count towards a stop.
    went_on: HashSet<(u64, usize)>,
}

impl Board {
    fn add(&mut self, post: Post) {
        let newest = self.newest.entry(post.tab.clone()).or_default();
        let mut place = (post.number, 0);
        while self.posts.get(&place).is_some_and(|there| *there != post) {
            place.1 += 1;
        }
        *newest = place.max(*newest);
        self.answers.entry(post.number).or_insert(post.answers);
        self.posts.insert(place, post);
    }

    fn roots(&self) -> Roots {
        Roots::of(self.answers.iter().map(|(n, to)| (*n, *to)))
    }

    /// The threads that take no more answers, by their roots.
    fn stopped(&self, roots: &Roots) -> HashSet<u64> {
        let mut answers: HashMap<u64, usize> = HashMap::new();
        for (place, post) in &self.posts {
            if post.answers.is_some() && !self.went_on.contains(place) {
                let root = roots.root(place.0, post.answers);
                *answers.entry(root).or_default() += 1;
            }
        }
        answers.retain(|_, n| *n >= ANSWERS);
        answers.into_keys().collect()
    }

    /// The thread of post `number` takes [`ANSWERS`] more, whatever came so far.
    fn go_on(&mut self, number: u64) {
        let roots = self.roots();
        let root = roots.of_number(number);
        let in_thread = self
            .posts
            .iter()
            .filter(|((n, _), post)| roots.root(*n, post.answers) == root);
        self.went_on.extend(in_thread.map(|(place, _)| *place));
    }

    /// Take the thread of `root` off. Returns how many posts went.
    fn take_off(&mut self, root: u64) -> usize {
        let roots = self.roots();
        let before = self.posts.len();
        self.posts
            .retain(|(n, _), post| roots.root(*n, post.answers) != root);
        self.answers.retain(|n, to| roots.root(*n, *to) != root);
        let posts = &self.posts;
        self.went_on.retain(|place| posts.contains_key(place));
        self.newest.clear();
        for (place, post) in &self.posts {
            self.newest.insert(post.tab.clone(), *place);
        }
        before - self.posts.len()
    }

    /// Take threads off until the board is inside the bounds of one in memory:
    /// those of a tab with too much first ([`flooded`]), then those silent the
    /// longest, and never the last.
    fn trim(&mut self) {
        let bytes: usize = self.posts.values().map(Post::bytes).sum();
        if self.posts.len() <= KEPT_IN_MEMORY && bytes <= BYTES_IN_MEMORY {
            return;
        }
        let roots = self.roots();
        /// A thread's last post, how many it has, their bytes and whose it is.
        type Held = ((u64, usize), usize, usize, String);
        let mut threads: HashMap<u64, Held> = HashMap::new();
        for (place, post) in &self.posts {
            let thread = threads.entry(roots.root(place.0, post.answers));
            let thread = thread.or_insert_with(|| (*place, 0, 0, post.tab.clone()));
            (thread.0, thread.1, thread.2) = (*place, thread.1 + 1, thread.2 + post.bytes());
        }
        let mut oldest: Vec<_> = threads.into_iter().collect();
        oldest.sort_by_key(|(_, (last, ..))| *last);
        let begun = oldest
            .iter()
            .map(|(_, held)| (held.3.as_str(), held.2 as u64));
        let first = flooded(
            &begun.collect::<Vec<_>>(),
            bytes.saturating_sub(BYTES_IN_MEMORY) as u64,
        );
        oldest.pop();
        let (mut count, mut bytes) = (self.posts.len(), bytes);
        let then = (0..oldest.len()).filter(|n| !first.contains(n));
        for n in first.iter().copied().chain(then) {
            if count <= KEPT_IN_MEMORY && bytes <= BYTES_IN_MEMORY {
                break;
            }
            let (root, (_, posts, long, _)) = &oldest[n];
            self.take_off(*root);
            count -= posts;
            bytes -= long;
        }
    }

    fn renamed(&mut self, was: &str, tab: &str) {
        let Some(newest) = self.newest.remove(was) else {
            return;
        };
        for post in self.posts.values_mut().filter(|post| post.tab == was) {
            tab.clone_into(&mut post.tab);
        }
        let own = self.newest.entry(tab.to_owned()).or_default();
        *own = newest.max(*own);
    }
}

/// Which threads of a board that is `over` its bound go first: those of a tab
/// that began more than [`A_TAB`] of them, until it has no more than that. So one
/// tab can't push the others' off. `threads` are, from that silent the longest
/// on, the tab that began each and its bytes. The last never goes.
pub fn flooded(threads: &[(&str, u64)], mut over: u64) -> Vec<usize> {
    let mut began: HashMap<&str, u64> = HashMap::new();
    for (tab, bytes) in threads {
        *began.entry(tab).or_default() += bytes;
    }
    let mut first = Vec::new();
    let but_the_last = threads.iter().take(threads.len().saturating_sub(1));
    for (n, (tab, bytes)) in but_the_last.enumerate() {
        if over == 0 {
            break;
        }
        if let Some(began) = began.get_mut(tab).filter(|began| **began > A_TAB) {
            *began -= bytes;
            over = over.saturating_sub(*bytes);
            first.push(n);
        }
    }
    first
}

/// Every board this spyc has read, how often each tab has posted lately and what
/// each has read.
#[derive(Debug, Default)]
pub struct Posts {
    boards: HashMap<Whose, Board>,
    /// When each post of the last [`HOUR`] came, by its tab's id, oldest
    /// first.
    lately: HashMap<String, VecDeque<Instant>>,
    /// The id a tab goes on under now, by each it had: a post on its way to the
    /// file as its tab was restarted lands under the old one.
    renamed: HashMap<String, String>,
    /// Counts each change of a board.
    changes: u64,
    /// What each agent has read of a board.
    pub(super) readers: super::board_reads::Readers,
}

impl Posts {
    /// Count a post that the agent in `tab` makes at `now`. `Err` is how many
    /// seconds the tab has to wait before it may post again.
    pub fn may_post(&mut self, tab: &str, now: Instant) -> Result<(), u64> {
        let lately = self.lately.entry(tab.to_owned()).or_default();
        let age = |at: &Instant| now.saturating_duration_since(*at);
        while lately.front().is_some_and(|at| age(at) >= HOUR) {
            lately.pop_front();
        }
        let left = [(A_MINUTE, MINUTE), (AN_HOUR, HOUR)].map(|(most, within)| {
            let first = lately.len().checked_sub(most).and_then(|n| lately.get(n));
            first.map_or(Duration::ZERO, |at| within.saturating_sub(age(at)))
        });
        let left = left[0].max(left[1]);
        if !left.is_zero() {
            return Err(left.as_millis().div_ceil(1_000) as u64);
        }
        lately.push_back(now);
        Ok(())
    }

    /// `whose` board says this, and nothing else.
    pub fn replace(&mut self, whose: &Whose, said: Vec<Said>) {
        self.changes += 1;
        self.boards.insert(whose.clone(), Board::default());
        self.add(whose, said);
    }

    /// `whose` board says this too.
    pub fn add(&mut self, whose: &Whose, said: Vec<Said>) {
        self.changes += 1;
        let board = self.boards.entry(whose.clone()).or_default();
        for said in said {
            match said {
                Said::Post(mut post) => {
                    if let Some(tab) = self.renamed.get(&post.tab) {
                        post.tab.clone_from(tab);
                    }
                    board.add(post);
                }
                Said::Renamed { was, tab } => {
                    board.renamed(&was, self.renamed.get(&tab).unwrap_or(&tab));
                }
                Said::Passed { number, answers } => {
                    board.answers.entry(number).or_insert(answers);
                }
                Said::GoOn { number } => board.go_on(number),
            }
        }
        if matches!(whose, Whose::Project(_)) {
            board.trim();
        }
    }

    /// Take the thread of `root` off `whose` board. Returns how many posts went.
    pub fn take_off(&mut self, whose: &Whose, root: u64) -> usize {
        self.changes += 1;
        let board = self.boards.get_mut(whose);
        board.map_or(0, |board| board.take_off(root))
    }

    /// Differs from what it was before any change of a board.
    pub const fn changes(&self) -> u64 {
        self.changes
    }

    /// The threads on `whose` board, the one with the latest post first.
    pub fn threads(&self, whose: &Whose) -> Vec<Thread<'_>> {
        let Some(board) = self.boards.get(whose) else {
            return Vec::new();
        };
        let roots = board.roots();
        let stopped = board.stopped(&roots);
        let mut at: HashMap<u64, usize> = HashMap::new();
        let mut threads: Vec<Thread<'_>> = Vec::new();
        // From the latest post back, so a thread is met at its last.
        for ((number, _), post) in board.posts.iter().rev() {
            let root = roots.root(*number, post.answers);
            let place = *at.entry(root).or_insert_with(|| {
                threads.push(Thread {
                    root,
                    posts: Vec::new(),
                    stopped: stopped.contains(&root),
                });
                threads.len() - 1
            });
            threads[place].posts.push(post);
        }
        for thread in &mut threads {
            thread.posts.reverse();
        }
        threads
    }

    /// The thread of `root` on `whose` board, if a post of it is there.
    pub fn thread(&self, whose: &Whose, root: u64) -> Option<Thread<'_>> {
        let mut threads = self.threads(whose).into_iter();
        threads.find(|thread| thread.root == root)
    }

    /// The number of the last post in the thread of `root` on `whose` board.
    pub fn last_of(&self, whose: &Whose, root: u64) -> Option<u64> {
        let last = self.thread(whose, root)?.posts.last()?.number;
        Some(last)
    }

    /// Whether a post `number` is on `whose` board, as far as this spyc has read.
    pub fn has(&self, whose: &Whose, number: u64) -> bool {
        let board = self.boards.get(whose);
        board.is_some_and(|board| board.posts.contains_key(&(number, 0)))
    }

    /// Why `whose` board, one in memory, takes no answer to `number`: it stopped.
    /// Returns the thread's root.
    pub fn stopped(&self, whose: &Whose, number: u64) -> Option<u64> {
        let board = self.boards.get(whose)?;
        let roots = board.roots();
        let root = roots.of_number(number);
        board.stopped(&roots).contains(&root).then_some(root)
    }

    /// The post that `said` repeats: the last that its tab made in the thread it
    /// answers, or began a thread with, if the kind and the words are the same.
    pub fn repeats(&self, whose: &Whose, said: &Post) -> Option<u64> {
        let board = self.boards.get(whose)?;
        let roots = board.roots();
        let thread = |post: &Post| post.answers.map(|to| roots.of_number(to));
        let to = thread(said);
        let mut own = board.posts.values().rev();
        let last = own.find(|post| post.tab == said.tab && thread(post) == to)?;
        ((last.kind, &last.text, &last.body) == (said.kind, &said.text, &said.body))
            .then_some(last.number)
    }

    /// Each post on `whose` board, the latest first, with a number of its own
    /// where two have one.
    pub(super) fn places(&self, whose: &Whose) -> impl Iterator<Item = ((u64, usize), &Post)> {
        let board = self.boards.get(whose).into_iter();
        board.flat_map(|board| board.posts.iter().rev().map(|(place, post)| (*place, post)))
    }

    /// The thread each number of `whose` board is in.
    pub(super) fn roots(&self, whose: &Whose) -> Roots {
        let board = self.boards.get(whose);
        board.map_or_else(|| Roots(HashMap::new()), Board::roots)
    }

    /// The latest post of the agent in `tab`.
    pub fn newest(&self, tab: &str) -> Option<&Post> {
        let posts = self.boards.values();
        let own = posts.filter_map(|board| board.posts.get(board.newest.get(tab)?));
        own.max_by_key(|post| (post.at, post.number))
    }

    /// Every post of the agent in `tab`, the latest first.
    pub fn newest_first(&self, tab: &str) -> Vec<&Post> {
        let boards = self.boards.values();
        let boards = boards.filter(|board| board.newest.contains_key(tab));
        let posts = boards.flat_map(|board| board.posts.values());
        let mut own: Vec<&Post> = posts.filter(|post| post.tab == tab).collect();
        own.sort_by_key(|post| std::cmp::Reverse((post.at, post.number)));
        own
    }

    /// Every post on `whose` board, the latest first.
    pub fn on(&self, whose: &Whose) -> impl Iterator<Item = &Post> {
        let board = self.boards.get(whose).into_iter();
        board.flat_map(|board| board.posts.values().rev())
    }

    /// Forget how often each tab but those `open` has posted, and each board
    /// but those of a project `here` and those with a post of an `open` tab's.
    pub fn keep_only(&mut self, open: &HashSet<String>, here: &HashSet<Whose>) {
        self.lately.retain(|tab, _| open.contains(tab));
        self.renamed.retain(|_, tab| open.contains(tab));
        self.readers.keep_only(open);
        let before = self.boards.len();
        self.boards.retain(|whose, board| {
            here.contains(whose) || board.newest.keys().any(|tab| open.contains(tab))
        });
        self.changes += u64::from(self.boards.len() != before);
    }

    /// The tab `from` goes on under the id `to`, as one restarted in its place
    /// does. Returns the boards it has posted on.
    pub fn renamed(&mut self, from: &str, to: &str) -> Vec<Whose> {
        if from == to {
            return Vec::new();
        }
        if let Some(lately) = self.lately.remove(from) {
            self.lately.insert(to.to_owned(), lately);
        }
        for tab in self.renamed.values_mut().filter(|tab| *tab == from) {
            to.clone_into(tab);
        }
        self.renamed.remove(to);
        self.renamed.insert(from.to_owned(), to.to_owned());
        self.readers.renamed(from, to);
        let mut on = Vec::new();
        for (whose, board) in &mut self.boards {
            if board.newest.contains_key(from) {
                board.renamed(from, to);
                on.push(whose.clone());
            }
        }
        on
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A time to count from.
    fn start() -> Instant {
        crate::pane::TabInfo::new("claude", "/tmp").spawn_at
    }

    /// Post `number` of the agent in `tab`, its text the number.
    fn post(number: u64, tab: &str) -> Said {
        Said::Post(Post {
            number,
            text: number.to_string(),
            tab: tab.to_owned(),
            ..Post::default()
        })
    }

    fn numbers(posts: &Posts, tab: &str) -> Vec<u64> {
        posts.newest_first(tab).iter().map(|p| p.number).collect()
    }

    fn home(name: &str) -> Whose {
        Whose::Home(PathBuf::from(name))
    }

    fn set<T: Clone + Eq + std::hash::Hash>(of: &[T]) -> HashSet<T> {
        of.iter().cloned().collect()
    }

    #[test]
    fn the_latest_post_is_read_first() {
        let (mut posts, web) = (Posts::default(), home("/web"));
        // As another spyc's posts are read: not in their order.
        posts.add(&web, vec![post(1, "a"), post(4, "b"), post(3, "a")]);
        posts.add(&web, vec![post(2, "a")]);
        assert_eq!(numbers(&posts, "a"), [3, 2, 1]);
        assert_eq!(posts.newest("a").map(|p| p.number), Some(3));
        assert_eq!(numbers(&posts, "b"), [4], "each tab has its own");
        assert_eq!(posts.newest("c"), None);
        let all: Vec<u64> = posts.on(&web).map(|p| p.number).collect();
        assert_eq!(all, [4, 3, 2, 1]);
        assert_eq!(posts.on(&home("/api")).count(), 0, "another's board");
    }

    /// Two spycs may give one number twice where the disk has no locks: neither
    /// post hides the other.
    #[test]
    fn two_posts_of_one_number_are_both_there() {
        let (mut posts, web) = (Posts::default(), home("/web"));
        posts.add(&web, vec![post(1, "a"), post(1, "b"), post(2, "a")]);
        // One read a second time is the same post.
        posts.add(&web, vec![post(1, "b")]);
        let all: Vec<u64> = posts.on(&web).map(|p| p.number).collect();
        assert_eq!(all, [2, 1, 1]);
        assert_eq!(numbers(&posts, "a"), [2, 1]);
        assert_eq!(numbers(&posts, "b"), [1]);
        assert_eq!(posts.newest("b").map(|p| p.tab.as_str()), Some("b"));
    }

    /// A board with no file to trim keeps no more than its bound, and one with
    /// a file is as long as the file.
    #[test]
    fn a_board_in_memory_has_a_bound() {
        let mut posts = Posts::default();
        let (none, web) = (Whose::Project(ProjectId::new()), home("/web"));
        for whose in [&none, &web] {
            posts.add(whose, (1..=2_005).map(|n| post(n, "a")).collect());
        }
        let last = |whose| posts.on(whose).last().map(|p| p.number);
        assert_eq!((posts.on(&none).count(), last(&none)), (2_000, Some(6)));
        assert_eq!((posts.on(&web).count(), last(&web)), (2_005, Some(1)));
    }

    /// A board read again whole says what the file does, and no more.
    #[test]
    fn a_board_read_whole_replaces_what_was_there() {
        let (mut posts, web) = (Posts::default(), home("/web"));
        posts.add(&web, vec![post(1, "a"), post(2, "b")]);
        posts.replace(&web, vec![post(2, "b")]);
        assert_eq!(posts.newest("a"), None);
        assert_eq!(numbers(&posts, "b"), [2]);
    }

    /// Ten posts in any minute, not in each minute of the clock. A refusal
    /// names the whole seconds after which the next is taken, and isn't itself
    /// counted.
    #[test]
    fn the_eleventh_post_in_a_minute_waits() {
        let (mut posts, start) = (Posts::default(), start());
        let at = |ms| start + Duration::from_millis(ms);
        for n in 0..10 {
            posts.may_post("a", at(n * 1_000)).unwrap();
        }
        assert_eq!(posts.may_post("a", at(9_000)), Err(51));
        assert_eq!(posts.may_post("a", at(9_500)), Err(51), "rounded up");
        assert_eq!(posts.may_post("a", at(59_999)), Err(1));
        assert_eq!(posts.may_post("b", at(9_000)), Ok(()), "another tab");
        assert_eq!(posts.may_post("a", at(60_000)), Ok(()));
        assert_eq!(
            posts.may_post("a", at(60_000)),
            Err(1),
            "the second is next to go"
        );
    }

    #[test]
    fn posts_follow_their_tabs_id_and_so_does_its_limit() {
        let (mut posts, now, web) = (Posts::default(), start(), home("/web"));
        for _ in 0..10 {
            posts.may_post("a", now).unwrap();
        }
        posts.add(&web, vec![post(1, "a"), post(2, "b")]);
        assert_eq!(posts.renamed("a", "a2"), std::slice::from_ref(&web));
        assert_eq!(numbers(&posts, "a"), [0; 0]);
        assert_eq!(numbers(&posts, "a2"), [1]);
        assert_eq!(posts.may_post("a2", now), Err(60), "and its limit");
        // One on its way to the file as the tab got its new id.
        posts.add(&web, vec![post(3, "a")]);
        assert_eq!(numbers(&posts, "a2"), [3, 1]);
        assert_eq!(posts.renamed("b", "b"), [], "the same id");
        assert_eq!(posts.renamed("nobody", "b"), []);
        assert_eq!(numbers(&posts, "b"), [2]);
        // What the file says of another spyc's tab.
        let was = Said::Renamed {
            was: "b".to_owned(),
            tab: "b2".to_owned(),
        };
        posts.add(&web, vec![was]);
        assert_eq!(numbers(&posts, "b2"), [2]);
        assert_eq!(posts.newest("b"), None);
    }

    /// A tab restarted twice while its post was on its way has it, though its first two
    /// ids are no open tab's.
    #[test]
    fn a_post_on_its_way_follows_two_restarts() {
        let (mut posts, web) = (Posts::default(), home("/web"));
        posts.may_post("a", start()).unwrap();
        posts.renamed("a", "b");
        posts.renamed("b", "c");
        posts.keep_only(&set(&["c".to_owned()]), &set(std::slice::from_ref(&web)));
        posts.add(&web, vec![post(1, "a")]);
        assert_eq!(numbers(&posts, "c"), [1]);
        // An id that comes back is that tab's again.
        posts.renamed("c", "a");
        posts.add(&web, vec![post(2, "a"), post(3, "b")]);
        assert_eq!(numbers(&posts, "a"), [3, 2, 1]);
    }

    /// A tab whose posts were read from the file, not made since spyc started, is
    /// restarted: the file read whole again before it says so gives none of them back
    /// to its old id.
    #[test]
    fn a_board_read_again_keeps_a_restarted_tabs_posts() {
        let (mut posts, web) = (Posts::default(), home("/web"));
        posts.replace(&web, vec![post(1, "a")]);
        posts.renamed("a", "b");
        posts.replace(&web, vec![post(1, "a")]);
        assert_eq!(numbers(&posts, "b"), [1]);
        assert_eq!(numbers(&posts, "a"), [0; 0]);
    }

    /// The same where the file says of a restart before it: what goes on under the id
    /// that it names goes on under the last one.
    #[test]
    fn a_board_read_again_follows_a_restart_in_it_and_one_since() {
        let (mut posts, web) = (Posts::default(), home("/web"));
        let in_file = || {
            let (was, tab) = ("a".to_owned(), "b".to_owned());
            vec![post(1, "a"), Said::Renamed { was, tab }, post(2, "b")]
        };
        posts.replace(&web, in_file());
        for tab in ["c", "a"] {
            let was = posts.on(&web).next().unwrap().tab.clone();
            posts.renamed(&was, tab);
            posts.replace(&web, in_file());
            assert_eq!(numbers(&posts, tab), [2, 1], "{tab}");
            assert_eq!(numbers(&posts, "b"), [0; 0], "{tab}");
        }
    }

    /// A board goes from memory once no project here has it and no tab here
    /// wrote on it.
    #[test]
    fn a_board_is_kept_for_its_project_and_for_its_writers() {
        let (web, api) = (home("/web"), home("/api"));
        let mut posts = Posts::default();
        posts.add(&web, vec![post(1, "a")]);
        posts.add(&api, vec![post(1, "b")]);
        let left = |posts: &Posts| (posts.on(&web).count(), posts.on(&api).count());
        posts.keep_only(&set(&["b".to_owned()]), &set(std::slice::from_ref(&web)));
        assert_eq!(left(&posts), (1, 1), "its project's, then its writer's");
        posts.keep_only(&HashSet::new(), &set(std::slice::from_ref(&web)));
        assert_eq!(left(&posts), (1, 0));
    }

    #[test]
    fn a_line_is_one_short_line() {
        assert_eq!(line("  tests pass \n").as_deref(), Ok("tests pass"));
        for blank in ["", "  \n "] {
            assert!(line(blank).unwrap_err().contains("`text` is missing"));
        }
        for broken in ["a\nb", "a\rb", "a\u{2028}b", "a\u{85}b"] {
            let said = line(broken).unwrap_err();
            assert!(said.contains("one line"), "{broken:?}: {said}");
        }
        let most = "\u{e9}".repeat(300);
        assert_eq!(line(&most), Ok(most.clone()), "characters, not bytes");
        let said = line(&format!("{most}x")).unwrap_err();
        assert!(said.contains("301") && said.contains("300"), "{said}");
    }

    /// What a notification escapes, a post does: an escape sequence, a link's
    /// among them, a bidirectional mark and what isn't seen. A line at the
    /// bound is cleaned whole, never cut.
    #[test]
    fn a_line_is_cleaned_as_a_notification_is() {
        let link = "\u{1b}]8;;https://example.com\u{7}here\u{1b}]8;;\u{7}";
        let clean = line(&format!("{link} \u{202e}x\u{200b}\u{9b}31m")).unwrap();
        assert_eq!(
            clean,
            "\\u{1b}]8;;https://example.com\\u{7}here\\u{1b}]8;;\\u{7} \
             \\u{202e}x\\u{200b}\\u{9b}31m"
        );
        let most = "\u{202e}".repeat(300);
        assert_eq!(line(&most), Ok("\\u{202e}".repeat(300)));
    }

    /// A body keeps its lines, its tabs and its indents, and is else cleaned as a
    /// title is. Every way to end a line is one. Cleaned again it is the same.
    #[test]
    fn a_body_is_cleaned_and_keeps_its_shape() {
        let clean = body("\n \n  a\u{1b}[2J\tb\r\n\r\n+\u{202e}c\rd\u{b}e\u{2028}f  \n\n").unwrap();
        assert_eq!(clean, "  a\\u{1b}[2J\tb\n\n+\\u{202e}c\nd\\u{b}e\\u{2028}f");
        assert_eq!(clean_body(&clean), clean);
        assert_eq!(body(" \t\n\n").as_deref(), Ok(""));
        let accents = format!("e{}", "\u{301}".repeat(200));
        let clean = body(&accents).unwrap();
        assert_eq!(clean.matches('\u{301}').count(), 30, "marks pile up");
        assert_eq!(clean.matches("\\u{301}").count(), 170);
        assert_eq!(clean_body(&clean), clean);
    }

    /// The bound is on what the agent wrote, in characters, and on what is kept,
    /// in bytes.
    #[test]
    fn a_body_has_two_bounds() {
        let most = "\u{e9}".repeat(20_000);
        assert_eq!(body(&most), Ok(most.clone()));
        let said = body(&format!("{most}x")).unwrap_err();
        assert!(said.contains("20001") && said.contains("20000"), "{said}");
        let wide = "\u{202e}".repeat(8_192);
        assert_eq!(body(&wide).map(|b| b.len()), Ok(65_536));
        let said = body(&format!("{wide}x")).unwrap_err();
        assert!(said.contains("65537") && said.contains("65536"), "{said}");
    }

    #[test]
    fn a_body_is_so_many_pages() {
        let pages = |body: &str| {
            let body = body.to_owned();
            Post {
                body,
                ..Post::default()
            }
            .pages()
        };
        for (text, long) in [
            (String::new(), 0),
            ("x".to_owned(), 1),
            ("x".repeat(3_000), 1),
            ("x".repeat(3_001), 2),
            ("x\n".repeat(60), 1),
            ("x\n".repeat(61), 2),
        ] {
            assert_eq!(pages(&text), long, "{}", text.len());
        }
    }

    /// Post `number`, which answers `to`.
    fn answer(number: u64, to: u64) -> Said {
        let Said::Post(post) = post(number, "a") else {
            unreachable!("a post");
        };
        Said::Post(Post {
            answers: Some(to),
            ..post
        })
    }

    fn threads(posts: &Posts, whose: &Whose) -> Vec<(u64, Vec<u64>)> {
        let threads = posts.threads(whose).into_iter();
        let numbers = |t: Thread<'_>| (t.root, t.posts.iter().map(|p| p.number).collect());
        threads.map(numbers).collect()
    }

    /// An answer to an answer is in the thread of the first post, the thread
    /// last posted in comes first, and one whose first post has gone is still
    /// one thread. A post that says it answers a later one answers nothing.
    #[test]
    fn answers_of_answers_are_one_thread() {
        let (mut posts, web) = (Posts::default(), home("/web"));
        let said = vec![post(1, "a"), post(2, "b"), answer(3, 1), answer(4, 3)];
        posts.add(&web, said);
        assert_eq!(threads(&posts, &web), [(1, vec![1, 3, 4]), (2, vec![2])]);
        let more = vec![answer(6, 5), answer(8, 6), answer(9, 9), answer(10, 12)];
        posts.add(&web, more);
        assert_eq!(
            threads(&posts, &web)[..3],
            [(10, vec![10]), (9, vec![9]), (5, vec![6, 8])]
        );
        let before = posts.changes();
        assert_eq!(posts.take_off(&web, 5), 2);
        assert_eq!(posts.take_off(&web, 1), 3);
        assert_eq!(threads(&posts, &web).len(), 3);
        assert!(posts.changes() > before);
        assert_eq!(posts.take_off(&web, 1), 0);
        assert_eq!(numbers(&posts, "a"), [10, 9], "and off its writer's page");
        assert_eq!(posts.newest("a").map(|p| p.number), Some(10));
    }

    /// A board in memory is no larger than one on disk, and loses whole
    /// threads, that silent the longest first.
    #[test]
    fn a_board_in_memory_has_a_bound_in_bytes() {
        let (mut posts, none) = (Posts::default(), Whose::Project(ProjectId::new()));
        let large = |said: Said| {
            let Said::Post(mut post) = said else {
                unreachable!("a post");
            };
            post.body = "x".repeat(1 << 20);
            vec![Said::Post(post)]
        };
        for said in [post(1, "a"), post(2, "b"), answer(3, 1), post(4, "b")] {
            posts.add(&none, large(said));
        }
        // Each is a little over 1 MiB, so four are over the bound, and the
        // thread of 2 is the oldest.
        assert_eq!(threads(&posts, &none), [(4, vec![4]), (1, vec![1, 3])]);
        posts.add(&none, large(post(5, "b")));
        assert_eq!(threads(&posts, &none), [(5, vec![5]), (4, vec![4])]);
        let left: usize = posts.on(&none).map(Post::bytes).sum();
        assert!(left <= BYTES_IN_MEMORY, "{left}");
        assert_eq!(posts.on(&none).next().map(|p| p.number), Some(5));
    }

    #[test]
    fn a_kind_is_known_by_its_name() {
        for kind in Kind::ALL {
            assert_eq!(Kind::named(kind.name()), Some(kind));
        }
        assert_eq!(Kind::named("done"), None);
        assert_eq!(Kind::default(), Kind::Progress);
    }
}
