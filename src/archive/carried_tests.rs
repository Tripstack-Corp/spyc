//! What a write does with each thing an archive can hold: it carries it across
//! byte for byte, or it is refused. Nothing is lost that the user didn't remove.
//!
//! The archives are put together by hand, as no writer spyc has makes most of
//! these, and what is written is looked at by its bytes, not by spyc's reader.

use std::path::Path;
use std::sync::atomic::AtomicBool;

use super::journal::StagedStats;
use super::read::{Indexed, index_seekable, stream_mount};
use super::write::{RepackOptions, repack};
use super::{ArchiveFormat, Journal, detect_at, plan_repack, scan};

const CAP: usize = 40;

pub(super) fn listed(archive: &Path, staging: &Path) -> anyhow::Result<Indexed> {
    let format = detect_at(archive).expect("an archive");
    if format.is_seekable() {
        index_seekable(archive, format, CAP)
    } else {
        stream_mount(
            archive,
            format,
            staging,
            u64::MAX,
            CAP,
            &AtomicBool::new(false),
        )
    }
}

/// Open the archive `bytes`, make the changes of `change` and write it: what is
/// then in the file, or why it is refused. One that may not be written isn't
/// written by a caller that doesn't ask, either.
pub(super) fn written_with(
    name: &str,
    bytes: &[u8],
    change: impl Fn(&mut Journal, &Path),
) -> Result<Vec<u8>, String> {
    let tmp = tempfile::tempdir().unwrap();
    let archive = tmp.path().join(name);
    std::fs::write(&archive, bytes).unwrap();
    let staging = tmp.path().join("staging");
    std::fs::create_dir_all(&staging).unwrap();
    let indexed = listed(&archive, &staging).map_err(|e| format!("not opened: {e:#}"))?;
    let refusal = scan::assess(&indexed.facts, indexed.index.format);

    let mut journal = Journal::default();
    change(&mut journal, &staging);
    let stats = StagedStats::new();
    let steps = plan_repack(&indexed.index, &journal, &stats, &stats);
    let opts = RepackOptions {
        snapshot_original: false,
        free_space_margin: 0,
        verify_budget: u64::MAX,
    };
    let done = repack(&indexed.index, &steps, &staging, &opts);
    let now = std::fs::read(&archive).unwrap();
    if let Some(why) = refusal.reason() {
        assert!(done.is_err(), "{name}: written though read-only: {why}");
        assert!(now == bytes, "{name}: a refused write changed it");
        return Err(why.to_string());
    }
    done.map_err(|e| format!("{e:#}"))?;
    Ok(now)
}

pub(super) fn add_a_file(journal: &mut Journal, staging: &Path) {
    std::fs::write(staging.join("added.txt"), b"added").unwrap();
    journal.add("added.txt");
}

pub(super) fn find(all: &[u8], part: &[u8], from: usize) -> Option<usize> {
    (from..=all.len().checked_sub(part.len())?).find(|&i| all[i..].starts_with(part))
}

// --- zips ---

#[derive(Clone)]
struct Member {
    name: Vec<u8>,
    data: Vec<u8>,
    flags: u16,
    method: u16,
    made_by: u16,
    internal: u16,
    external: u32,
    local_extra: Vec<u8>,
    extra: Vec<u8>,
    comment: Vec<u8>,
    descriptor: Vec<u8>,
    /// The sizes and the place are in a zip64 field, as in a large zip.
    wide: bool,
}

fn crc(data: &[u8]) -> u32 {
    let mut crc = flate2::Crc::new();
    crc.update(data);
    crc.sum()
}

fn member(name: impl AsRef<[u8]>, data: &[u8]) -> Member {
    Member {
        name: name.as_ref().to_vec(),
        data: data.to_vec(),
        flags: 0,
        method: 0,
        made_by: 0x031e,
        internal: 0,
        external: 0o100_644 << 16,
        local_extra: Vec::new(),
        extra: Vec::new(),
        comment: Vec::new(),
        descriptor: Vec::new(),
        wide: false,
    }
}

fn field(id: u16, data: &[u8]) -> Vec<u8> {
    let mut out = id.to_le_bytes().to_vec();
    out.extend(u16::try_from(data.len()).unwrap().to_le_bytes());
    out.extend(data);
    out
}

impl Member {
    /// What the local header and the directory's record share.
    fn shared(&self, sizes: [u32; 2], extra: &[u8]) -> Vec<u8> {
        let mut out = 20u16.to_le_bytes().to_vec();
        out.extend(self.flags.to_le_bytes());
        out.extend(self.method.to_le_bytes());
        out.extend([0x45, 0x6b, 0x21, 0x5a]);
        let streamed = self.flags & 8 != 0 && sizes == [0, 0];
        out.extend(if streamed { 0 } else { crc(&self.data) }.to_le_bytes());
        out.extend(sizes[0].to_le_bytes());
        out.extend(sizes[1].to_le_bytes());
        out.extend(u16::try_from(self.name.len()).unwrap().to_le_bytes());
        out.extend(u16::try_from(extra.len()).unwrap().to_le_bytes());
        out
    }

    fn sizes(&self) -> [u32; 2] {
        [u32::try_from(self.data.len()).unwrap(); 2]
    }

    /// Its local header, its data and what follows them.
    fn local(&self) -> Vec<u8> {
        let sizes = if self.flags & 8 == 0 {
            self.sizes()
        } else {
            [0, 0]
        };
        let mut out = b"PK\x03\x04".to_vec();
        out.extend(self.shared(sizes, &self.local_extra));
        out.extend(&self.name);
        out.extend(&self.local_extra);
        out.extend(&self.data);
        out.extend(&self.descriptor);
        out
    }

    /// Its record in the directory, its local header `at`: before the place,
    /// the place, and after it.
    fn record(&self, at: usize) -> [Vec<u8>; 3] {
        let mut extra = self.extra.clone();
        let (mut sizes, mut place) = (self.sizes(), u32::try_from(at).unwrap());
        if self.wide {
            let size = (self.data.len() as u64).to_le_bytes();
            let at = (at as u64).to_le_bytes();
            extra.extend(field(1, &[size, size, at].concat()));
            (sizes, place) = ([u32::MAX; 2], u32::MAX);
        }
        let mut head = b"PK\x01\x02".to_vec();
        head.extend(self.made_by.to_le_bytes());
        head.extend(self.shared(sizes, &extra));
        head.extend(u16::try_from(self.comment.len()).unwrap().to_le_bytes());
        head.extend([0, 0]);
        head.extend(self.internal.to_le_bytes());
        head.extend(self.external.to_le_bytes());
        let tail = [&*self.name, &extra, &self.comment].concat();
        [head, place.to_le_bytes().to_vec(), tail]
    }
}

#[derive(Default)]
struct Zip {
    before: Vec<u8>,
    /// Places are told from the file's start, not from the zip's.
    adjusted: bool,
    members: Vec<Member>,
    unlisted: Vec<u8>,
    comment: Vec<u8>,
    after: Vec<u8>,
    /// How many members the end of the directory doesn't tell of.
    untold: usize,
}

impl Zip {
    fn of(members: impl IntoIterator<Item = Member>) -> Self {
        Self {
            members: members.into_iter().collect(),
            ..Self::default()
        }
    }

    fn bytes(&self) -> Vec<u8> {
        let base = if self.adjusted { 0 } else { self.before.len() };
        let mut out = self.before.clone();
        let mut directory = Vec::new();
        for member in &self.members {
            directory.extend(member.record(out.len() - base).concat());
            out.extend(member.local());
        }
        out.extend(&self.unlisted);
        let start = u32::try_from(out.len() - base).unwrap();
        let size = u32::try_from(directory.len()).unwrap();
        out.extend(directory);
        out.extend(b"PK\x05\x06\0\0\0\0");
        let count = u16::try_from(self.members.len() - self.untold).unwrap();
        out.extend(count.to_le_bytes());
        out.extend(count.to_le_bytes());
        out.extend(size.to_le_bytes());
        out.extend(start.to_le_bytes());
        out.extend(u16::try_from(self.comment.len()).unwrap().to_le_bytes());
        out.extend(&self.comment);
        out.extend(&self.after);
        out
    }

    /// Every member is in `written` as it was here, in the same order, and its
    /// record says where; the zip's comment ends it.
    fn assert_carried(&self, what: &str, written: &[u8]) {
        let (mut from, mut directory) = (0, 0);
        for member in &self.members {
            let name = String::from_utf8_lossy(&member.name).into_owned();
            let local = member.local();
            let at = find(written, &local, from)
                .unwrap_or_else(|| panic!("{what}: {name:?} isn't there as it was, in its place"));
            from = at + local.len();
            let record = member.record(at).concat();
            directory = find(written, &record, directory)
                .unwrap_or_else(|| panic!("{what}: the record of {name:?} isn't as it was"));
        }
        assert!(
            written.ends_with(&self.comment),
            "{what}: the zip's comment"
        );
    }
}

/// `unzip`'s own field: the member's times, more of them in the local header.
const TIMES: (&[u8], &[u8]) = (
    b"UT\x0d\0\x07\x01\0\0\x60\x02\0\0\x60\x03\0\0\x60",
    b"UT\x05\0\x07\x01\0\0\x60",
);

fn carried_zips() -> Vec<(&'static str, Zip)> {
    let plain = || member("a.txt", b"alpha");
    let one = |m: Member| Zip::of([member("mimetype", b"first"), m, member("Z", b"last")]);
    let descriptor = |signed: bool| {
        let sizes = [5u32.to_le_bytes(), 5u32.to_le_bytes()].concat();
        let sum = crc(b"alpha").to_le_bytes();
        let sign: &[u8] = if signed { b"PK\x07\x08" } else { b"" };
        [sign, &sum, &sizes].concat()
    };
    vec![
        ("an ordinary zip", one(plain())),
        ("a member's times", {
            one(Member {
                local_extra: TIMES.0.to_vec(),
                extra: TIMES.1.to_vec(),
                ..plain()
            })
        }),
        ("a field of the local header alone", {
            one(Member {
                local_extra: field(0xd935, &[4, 0, 0, 0]),
                ..plain()
            })
        }),
        ("a field no one knows", {
            one(Member {
                local_extra: field(0x7777, b"here"),
                extra: field(0x7777, b"there"),
                ..plain()
            })
        }),
        ("a member's comment, in an old code page", {
            one(Member {
                comment: b"caf\x82".to_vec(),
                ..plain()
            })
        }),
        ("a text file from DOS, hidden and read-only", {
            one(Member {
                made_by: 0x0014,
                internal: 1,
                external: 0x23,
                ..plain()
            })
        }),
        ("one written to a pipe", {
            one(Member {
                flags: 8,
                descriptor: descriptor(true),
                ..plain()
            })
        }),
        ("one written to a pipe, its descriptor unsigned", {
            one(Member {
                flags: 8,
                descriptor: descriptor(false),
                ..plain()
            })
        }),
        (
            "an encrypted one",
            one(Member {
                flags: 1,
                ..plain()
            }),
        ),
        ("one of the strong encryption", {
            one(Member {
                flags: 0x41,
                ..plain()
            })
        }),
        ("one encrypted with AES", {
            one(Member {
                flags: 1,
                method: 99,
                local_extra: field(0x9901, b"\x02\0AE\x03\x08\0"),
                extra: field(0x9901, b"\x02\0AE\x03\x08\0"),
                ..plain()
            })
        }),
        ("a method spyc can't read", {
            one(Member {
                method: 14,
                ..plain()
            })
        }),
        ("a link out of the zip", {
            one(Member {
                external: 0o120_777 << 16,
                ..member("out", b"../../etc/passwd")
            })
        }),
        ("a directory's own record", {
            one(Member {
                external: (0o40_750 << 16) | 0x10,
                local_extra: TIMES.0.to_vec(),
                extra: TIMES.1.to_vec(),
                comment: b"kept".to_vec(),
                ..member("d/", b"")
            })
        }),
        ("names spyc shows otherwise", {
            Zip::of([
                member("./a//b.txt", b"1"),
                member("c\\d.txt", b"2"),
                member("/etc/e.txt", b"3"),
                member(b"caf\x82.txt", b"4"),
                Member {
                    flags: 0x800,
                    ..member("é.txt", b"5")
                },
            ])
        }),
        ("a file with members below it", {
            Zip::of([member("a", b"file"), member("a/b.txt", b"below")])
        }),
        ("names that differ only by case", {
            Zip::of([member("README", b"1"), member("readme", b"2")])
        }),
        ("a zip64 record", {
            one(Member {
                wide: true,
                extra: field(0x7777, b"there"),
                ..plain()
            })
        }),
        ("the zip's comment", {
            Zip {
                comment: b"signed off by \x82\n".to_vec(),
                ..one(plain())
            }
        }),
        ("an empty zip with a comment", {
            Zip {
                comment: b"nothing yet".to_vec(),
                ..Zip::default()
            }
        }),
    ]
}

#[test]
fn a_zips_members_are_carried_across_byte_for_byte() {
    let mut lost = Vec::new();
    for (what, zip) in carried_zips() {
        let bytes = zip.bytes();
        match written_with("pkg.zip", &bytes, add_a_file) {
            Err(why) => lost.push(format!("{what}: refused: {why}")),
            Ok(now) => {
                let checked = std::panic::catch_unwind(|| zip.assert_carried(what, &now));
                if let Err(e) = checked {
                    lost.push(e.downcast_ref::<String>().cloned().unwrap_or_default());
                }
                assert!(find(&now, b"added.txt", 0).is_some(), "{what}: the change");
            }
        }
    }
    assert!(lost.is_empty(), "{lost:#?}");
}

fn refused_zips() -> Vec<(&'static str, Zip, &'static str)> {
    let two = |a: &str, b: &str| {
        Zip::of([
            member(a, b"one"),
            member("other.txt", b"other"),
            member(b, b"two"),
        ])
    };
    let with = |name: &[u8]| Zip::of([member("a.txt", b"alpha"), member(name, b"odd")]);
    let ab = || Zip::of([member("a.txt", b"alpha"), member("b.txt", b"beta")]);
    vec![
        ("one name twice", two("a.txt", "a.txt"), "duplicate"),
        ("a//b and a/b", two("a//b", "a/b"), "duplicate"),
        ("./a and a", two("./a", "a"), "duplicate"),
        ("a\\b and a/b", two("a\\b", "a/b"), "duplicate"),
        ("/a and a", two("/a", "a"), "duplicate"),
        ("a file and a directory", two("a", "a/"), "duplicate"),
        ("a name that climbs out", with(b"../a.txt"), "unsafe"),
        ("no name", with(b""), "unsafe"),
        ("a NUL in a name", with(b"a\0b"), "unsafe"),
        ("spyc's own directory", with(b".spyc/a.txt"), "unsafe"),
        (
            "a zip in front",
            {
                Zip {
                    before: Zip::of([member("old.txt", b"old")]).bytes(),
                    ..ab()
                }
            },
            "no member",
        ),
        (
            "a zip in front, counted in the places",
            {
                Zip {
                    before: Zip::of([member("old.txt", b"old")]).bytes(),
                    adjusted: true,
                    ..ab()
                }
            },
            "no member",
        ),
        (
            "data after the end",
            {
                Zip {
                    after: b"a signature".to_vec(),
                    ..ab()
                }
            },
            "no member",
        ),
        (
            "data before the directory",
            {
                Zip {
                    unlisted: b"APK Sig Block 42".to_vec(),
                    ..ab()
                }
            },
            "no member",
        ),
        (
            "a member the end doesn't count",
            Zip { untold: 1, ..ab() },
            "damaged",
        ),
        (
            "one member more than spyc lists",
            { Zip::of((0..=CAP).map(|i| member(format!("{i:02}.txt"), b"x"))) },
            "lists only part",
        ),
    ]
}

fn assert_refused(cases: impl IntoIterator<Item = (String, Vec<u8>, &'static str)>) {
    let mut lost = Vec::new();
    for (what, bytes, reason) in cases {
        let name = what.split(':').next().unwrap();
        let got = std::panic::catch_unwind(|| written_with(name, &bytes, add_a_file));
        match got {
            Ok(Err(why)) if why.contains(reason) || why.contains("not opened") => {}
            Ok(Err(why)) => lost.push(format!("{what}: refused for another reason: {why}")),
            Ok(Ok(_)) => lost.push(format!("{what}: written")),
            Err(e) => lost.push(format!("{what}: {:?}", e.downcast_ref::<String>())),
        }
    }
    assert!(lost.is_empty(), "{lost:#?}");
}

#[test]
fn a_zip_with_something_a_write_would_drop_is_not_written() {
    let mut cases: Vec<(String, Vec<u8>, &str)> = refused_zips()
        .into_iter()
        .map(|(what, zip, reason)| (format!("pkg.zip: {what}"), zip.bytes(), reason))
        .collect();
    // A member whose local header isn't where the directory says.
    let mut bytes = Zip::of([member("a.txt", b"alpha"), member("b.txt", b"beta")]).bytes();
    let at = find(&bytes, b"PK\x03\x04", 4).unwrap();
    bytes[at] = b'X';
    cases.push(("pkg.zip: a damaged member".into(), bytes, "damaged"));
    assert_refused(cases);
}

/// The last of two is shown, as `unzip` leaves it, and both notes say so.
#[test]
fn a_zip_with_one_name_twice_shows_the_last_and_says_so() {
    let tmp = tempfile::tempdir().unwrap();
    let archive = tmp.path().join("pkg.zip");
    let twice = Zip::of([
        member("a.txt", b"first"),
        member("b.txt", b"beta"),
        member("a.txt", b"the last"),
        member("a.txt", b"the very last"),
    ]);
    std::fs::write(&archive, twice.bytes()).unwrap();
    let indexed = listed(&archive, tmp.path()).unwrap();
    assert_eq!(indexed.facts.duplicates, 2);
    assert_eq!(indexed.index.get("a.txt").unwrap().size, 13);
    let notes = scan::warnings(&indexed.facts, &indexed.index);
    assert_eq!(notes, ["2 duplicate member name(s) — showing the last"]);
}

/// A renamed member is the same member: only its name is another.
#[test]
fn a_renamed_member_of_a_zip_keeps_all_but_its_name() {
    let before = Member {
        flags: 0x41,
        local_extra: TIMES.0.to_vec(),
        extra: TIMES.1.to_vec(),
        comment: b"kept".to_vec(),
        internal: 1,
        ..member("d/a.txt", b"alpha")
    };
    let zip = Zip::of([
        Member {
            external: (0o40_750 << 16) | 0x10,
            extra: TIMES.1.to_vec(),
            ..member("d/", b"")
        },
        before,
    ]);
    let now = written_with("pkg.zip", &zip.bytes(), |journal, _| {
        journal.rename("d", "new/place");
    })
    .unwrap();
    let mut after = zip;
    after.members[0].name = b"new/place/".to_vec();
    after.members[1].name = b"new/place/a.txt".to_vec();
    after.assert_carried("renamed", &now);

    // A name that needs UTF-8 says so, and the comment is then UTF-8 too.
    let old = Member {
        comment: b"caf\x82".to_vec(),
        ..member("a.txt", b"alpha")
    };
    let now = written_with("pkg.zip", &Zip::of([old.clone()]).bytes(), |journal, _| {
        journal.rename("a.txt", "é.txt");
    })
    .unwrap();
    let new = Member {
        name: "é.txt".into(),
        comment: "café".into(),
        flags: 0x800,
        ..old
    };
    Zip::of([new]).assert_carried("renamed in UTF-8", &now);
}

// --- tars ---

pub(super) fn header(name: &[u8], kind: u8, size: usize) -> tar::Header {
    let mut h = tar::Header::new_ustar();
    h.as_old_mut().name[..name.len()].copy_from_slice(name);
    h.set_size(size as u64);
    h.set_mode(0o640);
    h.set_uid(501);
    h.set_gid(20);
    h.set_mtime(1_700_000_000);
    h.set_entry_type(tar::EntryType::new(kind));
    h.set_username("owner").unwrap();
    h.set_groupname("staff").unwrap();
    h.set_cksum();
    h
}

/// The header `h` and `data`, filled up to whole blocks.
pub(super) fn stored(h: &tar::Header, data: &[u8]) -> Vec<u8> {
    let mut out = h.as_bytes().to_vec();
    out.extend(data);
    out.resize(out.len().next_multiple_of(512), 0);
    out
}

pub(super) fn entry(name: &str, kind: u8, data: &[u8]) -> Vec<u8> {
    stored(&header(name.as_bytes(), kind, data.len()), data)
}

pub(super) fn file(name: &str, data: &[u8]) -> Vec<u8> {
    entry(name, b'0', data)
}

pub(super) fn pax(records: &[(&str, &str)]) -> Vec<u8> {
    let mut data = String::new();
    for (key, value) in records {
        let rest = format!(" {key}={value}\n");
        let mut len = rest.len() + 1;
        while len != rest.len() + len.to_string().len() {
            len += 1;
        }
        data.push_str(&len.to_string());
        data.push_str(&rest);
    }
    entry("PaxHeaders/x", b'x', data.as_bytes())
}

fn link(name: &str, kind: u8, to: &str) -> Vec<u8> {
    let mut h = header(name.as_bytes(), kind, 0);
    h.as_old_mut().linkname[..to.len()].copy_from_slice(to.as_bytes());
    h.set_cksum();
    stored(&h, b"")
}

/// Each member as its blocks, its extension headers before its own.
pub(super) fn tar_of(members: &[Vec<u8>]) -> Vec<u8> {
    let mut out = members.concat();
    out.resize(out.len() + 1024, 0);
    out
}

pub(super) fn gzip(bytes: &[u8]) -> Vec<u8> {
    use std::io::Write as _;
    let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    enc.write_all(bytes).unwrap();
    enc.finish().unwrap()
}

pub(super) fn packed(tar: &[u8], format: ArchiveFormat) -> (&'static str, Vec<u8>) {
    match format {
        ArchiveFormat::TarGz => ("pkg.tar.gz", gzip(tar)),
        ArchiveFormat::TarZst => ("pkg.tar.zst", zstd::encode_all(tar, 0).unwrap()),
        _ => ("pkg.tar", tar.to_vec()),
    }
}

pub(super) fn unpacked(bytes: &[u8], format: ArchiveFormat) -> Vec<u8> {
    use std::io::Read as _;
    let mut out = Vec::new();
    match format {
        ArchiveFormat::TarGz => {
            flate2::read::GzDecoder::new(bytes)
                .read_to_end(&mut out)
                .unwrap();
        }
        ArchiveFormat::TarZst => out = zstd::decode_all(bytes).unwrap(),
        _ => out = bytes.to_vec(),
    }
    out
}

const WHOLE: [u8; 1024] = [7; 1024];

pub(super) const TARS: [ArchiveFormat; 3] = [
    ArchiveFormat::Tar,
    ArchiveFormat::TarGz,
    ArchiveFormat::TarZst,
];

fn carried_tars() -> Vec<(&'static str, Vec<Vec<u8>>)> {
    let long = "l".repeat(150);
    let one = |m: Vec<u8>| vec![file("mimetype", b"first"), m, file("Z", b"last")];
    let raw = |name: &[u8], data: &[u8]| stored(&header(name, b'0', data.len()), data);
    vec![
        ("a file with its owner's name", one(file("a.txt", b"alpha"))),
        ("a pax header", {
            let extra = pax(&[
                ("mtime", "1700000000.123456789"),
                ("SCHILY.xattr.user.note", "kept"),
                ("LIBARCHIVE.creationtime", "1600000000"),
            ]);
            one([extra, file("a.txt", b"alpha")].concat())
        }),
        ("a pax header with the member's name", {
            let extra = pax(&[("path", &long), ("comment", "kept")]);
            one([extra, file("short", b"alpha")].concat())
        }),
        ("a size only the pax header has", {
            let mut blocks = stored(&header(b"a.txt", b'0', 0), b"");
            blocks.extend(b"alpha");
            blocks.resize(1024, 0);
            one([pax(&[("size", "5")]), blocks].concat())
        }),
        ("GNU's long name and long link", {
            let name = entry("././@LongLink", b'L', format!("{long}\0").as_bytes());
            let to = entry("././@LongLink", b'K', format!("{long}2\0").as_bytes());
            one([name, to, link("cut", b'2', "cut")].concat())
        }),
        (
            "a name that isn't UTF-8",
            one(raw(b"caf\xe9.txt", b"alpha")),
        ),
        ("a ustar prefix", {
            let mut h = header(b"a.txt", b'0', 5);
            h.as_ustar_mut().unwrap().prefix[..3].copy_from_slice(b"far");
            h.set_cksum();
            one(stored(&h, b"alpha"))
        }),
        ("a header from before ustar", {
            let mut h = header(b"a.txt", 0, 5);
            h.as_mut_bytes()[257..].fill(0);
            h.set_cksum();
            one(stored(&h, b"alpha"))
        }),
        ("a directory, and a link out of the tar", {
            vec![
                entry("d/", b'5', b""),
                link("d/out", b'2', "../../etc/passwd"),
                file("d/a.txt", b"alpha"),
            ]
        }),
        ("names spyc shows otherwise", {
            vec![
                file("./a//b.txt", b"1"),
                file("c\\d.txt", b"2"),
                file("/etc/e.txt", b"3"),
            ]
        }),
        ("names that differ only by case", {
            vec![file("README", b"1"), file("readme", b"2")]
        }),
        ("an empty file, and one of whole blocks", {
            vec![file("empty", b""), file("full", &WHOLE)]
        }),
    ]
}

#[test]
fn a_tars_members_are_carried_across_byte_for_byte() {
    let mut lost = Vec::new();
    for (what, members) in carried_tars() {
        for format in TARS {
            let (name, bytes) = packed(&tar_of(&members), format);
            let now = match written_with(name, &bytes, add_a_file) {
                Ok(now) => unpacked(&now, format),
                Err(why) => {
                    lost.push(format!("{name}: {what}: refused: {why}"));
                    continue;
                }
            };
            let mut at = 0;
            for (i, blocks) in members.iter().enumerate() {
                match find(&now, blocks, at) {
                    Some(found) => at = found + blocks.len(),
                    None => lost.push(format!("{name}: {what}: member {i} isn't as it was")),
                }
            }
            assert!(find(&now, b"added.txt", 0).is_some(), "{what}: the change");
        }
    }
    assert!(lost.is_empty(), "{lost:#?}");
}

fn refused_tars() -> Vec<(&'static str, Vec<u8>, &'static str)> {
    let a = || file("a.txt", b"alpha");
    let with = |m: Vec<u8>| tar_of(&[a(), m, file("z.txt", b"last")]);
    let sparse = {
        // GNU's own: one block of data at the end of a larger file.
        let mut h = tar::Header::new_gnu();
        let gnu = h.as_gnu_mut().unwrap();
        gnu.name[..6].copy_from_slice(b"sparse");
        gnu.set_real_size(4096 + 512);
        gnu.sparse[0].set_offset(4096);
        gnu.sparse[0].set_length(512);
        h.set_size(512);
        h.set_mode(0o644);
        h.set_mtime(1);
        h.set_uid(0);
        h.set_gid(0);
        h.set_entry_type(tar::EntryType::GNUSparse);
        h.set_cksum();
        stored(&h, &[7; 512])
    };
    let pax_sparse = {
        let extra = pax(&[
            ("GNU.sparse.major", "1"),
            ("GNU.sparse.minor", "0"),
            ("GNU.sparse.name", "sparse"),
            ("GNU.sparse.realsize", "4608"),
        ]);
        let mut data = b"1\n4096\n512\n".to_vec();
        data.resize(1024, 0);
        [extra, file("GNUSparseFile.1/sparse", &data)].concat()
    };
    let mut damaged = tar_of(&[a(), file("b.txt", b"beta"), file("c.txt", b"c")]);
    damaged[1024 + 150] ^= 0xff;
    vec![
        ("one name twice", with(a()), "duplicate"),
        (
            "./a.txt and a.txt",
            with(file("./a.txt", b"2")),
            "duplicate",
        ),
        (
            "a directory of one name",
            with(entry("a.txt/", b'5', b"")),
            "duplicate",
        ),
        (
            "a name that climbs out",
            with(file("../a.txt", b"2")),
            "unsafe",
        ),
        (
            "spyc's own directory",
            with(file(".spyc/a", b"2")),
            "unsafe",
        ),
        (
            "a hard link",
            with(link("hard", b'1', "a.txt")),
            "hardlinks",
        ),
        ("a device", with(entry("null", b'3', b"")), "device"),
        ("a pipe", with(entry("pipe", b'6', b"")), "device"),
        (
            "a header for all members",
            with(entry("g", b'g', b"13 comment=x\n")),
            "other kinds",
        ),
        ("a sparse file", with(sparse), "other kinds"),
        (
            "a sparse file, its map in a pax header",
            with(pax_sparse),
            "other kinds",
        ),
        ("a damaged header", damaged, "damaged"),
        (
            "a second tar after the end",
            { [tar_of(&[a()]), tar_of(&[file("b.txt", b"beta")])].concat() },
            "no member",
        ),
        (
            "one member more than spyc lists",
            {
                let all: Vec<_> = (0..=CAP)
                    .map(|i| file(&format!("{i:02}.txt"), b"x"))
                    .collect();
                tar_of(&all)
            },
            "lists only part",
        ),
    ]
}

/// A folder copied out of the archive names it so.
#[test]
fn a_sparse_file_is_said_to_be_one() {
    let tmp = tempfile::tempdir().unwrap();
    let archive = tmp.path().join("pkg.tar");
    let sparse = refused_tars()
        .into_iter()
        .filter(|(what, ..)| what.starts_with("a sparse file"));
    let mut seen = 0;
    for (what, bytes, _) in sparse {
        std::fs::write(&archive, bytes).unwrap();
        let left = listed(&archive, tmp.path()).unwrap().index.unlisted;
        let why: Vec<_> = left.iter().map(|member| member.why).collect();
        assert_eq!(why, ["a sparse file"], "{what}");
        seen += 1;
    }
    assert_eq!(seen, 2);
}

#[test]
fn a_tar_with_something_a_write_would_drop_is_not_written() {
    assert_refused(
        refused_tars()
            .into_iter()
            .flat_map(|(what, bytes, reason)| {
                TARS.map(|format| {
                    let (name, bytes) = packed(&bytes, format);
                    (format!("{name}: {what}"), bytes, reason)
                })
            }),
    );
    let whole = tar_of(&[file("a.txt", b"alpha")]);
    assert_refused([(
        "pkg.tar.gz: data after the end".to_string(),
        [gzip(&whole), b"a signature".to_vec()].concat(),
        "no member",
    )]);
}

/// A tar damaged in the middle, or that ends in a member, opens: what is before
/// that is listed, and it says that the rest isn't.
#[test]
fn a_tar_damaged_part_way_opens_says_so_and_is_not_written() {
    let members = ["a.txt", "b.txt", "c.txt"].map(|name| file(name, &WHOLE));
    let whole = tar_of(&members);
    let one = members[0].len();
    let mut damaged = whole.clone();
    damaged[one + 150] ^= 0xff;
    let tmp = tempfile::tempdir().unwrap();
    let archive = tmp.path().join("pkg.tar");
    for (what, bytes, listed_to) in [
        ("a damaged header", damaged, 1),
        ("cut in a header", whole[..one + 100].to_vec(), 1),
        ("cut after a header", whole[..one + 512].to_vec(), 2),
        ("cut in the data", whole[..one + 512 + 700].to_vec(), 2),
        ("cut in the last one", whole[..3 * one - 1].to_vec(), 3),
    ] {
        std::fs::write(&archive, &bytes).unwrap();
        let indexed = listed(&archive, tmp.path()).unwrap();
        let names: Vec<_> = indexed.index.entries.iter().map(|e| &*e.inner).collect();
        assert_eq!(names, ["a.txt", "b.txt", "c.txt"][..listed_to], "{what}");
        let notes = scan::warnings(&indexed.facts, &indexed.index);
        let said = "the archive is damaged, and entries after the damage aren't listed";
        assert_eq!(notes, [said], "{what}");
        let why = written_with("pkg.tar", &bytes, add_a_file).unwrap_err();
        assert!(why.starts_with(said), "{what}: {why}");
    }
    // A compressed one has to be read whole to be listed, and isn't opened.
    let cut = gzip(&whole);
    for bytes in [cut[..cut.len() / 2].to_vec(), gzip(&whole[..one + 700])] {
        let why = written_with("pkg.tar.gz", &bytes, add_a_file).unwrap_err();
        assert!(why.starts_with("not opened: "), "{why}");
    }
}

/// Two archives joined with `cat`: only the first one is listed.
#[test]
fn two_archives_joined_are_not_written() {
    let [a, b] = ["a.txt", "b.txt"].map(|name| tar_of(&[file(name, b"alpha")]));
    for format in TARS {
        let (name, first) = packed(&a, format);
        let joined = [first, packed(&b, format).1].concat();
        let why = written_with(name, &joined, add_a_file).unwrap_err();
        assert!(why.contains("no member"), "{name}: {why}");
    }
}

/// `bsdtar` fills a zip it writes to a pipe up to a whole block, as it does a tar.
#[test]
fn a_zip_filled_with_zeros_is_written() {
    let zip = Zip {
        after: [0; 9000].to_vec(),
        ..Zip::of([member("a.txt", b"alpha"), member("b.txt", b"beta")])
    };
    let now = written_with("pkg.zip", &zip.bytes(), add_a_file).unwrap();
    zip.assert_carried("a zip filled with zeros", &now);
    assert!(find(&now, b"added.txt", 0).is_some());
}

/// The `zip` crate opens no zip with fewer members than its end says.
#[test]
fn a_zip_with_fewer_members_than_its_end_says_is_not_written() {
    let mut bytes = Zip::of([member("a.txt", b"alpha"), member("b.txt", b"beta")]).bytes();
    let end = bytes.len() - 22;
    bytes[end + 8] = 3;
    bytes[end + 10] = 3;
    let why = written_with("pkg.zip", &bytes, add_a_file).unwrap_err();
    assert!(why.starts_with("not opened: reading zip"), "{why}");
}

/// `cat` of two halves, or a parallel `gzip`, makes one stream of several.
#[test]
fn a_gzip_in_several_parts_is_read_to_its_end() {
    let members = [file("a.txt", b"alpha"), file("b.txt", b"beta")];
    let whole = tar_of(&members);
    let bytes = [gzip(&whole[..1024]), gzip(&whole[1024..])].concat();
    let now = written_with("pkg.tar.gz", &bytes, add_a_file).unwrap();
    let now = unpacked(&now, ArchiveFormat::TarGz);
    for blocks in &members {
        assert!(find(&now, blocks, 0).is_some());
    }
}

/// A file whose size is in its pax header is read whole.
#[test]
fn a_size_from_a_pax_header_is_the_members() {
    let tmp = tempfile::tempdir().unwrap();
    let archive = tmp.path().join("pkg.tar");
    let (_, members) = &carried_tars()[3];
    std::fs::write(&archive, tar_of(members)).unwrap();
    let indexed = listed(&archive, tmp.path()).unwrap();
    assert_eq!(indexed.index.get("a.txt").unwrap().size, 5);
}

#[test]
fn a_renamed_member_of_a_tar_keeps_its_owner_and_attributes() {
    let extra = [
        ("mtime", "1700000000.5"),
        ("SCHILY.xattr.user.note", "kept"),
    ];
    let named = [&[("path", "d/a.txt")], &extra[..]].concat();
    let members = [
        entry("d/", b'5', b""),
        [pax(&named), file("cut", b"alpha")].concat(),
    ];
    for format in TARS {
        let (name, bytes) = packed(&tar_of(&members), format);
        let now = written_with(name, &bytes, |journal, _| journal.rename("d", "e")).unwrap();
        let now = unpacked(&now, format);
        let mut tar = tar::Archive::new(&*now);
        let mut entries = tar.entries().unwrap().map(Result::unwrap);
        assert_eq!(&*entries.next().unwrap().path_bytes(), b"e/", "{name}");
        let mut a = entries.next().unwrap();
        assert_eq!(&*a.path_bytes(), b"e/a.txt", "{name}");
        assert_eq!(a.header().username().unwrap(), Some("owner"), "{name}");
        assert_eq!(a.header().mode().unwrap(), 0o640, "{name}");
        let kept: Vec<(String, String)> = (a.pax_extensions().unwrap().expect("pax records"))
            .map(Result::unwrap)
            .map(|r| (r.key().unwrap().into(), r.value().unwrap().into()))
            .collect();
        assert_eq!(kept, extra.map(|(k, v)| (k.into(), v.into())), "{name}");
        let mut data = String::new();
        std::io::Read::read_to_string(&mut a, &mut data).unwrap();
        assert_eq!(data, "alpha", "{name}");
        // A header without a name is the end of the tar to some readers.
        let mut raw = tar::Archive::new(&*now);
        for header in raw.entries().unwrap().raw(true).map(Result::unwrap) {
            assert!(!header.path_bytes().is_empty(), "{name}");
        }
    }
}

/// A name too long for its field has its folders in the prefix, and a short new
/// one takes none of them along.
#[test]
fn a_member_with_folders_in_the_prefix_is_renamed_to_a_short_name() {
    let mut long = header(b"a.txt", b'0', 5);
    long.as_ustar_mut().unwrap().prefix[..5].copy_from_slice(b"d/sub");
    long.set_cksum();
    let members = [stored(&long, b"alpha"), file("b.txt", b"beta")];
    for format in TARS {
        let (name, bytes) = packed(&tar_of(&members), format);
        let now = written_with(name, &bytes, |journal, _| journal.rename("d/sub", "e")).unwrap();
        let now = unpacked(&now, format);
        let mut tar = tar::Archive::new(&*now);
        let names: Vec<Vec<u8>> = (tar.entries().unwrap())
            .map(|entry| entry.unwrap().path_bytes().into_owned())
            .collect();
        assert_eq!(names, [&b"e/a.txt"[..], b"b.txt"], "{name}");
    }
}
