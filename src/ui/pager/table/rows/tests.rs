//! Records from bytes, whatever parts they come in.

use super::*;

/// The records of `text` in parts of `size` bytes or so.
fn split(text: &str, separator: u8, size: usize) -> Vec<Rows> {
    let mut splitter = Splitter::new(separator);
    let (mut out, mut rest) = (Vec::new(), text);
    while !rest.is_empty() {
        let (part, after) = rest.split_at(rest.ceil_char_boundary(size));
        out.extend(splitter.feed(part));
        rest = after;
    }
    out.extend(splitter.finish());
    out
}

fn records(parts: &[Rows], separator: u8) -> Vec<Vec<String>> {
    let of = |rows: &Rows, i| {
        let fields = rows.fields(i, separator);
        fields.iter().map(str::to_owned).collect()
    };
    let of_part = |rows: &Rows| (0..rows.len()).map(|i| of(rows, i)).collect::<Vec<_>>();
    parts.iter().flat_map(of_part).collect()
}

fn columns(parts: &[Rows]) -> Vec<Column> {
    let mut out: Vec<Column> = Vec::new();
    for rows in parts {
        out.resize(out.len().max(rows.columns.len()), Column::default());
        out.iter_mut()
            .zip(&rows.columns)
            .for_each(|(c, more)| c.merge(more));
    }
    out
}

const ODD: &str = "\u{feff}name,\"no,te\",n\r\n\r\none,\"two\r\nlines\",1\r\n\"say \"\"hi\"\"\",,2,more\nshort\n漢字,😀,3";

/// Quotes, a line end in a field, rows of any length, a byte-order mark,
/// Windows line ends and blank lines, cut anywhere.
#[test]
fn a_file_has_the_same_records_in_parts_of_any_size() {
    let wanted = [
        vec!["name", "no,te", "n"],
        vec!["one", "two\r\nlines", "1"],
        vec!["say \"hi\"", "", "2", "more"],
        vec!["short"],
        vec!["漢字", "😀", "3"],
    ];
    for end in ["", "\n", "\r\n", "\n\n"] {
        let text = format!("{ODD}{end}");
        for size in 1..=text.len() {
            let parts = split(&text, b',', size);
            assert_eq!(records(&parts, b','), wanted, "{end:?}, in parts of {size}");
            let written: Vec<&str> = parts
                .iter()
                .flat_map(|rows| (0..rows.len()).map(|i| rows.written(i)))
                .collect();
            assert_eq!(written[1], "one,\"two\r\nlines\",1", "in parts of {size}");
            assert_eq!(written[4], "漢字,😀,3", "in parts of {size}");
        }
    }
}

/// Each record knows the line of the file it starts on, and each line its
/// record, blank lines and a field's own lines too.
#[test]
fn a_record_and_its_line_find_each_other_in_parts_of_any_size() {
    let on = [0, 2, 4, 5, 6];
    let of = [0, 0, 1, 1, 2, 3, 4];
    for size in 1..=ODD.len() {
        let parts = split(ODD, b',', size);
        let lines = |rows: &Rows| (0..rows.len()).map(|i| rows.line_of(i)).collect::<Vec<_>>();
        assert_eq!(parts.iter().flat_map(lines).collect::<Vec<_>>(), on);
        for (line, record) in of.into_iter().enumerate() {
            let part = parts.iter().rposition(|rows| rows.first_line() <= line);
            let part = part.unwrap();
            let before: usize = parts[..part].iter().map(Rows::len).sum();
            let found = before + parts[part].record_on(line);
            // A blank line can be the start of the next part.
            let near = found == record || (line == 1 && found == 1);
            assert!(near, "line {line} in parts of {size}: {found}");
        }
    }
}

/// A quote that nothing closes is a character like any other, and the lines
/// after it are rows.
#[test]
fn a_quote_that_nothing_closes_takes_no_other_line_with_it() {
    let text = "a,b\n1,\"inch\n2,x\n3,y\n";
    let wanted = [
        vec!["a", "b"],
        vec!["1", "\"inch"],
        vec!["2", "x"],
        vec!["3", "y"],
    ];
    for size in 1..=text.len() {
        assert_eq!(records(&split(text, b',', size), b','), wanted, "{size}");
    }
}

/// So it is with old Mac line ends, at the very start and in every line, where
/// the rest isn't read again for each.
#[test]
fn quotes_that_nothing_closes_cost_no_row_wherever_they_are() {
    let old_mac = "a,b\r1,\"x\r3,4\r5,6\r";
    assert_eq!(records(&split(old_mac, b',', 100), b',').len(), 4);
    let first = "\"id,name\n1,Ann\n2,Bob\n";
    assert_eq!(separator_of(Path::new("a.csv"), first, true), Some(b','));
    let wanted = [vec!["\"id", "name"], vec!["1", "Ann"], vec!["2", "Bob"]];
    assert_eq!(records(&split(first, b',', 100), b','), wanted);

    let mut splitter = Splitter::new(b',');
    let text = "5\",foo,\"bar\n".repeat(20_000);
    let mut rows: Vec<Rows> = splitter.feed(&text).into_iter().collect();
    rows.extend(splitter.finish());
    assert!(splitter.open_quotes <= OPEN_QUOTES + 1);
    assert_eq!(rows.iter().map(Rows::len).sum::<usize>(), 20_000);
}

/// In a long file it is found before the end.
#[test]
fn a_long_file_with_an_open_quote_goes_on_without_its_end() {
    let mut splitter = Splitter::new(b',');
    splitter.feed("a,b\n1,\"inch\n");
    let more = "2,x\n".repeat(1 << 20);
    let mut count = 0;
    for _ in 0..2 {
        count += splitter.feed(&more).map_or(0, |rows| rows.len());
    }
    assert!(count > 1 << 20, "{count} records before the end");
}

/// The separator is the one that makes a table of the first rows.
#[test]
fn the_separator_is_found_from_the_first_rows() {
    for (name, text, wanted) in [
        ("a.csv", "a,b\n1,2\n", Some(b',')),
        ("a.csv", "a;b\n1,5;2,5\n3,5;4\n", Some(b';')),
        ("a.csv", "a|b|c\n1|2,0|3\n", Some(b'|')),
        ("a.CSV", "a\tb\n1\t2\n", Some(b'\t')),
        ("a.tsv", "a, b\tc\n1, 2\t3\n", Some(b'\t')),
        ("a.tsv", "a, b\tc\td\n1, 2\t3\n", Some(b'\t')),
        ("a.tsv", "a,b\n1,2\n", Some(b',')),
        ("a.csv", "\"a, b\"\n\"c, d\"\n", None),
        ("a.csv", "a,b,c\n1\n1,2\n", Some(b',')),
        ("a.csv", "\u{feff}a,b", Some(b',')),
        ("a.csv", "one\ntwo\n", None),
        (
            "a.csv",
            "Dear all, hello.\nThis is\nno table\nat all\n",
            None,
        ),
        ("a.csv", "", None),
    ] {
        let found = separator_of(Path::new(name), text, true);
        assert_eq!(found, wanted, "{name}: {text:?}");
    }
    // Cut inside a row, or inside the first one.
    let cut = |text| separator_of(Path::new("a.csv"), text, false);
    assert_eq!(cut("a,b\n1,2\n3"), Some(b','));
    assert_eq!(cut("a,b,c"), Some(b','));
}

/// A column is as wide as its widest field on the screen, up to a limit, and
/// is one of numbers if nearly all of it is.
#[test]
fn a_column_knows_its_width_and_its_numbers() {
    let long = "x".repeat(300);
    let text = format!(
        "id,漢字,note,price\n1,a,{long},-1.5\n22,😀😀,a\u{1b}b,\"$1,200\"\n,漢,,3e-4\n7,é,\"x\ny\",12%\n"
    );
    for size in [1, 7, 10_000] {
        let columns = columns(&split(&text, b',', size));
        let widths: Vec<usize> = columns.iter().map(|c| c.width).collect();
        assert_eq!(widths, [2, 4, WIDEST, 6]);
        let numeric: Vec<bool> = columns.iter().map(Column::is_numeric).collect();
        assert_eq!(numeric, [true, false, false, true]);
    }
}

/// A date, an address and a version are no numbers.
#[test]
fn what_is_a_number() {
    for (field, number) in [
        ("0", true),
        (" -12.50 ", true),
        ("1,234,567", true),
        ("+3E+8", true),
        ("€12", true),
        (".5", true),
        ("", false),
        ("-", false),
        ("2026-12-28", false),
        ("10.0.0.1", false),
        ("1e", false),
        ("n/a", false),
        ("0x1f", false),
    ] {
        assert_eq!(is_number(field), number, "{field:?}");
    }
}

/// Only the file's first row has a byte-order mark that isn't its own: files
/// joined together have more, and those are text.
#[test]
fn a_later_rows_byte_order_mark_is_part_of_it() {
    let text = "\u{feff}a,b\n\u{feff}1,2\n\u{feff}\"x\",3\n\u{feff}4,\"5\n";
    let wanted = [
        vec!["a", "b"],
        vec!["\u{feff}1", "2"],
        vec!["\u{feff}\"x\"", "3"],
        vec!["\u{feff}4", "\"5"],
    ];
    for size in 1..=text.len() {
        let parts = split(text, b',', size);
        assert_eq!(records(&parts, b','), wanted, "in parts of {size}");
        for rows in &parts {
            let mut fields = rows.many_fields(b',');
            for i in 0..rows.len() {
                assert_eq!(fields(i), rows.fields(i, b','), "in parts of {size}");
            }
        }
    }
}
