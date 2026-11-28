//! The jar's frame parser, on both sides of its socket: one frame body, then
//! the bytes read as a stream of frames. Neither may panic or loop, and a
//! message it reads, encoded, reads back as itself.
#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let [kind, flags, payload @ ..] = data {
        if let Ok(Some(msg)) = spyc_jar::proto::decode(*kind, *flags, payload) {
            let bytes = spyc_jar::proto::encode(&msg);
            let again = spyc_jar::proto::read_msg(&mut &bytes[..]);
            assert!(
                matches!(&again, Ok(Some(m)) if *m == msg),
                "{msg:?} encoded reads back as {again:?}"
            );
        }
    }
    let mut stream = data;
    while !stream.is_empty() {
        let before = stream.len();
        if spyc_jar::proto::read_msg(&mut stream).is_err() || stream.len() == before {
            break;
        }
    }
});
