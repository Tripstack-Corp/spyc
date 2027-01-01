//! The boards' files against what goes wrong: a full disk, a write cut half
//! way, two spycs at once, a later spyc's file, another project's, and time.
//! The clock is a number given, and the disk's faults are [`disk`]'s.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::file::{File, Read, sweep};
use super::lines::Without;
use super::*;
use crate::agent::board_posts::{Kind, Posts, Thread};

/// Some day in 2026.
const NOW: i64 = 1_798_495_200;
const DAY: i64 = 24 * 60 * 60;

/// A disk that fails, on the thread that asks for it.
pub(super) mod disk {
    use std::cell::Cell;
    use std::fs::File;
    use std::io::{Error, ErrorKind, Result, Write as _};

    #[derive(Clone, Copy, PartialEq, Eq)]
    pub enum Fault {
        /// Not a byte more goes on it.
        Full,
        /// It fills up after so many bytes of a write.
        CutAt(usize),
        /// The same, and what was written can't be taken back: spyc or the
        /// machine died there.
        DiedAt(usize),
        /// A file can be added to, not made.
        NoNewFile,
        /// It has no `flock`.
        NoLock,
        /// The same, and it fills up after so many bytes of a write.
        NoLockCutAt(usize),
    }

    thread_local! {
        static FAULT: Cell<Option<Fault>> = const { Cell::new(None) };
    }

    /// Do `work` on a disk with `fault`.
    pub fn with<T>(fault: Fault, work: impl FnOnce() -> T) -> T {
        FAULT.set(Some(fault));
        let done = work();
        FAULT.set(None);
        done
    }

    fn full() -> Error {
        Error::from(ErrorKind::StorageFull)
    }

    pub fn put(file: &mut File, bytes: &[u8]) -> Option<Result<()>> {
        let most = match FAULT.get()? {
            Fault::Full => 0,
            Fault::CutAt(most) | Fault::DiedAt(most) | Fault::NoLockCutAt(most) => most,
            Fault::NoNewFile | Fault::NoLock => return None,
        };
        file.write_all(&bytes[..most.min(bytes.len())]).unwrap();
        Some(Err(full()))
    }

    pub fn cut_back() -> Option<Result<()>> {
        matches!(FAULT.get()?, Fault::DiedAt(_)).then(|| Err(full()))
    }

    pub fn replace() -> Option<Result<()>> {
        (FAULT.get()? != Fault::NoLock).then(|| Err(full()))
    }

    pub fn has_no_lock() -> bool {
        matches!(FAULT.get(), Some(Fault::NoLock | Fault::NoLockCutAt(_)))
    }
}

use disk::Fault;

/// A state directory's boards and one project.
struct Place {
    _tmp: tempfile::TempDir,
    dir: PathBuf,
    home: PathBuf,
}

impl Place {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap();
        let (dir, home) = (root.join("boards"), root.join("web"));
        crate::state::private::make_dir(&dir).unwrap();
        fs::create_dir(&home).unwrap();
        Self {
            _tmp: tmp,
            dir,
            home,
        }
    }

    /// The project's board, as a spyc that starts now has it.
    fn board(&self) -> File {
        File::of(&self.dir, &self.home)
    }

    fn path(&self) -> PathBuf {
        self.board().path
    }

    fn text(&self) -> String {
        fs::read_to_string(self.path()).unwrap()
    }

    /// The file's lines, each of them JSON.
    fn lines(&self) -> Vec<Value> {
        let text = self.text();
        let lines = text.lines().map(serde_json::from_str);
        lines.map(|line| line.unwrap()).collect()
    }

    /// Put a board there with these lines after the first.
    fn holds(&self, next: u64, lines: &[Value]) {
        let mut text = format!("{}\n", self.head(next));
        for line in lines {
            text += &line.to_string();
            text.push('\n');
        }
        fs::write(self.path(), text).unwrap();
    }

    fn head(&self, next: u64) -> Value {
        json!({"board": 1, "project": self.home, "next": next})
    }
}

fn a_post(text: &str) -> Post {
    Post {
        at: NOW,
        text: text.to_owned(),
        tab: "tab".to_owned(),
        agent: "claude".to_owned(),
        place: "web:1".to_owned(),
        ..Post::default()
    }
}

/// Post `text` at `at`. Returns the number it got, or why it has none.
fn post_at(board: &mut File, text: &str, at: i64) -> Result<u64, String> {
    let mut post = Post { at, ..a_post(text) };
    board.post(&mut post).1.map(|_| post.number)
}

fn post(board: &mut File, text: &str) -> Result<u64, String> {
    post_at(board, text, NOW)
}

fn numbers(said: &[Said]) -> Vec<u64> {
    let number = |said: &Said| match said {
        Said::Post(post) => Some(post.number),
        _ => None,
    };
    said.iter().filter_map(number).collect()
}

/// The numbers a spyc that starts at `now` finds on the board.
fn found(place: &Place, now: i64) -> Vec<u64> {
    match place.board().open(now).unwrap() {
        Read::Whole(said) => numbers(&said),
        Read::Same => Vec::new(),
        Read::More(said) => panic!("a first look says all: {said:?}"),
    }
}

fn line(number: u64, at: i64) -> Value {
    json!({"post": number, "at": at, "kind": "result", "title": format!("post {number}"),
           "tab": "t", "agent": "codex", "place": "web:2"})
}

#[test]
fn a_post_comes_back_as_it_was_written() {
    let place = Place::new();
    let mut said = Post {
        kind: Kind::Question,
        branch: "feat/csv".to_owned(),
        ..a_post("tabs or \"commas\"? \u{e9}\\u{1b}")
    };
    place.board().post(&mut said).1.unwrap();
    assert_eq!(said.number, 1);
    let read = place.board().open(NOW);
    assert_eq!(read, Ok(Read::Whole(vec![Said::Post(said)])));
}

/// A post that can't be written leaves the file as it was, whatever part of it
/// was. Its number is the next one's.
#[test]
fn a_full_disk_leaves_the_file_as_it_was() {
    for fault in [Fault::Full, Fault::CutAt(1), Fault::CutAt(40)] {
        let place = Place::new();
        let mut board = place.board();
        assert_eq!(post(&mut board, "one"), Ok(1));
        let was = place.text();
        let why = disk::with(fault, || post(&mut board, "lost")).unwrap_err();
        assert!(why.contains("can't be written"), "{why}");
        assert_eq!(place.text(), was);
        assert_eq!(post(&mut board, "two"), Ok(2));
        assert_eq!(found(&place, NOW), [1, 2]);
        assert_eq!(place.lines().len(), 3);
    }
}

/// The first post of all on a full disk: no spyc finds a board that says
/// anything, and the next post makes one.
#[test]
fn a_board_whose_making_was_cut_off_is_made_again() {
    let head = Place::new().head(1).to_string().len();
    for cut in [0, 1, 20, head, head + 1, head + 20] {
        let place = Place::new();
        let mut board = place.board();
        disk::with(Fault::DiedAt(cut), || post(&mut board, "lost")).unwrap_err();
        assert_eq!(found(&place, NOW), [0; 0], "cut at {cut}");
        assert_eq!(post(&mut place.board(), "one"), Ok(1), "cut at {cut}");
        assert_eq!(post(&mut board, "two"), Ok(2), "cut at {cut}");
        assert_eq!(found(&place, NOW), [1, 2], "cut at {cut}");
    }
}

/// A line cut off by a crash was never answered, so it is no post, even one
/// that lacks only its end. What is written after it is read.
#[test]
fn a_line_cut_off_is_no_post_and_spoils_no_other() {
    let place = Place::new();
    post(&mut place.board(), "one").unwrap();
    let kept = place.text();
    post(&mut place.board(), "lost").unwrap();
    let whole = place.text().len() - kept.len();
    for cut in [1, 30, whole - 1] {
        fs::write(place.path(), &kept).unwrap();
        let mut board = place.board();
        board.open(NOW).unwrap();
        disk::with(Fault::DiedAt(cut), || post(&mut board, "lost")).unwrap_err();
        assert_eq!(place.text().len(), kept.len() + cut);
        assert_eq!(found(&place, NOW), [1], "cut at {cut}");
        assert_eq!(post(&mut board, "after"), Ok(2), "cut at {cut}");
        let read = place.board().open(NOW).unwrap();
        let Read::Whole(said) = read else {
            panic!("{read:?}");
        };
        assert!(!format!("{said:?}").contains("lost"), "{said:?}");
        assert_eq!(numbers(&said), [1, 2], "cut at {cut}");
    }
}

/// Spycs that post at the same time: every post is there, whole, under a
/// number of its own.
#[test]
fn spycs_that_post_at_once_never_share_a_number() {
    const EACH: usize = 40;
    let place = Place::new();
    let mut given: Vec<u64> = std::thread::scope(|threads| {
        let mut spycs = Vec::new();
        for spyc in 0..4 {
            let place = &place;
            spycs.push(threads.spawn(move || {
                let mut board = place.board();
                // One kept waiting for the lock is told so, and asks again.
                let mut one = |n: usize| loop {
                    match post(&mut board, &format!("{spyc}-{n}")) {
                        Ok(number) => return number,
                        Err(why) => assert!(why.contains("locked"), "{why}"),
                    }
                };
                (0..EACH).map(&mut one).collect::<Vec<_>>()
            }));
        }
        spycs.into_iter().flat_map(|t| t.join().unwrap()).collect()
    });
    given.sort_unstable();
    assert_eq!(given, (1..=160).collect::<Vec<u64>>());
    assert_eq!(found(&place, NOW), given);
    assert_eq!(place.lines().len(), 161);
}

/// Two spycs and more that post, restart tabs, take threads off and trim at the same time,
/// one of them with its clock set back: no post that was answered is lost, and each is by
/// the tab that goes on.
#[test]
fn spycs_that_change_a_board_at_once_lose_nothing() {
    /// Until the lock is had: one kept waiting for it is told so.
    fn again<T>(mut it: impl FnMut() -> Result<T, String>) -> T {
        loop {
            match it() {
                Ok(done) => return done,
                Err(why) => assert!(why.contains("locked"), "{why}"),
            }
        }
    }
    let place = Place::new();
    let old: Vec<Value> = (1..=20)
        .map(|n| line(n, NOW - (30 - n as i64) * DAY))
        .collect();
    place.holds(21, &old);
    let mut kept: Vec<(u64, String)> = std::thread::scope(|threads| {
        let mut spycs = Vec::new();
        for spyc in 0..4_i64 {
            let place = &place;
            spycs.push(threads.spawn(move || {
                let mut board = place.board();
                let (mut tab, mut posts) = (format!("{spyc}"), Vec::new());
                for n in 0..15 {
                    // The threads before these go one by one.
                    let at = NOW + n * DAY - if spyc == 0 { 20 * DAY } else { 0 };
                    let mut post = Post {
                        at,
                        tab: tab.clone(),
                        ..a_post("one")
                    };
                    again(|| board.post(&mut post).1);
                    posts.push(post.number);
                    if n % 3 == 0 {
                        let to = format!("{tab}+");
                        again(|| board.renamed(&tab, &to, at));
                        tab = to;
                    }
                    if n % 4 == 0 {
                        let gone = posts.swap_remove(0);
                        assert_eq!(again(|| board.take_off(gone, gone, at).1), 1);
                    }
                    again(|| board.open(at));
                }
                posts
                    .into_iter()
                    .map(|n| (n, tab.clone()))
                    .collect::<Vec<_>>()
            }));
        }
        spycs.into_iter().flat_map(|t| t.join().unwrap()).collect()
    });
    kept.sort_unstable();
    let (mut posts, whose) = (Posts::default(), Whose::Home(place.home.clone()));
    let Ok(Read::Whole(said)) = place.board().open(NOW + 14 * DAY) else {
        panic!("a first look says all");
    };
    posts.replace(&whose, said);
    let there = posts.on(&whose).filter(|post| post.number > 20);
    let mut there: Vec<_> = there.map(|post| (post.number, post.tab.clone())).collect();
    there.sort_unstable();
    assert_eq!(there, kept);
}

/// A look says what the others wrote since the last, and each once.
#[test]
fn a_look_says_only_what_is_new() {
    let place = Place::new();
    let (mut here, mut there) = (place.board(), place.board());
    assert_eq!(here.open(NOW), Ok(Read::Same), "no file yet");
    post(&mut there, "one").unwrap();
    let Ok(Read::Whole(said)) = here.look() else {
        panic!("a file that came");
    };
    assert_eq!(numbers(&said), [1]);
    assert_eq!(here.look(), Ok(Read::Same));
    post(&mut there, "two").unwrap();
    there.renamed("tab", "tab2", NOW).unwrap();
    let Ok(Read::More(said)) = here.look() else {
        panic!("lines that were added");
    };
    assert_eq!(numbers(&said), [2]);
    assert!(matches!(&said[1], Said::Renamed { was, tab } if was == "tab" && tab == "tab2"));
    assert_eq!(here.look(), Ok(Read::Same));
}

/// A file of a later spyc's form, of another project or that is no board is
/// neither read nor written, and the agent is told which file.
#[test]
fn a_file_that_isnt_this_boards_is_left_alone() {
    let place = Place::new();
    let heads = [
        (
            json!({"board": 2, "project": place.home, "next": 9}),
            "newer spyc",
        ),
        (json!({"board": 2, "shape": "new"}), "newer spyc"),
        (
            json!({"board": 1, "project": "/else/web", "next": 9}),
            "another project's",
        ),
        (json!({"notes": []}), "isn't a board"),
        (json!("words"), "isn't a board"),
    ];
    for (head, says) in heads {
        let text = format!("{head}\n{}\n", line(1, NOW - 90 * DAY));
        fs::write(place.path(), &text).unwrap();
        let mut board = place.board();
        for why in [
            board.open(NOW).unwrap_err(),
            board.look().unwrap_err(),
            post(&mut board, "x").unwrap_err(),
            board.renamed("t", "u", NOW).unwrap_err(),
            board.clear().unwrap_err(),
        ] {
            assert!(why.contains(says), "{why}");
            assert!(why.contains(place.path().to_str().unwrap()), "{why}");
        }
        assert_eq!(place.text(), text);
    }
}

/// What a later spyc adds with no new version: this one shows what it knows of
/// it, gives none of its numbers again, and a rewrite keeps it to the letter.
#[test]
fn what_this_spyc_doesnt_know_is_passed_over_and_kept() {
    let place = Place::new();
    let mut with_body = line(3, NOW);
    with_body["later"] = json!({"a": [1, 2]});
    let mut answer = line(4, NOW);
    answer["answers"] = json!(3);
    let mut note = line(7, NOW);
    note["kind"] = json!("note");
    note["agent"] = json!("user");
    let later = [
        with_body,
        answer,
        note,
        json!({"go_on": 3, "at": NOW}),
        json!({"off": 5, "at": NOW}),
        json!({"some": "thing"}),
    ];
    let mut lines = vec![line(1, NOW - 40 * DAY)];
    lines.extend(later.clone());
    place.holds(1, &lines);
    let mut head = place.head(1);
    head["later"] = json!("kept");
    let text = place
        .text()
        .replacen(&place.head(1).to_string(), &head.to_string(), 1);
    fs::write(place.path(), text).unwrap();

    let mut board = place.board();
    let Ok(Read::Whole(said)) = board.open(NOW) else {
        panic!("a board to read");
    };
    assert_eq!(numbers(&said), [3, 4], "the old post went, by a rewrite");
    assert_eq!(place.lines()[1..], later);
    assert_eq!(place.lines()[0]["later"], json!("kept"));
    assert_eq!(post(&mut board, "after the note"), Ok(8));
}

/// A line that no spyc wrote, or of numbers no post has, is no post, and
/// doesn't move the numbers.
#[test]
fn a_line_that_is_no_post_is_passed_over() {
    let place = Place::new();
    place.holds(1, &[line(1, NOW), line(u64::MAX, NOW), line(1 << 51, NOW)]);
    let mut text = place.text();
    text += "not json\n[1, 2]\n\n{\"post\":\"2\"}\n{\"post\":-4}\n{\"was\":3}\n";
    fs::write(place.path(), text).unwrap();
    assert_eq!(found(&place, NOW), [1]);
    assert_eq!(post(&mut place.board(), "next"), Ok(2));
}

/// Another hand may have written the file: what is shown of it is cleaned.
#[test]
fn what_a_file_says_is_cleaned() {
    let place = Place::new();
    let mut bad = line(1, NOW);
    for name in ["title", "agent", "place", "branch", "body"] {
        bad[name] = json!("a\u{1b}[2J\u{202e}b");
    }
    place.holds(1, &[bad]);
    let Ok(Read::Whole(said)) = place.board().open(NOW) else {
        panic!("a board to read");
    };
    let [Said::Post(post)] = &said[..] else {
        panic!("{said:?}");
    };
    for text in [
        &post.text,
        &post.agent,
        &post.place,
        &post.branch,
        &post.body,
    ] {
        assert!(!text.contains(['\u{1b}', '\u{202e}']), "{text:?}");
        assert!(text.contains('b'), "{text:?}");
    }
}

/// A body from another hand is cut at the bound a post's has, in the middle of
/// no character, and one that answers itself or a later post answers nothing.
#[test]
fn a_body_or_an_answer_no_spyc_wrote_is_bounded() {
    let place = Place::new();
    let mut long = line(1, NOW);
    long["body"] = json!("\u{202e}\u{6f22}".repeat(100_000));
    let mut own = line(2, NOW);
    own["answers"] = json!(2);
    let mut later = line(3, NOW);
    later["answers"] = json!(9);
    place.holds(1, &[long, own, later]);
    let Ok(Read::Whole(said)) = place.board().open(NOW) else {
        panic!("a board to read");
    };
    let posts: Vec<&Post> = said
        .iter()
        .filter_map(|said| match said {
            Said::Post(post) => Some(post),
            _ => None,
        })
        .collect();
    assert_eq!(posts.len(), 3);
    let long = posts[0].body.len();
    assert!((65_530..=65_536).contains(&long), "{long}");
    assert_eq!((posts[1].answers, posts[2].answers), (None, None));
}

/// Post `text`, an answer to `to`.
fn answer(board: &mut File, text: &str, to: u64) -> Result<u64, String> {
    let mut post = Post {
        answers: Some(to),
        ..a_post(text)
    };
    board.post(&mut post).1.map(|_| post.number)
}

/// The largest body there is and the post it answers come back as they were
/// written, with what JSON has to escape.
#[test]
fn a_whole_result_comes_back_whole() {
    let place = Place::new();
    post(&mut place.board(), "first").unwrap();
    let body = crate::agent::board_posts::body(&"a\"\\\t\n".repeat(4_000)).unwrap();
    let mut whole = Post {
        body,
        answers: Some(1),
        ..a_post("whole")
    };
    place.board().post(&mut whole).1.unwrap();
    let Ok(Read::Whole(said)) = place.board().open(NOW) else {
        panic!("a board to read");
    };
    assert_eq!(said.last(), Some(&Said::Post(whole)));
    let first = &place.lines()[1];
    assert!(first.get("body").is_none() && first.get("answers").is_none());
}

/// An answer goes only to a post that is in the file as it is written: one that
/// another spyc has just posted, and none that it has just taken off.
#[test]
fn an_answer_needs_its_post_to_be_there() {
    let place = Place::new();
    let (mut here, mut there) = (place.board(), place.board());
    let why = answer(&mut here, "to nobody", 1).unwrap_err();
    assert!(why.contains("#1"), "{why}");
    assert!(!place.path().exists(), "no file for it");
    post(&mut there, "one").unwrap();
    assert_eq!(answer(&mut here, "two", 1), Ok(2));
    assert_eq!(there.take_off(1, 2, NOW).1, Ok(2));
    let why = answer(&mut here, "three", 2).unwrap_err();
    assert!(why.contains("isn't on"), "{why}");
    assert_eq!(post(&mut here, "three"), Ok(3), "no number twice");
}

/// A thread taken off leaves no word of it, in the file or beside it, and says
/// so in a line of its own. What isn't of it stays to the letter. One that
/// fails takes nothing off.
#[test]
fn a_thread_taken_off_leaves_the_others() {
    let place = Place::new();
    let mut later = line(6, NOW);
    later["later"] = json!([1]);
    let mut deep = line(4, NOW);
    deep["answers"] = json!(3);
    let mut answers = line(3, NOW);
    answers["answers"] = json!(1);
    let (go_on, of_two) = (json!({"go_on": 1, "at": NOW}), json!({"go_on": 2}));
    let kept = [line(2, NOW), of_two, later];
    let lines = [
        line(1, NOW),
        kept[0].clone(),
        answers,
        go_on,
        deep,
        kept[1].clone(),
        kept[2].clone(),
    ];
    place.holds(1, &lines);
    let name = place.path().file_name().unwrap().to_owned();
    let left = place
        .dir
        .join(format!(".{}.77.tmp", name.to_str().unwrap()));
    fs::write(&left, "a secret").unwrap();
    let mut board = place.board();
    let was = place.text();
    let why = disk::with(Fault::NoNewFile, || board.take_off(1, 9, NOW))
        .1
        .unwrap_err();
    assert!(why.contains("can't be written"), "{why}");
    assert_eq!(place.text(), was);
    assert_eq!(board.take_off(9, 9, NOW).1, Ok(0));
    assert_eq!(place.text(), was, "no such thread");
    let (_, stays) = board.take_off(1, 3, NOW);
    assert!(stays.unwrap_err().contains("#4"), "one that wasn't shown");
    assert_eq!(place.text(), was);
    let (read, gone) = board.take_off(1, 4, NOW + 5);
    let Read::Whole(said) = read else {
        panic!("all that is left: {read:?}");
    };
    assert_eq!((numbers(&said), gone), (vec![2, 6], Ok(3)));
    let off = json!({"off": 1, "at": NOW + 5});
    assert_eq!(place.lines()[1..4], kept);
    assert_eq!(place.lines()[4], off);
    assert!(!left.exists());
    assert_eq!(post(&mut board, "next"), Ok(7));
    assert_eq!(found(&place, NOW), [2, 6, 7]);
    assert_eq!(place.board().take_off(1, 9, NOW).1, Ok(0));
}

/// A thread goes thirty days after its last post, whole, and not before.
#[test]
fn a_thread_goes_thirty_days_after_its_last_post() {
    let place = Place::new();
    let mut answer = line(3, NOW - 10 * DAY);
    answer["answers"] = json!(1);
    let mut second = line(4, NOW - 9 * DAY);
    second["answers"] = json!(3);
    let lines = [
        line(1, NOW - 50 * DAY),
        line(2, NOW - 45 * DAY),
        line(6, NOW - 30 * DAY - 1),
        line(5, NOW - 30 * DAY),
        answer,
        second,
    ];
    place.holds(1, &lines);
    assert_eq!(found(&place, NOW), [1, 5, 3, 4]);
    assert_eq!(found(&place, NOW + 21 * DAY), [1, 3, 4]);
    // Once its last post is too old, all of it is.
    assert_eq!(found(&place, NOW + 21 * DAY + 1), [0; 0]);
    assert_eq!(post(&mut place.board(), "next"), Ok(7), "numbers go on");
}

/// The line that a tab goes on under another id is kept with the posts it is
/// about, whichever way they are kept, and goes with the last of them.
#[test]
fn a_restarted_tabs_posts_stay_its_own_as_the_board_is_trimmed() {
    let goes_on =
        |was: &str, tab: &str, days| json!({"tab": tab, "was": was, "at": NOW - days * DAY});
    let (old, second) = (goes_on("t", "u", 40), goes_on("u", "v", 39));
    let first = |at, body: usize| {
        let mut line = line(1, at);
        line["body"] = json!("x".repeat(body));
        line
    };
    let mut answer = line(3, NOW);
    answer["answers"] = json!(1);
    answer["tab"] = json!("another");
    // By age, its thread answered since, and by size, with a thread before it.
    let aged = [
        first(NOW - 41 * DAY, 0),
        old.clone(),
        second.clone(),
        answer,
    ];
    let mut big = line(2, NOW);
    big["body"] = json!("x".repeat(3 << 20));
    let full = [
        big,
        first(NOW, 1 << 20),
        goes_on("t", "u", 0),
        goes_on("u", "v", 0),
    ];
    for lines in [&aged[..], &full] {
        let place = Place::new();
        place.holds(1, lines);
        for _ in 0..2 {
            let Read::Whole(said) = place.board().open(NOW).unwrap() else {
                panic!("a first look says all");
            };
            let (mut posts, whose) = (Posts::default(), Whose::Home(place.home.clone()));
            posts.replace(&whose, said);
            assert_eq!(posts.newest("v").map(|post| post.number), Some(1));
        }
    }
    let place = Place::new();
    let mut last = line(4, NOW);
    last["tab"] = json!("another");
    place.holds(1, &[first(NOW - 41 * DAY, 0), old, second, last]);
    assert_eq!(found(&place, NOW), [4]);
    assert_eq!(place.lines().len(), 2, "{:?}", place.lines());
}

/// A spyc that runs for a month trims as it posts, and says what is left.
#[test]
fn posts_age_while_spyc_runs() {
    let place = Place::new();
    let mut board = place.board();
    board.open(NOW).unwrap();
    post_at(&mut board, "old", NOW).unwrap();
    post_at(&mut board, "newer", NOW + 20 * DAY).unwrap();
    let mut last = a_post("last");
    last.at = NOW + 31 * DAY;
    let (others, written) = board.post(&mut last);
    assert_eq!(others, Read::Same);
    let Ok(Read::Whole(left)) = written else {
        panic!("a trim says the whole board: {written:?}");
    };
    assert_eq!(numbers(&left), [2, 3]);
    assert_eq!(found(&place, NOW + 31 * DAY), [2, 3]);
}

/// Past 4 MB the threads silent the longest go, whole, with room left for the
/// posts to come. A post that is still being answered stays.
#[test]
fn a_full_board_loses_the_threads_silent_the_longest() {
    let place = Place::new();
    let body = "x".repeat(400 << 10);
    let lines: Vec<Value> = (1..=11)
        .map(|n| {
            let mut line = line(n, NOW - 100 + n as i64);
            line["body"] = json!(body);
            if n == 11 {
                line["answers"] = json!(1);
            }
            line
        })
        .collect();
    place.holds(1, &lines);
    let size = || fs::metadata(place.path()).unwrap().len();
    assert!(size() > CAP);
    let mut board = place.board();
    assert_eq!(post(&mut board, "one more"), Ok(12));
    assert!(size() <= CAP - ROOM, "{}", size());
    let left = found(&place, NOW);
    assert_eq!(left, [1, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
    let ino = || std::os::unix::fs::MetadataExt::ino(&fs::metadata(place.path()).unwrap());
    let was = ino();
    assert_eq!(post(&mut board, "and one"), Ok(13));
    assert_eq!(ino(), was, "rewritten for each post");
}

/// On a full board a tab that began more than 1 MB of threads loses its own
/// first, though others are silent for longer, and goes by the name `^a R` gave it.
/// The threads of the rest stay.
#[test]
fn a_tab_that_floods_a_board_loses_its_own() {
    let place = Place::new();
    let of = |n: u64, tab: &str, kib: usize| {
        let mut line = line(n, NOW - 100 + n as i64);
        line["tab"] = json!(tab);
        line["body"] = json!("x".repeat(kib << 10));
        line
    };
    let mut lines: Vec<Value> = (1..=3).map(|n| of(n, "quiet", 300)).collect();
    lines.extend((4..=7).map(|n| of(n, "flood", 400)));
    lines.push(json!({"was": "flood", "tab": "again", "at": NOW}));
    lines.extend((8..=11).map(|n| of(n, "again", 400)));
    place.holds(1, &lines);
    assert!(fs::metadata(place.path()).unwrap().len() > CAP, "premise");
    assert_eq!(post(&mut place.board(), "one more"), Ok(12));
    let left = found(&place, NOW);
    assert_eq!(left[..3], [1, 2, 3], "{left:?}");
    assert!(!left.contains(&4) && left.ends_with(&[11, 12]), "{left:?}");
}

/// Two spycs answer in one thread: the seventh answer isn't written, whichever
/// asks, until a line says that the user lets it go on. Then six more are. Both
/// spycs show the same, and another thread is as it was.
#[test]
fn a_thread_stops_at_six_answers_in_the_file() {
    let place = Place::new();
    let (mut here, mut there) = (place.board(), place.board());
    post(&mut here, "one").unwrap();
    post(&mut here, "another").unwrap();
    let stopped = |root| {
        let Ok(Read::Whole(said)) = place.board().open(NOW) else {
            panic!("a board to read");
        };
        let (mut posts, whose) = (Posts::default(), Whose::Home(place.dir.clone()));
        posts.replace(&whose, said);
        posts.thread(&whose, root).unwrap().stopped
    };
    let why = here.go_on(1, NOW).1.unwrap_err();
    assert!(why.contains("has changed"), "it hasn't stopped: {why}");
    for round in 0..2_u64 {
        for n in 0..6_u64 {
            assert!(!stopped(1), "{round} {n}");
            let board = if n.is_multiple_of(2) {
                &mut here
            } else {
                &mut there
            };
            // An answer to an answer counts too.
            let to = if n == 0 { 1 } else { 2 + round * 6 + n };
            assert_eq!(answer(board, "no", to), Ok(3 + round * 6 + n));
        }
        assert!(stopped(1) && !stopped(2));
        let was = place.text();
        for board in [&mut here, &mut there] {
            let why = answer(board, "no", 3).unwrap_err();
            assert!(why.contains("6 answers"), "{why}");
        }
        assert_eq!(place.text(), was);
        there.go_on(3, NOW).1.unwrap();
        assert!(!stopped(1));
    }
    assert_eq!(answer(&mut here, "yes", 2), Ok(15));
}

/// A clock that was set back a year for one post: the post stays as long as
/// those before it, once the clock is right again too.
#[test]
fn a_post_from_a_clock_set_back_stays() {
    let place = Place::new();
    let mut board = place.board();
    post_at(&mut board, "before", NOW).unwrap();
    post_at(&mut board, "set back", NOW - 365 * DAY).unwrap();
    assert_eq!(found(&place, NOW), [1, 2]);
    assert_eq!(found(&place, NOW + 30 * DAY), [1, 2]);
    assert_eq!(found(&place, NOW + 30 * DAY + 1), [0; 0]);
}

/// It is as young as those before it once they have gone too: with a full board, or
/// taken off.
#[test]
fn a_post_from_a_clock_set_back_outlives_the_ones_before_it() {
    let mut big = line(1, NOW);
    big["body"] = json!("x".repeat(CAP as usize));
    let last = line(3, NOW - 40 * DAY);
    let full = Place::new();
    full.holds(1, &[big, last.clone()]);
    let taken_off = Place::new();
    taken_off.holds(1, &[line(1, NOW), last]);
    assert_eq!(taken_off.board().take_off(1, 1, NOW).1, Ok(1));
    for place in [full, taken_off] {
        assert_eq!(found(&place, NOW), [3]);
        let size = place.text().len();
        assert_eq!(found(&place, NOW + 30 * DAY), [3]);
        assert_eq!(place.text().len(), size, "written once");
        assert_eq!(found(&place, NOW + 30 * DAY + 1), [0; 0]);
    }
}

/// The same where they go while the clock is still set back: once it is right, theirs
/// is the time of the one that stays.
#[test]
fn a_post_from_a_clock_set_back_outlives_what_goes_meanwhile() {
    let back = NOW - 40 * DAY;
    let mut big = line(1, NOW);
    big["body"] = json!("x".repeat(CAP as usize));
    let full = Place::new();
    full.holds(1, &[big, line(3, back)]);
    assert_eq!(found(&full, back), [3]);
    let taken_off = Place::new();
    taken_off.holds(1, &[line(1, NOW), line(3, back)]);
    assert_eq!(taken_off.board().take_off(1, 1, back).1, Ok(1));
    for place in [full, taken_off] {
        assert_eq!(found(&place, NOW), [3]);
        assert_eq!(found(&place, NOW + 30 * DAY), [3]);
        assert_eq!(found(&place, NOW + 30 * DAY + 1), [0; 0]);
    }
}

/// A line that says the time of others goes with them only where nothing needs it: a
/// board that stays as it is isn't written again at each start.
#[test]
fn a_board_with_nothing_to_take_off_is_not_written() {
    let place = Place::new();
    let mut answer = line(4, NOW);
    answer["answers"] = json!(3);
    let old = [line(1, NOW - 31 * DAY), line(3, NOW - 50 * DAY), answer];
    place.holds(1, &old);
    assert_eq!(found(&place, NOW), [3, 4]);
    let written = |place: &Place| {
        use std::os::unix::fs::MetadataExt as _;
        let file = fs::metadata(place.path()).unwrap();
        (file.ino(), file.mtime(), file.mtime_nsec())
    };
    let (was, text) = (written(&place), place.text());
    assert_eq!(found(&place, NOW), [3, 4]);
    assert_eq!(place.text(), text, "premise");
    assert_eq!(written(&place), was);
}

/// A board trimmed as each line is written, with tabs restarted over and over, threads
/// taken off and the clock set back twice and put right, has at the end what one trim
/// of all that was written leaves, each post by the tab that goes on.
#[test]
fn many_trims_leave_what_one_would() {
    for seed in 0..40_u64 {
        let mut state = seed;
        let mut any = |below: u64| {
            state = state.wrapping_mul(6_364_136_223_846_793_005);
            state = state.wrapping_add(1_442_695_040_888_963_407);
            (state >> 33) % below
        };
        let (mut file, mut all) = (String::new(), String::new());
        let (mut time, mut off) = (NOW, Vec::new());
        let mut tabs = ["a", "b", "c"].map(str::to_owned);
        for n in 1..=100_u64 {
            time += any(3) as i64 * DAY;
            let back = [0, 40, 85, 0][(n / 26) as usize] * DAY;
            let now = time - back;
            let there = numbers(&lines::read(&file).said);
            let tab = &mut tabs[any(3) as usize];
            let one = there.get(any(there.len().max(1) as u64) as usize);
            let added = match (any(6), one) {
                (0 | 1, _) => {
                    let was = std::mem::replace(tab, format!("tab{n}"));
                    lines::of_renamed(&was, tab, now)
                }
                (2, Some(&one)) => {
                    let Without::Text(left, _) = lines::without(&file, one, u64::MAX, now) else {
                        // An answer, whose thread stays.
                        continue;
                    };
                    let left_there = numbers(&lines::read(&left).said);
                    off.extend(there.iter().filter(|n| !left_there.contains(n)));
                    file = left;
                    all += file.lines().last().unwrap();
                    all.push('\n');
                    continue;
                }
                (which, one) => {
                    let mut line = line(n, now);
                    line["tab"] = json!(tab);
                    if let Some(one) = one.filter(|_| which == 3) {
                        line["answers"] = json!(one);
                    }
                    line.to_string()
                }
            };
            for text in [&mut file, &mut all] {
                *text += &added;
                text.push('\n');
            }
            file = lines::trim(&file, now, u64::MAX).text;
        }
        let whose = Whose::Project(crate::app::state::ProjectId::new());
        let said = |text: &str| {
            let mut posts = Posts::default();
            posts.add(
                &whose,
                lines::read(&lines::trim(text, time, u64::MAX).text).said,
            );
            let posts = posts.on(&whose).filter(|post| !off.contains(&post.number));
            let posts = posts.map(|post| (post.number, post.tab.clone()));
            posts.collect::<Vec<_>>()
        };
        assert_eq!(said(&file), said(&all), "seed {seed}");
    }
}

/// A clock a year ahead for one post keeps that one alone for longer.
#[test]
fn a_post_from_a_clock_ahead_keeps_no_other() {
    let place = Place::new();
    let ahead = line(1, NOW + 365 * DAY);
    place.holds(1, &[ahead, line(2, NOW), line(3, NOW + 40 * DAY)]);
    assert_eq!(found(&place, NOW + 41 * DAY), [1, 3]);
}

/// The post that fills a board is the last to go, whatever its time: a clock
/// set back, or an old thread answered in the second another began.
#[test]
fn the_post_that_fills_a_board_stays() {
    for at in [NOW, NOW - 365 * DAY] {
        let place = Place::new();
        let lines: Vec<Value> = (1..=11)
            .map(|n| {
                let mut line = line(n, NOW);
                line["body"] = json!("x".repeat(400 << 10));
                line
            })
            .collect();
        place.holds(1, &lines);
        let mut answer = line(12, at);
        answer["answers"] = json!(1);
        let text = place.text() + &answer.to_string() + "\n";
        fs::write(place.path(), text).unwrap();
        let left = found(&place, NOW);
        assert!(left.contains(&1) && left.contains(&12), "{left:?}");
        assert_eq!(post_at(&mut place.board(), "one more", at), Ok(13));
        let left = found(&place, NOW);
        assert!(left.contains(&12) && left.contains(&13), "{left:?}");
    }
}

/// The latest thread stays, however big.
#[test]
fn a_board_of_one_huge_thread_keeps_it() {
    let place = Place::new();
    let mut huge = line(1, NOW);
    huge["body"] = json!("x".repeat(CAP as usize));
    place.holds(1, &[huge]);
    assert_eq!(found(&place, NOW), [1]);
}

/// A trim that can't be written loses no post, and is made up for later.
#[test]
fn a_trim_that_fails_leaves_the_post_written() {
    let place = Place::new();
    place.holds(1, &[line(1, NOW - 40 * DAY)]);
    let mut board = place.board();
    let posted = disk::with(Fault::NoNewFile, || post(&mut board, "one"));
    assert_eq!(posted, Ok(2));
    assert_eq!(place.lines().len(), 3, "as it was, and the post");
    assert_eq!(post(&mut board, "two"), Ok(3));
    assert_eq!(found(&place, NOW), [2, 3]);
}

/// No number is given twice: not after a clear, not by a spyc that starts
/// after one, and not by one that sees the file gone.
#[test]
fn a_number_is_never_given_again() {
    let place = Place::new();
    let (mut here, mut there) = (place.board(), place.board());
    post(&mut here, "one").unwrap();
    post(&mut here, "two").unwrap();
    assert_eq!(there.clear(), Ok(2));
    assert_eq!(place.lines(), [place.head(3)]);
    assert_eq!(here.look(), Ok(Read::Whole(Vec::new())));
    assert_eq!(post(&mut place.board(), "three"), Ok(3));
    assert_eq!(post(&mut here, "four"), Ok(4));
    fs::remove_file(place.path()).unwrap();
    assert_eq!(here.look(), Ok(Read::Whole(Vec::new())));
    assert_eq!(post(&mut here, "five"), Ok(5));
    assert_eq!(found(&place, NOW), [5]);
}

/// A clear that fails takes nothing off and says so. One that works takes what
/// a rewrite cut off left behind, too, and no other board's.
#[test]
fn a_clear_leaves_no_word_or_all_of_them() {
    let place = Place::new();
    let mut board = place.board();
    post(&mut board, "a secret").unwrap();
    let name = place
        .path()
        .file_name()
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    let left = place.dir.join(format!(".{name}.77.tmp"));
    let another = place.dir.join(".other.0011.jsonl.77.tmp");
    fs::write(&left, "a secret").unwrap();
    fs::write(&another, "another's").unwrap();
    let was = place.text();
    let why = disk::with(Fault::NoNewFile, || board.clear()).unwrap_err();
    assert!(why.contains("can't be written"), "{why}");
    assert_eq!(place.text(), was);
    assert_eq!(board.clear(), Ok(1));
    assert!(!place.text().contains("secret"));
    assert!(!left.exists() && another.exists());
}

#[test]
fn a_clear_of_a_board_never_posted_on_makes_no_file() {
    let place = Place::new();
    assert_eq!(place.board().clear(), Ok(0));
    assert_eq!(place.board().renamed("a", "b", NOW), Ok(Read::Same));
    assert!(!place.path().exists());
}

/// Two projects in folders of one name, and one whose name says nothing a file
/// can be called, have a file each. A link to a project leads to its board.
#[test]
fn a_file_is_the_projects_whole_path() {
    let place = Place::new();
    let dir = place.home.parent().unwrap();
    let other = dir.join("else/web");
    fs::create_dir_all(&other).unwrap();
    let odd = dir.join("..; rm \u{1b}/web".replace('/', "_"));
    fs::create_dir(&odd).unwrap();
    std::os::unix::fs::symlink(&place.home, dir.join("link")).unwrap();
    let path = |home: &Path| File::of(&place.dir, home).path;
    assert_ne!(path(&place.home), path(&other));
    assert_eq!(path(&place.home), path(&dir.join("link")));
    let name = path(&odd).file_name().unwrap().to_str().unwrap().to_owned();
    assert!(name.starts_with("____rm_"), "{name}");
    let known = name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    assert!(known, "{name}");
    // The same on every machine and with every Rust: the file is found again.
    let fixed = File::of(&place.dir, Path::new("/no/such/place/web")).path;
    assert_eq!(fixed, place.dir.join("web.cc037ee5f9d058d8.jsonl"));
}

/// A start takes away the boards that nothing has written for thirty days, and
/// what their rewrites left. A file that is no board's stays.
#[test]
fn a_board_nobody_writes_goes_after_thirty_days() {
    let place = Place::new();
    let put = |name: &str, at: i64| {
        let path = place.dir.join(name);
        fs::write(&path, "x").unwrap();
        let at = std::time::UNIX_EPOCH + Duration::from_secs(at as u64);
        let file = fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(at).unwrap();
        path
    };
    let old = NOW - 30 * DAY - 1;
    let gone = [put("a.00.jsonl", old), put(".a.00.jsonl.9.tmp", old)];
    let stay = [
        put("b.00.jsonl", NOW - 30 * DAY),
        put("c.00.jsonl", NOW),
        put("notes.txt", old),
        put("changing.lock", old),
    ];
    sweep(&place.dir, NOW);
    assert!(gone.iter().all(|path| !path.exists()));
    assert!(stay.iter().all(|path| path.exists()));
}

/// Where the file system has no `flock` another spyc may post in the old file as
/// it is looked at: nothing is removed.
#[test]
fn with_no_lock_a_start_removes_no_board() {
    let place = Place::new();
    place.holds(1, &[line(1, NOW - 40 * DAY)]);
    let at = std::time::UNIX_EPOCH + Duration::from_secs((NOW - 40 * DAY) as u64);
    let file = fs::File::options().write(true).open(place.path()).unwrap();
    file.set_modified(at).unwrap();
    disk::with(Fault::NoLock, || sweep(&place.dir, NOW));
    assert!(place.path().exists());
    sweep(&place.dir, NOW);
    assert!(!place.path().exists(), "premise: it is old");
}

/// The time of a file is the clock's as it was written. What it says is looked
/// at before it goes, and a later spyc's file, which may be kept for longer, is
/// not this one's to remove.
#[test]
fn a_board_with_a_post_to_keep_stays_whatever_its_files_time() {
    let old = std::time::UNIX_EPOCH + Duration::from_secs((NOW - 365 * DAY) as u64);
    let place = Place::new();
    let left = |text: &str| {
        fs::write(place.path(), text).unwrap();
        let file = fs::File::options().write(true).open(place.path()).unwrap();
        file.set_modified(old).unwrap();
        sweep(&place.dir, NOW);
        place.path().exists()
    };
    let board = |at| format!("{}\n{}\n", place.head(1), line(1, at));
    assert!(left(&board(NOW - DAY)), "written yesterday");
    assert!(!left(&board(NOW - 31 * DAY)), "too old");
    assert!(!left(&format!("{}\n", place.head(9))), "cleared");
    assert!(left("{\"board\":2}\n"), "a later spyc's");
}

/// A file system may give a new file the number of one that has gone, so a
/// board rewritten twice between two looks can pass for the one there was.
#[test]
fn a_board_rewritten_under_the_same_inode_is_read_anew() {
    let place = Place::new();
    place.holds(1, &[line(1, NOW), line(2, NOW), line(3, NOW)]);
    let mut board = place.board();
    board.open(NOW).unwrap();
    // Written over in place: the same inode, and longer than what was read.
    let lines: Vec<Value> = (3..=9).map(|n| line(n, NOW)).collect();
    place.holds(3, &lines);
    let Ok(Read::Whole(said)) = board.look() else {
        panic!("another file");
    };
    assert_eq!(numbers(&said), [3, 4, 5, 6, 7, 8, 9]);
}

/// The longest post there can be comes back whole: each of its characters is
/// one that a cleaning writes out at the greatest length.
#[test]
fn the_longest_post_comes_back_whole() {
    for unseen in ["\u{1b}", "\u{202e}", "\u{e0041}", "\u{1d173}"] {
        let place = Place::new();
        let text = crate::agent::board_posts::line(&format!("a{}b", unseen.repeat(298)));
        let text = text.unwrap();
        post(&mut place.board(), &text).unwrap();
        let Ok(Read::Whole(said)) = place.board().open(NOW) else {
            panic!("a board to read");
        };
        let [Said::Post(post)] = &said[..] else {
            panic!("{said:?}");
        };
        assert_eq!(post.text, text);
    }
}

/// A number that no reader takes for a post's isn't given to one.
#[test]
fn a_board_out_of_numbers_takes_no_post() {
    let place = Place::new();
    place.holds(1, &[line(1 << 50, NOW)]);
    let was = place.text();
    let why = post(&mut place.board(), "lost").unwrap_err();
    assert!(
        why.contains("the board has run out of post numbers"),
        "{why}"
    );
    assert_eq!(place.text(), was);
}

/// A file that others could write is moved aside unread: who posts next is
/// told so, and the post after that starts a new one.
#[test]
fn a_board_left_open_to_others_goes_not_unsaid() {
    use std::os::unix::fs::PermissionsExt as _;
    let place = Place::new();
    post(&mut place.board(), "one").unwrap();
    let was = place.text();
    fs::set_permissions(place.path(), fs::Permissions::from_mode(0o666)).unwrap();
    let mut board = place.board();
    let why = post(&mut board, "two").unwrap_err();
    assert!(why.contains("other users"), "{why}");
    assert!(why.contains("aside"), "{why}");
    let mut aside = place.path().into_os_string();
    aside.push(".open-to-others");
    assert_eq!(fs::read_to_string(aside).unwrap(), was);
    assert_eq!(post(&mut board, "two"), Ok(1));
    assert_eq!(found(&place, NOW), [1]);
}

/// A link in the place of the file, or of the lock, is neither followed nor
/// replaced.
#[test]
fn a_link_in_a_boards_place_is_left_alone() {
    let place = Place::new();
    let own = place.dir.with_file_name("own.txt");
    for name in [place.path(), place.dir.join("changing.lock")] {
        fs::write(&own, "the user's own").unwrap();
        let _ = fs::remove_file(&name);
        std::os::unix::fs::symlink(&own, &name).unwrap();
        let mut board = place.board();
        post(&mut board, "lost").unwrap_err();
        board.clear().unwrap_err();
        assert_eq!(fs::read_to_string(&own).unwrap(), "the user's own");
        assert!(name.is_symlink());
        fs::remove_file(&name).unwrap();
    }
}

/// Where the file system has no lock another spyc may write at any moment, so
/// nothing is taken out of the file: no old thread, and no half line.
#[test]
fn with_no_lock_a_post_takes_nothing_out() {
    let place = Place::new();
    place.holds(1, &[line(1, NOW - 40 * DAY)]);
    let mut board = place.board();
    disk::with(Fault::NoLock, || post(&mut board, "one")).unwrap();
    assert_eq!(place.lines().len(), 3);
    let was = place.text();
    disk::with(Fault::NoLockCutAt(9), || post(&mut board, "lost")).unwrap_err();
    assert_eq!(place.text().len(), was.len() + 9);
    disk::with(Fault::NoLock, || post(&mut board, "two")).unwrap();
    assert_eq!(found(&place, NOW), [2, 3]);
}

/// Two spycs of one project, 200 posts each, on a board so full that it is
/// trimmed under them again and again, with a third that clears it: whoever was
/// answered has a number of its own, and no number is missing between the
/// oldest post left and the last.
#[test]
fn two_spycs_post_through_trims_and_a_clear() {
    const EACH: usize = 200;
    let place = Place::new();
    let long = "x".repeat(40 << 10);
    /// What `what` gives, asked again while another has the lock.
    fn again<T>(mut what: impl FnMut() -> Result<T, String>) -> T {
        loop {
            match what() {
                Ok(got) => return got,
                Err(why) => assert!(why.contains("locked"), "{why}"),
            }
        }
    }
    let mut given: Vec<u64> = std::thread::scope(|threads| {
        let (place, long) = (&place, &long);
        let spycs = [0, 1].map(|_| {
            threads.spawn(move || {
                let mut board = place.board();
                let mut one = || again(|| post(&mut board, long));
                (0..EACH).map(|_| one()).collect::<Vec<u64>>()
            })
        });
        let mut board = place.board();
        again(|| board.clear());
        let given = spycs.into_iter().flat_map(|t| t.join().unwrap());
        given.collect()
    });
    given.sort_unstable();
    let last = 2 * EACH as u64;
    assert_eq!(given, (1..=last).collect::<Vec<u64>>());
    assert_eq!(post(&mut place.board(), "the last"), Ok(last + 1));
    let left = found(&place, NOW);
    assert_eq!(left, (left[0]..=last + 1).collect::<Vec<u64>>());
    assert!(fs::metadata(place.path()).unwrap().len() <= CAP);
}

/// The thread, told of `writes` in order. Returns all it said.
fn told(dir: Option<PathBuf>, writes: impl IntoIterator<Item = Write>) -> Vec<Note> {
    let (tx, notes) = channel();
    let notes_to = WakingSender::new(tx, std::sync::Arc::new(|| {}));
    let writer = spawn(dir, Box::new(|| NOW), notes_to).unwrap();
    for write in writes {
        writer.send(write).unwrap();
    }
    drop(writer);
    notes.iter().collect()
}

/// A post for the thread, asked `ago`, and where its answer comes.
fn posting(whose: &Whose, ago: Duration) -> (Write, Receiver<Result<u64, String>>) {
    let (tx, answer) = channel();
    let mut posting = Posting::new(whose.clone(), a_post("hello"), move |said| {
        tx.send(said).unwrap();
    });
    posting.asked = posting.asked.checked_sub(ago).unwrap();
    (Write::Post(Box::new(posting)), answer)
}

/// A post gets the thread's time and its number, and the note of it is there
/// before the agent's answer.
#[test]
fn the_thread_notes_a_post_and_then_answers() {
    let place = Place::new();
    let whose = Whose::Home(place.home.clone());
    let (tx, notes) = channel();
    let writer = spawn(
        Some(place.dir.clone()),
        Box::new(|| NOW + 5),
        WakingSender::new(tx, std::sync::Arc::new(|| {})),
    )
    .unwrap();
    let (write, answer) = posting(&whose, Duration::ZERO);
    writer.send(write).unwrap();
    assert_eq!(answer.recv().unwrap(), Ok(1));
    let there: Vec<Note> = notes.try_iter().collect();
    let posted = Post {
        number: 1,
        at: NOW + 5,
        ..a_post("hello")
    };
    assert_eq!(
        there,
        [
            Note::Folder(place.dir),
            Note::Posted(whose, Box::new(posted))
        ]
    );
}

/// A folder that can't be made as the thread starts is told of once it can, so that
/// the watcher hears what other spycs post there.
#[test]
fn a_folder_made_later_is_told_of() {
    let place = Place::new();
    let whose = Whose::Home(place.home.clone());
    fs::remove_dir(&place.dir).unwrap();
    fs::write(&place.dir, "in its place").unwrap();
    let (tx, notes) = channel();
    let waking = WakingSender::new(tx, std::sync::Arc::new(|| {}));
    let writer = spawn(Some(place.dir.clone()), Box::new(|| NOW), waking).unwrap();
    let post = || {
        let (write, answer) = posting(&whose, Duration::ZERO);
        writer.send(write).unwrap();
        answer.recv().unwrap()
    };
    assert!(post().is_err());
    fs::remove_file(&place.dir).unwrap();
    assert_eq!(post(), Ok(1));
    drop(writer);
    let folders = notes.iter().filter(|note| matches!(note, Note::Folder(_)));
    let folders: Vec<Note> = folders.collect();
    assert_eq!(folders, [Note::Folder(place.dir)]);
}

/// An agent whose connection has all but given up is told so, and its post
/// isn't written after that.
#[test]
fn a_post_the_disk_kept_waiting_isnt_written() {
    let place = Place::new();
    let whose = Whose::Home(place.home.clone());
    let (write, answer) = posting(&whose, ANSWERED_WITHIN + Duration::from_secs(1));
    let notes = told(Some(place.dir.clone()), [write]);
    assert!(answer.recv().unwrap().unwrap_err().contains("too slow"));
    assert_eq!(notes, [Note::Folder(place.dir.clone())]);
    assert!(!place.path().exists());
}

/// With no state directory, and for a project with no home, posts are numbered
/// and no file is made.
#[test]
fn a_board_in_memory_makes_no_file() {
    let place = Place::new();
    let home = Whose::Home(place.home.clone());
    let none = Whose::Project(crate::project_id::ProjectId::new());
    for (dir, whose) in [(None, &home), (Some(place.dir.clone()), &none)] {
        let (one, first) = posting(whose, Duration::ZERO);
        let (two, second) = posting(whose, Duration::ZERO);
        let notes = told(dir, [one, two, Write::Clear(whose.clone())]);
        assert_eq!(first.recv().unwrap(), Ok(1));
        assert_eq!(second.recv().unwrap(), Ok(2));
        assert_eq!(notes.last(), Some(&Note::Cleared(whose.clone(), Ok(0))));
    }
    assert!(!place.path().exists());
}

/// The threads that a spyc which reads the file shows, by their posts.
fn threads(place: &Place) -> Vec<(u64, Vec<u64>)> {
    let Ok(Read::Whole(said)) = place.board().open(NOW) else {
        panic!("a board to read");
    };
    let (mut posts, whose) = (Posts::default(), Whose::Home(place.dir.clone()));
    posts.replace(&whose, said);
    let threads = posts.threads(&whose);
    let numbers = |t: &Thread<'_>| (t.root, t.posts.iter().map(|p| p.number).collect());
    threads.iter().map(numbers).collect()
}

/// What `x` takes out of the file is the thread that was shown: with a post in
/// it of a kind this spyc doesn't know, and where two posts have one number, as
/// two spycs may give on a disk with no lock.
#[test]
fn the_thread_shown_is_the_thread_taken_off() {
    let place = Place::new();
    let to = |post: u64, to: u64| {
        let mut line = line(post, NOW);
        line["answers"] = json!(to);
        line
    };
    let mut note = to(2, 1);
    note["kind"] = json!("note");
    place.holds(1, &[line(1, NOW), note, to(4, 2), line(5, NOW)]);
    assert_eq!(threads(&place), [(5, vec![5]), (1, vec![1, 4])]);
    place.board().take_off(1, 9, NOW).1.unwrap();
    assert_eq!(threads(&place), [(5, vec![5])]);
    assert!(!place.text().contains("note"), "the note went with it");

    let lines = [line(3, NOW), line(7, NOW), to(7, 3), to(8, 7)];
    place.holds(1, &lines);
    assert_eq!(threads(&place), [(7, vec![7, 8]), (3, vec![3, 7])]);
    place.board().take_off(3, 9, NOW).1.unwrap();
    assert_eq!(threads(&place), [(7, vec![7, 8])]);
}

/// What another spyc posted as `x` is refused, or fails, is said all the same.
#[test]
fn a_thread_that_stays_says_what_came() {
    let place = Place::new();
    let (mut here, mut there) = (place.board(), place.board());
    post(&mut here, "one").unwrap();
    assert_eq!(answer(&mut there, "two", 1), Ok(2));
    let (read, stays) = here.take_off(1, 1, NOW);
    assert!(stays.unwrap_err().contains("#2"));
    let Read::More(said) = read else {
        panic!("the answer: {read:?}");
    };
    assert_eq!(numbers(&said), [2]);
    assert_eq!(answer(&mut there, "three", 1), Ok(3));
    let (read, failed) = disk::with(Fault::NoNewFile, || here.take_off(1, 3, NOW));
    assert!(failed.is_err() && matches!(read, Read::More(_)), "{read:?}");
}

/// The threads that a spyc which reads the file shows, by their roots, each with
/// the number and the title of its posts.
fn titled(place: &Place) -> Vec<(u64, Vec<(u64, String)>)> {
    let Ok(Read::Whole(said)) = place.board().open(NOW) else {
        panic!("a board to read");
    };
    let (mut posts, whose) = (Posts::default(), Whose::Home(place.dir.clone()));
    posts.replace(&whose, said);
    let titled = |t: &Thread<'_>| {
        let posts = t.posts.iter().map(|p| (p.number, p.text.clone()));
        (t.root, posts.collect())
    };
    posts.threads(&whose).iter().map(titled).collect()
}

/// Where a later spyc's note and a post have one number, an answer to it is in
/// the thread of the one that is first in the file, on the screen too.
#[test]
fn an_answer_to_a_number_given_twice_is_in_one_thread() {
    let place = Place::new();
    let mut note = line(5, NOW);
    note["kind"] = json!("note");
    note["answers"] = json!(3);
    let mut answer = line(6, NOW);
    answer["answers"] = json!(5);
    place.holds(1, &[line(3, NOW), note, line(5, NOW), answer]);
    assert_eq!(threads(&place), [(3, vec![3, 6]), (5, vec![5])]);
    assert_eq!(place.board().take_off(5, 5, NOW).1, Ok(1));
    assert_eq!(threads(&place), [(3, vec![3, 6])]);
}

/// Whatever is in the file, `x` takes off the thread that was shown, all of it
/// and nothing else: numbers given twice, a later spyc's notes, answers to posts
/// that have gone, to themselves and to later ones.
#[test]
fn any_thread_shown_is_the_thread_taken_off() {
    let mut seed = 817_u64;
    let mut roll = move |sides: u64| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        (seed >> 33) % sides
    };
    let place = Place::new();
    for round in 0..400 {
        let lines: Vec<Value> = (0..4 + roll(6))
            .map(|n| {
                let number = 1 + roll(5);
                if roll(8) == 0 {
                    return json!({"go_on": number, "at": NOW});
                }
                let mut line = line(number, NOW);
                line["title"] = json!(format!("line {n}"));
                if roll(2) == 0 {
                    line["kind"] = json!("note");
                }
                if roll(3) > 0 {
                    line["answers"] = json!(1 + roll(7));
                }
                line
            })
            .collect();
        place.holds(1, &lines);
        let shown = titled(&place);
        for (root, posts) in &shown {
            place.holds(1, &lines);
            let newest = posts.last().unwrap().0;
            let gone = place.board().take_off(*root, newest, NOW).1;
            assert_eq!(gone, Ok(posts.len()), "{round}: #{root} of {lines:#?}");
            let mut left = shown.clone();
            left.retain(|(other, _)| other != root);
            assert_eq!(titled(&place), left, "{round}: #{root} of {lines:#?}");
        }
    }
}

/// A state folder that can't be written keeps every post, and says so.
#[test]
fn a_thread_in_a_folder_that_cant_be_written_stays() {
    use std::os::unix::fs::PermissionsExt as _;
    let place = Place::new();
    let mut board = place.board();
    post(&mut board, "one").unwrap();
    post(&mut board, "two").unwrap();
    let was = place.text();
    let mode = |mode| fs::set_permissions(&place.dir, fs::Permissions::from_mode(mode)).unwrap();
    mode(0o500);
    let (_, gone) = board.take_off(1, 1, NOW);
    let text = place.text();
    mode(0o700);
    let why = gone.unwrap_err();
    assert!(why.contains("can't be written"), "{why}");
    assert_eq!(text, was);
    assert_eq!(board.take_off(1, 1, NOW).1, Ok(1), "once it can be");
    assert_eq!(found(&place, NOW), [2]);
}

/// A file cut off at any byte, as a crash leaves one, with what a rewrite cut
/// off left beside it: `x` takes its thread and loses no other whole line.
#[test]
fn a_thread_is_taken_off_a_file_cut_anywhere() {
    let place = Place::new();
    let mut two = line(2, NOW);
    two["body"] = json!("a \u{6f22}\n\tb");
    let mut three = line(3, NOW);
    three["answers"] = json!(1);
    place.holds(1, &[line(1, NOW), two, three, line(4, NOW)]);
    let whole = fs::read(place.path()).unwrap();
    let head = whole.iter().position(|b| *b == b'\n').unwrap() + 1;
    let first = whole[head..].iter().position(|b| *b == b'\n').unwrap() + 1 + head;
    let name = place.path().file_name().unwrap().to_owned();
    let left = place
        .dir
        .join(format!(".{}.77.tmp", name.to_str().unwrap()));
    for cut in first..=whole.len() {
        fs::write(place.path(), &whole[..cut]).unwrap();
        fs::write(&left, &whole[..cut]).unwrap();
        let mut there = found(&place, NOW);
        let posts = there.len();
        there.retain(|n| [2, 4].contains(n));
        let gone = place.board().take_off(1, 4, NOW).1;
        assert_eq!(gone, Ok(posts - there.len()), "{cut}");
        assert_eq!(found(&place, NOW), there, "{cut}");
        assert!(!left.exists(), "{cut}");
        let next = post(&mut place.board(), "next").unwrap();
        there.push(next);
        assert_eq!(found(&place, NOW), there, "{cut}");
    }
}

/// While one spyc takes threads off, another posts: each post that was answered
/// is in the file, unless it was in a thread that went.
#[test]
fn a_thread_taken_off_loses_no_post_another_spyc_makes() {
    fn again<T>(mut what: impl FnMut() -> Result<T, String>) -> T {
        loop {
            match what() {
                Err(why) if why.contains("keeps the boards locked") => {}
                done => return done.unwrap(),
            }
        }
    }
    let place = Place::new();
    let (mut kept, mut answered) = (Vec::new(), 0);
    std::thread::scope(|s| {
        let posts = s.spawn(|| {
            let mut there = place.board();
            (0..150)
                .map(|n| again(|| post(&mut there, &format!("kept {n}"))))
                .collect::<Vec<u64>>()
        });
        let mut here = place.board();
        for _ in 0..50 {
            let root = again(|| post(&mut here, "to go"));
            let last = again(|| answer(&mut here, "to go too", root));
            answered += again(|| here.take_off(root, last, NOW).1);
        }
        kept = posts.join().unwrap();
    });
    assert_eq!(answered, 100, "both posts of each thread went");
    assert_eq!(found(&place, NOW), kept);
}

/// An older file, whose posts have no body, is one whose threads go too, and
/// a later spyc's is left as it is, with why.
#[test]
fn a_thread_goes_from_an_older_file_and_not_from_a_later() {
    let place = Place::new();
    place.holds(3, &[line(1, NOW), line(2, NOW)]);
    assert_eq!(titled(&place).len(), 2);
    assert_eq!(place.board().take_off(1, 1, NOW).1, Ok(1));
    assert_eq!(found(&place, NOW), [2]);
    let mut head = place.head(3);
    head["board"] = json!(FORM + 1);
    fs::write(place.path(), format!("{head}\n{}\n", line(2, NOW))).unwrap();
    let was = place.text();
    let why = place.board().take_off(2, 2, NOW).1.unwrap_err();
    assert!(why.contains("a newer spyc"), "{why}");
    assert_eq!(place.text(), was);
}

/// What the board shows as stopped is what the file refuses, or `+` would say
/// that a thread takes answers which takes none. So it is where spycs gave one
/// number twice, beside a line that lets a thread go on, a later spyc's note and
/// an answer to nobody.
#[test]
fn a_thread_shown_as_stopped_is_stopped_in_the_file() {
    use std::fmt::Write as _;
    let mut dice = 7_u64;
    let mut below = |most: u64| {
        dice = dice.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        (dice >> 33) % most
    };
    let mut stopped = 0;
    for round in 0..300 {
        let mut text = String::new();
        let mut last = 0;
        for n in 0..40 {
            let line = if last > 0 && below(12) == 0 {
                json!({"go_on": 1 + below(last), "at": NOW})
            } else {
                // One number in four is given again, to another answer: a thread
                // that such a post began would have no number of its own.
                let again = last > 1 && below(4) == 0;
                last += u64::from(!again);
                let kind = if below(10) == 0 { "note" } else { "progress" };
                let mut line = json!({"post": last, "at": NOW, "kind": kind,
                    "title": n.to_string(), "tab": "a", "agent": "claude", "place": "web:1"});
                if last > 1 && (again || below(8) != 0) {
                    line["answers"] = (1 + below(last - 1)).into();
                }
                line
            };
            writeln!(text, "{line}").unwrap();
        }
        let (mut posts, whose) = (Posts::default(), Whose::Home("/web".into()));
        posts.replace(&whose, super::lines::read(&text).said);
        for thread in posts.threads(&whose) {
            let root = thread.root;
            let in_file = super::lines::stands(&text, root) == super::lines::Stands::Stopped;
            assert_eq!(thread.stopped, in_file, "round {round}: #{root} of\n{text}");
            stopped += usize::from(in_file);
        }
    }
    assert!(stopped > 100, "premise: {stopped} stopped");
}

/// A thread whose first line can't be read any more is one thread still: the
/// user can let it go on.
#[test]
fn a_thread_without_its_first_post_can_go_on() {
    let place = Place::new();
    let mut line = json!({"post": 2, "at": NOW, "kind": "progress", "title": "x", "tab": "a",
        "agent": "claude", "place": "web:1", "answers": 1});
    let mut lines = Vec::new();
    for number in 2..8 {
        line["post"] = number.into();
        lines.push(line.clone());
    }
    place.holds(8, &lines);
    let mut board = place.board();
    assert!(
        answer(&mut board, "no", 2)
            .unwrap_err()
            .contains("6 answers")
    );
    board.go_on(1, NOW).1.unwrap();
    assert_eq!(answer(&mut board, "yes", 2), Ok(8));
}

/// Two spycs that post, answer, let threads go on and look, in any order, both
/// show the file: no thread has more than six answers after its last `+`, and each
/// shows as stopped what the file refuses. So it is on a disk with no lock.
#[test]
fn two_spycs_agree_on_which_threads_have_stopped() {
    struct Spyc {
        file: File,
        posts: Posts,
        whose: Whose,
    }
    impl Spyc {
        fn hears(&mut self, read: Read) {
            match read {
                Read::Same => {}
                Read::More(said) => self.posts.add(&self.whose, said),
                Read::Whole(said) => self.posts.replace(&self.whose, said),
            }
        }
        fn posts(&mut self, n: u64, answers: Option<u64>) {
            let mut post = Post {
                answers,
                ..a_post(&n.to_string())
            };
            let (others, written) = self.file.post(&mut post);
            self.hears(others);
            if let Ok(trimmed) = written {
                self.posts.add(&self.whose, vec![Said::Post(post)]);
                self.hears(trimmed);
            }
        }
        fn goes_on(&mut self, root: u64) -> bool {
            let (others, went) = self.file.go_on(root, NOW);
            self.hears(others);
            if went.is_ok() {
                self.posts
                    .add(&self.whose, vec![Said::GoOn { number: root }]);
            }
            went.is_ok()
        }
    }
    let round = |seed: u64| {
        let mut dice = seed;
        let mut below = |most: u64| {
            dice = dice.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (dice >> 33) % most
        };
        let place = Place::new();
        let spyc = || Spyc {
            file: place.board(),
            posts: Posts::default(),
            whose: Whose::Home(place.home.clone()),
        };
        let mut both = [spyc(), spyc()];
        both[0].posts(1_000, None);
        both[1].posts(1_001, None);
        let mut went = 0;
        for n in 0..60 {
            let own = &mut both[usize::from(below(2) == 0)];
            match below(8) {
                0 => {
                    let read = own.file.look().unwrap();
                    own.hears(read);
                }
                1 | 2 => went += usize::from(own.goes_on(1 + below(2))),
                _ => own.posts(n, Some(1 + below(2))),
            }
            let text = place.text();
            let (_, rest) = text.split_once('\n').unwrap();
            for own in &mut both {
                let read = own.file.look().unwrap();
                own.hears(read);
                for thread in own.posts.threads(&own.whose) {
                    let stands = super::lines::stands(rest, thread.root);
                    let stopped = stands == super::lines::Stands::Stopped;
                    assert_eq!(thread.stopped, stopped, "seed {seed}: {n}:\n{text}");
                }
                if below(3) == 0 {
                    break;
                }
            }
            let mut answers = std::collections::HashMap::<u64, usize>::new();
            for line in rest
                .lines()
                .map(|l| serde_json::from_str::<Value>(l).unwrap())
            {
                if let Some(root) = line["go_on"].as_u64() {
                    answers.insert(root, 0);
                } else if let Some(root) = line["answers"].as_u64() {
                    *answers.entry(root).or_default() += 1;
                }
            }
            assert!(answers.values().all(|n| *n <= 6), "seed {seed}:\n{text}");
        }
        went
    };
    let locked: usize = (1..20).map(round).sum();
    let unlocked: usize = disk::with(Fault::NoLock, || (20..40).map(round).sum());
    assert!(locked > 10 && unlocked > 10, "premise: {locked} {unlocked}");
}
