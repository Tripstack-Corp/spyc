//! The blob a new `spyc-jar` binary validates before the old one `exec`s it
//! (R33): the most dangerous parser in the jar's design, since a malformed
//! blob that gets through takes over a live PTY. It must never panic, and
//! whatever it accepts must encode to a blob it accepts again, which encodes
//! to the same bytes. How long the jar has had no owner crosses as time
//! elapsed, which moves between two encodings: whether it is there must
//! survive the round trip, and the bytes are compared without its value.
#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(mut h) = spyc_jar::handover::decode(data) {
        let again = spyc_jar::handover::encode(&h);
        let back = spyc_jar::handover::decode(&again).expect("an encoded blob decodes");
        assert_eq!(
            spyc_jar::fuzz::ownerless(&back),
            spyc_jar::fuzz::ownerless(&h),
            "whether the jar has an owner crosses"
        );
        spyc_jar::fuzz::clear_ownerless(&mut h);
        let bytes = spyc_jar::handover::encode(&h);
        let back = spyc_jar::handover::decode(&bytes).expect("an encoded blob decodes");
        assert_eq!(
            spyc_jar::handover::encode(&back),
            bytes,
            "a decoded blob encodes to the same bytes"
        );
    }
});
