//! The `L` long-listing formatter — an `ls -l`-on-steroids table.
//!
//! Produces one header row plus one data row per path: name, symbolic + octal
//! mode, human + raw size, links, owner/group (resolved via `uzers`), blocks,
//! inode, and m/a/c/birth times — see [`LONG_COLUMNS`] for the order. Column
//! widths are computed once across all rows so everything aligns.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use super::entry::{EntryKind, kind_suffix};
use super::not_here::Lacks;

/// Per-row data for the long-listing table. One field per column.
struct LongRow {
    inode: String,
    mode: String,
    oct: String,
    links: String,
    owner: String,
    group: String,
    size: String,
    bytes: String,
    blocks: String,
    mtime: String,
    atime: String,
    ctime: String,
    birth: String,
    name: String,
}

/// The most bytes of spaces that all rows together take for the names' column. A
/// row wider than its share runs past the column.
const NAME_PADDING: usize = 16 << 20;

/// Column order: header text + `true` for right-aligned (numeric) cells.
///
/// NAME leads, then what you actually read a listing for (mode, size, mtime,
/// ownership), then the forensic columns. NAME used to come last, `ls -l`-style
/// — which puts it past ~160 columns of metadata, so on any real terminal the
/// one column identifying the row was the one you couldn't see.
///
/// Index-parallel with [`LongRow::cells`]; reordering means moving both, which
/// `long_listing_pairs_each_header_with_its_own_value` pins.
const LONG_COLUMNS: [(&str, bool); 14] = [
    ("NAME", false),
    ("MODE", false),
    ("SIZE", true),
    ("MTIME", false),
    ("OWNER", false),
    ("GROUP", false),
    ("LINKS", true),
    ("OCT", false),
    ("BYTES", true),
    ("BLOCKS", true),
    ("INODE", true),
    ("ATIME", false),
    ("CTIME", false),
    ("BIRTH", false),
];

impl LongRow {
    fn cells(&self) -> [&str; 14] {
        [
            &self.name,
            &self.mode,
            &self.size,
            &self.mtime,
            &self.owner,
            &self.group,
            &self.links,
            &self.oct,
            &self.bytes,
            &self.blocks,
            &self.inode,
            &self.atime,
            &self.ctime,
            &self.birth,
        ]
    }
}

/// What a row shows of one path, before it is laid out: what a host sends of a
/// path there (`remote::far_tell`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    /// The mode with the bits of the file's kind.
    pub mode: u32,
    pub inode: u64,
    pub links: u64,
    pub owner: String,
    pub group: String,
    pub bytes: u64,
    pub blocks: u64,
    /// Seconds since the epoch, as the other times.
    pub modified: i64,
    /// `None` where the disk doesn't say.
    pub accessed: Option<i64>,
    pub changed: i64,
    pub born: Option<i64>,
    /// Where a link leads.
    pub target: Option<String>,
    /// It is here in name only ([`super::not_here`]).
    pub away: bool,
}

/// The names of the users and groups seen so far.
///
/// Memoize owner/group name resolution per uid/gid: `uzers::get_user_by_uid`
/// / `get_group_by_gid` are NSS lookups, which on an LDAP/AD-backed machine
/// hit the network. A directory's files almost all share a handful of
/// uids/gids, so caching collapses `L` from one round-trip *per row* (which
/// could stall seconds-to-minutes on a big listing) to one *per distinct id*.
#[derive(Default)]
pub struct Names {
    users: HashMap<u32, String>,
    groups: HashMap<u32, String>,
}

impl Facts {
    /// Those of `path`, or why they can't be had. Blocks.
    pub fn read(path: &Path, names: &mut Names) -> std::io::Result<Self> {
        use std::os::unix::fs::MetadataExt;
        let md = fs::symlink_metadata(path)?;
        let (uid, gid) = (md.uid(), md.gid());
        let owner = names.users.entry(uid);
        let owner =
            owner.or_insert_with(|| lookup_user_name(uid).unwrap_or_else(|| uid.to_string()));
        let group = names.groups.entry(gid);
        let group =
            group.or_insert_with(|| lookup_group_name(gid).unwrap_or_else(|| gid.to_string()));
        let target = md.file_type().is_symlink().then(|| fs::read_link(path));
        Ok(Self {
            mode: md.mode(),
            inode: md.ino(),
            links: md.nlink(),
            owner: owner.clone(),
            group: group.clone(),
            bytes: md.len(),
            blocks: md.blocks(),
            modified: md.mtime(),
            accessed: md.accessed().ok().map(since_epoch),
            changed: md.ctime(),
            born: md.created().ok().map(since_epoch),
            target: target
                .and_then(Result::ok)
                .map(|target| target.display().to_string()),
            away: super::not_here::is_away(path, &md),
        })
    }

    fn row(self, name: &str, lacks: Lacks) -> LongRow {
        let time = |at: Option<i64>| at.map_or_else(|| "-".to_string(), format_local_time);
        LongRow {
            name: self.name_shown(name, lacks),
            inode: self.inode.to_string(),
            mode: format_mode(self.mode),
            oct: format!("{:04o}", self.mode & 0o7777),
            links: self.links.to_string(),
            size: crate::fs::ops::format_size(self.bytes),
            bytes: self.bytes.to_string(),
            blocks: self.blocks.to_string(),
            mtime: time(Some(self.modified)),
            atime: time(self.accessed),
            ctime: format_local_time_from_unix(self.changed),
            birth: time(self.born),
            owner: self.owner,
            group: self.group,
        }
    }

    /// The same `ls -F` decoration the directory listing uses (dir `/`, exec
    /// `*`), and where a link leads.
    fn name_shown(&self, name: &str, lacks: Lacks) -> String {
        let kind = match kind_char(self.mode) {
            'd' => EntryKind::Dir,
            'l' => EntryKind::Symlink,
            '-' if self.mode & 0o111 != 0 => EntryKind::Executable,
            _ => EntryKind::File,
        };
        let base = format!("{name}{}", kind_suffix(kind));
        if let Some(target) = &self.target {
            return format!("{base} -> {target}");
        }
        if self.away {
            return format!("{base} ({})", lacks.words());
        }
        base
    }
}

/// Produce a tabular `ls -l`-on-steroids listing: one header row plus one
/// data row per path, in [`LONG_COLUMNS`] order (name first, then mode, size,
/// mtime, ownership, then the forensic columns). Symlinks render as
/// `name -> target` in the NAME column. Unreadable paths render as
/// `?? <path>: <error>` lines after the table.
pub fn format_long_listing(paths: &[&Path]) -> Vec<String> {
    let mut names = Names::default();
    let told = paths.iter().map(|path| {
        let facts = Facts::read(path, &mut names);
        let name = || {
            let whole = || path.display().to_string();
            path.file_name()
                .map_or_else(whole, |n| n.to_string_lossy().into_owned())
        };
        match facts {
            Ok(facts) => Ok((name(), facts)),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    });
    table(told, Lacks::ThisMac)
}

/// The table of what was `told` of each path: its name and facts, or a line for
/// after the table that says why there are none. Column widths are computed once
/// across all rows so everything aligns, but for a name too long to pad very many
/// others to. What the disk has in name only, `lacks` says of whose Mac.
pub fn table(
    told: impl Iterator<Item = Result<(String, Facts), String>>,
    lacks: Lacks,
) -> Vec<String> {
    let mut rows: Vec<LongRow> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    for one in told {
        match one {
            Ok((name, facts)) => rows.push(facts.row(&name, lacks)),
            Err(why) => errors.push(format!("?? {why}")),
        }
    }

    if rows.is_empty() {
        return errors;
    }

    let widths = compute_column_widths(&rows);
    let mut out = Vec::with_capacity(rows.len() + errors.len() + 1);
    out.push(format_long_header(&widths));
    for row in &rows {
        out.push(format_long_row(row, &widths));
    }
    out.extend(errors);
    out
}

fn compute_column_widths(rows: &[LongRow]) -> [usize; 14] {
    use unicode_width::UnicodeWidthStr;
    let mut widths = [0usize; 14];
    for (i, (h, _)) in LONG_COLUMNS.iter().enumerate() {
        widths[i] = h.width();
    }
    for row in rows {
        for (i, cell) in row.cells().iter().enumerate() {
            widths[i] = widths[i].max(cell.width());
        }
    }
    widths[0] = widths[0].min(NAME_PADDING / rows.len().max(1));
    widths
}

fn format_long_header(widths: &[usize; 14]) -> String {
    let mut s = String::new();
    for (i, (h, right)) in LONG_COLUMNS.iter().enumerate() {
        if i > 0 {
            s.push_str("  ");
        }
        write_cell(&mut s, h, widths[i], *right);
    }
    // Trim trailing whitespace from the last (left-aligned) column
    // so we don't render an oddly long header line.
    s.truncate(s.trim_end().len());
    s
}

fn format_long_row(row: &LongRow, widths: &[usize; 14]) -> String {
    let mut s = String::new();
    for (i, cell) in row.cells().iter().enumerate() {
        if i > 0 {
            s.push_str("  ");
        }
        write_cell(&mut s, cell, widths[i], LONG_COLUMNS[i].1);
    }
    s.truncate(s.trim_end().len());
    s
}

fn write_cell(s: &mut String, val: &str, width: usize, right: bool) {
    use unicode_width::UnicodeWidthStr;
    let pad = width.saturating_sub(val.width());
    if right {
        for _ in 0..pad {
            s.push(' ');
        }
        s.push_str(val);
    } else {
        s.push_str(val);
        for _ in 0..pad {
            s.push(' ');
        }
    }
}

#[cfg(unix)]
fn lookup_user_name(uid: u32) -> Option<String> {
    uzers::get_user_by_uid(uid).map(|u| u.name().to_string_lossy().into_owned())
}

#[cfg(unix)]
fn lookup_group_name(gid: u32) -> Option<String> {
    uzers::get_group_by_gid(gid).map(|g| g.name().to_string_lossy().into_owned())
}

/// Whole seconds since the epoch, one before it as -1.
fn since_epoch(at: std::time::SystemTime) -> i64 {
    at.duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|since| i64::try_from(since.as_secs()).ok())
        .unwrap_or(-1)
}

fn format_local_time(secs: i64) -> String {
    if secs < 0 {
        return "—".to_string();
    }
    format_local_time_from_unix(secs)
}

fn format_local_time_from_unix(secs: i64) -> String {
    let Ok(ts) = jiff::Timestamp::from_second(secs) else {
        return "—".to_string();
    };
    ts.to_zoned_datetime(jiff::tz::TimeZone::system())
        .strftime("%Y-%m-%d %H:%M:%S")
        .to_string()
}

/// Format as `drwxr-xr-x` style.
fn format_mode(mode: u32) -> String {
    let mut out = String::with_capacity(10);
    out.push(kind_char(mode));
    for shift in [6, 3, 0] {
        let bits = (mode >> shift) & 0b111;
        out.push(if bits & 0b100 != 0 { 'r' } else { '-' });
        out.push(if bits & 0b010 != 0 { 'w' } else { '-' });
        out.push(if bits & 0b001 != 0 { 'x' } else { '-' });
    }
    out
}

/// Special files render with their `ls -l` glyph rather than collapsing to a
/// plain `-` (which mislabels FIFOs/sockets/devices as regular files).
const fn kind_char(mode: u32) -> char {
    match mode & 0o170_000 {
        0o040_000 => 'd',
        0o120_000 => 'l',
        0o010_000 => 'p',
        0o140_000 => 's',
        0o020_000 => 'c',
        0o060_000 => 'b',
        _ => '-',
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use std::io::Write;
    use tempfile::tempdir;

    #[cfg(unix)]
    #[test]
    fn kind_char_detects_socket_not_regular_file() {
        // A unix-domain socket is a non-regular file; kind_char must report
        // `s`, not collapse it to `-` like a plain file.
        let tmp = tempdir().unwrap();
        let path = tmp.path().join("sock");
        let _listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let md = std::fs::symlink_metadata(&path).unwrap();
        assert_eq!(kind_char(std::os::unix::fs::MetadataExt::mode(&md)), 's');
    }

    #[cfg(unix)]
    #[test]
    fn long_listing_emits_table_with_header_and_one_row_per_file() {
        let tmp = tempdir().unwrap();
        let a = tmp.path().join("hello.txt");
        let b = tmp.path().join("world.md");
        File::create(&a).unwrap().write_all(b"hi").unwrap();
        File::create(&b).unwrap().write_all(b"yo!").unwrap();

        let lines = format_long_listing(&[&a, &b]);
        // 1 header + 2 data rows.
        assert_eq!(lines.len(), 3, "got: {lines:?}");

        // Header has all expected column names.
        let header = &lines[0];
        for col in [
            "INODE", "MODE", "OCT", "LINKS", "OWNER", "GROUP", "SIZE", "BYTES", "BLOCKS", "MTIME",
            "ATIME", "CTIME", "BIRTH", "NAME",
        ] {
            assert!(header.contains(col), "header missing {col}: {header}");
        }

        // Data rows include the filenames and concrete bytes/mode.
        assert!(lines[1].contains("hello.txt"), "row 1: {}", lines[1]);
        assert!(lines[2].contains("world.md"), "row 2: {}", lines[2]);
        assert!(lines[1].contains("-rw"), "no mode in row 1: {}", lines[1]);
        // 2-byte file shows up in BYTES column literally as "2".
        assert!(lines[1].split_whitespace().any(|s| s == "2"));
        // 3-byte file shows up in BYTES column literally as "3".
        assert!(lines[2].split_whitespace().any(|s| s == "3"));
    }

    #[cfg(unix)]
    #[test]
    fn long_listing_columns_align_across_rows() {
        let tmp = tempdir().unwrap();
        let a = tmp.path().join("a");
        let b = tmp.path().join("longer_name.txt");
        File::create(&a).unwrap();
        File::create(&b).unwrap();

        let lines = format_long_listing(&[&a, &b]);
        // The MODE column starts at the same DISPLAY column on every row, since
        // the NAME column to its left is padded to a fixed width. Measured in
        // display columns, not bytes: NAME is left of MODE now, so a name with
        // a multi-byte or wide character moves MODE's byte offset while its
        // column is unchanged.
        let mode_col = display_col_of(&lines[0], "MODE").expect("MODE in header");
        for row in &lines[1..] {
            let ch = char_at_display_col(row, mode_col).unwrap_or(' ');
            assert!(
                matches!(ch, '-' | 'd' | 'l' | 'b' | 'c' | 'p' | 's'),
                "mode column misaligned in row at column {mode_col}: {row:?}",
            );
        }
    }

    /// A wide (2-cell) character in a filename must not shift the columns to its
    /// right: padding is computed on display width, so every row's MODE lands in
    /// the same place regardless of what the names contain. Worth pinning now
    /// that NAME is the FIRST column — before, everything left of MODE was
    /// ASCII digits and this could not go wrong.
    #[cfg(unix)]
    #[test]
    fn long_listing_aligns_across_wide_char_names() {
        let tmp = tempdir().unwrap();
        let ascii = tmp.path().join("plain.txt");
        let wide = tmp.path().join("日本語のファイル.txt");
        File::create(&ascii).unwrap();
        File::create(&wide).unwrap();

        let lines = format_long_listing(&[&ascii, &wide]);
        let mode_col = display_col_of(&lines[0], "MODE").expect("MODE in header");
        for row in &lines[1..] {
            let ch = char_at_display_col(row, mode_col).unwrap_or(' ');
            assert!(
                matches!(ch, '-' | 'd' | 'l' | 'b' | 'c' | 'p' | 's'),
                "wide-char name shifted the MODE column (expected col {mode_col}): {row:?}",
            );
        }
    }

    /// `LONG_COLUMNS` and [`LongRow::cells`] are index-parallel: reordering one
    /// without the other pairs every header with the wrong value, which no
    /// width or alignment assertion would notice. Check the value sitting under
    /// three unmistakable headers really is that field.
    #[cfg(unix)]
    #[test]
    fn long_listing_pairs_each_header_with_its_own_value() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempdir().unwrap();
        let f = tmp.path().join("known.txt");
        File::create(&f).unwrap().write_all(b"1234567").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();

        let lines = format_long_listing(&[&f]);
        let (header, row) = (&lines[0], &lines[1]);
        for (name, expected) in [("NAME", "known.txt"), ("OCT", "0644"), ("BYTES", "7")] {
            let col = display_col_of(header, name).expect("header present");
            let width = name.len().max(expected.len());
            let cell: String = row
                .chars()
                .skip(col)
                .take(width)
                .collect::<String>()
                .trim()
                .to_string();
            assert_eq!(
                cell, expected,
                "the {name} column holds {cell:?}, not {expected:?} — \
                 LONG_COLUMNS and cells() have drifted out of order\n{header}\n{row}"
            );
        }
    }

    /// Display column where `needle` starts in `haystack`.
    fn display_col_of(haystack: &str, needle: &str) -> Option<usize> {
        use unicode_width::UnicodeWidthStr;
        let byte = haystack.find(needle)?;
        Some(haystack[..byte].width())
    }

    fn char_at_display_col(row: &str, col: usize) -> Option<char> {
        use unicode_width::UnicodeWidthChar;
        let mut at = 0usize;
        for ch in row.chars() {
            if at == col {
                return Some(ch);
            }
            at += ch.width().unwrap_or(0);
        }
        None
    }

    #[cfg(unix)]
    #[test]
    fn long_listing_memoizes_owner_group_per_id() {
        // Two files sharing the current uid/gid: the second row is a cache hit,
        // and must resolve to the same owner/group name the direct NSS lookup
        // gives. Guards the per-id memoization added for the LDAP-stall fix.
        use std::os::unix::fs::MetadataExt;
        let tmp = tempdir().unwrap();
        let a = tmp.path().join("a.txt");
        let b = tmp.path().join("b.txt");
        File::create(&a).unwrap();
        File::create(&b).unwrap();

        let lines = format_long_listing(&[&a, &b]);
        assert_eq!(lines.len(), 3, "header + 2 rows: {lines:?}");

        let md = std::fs::metadata(&a).unwrap();
        let owner = lookup_user_name(md.uid()).unwrap_or_else(|| md.uid().to_string());
        let group = lookup_group_name(md.gid()).unwrap_or_else(|| md.gid().to_string());
        for row in &lines[1..] {
            assert!(row.contains(&owner), "row missing owner {owner}: {row}");
            assert!(row.contains(&group), "row missing group {group}: {row}");
        }
    }

    /// One long name among very many files leaves the table near the size of what
    /// it says: 50,000 rows as wide as that name would hold 100 MB of spaces.
    #[test]
    fn one_long_name_among_many_does_not_widen_them_all() {
        let facts = |target: Option<String>| Facts {
            mode: 0o100_644,
            inode: 7,
            links: 1,
            owner: "me".into(),
            group: "staff".into(),
            bytes: 3,
            blocks: 8,
            modified: 1_700_000_000,
            accessed: None,
            changed: 5,
            born: None,
            target,
            away: false,
        };
        let long = "t".repeat(1000);
        let of = |files: usize| {
            let link = ("l".repeat(255), facts(Some(long.clone())));
            let rest = (1..files).map(|n| (format!("f{n:05}"), facts(None)));
            table(std::iter::once(link).chain(rest).map(Ok), Lacks::ThisMac)
        };
        let few = of(20);
        let column = display_col_of(&few[0], "MODE").unwrap();
        for row in &few[1..] {
            assert_eq!(char_at_display_col(row, column), Some('-'), "{row:?}");
        }
        let many = of(50_000);
        assert!(many[1].contains(&long), "the long one is whole");
        let column = display_col_of(&many[0], "MODE").unwrap();
        for row in &many[2..] {
            assert_eq!(char_at_display_col(row, column), Some('-'), "{row:?}");
        }
        let held: usize = many.iter().map(String::len).sum();
        assert!(held < 32 << 20, "{} MB", held >> 20);
    }

    #[test]
    fn long_listing_unreadable_path_appends_error_line() {
        let tmp = tempdir().unwrap();
        let missing = tmp.path().join("nope");
        let lines = format_long_listing(&[&missing]);
        assert_ne!(lines, [] as [String; 0]);
        // Only errors -> no header line; the error itself is the first line.
        assert!(
            lines[0].starts_with("?? "),
            "expected error line, got {:?}",
            lines[0]
        );
    }
}
