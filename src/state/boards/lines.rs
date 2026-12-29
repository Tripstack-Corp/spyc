//! The lines of a board's file: read, written, and which of them a trim keeps.
//! Pure. The form is in the module's own doc ([`super`]).

use std::collections::HashMap;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;

use serde::Serialize;
use serde_json::{Map, Value};

use super::{FORM, KEPT_FOR};
use crate::agent::board_posts::{Kind, Post, Said, TEXT_CHARS};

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
    };
    serde_json::to_string(&line).expect("a post is strings and numbers")
}

/// The line that the tab `was` goes on as `tab`.
pub(super) fn of_renamed(was: &str, tab: &str, at: i64) -> String {
    serde_json::json!({"tab": tab, "was": was, "at": at}).to_string()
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
        lines.said.extend(said(&line));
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
    if !line.contains_key("post") {
        return text("was").and(text("tab")).map(|_| Said::Renamed {
            was: id("was"),
            tab: id("tab"),
        });
    }
    let title: String = text("title")?.chars().take(TITLE_READ).collect();
    Some(Said::Post(Post {
        number: number(line, "post")?,
        at: line.get("at")?.as_i64()?,
        kind: Kind::named(text("kind")?)?,
        text: spyc_jar::clean::shown(&title, usize::MAX),
        tab: id("tab"),
        agent: shown("agent"),
        place: shown("place"),
        branch: shown("branch"),
    }))
}

/// Lines that go or stay together: a thread, or one line that is in none.
struct Together {
    bytes: u64,
    /// When the last of them was written; `None` where none says.
    last: Option<i64>,
    /// Which line the last of them is: those that end first go first.
    order: usize,
    stays: bool,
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
/// then without those silent the longest until no more than `most` bytes are
/// left, but for the last.
///
/// The lines are in the order they were written, whatever the clock said: one
/// that says an earlier time than a line before it was written by a clock set
/// back, and is as young as that line. A line from a clock far ahead keeps
/// itself alone.
pub(super) fn trim(text: &str, now: i64, most: u64) -> Trimmed {
    let since = now.saturating_sub(KEPT_FOR);
    let lines: Vec<(&str, Map<String, Value>)> = text
        .lines()
        .filter_map(|line| Some((line, object(line)?)))
        .collect();
    let answers: HashMap<u64, u64> = lines
        .iter()
        .filter_map(|(_, line)| Some((number(line, "post")?, number(line, "answers")?)))
        .collect();
    // Each post answers an earlier one, so this ends.
    let thread = |mut post: u64| {
        while let Some(&to) = answers.get(&post).filter(|&&to| to < post) {
            post = to;
        }
        post
    };
    let mut together: Vec<Together> = Vec::new();
    let mut threads: HashMap<u64, usize> = HashMap::new();
    let mut of_line = Vec::with_capacity(lines.len());
    let mut clock = i64::MIN;
    for (order, (text, line)) in lines.iter().enumerate() {
        let about = ["post", "go_on", "off"];
        let about = about.iter().find_map(|name| number(line, name));
        let new = together.len();
        let place = about.map_or(new, |post| *threads.entry(thread(post)).or_insert(new));
        let at = line.get("at").and_then(Value::as_i64);
        let believed = at.filter(|at| *at <= now.saturating_add(AHEAD));
        clock = clock.max(believed.unwrap_or(clock));
        if place == new {
            together.push(Together {
                bytes: 0,
                last: None,
                order,
                stays: true,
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
    let mut left: u64 = together.iter().filter(|t| t.stays).map(|t| t.bytes).sum();
    let mut by_age: Vec<usize> = (0..together.len()).collect();
    by_age.sort_by_key(|&place| together[place].order);
    by_age.pop();
    for place in by_age {
        if left <= most {
            break;
        }
        if std::mem::replace(&mut together[place].stays, false) {
            left -= together[place].bytes;
        }
    }
    let mut kept = String::with_capacity(left as usize);
    for ((line, _), &place) in lines.iter().zip(&of_line) {
        if together[place].stays {
            kept.push_str(line);
            kept.push('\n');
        }
    }
    let stay = together.iter().filter(|t| t.stays);
    Trimmed {
        less: together.iter().any(|t| !t.stays),
        oldest: stay.filter_map(|t| t.last).min(),
        text: kept,
    }
}
