//! A jar's start, as it reads it on its standard input (`cli::Start::parse`):
//! from spyc, but a jar started by hand reads whatever it is given. It must
//! never panic, and a start it accepts encodes to one it reads back the same.
//! Version 1's start grows at its end: a whole start with the input after it
//! reads as that start when the input's last byte is a NUL (or there is
//! none), and is refused otherwise.
#![no_main]
use libfuzzer_sys::fuzz_target;
use spyc_jar::cli::Start;

fuzz_target!(|data: &[u8]| {
    if let Ok(start) = Start::parse(data) {
        let bytes = start.encode();
        let back = Start::parse(&bytes).expect("an encoded start parses");
        assert_eq!(back.encode(), bytes, "a parsed start encodes the same");
    }
    let sent = Start {
        token: b"0123456789abcdef0123".to_vec(),
        socket: "/run/j.sock".into(),
        cwd: None,
        rows: 24,
        cols: 80,
        hold: None,
        exit_linger: None,
        argv: vec!["/bin/cat".into()],
    };
    let grown = [&sent.encode()[..], data].concat();
    match Start::parse(&grown) {
        Ok(read) => {
            assert!(
                data.last().is_none_or(|&b| b == 0),
                "read past bytes with no NUL"
            );
            assert_eq!(
                read, sent,
                "fields after the last argument changed the start"
            );
        }
        Err(e) => assert!(
            data.last().is_some_and(|&b| b != 0),
            "a start grown by NUL-ended fields refused: {e:#}"
        ),
    }
});
