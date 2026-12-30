//! The lines of a board's file: read, written, and which of them a trim keeps.
//! Pure. The form is in the module's own doc ([`super`]).

use std::collections::{HashMap, HashSet};
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;

use serde::Serialize;
use serde_json::{Map, Value};

use super::{FORM, KEPT_FOR};
use crate::agent::board_posts::{
    ANSWERS, BODY_BYTES, Kind, Post, Roots, Said, TEXT_CHARS, clean_body, flooded,
};

/// The highest number a post has. One above it is no post's: with the number
/// after the last there is, the next post would get the same again.
pub(super) const HIGHEST: u64 = 1 << 50;

/// The most of a title that is read: a cleaned one has ten characters for each
/// the agent wrote, at the most, as `\u{10ffff}` has.
const TITLE_READ: usize = 10 * TEXT_CHARS;

/// How far ahead of the clock a post's time is still believed, in seconds.
const AHEAD: i64 = 24 * 60 * 60;

/// The first line. `project` is the path's text, with U+FFFD for a byte that
/// isn't UTF-8, and `project_bytes` then the path itself.
#[derive(Debug, Serialize, serde::Deserialize)]
struct Head {
    board: u64,
    project: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    project_bytes: Option<Vec<u8>>,
    #[serde(default)]
    next: u64,
}

impl Head {
    fn of(project: &Path, next: u64) -> Self {
        let bytes = project.as_os_str().as_bytes();
        Self {
            board: FORM,
            project: project.to_string_lossy().into_owned(),
            project_bytes: project.to_str().is_none().then(|| bytes.to_vec()),
            next,
        }
    }

    fn is_of(&self, project: &Path) -> bool {
        let own = Self::of(project, 0);
        (&self.project, &self.project_bytes) == (&own.project, &own.project_bytes)
    }
}

/// The first line of `project`'s board, whose next post is `next`. What
/// `was`, the line there, says that this spyc doesn't know stays.
pub(super) fn head(project: &Path, next: u64, was: Option<&str>) -> String {
    let own = Head::of(project, next);
    let mut line = was.and_then(object).unwrap_or_default();
    if let Ok(Value::Object(own)) = serde_json::to_value(&own) {
        line.extend(own);
    }
    Value::Object(line).to_string()
}

/// The number that the first line `line` of `project`'s board gives the next
/// post. `Err` says why the file isn't used.
pub(super) fn next_in(line: &str, project: &Path) -> Result<u64, String> {
    match version(line) {
        None => return Err("isn't a board that spyc can read".to_owned()),
        Some(version) if version > FORM => {
            return Err("was written by a later spyc, and this one can't write in it".to_owned());
        }
        Some(_) => {}
    }
    match serde_json::from_str::<Head>(line) {
        Ok(head) if head.is_of(project) => Ok(head.next.min(HIGHEST)),
        _ => Err("is another project's".to_owned()),
    }
}

/// The version that a first line says.
fn version(head: &str) -> Option<u64> {
    object(head)?.get("board")?.as_u64()
}

/// Whether `head` is the first line of a later spyc's board.
pub(super) fn is_later(head: &str) -> bool {
    version(head).is_some_and(|version| version > FORM)
}

/// `line` as a JSON object.
fn object(line: &str) -> Option<Map<String, Value>> {
    match serde_json::from_str(line) {
        Ok(Value::Object(line)) => Some(line),
        _ => None,
    }
}

#[derive(Serialize)]
struct Line<'a> {
    post: u64,
    at: i64,
    kind: &'a str,
    title: &'a str,
    tab: &'a str,
    agent: &'a str,
    place: &'a str,
    #[serde(skip_serializing_if = "str::is_empty")]
    branch: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    answers: Option<u64>,
    #[serde(skip_serializing_if = "str::is_empty")]
    body: &'a str,
}

/// `post`'s line.
pub(super) fn of_post(post: &Post) -> String {
    let line = Line {
        post: post.number,
        at: post.at,
        kind: post.kind.name(),
        title: &post.text,
        tab: &post.tab,
        agent: &post.agent,
        place: &post.place,
        branch: &post.branch,
        answers: post.answers,
        body: &post.body,
    };
    serde_json::to_string(&line).expect("a post is strings and numbers")
}

/// The line that the tab `was` goes on as `tab`.
pub(super) fn of_renamed(was: &str, tab: &str, at: i64) -> String {
    serde_json::json!({"tab": tab, "was": was, "at": at}).to_string()
}

/// The line that this was the time, once those that said it have gone.
fn of_time(at: i64) -> String {
    serde_json::json!({"at": at}).to_string()
}

/// The line that the thread of `root` was taken off.
fn of_off(root: u64, at: i64) -> String {
    serde_json::json!({"off": root, "at": at}).to_string()
}

/// The line that the thread of `root` may take more answers.
pub(super) fn of_go_on(root: u64, at: i64) -> String {
    serde_json::json!({"go_on": root, "at": at}).to_string()
}

/// How the thread of a post stands.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Stands {
    /// No post has the number, of a kind this spyc knows or not.
    Gone,
    /// It takes an answer.
    Open,
    /// It has had [`ANSWERS`] since it began, or since the user let it go on.
    Stopped,
}

/// How the thread of post `to` stands on `text`, whole lines after the first.
/// The posts that this spyc can show are counted, as in the Model.
pub(super) fn stands(text: &str, to: u64) -> Stands {
    let lines = objects(text);
    let of_post = |(_, line): &(&str, Map<String, Value>)| number(line, "post") == Some(to);
    if !lines.iter().any(of_post) {
        return Stands::Gone;
    }
    if has_stopped(&lines, to) {
        Stands::Stopped
    } else {
        Stands::Open
    }
}

/// Whether the user can let the thread of post `root` on `text` go on, though its
/// own line may have gone.
pub(super) fn can_go_on(text: &str, root: u64) -> bool {
    has_stopped(&objects(text), root)
}

fn has_stopped(lines: &[(&str, Map<String, Value>)], to: u64) -> bool {
    let threads = Threads::of(lines);
    let root = threads.0.of_number(to);
    let mut answers = 0;
    for (_, line) in lines.iter().filter(|(_, l)| threads.root(l) == Some(root)) {
        match said(line) {
            Some(Said::GoOn { .. }) => answers = 0,
            Some(Said::Post(post)) if post.answers.is_some() => answers += 1,
            _ => {}
        }
    }
    answers >= ANSWERS
}

/// Whether a line of `text` is by the tab `tab`, or says that one goes on as it.
pub(super) fn names(text: &str, tab: &str) -> bool {
    /// A line, for its tab alone.
    #[derive(serde::Deserialize)]
    struct Of<'a> {
        #[serde(borrow)]
        tab: Option<std::borrow::Cow<'a, str>>,
    }
    let mut lines = text.lines();
    lines.any(|line| {
        serde_json::from_str::<Of<'_>>(line).is_ok_and(|line| line.tab.as_deref() == Some(tab))
    })
}

/// What taking a thread off leaves.
pub(super) enum Without {
    /// The lines there are then, and how many posts went.
    Text(String, usize),
    /// This post came in it since, and nothing goes.
    Newer(u64),
    /// No post of it is there.
    Gone,
}

/// `text`, whole lines after the first, without any about the thread of `root`,
/// whose last post to be shown was `newest`, and with one at its end that says
/// when it was taken off.
pub(super) fn without(text: &str, root: u64, newest: u64, at: i64) -> Without {
    let lines = objects(text);
    let threads = Threads::of(&lines);
    let goes = |line: &Map<String, Value>| threads.root(line) == Some(root);
    let mut gone = 0;
    for (_, line) in lines.iter().filter(|(_, line)| goes(line)) {
        // Of a post it can't show spyc can't tell the user.
        match said(line) {
            Some(Said::Post(post)) if post.number > newest => {
                return Without::Newer(post.number);
            }
            Some(Said::Post(_)) => gone += 1,
            _ => {}
        }
    }
    if gone == 0 {
        return Without::Gone;
    }
    let mut kept = left(&lines, |_, line| !goes(line), at);
    kept.push_str(&of_off(root, at));
    kept.push('\n');
    Without::Text(kept, gone)
}

/// The lines that `stay`, by their place and what they say, as written. A line whose
/// clock was set back is as young as those before it: where they go, one that says
/// their time stands in their place, and no other does. A time ahead of `now` is said
/// apart: it may be `now` that is set back.
fn left(
    lines: &[(&str, Map<String, Value>)],
    stay: impl Fn(usize, &Map<String, Value>) -> bool,
    now: i64,
) -> String {
    let mut kept = String::new();
    // Of the times believed, and of those ahead.
    let (mut clock, mut said) = ([i64::MIN; 2], [i64::MIN; 2]);
    for (place, (text, line)) in lines.iter().enumerate() {
        let at = line.get("at").and_then(Value::as_i64);
        let ahead = usize::from(believed(at, now).is_none());
        let at = at.unwrap_or(i64::MIN);
        clock[ahead] = clock[ahead].max(at);
        if is_time(line) || !stay(place, line) {
            continue;
        }
        for (clock, said) in clock.iter().zip(&mut said) {
            if *said < *clock && (i64::MIN + 1..*clock).contains(&at) {
                kept.push_str(&of_time(*clock));
                kept.push('\n');
                *said = *clock;
            }
        }
        said[ahead] = said[ahead].max(at);
        kept.push_str(text);
        kept.push('\n');
    }
    kept
}

/// Whether `line` is one of [`of_time`]'s.
fn is_time(line: &Map<String, Value>) -> bool {
    line.len() == 1 && line.contains_key("at")
}

/// `at`, but for one too far ahead of the clock.
fn believed(at: Option<i64>, now: i64) -> Option<i64> {
    at.filter(|at| *at <= now.saturating_add(AHEAD))
}

/// The lines of `text` that are JSON objects, as written and as read.
fn objects(text: &str) -> Vec<(&str, Map<String, Value>)> {
    let lines = text.lines();
    lines
        .filter_map(|line| Some((line, object(line)?)))
        .collect()
}

/// Which thread each line is in.
struct Threads(Roots);

impl Threads {
    fn of(lines: &[(&str, Map<String, Value>)]) -> Self {
        let posts = lines
            .iter()
            .filter_map(|(_, line)| Some((number(line, "post")?, number(line, "answers"))));
        Self(Roots::of(posts))
    }

    /// The number of the first post of the thread that `line` is in, or is about.
    fn root(&self, line: &Map<String, Value>) -> Option<u64> {
        if let Some(post) = number(line, "post") {
            return Some(self.0.root(post, number(line, "answers")));
        }
        let about = number(line, "go_on").or_else(|| number(line, "off"));
        about.map(|post| self.0.of_number(post))
    }
}

/// What some lines say, and the highest number on them.
#[derive(Debug, Default)]
pub(super) struct Lines {
    pub said: Vec<Said>,
    pub highest: u64,
}

/// Read `text`, whole lines after the first.
pub(super) fn read(text: &str) -> Lines {
    let mut lines = Lines::default();
    for line in text.lines().filter_map(object) {
        if let Some(number) = number(&line, "post") {
            lines.highest = lines.highest.max(number);
        }
        let passed = || {
            Some(Said::Passed {
                number: number(&line, "post")?,
                answers: number(&line, "answers"),
            })
        };
        lines.said.extend(said(&line).or_else(passed));
    }
    lines
}

fn number(line: &Map<String, Value>, name: &str) -> Option<u64> {
    line.get(name)?.as_u64().filter(|n| *n <= HIGHEST)
}

/// What `line` says, as far as this spyc knows. The file may have been written
/// by others, so each text is cleaned as it was when it came.
fn said(line: &Map<String, Value>) -> Option<Said> {
    let text = |name: &str| line.get(name).and_then(Value::as_str);
    let shown = |name: &str| spyc_jar::clean::shown_name(text(name).unwrap_or_default());
    let id = |name: &str| text(name).unwrap_or_default().to_owned();
    if let Some(number) = number(line, "go_on") {
        return Some(Said::GoOn { number });
    }
    if let Some((was, tab)) = renamed(line) {
        let (was, tab) = (was.to_owned(), tab.to_owned());
        return Some(Said::Renamed { was, tab });
    }
    let title: String = text("title")?.chars().take(TITLE_READ).collect();
    let post = number(line, "post")?;
    Some(Said::Post(Post {
        number: post,
        at: line.get("at")?.as_i64()?,
        kind: Kind::named(text("kind")?)?,
        text: spyc_jar::clean::shown(&title, usize::MAX),
        tab: id("tab"),
        agent: shown("agent"),
        place: shown("place"),
        branch: shown("branch"),
        body: body(text("body").unwrap_or_default()),
        answers: number(line, "answers").filter(|to| *to < post),
    }))
}

/// The tab that `line` says goes on, and as which.
fn renamed(line: &Map<String, Value>) -> Option<(&str, &str)> {
    let text = |name: &str| line.get(name)?.as_str();
    (text("was").zip(text("tab"))).filter(|_| !line.contains_key("post"))
}

/// A body as a file has it, no longer than one that an agent may post.
fn body(text: &str) -> String {
    let cut = |text: &str| text[..text.floor_char_boundary(BODY_BYTES)].to_owned();
    cut(&clean_body(&cut(text)))
}

/// Lines that go or stay together: a thread, or one line that is in none.
struct Together {
    bytes: u64,
    /// When the last of them was written; `None` where none says.
    last: Option<i64>,
    /// Which line the last of them is: those that end first go first.
    order: usize,
    stays: bool,
    /// It says that a tab goes on, or a time: it stays with the posts it is about.
    follows: bool,
}

/// The tab that began each thread, under the id it goes by at the end: by the
/// first of the thread's posts there is. `of_line` is which thread each of
/// `lines` is in.
fn begun(lines: &[(&str, Map<String, Value>)], of_line: &[usize]) -> HashMap<usize, String> {
    let text = |line: &Map<String, Value>, name: &str| {
        let text = line.get(name).and_then(Value::as_str);
        text.unwrap_or_default().to_owned()
    };
    // From the last line back, so a tab is known by its last name.
    let mut names: HashMap<String, String> = HashMap::new();
    let mut begun = HashMap::new();
    for ((_, line), &place) in lines.iter().zip(of_line).rev() {
        let tab = text(line, "tab");
        let now = names.get(&tab).unwrap_or(&tab).clone();
        if line.contains_key("post") {
            begun.insert(place, now);
        } else if line.contains_key("was") {
            names.insert(text(line, "was"), now);
        }
    }
    begun
}

/// What a trim leaves of `text`, whole lines after the first.
pub(super) struct Trimmed {
    pub text: String,
    /// Whether a line went that this spyc could read.
    pub less: bool,
    /// When the thread silent the longest was last posted in.
    pub oldest: Option<i64>,
}

/// `text` without the threads silent for longer than [`KEPT_FOR`] at `now`, and
/// then without others until no more than `most` bytes are left, but for the
/// last: those of a tab with too much first ([`flooded`]), then those silent the
/// longest.
///
/// The lines are in the order they were written, whatever the clock said: one
/// that says an earlier time than a line before it was written by a clock set
/// back, and is as young as that line. A line from a clock far ahead keeps
/// itself alone. One that says a tab goes on stays as long as a post by that tab.
pub(super) fn trim(text: &str, now: i64, most: u64) -> Trimmed {
    let since = now.saturating_sub(KEPT_FOR);
    let lines = objects(text);
    let answers = Threads::of(&lines);
    let mut together: Vec<Together> = Vec::new();
    let mut threads: HashMap<u64, usize> = HashMap::new();
    let mut of_line = Vec::with_capacity(lines.len());
    let mut clock = i64::MIN;
    for (order, (text, line)) in lines.iter().enumerate() {
        let new = together.len();
        let root = answers.root(line);
        let place = root.map_or(new, |root| *threads.entry(root).or_insert(new));
        let at = line.get("at").and_then(Value::as_i64);
        clock = clock.max(believed(at, now).unwrap_or(clock));
        if place == new {
            together.push(Together {
                bytes: 0,
                last: None,
                order,
                stays: true,
                follows: renamed(line).is_some() || is_time(line),
            });
        }
        let with = &mut together[place];
        with.bytes += text.len() as u64 + 1;
        with.last = with.last.max(at.map(|at| at.max(clock)));
        with.order = order;
        of_line.push(place);
    }
    for with in &mut together {
        with.stays = with.last.is_none_or(|last| last >= since);
    }
    let mut bytes: u64 = together.iter().filter(|t| t.stays).map(|t| t.bytes).sum();
    let posts = (0..together.len()).filter(|&place| !together[place].follows);
    let mut by_age: Vec<usize> = posts.collect();
    by_age.sort_by_key(|&place| together[place].order);
    let begun = begun(&lines, &of_line);
    let staying = by_age.iter().copied().filter(|&n| together[n].stays);
    let staying: Vec<usize> = staying.collect();
    let of_tabs: Vec<_> = staying
        .iter()
        .map(|n| (begun.get(n).map_or("", String::as_str), together[*n].bytes))
        .collect();
    let first = flooded(&of_tabs, bytes.saturating_sub(most));
    let first = first.into_iter().map(|n| staying[n]);
    by_age.pop();
    for place in first.chain(by_age) {
        if bytes <= most {
            break;
        }
        if std::mem::replace(&mut together[place].stays, false) {
            bytes -= together[place].bytes;
        }
    }
    let kept = lines.iter().zip(&of_line);
    let kept = kept.filter(|(_, place)| together[**place].stays);
    let posts = kept.filter(|((_, line), _)| line.contains_key("post"));
    let mut tabs: HashSet<&str> = posts
        .filter_map(|((_, line), _)| line.get("tab")?.as_str())
        .collect();
    for ((_, line), &place) in lines.iter().zip(&of_line) {
        if let Some((was, tab)) = renamed(line) {
            together[place].stays = tabs.contains(was);
            tabs.extend(together[place].stays.then_some(tab));
        }
    }
    let stay = together.iter().filter(|t| t.stays && !t.follows);
    let text = left(&lines, |place, _| together[of_line[place]].stays, now);
    Trimmed {
        less: !text.lines().eq(lines.iter().map(|(line, _)| *line)),
        oldest: stay.filter_map(|t| t.last).min(),
        text,
    }
}
