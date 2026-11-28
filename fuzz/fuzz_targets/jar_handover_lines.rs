//! The two small things an upgrade reads that the blob doesn't hold: the new
//! image's handover head (`upgrade::holder_of`) and the validator's proof
//! line (`validation::proves`). Neither may panic; a head made of the tag
//! and a pid names that pid, and a proof line made for a blob proves it.
#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let _ = spyc_jar::fuzz::holder_of(data);
    if let [a, b, c, d, rest @ ..] = data {
        let pid = u32::from_be_bytes([*a, *b, *c, *d]);
        let head = [&spyc_jar::upgrade::FDS_TAG[..], &pid.to_be_bytes()].concat();
        assert_eq!(spyc_jar::fuzz::holder_of(&head), Some(pid));
        if let [i @ .., l0, l1, l2, l3] = rest {
            let instance = u64::from(u32::from_be_bytes([*l0, *l1, *l2, *l3]));
            let len = i.len();
            let line = String::from_utf8_lossy(i);
            let _ = spyc_jar::fuzz::proves(&line, instance, len);
            let made = format!("{} {instance:016x} {len}", spyc_jar::upgrade::PROOF);
            assert!(spyc_jar::fuzz::proves(&made, instance, len), "{made}");
        }
    }
});
