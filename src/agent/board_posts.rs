//! What agents post on the user's agent board with `post_to_board` (#817): one
//! line each, what it is doing, a result or a question.
//!
//! Pure: how a line is checked and cleaned, how many are kept, how often a tab
//! may post, and in what order they are read. They are kept by their tab's id,
//! in memory only, and go as the tab does. A post is what an agent claims. It
//! is only ever shown, as the agent's own words, and nothing in spyc acts on
//! one.

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

/// The longest line an agent may post, in characters as it wrote them.
pub const TEXT_CHARS: usize = 300;
/// The posts kept for one tab: past it the oldest go.
pub const KEPT: usize = 200;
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

/// One post.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Post {
    pub kind: Kind,
    /// Cleaned by [`line`].
    pub text: String,
    /// The clock when it came, as it is shown.
    pub at: String,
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

/// One tab's posts.
#[derive(Debug, Default)]
struct Tab {
    /// Oldest first.
    posts: VecDeque<Post>,
    /// When each post of the last [`MINUTE`] came, oldest first.
    lately: VecDeque<Instant>,
}

/// Every tab's posts, by its id.
#[derive(Debug, Default)]
pub struct Posts {
    tabs: HashMap<String, Tab>,
}

impl Posts {
    /// Keep `post`, made by the agent in `tab` at `now`. `Err` is how many
    /// seconds the tab has to wait before it may post again.
    pub fn add(&mut self, tab: &str, post: Post, now: Instant) -> Result<(), u64> {
        let tab = self.tabs.entry(tab.to_owned()).or_default();
        let age = |at: &Instant| now.saturating_duration_since(*at);
        while tab.lately.front().is_some_and(|at| age(at) >= MINUTE) {
            tab.lately.pop_front();
        }
        if tab.lately.len() >= A_MINUTE
            && let Some(oldest) = tab.lately.front()
        {
            let left = MINUTE.saturating_sub(age(oldest));
            return Err(left.as_millis().div_ceil(1_000) as u64);
        }
        tab.lately.push_back(now);
        if tab.posts.len() >= KEPT {
            tab.posts.pop_front();
        }
        tab.posts.push_back(post);
        Ok(())
    }

    /// The latest post of the agent in `tab`.
    pub fn newest(&self, tab: &str) -> Option<&Post> {
        self.tabs.get(tab)?.posts.back()
    }

    /// Every post kept for `tab`, the latest first.
    pub fn newest_first(&self, tab: &str) -> impl Iterator<Item = &Post> {
        let posts = self.tabs.get(tab).into_iter();
        posts.flat_map(|tab| tab.posts.iter().rev())
    }

    /// Forget the posts of every tab but those `open`.
    pub fn keep_only(&mut self, open: &HashSet<String>) {
        self.tabs.retain(|tab, _| open.contains(tab));
    }

    /// The tab `from` goes on under the id `to`, as one restarted in its place
    /// does.
    pub fn renamed(&mut self, from: &str, to: &str) {
        if from != to
            && let Some(tab) = self.tabs.remove(from)
        {
            self.tabs.insert(to.to_owned(), tab);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A time to count from.
    fn start() -> Instant {
        crate::pane::TabInfo::new("claude", "/tmp").spawn_at
    }

    fn post(text: &str) -> Post {
        Post {
            kind: Kind::Progress,
            text: text.to_owned(),
            at: String::new(),
        }
    }

    fn texts(posts: &Posts, tab: &str) -> Vec<String> {
        posts.newest_first(tab).map(|p| p.text.clone()).collect()
    }

    #[test]
    fn the_latest_post_is_read_first() {
        let (mut posts, now) = (Posts::default(), start());
        for text in ["one", "two", "three"] {
            posts.add("a", post(text), now).unwrap();
        }
        posts.add("b", post("other"), now).unwrap();
        assert_eq!(texts(&posts, "a"), ["three", "two", "one"]);
        assert_eq!(posts.newest("a"), Some(&post("three")));
        assert_eq!(texts(&posts, "b"), ["other"], "each tab has its own");
        assert_eq!(posts.newest("c"), None);
    }

    /// Past the bound the oldest go, and the bound is each tab's own.
    #[test]
    fn two_hundred_posts_are_kept_for_a_tab() {
        let (mut posts, start) = (Posts::default(), start());
        for n in 0..205u64 {
            let at = start + Duration::from_secs(n * 10);
            posts.add("a", post(&n.to_string()), at).unwrap();
        }
        posts.add("b", post("b"), start).unwrap();
        let kept = texts(&posts, "a");
        assert_eq!(kept.len(), 200);
        assert_eq!(kept.first().map(String::as_str), Some("204"));
        assert_eq!(kept.last().map(String::as_str), Some("5"));
        assert_eq!(texts(&posts, "b").len(), 1);
    }

    /// Ten posts in any minute, not in each minute of the clock. A refusal
    /// names the whole seconds after which the next is taken, and isn't itself
    /// counted.
    #[test]
    fn the_eleventh_post_in_a_minute_waits() {
        let (mut posts, start) = (Posts::default(), start());
        let at = |ms| start + Duration::from_millis(ms);
        for n in 0..10 {
            posts.add("a", post("x"), at(n * 1_000)).unwrap();
        }
        assert_eq!(posts.add("a", post("x"), at(9_000)), Err(51));
        assert_eq!(posts.add("a", post("x"), at(9_500)), Err(51), "rounded up");
        assert_eq!(posts.add("a", post("x"), at(59_999)), Err(1));
        assert_eq!(texts(&posts, "a").len(), 10, "a refused one was kept");
        assert_eq!(posts.add("b", post("x"), at(9_000)), Ok(()), "another tab");
        assert_eq!(posts.add("a", post("x"), at(60_000)), Ok(()));
        assert_eq!(
            posts.add("a", post("x"), at(60_000)),
            Err(1),
            "the second is next to go"
        );
    }

    #[test]
    fn posts_go_with_their_tab_and_follow_its_id() {
        let (mut posts, now) = (Posts::default(), start());
        for _ in 0..10 {
            posts.add("a", post("a"), now).unwrap();
        }
        posts.add("b", post("b"), now).unwrap();
        posts.renamed("a", "a2");
        assert_eq!(texts(&posts, "a"), [""; 0]);
        assert_eq!(texts(&posts, "a2").len(), 10);
        assert_eq!(posts.add("a2", post("a"), now), Err(60), "and its limit");
        posts.renamed("b", "b");
        posts.renamed("nobody", "b");
        assert_eq!(texts(&posts, "b"), ["b"]);
        posts.keep_only(&HashSet::from(["b".to_owned()]));
        assert_eq!(texts(&posts, "a2"), [""; 0]);
        assert_eq!(texts(&posts, "b"), ["b"]);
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
