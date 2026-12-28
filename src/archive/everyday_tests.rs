//! Archives that ordinary programs make every day: they open, they list what is
//! in them, they are writable, and a write leaves what the user didn't touch as
//! it was.
//!
//! The fixtures are what GNU tar 1.35 and bsdtar 3.8 wrote (`tar -b1`, the owner 0):
//! `dot` from `tar cf x.tar .`, `label` with `-V`, `v7` in that format, and `1965` and
//! `9999` of a file with a date in that year. What spyc writes is read by the small
//! readers here, which share nothing with the crates it uses.

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, SystemTime};

use super::carried_tests::{
    TARS, add_a_file, entry, file, find, gzip, header, listed, packed, pax, stored, tar_of,
    unpacked, written_with,
};
use super::journal::StagedStats;
use super::{ArchiveFormat, Journal, listing, read, scan};

const GNU_DOT: &[u8] = include_bytes!("fixtures/gnu-dot.tar");
const BSD_DOT: &[u8] = include_bytes!("fixtures/bsd-dot.tar");
const BSD_DOT_ZIP: &[u8] = include_bytes!("fixtures/bsd-dot.zip");
const GNU_LABEL: &[u8] = include_bytes!("fixtures/gnu-label.tar");
const PAX_LABEL: &[u8] = include_bytes!("fixtures/pax-label.tar");
const GNU_V7: &[u8] = include_bytes!("fixtures/gnu-v7.tar");
const BSD_V7: &[u8] = include_bytes!("fixtures/bsd-v7.tar");

/// A member of a tar as its blocks have it.
#[derive(Debug, PartialEq, Eq)]
struct Member {
    name: String,
    kind: u8,
    link: String,
    data: Vec<u8>,
}

fn text(field: &[u8]) -> String {
    let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    String::from_utf8(field[..end].to_vec()).unwrap()
}

/// Every header of the tar, one of another's long name joined to that one.
fn members(tar: &[u8]) -> Vec<Member> {
    let (mut out, mut at) = (Vec::new(), 0);
    let (mut long, mut long_link) = (None, None);
    while tar[at..at + 512].iter().any(|&b| b != 0) {
        let h = &tar[at..at + 512];
        let size = text(&h[124..136]);
        let size = usize::from_str_radix(size.trim(), 8).unwrap_or(0);
        let data = tar[at + 512..at + 512 + size].to_vec();
        at += 512 + size.next_multiple_of(512);
        match h[156] {
            b'L' => long = Some(text(&data)),
            b'K' => long_link = Some(text(&data)),
            kind => out.push(Member {
                name: long.take().unwrap_or_else(|| text(&h[..100])),
                kind,
                link: long_link.take().unwrap_or_else(|| text(&h[157..257])),
                data,
            }),
        }
    }
    out
}

fn names(tar: &[u8]) -> Vec<String> {
    members(tar).into_iter().map(|m| m.name).collect()
}

/// The names in the zip's directory, and those of its local headers in the order
/// they are in the file.
fn zip_names(zip: &[u8]) -> [Vec<String>; 2] {
    let u16_at = |at: usize| usize::from(u16::from_le_bytes([zip[at], zip[at + 1]]));
    let name = |at: usize, len: usize| String::from_utf8(zip[at..at + len].to_vec()).unwrap();
    let all = |sign: &[u8], len_at: usize, head: usize| {
        let (mut out, mut at) = (Vec::new(), 0);
        while let Some(found) = find(zip, sign, at) {
            out.push(name(found + head, u16_at(found + len_at)));
            at = found + 4;
        }
        out
    };
    [all(b"PK\x01\x02", 28, 46), all(b"PK\x03\x04", 26, 30)]
}

/// What spyc lists of the archive `bytes`, whose name is `name`. It is writable, with
/// nothing odd in it.
fn rows(name: &str, bytes: &[u8]) -> Vec<String> {
    let tmp = tempfile::tempdir().unwrap();
    let archive = tmp.path().join(name);
    std::fs::write(&archive, bytes).unwrap();
    let indexed = listed(&archive, &tmp.path().join("staging")).unwrap();
    let may = scan::assess(&indexed.facts, indexed.index.format);
    assert_eq!(may.reason(), None, "{name}");
    let odd = scan::warnings(&indexed.facts, &indexed.index);
    assert_eq!(odd, [""; 0], "{name}");
    let entries = indexed.index.entries.iter();
    entries.map(|e| e.inner.clone()).collect()
}

fn replace(journal: &mut Journal, staging: &Path, name: &str) {
    std::fs::create_dir_all(staging.join(name).parent().unwrap()).unwrap();
    std::fs::write(staging.join(name), b"changed").unwrap();
    journal.replace(name);
}

// --- 1. `tar cf x.tar .` ---

#[test]
fn a_tar_of_the_current_folder_opens_and_is_written() {
    for whole in [GNU_DOT, BSD_DOT] {
        // Its members, before the zeros that end it.
        let kept = &whole[..3072];
        for format in TARS {
            let (name, bytes) = packed(whole, format);
            assert_eq!(rows(name, &bytes), ["a.txt", "d", "d/b.txt"], "{name}");
            let now = written_with(name, &bytes, add_a_file).unwrap();
            let now = unpacked(&now, format);
            assert!(now.starts_with(kept), "{name}: a member isn't as it was");
            let with_it = ["./", "./a.txt", "./d/", "./d/b.txt", "./added.txt"];
            assert_eq!(names(&now), with_it, "{name}");
        }
    }
}

/// A changed, renamed or new member is named the way the others are, however
/// long its name.
#[test]
fn members_of_a_tar_of_the_current_folder_are_named_alike() {
    let long = "n".repeat(150);
    for format in TARS {
        let (name, bytes) = packed(GNU_DOT, format);
        let now = written_with(name, &bytes, |journal, staging| {
            replace(journal, staging, "a.txt");
            journal.rename("d", "e");
            journal.rename("e/b.txt", format!("e/{long}"));
            std::fs::write(staging.join(&long), b"new").unwrap();
            journal.add(&*long);
            std::os::unix::fs::symlink("a.txt", staging.join("link")).unwrap();
            journal.add("link");
        })
        .unwrap();
        let now = members(&unpacked(&now, format));
        let member = |name: &str, kind, link: &str, data: &[u8]| Member {
            name: name.into(),
            kind,
            link: link.into(),
            data: data.to_vec(),
        };
        let expected = [
            member("./", b'5', "", b""),
            member("./a.txt", b'0', "", b"changed"),
            member("./e/", b'5', "", b""),
            member(&format!("./e/{long}"), b'0', "", b"beta\n"),
            member(&format!("./{long}"), b'0', "", b"new"),
            member("./link", b'2', "a.txt", b""),
        ];
        assert_eq!(now, expected, "{name}");
    }
}

/// A name or a link's target fills its field at 100 bytes, and is whole past that.
#[test]
fn a_name_and_a_target_are_whole_at_every_length_about_their_fields() {
    for len in [99, 100, 101, 150] {
        let (name, to) = ("n".repeat(len), "t".repeat(len));
        let kept = [
            entry("././@LongLink", b'K', format!("{to}\0").as_bytes()),
            entry("old", b'2', b""),
        ];
        let whole = tar_of(&[file("a.txt", b"alpha"), kept.concat()]);
        for format in TARS {
            let (archive, bytes) = packed(&whole, format);
            let now = written_with(archive, &bytes, |journal, staging| {
                journal.rename("a.txt", &*name);
                journal.rename("old", "renamed");
                std::os::unix::fs::symlink(&to, staging.join("new")).unwrap();
                journal.add("new");
            })
            .unwrap();
            let now = members(&unpacked(&now, format));
            let found: Vec<_> = now.iter().map(|m| (&*m.name, &*m.link)).collect();
            let expected = [(&*name, ""), ("renamed", &*to), ("new", &*to)];
            assert_eq!(found, expected, "{archive}, {len} bytes");
        }
    }
}

/// Members beside others without the `./` get none.
#[test]
fn a_tar_with_only_some_names_from_the_current_folder_gets_plain_ones() {
    let mixed = tar_of(&[file("./a.txt", b"alpha"), file("b.txt", b"beta")]);
    let now = written_with("pkg.tar", &mixed, |journal, staging| {
        add_a_file(journal, staging);
        journal.rename("a.txt", "z.txt");
    })
    .unwrap();
    assert_eq!(names(&now), ["./z.txt", "b.txt", "added.txt"]);
}

/// `bsdtar --format zip` names them so too.
#[test]
fn a_zip_of_the_current_folder_opens_and_is_written() {
    assert_eq!(rows("pkg.zip", BSD_DOT_ZIP), ["a.txt", "d", "d/b.txt"]);
    let was = zip_names(BSD_DOT_ZIP);
    assert_eq!(was[0], ["./", "./a.txt", "./d/", "./d/b.txt"]);
    let now = written_with("pkg.zip", BSD_DOT_ZIP, |journal, staging| {
        add_a_file(journal, staging);
        journal.rename("d", "e");
    })
    .unwrap();
    let with_it = ["./", "./a.txt", "./e/", "./e/b.txt", "./added.txt"];
    assert_eq!(zip_names(&now), [with_it, with_it]);
}

/// The folder itself counts as a member of those that `max_entries` allows.
#[test]
fn members_that_are_not_listed_count_towards_the_cap() {
    let dots = tar_of(&[entry("./", b'5', b"").repeat(50)]);
    let why = written_with("pkg.tar", &dots, add_a_file).unwrap_err();
    assert!(why.contains("lists only part"), "{why}");
}

// --- 2. a volume label ---

#[test]
fn a_volume_label_is_carried_across_and_not_listed() {
    // GNU's own, with its size left blank; a pax header's; and one with a size.
    let sized = tar_of(&[entry("label", b'V', b""), file("a.txt", b"alpha")]);
    for (what, whole, to, listed) in [
        ("GNU's", GNU_LABEL, 3072, &["a.txt", "d", "d/b.txt"][..]),
        ("a pax header's", PAX_LABEL, 3072, &["a.txt"][..]),
        ("with a size", &sized, 1536, &["a.txt"][..]),
    ] {
        for format in TARS {
            let (name, bytes) = packed(whole, format);
            assert_eq!(rows(name, &bytes), listed, "{what}: {name}");
            let now = written_with(name, &bytes, add_a_file).unwrap();
            let now = unpacked(&now, format);
            assert!(now.starts_with(&whole[..to]), "{what}: {name}");
            assert_eq!(names(&now).last().unwrap(), "added.txt", "{what}: {name}");
        }
    }
}

/// A label with a damaged header is damaged.
#[test]
fn a_damaged_volume_label_is_not_taken_for_one() {
    let mut whole = GNU_LABEL.to_vec();
    whole[3] ^= 1;
    let why = written_with("pkg.tar", &whole, add_a_file).unwrap_err();
    assert!(why.contains("damaged"), "{why}");
}

// --- 3. dates ---

/// The time spyc has for the first member of the tar `bytes`, in seconds. It is
/// listed and sorted by it on the way.
fn first_time(what: &str, bytes: &[u8]) -> Option<i64> {
    let mut times = TARS.map(|format| {
        let (name, bytes) = packed(bytes, format);
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join(name);
        std::fs::write(&archive, bytes).unwrap();
        let indexed = listed(&archive, &tmp.path().join("staging")).unwrap();
        let mut rows =
            listing::listing_for(&indexed.index, &Journal::default(), &StagedStats::new(), "");
        rows.sort(crate::fs::listing::SortMode::Mtime, false);
        assert_eq!(rows.entries[0].display_name(), "a.txt", "{what}: {name}");
        let time = indexed.index.entries[0].mtime?;
        Some(match time.duration_since(SystemTime::UNIX_EPOCH) {
            Ok(after) => i64::try_from(after.as_secs()).unwrap(),
            Err(before) => 0i64
                .checked_sub_unsigned(before.duration().as_secs())
                .unwrap(),
        })
    });
    assert!(times.iter().all(|t| *t == times[0]), "{what}: {times:?}");
    times[0].take()
}

#[test]
fn a_date_in_a_tar_is_shown_however_far_it_is() {
    for (what, bytes, time) in [
        (
            "GNU tar, 1965",
            &include_bytes!("fixtures/gnu-1965.tar")[..],
            -152_391_233,
        ),
        (
            "GNU tar's pax, 1965",
            include_bytes!("fixtures/gnupax-1965.tar"),
            -152_391_233,
        ),
        (
            "bsdtar, 1965",
            include_bytes!("fixtures/bsd-1965.tar"),
            -152_391_233,
        ),
        (
            "GNU tar, 9999",
            include_bytes!("fixtures/gnu-9999.tar"),
            253_376_139_967,
        ),
        (
            "bsdtar, 9999",
            include_bytes!("fixtures/bsd-9999.tar"),
            253_376_139_967,
        ),
    ] {
        assert_eq!(first_time(what, bytes), Some(time), "{what}");
    }
}

#[test]
fn no_date_in_a_tar_stops_spyc() {
    let far = [&[0x80, 0, 0, 0, 0x7f][..], &[0xff; 7]].concat();
    let fields: [&[u8]; 9] = [
        &[0xff; 12],
        &[&[0x80][..], &[0xff; 11]].concat(),
        &[&[0xff][..], &[0; 11]].concat(),
        &[&[0x80, 0, 0, 0, 0x80][..], &[0; 7]].concat(),
        &far,
        b"77777777777\0",
        b"-0000000001\0",
        b"not a date \0",
        &[0; 12],
    ];
    for field in fields {
        let mut h = header(b"a.txt", b'0', 5);
        h.as_old_mut().mtime.copy_from_slice(field);
        h.set_cksum();
        first_time(&format!("{field:x?}"), &tar_of(&[stored(&h, b"alpha")]));
    }
    let nines = "9".repeat(400);
    for told in [
        "-1",
        "-0.5",
        "1e30",
        "nan",
        "inf",
        "",
        " ",
        ".",
        "-",
        "9223372036854775807",
        "-9223372036854775808",
        "9223372036854775808.5",
        &nines,
    ] {
        let member = [pax(&[("mtime", told)]), file("a.txt", b"alpha")].concat();
        first_time(told, &tar_of(&[member]));
    }
    // One no program can mean is blank, not the header's.
    let member = [pax(&[("mtime", "soon")]), file("a.txt", b"alpha")].concat();
    assert_eq!(first_time("soon", &tar_of(&[member])), None);
}

/// A new file from before 1970 has that date in the tar, as GNU tar writes it.
#[test]
fn a_file_from_before_1970_is_written_with_its_date() {
    let was = tar_of(&[file("b.txt", b"beta")]);
    let now = written_with("pkg.tar", &was, |journal, staging| {
        add_a_file(journal, staging);
        let added = std::fs::File::options()
            .write(true)
            .open(staging.join("added.txt"));
        let before = SystemTime::UNIX_EPOCH - Duration::from_secs(152_391_233);
        added.unwrap().set_modified(before).unwrap();
    })
    .unwrap();
    let at = find(&now, b"added.txt", 0).unwrap();
    let field = [&[0xff; 8][..], &(-152_391_233i32).to_be_bytes()].concat();
    assert_eq!(now[at + 136..at + 148], field);
}

// --- 4. the v7 format ---

/// It has no kind for a folder: a name that ends in `/` is one.
#[test]
fn a_renamed_folder_of_a_v7_tar_is_still_one() {
    for whole in [GNU_V7, BSD_V7] {
        for format in TARS {
            let (name, bytes) = packed(whole, format);
            let tmp = tempfile::tempdir().unwrap();
            let archive = tmp.path().join(name);
            std::fs::write(&archive, &bytes).unwrap();
            let indexed = listed(&archive, &tmp.path().join("staging")).unwrap();
            assert!(indexed.index.is_dir("d"), "{name}: listed as a file");
            let now = written_with(name, &bytes, |journal, _| journal.rename("d", "e")).unwrap();
            let now = unpacked(&now, format);
            assert_eq!(names(&now), ["a.txt", "e/", "e/b.txt"], "{name}");
        }
    }

    // A cut name has no `/`, and Python doesn't look at the whole one.
    let long = "e".repeat(150);
    let now = written_with("pkg.tar", BSD_V7, |journal, _| journal.rename("d", &long)).unwrap();
    let now = members(&now);
    assert_eq!((&now[1].name, now[1].kind), (&format!("{long}/"), b'5'));
}

// --- 5. zeros after a gzip ---

#[test]
fn zeros_after_a_gzip_are_filling() {
    let whole = tar_of(&[file("a.txt", b"alpha"), file("b.txt", b"beta")]);
    let parts = [gzip(&whole[..700]), gzip(&whole[700..])].concat();
    for (what, packed) in [("one part", gzip(&whole)), ("two parts", parts)] {
        for zeros in [1, 511, 100_000] {
            let filled = [&*packed, &[0].repeat(zeros)].concat();
            let what = format!("{what}, {zeros} zeros");
            assert_eq!(rows("pkg.tar.gz", &filled), ["a.txt", "b.txt"], "{what}");
            let now = written_with("pkg.tar.gz", &filled, add_a_file).unwrap();
            let now = unpacked(&now, ArchiveFormat::TarGz);
            assert_eq!(names(&now), ["a.txt", "b.txt", "added.txt"], "{what}");
        }
        // More than filling is data still, a whole second gzip too.
        for after in [&b"x"[..], &gzip(b"more")] {
            let more = [&*packed, &[0; 512], after].concat();
            let why = written_with("pkg.tar.gz", &more, add_a_file).unwrap_err();
            assert!(why.contains("no member"), "{what}: {why}");
        }
    }
}

// --- 6. a newline after a zip ---

/// The zip without the zeros bsdtar filled it with. The end of one without a
/// comment is 22 bytes.
fn unfilled() -> &'static [u8] {
    &BSD_DOT_ZIP[..find(BSD_DOT_ZIP, b"PK\x05\x06", 0).unwrap() + 22]
}

#[test]
fn one_newline_after_a_zip_is_carried_across() {
    let after = |more: &[u8]| [unfilled(), more].concat();
    assert_eq!(rows("pkg.zip", &after(b"\n")), ["a.txt", "d", "d/b.txt"]);
    let now = written_with("pkg.zip", &after(b"\n"), add_a_file).unwrap();
    let end = now.len() - 23;
    assert_eq!(now[end..end + 4], *b"PK\x05\x06");
    assert_eq!(now[end + 20..], *b"\0\0\n");
    for more in [&b"\n\n"[..], b" ", b"\nx", b"\n\0"] {
        let why = written_with("pkg.zip", &after(more), add_a_file).unwrap_err();
        assert!(why.contains("no member"), "{more:?}: {why}");
    }
}

// --- 7. a changed member's place ---

#[test]
fn a_changed_member_keeps_its_place() {
    let whole = tar_of(&["c.txt", "a.txt", "b.txt"].map(|name| file(name, b"text")));
    let change = |journal: &mut Journal, staging: &Path| {
        replace(journal, staging, "a.txt");
        replace(journal, staging, "c.txt");
        journal.rename("c.txt", "z.txt");
        add_a_file(journal, staging);
    };
    for format in TARS {
        let (name, bytes) = packed(&whole, format);
        let now = written_with(name, &bytes, change).unwrap();
        let now = members(&unpacked(&now, format));
        let found: Vec<_> = now.iter().map(|m| (&*m.name, &*m.data)).collect();
        let expected: [(&str, &[u8]); 4] = [
            ("z.txt", b"changed"),
            ("a.txt", b"changed"),
            ("b.txt", b"text"),
            ("added.txt", b"added"),
        ];
        assert_eq!(found, expected, "{name}");
    }
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for name in ["c.txt", "a.txt", "b.txt"] {
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file(name, options).unwrap();
    }
    let zip = zip.finish().unwrap().into_inner();
    let now = written_with("pkg.jar", &zip, change).unwrap();
    let expected = ["z.txt", "a.txt", "b.txt", "added.txt"];
    assert_eq!(zip_names(&now), [expected, expected]);
}

/// A small changed member is written another way than a large one: each is whole, in
/// its place, between members carried across.
#[test]
fn changed_members_of_a_zip_are_whole_whatever_their_size() {
    use std::io::{Cursor, Read as _, Write as _};
    let large: Vec<u8> = (0..400_000_u32).flat_map(u32::to_le_bytes).collect();
    let all = [
        "kept1", "large", "small", "kept2", "empty", "large2", "kept3",
    ];
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for name in all {
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file(name, options).unwrap();
        zip.write_all(name.as_bytes()).unwrap();
    }
    let zip = zip.finish().unwrap().into_inner();
    let now = written_with("pkg.zip", &zip, |journal, staging| {
        for (name, data) in [
            ("large", &*large),
            ("small", b"changed"),
            ("empty", b""),
            ("large2", &large),
        ] {
            std::fs::write(staging.join(name), data).unwrap();
            journal.replace(name);
        }
        add_a_file(journal, staging);
    })
    .unwrap();
    let names = [&all[..], &["added.txt"]].concat();
    assert_eq!(zip_names(&now)[0], names);
    let mut read = zip::ZipArchive::new(Cursor::new(&now)).unwrap();
    for name in names {
        let mut data = Vec::new();
        read.by_name(name).unwrap().read_to_end(&mut data).unwrap();
        let expected = match name {
            "large" | "large2" => &*large,
            "small" => b"changed",
            "empty" => b"",
            "added.txt" => b"added",
            kept => kept.as_bytes(),
        };
        assert!(data == expected, "{name}: {} bytes", data.len());
    }
}

#[test]
fn a_gzips_own_name_and_time_are_kept() {
    use std::io::Write as _;
    let mut gz = flate2::GzBuilder::new()
        .filename("pkg.tar")
        .mtime(1_700_000_000)
        .write(Vec::new(), flate2::Compression::default());
    gz.write_all(GNU_DOT).unwrap();
    let now = written_with("pkg.tar.gz", &gz.finish().unwrap(), add_a_file).unwrap();
    assert_eq!(now[3], 8, "it has a name and nothing else");
    assert_eq!(now[4..8], 1_700_000_000u32.to_le_bytes());
    assert_eq!(now[10..18], *b"pkg.tar\0");
}

/// `bgzip` gives the length of each part in its header (the field `BC`), and a reader
/// that goes by it would stop inside the part a write makes, or read past it.
#[test]
fn a_written_gzip_says_nothing_of_the_old_ones_length() {
    use std::io::Write as _;
    let mut gz = flate2::GzBuilder::new()
        .filename("pkg.tar")
        .extra(&b"BC\x02\0\x34\x12"[..])
        .write(Vec::new(), flate2::Compression::default());
    gz.write_all(GNU_DOT).unwrap();
    let was = gz.finish().unwrap();
    assert_eq!(was[3], 4 | 8, "premise: it has an extra field and a name");
    let now = written_with("pkg.tar.gz", &was, |journal, staging| {
        replace(journal, staging, "a.txt");
    })
    .unwrap();
    assert_eq!(now[3], 8, "it has a name and nothing else");
    assert_eq!(now[10..18], *b"pkg.tar\0");
}

// --- 8 and 9. what spyc says ---

#[test]
fn a_zip_cut_short_is_said_to_be() {
    let cut = &BSD_DOT_ZIP[..unfilled().len() - 30];
    let why = written_with("pkg.zip", cut, add_a_file).unwrap_err();
    assert!(
        why.ends_with("pkg.zip: it is damaged or cut short"),
        "{why}"
    );

    // One cut once it is open is one that another program changed.
    let tmp = tempfile::tempdir().unwrap();
    let archive = tmp.path().join("pkg.zip");
    std::fs::write(&archive, BSD_DOT_ZIP).unwrap();
    let indexed = listed(&archive, tmp.path()).unwrap();
    std::fs::write(&archive, cut).unwrap();
    let opts = super::write::RepackOptions {
        snapshot_original: false,
        free_space_margin: 0,
        verify_budget: u64::MAX,
    };
    let e = super::write::repack(&indexed.index, &[], tmp.path(), &opts).unwrap_err();
    let why = format!("{e:#}");
    assert!(
        why.ends_with("(another program changed it on disk since spyc opened it)"),
        "{why}"
    );
}

#[test]
fn a_part_of_a_split_zip_is_said_to_be_one() {
    let mut part = unfilled().to_vec();
    let end = part.len() - 22;
    part[end + 4] = 1;
    part[end + 6] = 1;
    let why = written_with("pkg.zip", &part, add_a_file).unwrap_err();
    assert!(why.ends_with("it is one part of a split zip"), "{why}");
}

#[test]
fn a_name_too_long_for_the_disk_is_said_to_be() {
    let long = "n".repeat(300);
    let member = [pax(&[("path", &long)]), file("cut", b"alpha")].concat();
    let whole = tar_of(&[member]);
    let tmp = tempfile::tempdir().unwrap();
    let archive = tmp.path().join("pkg.tar");
    std::fs::write(&archive, &whole).unwrap();
    let staging = tmp.path().join("staging");
    let indexed = listed(&archive, &staging).unwrap();
    let mut from = read::print::Origin::of(&indexed.index);
    let e = read::materialize(&mut from, &indexed.index.entries[0], &staging).unwrap_err();
    let said = "its name is too long for this disk, so spyc can't extract it";
    assert_eq!(format!("{e:#}"), format!("{long}: {said}"));

    // A compressed one has to be extracted to be opened at all.
    let archive = tmp.path().join("pkg.tar.gz");
    std::fs::write(&archive, gzip(&whole)).unwrap();
    let off = AtomicBool::new(false);
    let staging = tmp.path().join("other");
    let format = ArchiveFormat::TarGz;
    let e = read::stream_mount(&archive, format, &staging, u64::MAX, 9, &off).unwrap_err();
    assert!(format!("{e:#}").ends_with(said), "{e:#}");
}

/// A copy out reads a compressed tar again for the members whose extracted copy is
/// gone.
#[test]
fn a_member_is_copied_out_of_a_compressed_tar_with_a_label() {
    use super::read::{print::Origin, take_out::take_out};
    use super::taking::{Piece, What};
    for format in [ArchiveFormat::TarGz, ArchiveFormat::TarZst] {
        let (name, bytes) = packed(GNU_LABEL, format);
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join(name);
        std::fs::write(&archive, bytes).unwrap();
        let staging = tmp.path().join("staging");
        let index = listed(&archive, &staging).unwrap().index;
        std::fs::remove_file(staging.join("a.txt")).unwrap();
        let entry = index.get("a.txt").unwrap().clone();
        let changed = false;
        let piece = Piece {
            at: "a.txt".to_string(),
            what: What::Stored { entry, changed },
        };
        let (out, mut left) = (tmp.path().join("out"), Vec::new());
        let done = take_out(
            &mut Origin::of(&index),
            &staging,
            &out,
            vec![piece],
            &mut left,
        );
        assert!(done.is_ok(), "{name}: {done:#?}");
        assert_eq!(left, [], "{name}");
        assert!(out.join("a.txt").is_file(), "{name}");
    }
}
