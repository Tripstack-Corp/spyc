//! What a host tells of its files: the form, its bounds and how it ends.

use super::*;

const SOON: Bounds = Bounds {
    beat: Duration::from_millis(5),
    wait: Duration::from_secs(600),
    entries: 1000,
    parts: 1000,
};

fn facts() -> Facts {
    Facts {
        mode: 0o100_644,
        inode: 7,
        links: 1,
        owner: "me".into(),
        group: "staff".into(),
        bytes: 3,
        blocks: 8,
        modified: 1_700_000_000,
        accessed: Some(-1),
        changed: 5,
        born: None,
        target: None,
        away: false,
    }
}

fn link_to(target: &str) -> Facts {
    Facts {
        target: Some(target.into()),
        ..facts()
    }
}

fn sizes_of(parts: Vec<Part>) -> Said {
    Said::Sizes(Box::new(Sizes {
        row: Ok(facts()),
        cut: Cut::Time,
        unreadable: 3,
        whole: false,
        parts,
    }))
}

fn part(parent: usize, name: &str, kind: PartKind) -> Part {
    let total = Usage {
        apparent: 5,
        disk: 6,
        files: 7,
    };
    Part {
        parent,
        name: name.into(),
        total,
        kind,
    }
}

const A_DIR: PartKind = PartKind::Dir {
    own: Usage {
        apparent: 1,
        disk: 2,
        files: 0,
    },
    more: 9,
};

/// An answer of the host's whole, with beats before it.
fn answer(said: &Said) -> Vec<u8> {
    let mut out = Vec::new();
    for text in [FORM, "so far 1", "so far 20"] {
        field(&mut out, text.as_bytes()).unwrap();
    }
    out.extend(written(said));
    out
}

fn answers() -> Vec<(Said, What, usize)> {
    let rows = vec![
        Ok(facts()),
        Err("No such file".into()),
        Ok(link_to("")),
        Ok(link_to("e a b")),
    ];
    let types = vec!["text file, 3B".into(), "end 1".into(), "so far 1".into()];
    let parts = vec![part(0, "", A_DIR), part(0, "a b", PartKind::File)];
    vec![
        (Said::Rows(rows), What::Rows, 4),
        (Said::Rows(Vec::new()), What::Rows, 0),
        (Said::Types(types), What::Types, 3),
        (sizes_of(parts), What::Sizes, 1),
    ]
}

#[test]
fn an_answer_reads_back_as_it_was_written() {
    for (said, what, count) in answers() {
        assert_eq!(read(&answer(&said), what, count), Ok(said));
    }
}

/// Wherever an answer is cut, it is none: never fewer rows or smaller sizes.
#[test]
fn an_answer_cut_anywhere_is_no_answer() {
    for (said, what, count) in answers() {
        let whole = answer(&said);
        for end in 0..whole.len() {
            let cut = read(&whole[..end], what, count);
            assert_eq!(cut, Err(NoAnswer::Unusable), "{said:?} cut at {end}");
        }
    }
}

#[test]
fn an_answer_that_lies_is_refused_whole() {
    let of = |what: What, fields: &[&str]| {
        let mut out = Vec::new();
        for text in std::iter::once(&FORM).chain(fields) {
            field(&mut out, text.as_bytes()).unwrap();
        }
        read(&out, what, 1).is_ok()
    };
    let row = "r 33188 1 1 1 1 1 1 1 - here";
    let sizes = [row, "me", "us", "", "all whole 0"];
    let tree = |parts: &[&str]| {
        let fields = [&["sizes"], &sizes[..], parts].concat();
        of(What::Sizes, &fields)
    };
    assert!(of(What::Rows, &["rows", row, "me", "us", "", "end 1"]));
    assert!(tree(&["d 0 1 1 1 1 1 0 a b", "end 1"]));
    for lie in [
        &["types", row, "me", "us", "", "end 1"][..],
        &["rows", row, "me", "us", "", "end 2"],
        &["rows", row, "me", "us", "", "end 1", "more"],
        &["rows", row, "me", "us", "there", "end 1"],
        &["rows", row, "me", "us", "end 1"],
        &["rows", row, "me", "us", "", row, "me", "us", "", "end 2"],
        &[
            "rows",
            "r 33188 1 1 1 1 1 1 1 - gone",
            "me",
            "us",
            "",
            "end 1",
        ],
        &[
            "rows",
            "r 33188 1 1 1 1 1 1 1 - here x",
            "me",
            "us",
            "",
            "end 1",
        ],
        &["rows", "r -1 1 1 1 1 1 1 1 - here", "me", "us", "", "end 1"],
        &["rows", "e", "end 1"],
        &["rows", "end 0"],
        &[],
    ] {
        assert!(!of(What::Rows, lie), "{lie:?}");
    }
    for lie in [
        &["d 0 1 1 1 1 1 0", "end 1"][..],
        &["f 0 1 1", "end 1"],
        &["x 0 1 1 1 a", "end 1"],
        &["d 0 1 1 1 1 1 0 a", "end 2"],
        &["d 0 1 1 1 1 1 0 a"],
    ] {
        assert!(!tree(lie), "{lie:?}");
    }
    assert_eq!(
        read(b"spyc-tells\0unasked\0", What::Rows, 1),
        Err(NoAnswer::Unasked)
    );
    let one = part(0, "a", PartKind::File);
    let flood = sizes_of(vec![one; MOST_PARTS + disk_tree::SHOWN + 2]);
    assert!(read(&answer(&flood), What::Sizes, 1).is_err());
}

/// Nothing a host says reaches the terminal as anything but text, and none of it
/// makes the table wider than its bound.
#[test]
fn what_a_host_says_is_escaped_and_cut() {
    let odd = "\u{1b}[2J\n\u{202e}";
    let mut lies = link_to(&odd.repeat(2000));
    lies.owner = odd.repeat(2000);
    lies.group = odd.into();
    let rows = vec![Ok(lies), Err(odd.repeat(2000))];
    let Ok(Said::Rows(rows)) = read(&answer(&Said::Rows(rows)), What::Rows, 2) else {
        panic!("it keeps the form");
    };
    let question = Question {
        what: What::Rows,
        folder: "/srv".into(),
        names: vec!["a\u{1b}[2J".into(), odd.into()],
    };
    let lines = lines("box", &question, rows);
    assert_eq!(lines.len(), 3, "{lines:?}");
    for line in &lines {
        assert!(!line.contains(|c: char| c.is_control()), "{line:?}");
        assert!(!line.contains('\u{202e}'), "{line:?}");
        assert!(line.width() < 3 * WIDEST, "{} wide", line.width());
    }
    let types = Said::Types(vec![odd.into()]);
    let read = read(&answer(&types), What::Types, 1);
    assert_eq!(read, Ok(Said::Types(vec![spyc_jar::clean::seen(odd)])));
}

/// Marks that combine take no column, and are cut all the same.
#[test]
fn text_of_no_width_is_cut_too() {
    let long = format!("a{}", "\u{301}".repeat(100_000));
    let mut lies = link_to(&long);
    lies.owner.clone_from(&long);
    let said = Said::Rows(vec![Ok(lies), Err(long.clone())]);
    let Ok(Said::Rows(rows)) = read(&answer(&said), What::Rows, 2) else {
        panic!("it keeps the form");
    };
    let facts = rows[0].as_ref().unwrap();
    assert_eq!(facts.owner.chars().count(), OWNER);
    assert_eq!(facts.target.as_ref().unwrap().chars().count(), WIDEST);
    assert_eq!(rows[1].as_ref().unwrap_err().chars().count(), WIDEST);
    let said = sizes_of(vec![part(0, "", A_DIR), part(0, &long, PartKind::File)]);
    let Ok(Said::Sizes(sizes)) = read(&answer(&said), What::Sizes, 1) else {
        panic!("it keeps the form");
    };
    assert_eq!(sizes.parts[1].name.chars().count(), WIDEST);
}

/// The names go as they are, whatever a start-up file read of the lines before, and
/// a question that came in part is none.
#[test]
fn a_question_comes_as_it_was_asked() {
    let odd: [&[u8]; 4] = [b"a b", b"two\nlines", b"\xff\xfe", b"end 1"];
    let name = |bytes: &&[u8]| std::os::unix::ffi::OsStringExt::from_vec(bytes.to_vec());
    let asked = Question {
        what: What::Types,
        folder: "/srv/$(x)".into(),
        names: odd.iter().map(name).collect(),
    };
    let whole = input(&asked, "a-mark");
    let came = |text: &str| {
        let mut lines = text.lines();
        assert!(lines.any(|line| line == "a-mark"), "premise");
        asked_in(What::Types, lines)
    };
    assert_eq!(came(&whole), Some(asked));
    let cut = whole.trim_end().rfind('\n').unwrap();
    assert_eq!(came(&whole[..cut]), None);
}

/// The most parts of the longest names fit in what is read of an answer.
#[test]
fn the_longest_part_fits() {
    let mut one = part(usize::MAX, &"\u{fffd}".repeat(255), A_DIR);
    let most = Usage {
        apparent: u64::MAX,
        disk: u64::MAX,
        files: u64::MAX,
    };
    one.total = most;
    one.kind = PartKind::Dir {
        own: most,
        more: u64::MAX,
    };
    let each = written(&sizes_of(vec![one])).len() - written(&sizes_of(Vec::new())).len();
    assert!(each as u64 <= PART, "{each}");
}

/// Its `ssh` gone, the program there can't write, and ends, whatever the disk is at.
#[test]
fn a_program_nobody_reads_ends_by_itself() {
    struct Gone(usize);
    impl Write for Gone {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 = self
                .0
                .checked_sub(1)
                .ok_or(std::io::ErrorKind::BrokenPipe)?;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    // A look at the disk that never ends: nothing is sent.
    let (_never, rx) = channel::<()>();
    let ended = beats(&rx, SOON, &|| 0, &mut Gone(6));
    assert!(ended.is_err(), "{ended:?}");
}

/// It says how far it is until it has its answer, or until its time is up.
#[test]
fn a_look_says_how_far_it_is_and_ends_when_its_time_is_up() {
    let (tx, rx) = channel();
    let asked = AtomicU64::new(0);
    let so_far = || {
        let beat = asked.fetch_add(1, Ordering::Relaxed);
        if beat == 2 {
            tx.send("told").unwrap();
        }
        beat
    };
    let mut out = Vec::new();
    let said = beats(&rx, SOON, &so_far, &mut out).unwrap();
    assert_eq!(said, Some("told"));
    assert_eq!(out, b"so far 0\0so far 1\0so far 2\0");

    let now = Bounds {
        wait: Duration::ZERO,
        ..SOON
    };
    let said = beats(&rx, now, &|| 0, &mut Vec::new()).unwrap();
    assert_eq!(said, None);
}

/// Of what has come, the last word on how far it is counts, if it came whole.
#[test]
fn the_last_beat_is_heard() {
    let mut file = tempfile::tempfile().unwrap();
    let mut heard = |more: &[u8]| {
        file.write_all(more).unwrap();
        last_beat(&file, file.metadata().unwrap().len())
    };
    assert_eq!(heard(&answer(&Said::Types(Vec::new()))), None);
    assert_eq!(heard(b"so far 1234\0"), Some(1234));
    assert_eq!(heard(b"so far 9"), None, "half a beat");
}

/// The sizes are those counted here, and a count that is cut says so.
#[test]
fn a_folder_is_counted_up_to_its_bounds() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(tmp.path().join("r/sub")).unwrap();
    for n in 0..40 {
        std::fs::write(tmp.path().join(format!("r/sub/{n}")), "x").unwrap();
    }
    let count = |bounds: Bounds| {
        let question = Question {
            what: What::Sizes,
            folder: tmp.path().into(),
            names: vec!["r".into()],
        };
        let said = look(question, bounds, &mut std::io::sink()).unwrap();
        let read = read(&answer(&said), What::Sizes, 1).unwrap();
        let Said::Sizes(sizes) = read else {
            panic!("{read:?}");
        };
        let tree = DiskTree::of_parts("r".into(), 0, sizes.parts.clone()).unwrap();
        (sizes, tree.total())
    };
    let here = Mutex::new(DiskTree::new(tmp.path().join("r"), "r".into()));
    disk_tree::scan(&tmp.path().join("r"), &here, || true);
    let (all, total) = count(SOON);
    assert_eq!(total, here.lock().unwrap().total());
    assert_eq!((all.cut, all.whole), (Cut::No, true));
    assert_eq!(all.notes(), [] as [String; 0]);

    let few = Bounds {
        entries: 10,
        ..SOON
    };
    let (some, total) = count(few);
    assert_eq!(some.cut, Cut::Entries);
    assert!(total.files <= 10, "{total:?}");
    assert_eq!(some.notes().len(), 1);

    let short = Bounds { parts: 1, ..SOON };
    let (part, total) = count(short);
    assert!(!part.whole);
    assert_eq!(total, all.parts[0].total, "the sums are of all of it");
    assert_eq!(part.notes().len(), 1);
}

/// Bytes of a real answer changed at random, and numbers as large as they go, are
/// an answer or none: what is one lays out, and nothing panics.
#[test]
fn a_broken_answer_is_none_or_lays_out() {
    let mut seed = 0x2545_f491_4f6c_dd1d_u64;
    let mut any = |below: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        usize::try_from(seed % below as u64).unwrap()
    };
    let large = ["18446744073709551615", "9223372036854775807", "0", "-1"];
    let odd = [
        &b"\0"[..],
        b" ",
        b"\x1b[2J",
        "\u{202e}".as_bytes(),
        b"\xff",
        b"d 0 ",
        b"f 1 ",
    ];
    let mut kept = 0;
    for (said, what, count) in answers() {
        let whole = answer(&said);
        for _ in 0..20_000 {
            let mut bytes = whole.clone();
            for _ in 0..=any(3) {
                let at = any(bytes.len());
                if any(2) == 0 {
                    // A whole number is changed, so the form often stays.
                    let is = |b: &u8| b.is_ascii_digit();
                    let end = at + bytes[at..].iter().take_while(|b| is(b)).count();
                    let start = at - bytes[..at].iter().rev().take_while(|b| is(b)).count();
                    bytes.splice(start..end, large[any(large.len())].bytes());
                } else {
                    bytes.splice(at..=at, odd[any(odd.len())].iter().copied());
                }
            }
            let Ok(said) = read(&bytes, what, count) else {
                continue;
            };
            kept += 1;
            let question = Question {
                what,
                folder: "/srv".into(),
                names: vec!["n".into(); count],
            };
            let shown = match said {
                Said::Rows(rows) => lines("box", &question, rows),
                Said::Types(types) => types,
                Said::Sizes(sizes) => {
                    let notes = sizes.notes();
                    let mut shown = lines("box", &question, vec![sizes.row]);
                    shown.extend(notes);
                    if let Some(tree) =
                        DiskTree::of_parts("r".into(), sizes.unreadable, sizes.parts)
                    {
                        let mut folds = disk_tree::Folds::new(2);
                        folds.open_all();
                        let theme = crate::ui::theme::Theme::default();
                        let rows = crate::ui::disk_tree::render(&[], &tree.rows(&folds), &theme);
                        shown.extend(rows.iter().map(ToString::to_string));
                        let (total, unread) = (tree.total(), tree.unreadable);
                        shown.push(crate::ui::disk_tree::title("r", total, unread, None, true));
                    }
                    shown
                }
            };
            for line in shown {
                let shows = |c: char| !c.is_control() && c != '\u{202e}';
                assert!(line.chars().all(shows), "{line:?}");
            }
        }
    }
    assert!(kept > 1000, "premise: many keep the form, {kept} did");
}

/// What a host has in name only is missing there, not here, and to open it has
/// the host fetch it: `:filetype` and `L` say so.
#[test]
fn what_a_host_has_in_name_only_is_said_to_be_missing_there() {
    use crate::fs::not_here::stand_in::NotHere;
    let tmp = tempfile::tempdir().unwrap();
    let paths = ["a.txt", "d"].map(|name| tmp.path().join(name));
    std::fs::write(&paths[0], "x".repeat(2048)).unwrap();
    std::fs::create_dir(&paths[1]).unwrap();
    let _away = paths.each_ref().map(|path| NotHere::of(path));
    let question = |what| Question {
        what,
        folder: tmp.path().to_path_buf(),
        names: vec!["a.txt".into(), "d".into()],
    };
    let size = crate::fs::ops::format_size(2048);
    let types = look(question(What::Types), SOON, &mut Vec::new()).unwrap();
    let want = [
        format!("not on that Mac: opening it has the host fetch {size}"),
        "directory, not on that Mac: opening it has the host fetch its names".into(),
    ];
    assert_eq!(types, Said::Types(want.into()));
    let asked = question(What::Rows);
    let Said::Rows(rows) = look(asked.clone(), SOON, &mut Vec::new()).unwrap() else {
        panic!("rows were asked for");
    };
    let long = lines("box", &asked, rows).join("\n");
    for shown in ["a.txt (not on that Mac)", "d/ (not on that Mac)"] {
        assert!(long.contains(shown), "{long}");
    }
}
