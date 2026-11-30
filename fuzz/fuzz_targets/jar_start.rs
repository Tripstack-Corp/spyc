//! A jar's start, as it reads it on its standard input (`cli::Start::parse`):
//! from spyc, but a jar started by hand reads whatever it is given. It must
//! never panic, and a start it accepts encodes to one it reads back the same.
#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(start) = spyc_jar::cli::Start::parse(data) {
        let bytes = start.encode();
        let back = spyc_jar::cli::Start::parse(&bytes).expect("an encoded start parses");
        assert_eq!(back.encode(), bytes, "a parsed start encodes the same");
    }
});
