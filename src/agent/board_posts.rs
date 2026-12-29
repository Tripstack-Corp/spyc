//! What agents post on their project's board with `post_to_board` (#817): one
//! line each, what it is doing, a result or a question.
//!
//! Pure: how a line is checked and cleaned, how often a tab may post, whose
//! board a post is on and in what order posts are read. The boards here are
//! what this spyc has read of them; `crate::state::boards` keeps them on disk.
//! A post is what an agent claims. It is only ever shown, as the agent's own
//! words, and nothing in spyc acts on one.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::project_id::ProjectId;

/// The longest line an agent may post, in characters as it wrote them.
pub const TEXT_CHARS: usize = 300;
/// The posts kept of a board that has no file: past it the oldest go.
pub const KEPT_IN_MEMORY: usize = 2_000;
/// The posts one tab may make in any [`MINUTE`].
pub const A_MINUTE: usize = 10;
const MINUTE: Duration = Duration::from_secs(60);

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

/// One board, as this spyc has read it.
#[derive(Debug, Default)]
struct Board {
    /// By number, so the latest is last. Where two spycs gave one number twice,
    /// each such post has a place of its own.
    posts: BTreeMap<(u64, usize), Post>,
    /// The place in `posts` of each tab's latest.
    newest: HashMap<String, (u64, usize)>,
}

impl Board {
    fn add(&mut self, post: Post) {
        let newest = self.newest.entry(post.tab.clone()).or_default();
        let mut place = (post.number, 0);
        while self.posts.get(&place).is_some_and(|there| *there != post) {
            place.1 += 1;
        }
        *newest = place.max(*newest);
        self.posts.insert(place, post);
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

/// Every board this spyc has read, and how often each tab has posted lately.
#[derive(Debug, Default)]
pub struct Posts {
    boards: HashMap<Whose, Board>,
    /// When each post of the last [`MINUTE`] came, by its tab's id, oldest
    /// first.
    lately: HashMap<String, VecDeque<Instant>>,
    /// The id a tab goes on under, by the one it had: a post on its way to the
    /// file as its tab was restarted lands under the old one.
    renamed: HashMap<String, String>,
}

impl Posts {
    /// Count a post that the agent in `tab` makes at `now`. `Err` is how many
    /// seconds the tab has to wait before it may post again.
    pub fn may_post(&mut self, tab: &str, now: Instant) -> Result<(), u64> {
        let lately = self.lately.entry(tab.to_owned()).or_default();
        let age = |at: &Instant| now.saturating_duration_since(*at);
        while lately.front().is_some_and(|at| age(at) >= MINUTE) {
            lately.pop_front();
        }
        if lately.len() >= A_MINUTE
            && let Some(oldest) = lately.front()
        {
            let left = MINUTE.saturating_sub(age(oldest));
            return Err(left.as_millis().div_ceil(1_000) as u64);
        }
        lately.push_back(now);
        Ok(())
    }

    /// `whose` board says this, and nothing else.
    pub fn replace(&mut self, whose: &Whose, said: Vec<Said>) {
        self.boards.insert(whose.clone(), Board::default());
        self.add(whose, said);
    }

    /// `whose` board says this too.
    pub fn add(&mut self, whose: &Whose, said: Vec<Said>) {
        let board = self.boards.entry(whose.clone()).or_default();
        for said in said {
            match said {
                Said::Post(mut post) => {
                    while let Some(tab) = self.renamed.get(&post.tab) {
                        post.tab.clone_from(tab);
                    }
                    board.add(post);
                }
                Said::Renamed { was, tab } => board.renamed(&was, &tab),
            }
        }
        while matches!(whose, Whose::Project(_)) && board.posts.len() > KEPT_IN_MEMORY {
            board.posts.pop_first();
        }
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
        self.boards.retain(|whose, board| {
            here.contains(whose) || board.newest.keys().any(|tab| open.contains(tab))
        });
    }

    /// The tab `from` goes on under the id `to`, as one restarted in its place
    /// does. Returns the boards it has posted on.
    pub fn renamed(&mut self, from: &str, to: &str) -> Vec<Whose> {
        if from == to {
            return Vec::new();
        }
        if let Some(lately) = self.lately.remove(from) {
            self.lately.insert(to.to_owned(), lately);
            self.renamed.insert(from.to_owned(), to.to_owned());
        }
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

    #[test]
    fn a_kind_is_known_by_its_name() {
        for kind in Kind::ALL {
            assert_eq!(Kind::named(kind.name()), Some(kind));
        }
        assert_eq!(Kind::named("done"), None);
        assert_eq!(Kind::default(), Kind::Progress);
    }
}
